//! Deterministic PNG encoding of [`Texture`]s (zlib via miniz_oxide,
//! MIT OR Zlib OR Apache-2.0): 8-bit sRGB colour, 8-bit linear data maps,
//! 16-bit greyscale heights, and the glTF occlusion-roughness-metallic pack.

use super::{linear_to_srgb, PbrTextures, Texture};

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    c ^ 0xFFFF_FFFF
}

fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(ty);
    out.extend_from_slice(data);
    let c = crc32(&out[start..]);
    out.extend_from_slice(&c.to_be_bytes());
}

/// Encodes raw samples: `channels` 1 (grey) or 3 (RGB), `depth` 8 or 16
/// (16-bit samples big-endian in `px`). Up filter, deflate level 3.
pub fn encode_raw(width: u32, height: u32, channels: u8, depth: u8, px: &[u8]) -> Vec<u8> {
    assert!(matches!(channels, 1 | 3) && matches!(depth, 8 | 16));
    let stride = width as usize * channels as usize * (depth as usize / 8);
    assert_eq!(px.len(), stride * height as usize);
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    let mut prev: &[u8] = &[];
    for row in px.chunks_exact(stride.max(1)).take(height as usize) {
        raw.push(2); // Up
        if prev.is_empty() {
            raw.extend_from_slice(row);
        } else {
            raw.extend(row.iter().zip(prev).map(|(a, b)| a.wrapping_sub(*b)));
        }
        prev = row;
    }
    let z = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 3);
    let mut out = Vec::with_capacity(z.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    let ct = if channels == 1 { 0 } else { 2 };
    ihdr.extend_from_slice(&[depth, ct, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    // No colour-space chunks: glTF fixes the space per texture slot
    // (base colour and emissive sRGB, the rest linear).
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[inline]
fn q8(x: f32) -> u8 {
    (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// 8-bit PNG of a texture: values 0..1, sRGB-encoded when `srgb`.
pub fn encode8(t: &Texture, srgb: bool) -> Vec<u8> {
    let px: Vec<u8> = t
        .data
        .iter()
        .map(|&x| q8(if srgb { linear_to_srgb(x) } else { x }))
        .collect();
    encode_raw(t.width, t.height, t.channels as u8, 8, &px)
}

/// 16-bit greyscale PNG of a 1-channel texture (heights).
pub fn encode16(t: &Texture) -> Vec<u8> {
    assert_eq!(t.channels, 1);
    let mut px = Vec::with_capacity(t.data.len() * 2);
    for &x in &t.data {
        let v = (x.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
        px.extend_from_slice(&v.to_be_bytes());
    }
    encode_raw(t.width, t.height, 1, 16, &px)
}

/// Normal map PNG: each component mapped -1..1 -> 0..255.
pub fn encode_normal(t: &Texture) -> Vec<u8> {
    let px: Vec<u8> = t.data.iter().map(|&x| q8(x * 0.5 + 0.5)).collect();
    encode_raw(t.width, t.height, 3, 8, &px)
}

/// glTF pack: R = occlusion (1 without AO), G = roughness, B = metallic.
/// One image serves both `occlusion_texture` and
/// `metallic_roughness_texture`.
pub fn encode_orm(p: &PbrTextures) -> Vec<u8> {
    let n = p.roughness.data.len();
    let mut px = Vec::with_capacity(n * 3);
    for i in 0..n {
        px.push(p.ao.as_ref().map_or(255, |a| q8(a.data[i])));
        px.push(q8(p.roughness.data[i]));
        px.push(q8(p.metallic.data[i]));
    }
    encode_raw(p.roughness.width, p.roughness.height, 3, 8, &px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_the_png_spec_value() {
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }

    #[test]
    fn round_trips_through_inflate() {
        let t = Texture {
            width: 3,
            height: 2,
            channels: 1,
            data: vec![0.0, 0.5, 1.0, 1.0, 0.5, 0.0],
        };
        let png = encode8(&t, false);
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        // IDAT follows IHDR (8 + 25 bytes).
        let len = u32::from_be_bytes(png[33..37].try_into().unwrap()) as usize;
        assert_eq!(&png[37..41], b"IDAT");
        let raw = miniz_oxide::inflate::decompress_to_vec_zlib(&png[41..41 + len]).unwrap();
        assert_eq!(raw, vec![2, 0, 128, 255, 2, 255, 0, 1]);
    }
}
