mod bms_exporter;
mod bundle_scanner;
mod ffmpeg_runner;
mod jackets;
mod lyrebird;
mod media_exporter;
mod mikazuki_parser;
mod models;
mod startrail_lane;
mod texture_png;
mod titles;
mod unity_bundle;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager, State};

use models::{
    ChartViewItem, ExtractBatchResult, ExtractOptions, IndexResponse, SongDetailResponse, SongEntry,
};

struct AppState {
    songs_by_id: Mutex<HashMap<String, SongEntry>>,
}

#[tauri::command(async)]
fn get_default_paths() -> (String, Option<String>) {
    let ff = ffmpeg_runner::find().map(|p| p.to_string_lossy().to_string());
    (bundle_scanner::get_default_game_root(), ff)
}

#[tauri::command]
async fn load_library(
    state: State<'_, AppState>,
    path: Option<String>,
) -> Result<IndexResponse, String> {
    let root_str = bundle_scanner::normalize_game_root(path.as_deref());
    let root_clone = root_str.clone();

    let (songs, bundle_count, duration_ms) = tauri::async_runtime::spawn_blocking(move || {
        let started = Instant::now();
        let dir = PathBuf::from(&root_clone);
        let (songs, bundle_count) = bundle_scanner::scan_songs(&dir)?;
        let elapsed = started.elapsed().as_millis();
        Ok::<_, String>((songs, bundle_count, elapsed))
    })
    .await
    .map_err(|e| format!("인덱싱 스레드 오류: {e}"))??;

    let total_songs = songs.len();
    let total_charts: usize = songs.iter().map(|s| s.charts.len()).sum();
    let cover_songs = songs.iter().filter(|s| s.has_cover).count();
    let audio_songs = songs.iter().filter(|s| s.has_audio).count();

    {
        let mut map = state.songs_by_id.lock().unwrap_or_else(|e| e.into_inner());
        map.clear();
        for s in &songs {
            map.insert(s.id.clone(), s.clone());
        }
    }

    Ok(IndexResponse {
        game_root: root_str,
        bundle_count,
        total_songs,
        total_charts,
        cover_songs,
        audio_songs,
        duration_ms,
        songs,
    })
}

#[tauri::command]
async fn load_song_detail(
    state: State<'_, AppState>,
    id: String,
) -> Result<SongDetailResponse, String> {
    let song = {
        let map = state.songs_by_id.lock().unwrap_or_else(|e| e.into_inner());
        map.get(&id)
            .cloned()
            .ok_or_else(|| format!("곡을 찾을 수 없습니다: {id}"))?
    };

    tauri::async_runtime::spawn_blocking(move || {
        let started = Instant::now();

        let same_bundle = song.cover_bundle_path.as_deref() == Some(song.bundle_path.as_str());
        let opened_bundle = if same_bundle {
            unity_bundle::UnityBundle::open(Path::new(&song.bundle_path)).ok()
        } else {
            None
        };
        let parsed_sf = opened_bundle.as_ref().and_then(|b| {
            let entry = b.main_assets_entry()?;
            let bytes = b.entry_bytes(entry)?;
            unity_bundle::SerializedFile::parse(bytes).ok()
        });

        let cover_data_url = if let (Some(b), Some(sf)) = (opened_bundle.as_ref(), parsed_sf.as_ref())
        {
            media_exporter::extract_cover_png_from_sf(b, sf, song.cover_asset_name.as_deref())
                .map(|png| media_exporter::cover_to_data_url(&png))
        } else {
            song.cover_bundle_path.as_deref().and_then(|bp| {
                media_exporter::extract_cover_png(Path::new(bp), song.cover_asset_name.as_deref())
                    .map(|png| media_exporter::cover_to_data_url(&png))
            })
        };

        let preopened = parsed_sf
            .as_ref()
            .map(|sf| (Path::new(&song.bundle_path), sf));
        let loaded_charts = bundle_scanner::load_charts_for_song(&song, preopened);

        let mut charts = Vec::with_capacity(song.charts.len());
        let mut chart_errors = Vec::new();
        for (slot, res) in song.charts.iter().zip(loaded_charts) {
            let parsed = match res {
                Ok(v) => v,
                Err(e) => {
                    chart_errors.push(format!("{}: {e}", slot.name));
                    continue;
                }
            };
            let bms = bms_exporter::to_bms(&parsed, Some(&song.title));
            charts.push(ChartViewItem {
                name: slot.name.clone(),
                difficulty_label: slot.difficulty_label.clone(),
                initial_bpm: parsed.initial_bpm,
                duration_sec: parsed.duration_sec,
                lane_count: parsed.lane_names.len(),
                note_count: parsed.notes.len(),
                tap_count: parsed.tap_count(),
                hold_count: parsed.hold_count(),
                gate_count: parsed.gate_count(),
                bpm_change_count: parsed.bpm_events.len().saturating_sub(1),
                max_measure: bms.max_measure,
                channel_counts: bms.channel_counts,
                bms_text: bms.text,
                raw_preview_text: parsed.raw_preview_text,
                bms_warnings: bms.warnings,
            });
        }

        Ok(SongDetailResponse {
            id: song.id,
            cover_data_url,
            charts,
            chart_errors,
            load_ms: started.elapsed().as_millis(),
        })
    })
    .await
    .map_err(|e| format!("곡 로드 스레드 오류: {e}"))?
}

