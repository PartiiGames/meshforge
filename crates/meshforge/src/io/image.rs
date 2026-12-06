//! Image headers: format and size of PNG, JPEG, WebP and KTX2 bytes, read
//! from the header only (no pixels are decoded). Materials carry their
//! texture images as the file's own bytes, so a glTF round trip keeps them
//! bit for bit.

/// An image file format glTF materials can reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    /// `image/png` (core glTF).
    Png,
    /// `image/jpeg` (core glTF).
    Jpeg,
    /// `image/webp` (`EXT_texture_webp`).
    Webp,
    /// `image/ktx2` (`KHR_texture_basisu`).
    Ktx2,
}

impl ImageFormat {
    /// The MIME type glTF writes for this format.
    pub fn mime(self) -> &'static str {
        match self {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Webp => "image/webp",
            ImageFormat::Ktx2 => "image/ktx2",
        }
    }

    /// The format of a MIME type, if glTF knows it.
    pub fn from_mime(m: &str) -> Option<Self> {
        match m {
            "image/png" => Some(ImageFormat::Png),
            "image/jpeg" | "image/jpg" => Some(ImageFormat::Jpeg),
            "image/webp" => Some(ImageFormat::Webp),
            "image/ktx2" => Some(ImageFormat::Ktx2),
            _ => None,
        }
    }
}

/// What an image header says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageHeader {
    /// File format.
    pub format: ImageFormat,
    /// Width in pixels (0 if the header does not say).
    pub width: u32,
    /// Height in pixels (0 if the header does not say).
    pub height: u32,
}

fn be16(b: &[u8], o: usize) -> Option<u32> {
    Some(u16::from_be_bytes([*b.get(o)?, *b.get(o + 1)?]) as u32)
}
fn be32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
fn le16(b: &[u8], o: usize) -> Option<u32> {
    Some(u16::from_le_bytes([*b.get(o)?, *b.get(o + 1)?]) as u32)
}
fn le24(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(o)?,
        *b.get(o + 1)?,
        *b.get(o + 2)?,
        0,
    ]))
}
fn le32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

/// Reads the format and size from an image's header. `None` if the bytes
/// are not PNG, JPEG, WebP or KTX2.
pub fn sniff(b: &[u8]) -> Option<ImageHeader> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        // IHDR is the first chunk: width and height at 16 and 20.
        let ok = b.get(12..16) == Some(b"IHDR");
        let (w, h) = if ok {
            (be32(b, 16).unwrap_or(0), be32(b, 20).unwrap_or(0))
        } else {
            (0, 0)
        };
        return Some(ImageHeader {
            format: ImageFormat::Png,
            width: w,
            height: h,
        });
    }
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        let (w, h) = jpeg_size(b).unwrap_or((0, 0));
        return Some(ImageHeader {
            format: ImageFormat::Jpeg,
            width: w,
            height: h,
        });
    }
    if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        let (w, h) = webp_size(b).unwrap_or((0, 0));
        return Some(ImageHeader {
            format: ImageFormat::Webp,
            width: w,
            height: h,
        });
    }
    if b.starts_with(&[0xAB, b'K', b'T', b'X', b' ', b'2', b'0', 0xBB]) {
        return Some(ImageHeader {
            format: ImageFormat::Ktx2,
            width: le32(b, 20).unwrap_or(0),
            height: le32(b, 24).unwrap_or(0),
        });
    }
    None
}

/// Width and height from the first SOF marker of a JPEG.
fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let m = b[i + 1];
        if m == 0xFF {
            i += 1;
            continue;
        }
        // Markers without a length.
        if (0xD0..=0xD9).contains(&m) || m == 0x01 {
            i += 2;
            continue;
        }
        let len = be16(b, i + 2)? as usize;
        let sof = matches!(m, 0xC0..=0xCF) && !matches!(m, 0xC4 | 0xC8 | 0xCC);
        if sof {
            return Some((be16(b, i + 7)?, be16(b, i + 5)?));
        }
        i = i.checked_add(2 + len)?;
    }
    None
}

fn webp_size(b: &[u8]) -> Option<(u32, u32)> {
    match b.get(12..16)? {
        b"VP8 " => Some((le16(b, 26)? & 0x3FFF, le16(b, 28)? & 0x3FFF)),
        b"VP8L" => {
            let v = le32(b, 21)?;
            Some(((v & 0x3FFF) + 1, ((v >> 14) & 0x3FFF) + 1))
        }
        b"VP8X" => Some((le24(b, 24)? + 1, le24(b, 27)? + 1)),
        _ => None,
    }
}

/// A decoded image: linear floats in `[0, 1]` as stored (no gamma or sRGB
/// conversion: a painted map's 0.5 is 0.5), 1 to 4 channels per texel, row
/// 0 at the top (the glTF UV convention: v grows downwards). `io::png`
/// decodes PNG files into it (feature `png`); texture maps that drive
/// geometry (hair groom maps, `strands::RootTexture`) sample it.
#[derive(Clone, Debug, PartialEq)]
pub struct Raster {
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
    /// Channels per texel: 1 grey, 2 grey + alpha, 3 RGB, 4 RGBA (a PNG
    /// palette gives 3, or 4 with a `tRNS` chunk).
    pub channels: u32,
    /// `width x height x channels` values in `[0, 1]`, row-major from the top.
    pub data: Vec<f32>,
}

impl Raster {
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

    #[test]
    fn png_jpeg_webp_ktx2_headers() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        let h = sniff(&png).unwrap();
        assert_eq!((h.format, h.width, h.height), (ImageFormat::Png, 640, 480));
        assert_eq!(h.format.mime(), "image/png");

        // SOI, APP0 (len 4), SOF0 with height 32, width 64.
        let jpg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00,
            0x20, 0x00, 0x40, 0x03,
        ];
        let h = sniff(&jpg).unwrap();
        assert_eq!((h.format, h.width, h.height), (ImageFormat::Jpeg, 64, 32));

        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0".to_vec();
        webp.extend_from_slice(&[99, 0, 0, 49, 0, 0]);
        let h = sniff(&webp).unwrap();
        assert_eq!((h.format, h.width, h.height), (ImageFormat::Webp, 100, 50));

        let mut k = vec![0xAB, b'K', b'T', b'X', b' ', b'2', b'0', 0xBB];
        k.resize(20, 0);
        k.extend_from_slice(&256u32.to_le_bytes());
        k.extend_from_slice(&128u32.to_le_bytes());
        let h = sniff(&k).unwrap();
        assert_eq!((h.format, h.width, h.height), (ImageFormat::Ktx2, 256, 128));

        assert!(sniff(b"GIF89a").is_none());
        assert!(sniff(&[]).is_none());
        // Truncated headers still name the format.
        assert_eq!(sniff(&png[..10]).unwrap().width, 0);
        assert_eq!(sniff(&jpg[..5]).unwrap().width, 0);
    }
}
