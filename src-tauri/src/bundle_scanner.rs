use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::lyrebird;
use crate::mikazuki_parser;
use crate::models::{ChartSlot, ParsedChart, SongEntry};
use crate::unity_bundle::{
    AssetValue, SerializedFile, UnityBundle, CLASS_TEXTURE2D, CLASS_TEXT_ASSET,
};

pub const DEFAULT_GAME_ROOT: &str = r"H:\steam\steamapps\common\Sixtar Gate STARTRAIL";

pub fn get_default_game_root() -> String {
    DEFAULT_GAME_ROOT.to_string()
}

/// 사용자가 하위 폴더(`StandaloneWindows64`, `StreamingAssets` 등)를 선택해도 게임 루트를 추정
pub fn normalize_game_root(input: Option<&str>) -> String {
    let raw = input.unwrap_or("").trim();
    if raw.is_empty() {
        return get_default_game_root();
    }
    let p = PathBuf::from(raw);
    if p.join("Sixtar Gate STARTRAIL_Data").is_dir() {
        return p.to_string_lossy().to_string();
    }
    for anc in p.ancestors().skip(1).take(5) {
        if anc.join("Sixtar Gate STARTRAIL_Data").is_dir() {
            return anc.to_string_lossy().to_string();
        }
    }
    raw.to_string()
}

fn format_difficulty_label(song_id: &str, chart_name: &str) -> String {
    let mut rest = chart_name;
    if rest.len() > 8 && rest[..8].eq_ignore_ascii_case("SXGTBIN_") {
        rest = &rest[8..];
    }
    let song_prefix = format!("{song_id}_");
    if rest.len() > song_prefix.len()
        && rest[..song_prefix.len()].eq_ignore_ascii_case(&song_prefix)
    {
        rest = &rest[song_prefix.len()..];
    }
    if rest.is_empty() {
        chart_name.to_string()
    } else {
        rest.to_string()
    }
}

fn difficulty_rank(name: &str) -> u8 {
    let u = name.to_ascii_uppercase();
    if u.contains("COMET") || u.contains("_EZ") || u.contains("_EASY") {
        0
    } else if u.contains("NOVA") && !u.contains("SUPERNOVA") {
        1
    } else if u.contains("SUPERNOVA") {
        2
    } else if u.contains("QUASAR") {
        3
    } else if u.contains("STARLIGHT") {
        4
    } else {
        5
    }
}

