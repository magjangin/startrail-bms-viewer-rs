//! Unity Texture2D의 픽셀 데이터를 PNG로 바꾼다. Unity는 아래 줄부터 저장하므로 위아래를 뒤집는다.
//!
//! `-rs` 뷰어 일곱 곳(deflate·grc·muse-dash·pastel-parade·pump-it-up-rise·stargazer·startrail)이
//! 같은 파일을 쓴다. 한 곳만 고치지 말 것.

use std::io::Cursor;

const MAX_DIM: usize = 16_384;
/// 손상된 치수로 몇 GB를 잡지 않게 하는 상한 (8192×8192까지).
const MAX_PIXELS: usize = 64 * 1024 * 1024;

/// `format`은 Unity `TextureFormat` 번호다. 모르는 형식이거나 데이터가 모자라면 `None`.
pub fn encode(data: &[u8], width: usize, height: usize, format: i32) -> Option<Vec<u8>> {
    let mut rgba = decode_rgba(data, width, height, format)?;
    flip_rows(&mut rgba, width.checked_mul(4)?);

    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(
        Cursor::new(&mut out),
        u32::try_from(width).ok()?,
        u32::try_from(height).ok()?,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&rgba).ok()?;
    writer.finish().ok()?;
    Some(out)
}

fn flip_rows(rgba: &mut [u8], row_bytes: usize) {
    let mut rows = rgba.chunks_exact_mut(row_bytes);
    while let (Some(top), Some(bottom)) = (rows.next(), rows.next_back()) {
        top.swap_with_slice(bottom);
    }
}

fn decode_rgba(data: &[u8], w: usize, h: usize, format: i32) -> Option<Vec<u8>> {
    use texture2ddecoder as tex;

    if !(1..=MAX_DIM).contains(&w) || !(1..=MAX_DIM).contains(&h) {
        return None;
    }
    let pixels = w * h;
    if pixels > MAX_PIXELS {
        return None;
    }
    match format {
        // RGB24 / RGBA32 / ARGB32 / BGRA32
        3 => unpack::<3>(data, pixels, |c| [c[0], c[1], c[2], 255]),
        4 => unpack::<4>(data, pixels, |c| *c),
        5 => unpack::<4>(data, pixels, |c| [c[1], c[2], c[3], c[0]]),
        14 => unpack::<4>(data, pixels, |c| [c[2], c[1], c[0], c[3]]),
        // DXT1 (BC1) / DXT5 (BC3) / BC7
        10 => decode_blocks(data, w, h, 4, 8, tex::decode_bc1),
        12 => decode_blocks(data, w, h, 4, 16, tex::decode_bc3),
        25 => decode_blocks(data, w, h, 4, 16, tex::decode_bc7),
        // DXT1Crunched / DXT5Crunched / ETC_RGB4Crunched / ETC2_RGBA8Crunched (압축본이라 최소 길이를 모른다)
        28 | 29 | 64 | 65 => decode_with(data, w, h, tex::decode_unity_crunch)
            .or_else(|| decode_with(data, w, h, tex::decode_crunch)),
        // ETC_RGB4 / ETC2_RGB / ETC2_RGBA8
        34 => decode_blocks(data, w, h, 4, 8, tex::decode_etc1),
        45 => decode_blocks(data, w, h, 4, 8, tex::decode_etc2_rgb),
        47 => decode_blocks(data, w, h, 4, 16, tex::decode_etc2_rgba8),
        // ASTC_4x4 / ASTC_6x6 / ASTC_8x8
        48 => decode_blocks(data, w, h, 4, 16, tex::decode_astc_4_4),
        50 => decode_blocks(data, w, h, 6, 16, tex::decode_astc_6_6),
        52 => decode_blocks(data, w, h, 8, 16, tex::decode_astc_8_8),
        _ => None,
    }
}

/// 압축하지 않은 형식. `N`은 한 픽셀의 바이트 수.
fn unpack<const N: usize>(
    data: &[u8],
    pixels: usize,
    to_rgba: impl Fn(&[u8; N]) -> [u8; 4],
) -> Option<Vec<u8>> {
    let source = data.get(..pixels.checked_mul(N)?)?;
    let mut out = Vec::new();
    out.try_reserve_exact(pixels.checked_mul(4)?).ok()?;
    for pixel in source.as_chunks::<N>().0 {
        out.extend_from_slice(&to_rgba(pixel));
    }
    Some(out)
}

