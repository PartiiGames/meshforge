//! A bound on the work of drawing one CFF glyph, found before ttf-parser
//! draws it.
//!
//! Type 2 charstrings call subroutines (nested up to 10 deep in
//! ttf-parser), and nothing limits how often: 30 calls per level over 10
//! levels is 30^10 drawing steps from a few hundred bytes. This walks the
//! glyph's charstring and its subroutine calls the way an interpreter
//! does, counting steps (numbers and operators read), and stops once the
//! count passes a limit, so a hostile glyph costs at most that many steps
//! here and is refused before ttf-parser sees it. Written for meshforge from
//! the CFF and Type 2 charstring specifications (Adobe TN 5176, 5177).

/// An INDEX: its items' byte ranges in the table.
struct Index<'a> {
    items: Vec<&'a [u8]>,
}

fn u16_at(d: &[u8], i: usize) -> Option<usize> {
    d.get(i..i + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)
}

/// Reads an INDEX at `pos`; returns it and the position after it.
fn index(d: &[u8], pos: usize) -> Option<(Index<'_>, usize)> {
    let count = u16_at(d, pos)?;
    if count == 0 {
        return Some((Index { items: Vec::new() }, pos + 2));
    }
    let size = *d.get(pos + 2)? as usize;
    if !(1..=4).contains(&size) {
        return None;
    }
    let off = |k: usize| -> Option<usize> {
        let at = pos + 3 + k * size;
        let b = d.get(at..at + size)?;
        Some(b.iter().fold(0usize, |a, &x| (a << 8) | x as usize))
    };
    let base = pos + 3 + (count + 1) * size - 1;
    let mut items = Vec::with_capacity(count);
    for k in 0..count {
        let (a, b) = (off(k)?, off(k + 1)?);
        items.push(d.get(base.checked_add(a)?..base.checked_add(b)?)?);
    }
    Some((Index { items }, base + off(count)?))
}

/// A DICT's operators with their operands (escape operators as 1200 + b).
fn dict(d: &[u8]) -> Option<Vec<(u16, Vec<f64>)>> {
    let mut out = Vec::new();
    let mut ops: Vec<f64> = Vec::new();
    let mut i = 0;
    while i < d.len() {
        let b = d[i];
        match b {
            0..=21 => {
                let op = if b == 12 {
                    i += 1;
                    1200 + *d.get(i)? as u16
                } else {
                    b as u16
                };
                out.push((op, std::mem::take(&mut ops)));
                i += 1;
            }
            28 => {
                ops.push(u16_at(d, i + 1)? as i16 as f64);
                i += 3;
            }
            29 => {
                let v = d.get(i + 1..i + 5)?;
                ops.push(i32::from_be_bytes([v[0], v[1], v[2], v[3]]) as f64);
                i += 5;
            }
            30 => {
                // A real number: nibbles up to 0xf. Offsets are never real.
                i += 1;
                loop {
                    let x = *d.get(i)?;
                    i += 1;
                    if x & 0x0f == 0x0f || x >> 4 == 0x0f {
                        break;
                    }
                }
                ops.push(0.0);
            }
            32..=246 => {
                ops.push(b as f64 - 139.0);
                i += 1;
            }
            247..=250 => {
                ops.push((b as f64 - 247.0) * 256.0 + *d.get(i + 1)? as f64 + 108.0);
                i += 2;
            }
            251..=254 => {
                ops.push(-(b as f64 - 251.0) * 256.0 - *d.get(i + 1)? as f64 - 108.0);
                i += 2;
            }
            _ => return None,
        }
    }
    Some(out)
}

fn get(dict: &[(u16, Vec<f64>)], op: u16) -> Option<&[f64]> {
    dict.iter()
        .find(|(o, _)| *o == op)
        .map(|(_, v)| v.as_slice())
}

fn offset(x: f64) -> Option<usize> {
    (x >= 0.0 && x < u32::MAX as f64).then_some(x as usize)
}

/// Local subroutines named by a Private DICT `[size, offset]` entry.
fn local_subrs<'a>(cff: &'a [u8], private: &[f64]) -> Option<Index<'a>> {
    let [size, off] = private else { return None };
    let (size, off) = (offset(*size)?, offset(*off)?);
    let p = dict(cff.get(off..off.checked_add(size)?)?)?;
    let subrs = off.checked_add(offset(get(&p, 19)?.first().copied()?)?)?;
    Some(index(cff, subrs)?.0)
}

fn bias(n: usize) -> i64 {
    if n < 1240 {
        107
    } else if n < 33900 {
        1131
    } else {
        32768
    }
}

struct Scan<'a> {
    gsubrs: Index<'a>,
    lsubrs: Option<Index<'a>>,
    steps: u64,
    limit: u64,
    stems: usize,
    stack: Vec<f64>,
    done: bool,
}

