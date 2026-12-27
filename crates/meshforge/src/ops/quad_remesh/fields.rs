//! The orientation and position fields of Jakob, Tarini, Panozzo and
//! Sorkine-Hornung, "Instant Field-Aligned Meshes" (SIGGRAPH Asia 2015),
//! written from the paper: a cross and a square lattice per vertex, each
//! smoothed over the edges, from the coarsest level of a hierarchy of
//! paired vertices to the finest.
//!
//! The sweeps update one colour of a graph colouring at a time, so the
//! result does not depend on the number of threads.

use super::vec::{across, add, cross, dot, flat, len, mul, sub, unit, V3};
use crate::ops::util::collect;

/// Sweeps per level and field.
const SWEEPS: usize = 6;

/// One level of the hierarchy.
pub(super) struct Level {
    pub p: Vec<V3>,
    pub n: Vec<V3>,
    area: Vec<f64>,
    /// Neighbours of vertex `i`: `adj[off[i]..off[i + 1]]`, with weights.
    off: Vec<u32>,
    adj: Vec<(u32, f64)>,
    /// The coarser vertex each vertex belongs to.
    up: Vec<u32>,
    /// The direction kept at vertices on a sharp or border edge.
    pub line: Vec<Option<V3>>,
    /// Vertices whose lattice point stays put.
    pub corner: Vec<bool>,
    /// Vertices by colour: no two neighbours share one.
    colours: Vec<Vec<u32>>,
}

impl Level {
    /// The finest level, over sorted unique `edges`.
    pub fn new(
        p: Vec<V3>,
        n: Vec<V3>,
        area: Vec<f64>,
        edges: &[(u32, u32)],
        line: Vec<Option<V3>>,
        corner: Vec<bool>,
    ) -> Level {
        let mut both: Vec<(u32, u32, f64)> = Vec::with_capacity(2 * edges.len());
        for &(a, b) in edges {
            both.push((a, b, 1.0));
            both.push((b, a, 1.0));
        }
        both.sort_unstable_by_key(|e| (e.0, e.1));
        Level::build(p, n, area, both, line, corner)
    }

    fn build(
        p: Vec<V3>,
        n: Vec<V3>,
        area: Vec<f64>,
        both: Vec<(u32, u32, f64)>,
        line: Vec<Option<V3>>,
        corner: Vec<bool>,
    ) -> Level {
        let nv = p.len();
        let mut off = vec![0u32; nv + 1];
        for e in &both {
            off[e.0 as usize + 1] += 1;
        }
        for i in 0..nv {
            off[i + 1] += off[i];
        }
        let adj: Vec<(u32, f64)> = both.iter().map(|e| (e.1, e.2)).collect();
        // Greedy colouring in vertex order.
        let mut colour = vec![u32::MAX; nv];
        let mut colours: Vec<Vec<u32>> = Vec::new();
        // Which vertex last saw each colour next to it.
        let mut seen: Vec<u32> = Vec::new();
        for i in 0..nv {
            for &(j, _) in &adj[off[i] as usize..off[i + 1] as usize] {
                let c = colour[j as usize];
                if c != u32::MAX {
                    seen[c as usize] = i as u32;
                }
            }
            let c = seen
                .iter()
                .position(|&s| s != i as u32)
                .unwrap_or(seen.len());
            if c == seen.len() {
                seen.push(u32::MAX);
                colours.push(Vec::new());
            }
            colour[i] = c as u32;
            colours[c].push(i as u32);
        }
        Level {
            p,
            n,
            area,
            off,
            adj,
            up: Vec::new(),
            line,
            corner,
            colours,
        }
    }

    #[inline]
    fn near(&self, i: usize) -> &[(u32, f64)] {
        &self.adj[self.off[i] as usize..self.off[i + 1] as usize]
    }

