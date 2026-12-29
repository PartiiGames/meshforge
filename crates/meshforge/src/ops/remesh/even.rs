//! Evens out single-node bumps and pits of the inside bits, 64 nodes at a
//! time.
//!
//! Noise about a voxel high would otherwise come out as steps: many extra
//! faces, few regular vertices. A node changes sides when most of the 26
//! around it lie on the other side ([`flips`]), which leaves flat, straight
//! and gently curved surfaces as they are, and the edges and corners of
//! boxes. Only where a part (or the gap beside it) is thick: some node at
//! most [`REACH`] away, on the node's own side, has all its neighbours on
//! that side too. So limbs, fingers and gaps up to about three voxels wide
//! keep every node.

use super::rays::Rays;

/// How far, in nodes along each axis, solid ground may be from a node that
/// changes.
const REACH: usize = 2;
/// Slices on each side of the one being evened.
const SIDE: usize = REACH + 1;

/// One slice of the grid across x, `words` words per y.
#[derive(Clone, Default)]
struct Slice {
    bits: Vec<u64>,
    /// First inside node and end of each row (`MAX, 0`: none).
    range: Vec<(u32, u32)>,
    /// Whether all, and any, of the 3 x 3 nodes around each are inside.
    all: Vec<u64>,
    any: Vec<u64>,
}

/// Even slices, for ascending x.
pub(super) struct Even<'a> {
    z: &'a Rays,
    nx: usize,
    ny: usize,
    words: usize,
    /// The slices `x - SIDE ..= x + SIDE`.
    at: [Slice; 2 * SIDE + 1],
    /// The next x.
    x: usize,
}

/// Bits of `a + b + c`: ones and twos.
#[inline]
fn add3(a: u64, b: u64, c: u64) -> (u64, u64) {
    let x = a ^ b;
    (x ^ c, (a & b) | (x & c))
}

/// Word `w` of a row, and the same nodes' neighbours below and above.
#[inline]
fn around(row: &[u64], w: usize) -> [u64; 3] {
    let below = if w > 0 { row[w - 1] >> 63 } else { 0 };
    let above = if w + 1 < row.len() {
        row[w + 1] << 63
    } else {
        0
    };
    [(row[w] << 1) | below, row[w], (row[w] >> 1) | above]
}

/// The nodes that change sides. `near[dx][dy][dz]`: the 27 nodes about each.
///
/// A node with `k` of its 26 neighbours on the other side changes when `k`
/// is 16 to 18, or 15 with three or more of them among the nearest six, or
/// when five of the nearest six are. On flat ground `k` is 9, on a box's
/// edge 15 (with two of the six), at its corner 19 (three).
#[inline]
fn flips(near: &[[[u64; 3]; 3]; 3]) -> u64 {
    // Nodes inside among the 27, as a five-bit number.
    let sheet = |s: &[[u64; 3]; 3]| {
        let r = [0, 1, 2].map(|y| add3(s[y][0], s[y][1], s[y][2]));
        let (n0, c0) = add3(r[0].0, r[1].0, r[2].0);
        let (m, c1) = add3(r[0].1, r[1].1, r[2].1);
        let c2 = m & c0;
        [n0, m ^ c0, c1 ^ c2, c1 & c2]
    };
    let [a, b, c] = [0, 1, 2].map(|x| sheet(&near[x]));
    let (n0, k0) = add3(a[0], b[0], c[0]);
    let (m, k1) = add3(a[1], b[1], c[1]);
    let (n1, k2) = (m ^ k0, m & k0);
    let (m, k3) = add3(a[2], b[2], c[2]);
    let (n2, k4) = add3(m, k1, k2);
    let (m, k5) = add3(a[3], b[3], c[3]);
    let (n3, k6) = add3(m, k3, k4);
    let n4 = k5 ^ k6;
    // Inside among the nearest six, three bits.
    let (s, c) = add3(near[0][1][1], near[2][1][1], near[1][0][1]);
    let (t, d) = add3(near[1][2][1], near[1][1][0], near[1][1][2]);
    let f0 = s ^ t;
    let (f1, f2) = add3(c, d, s & t);
    let me = near[1][1][1];
    // Outside: 16..=18 of 27 inside, or 15.
    let fill = (n4 & !n3 & !n2 & !(n1 & n0))
        | (!n4 & n3 & n2 & n1 & n0 & (f2 | (f1 & f0)))
        | (f2 & (f1 | f0));
    // Inside: 9..=11 of 27, itself included, or 12.
    let cut = (!n4 & n3 & !n2 & (n1 | n0)) | (!n4 & n3 & n2 & !n1 & !n0 & !f2) | (!f2 & !f1);
    (!me & fill) | (me & cut)
}

