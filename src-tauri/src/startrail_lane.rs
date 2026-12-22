//! STARTRAIL 채보의 레인 이름(LID)을 역할과 sxtg2 채널로 바꾼다.
//!
//! 근거: 게임 `RhythmGame.LaneIndex`(LL=0, L=1, R=2, RR=3, LT=4, RT=5, GATE=6, OPEN=9)와
//! sxtg2 `BmsParser.LaneMapping`(16→0, 11→1, 12→2, 13→3, 14→4, 15→5, 18→6).
//! 이름은 반드시 통째로 비교한다. 부분 일치로 찾으면 `Lane_BAR_LINE`이 `_L`에 걸려 마디선이 노트가 된다.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneRole {
    /// 모르는 이름. BMS로 내보내지 않고 경고로 알린다.
    Unknown,
    /// 플레이어가 치는 건반과 그 BMS 채널
    Key(&'static str),
    /// 게이트 열림/닫힘 (`GateMarker`, 게임의 OPEN 레인)
    GateOpen,
    /// 마디선·연출 마커. 노트가 아니다.
    Decoration,
}

/// 게이트 열림/닫힘(04/05)을 놓을 채널 순서. 모드는 채널과 무관하게 OPEN 레인으로 모은다.
pub const GATE_CHANNELS: [&str; 7] = ["18", "16", "11", "12", "13", "14", "15"];

pub fn role_of(lane_name: &str) -> LaneRole {
    let upper = lane_name.trim().to_ascii_uppercase();
    match upper.strip_prefix("LANE_").unwrap_or(&upper) {
        "LL" => LaneRole::Key("16"),
        "L" => LaneRole::Key("11"),
        "R" => LaneRole::Key("12"),
        "RR" => LaneRole::Key("13"),
        "LT" => LaneRole::Key("14"),
        "RT" => LaneRole::Key("15"),
        "GATE" => LaneRole::Key("18"),
        "GATEMARKER" => LaneRole::GateOpen,
        "BAR_LINE" => LaneRole::Decoration,
        name if name.starts_with("EFFECT") => LaneRole::Decoration,
        _ => LaneRole::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lanes_follow_game_lane_index_and_mod_mapping() {
        for (lane, channel) in [
            ("Lane_LL", "16"),
            ("Lane_L", "11"),
            ("Lane_R", "12"),
            ("Lane_RR", "13"),
            ("Lane_LT", "14"),
            ("Lane_RT", "15"),
            ("Lane_GATE", "18"),
            ("Lane_Gate", "18"),
            ("LL", "16"),
        ] {
            assert_eq!(role_of(lane), LaneRole::Key(channel), "{lane}");
        }
        for lane in ["Lane_BAR_LINE", "Lane_EFFECT", "Lane_EFFECT2"] {
            assert_eq!(role_of(lane), LaneRole::Decoration, "{lane}");
        }
        assert_eq!(role_of("GateMarker"), LaneRole::GateOpen);
        assert_eq!(role_of("Lane_LL_NEW"), LaneRole::Unknown);
    }
}
