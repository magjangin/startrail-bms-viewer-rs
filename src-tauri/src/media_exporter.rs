use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::Tag;
use rayon::prelude::*;

use crate::bms_exporter;
use crate::bundle_scanner;
use crate::models::{ExtractBatchResult, ExtractOptions, SongEntry, SongExportResult};
use crate::unity_bundle::{AssetValue, SerializedFile, UnityBundle, CLASS_TEXTURE2D};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or_else(|| Path::new(""))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(ref p) = self.0 {
            let _ = fs::remove_file(p);
        }
    }
}

/// 같은 디렉터리 임시 파일에 먼저 기록한 뒤 교체해 반쪽 파일 손상을 막는다.
pub fn write_file_atomic(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut temp = TempFileGuard::new(sibling_temp_path(target, "tmp"));
    fs::write(temp.path(), bytes)?;
    fs::rename(temp.path(), target)?;
    temp.disarm();
    Ok(())
}

/// FFmpeg 변환 1건당 최대 대기 시간 (손상된 .bank 입력으로 워커 스레드가 영구 정지하지 않도록)
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_EXPORT_WORKERS: usize = 4;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(80);

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgress {
    pub completed: usize,
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
}

fn sibling_temp_path(target: &Path, ext: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut os = OsString::from(target.as_os_str());
    os.push(format!(".{}.{}.tmp.{}", std::process::id(), seq, ext));
    PathBuf::from(os)
}

fn unique_temp_path(ext: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "startrail_bms_rs_{}_{}_{}.{}",
        std::process::id(),
        ts,
        seq,
        ext
    ))
}

