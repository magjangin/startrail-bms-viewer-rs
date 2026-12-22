use std::collections::HashMap;

use crate::models::{BpmEvent, NoteKind, ParsedChart, ParsedNote};
use crate::startrail_lane::{role_of, LaneRole};

/// Sixtar Gate: STARTRAIL 공용 Mikazuki (`#MKV::10000`) 차트 파서.
pub fn parse(song_id: &str, chart_name: &str, text: &str) -> ParsedChart {
    let text = text.trim_start_matches('\u{FEFF}');
    let mut lanes: Vec<(String, String)> = Vec::new();
    let mut lane_index_by_uid: HashMap<String, usize> = HashMap::new();

    let mut offset_sec: f64 = 0.0;
    let mut current_time_sec: f64 = 0.0;
    let mut current_beat: f64 = 0.0; // 1.0 = 4/4 한 마디 (4분음표 4개)
    let mut current_bpm: f64 = 120.0;
    let mut initial_bpm: f64 = 0.0;
    let mut area_len_beats: f64 = 1.0;

    let mut bpm_events: Vec<BpmEvent> = Vec::new();
    let mut notes: Vec<ParsedNote> = Vec::new();
    let mut active_holds: HashMap<usize, (f64, f64, String, NoteKind)> = HashMap::new();
    let mut decoration_end_sec: f64 = 0.0;

    for raw_line in text.split('\n') {
        let line = raw_line.trim_end_matches('\r').trim();
        if line.is_empty() {
            continue;
        }

        if let Some(rest) = line.strip_prefix("#TPO::VAL:") {
            if let Ok(val) = rest.trim().parse::<f64>() {
                let sec = val / 1000.0;
                if val.is_finite() && sec.is_finite() {
                    offset_sec = sec;
                }
            }
        } else if line.starts_with("#LNE::") {
            let uid = extract_token(line, "UID:");
            let lid = extract_token(line, "LID:");
            if uid.is_empty() {
                continue;
            }
            let idx = lanes.len();
            let display_lid = if lid.is_empty() {
                uid.to_string()
            } else {
                lid.to_string()
            };
            lanes.push((uid.to_string(), display_lid));
            lane_index_by_uid.insert(uid.to_string(), idx);
        } else if line.starts_with("#ARB::") {
            if !bpm_events.is_empty() {
                let next_beat = current_beat + area_len_beats;
                let next_time = current_time_sec + area_len_beats * (240.0 / current_bpm);
                if next_beat.is_finite() && next_time.is_finite() {
                    current_beat = next_beat;
                    current_time_sec = next_time;
                }
            }

            let bpm_str = extract_token(line, "BPM:");
            if let Ok(bpm) = bpm_str.parse::<f64>() {
                if bpm.is_finite() && bpm > 0.0 && (240.0 / bpm).is_finite() {
                    if initial_bpm <= 0.0 {
                        initial_bpm = bpm;
                    }
                    let ev_time = offset_sec + current_time_sec;
                    if ev_time.is_finite()
                        && (bpm_events.is_empty() || (bpm - current_bpm).abs() > 0.001)
                    {
                        bpm_events.push(BpmEvent {
                            time_sec: ev_time,
                            measure_beat: current_beat,
                            bpm,
                        });
                    }
                    current_bpm = bpm;
                }
            }

            if let Some((num, den)) = extract_bracket_pair(line, "LEN:[") {
                if den > 0.0 {
                    let next_len = (num / den) / 4.0;
                    area_len_beats = if next_len.is_finite() && next_len > 0.0 {
                        next_len
                    } else {
                        1.0
                    };
                }
            }
        } else if line.starts_with("#NOT::") {
            let ptr = extract_token(line, "PTR:");
            let Some(&lane_idx) = lane_index_by_uid.get(ptr) else {
                continue;
            };

            let Some((beat_idx, beat_split)) = extract_bracket_pair(line, "VAL:[") else {
                continue;
            };
            if beat_split <= 0.0 {
                continue;
            }

            let beat_in_area = (beat_idx / beat_split) / 4.0;
            let abs_beat = current_beat + beat_in_area;
            let abs_time =
                offset_sec + current_time_sec + (beat_idx / beat_split) * (60.0 / current_bpm);
            if !abs_beat.is_finite() || !abs_time.is_finite() {
                continue;
            }

            let lnk: i32 = extract_token(line, "LNK:").parse().unwrap_or(0);
            let lane_name = lanes[lane_idx].1.clone();
            let role = role_of(&lane_name);
            if role == LaneRole::Decoration {
                // 마디선·연출 마커는 노트가 아니다. 곡 길이를 잴 때만 쓴다.
                decoration_end_sec = decoration_end_sec.max(abs_time);
                continue;
            }
            let kind = if role == LaneRole::GateOpen {
                NoteKind::Gate
            } else if lnk > 0 {
                NoteKind::Hold
            } else {
                NoteKind::Tap
            };

            if lnk == 1 {
                if let Some((start_time, start_beat, start_lane, start_kind)) =
                    active_holds.insert(lane_idx, (abs_time, abs_beat, lane_name, kind))
                {
                    push_unclosed_hold(&mut notes, start_time, start_beat, start_lane, start_kind);
                }
            } else if lnk == 2 {
                if let Some((start_time, start_beat, start_lane, start_kind)) =
                    active_holds.remove(&lane_idx)
                {
                    let resolved_kind = if start_kind == NoteKind::Gate {
                        NoteKind::Gate
                    } else {
                        NoteKind::Hold
                    };
                    notes.push(ParsedNote {
                        time_sec: start_time,
                        end_time_sec: start_time.max(abs_time),
                        measure_beat: start_beat,
                        end_measure_beat: start_beat.max(abs_beat),
                        lane_name: start_lane,
                        kind: resolved_kind,
                    });
                } else {
                    notes.push(ParsedNote {
                        time_sec: abs_time,
                        end_time_sec: abs_time,
                        measure_beat: abs_beat,
                        end_measure_beat: abs_beat,
                        lane_name,
                        kind,
                    });
                }
            } else {
                notes.push(ParsedNote {
                    time_sec: abs_time,
                    end_time_sec: abs_time,
                    measure_beat: abs_beat,
                    end_measure_beat: abs_beat,
                    lane_name,
                    kind,
                });
            }
        }
    }

    // 짝이 안 닫힌 홀드 시작 노트 방어 처리
    for (start_time, start_beat, start_lane, start_kind) in active_holds.into_values() {
        push_unclosed_hold(&mut notes, start_time, start_beat, start_lane, start_kind);
    }

    notes.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
    let duration_sec = if notes.is_empty() {
        current_time_sec
    } else {
        notes
            .iter()
            .map(|n| n.end_time_sec)
            .fold(decoration_end_sec, f64::max)
    };
    let duration_sec = if duration_sec.is_finite() {
        duration_sec
    } else {
        0.0
    };
    if !initial_bpm.is_finite() || initial_bpm <= 0.0 {
        initial_bpm = 120.0;
    }

    let lane_names: Vec<String> = lanes.into_iter().map(|(_, lid)| lid).collect();
    let raw_preview_text = match text.char_indices().nth(12000) {
        None => text.to_string(),
        Some((byte_idx, _)) => {
            let mut s = String::with_capacity(byte_idx + 24);
            s.push_str(&text[..byte_idx]);
            s.push_str("\n... (생략됨)");
            s
        }
    };

    ParsedChart {
        song_id: song_id.to_string(),
        chart_name: chart_name.to_string(),
        initial_bpm,
        duration_sec,
        lane_names,
        notes,
        bpm_events,
        raw_preview_text,
    }
}