fn inspect_startrail_bundle(
    song_id: String,
    bundle_path: PathBuf,
    sa_dir: &Path,
) -> Option<SongEntry> {
    let bundle_str = bundle_path.to_string_lossy().to_string();
    let expected_cover = format!("{song_id}_jacket");
    let bank_path = sa_dir.join(format!("{song_id}.bank"));
    let audio_bank_path = if bank_path.is_file() {
        Some(bank_path.to_string_lossy().to_string())
    } else {
        None
    };

    let mut chart_names: Vec<String> = Vec::new();
    let mut found_cover_name: Option<String> = None;

    if let Ok(bundle) = UnityBundle::open_assets_only(&bundle_path) {
        if let Some(entry) = bundle.main_assets_entry() {
            if let Some(bytes) = bundle.entry_bytes(entry) {
                if let Ok(sf) = SerializedFile::parse(bytes) {
                    for obj in &sf.objects {
                        match obj.class_id {
                            CLASS_TEXT_ASSET => {
                                if let Some(name) = sf.read_object_name(obj) {
                                    if name.len() >= 8
                                        && name[..8].eq_ignore_ascii_case("SXGTBIN_")
                                    {
                                        chart_names.push(name);
                                    }
                                }
                            }
                            CLASS_TEXTURE2D => {
                                if let Some(name) = sf.read_object_name(obj) {
                                    if name.eq_ignore_ascii_case(&expected_cover) {
                                        found_cover_name = Some(name);
                                    } else if found_cover_name.is_none()
                                        || name.to_ascii_lowercase().contains("jacket")
                                    {
                                        found_cover_name = Some(name);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    chart_names.sort_by(|a, b| {
        difficulty_rank(a)
            .cmp(&difficulty_rank(b))
            .then_with(|| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()))
    });

    let charts: Vec<ChartSlot> = chart_names
        .into_iter()
        .map(|name| ChartSlot {
            difficulty_label: format_difficulty_label(&song_id, &name),
            name,
            bundle_path: bundle_str.clone(),
        })
        .collect();

    let has_cover = found_cover_name.is_some();
    let has_audio = audio_bank_path.is_some();

    Some(SongEntry {
        id: song_id.clone(),
        title: song_id,
        bundle_path: bundle_str.clone(),
        charts,
        cover_bundle_path: if has_cover { Some(bundle_str) } else { None },
        cover_asset_name: found_cover_name.or(Some(expected_cover)),
        audio_bank_path,
        has_cover,
        has_audio,
    })
}

pub fn scan_songs(game_root: &Path) -> Result<(Vec<SongEntry>, usize), String> {
    if !game_root.is_dir() {
        return Err(format!(
            "게임 폴더가 존재하지 않습니다: {}",
            game_root.display()
        ));
    }

    let sa_dir = game_root
        .join("Sixtar Gate STARTRAIL_Data")
        .join("StreamingAssets");
    let aa_dir = sa_dir.join("aa").join("StandaloneWindows64");
    let scan_dir = if aa_dir.is_dir() {
        aa_dir.as_path()
    } else {
        game_root
    };

    let mut targets: Vec<(String, PathBuf)> = Vec::new();
    let entries = fs::read_dir(scan_dir)
        .map_err(|e| format!("번들 폴더 읽기 실패 ({}): {e}", scan_dir.display()))?;

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = fname.to_ascii_lowercase();
        if !lower.ends_with(".bundle") {
            continue;
        }
        let Some(idx) = lower.find("_assets_all_") else {
            continue;
        };
        if idx == 0 {
            continue;
        }
        let song_id = fname[..idx].to_string();
        let id_lower = song_id.to_ascii_lowercase();
        if id_lower.starts_with("adventure_")
            || id_lower.starts_with("localization")
            || id_lower.starts_with("common")
        {
            continue;
        }
        targets.push((song_id, path));
    }

    let bundle_count = targets.len();
    if bundle_count == 0 {
        return Ok((Vec::new(), 0));
    }

    let mut songs: Vec<SongEntry> = targets
        .into_par_iter()
        .filter_map(|(song_id, path)| inspect_startrail_bundle(song_id, path, &sa_dir))
        .collect();

    songs.sort_by(|a, b| {
        a.title
            .to_ascii_lowercase()
            .cmp(&b.title.to_ascii_lowercase())
    });

    Ok((songs, bundle_count))
}

pub fn read_text_asset(bundle_path: &Path, asset_name: &str) -> Result<Option<String>, String> {
    let bundle = UnityBundle::open_assets_only(bundle_path)?;
    let entry = bundle.main_assets_entry().ok_or_else(|| {
        format!(
            "SerializedFile 엔트리를 찾지 못했습니다: {}",
            bundle_path.display()
        )
    })?;
    let bytes = bundle
        .entry_bytes(entry)
        .ok_or_else(|| format!("번들 엔트리 바이트 읽기 실패: {}", bundle_path.display()))?;
    let sf = SerializedFile::parse(bytes)?;

    for obj in sf.objects_of_class(CLASS_TEXT_ASSET) {
        let Ok(val) = sf.read_object(obj) else {
            continue;
        };
        let Some(name) = val.get("m_Name").and_then(AssetValue::as_str) else {
            continue;
        };
        if name.eq_ignore_ascii_case(asset_name) {
            if let Some(script) = val.get("m_Script").and_then(AssetValue::as_text_bytes) {
                return Ok(Some(String::from_utf8_lossy(script).to_string()));
            }
        }
    }
    Ok(None)
}

pub fn load_chart(song: &SongEntry, slot: &ChartSlot) -> Result<ParsedChart, String> {
    let raw = read_text_asset(Path::new(&slot.bundle_path), &slot.name)?
        .ok_or_else(|| format!("STARTRAIL 차트 '{}'를 찾을 수 없습니다.", slot.name))?;
    let plain = if lyrebird::looks_encrypted(&raw) {
        lyrebird::decrypt(&raw)
    } else {
        raw
    };
    Ok(mikazuki_parser::parse(&song.id, &slot.name, &plain))
}