/// 블록 압축 형식. 손상된 큰 치수로 거대한 버퍼를 잡기 전에 데이터 길이부터 확인한다.
fn decode_blocks<E>(
    data: &[u8],
    w: usize,
    h: usize,
    block: usize,
    bytes_per_block: usize,
    decoder: impl FnOnce(&[u8], usize, usize, &mut [u32]) -> Result<(), E>,
) -> Option<Vec<u8>> {
    let blocks = w.div_ceil(block) * h.div_ceil(block);
    if data.len() < blocks * bytes_per_block {
        return None;
    }
    decode_with(data, w, h, decoder)
}

fn decode_with<E>(
    data: &[u8],
    w: usize,
    h: usize,
    decoder: impl FnOnce(&[u8], usize, usize, &mut [u32]) -> Result<(), E>,
) -> Option<Vec<u8>> {
    if data.is_empty() {
        return None;
    }
    let mut bgra = Vec::new();
    bgra.try_reserve_exact(w * h).ok()?;
    bgra.resize(w * h, 0u32);
    decoder(data, w, h, &mut bgra).ok()?;

    let mut out = Vec::new();
    out.try_reserve_exact(bgra.len() * 4).ok()?;
    for pixel in &bgra {
        let [b, g, r, a] = pixel.to_le_bytes();
        out.extend_from_slice(&[r, g, b, a]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_FORMATS: [i32; 17] = [
        3, 4, 5, 10, 12, 14, 25, 28, 29, 34, 45, 47, 48, 50, 52, 64, 65,
    ];

    fn read_back(png: &[u8]) -> Vec<u8> {
        let mut reader = png::Decoder::new(Cursor::new(png)).read_info().unwrap();
        let mut out = vec![0; reader.output_buffer_size()];
        reader.next_frame(&mut out).unwrap();
        out
    }

    #[test]
    fn png_is_flipped_for_odd_and_even_heights() {
        const R: [u8; 4] = [255, 0, 0, 255];
        const G: [u8; 4] = [0, 255, 0, 255];
        const B: [u8; 4] = [0, 0, 255, 255];
        let odd = encode(&[R, R, G, G, B, B].concat(), 2, 3, 4).unwrap();
        assert_eq!(read_back(&odd), [B, B, G, G, R, R].concat());
        let even = encode(&[R, G].concat(), 1, 2, 4).unwrap();
        assert_eq!(read_back(&even), [G, R].concat());
    }

    #[test]
    fn uncompressed_formats_put_channels_in_rgba_order() {
        assert_eq!(decode_rgba(&[1, 2, 3], 1, 1, 3), Some(vec![1, 2, 3, 255]));
        assert_eq!(decode_rgba(&[1, 2, 3, 4], 1, 1, 4), Some(vec![1, 2, 3, 4]));
        assert_eq!(decode_rgba(&[4, 1, 2, 3], 1, 1, 5), Some(vec![1, 2, 3, 4]));
        assert_eq!(decode_rgba(&[3, 2, 1, 4], 1, 1, 14), Some(vec![1, 2, 3, 4]));
    }

    #[test]
    fn dxt1_solid_red_block_decodes_to_red() {
        // 두 끝 색이 모두 RGB565 빨강(0xF800), 모든 픽셀이 첫 색
        let block = [0x00, 0xF8, 0x00, 0xF8, 0, 0, 0, 0];
        assert_eq!(
            decode_rgba(&block, 4, 4, 10),
            Some([255u8, 0, 0, 255].repeat(16))
        );
    }

    #[test]
    fn bad_sizes_and_short_data_return_none_for_every_format() {
        for format in ALL_FORMATS {
            assert!(encode(&[], 4, 4, format).is_none(), "빈 데이터 {format}");
            assert!(encode(&[0; 64], 0, 4, format).is_none(), "너비 0 {format}");
            assert!(encode(&[0; 64], 4, 0, format).is_none(), "높이 0 {format}");
            assert!(encode(&[0; 64], MAX_DIM + 1, 1, format).is_none());
            assert!(encode(&[0; 64], usize::MAX, 2, format).is_none());
        }
        for format in [3, 4, 5, 10, 12, 14, 25, 34, 45, 47, 48, 50, 52] {
            assert!(encode(&[0; 4], 4096, 4096, format).is_none(), "{format}");
        }
        assert!(encode(&[0; 64], 4, 4, 999).is_none());
    }
}