/// FFmpeg 탐색
pub fn find_ffmpeg() -> Option<PathBuf> {
    let c_default = PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe");
    if c_default.is_file() {
        return Some(c_default);
    }
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let cand = dir.join("ffmpeg.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        for sub in [
            r"MuseDashBmsViewer\ffmpeg\ffmpeg.exe",
            r"MuseDashBgmTool\ffmpeg\ffmpeg.exe",
            r"YouTubeTool\ffmpeg\ffmpeg.exe",
        ] {
            let cand = base.join(sub);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// 손상된 텍스처 헤더의 과대 할당(OOM) 방지용 차원 상한
const MAX_TEXTURE_DIM: usize = 16384;

/// 이미 파싱한 `SerializedFile`과 `UnityBundle`에서 커버 PNG를 추출한다 (번들 재오픈 방지).
pub fn extract_cover_png_from_sf(
    bundle: &UnityBundle,
    sf: &SerializedFile<'_>,
    preferred_asset: Option<&str>,
) -> Option<Vec<u8>> {
    let pref_lower = preferred_asset.unwrap_or("").trim().to_ascii_lowercase();
    let mut chosen: Option<AssetValue> = None;

    for obj in sf.objects_of_class(CLASS_TEXTURE2D) {
        let Ok(val) = sf.read_object(obj) else {
            continue;
        };
        let name = val
            .get("m_Name")
            .and_then(AssetValue::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let w = val.get("m_Width").and_then(AssetValue::as_i64).unwrap_or(0);
        let h = val.get("m_Height").and_then(AssetValue::as_i64).unwrap_or(0);
        if w <= 0 || h <= 0 {
            continue;
        }
        if !pref_lower.is_empty() && name == pref_lower {
            chosen = Some(val);
            break;
        }
        if chosen.is_none() || name.contains("jacket") || name.contains("cover") {
            chosen = Some(val);
        }
    }

    let tex = chosen?;
    let width = usize::try_from(tex.get("m_Width").and_then(AssetValue::as_i64)?).ok()?;
    let height = usize::try_from(tex.get("m_Height").and_then(AssetValue::as_i64)?).ok()?;
    if width == 0 || height == 0 || width > MAX_TEXTURE_DIM || height > MAX_TEXTURE_DIM {
        return None;
    }
    let fmt = i32::try_from(tex.get("m_TextureFormat").and_then(AssetValue::as_i64)?).ok()?;

    let img_bytes: &[u8] = tex
        .get("image data")
        .and_then(AssetValue::as_bytes)
        .filter(|b| !b.is_empty())
        .or_else(|| {
            let sd = tex.get("m_StreamData")?;
            let offset = sd.get("offset").and_then(AssetValue::as_u64).unwrap_or(0);
            let size = sd.get("size").and_then(AssetValue::as_u64).unwrap_or(0);
            let path = sd.get("path").and_then(AssetValue::as_str).unwrap_or("");
            if size > 0 {
                bundle.find_resource_bytes(path, offset, size)
            } else {
                None
            }
        })?;
    if img_bytes.is_empty() {
        return None;
    }

    let rgba = decode_unity_texture(img_bytes, width, height, fmt)?;
    encode_flipped_png(&rgba, width as u32, height as u32)
}

/// Texture2D(Unity) → 상하 반전 RGBA → PNG 바이트
pub fn extract_cover_png(bundle_path: &Path, preferred_asset: Option<&str>) -> Option<Vec<u8>> {
    let bundle = UnityBundle::open(bundle_path).ok()?;
    let entry = bundle.main_assets_entry()?;
    let bytes = bundle.entry_bytes(entry)?;
    let sf = SerializedFile::parse(bytes).ok()?;
    extract_cover_png_from_sf(&bundle, &sf, preferred_asset)
}

pub fn cover_to_data_url(png_bytes: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
    format!("data:image/png;base64,{b64}")
}

fn alloc_u32_buf(count: usize) -> Option<Vec<u32>> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(count).ok()?;
    buf.resize(count, 0);
    Some(buf)
}

fn u32_bgra_to_rgba(pixels: &[u32]) -> Option<Vec<u8>> {
    let byte_len = pixels.len().checked_mul(4)?;
    let mut out = Vec::new();
    out.try_reserve_exact(byte_len).ok()?;
    for &p in pixels {
        let b = (p & 0xFF) as u8;
        let g = ((p >> 8) & 0xFF) as u8;
        let r = ((p >> 16) & 0xFF) as u8;
        let a = ((p >> 24) & 0xFF) as u8;
        out.extend_from_slice(&[r, g, b, a]);
    }
    Some(out)
}

fn min_block_compressed_bytes(w: usize, h: usize, bytes_per_block: usize) -> Option<usize> {
    let bx = w.checked_add(3)? / 4;
    let by = h.checked_add(3)? / 4;
    bx.checked_mul(by)?.checked_mul(bytes_per_block)
}

fn decode_unity_texture(data: &[u8], w: usize, h: usize, fmt: i32) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || w > MAX_TEXTURE_DIM || h > MAX_TEXTURE_DIM {
        return None;
    }
    let count = w.checked_mul(h)?;
    match fmt {
        // RGB24
        3 => {
            let need = count.checked_mul(3)?;
            if data.len() < need {
                return None;
            }
            let out_len = count.checked_mul(4)?;
            let mut out = Vec::new();
            out.try_reserve_exact(out_len).ok()?;
            for chunk in data[..need].as_chunks::<3>().0 {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            Some(out)
        }
        // RGBA32
        4 => {
            let need = count.checked_mul(4)?;
            if data.len() < need {
                return None;
            }
            let mut out = Vec::new();
            out.try_reserve_exact(need).ok()?;
            out.extend_from_slice(&data[..need]);
            Some(out)
        }
        // ARGB32
        5 => {
            let need = count.checked_mul(4)?;
            if data.len() < need {
                return None;
            }
            let mut out = Vec::new();
            out.try_reserve_exact(need).ok()?;
            for c in data[..need].as_chunks::<4>().0 {
                out.extend_from_slice(&[c[1], c[2], c[3], c[0]]);
            }
            Some(out)
        }
        // BGRA32
        14 => {
            let need = count.checked_mul(4)?;
            if data.len() < need {
                return None;
            }
            let mut out = Vec::new();
            out.try_reserve_exact(need).ok()?;
            for c in data[..need].as_chunks::<4>().0 {
                out.extend_from_slice(&[c[2], c[1], c[0], c[3]]);
            }
            Some(out)
        }
        // DXT1 (BC1)
        10 => {
            if data.len() < min_block_compressed_bytes(w, h, 8)? {
                return None;
            }
            let mut buf = alloc_u32_buf(count)?;
            texture2ddecoder::decode_bc1(data, w, h, &mut buf).ok()?;
            u32_bgra_to_rgba(&buf)
        }
        // DXT5 (BC3)
        12 => {
            if data.len() < min_block_compressed_bytes(w, h, 16)? {
                return None;
            }
            let mut buf = alloc_u32_buf(count)?;
            texture2ddecoder::decode_bc3(data, w, h, &mut buf).ok()?;
            u32_bgra_to_rgba(&buf)
        }
        // BC7
        25 => {
            if data.len() < min_block_compressed_bytes(w, h, 16)? {
                return None;
            }
            let mut buf = alloc_u32_buf(count)?;
            texture2ddecoder::decode_bc7(data, w, h, &mut buf).ok()?;
            u32_bgra_to_rgba(&buf)
        }
        // ETC_RGB4
        34 => {
            if data.len() < min_block_compressed_bytes(w, h, 8)? {
                return None;
            }
            let mut buf = alloc_u32_buf(count)?;
            texture2ddecoder::decode_etc1(data, w, h, &mut buf).ok()?;
            u32_bgra_to_rgba(&buf)
        }
        // ETC2_RGB
        45 => {
            if data.len() < min_block_compressed_bytes(w, h, 8)? {
                return None;
            }
            let mut buf = alloc_u32_buf(count)?;
            texture2ddecoder::decode_etc2_rgb(data, w, h, &mut buf).ok()?;
            u32_bgra_to_rgba(&buf)
        }
        // ETC2_RGBA8
        47 => {
            if data.len() < min_block_compressed_bytes(w, h, 16)? {
                return None;
            }
            let mut buf = alloc_u32_buf(count)?;
            texture2ddecoder::decode_etc2_rgba8(data, w, h, &mut buf).ok()?;
            u32_bgra_to_rgba(&buf)
        }
        _ => None,
    }
}

fn encode_flipped_png(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let row_bytes = (width as usize).checked_mul(4)?;
    let total = row_bytes.checked_mul(height as usize)?;
    if rgba.len() < total {
        return None;
    }
    let mut flipped = Vec::new();
    flipped.try_reserve_exact(total).ok()?;
    for y in (0..height as usize).rev() {
        let start = y * row_bytes;
        flipped.extend_from_slice(&rgba[start..start + row_bytes]);
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(Cursor::new(&mut out), width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().ok()?;
        writer.write_image_data(&flipped).ok()?;
    }
    Some(out)
}

fn extract_audio_fsb_from_bytes(mut bank_bytes: Vec<u8>) -> Option<Vec<u8>> {
    let fsb_idx = bank_bytes.windows(4).position(|w| w == b"FSB5")?;
    if fsb_idx > 0 {
        bank_bytes.drain(..fsb_idx);
    }
    Some(bank_bytes)
}

/// STARTRAIL FMOD `.bank` 파일에서 내장 `FSB5` 청크를 추출한다.
pub fn extract_audio_fsb_from_bank(bank_path: &Path) -> Option<Vec<u8>> {
    let bank_bytes = fs::read(bank_path).ok()?;
    extract_audio_fsb_from_bytes(bank_bytes)
}

fn wait_child_with_timeout(
    mut child: std::process::Child,
    label: &str,
    timeout: Duration,
) -> Result<String, String> {
    let stderr_handle = child.stderr.take().map(|mut err_pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err_pipe.by_ref().take(64 * 1024).read_to_end(&mut buf);
            let _ = std::io::copy(&mut err_pipe, &mut std::io::sink());
            String::from_utf8_lossy(&buf).into_owned()
        })
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stderr_handle.map(|h| h.join());
                    return Err(format!(
                        "{label} 시간 초과 ({}초 초과)",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_handle.map(|h| h.join());
                return Err(format!("{label} 상태 확인 실패: {e}"));
            }
        }
    };

    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if !status.success() {
        return Err(format!("{label} 실패: {}", stderr.trim()));
    }
    Ok(stderr)
}

fn convert_fsb_with_ffmpeg(
    ffmpeg: &Path,
    fsb_path: &Path,
    output_path: &Path,
    format: &str,
) -> Result<(), String> {
    let mut cmd = Command::new(ffmpeg);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(fsb_path)
        .arg("-vn")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    match format {
        "mp3" => {
            cmd.args(["-c:a", "libmp3lame", "-b:a", "320k"]);
        }
        "wav" => {
            cmd.args(["-c:a", "pcm_s16le"]);
        }
        "flac" => {
            cmd.args(["-c:a", "flac"]);
        }
        _ => {
            cmd.args(["-c:a", "libvorbis", "-q:a", "8"]);
        }
    }
    cmd.arg(output_path);

    let child = cmd.spawn().map_err(|e| format!("FFmpeg 실행 실패: {e}"))?;
    wait_child_with_timeout(child, &format!("FFmpeg 변환 ({format})"), FFMPEG_TIMEOUT)?;
    Ok(())
}

fn embed_audio_tags(path: &Path, song: &SongEntry, cover_png: Option<&[u8]>) -> Result<(), String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "wav" {
        return Ok(());
    }

    let mut tagged = Probe::open(path)
        .map_err(|e| format!("태그 열기 실패: {e}"))?
        .read()
        .map_err(|e| format!("태그 읽기 실패: {e}"))?;

    let tag_type = tagged.primary_tag_type();
    if tagged.primary_tag().is_none() {
        tagged.insert_tag(Tag::new(tag_type));
    }
    if let Some(tag) = tagged.primary_tag_mut() {
        tag.set_title(song.title.clone());
        tag.set_album("Sixtar Gate: STARTRAIL".to_string());
        if let Some(png_bytes) = cover_png {
            let pic = Picture::new_unchecked(
                PictureType::CoverFront,
                Some(MimeType::Png),
                None,
                png_bytes.to_vec(),
            );
            tag.push_picture(pic);
        }
    }

    tagged
        .save_to_path(path, WriteOptions::default())
        .map_err(|e| format!("태그 저장 실패: {e}"))?;
    Ok(())
}

