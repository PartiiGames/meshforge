//! A small PNG decoder for texture maps that drive geometry (hair groom
//! maps): every colour type (grey, RGB, palette, grey + alpha, RGBA), bit
//! depths 1 to 16, all five row filters, written from the PNG specification
//! (W3C / ISO 15948). Interlaced (Adam7) files are refused with a clear
//! error. zlib inflate is `miniz_oxide` (MIT OR Zlib OR Apache-2.0).
//!
//! Output is linear floats in `[0, 1]` as stored (no gamma or sRGB
//! conversion: a painted map's 0.5 is 0.5), 1 to 4 channels per texel,
//! row 0 at the top (the glTF UV convention: v grows downwards).

/// A decoded image.
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
    /// Channels per texel: 1 grey, 2 grey + alpha, 3 RGB, 4 RGBA (a palette
    /// gives 3, or 4 with a `tRNS` chunk).
    pub channels: u32,
    /// `width x height x channels` values in `[0, 1]`, row-major from the top.
    pub data: Vec<f32>,
}

/// Most texels a decoded map may have (64 Mi: 16k x 4k).
pub const MAX_TEXELS: u64 = 1 << 26;

/// A decode error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PngError(pub String);

impl std::fmt::Display for PngError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PNG: {}", self.0)
    }
}

impl std::error::Error for PngError {}

fn err<T>(m: impl Into<String>) -> Result<T, PngError> {
    Err(PngError(m.into()))
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Decodes a PNG file.
pub fn decode(bytes: &[u8]) -> Result<Decoded, PngError> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 8 || bytes[..8] != SIG {
        return err("not a PNG file");
    }
    let mut i = 8;
    let mut ihdr: Option<(u32, u32, u8, u8, u8)> = None;
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();
    while i + 12 <= bytes.len() {
        let len = be32(&bytes[i..]) as usize;
        let kind = &bytes[i + 4..i + 8];
        let Some(end) = (i + 8).checked_add(len).filter(|&e| e + 4 <= bytes.len()) else {
            return err("truncated chunk");
        };
        let body = &bytes[i + 8..end];
        match kind {
            b"IHDR" => {
                if body.len() != 13 {
                    return err("bad IHDR");
                }
                if body[10] != 0 || body[11] != 0 {
                    return err("unknown compression or filter method");
                }
                if body[12] != 0 {
                    return err("interlaced (Adam7) PNG is not supported; save it without interlacing");
                }
                ihdr = Some((be32(body), be32(&body[4..]), body[8], body[9], body[12]));
            }
            b"PLTE" => palette = body.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
            b"tRNS" => trns = body.to_vec(),
            b"IDAT" => {
                if idat.len() + body.len() > (1 << 30) {
                    return err("image data over 1 GiB");
                }
                idat.extend_from_slice(body);
            }
            b"IEND" => break,
            _ => {}
        }
        i = end + 4;
    }
    let Some((w, h, depth, ctype, _)) = ihdr else {
        return err("no IHDR chunk");
    };
    if w == 0 || h == 0 {
        return err("zero-sized image");
    }
    if w as u64 * h as u64 > MAX_TEXELS {
        return err(format!("{w} x {h} texels, over the {MAX_TEXELS} limit"));
    }
    let samples: usize = match (ctype, depth) {
        (0, 1 | 2 | 4 | 8 | 16) => 1,
        (2, 8 | 16) => 3,
        (3, 1 | 2 | 4 | 8) => 1,
        (4, 8 | 16) => 2,
        (6, 8 | 16) => 4,
        _ => return err(format!("colour type {ctype} with bit depth {depth} is not valid PNG")),
    };
    if ctype == 3 && palette.is_empty() {
        return err("palette image without PLTE");
    }
    let bits_pp = samples * depth as usize;
    let stride = (w as usize * bits_pp).div_ceil(8);
    let bpp = bits_pp.div_ceil(8).max(1);
    let want = (stride + 1) * h as usize;
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&idat, want)
        .map_err(|_| PngError("corrupt or oversized image data".into()))?;
    if raw.len() < want {
        return err("image data too short");
    }
    // Unfilter in place, row by row.
    let mut px = vec![0u8; stride * h as usize];
    for y in 0..h as usize {
        let f = raw[y * (stride + 1)];
        let src = &raw[y * (stride + 1) + 1..(y + 1) * (stride + 1)];
        let (prev, cur) = px.split_at_mut(y * stride);
        let up = if y > 0 { &prev[(y - 1) * stride..] } else { &[][..] };
        let cur = &mut cur[..stride];
        for x in 0..stride {
            let a = if x >= bpp { cur[x - bpp] as i16 } else { 0 };
            let b = if y > 0 { up[x] as i16 } else { 0 };
            let c = if y > 0 && x >= bpp { up[x - bpp] as i16 } else { 0 };
            let pred = match f {
                0 => 0,
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                4 => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                _ => return err(format!("unknown row filter {f}")),
            };
            cur[x] = src[x].wrapping_add(pred as u8);
        }
    }
    // Samples to floats.
    let maxv = ((1u32 << depth) - 1) as f32;
    let sample = |row: &[u8], k: usize| -> u32 {
        match depth {
            16 => u16::from_be_bytes([row[2 * k], row[2 * k + 1]]) as u32,
            8 => row[k] as u32,
            d => {
                let bit = k * d as usize;
                ((row[bit / 8] >> (8 - d as usize - bit % 8)) as u32) & ((1 << d) - 1)
            }
        }
    };
    let out_ch = if ctype == 3 { if trns.is_empty() { 3 } else { 4 } } else { samples };
    let mut data = Vec::with_capacity(w as usize * h as usize * out_ch);
    for y in 0..h as usize {
        let row = &px[y * stride..(y + 1) * stride];
        for x in 0..w as usize {
            if ctype == 3 {
                let k = sample(row, x) as usize;
                let c = palette.get(k).copied().unwrap_or([0; 3]);
                data.extend(c.iter().map(|&v| v as f32 / 255.0));
                if out_ch == 4 {
                    data.push(trns.get(k).copied().unwrap_or(255) as f32 / 255.0);
                }
            } else {
                for s in 0..samples {
                    data.push(sample(row, x * samples + s) as f32 / maxv);
                }
            }
        }
    }
    Ok(Decoded { width: w, height: h, channels: out_ch as u32, data })
}

