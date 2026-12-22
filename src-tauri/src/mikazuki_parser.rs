use std::collections::HashMap;

use crate::models::{BpmEvent, NoteKind, ParsedChart, ParsedNote};
use crate::startrail_lane::{role_of, LaneRole};

/// `from_beat`부터 다음 구간 전까지 쓰는 BPM. 시각은 구간의 원래 시작점(`anchor_*`)에서 잰다.
struct Segment {
    from_beat: f64,
    anchor_beat: f64,
    anchor_sec: f64,
    bpm: f64,
}

impl Segment {
    fn time_at(&self, beat: f64) -> f64 {
        self.anchor_sec + (beat - self.anchor_beat) * (240.0 / self.bpm)
    }
}

/// 게임의 `Pattern.GetBlockIndexByWeight`와 같은 규칙(기계어로 확인, 2026-12-22): 위치 w가 놓이는 구간은
/// 누적 끝 위치가 w보다 큰 첫 구간이다. 그래서 길이 0·음수 구간은 시간만 옮기고 노트를 받지 않는다.
fn build_segments(areas: &[(f64, f64)]) -> Vec<Segment> {
    let mut segments = Vec::new();
    let (mut beat, mut sec, mut reach) = (0.0f64, 0.0f64, 0.0f64);
    for &(bpm, length) in areas {
        let end = beat + length;
        if end > reach {
            segments.push(Segment {
                from_beat: reach,
                anchor_beat: beat,
                anchor_sec: sec,
                bpm,
            });
            reach = end;
        }
        sec += length * (240.0 / bpm);
        beat = end;
    }
    if segments.is_empty() {
        segments.push(Segment {
            from_beat: 0.0,
            anchor_beat: 0.0,
            anchor_sec: 0.0,
            bpm: areas.first().map_or(120.0, |a| a.0),
        });
    }
    segments
}

fn time_at(segments: &[Segment], beat: f64) -> f64 {
    segments
        .iter()
        .rev()
        .find(|s| s.from_beat <= beat)
        .unwrap_or(&segments[0])
        .time_at(beat)
}

/// 구간 길이가 음수로 깨진 채보인지. 노트는 멀쩡하지만 BPM 구간이 어긋나 있어
/// (sense 17_L, alicein 16) 같은 곡 다른 난이도의 구간을 빌려야 음악과 맞는다.
pub fn has_broken_tempo(text: &str) -> bool {
    text.contains("/LEN:[-")
}

/// 깨진 채보의 `#ARB` 줄을 같은 곡의 멀쩡한 채보 것으로 바꾼다. 노트는 모두 첫 구간에 적혀 있다.
pub fn borrow_tempo(broken: &str, sibling: &str) -> String {
    let is_area = |l: &str| l.trim().starts_with("#ARB::");
    let mut areas = sibling.lines().filter(|l| is_area(l));
    let Some(first_area) = areas.next() else {
        return broken.to_string();
    };
    let mut out: Vec<&str> = Vec::new();
    let mut placed = false;
    for line in broken.lines() {
        if !is_area(line) {
            out.push(line);
        } else if !placed {
            out.push(first_area);
            placed = true;
        }
    }
    out.extend(areas);
    out.join("\n")
}

