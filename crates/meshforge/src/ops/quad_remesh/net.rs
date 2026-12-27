//! A triangle mesh that can cut and collapse edges, always staying a
//! manifold, with sharp edges and borders that keep their place.

use super::vec::{add, cross, dot, len, mul, sub, unit, V3};
use crate::hash::FxBuild;
use std::collections::HashSet;

pub(super) const DEAD: [u32; 3] = [u32::MAX; 3];

/// A vertex free on the surface, on a sharp or border line, or fixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Free,
    Line,
    Corner,
}

pub(super) struct Net {
    pub p: Vec<V3>,
    pub t: Vec<[u32; 3]>,
    /// Triangles at each vertex.
    at: Vec<Vec<u32>>,
    pub kind: Vec<Kind>,
    /// Vertices on a border.
    open: Vec<bool>,
    /// Sharp and border edges, `(low, high)`.
    pub lines: HashSet<(u32, u32), FxBuild>,
}

#[inline]
pub(super) fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

impl Net {
    pub fn new(p: Vec<V3>, t: Vec<[u32; 3]>) -> Net {
        let mut at = vec![Vec::new(); p.len()];
        for (i, t) in t.iter().enumerate() {
            for &v in t {
                at[v as usize].push(i as u32);
            }
        }
        Net {
            p,
            t,
            at,
            kind: Vec::new(),
            open: Vec::new(),
            lines: HashSet::default(),
        }
    }

    pub fn used(&self, v: usize) -> bool {
        !self.at[v].is_empty()
    }

    /// Neighbours of `v`, ascending.
    fn ring(&self, v: u32, out: &mut Vec<u32>) {
        out.clear();
        for &t in &self.at[v as usize] {
            out.extend(self.t[t as usize].iter().filter(|&&w| w != v));
        }
        out.sort_unstable();
        out.dedup();
    }

    pub fn normal(&self, t: u32) -> V3 {
        let [a, b, c] = self.t[t as usize].map(|v| self.p[v as usize]);
        cross(sub(b, a), sub(c, a))
    }

    /// The triangles on edge `ab`: how many, and up to two of them.
    pub fn sides(&self, a: u32, b: u32) -> (usize, [u32; 2]) {
        let mut r = [u32::MAX; 2];
        let mut n = 0;
        for &t in &self.at[a as usize] {
            if self.t[t as usize].contains(&b) {
                if n < 2 {
                    r[n] = t;
                }
                n += 1;
            }
        }
        (n, r)
    }

    /// The corner of `t` that is not on edge `ab`.
    pub fn apex(&self, t: u32, a: u32, b: u32) -> u32 {
        let t = self.t[t as usize];
        if t[0] != a && t[0] != b {
            t[0]
        } else if t[1] != a && t[1] != b {
            t[1]
        } else {
            t[2]
        }
    }

    /// Cuts every edge longer than `max` at its middle, longest first.
    pub fn refine(&mut self, max: f64) {
        loop {
            let mut long: Vec<(f64, u32, u32)> = Vec::new();
            for t in &self.t {
                for k in 0..3 {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    let d = sub(self.p[a as usize], self.p[b as usize]);
                    let d = dot(d, d);
                    if d > max * max {
                        let (a, b) = key(a, b);
                        long.push((d, a, b));
                    }
                }
            }
            if long.is_empty() {
                return;
            }
            long.sort_unstable_by(|x, y| y.0.total_cmp(&x.0).then((x.1, x.2).cmp(&(y.1, y.2))));
            long.dedup_by_key(|e| (e.1, e.2));
            let old = self.t.len();
            let mut touched = vec![false; old];
            for (_, a, b) in long {
                let (n, ts) = self.sides(a, b);
                let ts = &ts[..n.min(2)];
                if ts.iter().any(|&t| t as usize >= old || touched[t as usize]) {
                    continue;
                }
                let m = self.p.len() as u32;
                self.p
                    .push(mul(add(self.p[a as usize], self.p[b as usize]), 0.5));
                self.at.push(Vec::with_capacity(4));
                for &t in ts {
                    touched[t as usize] = true;
                    let c = self.apex(t, a, b);
                    let was = self.t[t as usize];
                    let new = self.t.len() as u32;
                    self.t[t as usize] = was.map(|v| if v == b { m } else { v });
                    self.t.push(was.map(|v| if v == a { m } else { v }));
                    self.at[b as usize].retain(|&x| x != t);
                    self.at[b as usize].push(new);
                    self.at[m as usize].extend([t, new]);
                    self.at[c as usize].push(new);
                }
            }
        }
    }