fn push_unclosed_hold(
    notes: &mut Vec<ParsedNote>,
    start_time: f64,
    start_beat: f64,
    start_lane: String,
    start_kind: NoteKind,
) {
    notes.push(ParsedNote {
        time_sec: start_time,
        end_time_sec: start_time,
        measure_beat: start_beat,
        end_measure_beat: start_beat,
        lane_name: start_lane,
        kind: if start_kind == NoteKind::Gate {
            NoteKind::Gate
        } else {
            NoteKind::Tap
        },
    });
}

fn extract_token<'a>(line: &'a str, prefix: &str) -> &'a str {
    let Some(idx) = line.find(prefix) else {
        return "";
    };
    let rest = &line[idx + prefix.len()..];
    match rest.find('/') {
        Some(end) => rest[..end].trim(),
        None => rest.trim(),
    }
}

fn extract_bracket_pair(line: &str, prefix: &str) -> Option<(f64, f64)> {
    let idx = line.find(prefix)?;
    let rest = &line[idx + prefix.len()..];
    let end = rest.find(']')?;
    let inner = &rest[..end];
    let mut parts = inner.split(',');
    let a = parts.next()?.trim().parse::<f64>().ok()?;
    let b = parts.next()?.trim().parse::<f64>().ok()?;
    if !a.is_finite() || !b.is_finite() {
        return None;
    }
    Some((a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_bom_non_finite_numbers_and_duplicate_lnk1() {
        let raw = "\u{FEFF}#TPO::VAL:-50\n\
#TPO::VAL:NaN\n\
#TPO::VAL:inf\n\
#LNE::UID:A/LID:LANE_LL\n\
#ARB::BPM:150/LEN:[4,1]\n\
#ARB::BPM:inf/LEN:[NaN,1]\n\
#ARB::BPM:1e-320/LEN:[4,inf]\n\
#NOT::PTR:A/VAL:[NaN,4]/LNK:0\n\
#NOT::PTR:A/VAL:[0,1]/LNK:1\n\
#NOT::PTR:A/VAL:[1,1]/LNK:1\n\
#NOT::PTR:A/VAL:[2,1]/LNK:2\n";
        let chart = parse("bom_song", "EZ", raw);
        assert_eq!(chart.initial_bpm, 150.0);
        assert!(chart.duration_sec.is_finite());
        assert_eq!(chart.bpm_events.len(), 1);
        // 첫 LNK:1이 버려지지 않고 탭 1개 + 두 번째 LNK:1~LNK:2 홀드 1개로 남아야 함
        assert_eq!(chart.notes.len(), 2);
        assert_eq!(chart.tap_count(), 1);
        assert_eq!(chart.hold_count(), 1);
        // 첫 줄 BOM이 제거되어 #TPO::VAL:-50이 정상 반영되어야 함
        assert!((chart.bpm_events[0].time_sec - (-0.05)).abs() < 1e-9);
    }
}
