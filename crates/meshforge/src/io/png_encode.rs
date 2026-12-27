//! PNG encoding (greyscale, RGB or RGBA at 8 or 16 bits per channel),
//! written from the PNG specification (W3C / ISO 15948). The one encoder
//! of the crate: baked hair-card textures and `bake` maps both use it. With the `png` feature the image data
//! is deflate-compressed by `miniz_oxide`; without it, it is stored in
//! uncompressed deflate blocks (valid PNG, larger files). Each row uses
//! filter type 1 (Sub) with `png`, 0 (None) without.

/// Pixel layout of [`encode`]'s input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PngColor {
    /// One byte per pixel.
    Gray,
    /// Three bytes per pixel.
    Rgb,
    /// Four bytes per pixel.
    Rgba,
}

impl PngColor {
    fn channels(self) -> usize {
        match self {
            PngColor::Gray => 1,
            PngColor::Rgb => 3,
            PngColor::Rgba => 4,
        }
    }
    fn code(self) -> u8 {
        match self {
            PngColor::Gray => 0,
            PngColor::Rgb => 2,
            PngColor::Rgba => 6,
        }
    }
}

/// Why an image could not be encoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PngEncodeError(pub String);

impl std::fmt::Display for PngEncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "png: {}", self.0)
    }
}

impl std::error::Error for PngEncodeError {}

pub(crate) fn crc32(data: &[&[u8]]) -> u32 {
    let mut table = [0u32; 256];
    for (n, t) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *t = c;
    }
    let mut c = 0xffff_ffffu32;
    for d in data {
        for &b in *d {
            c = table[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
        }
    }
    c ^ 0xffff_ffff
}

pub(crate) fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&[kind, data]).to_be_bytes());
}

