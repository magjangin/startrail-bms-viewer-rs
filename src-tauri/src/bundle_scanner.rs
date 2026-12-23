use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::jackets::ListRow;
use crate::lyrebird;
use crate::mikazuki_parser;
use crate::models::{ChartSlot, ParsedChart, SongEntry};
use crate::titles;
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
    if rest
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("SXGTBIN_"))
    {
        rest = &rest[8..];
    }
    let song_prefix = format!("{song_id}_");
    if rest.len() > song_prefix.len()
        && rest
            .get(..song_prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(&song_prefix))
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

    match UnityBundle::open_assets_only(&bundle_path) {
        Ok(bundle) => {
            if let Some(entry) = bundle.main_assets_entry() {
                if let Some(bytes) = bundle.entry_bytes(entry) {
                    match SerializedFile::parse(bytes) {
                        Ok(sf) => {
                            for obj in &sf.objects {
                                match obj.class_id {
                                    CLASS_TEXT_ASSET => {
                                        if let Some(name) = sf.read_object_name(obj) {
                                            if name
                                                .get(..8)
                                                .is_some_and(|p| p.eq_ignore_ascii_case("SXGTBIN_"))
                                            {
                                                chart_names.push(name);
                                            }
                                        }
                                    }
                                    CLASS_TEXTURE2D => {
                                        if let Some(name) = sf.read_object_name(obj) {
                                            let already_exact = found_cover_name
                                                .as_deref()
                                                .is_some_and(|cur| {
                                                    cur.eq_ignore_ascii_case(&expected_cover)
                                                });
                                            let is_better_cover =
                                                name.eq_ignore_ascii_case(&expected_cover)
                                                    || (!already_exact
                                                        && (found_cover_name.is_none()
                                                            || name
                                                                .to_ascii_lowercase()
                                                                .contains("jacket")));
                                            if is_better_cover {
                                                found_cover_name = Some(name);
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Err(e) => eprintln!(
                            "[startrail] SerializedFile 파싱 실패 ({}): {e}",
                            bundle_path.display()
                        ),
                    }
                }
            }
        }
        Err(e) => eprintln!(
            "[startrail] 번들 스캔 실패 ({}): {e}",
            bundle_path.display()
        ),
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
        row: ListRow::default(),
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
        // 배너·아이콘처럼 이름 모양만 곡 번들과 같은 화면 자료는 채보도 음원도 없다.
        .filter(|song| !song.charts.is_empty() || song.has_audio)
        .collect();
    titles::apply(&mut songs, &game_root.join("Sixtar Gate STARTRAIL_Data"), scan_dir);

    songs.sort_by(|a, b| {
        a.title
            .to_ascii_lowercase()
            .cmp(&b.title.to_ascii_lowercase())
    });

    Ok((songs, bundle_count))
}

pub fn read_text_assets_from_sf(
    sf: &SerializedFile<'_>,
    asset_names: &[&str],
) -> HashMap<String, String> {
    let wanted: HashSet<String> = asset_names
        .iter()
        .map(|n| n.to_ascii_lowercase())
        .collect();
    let mut found = HashMap::with_capacity(wanted.len());
    if wanted.is_empty() {
        return found;
    }

    for obj in sf.objects_of_class(CLASS_TEXT_ASSET) {
        let Ok(val) = sf.read_object(obj) else {
            continue;
        };
        let Some(name) = val.get("m_Name").and_then(AssetValue::as_str) else {
            continue;
        };
        let key = name.to_ascii_lowercase();
        if wanted.contains(&key) && !found.contains_key(&key) {
            if let Some(script) = val.get("m_Script").and_then(AssetValue::as_text_bytes) {
                found.insert(key, String::from_utf8_lossy(script).to_string());
                if found.len() == wanted.len() {
                    break;
                }
            }
        }
    }
    found
}

#[cfg(test)]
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
    let mut map = read_text_assets_from_sf(&sf, &[asset_name]);
    Ok(map.remove(&asset_name.to_ascii_lowercase()))
}

fn decode_chart(raw: &str) -> String {
    if lyrebird::looks_encrypted(raw) {
        lyrebird::decrypt(raw)
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
pub fn load_chart(song: &SongEntry, slot: &ChartSlot) -> Result<ParsedChart, String> {
    let raw = read_text_asset(Path::new(&slot.bundle_path), &slot.name)?
        .ok_or_else(|| format!("STARTRAIL 차트 '{}'를 찾을 수 없습니다.", slot.name))?;
    Ok(mikazuki_parser::parse(
        &song.id,
        &slot.name,
        &decode_chart(&raw),
    ))
}

/// 한 곡의 모든 차트를 번들당 최대 1회만 열어 로드한다.
/// 이미 열어 둔 `(경로, SerializedFile)`이 있으면 해당 번들은 재오픈/재파싱하지 않는다.
pub fn load_charts_for_song(
    song: &SongEntry,
    preopened_sf: Option<(&Path, &SerializedFile<'_>)>,
) -> Vec<Result<ParsedChart, String>> {
    let mut results: Vec<Option<Result<ParsedChart, String>>> = vec![None; song.charts.len()];
    let mut by_bundle: HashMap<&str, Vec<(usize, &ChartSlot)>> = HashMap::new();

    for (idx, slot) in song.charts.iter().enumerate() {
        by_bundle
            .entry(slot.bundle_path.as_str())
            .or_default()
            .push((idx, slot));
    }

    for (bundle_str, slots) in by_bundle {
        let bundle_path = Path::new(bundle_str);
        let names: Vec<&str> = slots.iter().map(|(_, s)| s.name.as_str()).collect();

        let assets_res = if let Some((open_path, sf)) = preopened_sf {
            if open_path == bundle_path {
                Ok(read_text_assets_from_sf(sf, &names))
            } else {
                open_and_read_text_assets(bundle_path, &names)
            }
        } else {
            open_and_read_text_assets(bundle_path, &names)
        };

        match assets_res {
            Ok(assets) => {
                let texts: Vec<(usize, &ChartSlot, Option<String>)> = slots
                    .into_iter()
                    .map(|(idx, slot)| {
                        let raw = assets.get(&slot.name.to_ascii_lowercase());
                        (idx, slot, raw.map(|r| decode_chart(r)))
                    })
                    .collect();
                // BPM 구간이 깨진 채보는 같은 곡 다른 난이도의 구간을 빌린다
                let healthy = texts
                    .iter()
                    .filter_map(|(_, _, text)| text.as_deref())
                    .find(|text| !mikazuki_parser::has_broken_tempo(text));
                for (idx, slot, text) in &texts {
                    results[*idx] = Some(match (text, healthy) {
                        (Some(text), Some(sibling)) if mikazuki_parser::has_broken_tempo(text) => {
                            let fixed = mikazuki_parser::borrow_tempo(text, sibling);
                            Ok(mikazuki_parser::parse(&song.id, &slot.name, &fixed))
                        }
                        (Some(text), _) => Ok(mikazuki_parser::parse(&song.id, &slot.name, text)),
                        (None, _) => {
                            Err(format!("STARTRAIL 차트 '{}'를 찾을 수 없습니다.", slot.name))
                        }
                    });
                }
            }
            Err(e) => {
                for (idx, _) in slots {
                    results[idx] = Some(Err(e.clone()));
                }
            }
        }
    }

    results
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            r.unwrap_or_else(|| {
                Err(format!(
                    "STARTRAIL 차트 '{}'를 로드하지 못했습니다.",
                    song.charts[i].name
                ))
            })
        })
        .collect()
}

fn open_and_read_text_assets(
    bundle_path: &Path,
    asset_names: &[&str],
) -> Result<HashMap<String, String>, String> {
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
    Ok(read_text_assets_from_sf(&sf, asset_names))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_difficulty_label_handles_multibyte_utf8() {
        assert_eq!(format_difficulty_label("곡아이디", "가나다라마바사"), "가나다라마바사");
        assert_eq!(
            format_difficulty_label("테스트", "SXGTBIN_테스트_한글난이도"),
            "한글난이도"
        );
        assert_eq!(format_difficulty_label("song", "SXGTBIN_song_05_Q"), "05_Q");
    }
}