#[tauri::command]
async fn export_songs(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<String>,
    output_dir: String,
    options: ExtractOptions,
) -> Result<ExtractBatchResult, String> {
    let songs: Vec<SongEntry> = {
        let map = state.songs_by_id.lock().unwrap_or_else(|e| e.into_inner());
        let mut seen = std::collections::HashSet::with_capacity(ids.len());
        ids.iter()
            .filter(|u| seen.insert(u.as_str()))
            .filter_map(|u| map.get(u).cloned())
            .collect()
    };
    if songs.is_empty() {
        return Err("추출할 곡이 없습니다.".into());
    }
    let out_trimmed = output_dir.trim();
    if out_trimmed.is_empty() {
        return Err("저장 폴더를 지정하세요.".into());
    }
    let out_path = PathBuf::from(out_trimmed);

    tauri::async_runtime::spawn_blocking(move || {
        media_exporter::export_batch_with_progress(&songs, &out_path, &options, |p| {
            let _ = app.emit("export-progress", p);
        })
    })
    .await
    .map_err(|e| format!("추출 스레드 오류: {e}"))
}

#[tauri::command(async)]
fn save_text_file(path: String, content: String) -> Result<usize, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("저장 경로가 비어 있습니다.".into());
    }
    let bytes = content.as_bytes();
    media_exporter::write_file_atomic(Path::new(trimmed), bytes)
        .map_err(|e| format!("파일 저장 실패: {e}"))?;
    Ok(bytes.len())
}