#[cfg(not(feature = "png"))]
fn zlib(raw: &[u8]) -> Vec<u8> {
    // Stored blocks: header, then <= 65535-byte blocks, then Adler-32.
    let mut out = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    if chunks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(c) = chunks.next() {
        out.push(u8::from(chunks.peek().is_none()));
        let n = c.len() as u16;
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&(!n).to_le_bytes());
        out.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

#[cfg(feature = "png")]
fn zlib(raw: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(raw, 6)
}

/// Largest IDAT chunk written (the PNG limit is 2^31 - 1 bytes).
const IDAT_MAX: usize = 1 << 30;

/// Encodes `data` (`width * height` pixels, rows top to bottom, one byte
/// per channel) as an 8-bit PNG.
pub fn encode(width: u32, height: u32, color: PngColor, data: &[u8]) -> Result<Vec<u8>, PngEncodeError> {
    encode_depth(width, height, color, 8, data)
}

/// Encodes `data` (`width * height` pixels, rows top to bottom) as a PNG
/// of `depth` 8 or 16 bits per channel; at 16 bits each sample is two
/// big-endian bytes (PNG's own order).
pub fn encode_depth(
    width: u32,
    height: u32,
    color: PngColor,
    depth: u8,
    data: &[u8],
) -> Result<Vec<u8>, PngEncodeError> {
    if width == 0 || height == 0 || width > 1 << 16 || height > 1 << 16 {
        return Err(PngEncodeError(format!(
            "size {width}x{height} out of range 1..=65536"
        )));
    }
    if !matches!(depth, 8 | 16) {
        return Err(PngEncodeError(format!("bit depth {depth} is not 8 or 16")));
    }
    // Bytes per pixel (the Sub filter's distance) and per row.
    let bpp = color.channels() * depth as usize / 8;
    let row = (width as usize)
        .checked_mul(bpp)
        .ok_or_else(|| PngEncodeError("row too large".into()))?;
    if Some(data.len()) != row.checked_mul(height as usize) {
        return Err(PngEncodeError(format!(
            "{} bytes for {width}x{height}x{bpp}",
            data.len()
        )));
    }
    let mut raw = Vec::with_capacity((row + 1) * height as usize);
    for r in data.chunks(row) {
        if cfg!(feature = "png") {
            raw.push(1);
            raw.extend_from_slice(&r[..bpp]);
            raw.extend((bpp..row).map(|i| r[i].wrapping_sub(r[i - bpp])));
        } else {
            raw.push(0);
            raw.extend_from_slice(r);
        }
    }
    let z = zlib(&raw);
    drop(raw);
    let mut out = Vec::with_capacity(z.len() + 64);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[depth, color.code(), 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    for part in z.chunks(IDAT_MAX) {
        chunk(&mut out, b"IDAT", part);
    }
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

/// Encodes an 8-bit palette PNG: `index` holds `width * height` indices
/// into `palette` (1..=256 RGBA colours; alpha is written only when one is
/// not opaque).
pub fn encode_indexed(
    width: u32,
    height: u32,
    palette: &[[u8; 4]],
    index: &[u8],
) -> Result<Vec<u8>, PngEncodeError> {
    if width == 0 || height == 0 || width > 1 << 16 || height > 1 << 16 {
        return Err(PngEncodeError(format!(
            "size {width}x{height} out of range 1..=65536"
        )));
    }
    if !(1..=256).contains(&palette.len()) {
        return Err(PngEncodeError(format!("{} palette colours, not 1..=256", palette.len())));
    }
    if Some(index.len()) != (width as usize).checked_mul(height as usize)
        || index.iter().any(|&i| i as usize >= palette.len())
    {
        return Err(PngEncodeError(format!(
            "{} indices for {width}x{height}, or one outside the palette",
            index.len()
        )));
    }
    let mut raw = Vec::with_capacity(index.len() + height as usize);
    for r in index.chunks(width as usize) {
        raw.push(0);
        raw.extend_from_slice(r);
    }
    let z = zlib(&raw);
    let mut out = Vec::with_capacity(z.len() + 1024);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 3, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    let rgb: Vec<u8> = palette.iter().flat_map(|c| [c[0], c[1], c[2]]).collect();
    chunk(&mut out, b"PLTE", &rgb);
    if palette.iter().any(|c| c[3] != 255) {
        let a: Vec<u8> = palette.iter().map(|c| c[3]).collect();
        chunk(&mut out, b"tRNS", &a);
    }
    for part in z.chunks(IDAT_MAX) {
        chunk(&mut out, b"IDAT", part);
    }
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

/// Upper bound on [`encode_depth`]'s output size in bytes for an image of
/// `channels` (1, 3 or 4) at `depth` bits: filtered rows plus deflate's
/// worst case (stored blocks, 5 bytes per 64 KiB), zlib and chunk headers.
pub fn worst_case_bytes(width: u32, height: u32, channels: usize, depth: u8) -> u64 {
    let raw = (width as u64 * channels as u64 * (depth as u64 / 8) + 1) * height as u64;
    raw + raw / 8 + 1024 + 12 * (raw / IDAT_MAX as u64 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_and_layout() {
        // CRC of "IEND" with no data is the well-known AE426082.
        assert_eq!(crc32(&[b"IEND"]), 0xae42_6082);
        let px: Vec<u8> = (0..4 * 3 * 2).map(|i| i as u8 * 9).collect();
        let png = encode(3, 2, PngColor::Rgba, &px).unwrap();
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 3);
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
        assert!(encode(3, 2, PngColor::Rgb, &px).is_err());
        assert!(encode(0, 2, PngColor::Gray, &[]).is_err());
        assert!(encode_depth(3, 2, PngColor::Gray, 12, &px[..6]).is_err());
        // 16 bits: two bytes per sample; IHDR says 16.
        let png = encode_depth(3, 2, PngColor::Rgba, 16, &[7u8; 48]).unwrap();
        assert_eq!(png[24], 16);
        assert!(encode_depth(3, 2, PngColor::Rgba, 16, &px).is_err());
        assert!(png.len() as u64 <= worst_case_bytes(3, 2, 4, 16));
    }

    #[cfg(not(feature = "png"))]
    #[test]
    fn stored_blocks_round_trip() {
        // Decode our own stored-block zlib stream.
        let raw: Vec<u8> = (0..150_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let z = zlib(&raw);
        let mut i = 2;
        let mut back = Vec::new();
        loop {
            let last = z[i] & 1;
            let n = u16::from_le_bytes([z[i + 1], z[i + 2]]) as usize;
            back.extend_from_slice(&z[i + 5..i + 5 + n]);
            i += 5 + n;
            if last == 1 {
                break;
            }
        }
        assert_eq!(back, raw);
    }
}