    /// Edges `(low, high)`, ascending.
    pub fn edges(&self) -> Vec<(u32, u32)> {
        let mut e: Vec<(u32, u32)> = Vec::with_capacity(3 * self.t.len());
        for t in self.t.iter().filter(|t| **t != DEAD) {
            e.extend([key(t[0], t[1]), key(t[1], t[2]), key(t[2], t[0])]);
        }
        e.sort_unstable();
        e.dedup();
        e
    }

    /// Finds the borders and the edges whose faces meet at more than the
    /// angle with cosine `sharp`, and each vertex's kind.
    pub fn mark(&mut self, edges: &[(u32, u32)], sharp: Option<f64>) {
        let nv = self.p.len();
        self.open = vec![false; nv];
        let mut ends: Vec<Vec<u32>> = vec![Vec::new(); nv];
        for &(a, b) in edges {
            let (n, t) = self.sides(a, b);
            let line = if n == 2 {
                sharp.is_some_and(|c| {
                    dot(unit(self.normal(t[0])), unit(self.normal(t[1]))) < c
                })
            } else {
                self.open[a as usize] = true;
                self.open[b as usize] = true;
                true
            };
            if line {
                self.lines.insert((a, b));
                ends[a as usize].push(b);
                ends[b as usize].push(a);
            }
        }
        self.kind = ends
            .iter()
            .enumerate()
            .map(|(v, e)| match e[..] {
                [] => Kind::Free,
                [a, b] => {
                    let d = |w: u32| unit(sub(self.p[w as usize], self.p[v]));
                    // Turning by more than 45 degrees.
                    if dot(d(a), d(b)) > -std::f64::consts::FRAC_1_SQRT_2 {
                        Kind::Corner
                    } else {
                        Kind::Line
                    }
                }
                _ => Kind::Corner,
            })
            .collect();
    }

    /// Collapses edge `ab` to the first point of `to` that turns no
    /// triangle by more than the angle with cosine `turn`, if the surface
    /// stays a manifold and keeps its lines. `a` survives, and must be of
    /// the higher kind.
    pub fn collapse(&mut self, a: u32, b: u32, to: &[V3], turn: f64, s: &mut Scratch) -> bool {
        let (ka, kb) = (self.kind[a as usize], self.kind[b as usize]);
        debug_assert!(ka >= kb);
        if kb == Kind::Corner || (kb == Kind::Line && !self.lines.contains(&key(a, b))) {
            return false;
        }
        let (n, gone) = self.sides(a, b);
        let (oa, ob) = (self.open[a as usize], self.open[b as usize]);
        if n == 0 || n > 2 || (ob && !oa) || (n == 2 && oa && ob) {
            return false;
        }
        let gone = &gone[..n];
        self.ring(a, &mut s.a);
        self.ring(b, &mut s.b);
        let mut common = 0;
        for &w in &s.b {
            let shared = s.a.binary_search(&w).is_ok();
            common += usize::from(shared);
            // No edge across the surface from border to border.
            if oa && !shared && w != a && self.open[w as usize] && !(ob && self.lines.contains(&key(b, w))) {
                return false;
            }
        }
        // Each side's far corner must keep a fan, and so must `a`.
        if common != n || s.a.len() + s.b.len() < n + 5 {
            return false;
        }
        for &t in gone {
            let c = self.apex(t, a, b) as usize;
            if self.at[c].len() <= if self.open[c] { 1 } else { 3 } {
                return false;
            }
        }
        let fits = |to: V3| {
            [a, b].iter().all(|&v| {
                self.at[v as usize].iter().all(|t| {
                    if gone.contains(t) {
                        return true;
                    }
                    let q = self.t[*t as usize].map(|w| {
                        if w == a || w == b {
                            to
                        } else {
                            self.p[w as usize]
                        }
                    });
                    let (u, v) = (sub(q[1], q[0]), sub(q[2], q[0]));
                    let new = cross(u, v);
                    let old = self.normal(*t);
                    let l = len(new);
                    l > 1e-9 * (dot(u, u) + dot(v, v)) && dot(old, new) >= turn * len(old) * l
                })
            })
        };
        let Some(&to) = to.iter().find(|&&x| fits(x)) else {
            return false;
        };
        for &t in gone {
            for v in self.t[t as usize] {
                self.at[v as usize].retain(|&x| x != t);
            }
            self.t[t as usize] = DEAD;
        }
        for t in std::mem::take(&mut self.at[b as usize]) {
            for v in &mut self.t[t as usize] {
                if *v == b {
                    *v = a;
                }
            }
            self.at[a as usize].push(t);
        }
        if kb == Kind::Line {
            for &w in &s.b {
                if self.lines.remove(&key(b, w)) && w != a {
                    self.lines.insert(key(a, w));
                }
            }
        }
        self.p[a as usize] = to;
        true
    }
}

/// Buffers for [`Net::collapse`].
#[derive(Default)]
pub(super) struct Scratch {
    a: Vec<u32>,
    b: Vec<u32>,
}
