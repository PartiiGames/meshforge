//! PNG output of [`Texture`]s: thin map-packing wrappers over the crate's
//! one encoder, [`crate::io::png_encode`]: 8-bit sRGB colour, 8-bit linear
//! data maps, 16-bit greyscale heights, normals, and the glTF
//! occlusion-roughness-metallic pack.

use super::{linear_to_srgb, PbrTextures, Texture};
use crate::io::png_encode::{encode, encode_depth, PngColor, PngEncodeError};

#[inline]
fn q8(x: f32) -> u8 {
    (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn color(channels: usize) -> Result<PngColor, PngEncodeError> {
    match channels {
        1 => Ok(PngColor::Gray),
        3 => Ok(PngColor::Rgb),
        4 => Ok(PngColor::Rgba),
        c => Err(PngEncodeError(format!("{c} channels"))),
    }
}

/// 8-bit PNG of a texture: values 0..1, sRGB-encoded when `srgb`.
pub fn encode8(t: &Texture, srgb: bool) -> Result<Vec<u8>, PngEncodeError> {
    let px: Vec<u8> = t
        .data
        .iter()
        .map(|&x| q8(if srgb { linear_to_srgb(x) } else { x }))
        .collect();
    encode(t.width, t.height, color(t.channels as usize)?, &px)
}

/// 16-bit greyscale PNG of a 1-channel texture (heights).
pub fn encode16(t: &Texture) -> Result<Vec<u8>, PngEncodeError> {
    if t.channels != 1 {
        return Err(PngEncodeError("16-bit heights need 1 channel".into()));
    }
    let mut px = Vec::with_capacity(t.data.len() * 2);
    for &x in &t.data {
        let v = (x.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
        px.extend_from_slice(&v.to_be_bytes());
    }
    encode_depth(t.width, t.height, PngColor::Gray, 16, &px)
}

/// Normal map PNG: each component mapped -1..1 -> 0..255.
pub fn encode_normal(t: &Texture) -> Result<Vec<u8>, PngEncodeError> {
    let px: Vec<u8> = t.data.iter().map(|&x| q8(x * 0.5 + 0.5)).collect();
    encode(t.width, t.height, color(t.channels as usize)?, &px)
}

/// glTF pack: R = occlusion (1 without AO), G = roughness, B = metallic.
/// One image serves both `occlusion_texture` and
/// `metallic_roughness_texture`.
pub fn encode_orm(p: &PbrTextures) -> Result<Vec<u8>, PngEncodeError> {
    let n = p.roughness.data.len();
    let mut px = Vec::with_capacity(n * 3);
    for i in 0..n {
        px.push(p.ao.as_ref().map_or(255, |a| q8(a.data[i])));
        px.push(q8(p.roughness.data[i]));
        px.push(q8(p.metallic.data[i]));
    }
    encode(p.roughness.width, p.roughness.height, PngColor::Rgb, &px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_png_of_the_right_size() {
        let t = Texture {
            width: 3,
            height: 2,
            channels: 1,
            data: vec![0.0, 0.5, 1.0, 1.0, 0.5, 0.0],
        };
        let png = encode8(&t, false).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 3);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 2);
        assert_eq!(png[24], 8);
        let h = encode16(&t).unwrap();
        assert_eq!(h[24], 16);
    }
}
