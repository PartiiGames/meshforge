//! PNG output for baked maps: greyscale, RGB or RGBA, 8 or 16 bits per
//! channel. Quantises the float map and hands it to the crate's one PNG
//! encoder, [`crate::io::png_encode`] (deflate with the `png` feature,
//! stored blocks without).

use super::BakeError;
use crate::io::png_encode::{self, PngColor};

/// Upper bound on [`encode_png`]'s output size in bytes (checked before a
/// bake starts, so a too-large image is refused up front).
pub fn png_worst_case_bytes(w: u32, h: u32, channels: usize, depth: u8) -> u64 {
    png_encode::worst_case_bytes(w, h, channels, depth)
}

/// Encodes `data` (`channels` floats per texel in `[0, 1]`, row-major,
/// row 0 at the top) as PNG. `channels` is 1 (grey), 3 (RGB) or 4 (RGBA);
/// `depth` is 8 or 16. Values are clamped and rounded; NaN becomes 0.
/// Refuses (with [`BakeError::Invalid`]) a zero size, a side above 65,536
/// pixels (the encoder's limit; bakes stop at [`super::MAX_BAKE_SIZE`]),
/// another channel count or depth, or data of the wrong length.
pub fn encode_png(data: &[f32], w: u32, h: u32, channels: usize, depth: u8) -> Result<Vec<u8>, BakeError> {
    if w == 0 || h == 0 {
        return Err(BakeError::Invalid("size", format!("a PNG needs a non-zero size, got {w} x {h}")));
    }
    let color = match channels {
        1 => PngColor::Gray,
        3 => PngColor::Rgb,
        4 => PngColor::Rgba,
        _ => return Err(unsupported(channels, depth)),
    };
    if !matches!(depth, 8 | 16) {
        return Err(unsupported(channels, depth));
    }
    if data.len() as u64 != w as u64 * h as u64 * channels as u64 {
        return Err(BakeError::Invalid("data", "data length does not match the size".into()));
    }
    let maxv = if depth == 8 { 255.0 } else { 65535.0 };
    let q = |x: f32| (if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) } * maxv + 0.5) as u32;
    let bytes: Vec<u8> = if depth == 8 {
        data.iter().map(|&x| q(x) as u8).collect()
    } else {
        data.iter().flat_map(|&x| (q(x) as u16).to_be_bytes()).collect()
    };
    png_encode::encode_depth(w, h, color, depth, &bytes).map_err(|e| BakeError::Invalid("size", e.0))
}

fn unsupported(channels: usize, depth: u8) -> BakeError {
    BakeError::Invalid("bit_depth", format!("PNG of {channels} channels at {depth} bits is not supported"))
}

