//! A small PNG decoder for texture maps that drive geometry (hair groom
//! maps): every colour type (grey, RGB, palette, grey + alpha, RGBA), bit
//! depths 1 to 16, all five row filters, written from the PNG specification
//! (W3C / ISO 15948). Interlaced (Adam7) files are refused with a clear
//! error. zlib inflate is `miniz_oxide` (MIT OR Zlib OR Apache-2.0).
//!
//! Output is linear floats in `[0, 1]` as stored (no gamma or sRGB
//! conversion: a painted map's 0.5 is 0.5), 1 to 4 channels per texel,
//! row 0 at the top (the glTF UV convention: v grows downwards).

pub use super::image::Raster;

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

/// Decodes a PNG file (at most [`MAX_TEXELS`] texels).
pub fn decode(bytes: &[u8]) -> Result<Raster, PngError> {
    decode_with_limit(bytes, MAX_TEXELS)
}

/// Largest chunk length the PNG specification allows (2^31 - 1).
const MAX_CHUNK: u64 = 0x7FFF_FFFF;

/// Decodes a PNG file of at most `max_texels` texels (and at most
/// [`MAX_TEXELS`]). The limit is checked against the file's own IHDR,
/// which must be the first chunk (and the only one), before any image
/// data is inflated, so a small file can't ask for a large allocation.
/// Sizes are computed in 64-bit and checked against the address space, so
/// 32-bit targets (wasm32) refuse what doesn't fit instead of wrapping.
pub fn decode_with_limit(bytes: &[u8], max_texels: u64) -> Result<Raster, PngError> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 8 || bytes[..8] != SIG {
        return err("not a PNG file");
    }
    let max_texels = max_texels.min(MAX_TEXELS);
    let n = bytes.len() as u64;
    let mut i: u64 = 8;
    // Header facts, from the first chunk.
    struct Hdr {
        w: u32,
        h: u32,
        depth: u8,
        ctype: u8,
        samples: usize,
        stride: usize,
        want: usize,
    }
    let mut hdr: Option<Hdr> = None;
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();
    let mut idat_cap = 0usize;
    let mut first = true;
    while i + 12 <= n {
        let at = i as usize;
        let len = be32(&bytes[at..]) as u64;
        if len > MAX_CHUNK {
            return err("chunk longer than 2^31 - 1 bytes");
        }
        let kind = &bytes[at + 4..at + 8];
        let end = i + 8 + len;
        if end + 4 > n {
            return err("truncated chunk");
        }
        let body = &bytes[at + 8..end as usize];
        if first && kind != b"IHDR" {
            return err("IHDR is not the first chunk");
        }
        match kind {
            b"IHDR" => {
                if !first {
                    return err("more than one IHDR chunk");
                }
                hdr = Some(read_ihdr(body, max_texels)?);
                let want = hdr.as_ref().map_or(0, |h| h.want);
                // zlib's stored blocks add 5 bytes per 65535: generous room
                // for any real encoder, never the 1 GiB of a hostile file.
                idat_cap = want.saturating_add(want / 64).saturating_add(1 << 16);
            }
            b"PLTE" => palette = body.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
            b"tRNS" => trns = body.to_vec(),
            b"IDAT" => {
                if idat.len().saturating_add(body.len()) > idat_cap {
                    return err("more image data than the image needs");
                }
                idat.extend_from_slice(body);
            }
            b"IEND" => break,
            _ => {}
        }
        first = false;
        i = end + 4;
    }
    let Some(Hdr { w, h, depth, ctype, samples, stride, want }) = hdr else {
        return err("no IHDR chunk");
    };
    fn read_ihdr(body: &[u8], max_texels: u64) -> Result<Hdr, PngError> {
        if body.len() != 13 {
            return err("bad IHDR");
        }
        if body[10] != 0 || body[11] != 0 {
            return err("unknown compression or filter method");
        }
        if body[12] != 0 {
            return err("interlaced (Adam7) PNG is not supported; save it without interlacing");
        }
        let (w, h, depth, ctype) = (be32(body), be32(&body[4..]), body[8], body[9]);
        if w == 0 || h == 0 {
            return err("zero-sized image");
        }
        if w as u64 * h as u64 > max_texels {
            return err(format!("{w} x {h} texels, over the {max_texels} limit"));
        }
        let samples: usize = match (ctype, depth) {
            (0, 1 | 2 | 4 | 8 | 16) => 1,
            (2, 8 | 16) => 3,
            (3, 1 | 2 | 4 | 8) => 1,
            (4, 8 | 16) => 2,
            (6, 8 | 16) => 4,
            _ => return err(format!("colour type {ctype} with bit depth {depth} is not valid PNG")),
        };
        let (stride, want) = sizes(w, h, samples, depth, usize::MAX as u64)?;
        Ok(Hdr { w, h, depth, ctype, samples, stride, want })
    }
    if ctype == 3 && palette.is_empty() {
        return err("palette image without PLTE");
    }
    let bits_pp = samples * depth as usize;
    let bpp = bits_pp.div_ceil(8).max(1);
    let mut raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&idat, want)
        .map_err(|_| PngError("corrupt or oversized image data".into()))?;
    drop(idat);
    if raw.len() < want {
        return err("image data too short");
    }
    // Unfilter in place, row by row (each row: filter byte, then stride bytes).
    let rs = stride + 1;
    for y in 0..h as usize {
        let (prev, cur) = raw.split_at_mut(y * rs);
        let f = cur[0];
        let cur = &mut cur[1..rs];
        let up: &[u8] = if y > 0 { &prev[(y - 1) * rs + 1..y * rs] } else { &[] };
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
            cur[x] = cur[x].wrapping_add(pred as u8);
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
    let floats = (w as u64 * h as u64)
        .checked_mul(out_ch as u64)
        .filter(|&f| f.saturating_mul(4) <= isize::MAX as u64)
        .ok_or_else(|| PngError("image too large for this platform".into()))? as usize;
    let mut data = Vec::with_capacity(floats);
    for y in 0..h as usize {
        let row = &raw[y * rs + 1..(y + 1) * rs];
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
    drop(raw);
    Ok(Raster { width: w, height: h, channels: out_ch as u32, data })
}

/// Row stride and inflated size (`(stride + 1) x h`) of a `w x h` image,
/// in 64-bit, refused when over `max` (the address space: `usize::MAX`;
/// tests pass a 32-bit one).
fn sizes(w: u32, h: u32, samples: usize, depth: u8, max: u64) -> Result<(usize, usize), PngError> {
    let bits = (w as u64) * (samples as u64) * (depth as u64);
    let stride = bits.div_ceil(8);
    let want = (stride + 1).checked_mul(h as u64);
    match want {
        Some(want) if want <= max && want <= isize::MAX as u64 => Ok((stride as usize, want as usize)),
        _ => err(format!("{w} x {h} image data is too large for this platform")),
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

    /// A PNG from raw chunks, in the order given (CRCs not checked by the
    /// decoder, so zero).
    fn chunks(cs: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        for (k, b) in cs {
            out.extend((b.len() as u32).to_be_bytes());
            out.extend_from_slice(*k);
            out.extend_from_slice(b);
            out.extend([0; 4]);
        }
        out
    }

    fn ihdr(w: u32, h: u32, depth: u8, ctype: u8) -> Vec<u8> {
        let mut b = w.to_be_bytes().to_vec();
        b.extend(h.to_be_bytes());
        b.extend([depth, ctype, 0, 0, 0]);
        b
    }

    #[test]
    fn ihdr_must_come_first_and_once() {
        // A text chunk, then an IHDR asking for 8192 x 8192 (a header-only
        // size reader sees no IHDR): refused before anything is inflated.
        let f = chunks(&[(b"tEXt", b"k\0v".to_vec()), (b"IHDR", ihdr(8192, 8192, 8, 0)), (b"IDAT", vec![0; 16]), (b"IEND", vec![])]);
        assert!(decode(&f).unwrap_err().0.contains("first chunk"));
        // A second IHDR is refused too.
        let f = chunks(&[(b"IHDR", ihdr(1, 1, 8, 0)), (b"IHDR", ihdr(8192, 8192, 8, 0)), (b"IEND", vec![])]);
        assert!(decode(&f).unwrap_err().0.contains("more than one IHDR"));
    }

    #[test]
    fn limit_is_checked_against_the_files_own_header() {
        // 8192 x 8192 grey with a few bytes of data: over a 4096^2 limit,
        // refused from the header alone.
        let f = chunks(&[(b"IHDR", ihdr(8192, 8192, 8, 0)), (b"IDAT", vec![0x78, 0x9c, 3, 0]), (b"IEND", vec![])]);
        let e = decode_with_limit(&f, 1 << 24).unwrap_err();
        assert!(e.0.contains("over the"), "{e}");
        // A real 100 x 100 map under a 5000-texel limit.
        let g = png(100, 100, 8, 0, &vec![vec![0u8; 101]; 100], &[]);
        assert!(decode_with_limit(&g, 5000).is_err());
        assert!(decode_with_limit(&g, 10_000).is_ok());
        // More compressed data than the image could need.
        let mut f = chunks(&[(b"IHDR", ihdr(1, 1, 8, 0))]);
        let big = chunks(&[(b"IDAT", vec![0; 200_000]), (b"IEND", vec![])]);
        f.extend_from_slice(&big[8..]);
        assert!(decode(&f).unwrap_err().0.contains("more image data"));
    }

    #[test]
    fn huge_chunk_lengths_are_errors_not_overflows() {
        // A length near u32::MAX (wrapped `end + 4` on 32-bit targets).
        let mut f = chunks(&[(b"IHDR", ihdr(1, 1, 8, 0))]);
        f.extend(0xFFFF_FFECu32.to_be_bytes());
        f.extend_from_slice(b"IDAT");
        f.extend([0; 16]);
        assert!(decode(&f).unwrap_err().0.contains("2^31"));
        let mut f = chunks(&[(b"IHDR", ihdr(1, 1, 8, 0))]);
        f.extend(0x7FFF_FFF0u32.to_be_bytes());
        f.extend_from_slice(b"IDAT");
        f.extend([0; 16]);
        assert!(decode(&f).unwrap_err().0.contains("truncated"));
    }

    #[test]
    fn sizes_are_64_bit_and_checked_against_32_bit_address_space() {
        let m32 = u32::MAX as u64;
        // 2^26 x 1 16-bit RGBA: 2^32 bits per row, which wraps a 32-bit
        // usize; computed in 64-bit it is 2^29 bytes and fits.
        assert_eq!(sizes(1 << 26, 1, 4, 16, m32).unwrap(), (1 << 29, (1 << 29) + 1));
        // Past 4 GiB of image data: refused on 32-bit, never wrapped.
        assert!(sizes(1 << 20, 1 << 12, 4, 16, m32).is_err());
        assert!(sizes(u32::MAX, u32::MAX, 4, 16, m32).is_err());
        assert!(sizes(u32::MAX, u32::MAX, 4, 16, u64::MAX).is_err());
        // 1-bit rows round up to whole bytes.
        assert_eq!(sizes(9, 2, 1, 1, m32).unwrap(), (2, 6));
    }
}