impl<'a> Even<'a> {
    /// Slices from `x` on.
    pub fn new(z: &'a Rays, [nx, ny]: [usize; 2], words: usize, x: usize) -> Self {
        let mut e = Even {
            z,
            nx,
            ny,
            words,
            at: Default::default(),
            x,
        };
        for k in 0..=2 * SIDE {
            e.fill(k, (x + k).checked_sub(SIDE));
        }
        e
    }

    /// Loads slice `x` as `at[k]` (`None` or past the end: all outside).
    fn fill(&mut self, k: usize, x: Option<usize>) {
        let (ny, words) = (self.ny, self.words);
        let s = &mut self.at[k];
        if s.range.is_empty() {
            for v in [&mut s.bits, &mut s.all, &mut s.any] {
                v.resize(ny * words, 0);
            }
            s.range.resize(ny, (u32::MAX, 0));
        }
        // Only what the last slice here wrote.
        for y in 0..ny {
            let (lo, hi) = rows(&s.range, y);
            if lo < hi {
                for v in [&mut s.bits, &mut s.all, &mut s.any] {
                    v[y * words..(y + 1) * words].fill(0);
                }
            }
        }
        s.range.fill((u32::MAX, 0));
        let Some(x) = x.filter(|&x| x < self.nx) else {
            return;
        };
        super::cells::fill_slice(self.z, x, ny, words, &mut s.bits, &mut s.range);
        for y in 0..ny {
            let (lo, hi) = rows(&s.range, y);
            if lo >= hi {
                continue;
            }
            for w in (lo as usize).saturating_sub(1) / 64..=(hi as usize / 64).min(words - 1) {
                let (mut all, mut any) = (!0u64, 0u64);
                for y in [y.wrapping_sub(1), y, y + 1] {
                    let r = if y < ny {
                        around(&s.bits[y * words..(y + 1) * words], w)
                    } else {
                        [0; 3]
                    };
                    all &= r[0] & r[1] & r[2];
                    any |= r[0] | r[1] | r[2];
                }
                s.all[y * words + w] = all;
                s.any[y * words + w] = any;
            }
        }
    }