/// Decodes a PNG written by [`encode_png`] far enough for tests: returns
/// `(w, h, channels, depth, samples as f32 in [0,1])`. Row filters None
/// and Sub (the encoder's); zlib via miniz_oxide with `png`, stored blocks
/// without.
#[cfg(test)]
pub(crate) fn decode_png_for_tests(png: &[u8]) -> (u32, u32, usize, u8, Vec<f32>) {
    let mut i = 8;
    let (mut w, mut h, mut ch, mut depth) = (0, 0, 0, 0);
    let mut z = Vec::new();
    while i < png.len() {
        let len = u32::from_be_bytes(png[i..i + 4].try_into().unwrap()) as usize;
        let kind = &png[i + 4..i + 8];
        let body = &png[i + 8..i + 8 + len];
        match kind {
            b"IHDR" => {
                w = u32::from_be_bytes(body[0..4].try_into().unwrap());
                h = u32::from_be_bytes(body[4..8].try_into().unwrap());
                depth = body[8];
                ch = match body[9] {
                    0 => 1,
                    2 => 3,
                    _ => 4,
                };
            }
            b"IDAT" => z.extend_from_slice(body),
            _ => {}
        }
        i += 12 + len;
    }
    #[cfg(feature = "png")]
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib(&z).unwrap();
    #[cfg(not(feature = "png"))]
    let raw = {
        let mut raw = Vec::new();
        let mut k = 2;
        loop {
            let last = z[k] & 1;
            let n = u16::from_le_bytes([z[k + 1], z[k + 2]]) as usize;
            raw.extend_from_slice(&z[k + 5..k + 5 + n]);
            k += 5 + n;
            if last == 1 {
                break raw;
            }
        }
    };
    let bpp = ch * depth as usize / 8;
    let stride = w as usize * bpp;
    let mut img = vec![0u8; stride * h as usize];
    for y in 0..h as usize {
        let f = raw[y * (stride + 1)];
        assert!(f <= 1, "filter {f}");
        for x in 0..stride {
            let a = if f == 1 && x >= bpp { img[y * stride + x - bpp] } else { 0 };
            img[y * stride + x] = raw[y * (stride + 1) + 1 + x].wrapping_add(a);
        }
    }
    let vals = if depth == 8 {
        img.iter().map(|&v| v as f32 / 255.0).collect()
    } else {
        img.chunks(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]) as f32 / 65535.0)
            .collect()
    };
    (w, h, ch, depth, vals)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_bad_input() {
        assert!(encode_png(&[], 0, 4, 1, 8).is_err());
        assert!(encode_png(&[], 4, 0, 1, 8).is_err());
        assert!(encode_png(&[0.0; 4], 2, 2, 2, 8).is_err());
        assert!(encode_png(&[0.0; 4], 2, 2, 1, 12).is_err());
        assert!(encode_png(&[0.0; 3], 2, 2, 1, 8).is_err());
    }

    #[test]
    fn noise_stays_under_the_worst_case() {
        let (w, h) = (64u32, 64u32);
        let mut x = 12345u32;
        let data: Vec<f32> = (0..w * h * 3)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x % 65536) as f32 / 65535.0
            })
            .collect();
        let png = encode_png(&data, w, h, 3, 16).unwrap();
        assert!((png.len() as u64) <= png_worst_case_bytes(w, h, 3, 16), "{}", png.len());
    }

    #[test]
    fn round_trips_grey16_and_rgb8() {
        let (w, h) = (37u32, 23u32);
        for (ch, depth) in [(1usize, 16u8), (3, 8), (4, 8), (1, 8), (4, 16)] {
            let data: Vec<f32> = (0..(w * h) as usize * ch)
                .map(|i| ((i * 7919) % 1000) as f32 / 999.0 * if i % 5 == 0 { 0.0 } else { 1.0 })
                .collect();
            let png = encode_png(&data, w, h, ch, depth).unwrap();
            assert!((png.len() as u64) <= png_worst_case_bytes(w, h, ch, depth));
            let (w2, h2, ch2, d2, back) = decode_png_for_tests(&png);
            assert_eq!((w2, h2, ch2, d2), (w, h, ch, depth));
            let tol = if depth == 8 { 0.5 / 255.0 + 1e-6 } else { 0.5 / 65535.0 + 1e-6 };
            for (a, b) in data.iter().zip(&back) {
                assert!((a - b).abs() <= tol);
            }
        }
    }

    /// The crate's PNG decoder reads bake output too.
    #[cfg(feature = "png")]
    #[test]
    fn io_png_reads_bake_output() {
        let data: Vec<f32> = (0..16 * 8 * 3).map(|i| (i % 17) as f32 / 16.0).collect();
        for depth in [8u8, 16] {
            let r = crate::io::png::decode(&encode_png(&data, 16, 8, 3, depth).unwrap()).unwrap();
            assert_eq!((r.width, r.height, r.channels), (16, 8, 3));
            for (a, b) in data.iter().zip(&r.data) {
                assert!((a - b).abs() < 0.5 / 255.0 + 1e-6);
            }
        }
    }

    #[cfg(feature = "png")]
    #[test]
    fn smooth_maps_compress() {
        let (w, h) = (256u32, 256u32);
        let data: Vec<f32> = (0..w * h).map(|i| (i % w) as f32 / w as f32).collect();
        let png = encode_png(&data, w, h, 1, 8).unwrap();
        assert!(png.len() < (w * h) as usize / 4, "{} bytes", png.len());
    }
}