impl Decoded {
    /// Channel `ch` of texel (x, y) (clamped to the image).
    fn texel(&self, x: i64, y: i64, ch: usize) -> f32 {
        let x = x.clamp(0, self.width as i64 - 1) as usize;
        let y = y.clamp(0, self.height as i64 - 1) as usize;
        self.data[(y * self.width as usize + x) * self.channels as usize + ch]
    }

    /// Bilinear sample of channel `ch` at UV (glTF convention, texel
    /// centres at (i + 0.5) / size), repeating outside 0..1. `ch` past the
    /// image's channels reads the last one (grey images answer every
    /// channel; a missing alpha reads the last colour channel).
    pub fn sample(&self, uv: [f32; 2], ch: usize) -> f32 {
        let ch = ch.min(self.channels as usize - 1);
        let wrap = |t: f32| if t.is_finite() { t - t.floor() } else { 0.0 };
        let fx = wrap(uv[0]) * self.width as f32 - 0.5;
        let fy = wrap(uv[1]) * self.height as f32 - 0.5;
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let (w, h) = (self.width as i64, self.height as i64);
        let rx = |x: i64| x.rem_euclid(w);
        let ry = |y: i64| y.rem_euclid(h);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let a = self.texel(rx(x0), ry(y0), ch);
        let b = self.texel(rx(x0 + 1), ry(y0), ch);
        let c = self.texel(rx(x0), ry(y0 + 1), ch);
        let d = self.texel(rx(x0 + 1), ry(y0 + 1), ch);
        let top = a + (b - a) * tx;
        let bot = c + (d - c) * tx;
        top + (bot - top) * ty
    }