    /// Pairs neighbours with alike normals and areas, best first.
    fn coarser(&mut self) -> Level {
        let nv = self.p.len();
        let mut e: Vec<(f64, u32, u32)> = Vec::with_capacity(self.adj.len() / 2);
        for i in 0..nv {
            for &(j, _) in self.near(i) {
                let j = j as usize;
                if i < j {
                    let (a, b) = (self.area[i], self.area[j]);
                    let r = if a.max(b) > 0.0 { a.min(b) / a.max(b) } else { 1.0 };
                    e.push((dot(self.n[i], self.n[j]) * r, i as u32, j as u32));
                }
            }
        }
        e.sort_unstable_by(|x, y| y.0.total_cmp(&x.0).then((x.1, x.2).cmp(&(y.1, y.2))));
        let mut up = vec![u32::MAX; nv];
        let mut groups: Vec<(u32, u32)> = Vec::with_capacity(nv);
        for (_, i, j) in e {
            if up[i as usize] == u32::MAX && up[j as usize] == u32::MAX {
                up[i as usize] = groups.len() as u32;
                up[j as usize] = groups.len() as u32;
                groups.push((i, j));
            }
        }
        for (i, u) in up.iter_mut().enumerate() {
            if *u == u32::MAX {
                *u = groups.len() as u32;
                groups.push((i as u32, i as u32));
            }
        }
        let blend = |v: &[V3], (i, j): (u32, u32)| {
            let (i, j) = (i as usize, j as usize);
            if i == j {
                return v[i];
            }
            let (a, b) = (self.area[i], self.area[j]);
            let t = if a + b > 0.0 { b / (a + b) } else { 0.5 };
            add(mul(v[i], 1.0 - t), mul(v[j], t))
        };
        let p = groups.iter().map(|&g| blend(&self.p, g)).collect();
        let n = groups
            .iter()
            .map(|&g| {
                let x = blend(&self.n, g);
                if len(x) > 1e-6 {
                    unit(x)
                } else {
                    self.n[g.0 as usize]
                }
            })
            .collect();
        let area = groups
            .iter()
            .map(|&(i, j)| {
                let a = self.area[i as usize];
                if i == j {
                    a
                } else {
                    a + self.area[j as usize]
                }
            })
            .collect();
        let line = groups
            .iter()
            .map(|&(i, j)| self.line[i as usize].or(self.line[j as usize]))
            .collect();
        let mut both: Vec<(u32, u32, f64)> = Vec::with_capacity(self.adj.len());
        for i in 0..nv {
            for &(j, w) in self.near(i) {
                let (a, b) = (up[i], up[j as usize]);
                if a != b {
                    both.push((a, b, w));
                }
            }
        }
        // Weights are whole numbers: their sums have no order.
        both.sort_unstable_by_key(|e| (e.0, e.1));
        both.dedup_by(|x, y| {
            let same = (x.0, x.1) == (y.0, y.1);
            if same {
                y.2 += x.2;
            }
            same
        });
        self.up = up;
        let corner = vec![false; groups.len()];
        Level::build(p, n, area, both, line, corner)
    }

    /// Runs `f` on every vertex, one colour after the other.
    fn sweep(&self, x: &mut [V3], f: impl Fn(&[V3], usize) -> V3 + Sync + Send) {
        for c in &self.colours {
            let new = {
                let x = &*x;
                collect(c.len(), |k| f(x, c[k] as usize))
            };
            for (&i, v) in c.iter().zip(new) {
                x[i as usize] = v;
            }
        }
    }

    fn smooth_directions(&self, o: &mut [V3]) {
        self.sweep(o, |o, i| {
            if self.line[i].is_some() {
                return o[i];
            }
            let n = self.n[i];
            let (mut s, mut w) = (o[i], 0.0);
            for &(j, wj) in self.near(i) {
                let (a, b) = agree(s, n, o[j as usize], self.n[j as usize]);
                let x = flat(add(mul(a, w), mul(b, wj)), n);
                if len(x) > 1e-12 {
                    s = unit(x);
                    w += wj;
                }
            }
            s
        });
    }

