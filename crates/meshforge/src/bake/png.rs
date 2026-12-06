//! A small PNG encoder for baked maps: greyscale, RGB or RGBA, 8 or 16 bits
//! per channel, Paeth-filtered rows, zlib with a fixed-Huffman LZ77 deflate
//! (RFC 1950/1951, PNG spec 1.2), IDAT split below the 2^31-byte chunk
//! limit. No dependencies; written for bake output,
//! where smooth maps compress well with Paeth + short matches.

use super::BakeError;

/// Upper bound on [`encode_png`]'s output size in bytes: filtered rows
/// (one filter byte per row), every byte as a 9-bit literal, plus headers.
pub fn png_worst_case_bytes(w: u32, h: u32, channels: usize, depth: u8) -> u64 {
    let raw = (w as u64 * channels as u64 * (depth as u64 / 8) + 1) * h as u64;
    raw + raw / 8 + 1024 + 12 * (raw / IDAT_MAX as u64 + 1)
}

/// Largest IDAT chunk written (the PNG limit is 2^31 − 1 bytes).
const IDAT_MAX: usize = 1 << 30;

/// Encodes `data` (`channels` floats per texel in `[0, 1]`, row-major,
/// row 0 at the top) as PNG. `channels` is 1 (grey), 3 (RGB) or 4 (RGBA);
/// `depth` is 8 or 16. Values are clamped and rounded; NaN becomes 0.
/// Refuses (with [`BakeError::Invalid`]) a zero size, another channel count
/// or depth, or data of the wrong length.
pub fn encode_png(data: &[f32], w: u32, h: u32, channels: usize, depth: u8) -> Result<Vec<u8>, BakeError> {
    if w == 0 || h == 0 {
        return Err(BakeError::Invalid("size", format!("a PNG needs a non-zero size, got {w} x {h}")));
    }
    if !matches!(channels, 1 | 3 | 4) || !matches!(depth, 8 | 16) {
        return Err(BakeError::Invalid("bit_depth", format!("PNG of {channels} channels at {depth} bits is not supported")));
    }
    if data.len() as u64 != w as u64 * h as u64 * channels as u64 {
        return Err(BakeError::Invalid("data", "data length does not match the size".into()));
    }
    let bpp = channels * depth as usize / 8;
    let stride = w as usize * bpp;
    // Raw scanlines.
    let mut raw = vec![0u8; stride * h as usize];
    let maxv = if depth == 8 { 255.0 } else { 65535.0 };
    for (i, &x) in data.iter().enumerate() {
        let x = if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) };
        let q = (x * maxv + 0.5) as u32;
        if depth == 8 {
            raw[i] = q as u8;
        } else {
            raw[2 * i] = (q >> 8) as u8;
            raw[2 * i + 1] = q as u8;
        }
    }
    // Paeth filter on every row.
    let mut filt = Vec::with_capacity((stride + 1) * h as usize);
    for y in 0..h as usize {
        filt.push(4u8);
        let row = &raw[y * stride..(y + 1) * stride];
        for x in 0..stride {
            let a = if x >= bpp { row[x - bpp] } else { 0 };
            let b = if y > 0 { raw[(y - 1) * stride + x] } else { 0 };
            let c = if y > 0 && x >= bpp { raw[(y - 1) * stride + x - bpp] } else { 0 };
            filt.push(row[x].wrapping_sub(paeth(a, b, c)));
        }
    }
    drop(raw);
    let z = zlib(&filt);
    let mut out = Vec::with_capacity(z.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let color_type = match channels {
        1 => 0u8,
        3 => 2,
        _ => 6,
    };
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[depth, color_type, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    for part in z.chunks(IDAT_MAX) {
        chunk(&mut out, b"IDAT", part);
    }
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

#[inline]
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = ((p - a as i16).abs(), (p - b as i16).abs(), (p - c as i16).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    let c = crc32(&out[start..]);
    out.extend_from_slice(&c.to_be_bytes());
}

fn crc32(b: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (n, e) in t.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    let mut c = !0u32;
    for &x in b {
        c = t[((c ^ x as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

fn adler32(b: &[u8]) -> u32 {
    let (mut a, mut s) = (1u32, 0u32);
    for c in b.chunks(5552) {
        for &x in c {
            a += x as u32;
            s += a;
        }
        a %= 65521;
        s %= 65521;
    }
    (s << 16) | a
}

struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    #[inline]
    fn put(&mut self, v: u32, len: u32) {
        self.acc |= (v as u64) << self.n;
        self.n += len;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    /// A Huffman code, given MSB-first.
    #[inline]
    fn code(&mut self, code: u32, len: u32) {
        self.put(code.reverse_bits() >> (32 - len), len);
    }
    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

#[inline]
fn lit(b: &mut Bits, v: u32) {
    match v {
        0..=143 => b.code(0x30 + v, 8),
        144..=255 => b.code(0x190 + v - 144, 9),
        256..=279 => b.code(v - 256, 7),
        _ => b.code(0xC0 + v - 280, 8),
    }
}

fn zlib(data: &[u8]) -> Vec<u8> {
    const WIN: usize = 1 << 15;
    const HBITS: u32 = 15;
    const CHAIN: u32 = 24;
    let mut b = Bits {
        out: Vec::with_capacity(data.len() / 3 + 16),
        acc: 0,
        n: 0,
    };
    b.out.extend_from_slice(&[0x78, 0x01]);
    // One final fixed-Huffman block.
    b.put(1, 1);
    b.put(1, 2);
    let mut head = vec![u32::MAX; 1 << HBITS];
    let mut prev = vec![u32::MAX; WIN];
    let hash = |i: usize| {
        let v = data[i] as u32 | (data[i + 1] as u32) << 8 | (data[i + 2] as u32) << 16;
        (v.wrapping_mul(0x9E37_79B1) >> (32 - HBITS)) as usize
    };
    let n = data.len();
    let mut i = 0usize;
    let insert = |i: usize, head: &mut [u32], prev: &mut [u32]| {
        if i + 2 < n {
            let h = hash(i);
            prev[i % WIN] = head[h];
            head[h] = i as u32;
        }
    };
    while i < n {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;
        if i + 2 < n {
            let h = hash(i);
            let mut cand = head[h];
            let mut chain = CHAIN;
            let max = (n - i).min(258);
            while cand != u32::MAX && chain > 0 {
                let c = cand as usize;
                if i - c > WIN - 1 {
                    break;
                }
                if data[c + best_len.min(max - 1)] == data[i + best_len.min(max - 1)] {
                    let mut l = 0;
                    while l < max && data[c + l] == data[i + l] {
                        l += 1;
                    }
                    if l > best_len {
                        best_len = l;
                        best_dist = i - c;
                        if l == max {
                            break;
                        }
                    }
                }
                let p = prev[c % WIN];
                if p == u32::MAX || p as usize >= c {
                    break;
                }
                cand = p;
                chain -= 1;
            }
        }
        if best_len >= 3 {
            let li = LEN_BASE.partition_point(|&x| x as usize <= best_len) - 1;
            lit(&mut b, 257 + li as u32);
            if LEN_EXTRA[li] > 0 {
                b.put((best_len - LEN_BASE[li] as usize) as u32, LEN_EXTRA[li] as u32);
            }
            let di = DIST_BASE.partition_point(|&x| x as usize <= best_dist) - 1;
            b.code(di as u32, 5);
            if DIST_EXTRA[di] > 0 {
                b.put((best_dist - DIST_BASE[di] as usize) as u32, DIST_EXTRA[di] as u32);
            }
            for k in 0..best_len {
                insert(i + k, &mut head, &mut prev);
            }
            i += best_len;
        } else {
            lit(&mut b, data[i] as u32);
            insert(i, &mut head, &mut prev);
            i += 1;
        }
    }
    lit(&mut b, 256);
    let mut out = b.finish();
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// Decodes a PNG written by [`encode_png`]-compatible encoders far enough
/// for tests: returns `(w, h, channels, depth, raw unfiltered samples as
/// f32 in [0,1])`. Only zlib streams with stored or fixed-Huffman blocks.
#[cfg(test)]
pub(crate) fn decode_png_for_tests(png: &[u8]) -> (u32, u32, usize, u8, Vec<f32>) {
    let mut i = 8;
    let (mut w, mut h, mut ch, mut depth) = (0, 0, 0, 0);
    let mut z = Vec::new();
    while i < png.len() {
        let len = u32::from_be_bytes(png[i..i + 4].try_into().unwrap()) as usize;
        let kind = &png[i + 4..i + 8];
        let body = &png[i + 8..i + 8 + len];
        let crc = u32::from_be_bytes(png[i + 8 + len..i + 12 + len].try_into().unwrap());
        assert_eq!(crc, crc32(&png[i + 4..i + 8 + len]));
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
    let raw = inflate_fixed(&z[2..z.len() - 4]);
    assert_eq!(adler32(&raw).to_be_bytes(), z[z.len() - 4..]);
    let bpp = ch * depth as usize / 8;
    let stride = w as usize * bpp;
    let mut img = vec![0u8; stride * h as usize];
    for y in 0..h as usize {
        let f = raw[y * (stride + 1)];
        assert_eq!(f, 4);
        for x in 0..stride {
            let a = if x >= bpp { img[y * stride + x - bpp] } else { 0 };
            let b = if y > 0 { img[(y - 1) * stride + x] } else { 0 };
            let c = if y > 0 && x >= bpp { img[(y - 1) * stride + x - bpp] } else { 0 };
            img[y * stride + x] = raw[y * (stride + 1) + 1 + x].wrapping_add(paeth(a, b, c));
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
fn inflate_fixed(src: &[u8]) -> Vec<u8> {
    let mut pos = 0usize; // bit position
    let bit = |pos: &mut usize| -> u32 {
        let b = (src[*pos / 8] >> (*pos % 8)) & 1;
        *pos += 1;
        b as u32
    };
    let bits = |pos: &mut usize, n: u32| -> u32 {
        let mut v = 0;
        for k in 0..n {
            v |= bit(pos) << k;
        }
        v
    };
    let mut out = Vec::new();
    loop {
        let last = bits(&mut pos, 1);
        let ty = bits(&mut pos, 2);
        assert_eq!(ty, 1, "only fixed-Huffman blocks");
        loop {
            // Read a fixed lit/len code MSB-first.
            let mut code = 0u32;
            let mut len = 0;
            let sym = loop {
                code = (code << 1) | bit(&mut pos);
                len += 1;
                match len {
                    7 if code <= 0x17 => break 256 + code,
                    8 if (0x30..=0xBF).contains(&code) => break code - 0x30,
                    8 if (0xC0..=0xC7).contains(&code) => break 280 + code - 0xC0,
                    9 if (0x190..=0x1FF).contains(&code) => break 144 + code - 0x190,
                    _ => {}
                }
            };
            if sym < 256 {
                out.push(sym as u8);
            } else if sym == 256 {
                break;
            } else {
                let li = (sym - 257) as usize;
                let l = LEN_BASE[li] as usize + bits(&mut pos, LEN_EXTRA[li] as u32) as usize;
                let mut d = 0u32;
                for _ in 0..5 {
                    d = (d << 1) | bit(&mut pos);
                }
                let di = d as usize;
                let dist = DIST_BASE[di] as usize + bits(&mut pos, DIST_EXTRA[di] as u32) as usize;
                for _ in 0..l {
                    let v = out[out.len() - dist];
                    out.push(v);
                }
            }
        }
        if last == 1 {
            break;
        }
    }
    out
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
        for (ch, depth) in [(1usize, 16u8), (3, 8), (4, 8), (1, 8)] {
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

    #[test]
    fn smooth_maps_compress() {
        let (w, h) = (256u32, 256u32);
        let data: Vec<f32> = (0..w * h).map(|i| (i % w) as f32 / w as f32).collect();
        let png = encode_png(&data, w, h, 1, 8).unwrap();
        assert!(png.len() < (w * h) as usize / 4, "{} bytes", png.len());
    }
}