/// Sixtar Gate: STARTRAIL 공용 Mikazuki (`#MKV::10000`) 차트 파서.
pub fn parse(song_id: &str, chart_name: &str, text: &str) -> ParsedChart {
    let text = text.trim_start_matches('\u{FEFF}');
    let mut lanes: Vec<(String, String)> = Vec::new();
    let mut lane_index_by_uid: HashMap<String, usize> = HashMap::new();

    let mut offset_sec: f64 = 0.0;
    let mut current_beat: f64 = 0.0; // 1.0 = 4/4 한 마디 (4분음표 4개)
    let mut current_bpm: f64 = 120.0;
    let mut initial_bpm: f64 = 0.0;
    let mut area_len_beats: f64 = 1.0;

    let mut areas: Vec<(f64, f64)> = Vec::new();
    let mut cells: Vec<(usize, f64, i32)> = Vec::new();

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
            // 새 구간 시작: 이전 구간 길이만큼 위치 누적
            if !areas.is_empty() {
                current_beat += area_len_beats;
            }

            if let Ok(bpm) = extract_token(line, "BPM:").parse::<f64>() {
                if bpm.is_finite() && bpm > 0.0 && (240.0 / bpm).is_finite() {
                    if initial_bpm <= 0.0 {
                        initial_bpm = bpm;
                    }
                    current_bpm = bpm;
                }
            }

            // 값은 4분음표 박 단위(192/48 = 4박 = 1마디). 0과 음수도 게임처럼 그대로 더한다.
            if let Some((num, den)) = extract_bracket_pair(line, "LEN:[") {
                let next_len = num / den / 4.0;
                if den > 0.0 && next_len.is_finite() {
                    area_len_beats = next_len;
                }
            }
            if initial_bpm > 0.0 {
                areas.push((current_bpm, area_len_beats));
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

            let abs_beat = current_beat + beat_idx / beat_split / 4.0;
            if !abs_beat.is_finite() {
                continue;
            }
            let lnk: i32 = extract_token(line, "LNK:").parse().unwrap_or(0);
            cells.push((lane_idx, abs_beat, lnk));
        }
    }

    // 노트 시각은 적힌 구간이 아니라 전체 위치로 정한다. 노트를 전부 첫 구간에 몰아 적은 채보가 있다.
    let segments = build_segments(&areas);
    let mut notes: Vec<ParsedNote> = Vec::new();
    let mut active_holds: HashMap<usize, (f64, f64, String, NoteKind)> = HashMap::new();
    let mut decoration_end_sec: f64 = 0.0;
    for (lane_idx, abs_beat, lnk) in cells {
        let abs_time = offset_sec + time_at(&segments, abs_beat);
        if !abs_time.is_finite() {
            continue;
        }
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

    let mut bpm_events: Vec<BpmEvent> = Vec::new();
    for s in &segments {
        if bpm_events
            .last()
            .is_none_or(|last| (s.bpm - last.bpm).abs() > 0.001)
        {
            bpm_events.push(BpmEvent {
                time_sec: offset_sec + s.time_at(s.from_beat),
                measure_beat: s.from_beat,
                bpm: s.bpm,
            });
        }
    }

    // 짝이 안 닫힌 홀드 시작 노트 방어 처리
    for (start_time, start_beat, start_lane, start_kind) in active_holds.into_values() {
        push_unclosed_hold(&mut notes, start_time, start_beat, start_lane, start_kind);
    }

    notes.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
    let duration_sec = if notes.is_empty() {
        time_at(&segments, current_beat)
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
    initial_bpm = bpm_events.first().map_or(120.0, |e| e.bpm);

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

    // ---- timing_*: .NET판 MikazukiTimingTests.cs와 같은 값 ----

    const HEAD: &str = "#MKV::10000\n#LNE::UID:L2/LID:Lane_LL\n";

    fn tap(val: &str) -> String {
        format!("#NOT::PTR:L2/VAL:[{val}]/LNK:0")
    }

    fn parse_body(body: &[&str]) -> ParsedChart {
        parse("st", "10", &format!("{HEAD}{}", body.join("\n")))
    }

    fn secs(chart: &ParsedChart) -> Vec<f64> {
        chart.notes.iter().map(|n| n.time_sec).collect()
    }

    fn bpms(chart: &ParsedChart) -> Vec<f64> {
        chart.bpm_events.iter().map(|e| e.bpm).collect()
    }

    #[test]
    fn timing_notes_past_their_area_follow_the_following_bpm() {
        // succubus 15_L: 노트를 모두 첫 구간에 적고, 구간은 뒤에 따로 둔다
        let chart = parse_body(&[
            "#ARB::BPM:120/LEN:[4,1]",
            &tap("0,1"),
            &tap("6,1"),
            &tap("9,1"),
            "#ARB::BPM:60/LEN:[4,1]",
            "#ARB::BPM:120/LEN:[8,1]",
        ]);
        assert_eq!(secs(&chart), [0.0, 4.0, 6.5]);
        let beats: Vec<f64> = chart.notes.iter().map(|n| n.measure_beat).collect();
        assert_eq!(beats, [0.0, 1.5, 2.25]);
        let changes: Vec<f64> = chart.bpm_events.iter().map(|e| e.measure_beat).collect();
        assert_eq!(changes, [0.0, 1.0, 2.0]);
    }

    #[test]
    fn timing_zero_length_areas_take_no_time() {
        let chart = parse_body(&[
            "#ARB::BPM:120/LEN:[4,1]",
            &tap("0,1"),
            "#ARB::BPM:999/LEN:[0,1]",
            "#ARB::BPM:60/LEN:[4,1]",
            &tap("0,1"),
            &tap("1,1"),
            "#ARB::BPM:30/LEN:[0,1]",
        ]);
        assert_eq!(secs(&chart), [0.0, 2.0, 3.0]);
        assert_eq!(bpms(&chart), [120.0, 60.0]);
    }

    #[test]
    fn timing_negative_area_moves_the_clock_like_the_game() {
        let chart = parse_body(&[
            "#ARB::BPM:120/LEN:[0,1]",
            &tap("0,1"),
            &tap("1,1"),
            "#ARB::BPM:60/LEN:[-4,1]",
            "#ARB::BPM:120/LEN:[4,1]",
            "#ARB::BPM:60/LEN:[4,1]",
        ]);
        assert_eq!(secs(&chart), [-2.0, -1.0]);
        assert_eq!(chart.initial_bpm, 60.0);
    }

    #[test]
    fn timing_broken_tempo_is_borrowed_from_another_difficulty() {
        let broken = format!(
            "{HEAD}#ARB::BPM:120/LEN:[0,1]\r\n{}\r\n{}\r\n#ARB::BPM:60/LEN:[-4,1]\r\n#ARB::BPM:60/LEN:[8,1]\r\n",
            tap("2,1"),
            tap("6,1")
        );
        let sibling = format!(
            "{HEAD}#ARB::BPM:120/LEN:[4,1]\n{}\n#ARB::BPM:60/LEN:[8,1]\n",
            tap("1,1")
        );
        assert!(has_broken_tempo(&broken));
        assert!(!has_broken_tempo(&sibling));

        let chart = parse("st", "17", &borrow_tempo(&broken, &sibling));
        assert_eq!(secs(&chart), [1.0, 4.0]);
        assert_eq!(bpms(&chart), [120.0, 60.0]);
    }
}