    /// The next slice's bits and row ranges; `bits` holds the rows of
    /// `range`, from an earlier call or empty.
    pub fn next(&mut self, bits: &mut [u64], range: &mut [(u32, u32)]) {
        let (ny, words) = (self.ny, self.words);
        let at = &self.at;
        let mid = &at[SIDE];
        for (y, range) in range.iter_mut().enumerate() {
            let (lo, hi) = [SIDE - 1, SIDE, SIDE + 1]
                .iter()
                .map(|&k| rows(&at[k].range, y))
                .fold((u32::MAX, 0), |a, b| (a.0.min(b.0), a.1.max(b.1)));
            // A node past the last one in the nine rows around has at most
            // nine inside neighbours and stays outside.
            let row = y * words..(y + 1) * words;
            let had = range.0 < range.1;
            *range = (lo, hi);
            if lo >= hi {
                if had {
                    bits[row].fill(0);
                }
                continue;
            }
            bits[row.clone()].copy_from_slice(&mid.bits[row]);
            for w in lo as usize / 64..=(hi as usize - 1) / 64 {
                let i = y * words + w;
                let any = at[SIDE - 1].any[i] | mid.any[i] | at[SIDE + 1].any[i];
                let all = at[SIDE - 1].all[i] & mid.all[i] & at[SIDE + 1].all[i];
                if any & !all == 0 {
                    continue;
                }
                let near = [SIDE - 1, SIDE, SIDE + 1].map(|k| {
                    [y.wrapping_sub(1), y, y + 1].map(|y| {
                        if y < ny {
                            around(&at[k].bits[y * words..(y + 1) * words], w)
                        } else {
                            [0; 3]
                        }
                    })
                });
                let mut f = flips(&near);
                if f != 0 {
                    let me = mid.bits[i];
                    f &= (me & self.ground(y, w, true)) | (!me & self.ground(y, w, false));
                    bits[i] ^= f;
                }
            }
        }
        self.x += 1;
        self.at.rotate_left(1);
        self.fill(2 * SIDE, Some(self.x + SIDE));
    }

    /// The nodes of word `w` in row `y` with solid ground (or, not `inside`,
    /// open space) within [`REACH`].
    fn ground(&self, y: usize, w: usize, inside: bool) -> u64 {
        let words = self.words;
        // A node and the 26 around it all on that side.
        let solid = |k: usize, i: usize| {
            let s = &self.at[k - 1..=k + 1];
            if inside {
                s[0].all[i] & s[1].all[i] & s[2].all[i]
            } else {
                !(s[0].any[i] | s[1].any[i] | s[2].any[i])
            }
        };
        let mut out = 0u64;
        for k in 1..=2 * REACH + 1 {
            for y in y.saturating_sub(REACH)..=(y + REACH).min(self.ny - 1) {
                let i = y * words + w;
                let m = solid(k, i);
                let below = if w > 0 { solid(k, i - 1) } else { 0 };
                let above = if w + 1 < words { solid(k, i + 1) } else { 0 };
                out |= m;
                for d in 1..=REACH {
                    out |= (m << d) | (below >> (64 - d)) | (m >> d) | (above << (64 - d));
                }
            }
        }
        out
    }
}

/// The range of the rows `y - 1 ..= y + 1`.
#[inline]
fn rows(r: &[(u32, u32)], y: usize) -> (u32, u32) {
    r[y.saturating_sub(1)..(y + 2).min(r.len())]
        .iter()
        .fold((u32::MAX, 0), |a, b| (a.0.min(b.0), a.1.max(b.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bit-parallel count against counting one node at a time.
    #[test]
    fn flips_match_a_plain_count() {
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        for round in 0..200 {
            let near: [[[u64; 3]; 3]; 3] = std::array::from_fn(|_| {
                std::array::from_fn(|_| {
                    std::array::from_fn(|_| {
                        let mut r = || {
                            s ^= s << 13;
                            s ^= s >> 7;
                            s ^= s << 17;
                            s.rotate_left(20)
                        };
                        // Sparse, even and dense patterns.
                        match round % 3 {
                            0 => r() & r(),
                            1 => r(),
                            _ => r() | r(),
                        }
                    })
                })
            });
            let f = flips(&near);
            for b in 0..64 {
                let at = |x: usize, y: usize, z: usize| near[x][y][z] >> b & 1;
                let me = at(1, 1, 1);
                let (mut k, mut six) = (0, 0);
                for x in 0..3 {
                    for y in 0..3 {
                        for z in 0..3 {
                            if at(x, y, z) != me {
                                k += 1;
                                let mids = [x, y, z].iter().filter(|&&c| c == 1).count();
                                six += usize::from(mids == 2);
                            }
                        }
                    }
                }
                let want = (16..=18).contains(&k) || (k == 15 && six >= 3) || six >= 5;
                assert_eq!(f >> b & 1 == 1, want, "side {me}, {k} of 26, {six} of 6");
            }
        }
    }
}