    fn smooth_positions(&self, o: &[V3], p: &mut [V3], s: f64) {
        self.sweep(p, |p, i| {
            let (n, v) = (self.n[i], self.p[i]);
            if self.corner[i] {
                return v;
            }
            let (mut x, mut w) = (p[i], 0.0);
            for &(j, wj) in self.near(i) {
                let j = j as usize;
                // Vertices on a line listen to their own kind only.
                if self.line[i].is_some() && self.line[j].is_none() {
                    continue;
                }
                let (a, b) = agree(o[i], n, o[j], self.n[j]);
                let fa = Frame { v, n, o: a, p: x };
                let fb = Frame {
                    v: self.p[j],
                    n: self.n[j],
                    o: b,
                    p: p[j],
                };
                let ([pa, pb], _) = nearest(&fa, &fb, s);
                x = mul(add(mul(pa, w), mul(pb, wj)), 1.0 / (w + wj));
                w += wj;
                x = sub(x, mul(n, dot(n, sub(x, v))));
            }
            if let Some(d) = self.line[i] {
                x = add(v, mul(d, dot(d, sub(x, v))));
            }
            // The lattice point closest to the vertex.
            let t = cross(n, o[i]);
            let d = sub(v, x);
            let r = |q: V3| (dot(q, d) / s).round() * s;
            add(x, add(mul(o[i], r(o[i])), mul(t, r(t))))
        });
    }
}

/// The directions of crosses `a` and `b` that agree best.
#[inline]
fn agree(a: V3, na: V3, b: V3, nb: V3) -> (V3, V3) {
    let (a1, b1) = (cross(na, a), cross(nb, b));
    let d = [dot(a, b), dot(a, b1), dot(a1, b), dot(a1, b1)];
    let mut k = 0;
    for i in 1..4 {
        if d[i].abs() > d[k].abs() {
            k = i;
        }
    }
    let x = if k < 2 { a } else { a1 };
    let y = if k & 1 == 0 { b } else { b1 };
    (x, if d[k] < 0.0 { mul(y, -1.0) } else { y })
}

/// A vertex, its normal, direction and lattice origin.
#[derive(Clone, Copy)]
struct Frame {
    v: V3,
    n: V3,
    o: V3,
    p: V3,
}

/// The point near both tangent planes, between their vertices.
#[inline]
fn middle(a: &Frame, b: &Frame) -> V3 {
    let nn = dot(a.n, b.n);
    let d = sub(b.v, a.v);
    let (ab, ba) = (dot(a.n, d), -dot(b.n, d));
    let k = 1.0 / (1.0 - nn * nn + 1e-4);
    let (la, lb) = (2.0 * (ab - nn * ba) * k, 2.0 * (ba - nn * ab) * k);
    sub(
        mul(add(a.v, b.v), 0.5),
        mul(add(mul(a.n, la), mul(b.n, lb)), 0.25),
    )
}

/// The closest lattice points of two frames whose directions agree, near
/// the middle between them, and those points' lattice coordinates.
#[inline]
fn nearest(a: &Frame, b: &Frame, s: f64) -> ([V3; 2], [[f64; 2]; 2]) {
    let m = middle(a, b);
    let (ta, tb) = (cross(a.n, a.o), cross(b.n, b.o));
    let d = sub(m, a.p);
    let c = [(dot(a.o, d) / s).floor(), (dot(ta, d) / s).floor()];
    let mut best = (f64::INFINITY, [a.p, b.p], [[0.0; 2]; 2]);
    for i in 0..4 {
        let x = [c[0] + (i & 1) as f64, c[1] + (i >> 1) as f64];
        let p = add(a.p, add(mul(a.o, x[0] * s), mul(ta, x[1] * s)));
        // b's closest lattice point to it.
        let e = sub(p, b.p);
        let y = [(dot(b.o, e) / s).round(), (dot(tb, e) / s).round()];
        let q = add(b.p, add(mul(b.o, y[0] * s), mul(tb, y[1] * s)));
        let g = sub(p, q);
        let g = dot(g, g);
        if g < best.0 {
            best = (g, [p, q], [x, y]);
        }
    }
    (best.1, best.2)
}