impl Scan<'_> {
    fn run(&mut self, code: &[u8], depth: u8) {
        let mut i = 0;
        while i < code.len() && !self.done {
            self.steps += 1;
            if self.steps > self.limit {
                self.done = true;
                return;
            }
            let b = code[i];
            i += 1;
            match b {
                // Stem hints: the stems count sizes the hint masks.
                1 | 3 | 18 | 23 => {
                    self.stems += self.stack.len() / 2;
                    self.stack.clear();
                }
                19 | 20 => {
                    self.stems += self.stack.len() / 2;
                    self.stack.clear();
                    i += self.stems.div_ceil(8);
                }
                10 | 29 => {
                    let Some(k) = self.stack.pop() else {
                        self.done = true;
                        return;
                    };
                    // ttf-parser stops past 10 nested calls.
                    if depth >= 10 {
                        self.done = true;
                        return;
                    }
                    let subrs = if b == 10 {
                        match &self.lsubrs {
                            Some(s) => &s.items,
                            None => {
                                self.done = true;
                                return;
                            }
                        }
                    } else {
                        &self.gsubrs.items
                    };
                    let k = k as i64 + bias(subrs.len());
                    let Some(&sub) = usize::try_from(k).ok().and_then(|k| subrs.get(k)) else {
                        self.done = true;
                        return;
                    };
                    self.run(sub, depth + 1);
                }
                11 => return,
                14 => {
                    self.done = true;
                    return;
                }
                12 => {
                    i += 1;
                    self.stack.clear();
                }
                0..=31 if b != 28 => self.stack.clear(),
                28 => {
                    self.stack.push(u16_at(code, i).unwrap_or(0) as i16 as f64);
                    i += 2;
                }
                32..=246 => self.stack.push(b as f64 - 139.0),
                247..=250 => {
                    let w = *code.get(i).unwrap_or(&0) as f64;
                    self.stack.push((b as f64 - 247.0) * 256.0 + w + 108.0);
                    i += 1;
                }
                251..=254 => {
                    let w = *code.get(i).unwrap_or(&0) as f64;
                    self.stack.push(-(b as f64 - 251.0) * 256.0 - w - 108.0);
                    i += 1;
                }
                255 => {
                    let v = code.get(i..i + 4).unwrap_or(&[0; 4]);
                    let x = i32::from_be_bytes([v[0], v[1], v[2], v[3]]);
                    self.stack.push(x as f64 / 65536.0);
                    i += 4;
                }
                _ => self.stack.clear(),
            }
            if self.stack.len() > 48 {
                // ttf-parser refuses deeper argument stacks.
                self.done = true;
            }
        }
    }
}

/// Steps (numbers and operators read, subroutines included) to draw glyph
/// `gid` from a `CFF ` table, counting up to just past `limit`. `None` if
/// the table cannot be read this far (then the glyph is not drawn).
pub(crate) fn glyph_steps(cff: &[u8], gid: u16, limit: u64) -> Option<u64> {
    let hdr = *cff.get(2)? as usize;
    let (_names, pos) = index(cff, hdr)?;
    let (tops, pos) = index(cff, pos)?;
    let (_strings, pos) = index(cff, pos)?;
    let (gsubrs, _) = index(cff, pos)?;
    let top = dict(tops.items.first()?)?;
    let charstrings = index(cff, offset(*get(&top, 17)?.first()?)?)?.0;
    let code = *charstrings.items.get(gid as usize)?;
    let lsubrs = match (get(&top, 1236), get(&top, 1237)) {
        // CID-keyed: the glyph's Font DICT (FDSelect) has the Private DICT.
        (Some(fdarray), Some(fdselect)) => {
            let fds = index(cff, offset(*fdarray.first()?)?)?.0;
            let sel = offset(*fdselect.first()?)?;
            let fd = match *cff.get(sel)? {
                0 => *cff.get(sel + 1 + gid as usize)? as usize,
                3 => {
                    let n = u16_at(cff, sel + 1)?;
                    let mut fd = None;
                    for r in 0..n {
                        let at = sel + 3 + 3 * r;
                        let (first, next) = (u16_at(cff, at)?, u16_at(cff, at + 3)?);
                        if (first..next).contains(&(gid as usize)) {
                            fd = Some(*cff.get(at + 2)? as usize);
                            break;
                        }
                    }
                    fd?
                }
                _ => return None,
            };
            let font = dict(fds.items.get(fd)?)?;
            get(&font, 18).and_then(|p| local_subrs(cff, p))
        }
        _ => get(&top, 18).and_then(|p| local_subrs(cff, p)),
    };
    let mut s = Scan {
        gsubrs,
        lsubrs,
        steps: 0,
        limit,
        stems: 0,
        stack: Vec::new(),
        done: false,
    };
    s.run(code, 0);
    Some(s.steps)
}
