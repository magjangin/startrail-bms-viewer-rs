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
    let ascii = decode_ascii(trimmed);
    ascii.chars().rev().collect()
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

fn decode_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len() / 3);
    for token in s.split('X') {
        if token.is_empty() {
            continue;
        }
        if let Ok(code) = token.parse::<u32>() {
            if code > 0 && code < 128 {
                out.push(code as u8 as char);
            }
        }
    }
    out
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
}