/// Both fields on the finest level.
pub(super) struct Fields {
    pub level: Level,
    /// Unit direction and lattice point per vertex.
    pub o: Vec<V3>,
    pub p: Vec<V3>,
    s: f64,
}

impl Fields {
    /// Solves for lattice side `s`.
    pub fn solve(finest: Level, s: f64) -> Fields {
        let mut levels = vec![finest];
        loop {
            let k = levels.len() - 1;
            let before = levels[k].p.len();
            let c = levels[k].coarser();
            // Stop once pairing no longer shrinks the graph much.
            let stop = c.p.len() <= 16 || c.p.len() * 10 > before * 9;
            levels.push(c);
            if stop {
                break;
            }
        }
        let top = levels.len() - 1;
        let keep = |l: &Level, o: &mut [V3]| {
            for (o, d) in o.iter_mut().zip(&l.line) {
                if let Some(d) = d {
                    *o = *d;
                }
            }
        };
        // Directions from coarse to fine; every level's are kept.
        let mut dirs: Vec<Vec<V3>> = vec![Vec::new(); top + 1];
        for k in (0..=top).rev() {
            let l = &levels[k];
            let mut o: Vec<V3> = if k == top {
                l.n.iter().map(|&n| across(n)).collect()
            } else {
                let c = &dirs[k + 1];
                (0..l.p.len())
                    .map(|i| {
                        let x = flat(c[l.up[i] as usize], l.n[i]);
                        if len(x) > 1e-6 {
                            unit(x)
                        } else {
                            across(l.n[i])
                        }
                    })
                    .collect()
            };
            keep(l, &mut o);
            for _ in 0..SWEEPS {
                l.smooth_directions(&mut o);
            }
            dirs[k] = o;
        }
        // The coarse directions the final ones stand for.
        for k in 1..=top {
            let mut x = vec![[0.0; 3]; levels[k].p.len()];
            for (i, &u) in levels[k - 1].up.iter().enumerate() {
                let u = u as usize;
                if x[u] == [0.0; 3] {
                    x[u] = unit(flat(dirs[k - 1][i], levels[k].n[u]));
                }
            }
            for (x, n) in x.iter_mut().zip(&levels[k].n) {
                if *x == [0.0; 3] {
                    *x = across(*n);
                }
            }
            keep(&levels[k], &mut x);
            dirs[k] = x;
        }
        let mut p: Vec<V3> = levels[top].p.clone();
        for k in (0..=top).rev() {
            let l = &levels[k];
            if k < top {
                p = (0..l.p.len())
                    .map(|i| {
                        let x = p[l.up[i] as usize];
                        sub(x, mul(l.n[i], dot(l.n[i], sub(x, l.p[i]))))
                    })
                    .collect();
            }
            for _ in 0..SWEEPS {
                l.smooth_positions(&dirs[k], &mut p, s);
            }
        }
        Fields {
            level: levels.swap_remove(0),
            o: dirs.swap_remove(0),
            p,
            s,
        }
    }

    /// Whether the lattice point of `a` is also the one of `b`.
    pub fn same_point(&self, a: usize, b: usize) -> bool {
        let l = &self.level;
        let (x, y) = agree(self.o[a], l.n[a], self.o[b], l.n[b]);
        let f = |i: usize, o: V3| Frame {
            v: l.p[i],
            n: l.n[i],
            o,
            p: self.p[i],
        };
        let (_, c) = nearest(&f(a, x), &f(b, y), self.s);
        c[0] == c[1]
    }
}