    /// Rec. 709 luma of the colour channels at UV (grey: the grey value).
    pub fn sample_luma(&self, uv: [f32; 2]) -> f32 {
        if self.channels < 3 {
            return self.sample(uv, 0);
        }
        0.2126 * self.sample(uv, 0) + 0.7152 * self.sample(uv, 1) + 0.0722 * self.sample(uv, 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal PNG writer for the tests (stored deflate via miniz).
    fn png(w: u32, h: u32, depth: u8, ctype: u8, rows: &[Vec<u8>], extra: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        fn crc(d: &[u8]) -> u32 {
            let mut c = 0xFFFF_FFFFu32;
            for &b in d {
                c ^= b as u32;
                for _ in 0..8 {
                    c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                }
            }
            !c
        }
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut chunk = |k: &[u8; 4], body: &[u8]| {
            out.extend((body.len() as u32).to_be_bytes());
            let mut t = k.to_vec();
            t.extend_from_slice(body);
            out.extend_from_slice(&t);
            out.extend(crc(&t).to_be_bytes());
        };
        let mut ihdr = w.to_be_bytes().to_vec();
        ihdr.extend(h.to_be_bytes());
        ihdr.extend([depth, ctype, 0, 0, 0]);
        chunk(b"IHDR", &ihdr);
        for (k, b) in extra {
            chunk(k, b);
        }
        let raw: Vec<u8> = rows.concat();
        chunk(b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6));
        chunk(b"IEND", &[]);
        out
    }

    #[test]
    fn grey_rgb_palette_and_filters() {
        // 2x2 grey 8-bit, rows filtered None and Sub.
        let g = png(2, 2, 8, 0, &[vec![0, 0, 255], vec![1, 128, 0]], &[]);
        let d = decode(&g).unwrap();
        assert_eq!((d.width, d.height, d.channels), (2, 2, 1));
        assert_eq!(d.data, vec![0.0, 1.0, 128.0 / 255.0, 128.0 / 255.0]);
        // RGB 16-bit, None then Up rows.
        let r = png(1, 2, 16, 2, &[vec![0, 0xFF, 0xFF, 0, 0, 0x80, 0x00], vec![2, 0, 0, 0, 0, 0, 0]], &[]);
        let d = decode(&r).unwrap();
        assert_eq!(d.channels, 3);
        assert_eq!(&d.data[..3], &[1.0, 0.0, 32768.0 / 65535.0]);
        assert_eq!(&d.data[..3], &d.data[3..]);
        // Palette, 2 bits per texel, with tRNS.
        let p = png(4, 1, 2, 3, &[vec![0, 0b0001_1011]], &[(b"PLTE", vec![0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255]), (b"tRNS", vec![0, 255])]);
        let d = decode(&p).unwrap();
        assert_eq!(d.channels, 4);
        assert_eq!(&d.data[..8], &[0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        // Average filter row.
        let a = png(2, 1, 8, 0, &[vec![3, 100, 50]], &[]);
        assert_eq!(decode(&a).unwrap().data, vec![100.0 / 255.0, 100.0 / 255.0]);
    }

    #[test]
    fn errors_and_sampling() {
        assert!(decode(b"nope").is_err());
        let mut i = png(1, 1, 8, 0, &[vec![0, 1]], &[]);
        i[8 + 8 + 12] = 1; // interlace byte of IHDR
        assert!(decode(&i).unwrap_err().0.contains("interlaced"));
        let bad = png(1, 1, 3, 0, &[vec![0, 1]], &[]);
        assert!(decode(&bad).is_err());
        let short = png(4, 4, 8, 0, &[vec![0, 1]], &[]);
        assert!(decode(&short).is_err());
        // 2x1 black | white: bilinear in the middle, repeat across the edge.
        let d = decode(&png(2, 1, 8, 0, &[vec![0, 0, 255]], &[])).unwrap();
        assert!((d.sample([0.25, 0.5], 0) - 0.0).abs() < 1e-6);
        assert!((d.sample([0.75, 0.5], 0) - 1.0).abs() < 1e-6);
        assert!((d.sample([0.5, 0.5], 0) - 0.5).abs() < 1e-6);
        assert!((d.sample([1.25, 0.5], 0) - 0.0).abs() < 1e-6);
        assert!((d.sample([0.0, 0.5], 0) - 0.5).abs() < 1e-6, "wraps to the far texel");
        assert_eq!(d.sample_luma([0.75, 0.5]), 1.0);
        assert_eq!(d.sample([0.75, 0.5], 3), 1.0);
    }
}
