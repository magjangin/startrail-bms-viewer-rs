use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use crate::models::{NoteKind, ParsedChart};
use crate::startrail_lane::{role_of, LaneRole, GATE_CHANNELS};

pub struct BmsOutput {
    pub text: String,
    pub max_measure: i32,
    pub channel_counts: HashMap<String, usize>,
    /// 출력 중 생긴 손실·불일치 경고 (비어 있으면 문제 없음)
    pub warnings: Vec<String>,
}

/// 소수점 최대 3자리까지 포맷하고 불필요한 끝 0/소수점을 제거 (`0.###` 호환)
fn format_bpm(val: f64) -> String {
    if !val.is_finite() || val <= 0.0 {
        return "120".to_string();
    }
    let s = format!("{val:.3}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// BMS 단일 행 헤더(`#TITLE` 등)에서 개행·제어 문자를 공백으로 치환해 헤더 인젝션을 막는다.
fn sanitize_bms_header(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '\r' || c == '\n' || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

// ---------------------------------------------------------------------------
// 공통 출력 규칙: 오프셋 · BPM 테이블 · 충돌 없는 마디 그리드
// ---------------------------------------------------------------------------

/// 가장 고운 분할(한 마디 768칸)
const FINE_TICKS: usize = 768;
/// 마디 0보다 이만큼(1/384 마디) 이상 앞선 이벤트가 있으면 리드인 마디를 추가한다.
const LEAD_IN_THRESHOLD: f64 = 1.0 / 384.0;
/// 음원 시각 ↔ BPM 모델 불일치 경고 임계값 (ms)
const SYNC_WARN_MS: f64 = 5.0;
/// BMS `#BPMxx` 테이블 최대 개수 (01..FF)
const MAX_BPM_IDS: usize = 255;

fn gcd(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// `#BMSEDITER_OFFSET` 값 포맷 (C# `ToString("0.####")` 호환). 0이면 `None` (줄 생략).
fn format_offset_ms(ms: f64) -> Option<String> {
    if !ms.is_finite() {
        return None;
    }
    let s = format!("{ms:.4}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "0" || trimmed == "-0" {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// 가장 이른 이벤트(마디 단위)가 0보다 앞서면 필요한 리드인 마디 수(정수)를 돌려준다.
fn lead_in_measures(min_beat: f64) -> f64 {
    if min_beat.is_finite() && min_beat < -LEAD_IN_THRESHOLD {
        (-min_beat - 1e-9).ceil().max(0.0)
    } else {
        0.0
    }
}

/// BMS 차트 시간(초): 마디 0 = 0초, `initial_bpm`에서 시작해 `changes`(마디, BPM) 순서로 적분한다.
fn chart_seconds_at(beat: f64, initial_bpm: f64, changes: &[(f64, f64)]) -> f64 {
    if !beat.is_finite() {
        return 0.0;
    }
    let mut sec = 0.0;
    let mut cur_beat = 0.0;
    let mut cur_bpm = if initial_bpm.is_finite() && initial_bpm > 0.0 {
        initial_bpm
    } else {
        120.0
    };
    for &(b, bpm) in changes {
        if !b.is_finite() {
            continue;
        }
        if b >= beat {
            break;
        }
        if b > cur_beat {
            sec += (b - cur_beat) * 240.0 / cur_bpm;
            cur_beat = b;
        }
        if bpm.is_finite() && bpm > 0.0 {
            cur_bpm = bpm;
        }
    }
    sec + (beat - cur_beat) * 240.0 / cur_bpm
}

/// BPM 값 키 (1e-6 단위 반올림으로 부동소수 잡음만 같은 값으로 묶는다)
fn bpm_key(bpm: f64) -> Option<i64> {
    if !bpm.is_finite() || bpm <= 0.0 {
        return None;
    }
    let scaled = (bpm * 1_000_000.0).round();
    if !scaled.is_finite() || scaled <= 0.0 || scaled > (i64::MAX as f64) / 2.0 {
        return None;
    }
    Some(scaled as i64)
}

struct BpmTable {
    ids: HashMap<i64, String>,
    defs: Vec<(String, f64)>,
}

impl BpmTable {
    fn build<I: IntoIterator<Item = f64>>(bpms: I) -> Self {
        let mut table = BpmTable {
            ids: HashMap::new(),
            defs: Vec::new(),
        };
        for bpm in bpms {
            let Some(key) = bpm_key(bpm) else {
                continue;
            };
            if table.ids.contains_key(&key) || table.defs.len() >= MAX_BPM_IDS {
                continue;
            }
            let id = format!("{:02X}", table.defs.len() + 1);
            table.ids.insert(key, id.clone());
            table.defs.push((id, bpm));
        }
        table
    }

    fn id_of(&self, bpm: f64) -> Option<&str> {
        let key = bpm_key(bpm)?;
        self.ids.get(&key).map(String::as_str)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlotKind {
    Tap,
    HoldStart,
    HoldEnd,
    Bpm,
}

#[derive(Clone, Debug)]
struct GridEvent {
    /// 마디 안 위치 (0.0 이상 1.0 미만, 반올림 전 실제 값)
    pos: f64,
    code: String,
    kind: SlotKind,
}

/// 채널별 마디 라인 모음. 같은 칸이 겹쳐도 덮어쓰지 않고, 출력 시 해상도를 올리거나
/// 1/768 마디 안의 빈 칸으로 밀어 모든 이벤트를 보존한다.
#[derive(Default)]
struct EventGrid {
    lines: BTreeMap<(i32, String), Vec<GridEvent>>,
    max_measure: i32,
}

impl EventGrid {
    /// (마디, 마디 안 위치)
    fn locate(beat: f64) -> (i32, f64) {
        let b = if beat.is_finite() { beat.max(0.0) } else { 0.0 };
        // 마디 끝에서 반올림으로 다음 마디 첫 칸이 되는 이벤트는 다음 마디로 넘긴다
        let whole = b.floor();
        let carry = (fine_tick(b - whole) >= FINE_TICKS) as i64;
        let measure = (whole as i64).saturating_add(carry).min(i32::MAX as i64) as i32;
        let pos = (b - measure as f64).clamp(0.0, 1.0);
        (measure, pos)
    }

    fn place(&mut self, beat: f64, channel: &str, code: &str, kind: SlotKind) {
        let (measure, pos) = Self::locate(beat);
        if measure > self.max_measure {
            self.max_measure = measure;
        }
        self.lines
            .entry((measure, channel.to_string()))
            .or_default()
            .push(GridEvent {
                pos,
                code: code.to_string(),
                kind,
            });
    }

    /// 이 박자가 놓일 칸이 비어 있는지 본다.
    fn is_vacant(&self, beat: f64, channel: &str) -> bool {
        let (measure, pos) = Self::locate(beat);
        self.lines
            .get(&(measure, channel.to_string()))
            .is_none_or(|events| events.iter().all(|e| tick_at(e.pos) != tick_at(pos)))
    }

    /// 모든 라인을 `#mmmcc:` 형식으로 출력하고, 빈 칸을 찾지 못해 합쳐진(버려진) 이벤트 수를 돌려준다.
    fn render(&self, out: &mut String) -> usize {
        let mut merged = 0;
        for ((measure, channel), events) in &self.lines {
            let (res, slots, lost) = resolve_line(events);
            merged += lost;
            let step = slots.iter().fold(res, |g, &(t, _)| gcd(g, t)).max(1);
            let mut cells = vec!["00"; res / step];
            for &(t, code) in &slots {
                cells[t / step] = code;
            }
            let _ = write!(out, "#{measure:03}{channel}:");
            for c in cells {
                out.push_str(c);
            }
            out.push('\n');
        }
        merged
    }
}

/// 마디 안 위치를 놓을 768분할 칸(마디 끝이면 768). 192분할로 반올림하면 1/128·1/256마디나 5·7연음이
/// 최대 1/384마디 어긋난다(줄 길이는 `render`가 최대공약수로 줄이므로 길어지지 않는다).
fn fine_tick(pos: f64) -> usize {
    (pos * FINE_TICKS as f64).round().max(0.0) as usize
}

fn tick_at(pos: f64) -> usize {
    fine_tick(pos).min(FINE_TICKS - 1)
}

/// 한 라인의 이벤트를 칸에 배치한다. 반환: (해상도, (틱, 코드) 목록, 합쳐진 이벤트 수)
fn resolve_line(events: &[GridEvent]) -> (usize, Vec<(usize, &str)>, usize) {
    // 같은 위치의 BPM 변경은 마지막 값만 의미가 있으므로 덮어쓴다 (경고 대상 아님).
    let mut evs: Vec<&GridEvent> = Vec::with_capacity(events.len());
    for e in events {
        if e.kind == SlotKind::Bpm {
            let t = tick_at(e.pos);
            if let Some(i) = evs
                .iter()
                .position(|o| o.kind == SlotKind::Bpm && tick_at(o.pos) == t)
            {
                evs[i] = e;
                continue;
            }
        }
        evs.push(e);
    }

    // 1) 모든 이벤트가 서로 다른 칸에 들어가면 그대로 쓴다.
    let mut used = [false; FINE_TICKS];
    if evs
        .iter()
        .all(|e| !std::mem::replace(&mut used[tick_at(e.pos)], true))
    {
        let slots = evs.iter().map(|e| (tick_at(e.pos), e.code.as_str())).collect();
        return (FINE_TICKS, slots, 0);
    }

    // 2) 겹치면(동시 노트 · 끝=다음 시작) 끝 마커를 먼저 고정하고,
    //    나머지는 1/768 마디 이웃 빈 칸으로 민다. 홀드 시작은 뒤로만 민다.
    let rank = |k: SlotKind| match k {
        SlotKind::HoldEnd => 0,
        SlotKind::Bpm => 1,
        SlotKind::HoldStart | SlotKind::Tap => 2,
    };
    let mut order = evs;
    order.sort_by(|a, b| {
        rank(a.kind)
            .cmp(&rank(b.kind))
            .then(tick_at(a.pos).cmp(&tick_at(b.pos)))
    });
    let mut taken = vec![false; FINE_TICKS];
    let mut slots: Vec<(usize, &str)> = Vec::with_capacity(order.len());
    let mut lost = 0;
    for e in order {
        let d = tick_at(e.pos) as i64;
        let deltas: &[i64] = match e.kind {
            SlotKind::HoldEnd => &[0, -1, 1],
            SlotKind::HoldStart => &[0, 1],
            SlotKind::Bpm => &[0],
            SlotKind::Tap => &[0, 1, -1],
        };
        let free = deltas
            .iter()
            .map(|o| d + o)
            .find(|&t| t >= 0 && (t as usize) < FINE_TICKS && !taken[t as usize]);
        match free {
            Some(t) => {
                taken[t as usize] = true;
                slots.push((t as usize, e.code.as_str()));
            }
            None => lost += 1,
        }
    }
    slots.sort_by_key(|s| s.0);
    (FINE_TICKS, slots, lost)
}

/// 출력 경고 문구 (UI 상태줄 / 추출 로그에 표시)
fn collect_warnings(merged: usize, dropped_bpm: usize, sync: Option<(usize, f64)>) -> Vec<String> {
    let mut w = Vec::new();
    if merged > 0 {
        w.push(format!(
            "같은 채널·위치에 겹친 이벤트 {merged}개를 1/768 마디 안에 배치하지 못해 합쳤습니다."
        ));
    }
    if dropped_bpm > 0 {
        w.push(format!(
            "BPM 값 종류가 {MAX_BPM_IDS}개를 넘어 BPM 변경 {dropped_bpm}개를 출력하지 못했습니다."
        ));
    }
    if let Some((count, max_ms)) = sync {
        if count > 0 {
            w.push(format!(
                "노트 {count}개가 BPM 모델과 음원 시각이 {SYNC_WARN_MS}ms 이상 어긋납니다 (최대 {max_ms:.1}ms, 정지·워프 구간 추정)."
            ));
        }
    }
    w
}

pub fn to_bms(chart: &ParsedChart, title_override: Option<&str>) -> BmsOutput {
    let mut out = String::with_capacity(8192);
    let title = sanitize_bms_header(title_override.unwrap_or(&chart.song_id));
    let chart_name = sanitize_bms_header(&chart.chart_name);
    let initial_bpm = if chart.initial_bpm.is_finite() && chart.initial_bpm > 0.0 {
        chart.initial_bpm
    } else {
        120.0
    };

    // 파서 시간 모델: time_sec = #TPO 오프셋 + 차트 시간. 마디 0의 음원 시각 T0를 첫 BPM 이벤트에서 역산하고,
    // 0보다 앞선 노트가 있으면 정수 마디 리드인을 붙인다.
    let min_beat = chart
        .notes
        .iter()
        .map(|n| n.measure_beat)
        .chain(chart.bpm_events.iter().map(|e| e.measure_beat))
        .filter(|b| b.is_finite())
        .fold(0.0_f64, f64::min);
    let lead = lead_in_measures(min_beat);
    let first = chart.bpm_events.first().filter(|e| {
        e.bpm.is_finite() && e.bpm > 0.0 && e.time_sec.is_finite() && e.measure_beat.is_finite()
    });
    let anchor_bpm = first.map(|e| e.bpm).unwrap_or(initial_bpm);
    let t0 = first
        .map(|e| e.time_sec - e.measure_beat * 240.0 / anchor_bpm)
        .unwrap_or(0.0)
        - lead * 240.0 / anchor_bpm;
    let offset_ms = if t0.is_finite() { -t0 * 1000.0 } else { 0.0 };

    let _ = writeln!(out, "*---------------------- HEADER FIELD");
    let _ = writeln!(out, "#PLAYER 1");
    let _ = writeln!(out, "#TITLE {} [{}]", title, chart_name);
    let _ = writeln!(out, "#SUBTITLE Startrail");
    let _ = writeln!(out, "#BPM {}", format_bpm(initial_bpm));
    let _ = writeln!(out, "#BMSEDITER_PROFILE startrail");
    if let Some(v) = format_offset_ms(offset_ms) {
        let _ = writeln!(out, "#BMSEDITER_OFFSET {v}");
    }
    let _ = writeln!(out, "#WAV01 tap.wav");
    let _ = writeln!(out, "#WAV02 hold_start.wav");
    let _ = writeln!(out, "#WAV03 hold_end.wav");
    let _ = writeln!(out, "#WAV04 gate_start.wav");
    let _ = writeln!(out, "#WAV05 gate_end.wav");

    // BPM 변경 테이블 (#BPM01..#BPMFF, 1e-6 단위로 같은 값 병합, 비유한/0 이하 제외)
    let valid_bpm_events: Vec<_> = chart
        .bpm_events
        .iter()
        .skip(1)
        .filter(|e| bpm_key(e.bpm).is_some() && e.measure_beat.is_finite())
        .collect();
    let bpm_table = BpmTable::build(valid_bpm_events.iter().map(|e| e.bpm));
    for (id, bpm) in &bpm_table.defs {
        let _ = writeln!(out, "#BPM{id} {}", format_bpm(*bpm));
    }

    let _ = writeln!(out);
    let _ = writeln!(out, "*---------------------- MAIN DATA FIELD");

    let mut grid = EventGrid::default();
    let mut channel_counts: HashMap<String, usize> = HashMap::new();
    let mut dropped_bpm = 0usize;
    let mut bpm_changes: Vec<(f64, f64)> = Vec::new();

    for ev in valid_bpm_events {
        match bpm_table.id_of(ev.bpm) {
            Some(code) => {
                grid.place(ev.measure_beat + lead, "08", code, SlotKind::Bpm);
                bpm_changes.push((ev.measure_beat + lead, ev.bpm));
            }
            None => dropped_bpm += 1,
        }
    }

    let mut gates = Vec::new();
    let mut unknown_lane_notes = 0usize;
    for note in &chart.notes {
        if !note.measure_beat.is_finite() {
            continue;
        }
        if note.kind == NoteKind::Gate {
            gates.push(note); // 건반 노트를 모두 놓은 뒤 빈 채널에 배치
            continue;
        }
        let LaneRole::Key(channel) = role_of(&note.lane_name) else {
            unknown_lane_notes += 1;
            continue;
        };
        *channel_counts.entry(channel.to_string()).or_insert(0) += 1;

        if note.is_hold() && note.end_measure_beat.is_finite() {
            grid.place(
                note.measure_beat + lead,
                channel,
                "02",
                SlotKind::HoldStart,
            );
            grid.place(
                note.end_measure_beat + lead,
                channel,
                "03",
                SlotKind::HoldEnd,
            );
        } else {
            grid.place(note.measure_beat + lead, channel, "01", SlotKind::Tap);
        }
    }

    // 게이트 열림/닫힘: 모드는 채널을 가리지 않으므로, 건반 노트와 겹치지 않는 채널을 골라 양쪽 다 제자리에 둔다
    // (앞 게이트가 닫히는 순간 다음 게이트가 열리면 같은 채널에 두어 닫힘 → 열림 순서를 지킨다)
    let mut last_gate: Option<(f64, &str)> = None;
    for gate in gates {
        let start = gate.measure_beat + lead;
        let end = gate.end_measure_beat + lead;
        let is_pair = gate.is_hold() && end.is_finite();
        let chained = last_gate
            .filter(|(end_beat, _)| (start - end_beat).abs() < 1.0 / 192.0)
            .map(|(_, ch)| ch);
        let channel = chained
            .or_else(|| {
                GATE_CHANNELS.into_iter().find(|ch| {
                    grid.is_vacant(start, ch) && (!is_pair || grid.is_vacant(end, ch))
                })
            })
            .unwrap_or(GATE_CHANNELS[0]);
        last_gate = is_pair.then_some((end, channel));
        if is_pair {
            grid.place(start, channel, "04", SlotKind::HoldStart);
            grid.place(end, channel, "05", SlotKind::HoldEnd);
        } else {
            grid.place(start, channel, "04", SlotKind::Tap);
        }
    }

    let merged = grid.render(&mut out);

    // 진단: 모든 노트에서 (차트 시간 - 음원 시간)이 -T0로 일정한지 확인
    let mut off_sync = 0usize;
    let mut max_dev_ms = 0.0_f64;
    for note in &chart.notes {
        let chart_sec = chart_seconds_at(note.measure_beat + lead, initial_bpm, &bpm_changes);
        let dev_ms = ((chart_sec - note.time_sec) * 1000.0 - offset_ms).abs();
        if !dev_ms.is_finite() {
            off_sync += 1;
        } else if dev_ms > SYNC_WARN_MS {
            off_sync += 1;
            max_dev_ms = max_dev_ms.max(dev_ms);
        }
    }

    let mut warnings = collect_warnings(merged, dropped_bpm, Some((off_sync, max_dev_ms)));
    if unknown_lane_notes > 0 {
        warnings.push(format!(
            "알 수 없는 레인의 노트 {unknown_lane_notes}개를 출력하지 않았습니다."
        ));
    }

    BmsOutput {
        text: out,
        max_measure: grid.max_measure,
        channel_counts,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mikazuki_parser;
    use crate::models::ParsedNote;

    type ReadBackEvent = (String, f64, f64, String);

    /// 테스트용 최소 BMS 리더: (#BPM, #BMSEDITER_OFFSET ms, [(채널, 차트 초, 마디 위치, 코드)])
    fn read_back(text: &str) -> (f64, f64, Vec<ReadBackEvent>) {
        let mut initial = 120.0;
        let mut offset = 0.0;
        let mut defs: HashMap<String, f64> = HashMap::new();
        let mut raw: Vec<(String, f64, String)> = Vec::new();
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("#BPM ") {
                initial = v.trim().parse().unwrap();
            } else if let Some(v) = line.strip_prefix("#BMSEDITER_OFFSET ") {
                offset = v.trim().parse().unwrap();
            } else if line.starts_with("#BPM") && line.len() > 7 && &line[6..7] == " " {
                defs.insert(line[4..6].to_string(), line[7..].trim().parse().unwrap());
            } else if line.len() > 7
                && line.as_bytes()[6] == b':'
                && line[1..4].chars().all(|c| c.is_ascii_digit())
            {
                let measure: f64 = line[1..4].parse().unwrap();
                let ch = line[4..6].to_string();
                let body = &line[7..];
                let n = body.len() / 2;
                for i in 0..n {
                    let code = &body[i * 2..i * 2 + 2];
                    if code != "00" {
                        raw.push((ch.clone(), measure + i as f64 / n as f64, code.to_string()));
                    }
                }
            }
        }
        let mut changes: Vec<(f64, f64)> = raw
            .iter()
            .filter(|(ch, _, _)| ch == "08")
            .map(|(_, b, c)| (*b, defs[c]))
            .collect();
        changes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let events = raw
            .into_iter()
            .filter(|(ch, _, _)| ch != "08")
            .map(|(ch, b, c)| (ch, chart_seconds_at(b, initial, &changes), b, c))
            .collect();
        (initial, offset, events)
    }

    const SAMPLE: &str = "\
#MKV::10000
#TPO::VAL:-80.5
#LNE::UID:A/LID:LANE_LL
#LNE::UID:B/LID:LANE_LT
#LNE::UID:G/LID:GateMarker
#ARB::BPM:170/LEN:[4,1]
#NOT::PTR:A/VAL:[0,1]/LNK:0
#NOT::PTR:B/VAL:[1,1]/LNK:1
#NOT::PTR:B/VAL:[2,1]/LNK:2
#NOT::PTR:B/VAL:[2,1]/LNK:1
#NOT::PTR:B/VAL:[3,1]/LNK:2
#NOT::PTR:G/VAL:[0,1]/LNK:1
#NOT::PTR:G/VAL:[2,1]/LNK:2
#NOT::PTR:G/VAL:[2,1]/LNK:1
#NOT::PTR:G/VAL:[4,1]/LNK:2
#ARB::BPM:85/LEN:[4,1]
#NOT::PTR:A/VAL:[1,2]/LNK:0
#NOT::PTR:A/VAL:[1,2]/LNK:0
";

    #[test]
    fn offset_line_keeps_chart_minus_audio_constant() {
        let chart = mikazuki_parser::parse("st", "05_S", SAMPLE);
        let bms = to_bms(&chart, None);
        assert!(bms
            .text
            .contains("#BMSEDITER_PROFILE startrail\n#BMSEDITER_OFFSET 80.5\n"));
        let (_, offset_ms, events) = read_back(&bms.text);
        assert_eq!(offset_ms, 80.5);
        for note in &chart.notes {
            let ch = match role_of(&note.lane_name) {
                LaneRole::Key(ch) => ch,
                _ => "18",
            };
            let want = note.time_sec + offset_ms / 1000.0;
            assert!(
                events
                    .iter()
                    .any(|(c, sec, _, _)| c == ch && (sec - want).abs() < 0.002),
                "note at {}s missing on {ch}",
                note.time_sec
            );
        }
        assert!(bms.warnings.is_empty(), "{:?}", bms.warnings);
    }

    #[test]
    fn chained_holds_and_gates_keep_end_markers() {
        let chart = mikazuki_parser::parse("st", "05_S", SAMPLE);
        let bms = to_bms(&chart, None);
        let (_, _, events) = read_back(&bms.text);
        let lt: Vec<&str> = events
            .iter()
            .filter(|(c, _, b, _)| c == "14" && *b < 1.0)
            .map(|e| e.3.as_str())
            .collect();
        assert_eq!(lt, ["02", "03", "02", "03"]);
        let gate: Vec<(f64, &str)> = events
            .iter()
            .filter(|(c, ..)| c == "18")
            .map(|e| (e.2, e.3.as_str()))
            .collect();
        let codes: Vec<&str> = gate.iter().map(|g| g.1).collect();
        assert_eq!(codes, ["04", "05", "04", "05"]);
        assert!((gate[1].0 - 0.5).abs() < 1e-9, "게이트 끝 마커는 제자리");
        let ll = events
            .iter()
            .filter(|(c, _, b, _)| c == "16" && *b >= 1.0)
            .count();
        assert_eq!(ll, 2, "동시 탭 두 개가 모두 남아야 함");
    }

    /// 실제 채보(414perspeed 등)의 레인 구성을 줄인 것
    #[test]
    fn bar_lines_are_not_notes_and_gate_open_is_apart_from_gate_key() {
        let chart = mikazuki_parser::parse(
            "st",
            "12",
            "\
#MKV::10000
#TPO::VAL:0
#LNE::UID:L0/LID:GateMarker/TAG:Gate Open
#LNE::UID:L3/LID:Lane_L/TAG:Lane L
#LNE::UID:L4/LID:Lane_LT/TAG:Lane LT
#LNE::UID:L5/LID:Lane_Gate/TAG:Lane Gate
#LNE::UID:L10/LID:Lane_BAR_LINE/TAG:Bar Line
#LNE::UID:L11/LID:Lane_EFFECT/TAG:Lane Effect
#ARB::BPM:120/LEN:[192,48]
#NOT::PTR:L10/VAL:[0,1]/LNK:0
#NOT::PTR:L11/VAL:[0,1]/LNK:0
#NOT::PTR:L3/VAL:[0,1]/LNK:0
#NOT::PTR:L4/VAL:[0,1]/LNK:0
#NOT::PTR:L0/VAL:[0,1]/LNK:1
#NOT::PTR:L5/VAL:[0,1]/LNK:0
#NOT::PTR:L5/VAL:[1,1]/LNK:1
#NOT::PTR:L5/VAL:[2,1]/LNK:2
#NOT::PTR:L0/VAL:[3,1]/LNK:2
#ARB::BPM:120/LEN:[192,48]
#NOT::PTR:L10/VAL:[0,1]/LNK:0
",
        );
        assert_eq!(chart.notes.len(), 5);
        assert_eq!(chart.gate_count(), 1);
        assert!((chart.duration_sec - 2.0).abs() < 1e-9, "마지막 마디선까지가 곡 길이");

        let bms = to_bms(&chart, None);
        assert!(bms.warnings.is_empty(), "{:?}", bms.warnings);
        let (_, _, events) = read_back(&bms.text);
        let codes = |ch: &str| -> Vec<&str> {
            events
                .iter()
                .filter(|e| e.0 == ch)
                .map(|e| e.3.as_str())
                .collect()
        };
        assert_eq!(codes("11"), ["01"]);
        assert_eq!(codes("14"), ["01"]);
        assert_eq!(codes("18"), ["01", "02", "03"]);
        assert_eq!(codes("16"), ["04", "05"], "18은 같은 순간 건반 노트가 있어 빈 채널로");
    }

    #[test]
    fn unknown_lane_is_reported_instead_of_guessed() {
        let chart = mikazuki_parser::parse(
            "st",
            "12",
            "#LNE::UID:a/LID:Lane_LL_NEW\n#ARB::BPM:120/LEN:[192,48]\n#NOT::PTR:a/VAL:[0,1]/LNK:0\n",
        );
        let bms = to_bms(&chart, None);
        assert!(bms.warnings.iter().any(|w| w.contains("알 수 없는 레인의 노트 1개")));
        assert!(!bms.text.contains("#00016:"));
    }

    #[test]
    fn zero_offset_emits_no_line() {
        let chart = mikazuki_parser::parse("st", "x", &SAMPLE.replace("#TPO::VAL:-80.5", ""));
        assert!(!to_bms(&chart, None).text.contains("#BMSEDITER_OFFSET"));
    }

    #[test]
    fn grid_prefers_a_resolution_that_keeps_positions_exact() {
        // 1/128 마디 간격은 192 분할에서는 반올림되지만 서로 다른 칸에 들어간다.
        // 이런 경우에도 오차 없는 384 분할을 골라야 한다.
        let mut grid = EventGrid::default();
        for i in 0..3 {
            grid.place(i as f64 / 128.0, "11", "01", SlotKind::Tap);
        }
        let mut out = String::new();
        assert_eq!(grid.render(&mut out), 0);
        let line = out.trim_end();
        assert!(line.starts_with("#00011:010101"), "{line}");
        assert_eq!(line.len() - "#00011:".len(), 128 * 2, "{line}");
    }

    #[test]
    fn sanitizes_header_newlines_and_non_finite_values() {
        let chart = ParsedChart {
            song_id: "s".into(),
            chart_name: "EZ\r\n#BPM 999".into(),
            initial_bpm: f64::NAN,
            duration_sec: 1.0,
            lane_names: vec!["LANE_LL".into()],
            notes: vec![ParsedNote {
                time_sec: 0.0,
                end_time_sec: 0.0,
                measure_beat: f64::INFINITY,
                end_measure_beat: f64::INFINITY,
                lane_name: "LANE_LL".into(),
                kind: NoteKind::Tap,
            }],
            bpm_events: vec![
                crate::models::BpmEvent {
                    time_sec: f64::NAN,
                    measure_beat: 0.0,
                    bpm: f64::INFINITY,
                },
                crate::models::BpmEvent {
                    time_sec: 1.0,
                    measure_beat: 1.0,
                    bpm: f64::NAN,
                },
            ],
            raw_preview_text: String::new(),
        };
        let out = to_bms(&chart, Some("Safe\n#PLAYER 2\r\tTitle"));
        assert!(out
            .text
            .contains("#TITLE Safe #PLAYER 2  Title [EZ  #BPM 999]"));
        assert!(!out.text.contains("\n#PLAYER 2"));
        assert!(!out.text.contains("\n#BPM 999"));
        assert!(out.text.contains("#BPM 120\n"));
        assert!(!out.text.contains("NaN"));
        assert!(!out.text.contains("inf"));
        // 비유한 BPM 이벤트가 255개 초과 경고로 잘못 집계되지 않아야 함
        assert!(!out.warnings.iter().any(|w| w.contains("255")));
        assert_eq!(bpm_key(1e-10), None);
        assert_eq!(EventGrid::locate(1e18).0, i32::MAX);
    }

    /// 렌더 결과 한 줄에서 채워진 칸의 (마디 안 위치) 목록
    fn line_positions(line: &str) -> Vec<f64> {
        let data = &line[7..];
        let n = data.len() / 2;
        (0..n)
            .filter(|i| &data[i * 2..i * 2 + 2] != "00")
            .map(|i| i as f64 / n as f64)
            .collect()
    }

    #[test]
    fn grid_rounds_off_grid_notes_to_768ths() {
        // 5·7연음은 192분할로 놓으면 최대 1/384마디(BPM 120에서 5.2ms) 어긋난다
        for div in [5usize, 7, 11] {
            let mut grid = EventGrid::default();
            for i in 0..div {
                grid.place(i as f64 / div as f64, "11", "01", SlotKind::Tap);
            }
            let mut out = String::new();
            assert_eq!(grid.render(&mut out), 0);
            let got = line_positions(out.trim_end());
            assert_eq!(got.len(), div, "{out}");
            for (i, pos) in got.iter().enumerate() {
                assert!(
                    (pos - i as f64 / div as f64).abs() <= 0.5001 / 768.0,
                    "1/{div} #{i}: {pos}"
                );
            }
        }
    }

    #[test]
    fn grid_keeps_jittered_notes_on_the_192_grid() {
        // 음원 시각에서 되돌린 위치의 작은 흔들림 때문에 줄이 768칸으로 늘어나지 않는다
        let mut grid = EventGrid::default();
        grid.place(0.25 + 0.0005, "11", "01", SlotKind::Tap);
        grid.place(0.75 - 0.0005, "11", "01", SlotKind::Tap);
        let mut out = String::new();
        assert_eq!(grid.render(&mut out), 0);
        assert_eq!(out.trim_end(), "#00011:00010001");
    }

    #[test]
    fn grid_carries_only_near_measure_ends_to_the_next_measure() {
        let mut grid = EventGrid::default();
        grid.place(1.0 - 0.4 / 768.0, "11", "01", SlotKind::Tap);
        grid.place(3.0 - 1.4 / 768.0, "11", "01", SlotKind::Tap);
        let mut out = String::new();
        assert_eq!(grid.render(&mut out), 0);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "#00111:01");
        assert!(lines[1].starts_with("#00211:"), "{out}");
        assert_eq!(line_positions(lines[1]), vec![767.0 / 768.0]);
    }
}