/// 파일·폴더 이름을 Windows/macOS/Linux 모두에서 안전하게 만든다.
/// - 금지 문자(`<>:"/\|?*`)와 제어 문자 → `_`
/// - 120자 제한 후 끝의 공백·마침표 제거, 비면 기본 이름
/// - 예약 장치 이름(CON, PRN, AUX, NUL, COM1-9, LPT1-9; 대소문자·확장자 무관)은 이름 뒤에 `_`
pub fn sanitize_file_name(name: &str) -> String {
    let invalid = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    let mut s: String = name
        .chars()
        .map(|c| {
            if invalid.contains(&c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    if s.chars().count() > 120 {
        s = s.chars().take(120).collect();
    }
    s = s.trim().trim_end_matches(['.', ' ']).to_string();
    if s.is_empty() {
        s = "untitled".to_string();
    }
    if is_reserved_device_name(&s) {
        let stem_end = s.find('.').unwrap_or(s.len());
        s.insert(stem_end, '_');
    }
    s
}

/// Windows 예약 장치 이름인지 (`con`, `Com7.bms`, `LPT9.txt` 등)
fn is_reserved_device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    match (stem.get(..3), stem.get(3..)) {
        (Some("COM" | "LPT"), Some(n)) => {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        }
        _ => false,
    }
}

fn normalize_audio_formats(formats: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for fmt in formats {
        let f = fmt.trim().to_ascii_lowercase();
        if matches!(f.as_str(), "ogg" | "mp3" | "wav" | "flac") && seen.insert(f.clone()) {
            out.push(f);
        }
    }
    out
}

fn write_audio_formats(
    fsb_bytes: &[u8],
    ffmpeg: &Path,
    out_base: &Path,
    formats: &[String],
    tag_song: Option<&SongEntry>,
    cover_png: Option<&[u8]>,
) -> Result<(Vec<String>, Vec<String>), String> {
    if formats.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let temp_fsb = TempFileGuard::new(unique_temp_path("fsb"));
    fs::write(temp_fsb.path(), fsb_bytes).map_err(|e| format!("임시 FSB 저장 실패: {e}"))?;

    let mut written = Vec::new();
    let mut tag_warnings = Vec::new();
    for f in formats {
        let mut os = OsString::from(out_base.as_os_str());
        os.push(".");
        os.push(f);
        let out_path = PathBuf::from(os);
        let mut temp_out = TempFileGuard::new(sibling_temp_path(&out_path, f));
        convert_fsb_with_ffmpeg(ffmpeg, temp_fsb.path(), temp_out.path(), f)?;
        if let Some(song) = tag_song {
            if let Err(e) = embed_audio_tags(temp_out.path(), song, cover_png) {
                tag_warnings.push(format!("오디오 태그 임베딩 실패 ({f}): {e}"));
            }
        }
        fs::rename(temp_out.path(), &out_path)
            .map_err(|e| format!("오디오 파일 교체 실패 ({f}): {e}"))?;
        temp_out.disarm();
        written.push(out_path.to_string_lossy().to_string());
    }
    Ok((written, tag_warnings))
}

fn export_single_song(
    song: &SongEntry,
    out_root: &Path,
    options: &ExtractOptions,
    valid_formats: &[String],
    ffmpeg: Option<&Path>,
    flat_base: Option<String>,
) -> SongExportResult {
    let mut exported_files = Vec::new();
    let mut warnings = Vec::new();
    let mut bms_count = 0usize;

    let (dir, prefix, music_base, cover_name, info_name) = if options.flat_layout {
        let base = flat_base.unwrap_or_else(|| sanitize_file_name(&song.id));
        (
            out_root.to_path_buf(),
            format!("{base}_"),
            base.clone(),
            format!("{base}_cover.png"),
            format!("{base}_info.json"),
        )
    } else {
        let folder_name = flat_base.unwrap_or_else(|| sanitize_file_name(&song.id));
        (
            out_root.join(folder_name),
            String::new(),
            "music".to_string(),
            "cover.png".to_string(),
            "info.json".to_string(),
        )
    };

    let created_dir = !dir.exists();
    let should_remove_if_empty = !options.flat_layout && created_dir;
    if let Err(e) = fs::create_dir_all(&dir) {
        return SongExportResult {
            id: song.id.clone(),
            title: song.title.clone(),
            output_dir: dir.to_string_lossy().to_string(),
            exported_files,
            bms_count: 0,
            warnings,
            error: Some(format!("출력 폴더 생성 실패: {e}")),
        };
    }

    let need_audio =
        !valid_formats.is_empty() && song.audio_bank_path.is_some() && ffmpeg.is_some();
    // WAV는 태그/커버를 임베딩하지 않으므로 WAV 단독 추출 시 불필요한 번들 오픈·커버 디코딩을 건너뛴다.
    let will_embed_tags = options.embed_tags && valid_formats.iter().any(|f| f != "wav");
    let need_cover = options.include_cover || (will_embed_tags && need_audio);
    let need_charts = options.include_bms || options.include_info;

    // 커버와 차트가 같은 번들에 있으면 1회만 열고 SerializedFile을 공유한다.
    let share_song_bundle = need_cover
        && need_charts
        && song.cover_bundle_path.as_deref() == Some(song.bundle_path.as_str());
    let opened_bundle = if share_song_bundle {
        UnityBundle::open(Path::new(&song.bundle_path)).ok()
    } else {
        None
    };
    let parsed_sf = opened_bundle.as_ref().and_then(|b| {
        let entry = b.main_assets_entry()?;
        let bytes = b.entry_bytes(entry)?;
        SerializedFile::parse(bytes).ok()
    });

    // 1. 커버 PNG (16:9 <곡ID>_jacket)
    let mut cover_png: Option<Vec<u8>> = None;
    if need_cover {
        if let (Some(b), Some(sf)) = (opened_bundle.as_ref(), parsed_sf.as_ref()) {
            cover_png = extract_cover_png_from_sf(b, sf, song.cover_asset_name.as_deref());
        } else if let Some(cb) = song.cover_bundle_path.as_deref() {
            cover_png = extract_cover_png(Path::new(cb), song.cover_asset_name.as_deref());
        }
        if options.include_cover {
            if let Some(ref png_bytes) = cover_png {
                let p = dir.join(&cover_name);
                match write_file_atomic(&p, png_bytes) {
                    Ok(()) => exported_files.push(p.to_string_lossy().to_string()),
                    Err(e) => warnings.push(format!("커버 저장 실패 ({cover_name}): {e}")),
                }
            } else {
                warnings.push("커버 이미지를 찾지 못했습니다.".into());
            }
        }
    }

    // 2. 음원 (<곡ID>.bank 내 FSB5 → FFmpeg)
    if !valid_formats.is_empty() {
        if let Some(bp) = song.audio_bank_path.as_deref() {
            if let Some(ff) = ffmpeg {
                if let Some(fsb) = extract_audio_fsb_from_bank(Path::new(bp)) {
                    match write_audio_formats(
                        &fsb,
                        ff,
                        &dir.join(&music_base),
                        valid_formats,
                        if options.embed_tags { Some(song) } else { None },
                        cover_png.as_deref(),
                    ) {
                        Ok((files, tag_warns)) => {
                            exported_files.extend(files);
                            warnings.extend(tag_warns);
                        }
                        Err(e) => warnings.push(e),
                    }
                } else {
                    warnings.push("FMOD .bank에서 FSB5 헤더를 찾지 못했습니다.".into());
                }
            } else {
                warnings.push("FFmpeg를 찾지 못해 음원 변환을 건너뛰었습니다.".into());
            }
        } else {
            warnings.push("매칭되는 .bank 오디오 파일이 없습니다.".into());
        }
    }

    // 3. 전 난이도 BMS (번들당 1회만 오픈)
    let mut chart_meta = Vec::new();
    if need_charts {
        let preopened = parsed_sf
            .as_ref()
            .map(|sf| (Path::new(&song.bundle_path), sf));
        let loaded = bundle_scanner::load_charts_for_song(song, preopened);
        let mut used = HashSet::new();
        for (slot, res) in song.charts.iter().zip(loaded) {
            match res {
                Ok(chart) => {
                    let bms_out = bms_exporter::to_bms(&chart, Some(&song.title));
                    warnings.extend(
                        bms_out
                            .warnings
                            .iter()
                            .map(|w| format!("차트 '{}': {w}", slot.name)),
                    );
                    if options.include_bms {
                        let base = sanitize_file_name(&slot.name);
                        let mut candidate = format!("{prefix}{base}.bms");
                        let mut dup = 2;
                        while !used.insert(candidate.to_ascii_lowercase()) {
                            candidate = format!("{prefix}{base}_{dup}.bms");
                            dup += 1;
                        }
                        let p = dir.join(&candidate);
                        match write_file_atomic(&p, bms_out.text.as_bytes()) {
                            Ok(()) => {
                                exported_files.push(p.to_string_lossy().to_string());
                                bms_count += 1;
                            }
                            Err(e) => warnings.push(format!("BMS 저장 실패 ({candidate}): {e}")),
                        }
                    }
                    chart_meta.push(serde_json::json!({
                        "name": slot.name,
                        "difficultyLabel": slot.difficulty_label,
                        "initialBpm": chart.initial_bpm,
                        "durationSec": chart.duration_sec,
                        "laneCount": chart.lane_names.len(),
                        "noteCount": chart.notes.len(),
                        "tapCount": chart.tap_count(),
                        "holdCount": chart.hold_count(),
                        "gateCount": chart.gate_count(),
                        "maxMeasure": bms_out.max_measure,
                    }));
                }
                Err(e) => warnings.push(format!("차트 '{}' 로드 실패: {e}", slot.name)),
            }
        }
    }

    let info_only = !options.include_bms && !options.include_cover && valid_formats.is_empty();

    // 4. info.json (다른 산출물이 있거나 info.json 단독 추출일 때만 기록. 음원·채보가 모두 실패했는데 이 파일 때문에 성공으로 보이면 안 된다)
    if options.include_info && (!exported_files.is_empty() || info_only) {
        let info_obj = serde_json::json!({
            "id": song.id,
            "title": song.title,
            "hasCover": song.has_cover,
            "hasAudio": song.has_audio,
            "charts": chart_meta,
        });
        match serde_json::to_string_pretty(&info_obj) {
            Ok(json) => {
                let p = dir.join(&info_name);
                match write_file_atomic(&p, json.as_bytes()) {
                    Ok(()) => exported_files.push(p.to_string_lossy().to_string()),
                    Err(e) => warnings.push(format!("info.json 저장 실패 ({info_name}): {e}")),
                }
            }
            Err(e) => warnings.push(format!("info.json 직렬화 실패: {e}")),
        }
    }

    if exported_files.is_empty() {
        if should_remove_if_empty {
            let _ = fs::remove_dir(&dir);
        }
        return SongExportResult {
            id: song.id.clone(),
            title: song.title.clone(),
            output_dir: dir.to_string_lossy().to_string(),
            exported_files,
            bms_count: 0,
            warnings: warnings.clone(),
            error: Some(if warnings.is_empty() {
                "추출할 파일이 없습니다.".into()
            } else {
                warnings.join("; ")
            }),
        };
    }

    SongExportResult {
        id: song.id.clone(),
        title: song.title.clone(),
        output_dir: dir.to_string_lossy().to_string(),
        exported_files,
        bms_count,
        warnings,
        error: None,
    }
}

pub fn export_batch_with_progress<F>(
    songs: &[SongEntry],
    out_root: &Path,
    options: &ExtractOptions,
    on_progress: F,
) -> ExtractBatchResult
where
    F: Fn(ExportProgress) + Sync,
{
    let started = Instant::now();
    let ffmpeg = find_ffmpeg();
    let valid_formats = normalize_audio_formats(&options.formats);

    // 평탄/폴더 레이아웃 모두 곡 이름을 한 번의 추출 안에서 대소문자 무시로 중복 제거한다.
    let mut flat_names: Vec<Option<String>> = vec![None; songs.len()];
    let mut used = HashSet::new();
    for (i, s) in songs.iter().enumerate() {
        let base = sanitize_file_name(&s.id);
        let mut cand = base.clone();
        let mut n = 2;
        while !used.insert(cand.to_ascii_lowercase()) {
            cand = format!("{base} ({n})");
            n += 1;
        }
        flat_names[i] = Some(cand);
    }

    let total = songs.len();
    let progress_state = Mutex::new((0usize, 0usize, 0usize, Option::<Instant>::None));
    let record_progress = |is_ok: bool| {
        let snapshot = {
            let mut st = progress_state.lock().unwrap_or_else(|e| e.into_inner());
            st.0 += 1;
            if is_ok {
                st.1 += 1;
            } else {
                st.2 += 1;
            }
            let now = Instant::now();
            let due = st.0 >= total
                || match st.3 {
                    None => true,
                    Some(prev) => now.duration_since(prev) >= PROGRESS_INTERVAL,
                };
            if due {
                st.3 = Some(now);
                Some(ExportProgress {
                    completed: st.0,
                    total,
                    succeeded: st.1,
                    failed: st.2,
                })
            } else {
                None
            }
        };
        if let Some(p) = snapshot {
            on_progress(p);
        }
    };

    let run_all = || -> Vec<SongExportResult> {
        songs
            .par_iter()
            .enumerate()
            .map(|(i, s)| {
                let res = export_single_song(
                    s,
                    out_root,
                    options,
                    &valid_formats,
                    ffmpeg.as_deref(),
                    flat_names[i].clone(),
                );
                record_progress(res.error.is_none());
                res
            })
            .collect()
    };

    let worker_count = total.clamp(1, MAX_EXPORT_WORKERS);
    let results: Vec<SongExportResult> = match rayon::ThreadPoolBuilder::new()
        .num_threads(worker_count)
        .build()
    {
        Ok(pool) => pool.install(run_all),
        Err(_) => run_all(),
    };

    let succeeded = results.iter().filter(|r| r.error.is_none()).count();
    let failed = results.len() - succeeded;

    ExtractBatchResult {
        total: results.len(),
        succeeded,
        failed,
        duration_ms: started.elapsed().as_millis(),
        results,
    }
}

#[cfg(test)]
#[allow(dead_code)]
pub fn export_batch(
    songs: &[SongEntry],
    out_root: &Path,
    options: &ExtractOptions,
) -> ExtractBatchResult {
    export_batch_with_progress(songs, out_root, options, |_| {})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_handles_reserved_device_names_case_insensitively() {
        for n in [
            "CON", "prn", "Aux", "nul", "CONIN$", "conout$", "COM1", "com5", "Com9", "LPT1",
            "lpt3", "LPT9",
        ] {
            let s = sanitize_file_name(n);
            assert_ne!(s.to_ascii_uppercase(), n.to_ascii_uppercase(), "{n}");
            assert!(!is_reserved_device_name(&s), "{n} -> {s}");
        }
        assert_eq!(sanitize_file_name("com7.bms"), "com7_.bms");
        assert_eq!(sanitize_file_name("COM10"), "COM10");
        assert_eq!(sanitize_file_name("CONSOLE"), "CONSOLE");
        assert_eq!(sanitize_file_name("a:b?c*"), "a_b_c_");
        assert_eq!(sanitize_file_name("  trailing. . "), "trailing");
        assert_eq!(sanitize_file_name("..."), "untitled");
        assert_eq!(sanitize_file_name(&"가".repeat(200)).chars().count(), 120);
    }

    #[test]
    fn fsb_extract_and_texture_guards_work() {
        assert_eq!(
            extract_audio_fsb_from_bytes(b"FSB5payload".to_vec()),
            Some(b"FSB5payload".to_vec())
        );
        assert_eq!(
            extract_audio_fsb_from_bytes(b"HDR\0FSB5data".to_vec()),
            Some(b"FSB5data".to_vec())
        );
        assert_eq!(extract_audio_fsb_from_bytes(b"NOPE".to_vec()), None);
        assert!(decode_unity_texture(&[0u8; 4], 4096, 4096, 10).is_none());
        assert!(decode_unity_texture(&[0u8; 16], MAX_TEXTURE_DIM + 1, 4, 4).is_none());
        assert_eq!(
            normalize_audio_formats(&["OGG".into(), "ogg".into(), "bogus".into(), " flac ".into()]),
            vec!["ogg", "flac"]
        );
        assert_eq!(
            decode_unity_texture(&[1, 2, 3, 4], 1, 1, 4),
            Some(vec![1, 2, 3, 4])
        );
    }

    #[test]
    fn write_file_atomic_replaces_without_leaving_temp_files() {
        let dir = std::env::temp_dir().join(format!(
            "startrail_atomic_test_{}_{}",
            std::process::id(),
            TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("sample.bms");
        write_file_atomic(&target, b"first").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first");
        write_file_atomic(&target, b"second").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second");
        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn wait_child_with_timeout_kills_hanging_process() {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let child = Command::new("powershell")
                .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 5"])
                .creation_flags(0x08000000)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let started = Instant::now();
            let res = wait_child_with_timeout(child, "테스트 프로세스", Duration::from_millis(200));
            assert!(res.is_err());
            assert!(res.unwrap_err().contains("시간 초과"), "타임아웃 메시지 확인");
            assert!(started.elapsed() < Duration::from_secs(4));
        }
    }
}
