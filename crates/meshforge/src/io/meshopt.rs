//! Pure-Rust decoder for the `EXT_meshopt_compression` glTF extension
//! (bitstream version 0), written from the extension specification
//! (Khronos glTF repository, Appendix A/B). Every read is bounds-checked;
//! malformed input yields an error, never a panic.

pub(crate) type Result<T> = std::result::Result<T, &'static str>;

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    end: usize,
}

impl Reader<'_> {
    #[inline]
    fn byte(&mut self) -> Result<u8> {
        if self.pos >= self.end {
            return Err("meshopt: truncated stream");
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }
    #[inline]
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        if self.end - self.pos < n {
            return Err("meshopt: truncated stream");
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn varint(&mut self) -> Result<u32> {
        let mut v: u32 = 0;
        for shift in (0..35).step_by(7) {
            let b = self.byte()?;
            v |= ((b & 0x7f) as u32) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err("meshopt: varint too long")
    }
}

#[inline]
fn unzigzag8(v: u8) -> u8 {
    if v & 1 != 0 {
        !(v >> 1)
    } else {
        v >> 1
    }
}

/// Mode 0 (`ATTRIBUTES`).
pub(crate) fn decode_attributes(count: usize, stride: usize, data: &[u8]) -> Result<Vec<u8>> {
    if stride == 0 || stride > 256 || stride % 4 != 0 {
        return Err("meshopt: invalid attribute stride");
    }
    let tail = stride.max(32);
    if data.len() < 1 + tail || data[0] != 0xa0 {
        return Err("meshopt: bad attribute header");
    }
    let total = count.checked_mul(stride).ok_or("meshopt: size overflow")?;
    let mut out = vec![0u8; total];
    let end = data.len() - tail;
    let mut last: Vec<u8> = data[data.len() - stride..].to_vec();
    let mut r = Reader { data, pos: 1, end };
    let max_block = ((8192 / stride) & !15).min(256);
    let mut i = 0usize;
    let mut deltas = [0u8; 16];
    while i < count {
        let block = (count - i).min(max_block);
        let groups = block.div_ceil(16);
        for k in 0..stride {
            let header: Vec<u8> = r.take(groups.div_ceil(4))?.to_vec();
            for g in 0..groups {
                let mode = (header[g / 4] >> ((g % 4) * 2)) & 3;
                match mode {
                    0 => deltas = [0; 16],
                    1 => {
                        let bits: [u8; 4] = r.take(4)?.try_into().expect("4 bytes");
                        for (j, d) in deltas.iter_mut().enumerate() {
                            let v = (bits[j / 4] >> (6 - 2 * (j % 4))) & 3;
                            *d = if v == 3 { r.byte()? } else { v };
                        }
                    }
                    2 => {
                        let bits: [u8; 8] = r.take(8)?.try_into().expect("8 bytes");
                        for (j, d) in deltas.iter_mut().enumerate() {
                            let v = (bits[j / 2] >> (4 - 4 * (j % 2))) & 15;
                            *d = if v == 15 { r.byte()? } else { v };
                        }
                    }
                    _ => deltas.copy_from_slice(r.take(16)?),
                }
                let base = i + g * 16;
                for (j, &d) in deltas.iter().enumerate() {
                    let e = base + j;
                    if e >= i + block {
                        break;
                    }
                    last[k] = last[k].wrapping_add(unzigzag8(d));
                    out[e * stride + k] = last[k];
                }
            }
        }
        i += block;
    }
    Ok(out)
}

/// Mode 1 (`TRIANGLES`): returns indices.
pub(crate) fn decode_triangles(count: usize, data: &[u8]) -> Result<Vec<u32>> {
    if count % 3 != 0 {
        return Err("meshopt: triangle index count not a multiple of 3");
    }
    let tris = count / 3;
    if data.len() < 1 + tris + 16 || data[0] != 0xe1 {
        return Err("meshopt: bad triangle header");
    }
    let codeaux: [u8; 16] = data[data.len() - 16..].try_into().expect("16 bytes");
    let codes = &data[1..1 + tris];
    let mut r = Reader {
        data,
        pos: 1 + tris,
        end: data.len() - 16,
    };
    let mut out = Vec::with_capacity(count);
    let mut next: u32 = 0;
    let mut last: u32 = 0;
    let mut efifo = [(0u32, 0u32); 16];
    let mut eoff = 0usize;
    let mut vfifo = [0u32; 16];
    let mut voff = 0usize;
    macro_rules! push_edge {
        ($a:expr, $b:expr) => {{
            efifo[eoff] = ($a, $b);
            eoff = (eoff + 1) & 15;
        }};
    }
    macro_rules! push_vert {
        ($v:expr) => {{
            vfifo[voff] = $v;
            voff = (voff + 1) & 15;
        }};
    }
    macro_rules! edge {
        ($x:expr) => {
            efifo[(eoff + 15 - $x) & 15]
        };
    }
    macro_rules! vert {
        ($y:expr) => {
            vfifo[(voff + 15 - $y) & 15]
        };
    }
    let decode_index = |r: &mut Reader, last: &mut u32| -> Result<u32> {
        let v = r.varint()?;
        let d = if v & 1 != 0 { !(v >> 1) } else { v >> 1 };
        *last = last.wrapping_add(d);
        Ok(*last)
    };
    for &code in codes {
        let (hi, lo) = ((code >> 4) as usize, (code & 15) as usize);
        if hi < 15 {
            let (a, b) = edge!(hi);
            let c = if lo == 0 {
                let c = next;
                next = next.wrapping_add(1);
                push_vert!(c);
                c
            } else if lo < 13 {
                vert!(lo)
            } else if lo == 13 || lo == 14 {
                let c = if lo == 13 {
                    last.wrapping_sub(1)
                } else {
                    last.wrapping_add(1)
                };
                last = c;
                push_vert!(c);
                c
            } else {
                let c = decode_index(&mut r, &mut last)?;
                push_vert!(c);
                c
            };
            out.extend_from_slice(&[a, b, c]);
            push_edge!(c, b);
            push_edge!(a, c);
        } else {
            let (a, b, c, push_b, push_c);
            if lo < 14 {
                let aux = codeaux[lo];
                let (z, w) = ((aux >> 4) as usize, (aux & 15) as usize);
                a = next;
                next = next.wrapping_add(1);
                b = if z == 0 {
                    let x = next;
                    next = next.wrapping_add(1);
                    x
                } else {
                    vert!(z - 1)
                };
                c = if w == 0 {
                    let x = next;
                    next = next.wrapping_add(1);
                    x
                } else {
                    vert!(w - 1)
                };
                push_b = z == 0;
                push_c = w == 0;
            } else {
                let zw = r.byte()?;
                if zw == 0 {
                    next = 0;
                }
                let (z, w) = ((zw >> 4) as usize, (zw & 15) as usize);
                a = if lo == 14 {
                    let x = next;
                    next = next.wrapping_add(1);
                    x
                } else {
                    decode_index(&mut r, &mut last)?
                };
                b = if z == 0 {
                    let x = next;
                    next = next.wrapping_add(1);
                    x
                } else if z < 15 {
                    vert!(z - 1)
                } else {
                    decode_index(&mut r, &mut last)?
                };
                c = if w == 0 {
                    let x = next;
                    next = next.wrapping_add(1);
                    x
                } else if w < 15 {
                    vert!(w - 1)
                } else {
                    decode_index(&mut r, &mut last)?
                };
                push_b = z == 0 || z == 15;
                push_c = w == 0 || w == 15;
            }
            push_vert!(a);
            if push_b {
                push_vert!(b);
            }
            if push_c {
                push_vert!(c);
            }
            out.extend_from_slice(&[a, b, c]);
            push_edge!(b, a);
            push_edge!(c, b);
            push_edge!(a, c);
        }
    }
    if r.pos != r.end {
        return Err("meshopt: trailing triangle data");
    }
    Ok(out)
}

/// Mode 2 (`INDICES`): returns indices.
pub(crate) fn decode_indices(count: usize, data: &[u8]) -> Result<Vec<u32>> {
    if data.len() < 1 + 4 || data[0] != 0xd1 {
        return Err("meshopt: bad index header");
    }
    let mut r = Reader {
        data,
        pos: 1,
        end: data.len() - 4,
    };
    let mut last = [0u32; 2];
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let v = r.varint()?;
        let b = (v & 1) as usize;
        let d = if v & 2 != 0 { !(v >> 2) } else { v >> 2 };
        last[b] = last[b].wrapping_add(d);
        out.push(last[b]);
    }
    Ok(out)
}

/// Applies a decode filter in place (`OCTAHEDRAL`, `QUATERNION`, `EXPONENTIAL`).
pub(crate) fn apply_filter(filter: &str, stride: usize, data: &mut [u8]) -> Result<()> {
    match filter {
        "NONE" => Ok(()),
        "OCTAHEDRAL" => {
            if stride == 4 {
                for e in data.chunks_exact_mut(4) {
                    let i = [e[0] as i8, e[1] as i8, e[2] as i8];
                    let o = octa([i[0] as f32, i[1] as f32, i[2] as f32], 127.0);
                    for k in 0..3 {
                        e[k] = (o[k] as i8) as u8;
                    }
                }
                Ok(())
            } else if stride == 8 {
                for e in data.chunks_exact_mut(8) {
                    let g = |k: usize| i16::from_le_bytes([e[2 * k], e[2 * k + 1]]) as f32;
                    let o = octa([g(0), g(1), g(2)], 32767.0);
                    for k in 0..3 {
                        e[2 * k..2 * k + 2].copy_from_slice(&(o[k] as i16).to_le_bytes());
                    }
                }
                Ok(())
            } else {
                Err("meshopt: octahedral filter needs stride 4 or 8")
            }
        }
        "QUATERNION" => {
            if stride != 8 {
                return Err("meshopt: quaternion filter needs stride 8");
            }
            for e in data.chunks_exact_mut(8) {
                let g = |k: usize| i16::from_le_bytes([e[2 * k], e[2 * k + 1]]);
                let range = 1.0 / 2f32.sqrt();
                let i3 = g(3);
                let one = (i3 | 3) as f32;
                let x = g(0) as f32 / one * range;
                let y = g(1) as f32 / one * range;
                let z = g(2) as f32 / one * range;
                let w = (1.0 - x * x - y * y - z * z).max(0.0).sqrt();
                let mc = (i3 & 3) as usize;
                let mut o = [0i16; 4];
                o[(mc + 1) % 4] = (x * 32767.0).round() as i16;
                o[(mc + 2) % 4] = (y * 32767.0).round() as i16;
                o[(mc + 3) % 4] = (z * 32767.0).round() as i16;
                o[mc] = (w * 32767.0).round() as i16;
                for k in 0..4 {
                    e[2 * k..2 * k + 2].copy_from_slice(&o[k].to_le_bytes());
                }
            }
            Ok(())
        }
        "EXPONENTIAL" => {
            if stride % 4 != 0 {
                return Err("meshopt: exponential filter needs stride multiple of 4");
            }
            for e in data.chunks_exact_mut(4) {
                let v = i32::from_le_bytes([e[0], e[1], e[2], e[3]]);
                let ex = v >> 24;
                let m = (v << 8) >> 8;
                let f = 2f32.powi(ex) * m as f32;
                e.copy_from_slice(&f.to_le_bytes());
            }
            Ok(())
        }
        _ => Err("meshopt: unknown filter"),
    }
}

fn octa(i: [f32; 3], max: f32) -> [f32; 3] {
    let one = if i[2] == 0.0 { 1.0 } else { i[2] };
    let mut x = i[0] / one;
    let mut y = i[1] / one;
    let z = 1.0 - x.abs() - y.abs();
    let t = z.min(0.0);
    x -= t.copysign(x);
    y -= t.copysign(y);
    let len = (x * x + y * y + z * z).sqrt();
    let len = if len > 0.0 { len } else { 1.0 };
    [
        (x / len * max).round(),
        (y / len * max).round(),
        (z / len * max).round(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_example_4bit_group() {
        // One attribute block: stride 4, 16 elements; byte 0 uses the spec's
        // 4-bit example, bytes 1..3 are all-zero groups.
        let mut s = vec![0xa0];
        s.push(0b10); // header: group 0 mode 2
        s.extend_from_slice(&[0x17, 0x5f, 0xf0, 0xbc, 0x77, 0xa9, 0x21, 0x00, 0x34, 0xb5]);
        s.extend_from_slice(&[0, 0, 0]);
        s.extend_from_slice(&[0u8; 32]); // tail: baseline zero
        let out = decode_attributes(16, 4, &s).unwrap();
        let expect: [i32; 16] = [-1, -4, -3, 26, -91, 0, -6, 6, -4, -4, 5, -5, 1, -1, 0, 0];
        let mut acc: u8 = 0;
        for (j, d) in expect.iter().enumerate() {
            acc = acc.wrapping_add(*d as u8);
            assert_eq!(out[j * 4], acc, "element {j}");
            assert_eq!(out[j * 4 + 1], 0);
        }
    }

    #[test]
    fn index_sequence() {
        // deltas +1 (baseline 0), +5 (baseline 1), -1 (baseline 0)
        let enc = |d: i32, b: u32| -> u8 { ((((d << 1) ^ (d >> 31)) as u32) << 1 | b) as u8 };
        let s = [0xd1, enc(1, 0), enc(5, 1), enc(-1, 0), 0, 0, 0, 0];
        assert_eq!(decode_indices(3, &s).unwrap(), vec![1, 5, 0]);
    }

    #[test]
    fn triangles_explicit() {
        // 0xfe with zw=0x00: a=next(0), b=next(1), c=next(2); then 0x00:
        // edge 0 (most recent pushed = (a,c) = (0,2)), c = next = 3.
        let mut s = vec![0xe1, 0xfe, 0x00, 0x00];
        s.extend_from_slice(&[0u8; 16]);
        assert_eq!(decode_triangles(6, &s).unwrap(), vec![0, 1, 2, 0, 2, 3]);
    }

    #[test]
    fn garbage_never_panics() {
        let mut x: u32 = 12345;
        for n in 0..300usize {
            let data: Vec<u8> = (0..n)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    x as u8
                })
                .collect();
            for hdr in [0xa0u8, 0xe1, 0xd1] {
                let mut d = data.clone();
                if !d.is_empty() {
                    d[0] = hdr;
                }
                let _ = decode_attributes(n % 40, 4 * (1 + n % 5), &d);
                let _ = decode_triangles(3 * (n % 30), &d);
                let _ = decode_indices(n % 50, &d);
            }
        }
    }
}
