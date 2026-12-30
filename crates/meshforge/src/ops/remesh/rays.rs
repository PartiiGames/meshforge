//! Where the grid lines cross the source triangles.
//!
//! One line per pair of nodes in the plane across an axis. The inside test
//! is exact: edge functions of lattice points in `i64`, with a point on an
//! edge moved by an infinitesimal `(e, e^2)`, so a line that meets a shared
//! edge or vertex crosses each sheet exactly once.

use super::soup::Soup;
use super::{par, FRAC, FRAC_BITS};

/// The crossings of every line along one axis, by line, ascending.
pub(super) struct Rays {
    /// Lines along the second plane axis (line `(u, v)` is `u * nv + v`).
    nv: usize,
    off: Vec<u32>,
    /// Position along the axis (lattice units) and `tri << 1 | entering`.
    hits: Vec<(i32, u32)>,
}

/// A surface crossing on a grid edge: lattice position along the edge's
/// axis and the triangle (`NO_TRI`: unknown).
pub(super) type Hit = (i32, u32);
pub(super) const NO_TRI: u32 = u32::MAX;

/// Triangles per parallel piece.
const PIECE: usize = 1 << 12;
/// Lines with at most this many crossings are sorted while filling.
const SHORT: u32 = 24;

#[inline]
fn floor_div(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

/// The lines `v` in `lo..=hi` with `c + b * v >= 0`, for lattice step `b`.
#[inline]
fn clip(c: i64, b: i64, lo: &mut i64, hi: &mut i64) {
    if b > 0 {
        *lo = (*lo).max(-floor_div(c, b));
    } else if b < 0 {
        *hi = (*hi).min(floor_div(c, -b));
    } else if c < 0 {
        *hi = -1;
    }
}

impl Rays {
    /// How many crossings [`cast`](Self::cast) stores along `axis`, without
    /// storing any: a thin triangle along a row of nodes crosses thousands
    /// of lines with hardly any area, so no estimate from areas will do.
    pub fn count(s: &Soup, axis: usize) -> u64 {
        let n = s.tris.len();
        let pieces = par::map(n.div_ceil(PIECE), |k| {
            (k * PIECE..((k + 1) * PIECE).min(n))
                .map(|t| tri_rows(s, t, axis, |_| ()))
                .sum::<u64>()
        });
        pieces.iter().sum()
    }

    pub fn cast(s: &Soup, axis: usize) -> Rays {
        let (ua, va) = plane(axis);
        let (nu, nv) = (s.dims.0[ua], s.dims.0[va]);
        let tris = &s.tris;
        let pieces = par::map(tris.len().div_ceil(PIECE), |k| {
            let all = k * PIECE..((k + 1) * PIECE).min(tris.len());
            // Exactly as many as there are: a growing vector takes twice that.
            let n: u64 = all.clone().map(|t| tri_rows(s, t, axis, |_| ())).sum();
            let mut out: Vec<(u32, i32, u32)> = Vec::with_capacity(n as usize);
            for t in all {
                cast_tri(s, t, axis, nv, &mut out);
            }
            out
        });
        let mut off = vec![0u32; nu * nv + 1];
        for p in &pieces {
            for x in p {
                off[x.0 as usize + 1] += 1;
            }
        }
        for i in 0..nu * nv {
            off[i + 1] += off[i];
        }
        let mut hits = vec![(0i32, 0u32); off[nu * nv] as usize];
        // Fill, using `off[r]` as line r's cursor; shift it back afterwards.
        let mut cur: Vec<u32> = off[..nu * nv].to_vec();
        let mut long = false;
        for p in pieces {
            for (r, w, id) in p {
                let r = r as usize;
                let (start, mut at) = (off[r], cur[r]);
                cur[r] += 1;
                if off[r + 1] - start > SHORT {
                    long = true;
                } else {
                    while at > start && hits[at as usize - 1].0 > w {
                        hits[at as usize] = hits[at as usize - 1];
                        at -= 1;
                    }
                }
                hits[at as usize] = (w, id);
            }
        }
        if long {
            // Packed, so that it is a sort the program has anyway. Triangles
            // come in order, so ids do too: equal places keep their order.
            let mut keys: Vec<u64> = Vec::new();
            for r in 0..nu * nv {
                if off[r + 1] - off[r] > SHORT {
                    let line = &mut hits[off[r] as usize..off[r + 1] as usize];
                    keys.clear();
                    for h in line.iter() {
                        keys.push((((h.0 as u32) ^ (1 << 31)) as u64) << 32 | h.1 as u64);
                    }
                    keys.sort_unstable();
                    for (h, &k) in line.iter_mut().zip(&keys) {
                        *h = (((k >> 32) as u32 ^ (1 << 31)) as i32, k as u32);
                    }
                }
            }
        }
        Rays { nv, off, hits }
    }

    /// Crossings.
    pub fn len(&self) -> usize {
        self.hits.len()
    }

    #[inline]
    pub fn line(&self, u: usize, v: usize) -> &[(i32, u32)] {
        let r = u * self.nv + v;
        &self.hits[self.off[r] as usize..self.off[r + 1] as usize]
    }

    /// The surface crossing on line `(u, v)` between nodes `k` and `k + 1`,
    /// of which exactly one is inside (`low`: node `k` is): the change
    /// between outside and inside nearest the outside node.
    pub fn crossing(&self, u: usize, v: usize, k: usize, low: bool) -> Hit {
        let (a, b) = ((k as i64 * FRAC) as i32, ((k as i64 + 1) * FRAC) as i32);
        let line = self.line(u, v);
        let mut w = 0i32;
        let mut found: Option<Hit> = None;
        for &(x, id) in line {
            if x > b {
                break;
            }
            let was = w != 0;
            w += if id & 1 == 1 { 1 } else { -1 };
            if x > a && was != (w != 0) {
                found = Some((x, id >> 1));
                if !low {
                    break;
                }
            }
        }
        if let Some(f) = found {
            return f;
        }
        // The lines along different axes can disagree about a node within
        // rounding of the surface, or one of the nodes was evened out: take
        // the closest crossing, at the end it is nearest to.
        let mut best = (a + (b - a) / 2, NO_TRI);
        let mut gap = 2 * FRAC as i32;
        for &(x, id) in line {
            let g = (a - x).max(x - b).max(0);
            if g < gap {
                gap = g;
                best = (x.clamp(a, b), id >> 1);
            }
        }
        best
    }

    /// Calls `f(first, end)` for every run of inside nodes `first..end` on
    /// line `(u, v)`: where the winding number is not zero.
    #[inline]
    pub fn inside_runs(&self, u: usize, v: usize, mut f: impl FnMut(usize, usize)) {
        let mut w = 0i32;
        let mut start = 0;
        for &(x, id) in self.line(u, v) {
            let was = w;
            w += if id & 1 == 1 { 1 } else { -1 };
            // The first node past the crossing.
            let k = ((x as i64 + FRAC - 1) >> FRAC_BITS) as usize;
            if was == 0 && w != 0 {
                start = k;
            } else if was != 0 && w == 0 && k > start {
                f(start, k);
            }
        }
        debug_assert_eq!(w, 0);
    }
}

/// The plane axes `(u, v)` of lines along `axis`.
#[inline]
pub(super) fn plane(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

/// The lines `(u, lo..=hi)` a triangle crosses, and where: at `at` on the
/// first, `slope` further on each next one.
struct Row {
    u: i64,
    lo: i64,
    hi: i64,
    at: f64,
    slope: f64,
    /// The triangle's range along the axis.
    range: (i64, i64),
    id: u32,
}

fn cast_tri(s: &Soup, t: usize, axis: usize, nv: usize, out: &mut Vec<(u32, i32, u32)>) {
    tri_rows(s, t, axis, |r| {
        let row = r.u as usize * nv;
        for v in r.lo..=r.hi {
            let x = (r.at + r.slope * (v - r.lo) as f64).round() as i64;
            let x = x.clamp(r.range.0, r.range.1) as i32;
            out.push(((row + v as usize) as u32, x, r.id));
        }
    });
}

/// Calls `f` for each row of lines that triangle `t` crosses; returns the
/// number of lines.
#[inline]
fn tri_rows(s: &Soup, t: usize, axis: usize, mut f: impl FnMut(Row)) -> u64 {
    let (ua, va) = plane(axis);
    let mut p = s.tris[t].map(|v| {
        let q = s.q[v as usize];
        [q[ua] as i64, q[va] as i64, q[axis] as i64]
    });
    let area = |p: &[[i64; 3]; 3]| {
        (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0])
    };
    let mut a2 = area(&p);
    if a2 == 0 {
        return 0;
    }
    // The normal's sign along the axis: `(x, z)` is left-handed about y.
    let along = (a2 > 0) != (axis == 1);
    if a2 < 0 {
        p.swap(1, 2);
        a2 = -a2;
    }
    let id = (t as u32) << 1 | !along as u32;
    let min = |k: usize| p[0][k].min(p[1][k]).min(p[2][k]);
    let max = |k: usize| p[0][k].max(p[1][k]).max(p[2][k]);
    let node_up = |x: i64| (x + FRAC - 1) >> FRAC_BITS;
    let (u0, u1) = (node_up(min(0)), max(0) >> FRAC_BITS);
    let (v0, v1) = (node_up(min(1)), max(1) >> FRAC_BITS);
    if u0 > u1 || v0 > v1 {
        return 0;
    }
    let range = (min(2), max(2));
    // Edge k runs from corner k + 1 to k + 2: its function, at corner k,
    // is the area, so it weights corner k.
    let e: [(i64, i64, i64); 3] = std::array::from_fn(|k| {
        let (a, b) = (p[(k + 1) % 3], p[(k + 2) % 3]);
        let (du, dv) = (-(b[1] - a[1]), b[0] - a[0]);
        // On the edge: inside if the nudge (e, e^2) goes in.
        let tie = du > 0 || (du == 0 && dv > 0);
        let c = -(du * a[0] + dv * a[1]);
        (c - !tie as i64, du * FRAC, dv * FRAC)
    });
    let inv = 1.0 / a2 as f64;
    let w = p.map(|c| c[2] as f64);
    let slope = (e[0].2 as f64 * w[0] + e[1].2 as f64 * w[1] + e[2].2 as f64 * w[2]) * inv;
    let mut n = 0;
    for u in u0..=u1 {
        let (mut lo, mut hi) = (v0, v1);
        let c = e.map(|(c, du, _)| c + du * u);
        for k in 0..3 {
            clip(c[k], e[k].2, &mut lo, &mut hi);
        }
        if lo > hi {
            continue;
        }
        let b: [f64; 3] = std::array::from_fn(|k| (c[k] + e[k].2 * lo) as f64);
        let at = (b[0] * w[0] + b[1] * w[1] + b[2] * w[2]) * inv;
        n += (hi - lo + 1) as u64;
        f(Row {
            u,
            lo,
            hi,
            at,
            slope,
            range,
            id,
        });
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::remesh::MAX_DIM;

    /// The last grid edge a line can have: positions stay in `i32`.
    #[test]
    fn a_crossing_at_the_far_end_of_the_largest_grid() {
        let k = MAX_DIM - 2;
        let lo = (k as i64 * FRAC) as i32;
        let line = |hits: Vec<(i32, u32)>| Rays {
            nv: 1,
            off: vec![0, hits.len() as u32],
            hits,
        };
        // Nothing near: the middle of the edge.
        let r = line(vec![]).crossing(0, 0, k, true);
        assert_eq!(r, (lo + FRAC as i32 / 2, NO_TRI));
        let r = line(vec![(5, 1), (lo + 7, 3 << 1)]).crossing(0, 0, k, true);
        assert_eq!(r, (lo + 7, 3));
    }
}