#[tauri::command(async)]
fn open_folder(path: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("폴더 경로가 비어 있습니다.".into());
    }
    let p = Path::new(trimmed);
    if !p.is_dir() {
        return Err(format!("폴더가 존재하지 않습니다: {trimmed}"));
    }
    Command::new("explorer")
        .arg(p)
        .spawn()
        .map_err(|e| format!("탐색기 실행 실패: {e}"))?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState {
            songs_by_id: Mutex::new(HashMap::new()),
        })
        .register_asynchronous_uri_scheme_protocol(jackets::SCHEME, {
            let loader = jackets::JacketLoader::new("startrail");
            move |context, request, responder| {
                let state = context.app_handle().state::<AppState>();
                jackets::serve(&loader, &request, responder, |id| {
                    let songs = state.songs_by_id.lock().unwrap_or_else(|e| e.into_inner());
                    songs.get(id)?.row.jacket.clone()
                });
            }
        })
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            get_default_paths,
            load_library,
            load_song_detail,
            export_songs,
            save_text_file,
            open_folder
        ])
        .run(tauri::generate_context!())
        .expect("STARTRAIL BMS Viewer RS 실행 중 오류가 발생했습니다.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{BpmEvent, NoteKind, ParsedChart, ParsedNote};

    fn encrypt_lyrebird_for_test(plain: &str) -> String {
        let rev: String = plain.chars().rev().collect();
        let ascii: String = rev
            .bytes()
            .map(|b| format!("{b}X"))
            .collect();
        let pad_len = (8 - (ascii.len() % 8)) % 8;
        let padded = format!("{ascii}{}", "F".repeat(pad_len));
        let chars: Vec<char> = padded.chars().collect();
        let mut out = String::with_capacity(chars.len());
        for chunk in chars.chunks(8) {
            for &c in chunk.iter().rev() {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn test_lyrebird_decrypter_roundtrip_and_plaintext() {
        assert!(!lyrebird::looks_encrypted("#MKV::10000\n#BPM 150"));
        let plain = "#MKV::10000\n#TPO::VAL:0\n#LNE::UID:1/LID:LANE_LL\n#ARB::BPM:175/LEN:[192,48]\n";
        let enc = encrypt_lyrebird_for_test(plain);
        assert!(lyrebird::looks_encrypted(&enc));
        let dec = lyrebird::decrypt(&enc);
        assert_eq!(dec, plain);
    }

    #[test]
    fn test_mikazuki_parser_and_bms_export() {
        let text = "\
#MKV::10000
#TPO::VAL:0
#LNE::UID:u1/LID:LANE_LL
#LNE::UID:u2/LID:LANE_LT
#LNE::UID:u3/LID:LANE_GATE
#LNE::UID:u4/LID:GateMarker
#LNE::UID:u5/LID:LANE_RT
#LNE::UID:u6/LID:LANE_R
#LNE::UID:u7/LID:LANE_RR
#ARB::BPM:175/LEN:[192,48]
#NOT::PTR:u1/VAL:[0,4]/LNK:0
#NOT::PTR:u2/VAL:[1,4]/LNK:1
#NOT::PTR:u2/VAL:[3,4]/LNK:2
#NOT::PTR:u3/VAL:[2,4]/LNK:1
#NOT::PTR:u3/VAL:[4,4]/LNK:2
#NOT::PTR:u4/VAL:[0,4]/LNK:0
#ARB::BPM:200/LEN:[192,48]
#NOT::PTR:u7/VAL:[0,4]/LNK:0
";
        let chart = mikazuki_parser::parse("st_001", "SXGTBIN_st_001_Quasar", text);
        assert_eq!(chart.initial_bpm, 175.0);
        assert_eq!(chart.bpm_events.len(), 2);
        assert_eq!(chart.lane_names.len(), 7);
        assert_eq!(chart.tap_count(), 2); // u1, u7
        assert_eq!(chart.hold_count(), 2); // u2, u3(가운데 건반)
        assert_eq!(chart.gate_count(), 1); // u4(GateMarker, 게이트 열림)

        let bms = bms_exporter::to_bms(&chart, Some("STARTRAIL Test"));
        assert!(bms.text.contains("#TITLE STARTRAIL Test [SXGTBIN_st_001_Quasar]"));
        assert!(bms.text.contains("#SUBTITLE Startrail"));
        assert!(bms.text.contains("#BPM 175"));
        assert!(bms.text.contains("#BPM01 200"));
        assert!(bms.text.contains("#BMSEDITER_PROFILE startrail"));
        assert!(bms.text.contains("#WAV04 gate_start.wav"));
        assert!(bms.text.contains("#WAV05 gate_end.wav"));
        assert!(bms.text.contains("#00016:01")); // LL
        assert!(bms.text.contains("#00014:")); // LT 홀드
        assert!(bms.text.contains("#00018:04")); // 게이트 열림
        assert!(bms.text.contains("#00108:01"));
        assert!(bms.text.contains("#00113:01")); // RR
        // 채널별 개수는 건반 노트만 센다 (게이트 열림은 gate_count)
        assert_eq!(bms.channel_counts.values().sum::<usize>(), 4);
    }

    #[test]
    fn test_parsed_chart_counts_and_bms() {
        let notes = vec![
            ParsedNote {
                time_sec: 0.0,
                end_time_sec: 0.0,
                measure_beat: 0.0,
                end_measure_beat: 0.0,
                lane_name: "Lane1".into(),
                kind: NoteKind::Tap,
            },
            ParsedNote {
                time_sec: 0.5,
                end_time_sec: 1.5,
                measure_beat: 0.25,
                end_measure_beat: 0.75,
                lane_name: "Lane4".into(),
                kind: NoteKind::Hold,
            },
        ];
        let chart = ParsedChart {
            song_id: "st_001".into(),
            chart_name: "10_V".into(),
            initial_bpm: 175.0,
            duration_sec: 2.0,
            lane_names: vec!["Lane1".into(), "Lane2".into(), "Lane3".into(), "Lane4".into()],
            notes,
            bpm_events: vec![BpmEvent {
                time_sec: 0.0,
                measure_beat: 0.0,
                bpm: 175.0,
            }],
            raw_preview_text: "raw".into(),
        };

        assert_eq!(chart.tap_count(), 1);
        assert_eq!(chart.hold_count(), 1);
        let bms = bms_exporter::to_bms(&chart, Some("STARTRAIL Test"));
        assert!(bms.text.contains("#TITLE STARTRAIL Test [10_V]"));
        assert!(bms.text.contains("#BPM 175"));
    }

    #[test]
    fn test_real_startrail_game_folder_scan_and_decode() {
        let root_str = bundle_scanner::get_default_game_root();
        let root = Path::new(&root_str);
        if !root.is_dir() {
            println!("Skipping real STARTRAIL test: directory not found ({root_str})");
            return;
        }

        let t0 = Instant::now();
        let (songs, bundle_count) = bundle_scanner::scan_songs(root).unwrap();
        let elapsed_ms = t0.elapsed().as_millis();
        let total_charts: usize = songs.iter().map(|s| s.charts.len()).sum();
        let cover_cnt = songs.iter().filter(|s| s.has_cover).count();
        let audio_cnt = songs.iter().filter(|s| s.has_audio).count();

        println!(
            "[STARTRAIL RS 실측] 경로: {root_str}\n  번들 {}개 스캔 → 총 {}곡, 차트 {}개, 커버 {}곡, 음원(.bank) {}곡 — {} ms",
            bundle_count,
            songs.len(),
            total_charts,
            cover_cnt,
            audio_cnt,
            elapsed_ms
        );
        assert!(!songs.is_empty(), "STARTRAIL 곡이 1곡 이상 발견되어야 합니다.");
        assert!(total_charts > 0, "SXGTBIN_* 차트가 1개 이상 발견되어야 합니다.");

        let sample = songs
            .iter()
            .find(|s| s.has_cover && s.has_audio && !s.charts.is_empty())
            .or_else(|| songs.iter().find(|s| !s.charts.is_empty()))
            .expect("샘플 곡 없음");

        let t1 = Instant::now();
        let chart = bundle_scanner::load_chart(sample, &sample.charts[0]).unwrap();
        let bms = bms_exporter::to_bms(&chart, Some(&sample.title));
        assert!(bms.text.contains("#TITLE"));
        assert!(bms.text.contains("#BMSEDITER_PROFILE startrail"));

        let cover_len = sample
            .cover_bundle_path
            .as_deref()
            .and_then(|bp| {
                media_exporter::extract_cover_png(Path::new(bp), sample.cover_asset_name.as_deref())
            })
            .map(|b| b.len())
            .unwrap_or(0);

        let audio_len = sample
            .audio_bank_path
            .as_deref()
            .and_then(|bp| media_exporter::extract_audio_fsb_from_bank(Path::new(bp)))
            .map(|b| b.len())
            .unwrap_or(0);

        println!(
            "[STARTRAIL RS 샘플] '{}' / '{}' (BPM {}, 노트 {}, 탭 {}, 홀드 {}, 게이트 {}, BMS {}바이트, 커버 PNG {}바이트, 오디오 FSB5 {}바이트) — {} ms",
            sample.title,
            sample.charts[0].name,
            chart.initial_bpm,
            chart.notes.len(),
            chart.tap_count(),
            chart.hold_count(),
            chart.gate_count(),
            bms.text.len(),
            cover_len,
            audio_len,
            t1.elapsed().as_millis()
        );
        assert!(bms.text.len() > 100);
        if sample.has_cover {
            assert!(cover_len > 0, "커버 PNG 디코딩 실패: {}", sample.id);
        }
        if sample.has_audio {
            assert!(audio_len > 0, "오디오 .bank FSB5 추출 실패: {}", sample.id);
        }
    }
}
