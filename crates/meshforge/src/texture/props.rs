//! Small texture maps for ready-made props (the `asset` command): neutral
//! base colours that a material's colour tints, a palette instead of true
//! colour (a third to a half of the bytes), and an alpha-tested foliage
//! atlas.

use super::{linear_to_srgb, presets, Recipe, TexError};
use crate::io::png_encode::{chunk, encode_indexed};

/// Linear grey the mean of a neutral map sits at: the material's colour
/// divided by this is the factor that gives that colour on average.
pub const NEUTRAL: f32 = 0.65;

/// One encoded map: `base_color`, `normal` or `orm`; width, height, PNG.
pub type PropMap = (&'static str, u32, u32, Vec<u8>);

fn q8(x: f32) -> u8 {
    (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Length of the `IEND` chunk every PNG ends with.
const IEND: usize = 12;

fn fnv(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// The `tEXt` chunk that marks a map as ours: what it is and a hash of the
/// file before the chunk.
fn mark(body: &[u8], name: &str, map: &str) -> Vec<u8> {
    let text = format!("meshforge\0asset {name} {map} {:016x}", fnv(body));
    let mut out = Vec::new();
    chunk(&mut out, b"tEXt", text.as_bytes());
    out
}

/// Whether `png` is, byte for byte, a map [`prop_maps`] made for `name` and
/// `map` (checked by its mark, so nothing is generated).
pub fn is_prop_map(png: &[u8], name: &str, map: &str) -> bool {
    let len = mark(&[], name, map).len() + IEND;
    png.len() > len && {
        let (body, end) = png.split_at(png.len() - len);
        end[..len - IEND] == mark(body, name, map)[..]
    }
}

fn png(w: u32, h: u32, px: &[[u8; 4]], colors: usize) -> Result<Vec<u8>, TexError> {
    let (palette, index) = quantize(px, colors);
    encode_indexed(w, h, &palette, &index).map_err(|e| TexError(e.0))
}

/// The maps of preset `name` (or `foliage` or `strata`) named in `want`, at the
/// preset's own size, encoded as palette PNGs: a neutral `base_color`,
/// `normal` (when the preset has one) and `orm`. Each carries a mark that
/// [`is_prop_map`] knows it by.
pub fn prop_maps(name: &str, want: &[&str]) -> Result<Vec<PropMap>, TexError> {
    let mut maps = plain_maps(name, want)?;
    for (map, .., png) in &mut maps {
        let at = png.len() - IEND;
        let mark = mark(&png[..at], name, map);
        png.splice(at..at, mark);
    }
    Ok(maps)
}

fn plain_maps(name: &str, want: &[&str]) -> Result<Vec<PropMap>, TexError> {
    if name == "foliage" {
        let n = 512;
        return Ok(vec![(
            "base_color",
            n,
            n,
            png(n, n, &super::foliage(n), 96)?,
        )]);
    }
    let mut r: Recipe = match name {
        "strata" => Recipe::from_json(include_str!("presets/strata.json"))?,
        _ => presets::get(name)?,
    };
    if !want.contains(&"normal") {
        r.normal = None;
    }
    let t = super::generate(&r)?;
    let (w, h) = (t.base_color.width, t.base_color.height);
    let n = (w * h) as usize;
    let mut mean = [0.0f64; 3];
    for p in t.base_color.data.chunks_exact(3) {
        for k in 0..3 {
            mean[k] += f64::from(p[k]);
        }
    }
    let k = mean.map(|m| NEUTRAL / (m / n as f64).max(1e-3) as f32);
    let base: Vec<[u8; 4]> = t
        .base_color
        .data
        .chunks_exact(3)
        .map(|p| {
            let c = |i: usize| q8(linear_to_srgb((p[i] * k[i]).min(1.0)));
            [c(0), c(1), c(2), 255]
        })
        .collect();
    let mut out = Vec::new();
    if want.contains(&"base_color") {
        out.push(("base_color", w, h, png(w, h, &base, 64)?));
    }
    if let Some(nm) = &t.normal {
        let px: Vec<[u8; 4]> = nm
            .data
            .chunks_exact(3)
            .map(|p| {
                [
                    q8(p[0] * 0.5 + 0.5),
                    q8(p[1] * 0.5 + 0.5),
                    q8(p[2] * 0.5 + 0.5),
                    255,
                ]
            })
            .collect();
        out.push(("normal", w, h, png(w, h, &px, 160)?));
    }
    if !want.contains(&"orm") {
        return Ok(out);
    }
    let orm: Vec<[u8; 4]> = (0..n)
        .map(|i| [255, q8(t.roughness.data[i]), q8(t.metallic.data[i]), 255])
        .collect();
    out.push(("orm", w, h, png(w, h, &orm, 24)?));
    Ok(out)
}

/// Reduces an image to at most `colors` (<= 256) RGBA colours by median
/// cut (Heckbert 1982): boxes of colours are halved at the weighted median
/// of their longest side, widest first, and each box becomes its mean.
/// Integers only: the same result everywhere. Returns the palette and one
/// index per pixel.
pub fn quantize(px: &[[u8; 4]], colors: usize) -> (Vec<[u8; 4]>, Vec<u8>) {
    let mut count = std::collections::BTreeMap::new();
    for p in px {
        *count.entry(*p).or_insert(0u64) += 1;
    }
    // A box's longest side: `(length, channel)`.
    let span = |b: &[([u8; 4], u64)]| {
        (0..4)
            .map(|k| {
                let lo = b.iter().map(|c| c.0[k]).min().unwrap_or(0);
                let hi = b.iter().map(|c| c.0[k]).max().unwrap_or(0);
                (u64::from(hi - lo), k)
            })
            .max_by_key(|&(l, k)| (l, 3 - k))
            .unwrap_or((0, 0))
    };
    let mut boxes: Vec<Vec<([u8; 4], u64)>> = vec![count.iter().map(|(c, n)| (*c, *n)).collect()];
    while boxes.len() < colors.clamp(1, 256) {
        // Widest first, weighted a little by how much of the image it is.
        let score = |b: &Vec<([u8; 4], u64)>| {
            let n: u64 = b.iter().map(|c| c.1).sum();
            let l = span(b).0;
            l * l * (n.isqrt() + 1)
        };
        let Some((i, best)) = boxes
            .iter()
            .map(score)
            .enumerate()
            .max_by_key(|&(i, s)| (s, usize::MAX - i))
        else {
            break;
        };
        if best == 0 {
            break;
        }
        let mut b = std::mem::take(&mut boxes[i]);
        let (_, k) = span(&b);
        b.sort_by_key(|c| (c.0[k], c.0));
        let half: u64 = b.iter().map(|c| c.1).sum::<u64>() / 2;
        let mut sum = 0;
        let mut at = 1;
        for (j, c) in b.iter().enumerate() {
            sum += c.1;
            if sum >= half {
                at = (j + 1).clamp(1, b.len() - 1);
                break;
            }
        }
        let rest = b.split_off(at);
        boxes[i] = b;
        boxes.push(rest);
    }
    let mut palette = Vec::with_capacity(boxes.len());
    let mut index = std::collections::BTreeMap::new();
    for (i, b) in boxes.iter().enumerate() {
        let n: u64 = b.iter().map(|c| c.1).sum::<u64>().max(1);
        palette.push([0, 1, 2, 3].map(|k| {
            let s: u64 = b.iter().map(|c| u64::from(c.0[k]) * c.1).sum();
            ((s + n / 2) / n) as u8
        }));
        for c in b {
            index.insert(c.0, i as u8);
        }
    }
    (palette, px.iter().map(|p| index[p]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantize_keeps_few_colours_and_bounds_many() {
        let px = [[1, 2, 3, 255], [9, 9, 9, 0], [1, 2, 3, 255]];
        let (pal, ix) = quantize(&px, 64);
        assert_eq!(pal.len(), 2);
        assert_eq!([pal[ix[0] as usize], pal[ix[1] as usize]], [px[0], px[1]]);
        let many: Vec<[u8; 4]> = (0..4096u32)
            .map(|i| [(i % 256) as u8, (i / 16) as u8, 7, 255])
            .collect();
        let (pal, ix) = quantize(&many, 64);
        assert_eq!((pal.len(), ix.len()), (64, 4096));
        let worst = many
            .iter()
            .zip(&ix)
            .map(|(p, &i)| {
                (0..3)
                    .map(|k| p[k].abs_diff(pal[i as usize][k]))
                    .max()
                    .unwrap()
            })
            .max()
            .unwrap();
        assert!(worst < 40, "{worst}");
    }

    #[test]
    fn prop_maps_are_small_neutral_and_decode() {
        let used = [
            "wood_grain",
            "iron",
            "rock",
            "strata",
            "masonry",
            "roof_tiles",
            "plaster",
            "glass",
            "leather",
            "bark",
            "foliage",
        ];
        for name in used {
            let all = ["base_color", "normal", "orm"];
            let maps = prop_maps(name, &all).unwrap();
            let mut bytes = 0;
            for (map, w, h, png) in &maps {
                bytes += png.len();
                let r = crate::io::png::decode(png).unwrap();
                assert_eq!((r.width, r.height), (*w, *h), "{name} {map}");
                assert!(is_prop_map(png, name, map), "{name} {map}");
                assert!(!is_prop_map(png, name, "other"));
                assert!(!is_prop_map(png, "other", map));
                let mut edited = png.clone();
                edited[png.len() / 2] ^= 1;
                assert!(!is_prop_map(&edited, name, map));
                assert!(!is_prop_map(&png[..40], name, map));
            }
            assert!(bytes < 180_000, "{name}: {bytes} bytes");
            assert_eq!(
                maps,
                prop_maps(name, &all).unwrap(),
                "{name}: deterministic"
            );
        }
    }
}
