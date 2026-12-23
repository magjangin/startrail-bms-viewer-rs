/// Sixtar Gate: STARTRAIL의 `SXGTBIN_*` 텍스트 에셋을 복호화한다.
/// 알고리즘 (`Lyrebird.Encrypter` 실측):
///   RemovePrettyPrint(\r/\n) -> BoxInvert(8) -> Trim('F') -> DecodeAscii('X') -> InvertString
const BOX_SIZE: usize = 8;

pub fn looks_encrypted(text: &str) -> bool {
    let trimmed = text.trim_start_matches('\u{FEFF}').trim_start();
    if trimmed.is_empty() {
        return false;
    }
    let head: String = trimmed.chars().take(40).collect();
    !head.contains("#MKV::") && !head.contains("#BPM") && head.contains('X')
}

pub fn decrypt(raw: &str) -> String {
    decode(raw, 0x7F)
}

/// 곡 표처럼 한글·일본어가 섞인 글. 숫자가 UTF-16 글자 번호다.
pub fn decrypt_unicode(raw: &str) -> String {
    decode(raw, 0xFFFF)
}

fn decode(raw: &str, max_code: u16) -> String {
    let raw = raw.trim_start_matches('\u{FEFF}');
    if raw.is_empty() {
        return String::new();
    }

    let no_nl: Vec<char> = raw
        .chars()
        .filter(|&c| c != '\r' && c != '\n')
        .collect();

    let boxed = box_invert(&no_nl, BOX_SIZE);
    let trimmed = boxed.trim_matches('F');
    let mut codes = decode_codes(trimmed, max_code);
    codes.reverse();
    String::from_utf16_lossy(&codes)
}

fn box_invert(chars: &[char], k: usize) -> String {
    let chunks = chars.len() / k;
    let mut out = String::with_capacity(chars.len());
    for i in 0..chunks {
        let start = i * k;
        for j in (0..k).rev() {
            out.push(chars[start + j]);
        }
    }
    let rem_start = chunks * k;
    for &c in &chars[rem_start..] {
        out.push(c);
    }
    out
}

fn decode_codes(s: &str, max_code: u16) -> Vec<u16> {
    s.split('X')
        .filter_map(|token| token.parse().ok())
        .filter(|code| (1..=max_code).contains(code))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_utf8_bom_and_leading_whitespace() {
        assert!(!looks_encrypted("\u{FEFF}#MKV::10000\n#TPO::VAL:0"));
        assert!(!looks_encrypted("   \n\t#MKV::10000\n#TPO::VAL:0"));
        assert!(!looks_encrypted("\u{FEFF}   "));
        // "AB" 역순 = "BA" -> "66X65X" + "FF" -> 8자 뒤집기 = "FFX56X66"
        let enc = "FFX56X66";
        assert!(looks_encrypted(&format!("\u{FEFF}{enc}")));
        assert_eq!(decrypt(&format!("\u{FEFF}{enc}")), "AB");
        assert_eq!(decrypt("\u{FEFF}\r\nFFX56\r\nX66"), "AB");
        assert_eq!(decrypt("\u{FEFF}"), "");
    }

    #[test]
    fn unicode_tables_keep_korean_and_surrogate_pairs() {
        // "가A🎵"의 UTF-16 번호를 거꾸로 적고 8자씩 뒤집는다.
        let codes: Vec<u16> = "가A🎵".encode_utf16().collect();
        let plain: String = codes.iter().rev().map(|c| format!("{c}X")).collect();
        let padded = format!("{plain}{}", "F".repeat(plain.len().next_multiple_of(8) - plain.len()));
        let encrypted = box_invert(&padded.chars().collect::<Vec<_>>(), BOX_SIZE);
        assert_eq!(decrypt_unicode(&encrypted), "가A🎵");
        assert_eq!(decrypt(&encrypted), "A");
    }
}
