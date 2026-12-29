//! Boulders: the rock since 0.8.0. A stone is a union of convex blocks that
//! all hold one point near its foot, so it is star-shaped about that point:
//! a net of directions over it, pulled onto the creases between the blocks'
//! sides, meets every ray once and never folds.

use super::build::{cross, dot, norm, sincos, sub};
use super::nature::Rng;
use super::Builder;
use crate::ops::noise3;
use std::cell::Cell;
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

type P3 = [f32; 3];

/// Height of the point all blocks hold above the ground (a stone is about 1
/// in radius and 1.2 high).
const EYE: f32 = 0.3;

/// The sides of the blocks, seen from the point they hold: `n . p <= w`.
struct Stone {
    blocks: Vec<Vec<(P3, f32)>>,
    noise: u32,
}

/// Where a ray leaves the stone.
struct Hit {
    r: f32,
    /// Block and side.
    side: usize,
    /// How much further the block's next side is (0 on an edge), and how much
    /// nearer the next block ends (0 in a crease).
    edge: f32,
    seam: f32,
}

fn unit(yaw: f32, up: f32) -> P3 {
    let ((s, c), (u, q)) = (sincos(yaw), sincos(up));
    [q * s, u, q * c]
}

impl Stone {
    /// Blocks of rock grown together: one tall, others leaning on it.
    fn fused(rng: &mut Rng, small: bool) -> Vec<Vec<(P3, f32)>> {
        let turn = rng.range(0.0, TAU);
        let mut blocks = Vec::new();
        for k in 0..if small { 2 } else { 3 } {
            let (size, top, out) = match k {
                0 => (rng.range(0.74, 0.82), rng.range(0.8, 0.9), 0.14),
                1 => (rng.range(0.6, 0.7), rng.range(0.42, 0.56), 0.36),
                _ => (rng.range(0.5, 0.62), rng.range(0.12, 0.28), 0.44),
            };
            let away = turn + [PI, 0.0, 1.9][k] + rng.range(-0.4, 0.4);
            let (s, c) = sincos(away);
            let o = [out * s, 0.0, out * c];
            let mut sides: Vec<(P3, f32)> = Vec::new();
            let yaw = rng.range(0.0, TAU);
            for i in 0..6 {
                let a = yaw + TAU * (i as f32 + rng.range(-0.28, 0.28)) / 6.0;
                sides.push((unit(a, rng.range(0.06, 0.34)), size * rng.range(0.84, 1.06)));
            }
            // The top slopes, mostly away from the stone's middle.
            let lean = rng.range(0.12, 0.34);
            sides.push((unit(away + rng.range(-0.9, 0.9), 0.5 * PI - lean), top));
            for _ in 0..4 {
                let n = unit(rng.range(0.0, TAU), rng.range(0.6, 1.05));
                let (s, c) = (n[1], (1.0 - n[1] * n[1]).sqrt());
                sides.push((n, (s * top + c * size) * rng.range(0.74, 0.88)));
            }
            for (n, w) in &mut sides {
                *w = (*w + dot(*n, o)).max(0.16);
            }
            blocks.push(sides);
        }
        blocks
    }

    /// Bedded rock: layers whose broken sides step back going up.
    fn bedded(rng: &mut Rng, small: bool) -> Vec<Vec<(P3, f32)>> {
        let bed = unit(rng.range(0.0, TAU), 0.5 * PI - rng.range(0.1, 0.22));
        let yaw = rng.range(0.0, TAU);
        let mut sides: Vec<(P3, f32)> = (0..7)
            .map(|i| {
                let a = yaw + TAU * (i as f32 + rng.range(-0.3, 0.3)) / 7.0;
                (unit(a, rng.range(0.03, 0.2)), rng.range(0.8, 1.0))
            })
            .collect();
        let layers = if small { 3 } else { 5 };
        let mut top = -0.12;
        let mut blocks = Vec::new();
        for k in 0..layers {
            top += rng.range(0.6, 1.4) * 1.05 / layers as f32;
            let mut b = sides.clone();
            b.push((bed, top));
            if k + 1 == layers {
                for _ in 0..3 {
                    let n = unit(rng.range(0.0, TAU), rng.range(0.5, 0.9));
                    b.push((n, (0.65 * top + 0.7) * rng.range(0.6, 0.8)));
                }
            }
            blocks.push(b);
            for (_, w) in &mut sides {
                if rng.unit() < 0.55 {
                    *w = (*w - rng.range(0.05, 0.22)).max(0.3);
                }
            }
        }
        blocks
    }

    fn hit(&self, d: P3) -> Hit {
        let mut best = Hit {
            r: 0.0,
            side: 0,
            edge: 0.0,
            seam: 0.0,
        };
        for (k, sides) in self.blocks.iter().enumerate() {
            let (mut r, mut next, mut side) = (8.0f32, 8.0f32, 0);
            for (i, &(n, w)) in sides.iter().enumerate() {
                let q = dot(n, d);
                if q * 8.0 <= w {
                    continue;
                }
                let e = w / q;
                if e < r {
                    (next, r, side) = (r, e, i);
                } else {
                    next = next.min(e);
                }
            }
            if r > best.r {
                best = Hit {
                    r,
                    side: 64 * k + side,
                    edge: next - r,
                    seam: r - best.r,
                };
            } else if r < best.r {
                // (Not a side the two blocks share.)
                best.seam = best.seam.min(best.r - r);
            }
        }
        best
    }

    /// The direction level with `d` in which the stone meets the ground.
    fn foot(&self, d: P3) -> P3 {
        let l = (d[0] * d[0] + d[2] * d[2]).sqrt();
        let (mut lo, mut hi) = (0.5 * PI, PI);
        let at = |t: f32| {
            let (s, c) = sincos(t);
            [s * d[0] / l, c, s * d[2] / l]
        };
        for _ in 0..22 {
            let t = 0.5 * (lo + hi);
            let q = at(t);
            if EYE + q[1] * self.hit(q).r > 0.0 {
                lo = t;
            } else {
                hi = t;
            }
        }
        at(lo)
    }

    fn noise(&self, p: P3, scale: f32, layer: u32) -> f32 {
        noise3(
            self.noise.wrapping_add(layer),
            p.map(|x| f64::from(x * scale)),
        ) as f32
    }
}

fn mid(a: P3, b: P3, t: f32) -> P3 {
    norm([0, 1, 2].map(|k| a[k] + t * (b[k] - a[k])))
}

/// How far from flat the corner between three directions is, against its
/// longest side; negative when it faces inward.
fn room(a: P3, b: P3, c: P3) -> f32 {
    let (u, v) = (sub(b, a), sub(c, a));
    let w = sub(c, b);
    let long = dot(u, u).max(dot(v, v)).max(dot(w, w));
    dot(a, cross(u, v)) / long
}

/// Smallest [`room`] a triangle may be left with.
const ROOM: f32 = 0.16;

/// Directions over the stone about `step` apart, in rings from the top to the
/// ground, and the triangles between them. The last `ground` stand on it.
fn net(s: &Stone, rng: &mut Rng, step: f32) -> (Vec<P3>, Vec<[usize; 3]>, usize) {
    let rings = (1.95 / step).round() as usize;
    let mut dirs = vec![[0.0, 1.0, 0.0]];
    let mut tris = Vec::new();
    // First direction and count of the ring before.
    let (mut p0, mut pn, mut pt) = (0usize, 1usize, 0.0f32);
    let mut count = 1;
    for k in 1..=rings {
        let u = k as f32 / rings as f32;
        count = ((TAU * libm::sinf(1.95 * u) / step).round() as usize).max(5);
        let turn = pt + PI / count as f32;
        let base = dirs.len();
        for i in 0..count {
            let last = k == rings;
            let shake = if last { 0.0 } else { 0.24 };
            let a = turn + TAU * (i as f32 + rng.range(-shake, shake)) / count as f32;
            let foot = s.foot(unit(a, 0.0));
            if last {
                dirs.push(foot);
                continue;
            }
            let t = u + rng.range(-shake, shake) / rings as f32;
            let (si, co) = sincos(t * libm::acosf(foot[1]));
            let l = (1.0 - foot[1] * foot[1]).sqrt();
            dirs.push([si * foot[0] / l, co, si * foot[2] / l]);
        }
        // Zip the two rings.
        let (mut i, mut j) = (0, 0);
        while i < pn || j < count {
            let next = |t: f32, n: usize, q: usize| t + TAU * (q + 1) as f32 / n as f32;
            let (a, b) = (p0 + i % pn, base + j % count);
            if pn > 1 && i < pn && (j == count || next(pt, pn, i) < next(turn, count, j)) {
                tris.push([a, b, p0 + (i + 1) % pn]);
                i += 1;
            } else if j < count {
                tris.push([a, b, base + (j + 1) % count]);
                j += 1;
            } else {
                break;
            }
        }
        (p0, pn, pt) = (base, count, turn);
    }
    (dirs, tris, count)
}

/// Moves directions onto the creases that run between them.
fn snap(s: &Stone, dirs: &mut [P3], tris: &[[usize; 3]], ground: usize) {
    let first = dirs.len() - ground;
    let mut around = vec![Vec::new(); dirs.len()];
    for (i, t) in tris.iter().enumerate() {
        for &v in t {
            around[v].push(i);
        }
    }
    let mut done = vec![false; dirs.len()];
    let mut side: Vec<usize> = dirs.iter().map(|&d| s.hit(d).side).collect();
    for near in [0.3f32, 0.5, 0.62] {
        for t in tris {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                // (Each edge once: the ground's own only from its triangle.)
                if side[a] == side[b] || (a > b && b < first) {
                    continue;
                }
                let (mut lo, mut hi) = (0.0f32, 1.0f32);
                let on_foot = a >= first && b >= first;
                let at = |x: f32| {
                    let d = mid(dirs[a], dirs[b], x);
                    if on_foot {
                        s.foot(d)
                    } else {
                        d
                    }
                };
                for _ in 0..9 {
                    let m = 0.5 * (lo + hi);
                    if s.hit(at(m)).side == side[a] {
                        lo = m;
                    } else {
                        hi = m;
                    }
                }
                let x = 0.5 * (lo + hi);
                let ends = if x < 0.5 {
                    [(a, x), (b, 1.0 - x)]
                } else {
                    [(b, 1.0 - x), (a, x)]
                };
                if ends.iter().any(|&(v, x)| done[v] && x < 0.08) {
                    continue;
                }
                let to = at(x);
                for (v, x) in ends {
                    if done[v] || x > near || (v >= first && !on_foot) {
                        continue;
                    }
                    let old = std::mem::replace(&mut dirs[v], to);
                    let fits = around[v].iter().all(|&i| {
                        let q = tris[i].map(|w| dirs[w]);
                        room(q[0], q[1], q[2]) > ROOM
                    });
                    if fits {
                        done[v] = true;
                        side[v] = s.hit(to).side;
                        break;
                    }
                    dirs[v] = old;
                }
            }
        }
    }
}

/// Turns the edges that cut across a crease.
fn flip(s: &Stone, dirs: &[P3], tris: &mut [[usize; 3]]) {
    let r: Vec<f32> = dirs.iter().map(|&d| s.hit(d).r).collect();
    // How far the edge from `a` to `b` runs from the stone's skin.
    let off = |a: usize, b: usize| {
        let m = [0, 1, 2].map(|k| 0.5 * (r[a] * dirs[a][k] + r[b] * dirs[b][k]));
        let l = dot(m, m).sqrt();
        (l - s.hit(m.map(|x| x / l)).r).abs()
    };
    for _ in 0..4 {
        let mut side = HashMap::new();
        for (i, t) in tris.iter().enumerate() {
            for k in 0..3 {
                side.insert((t[k], t[(k + 1) % 3]), i);
            }
        }
        let mut turned = vec![false; tris.len()];
        for i in 0..tris.len() {
            for k in 0..3 {
                let [a, b, c] = [0, 1, 2].map(|j| tris[i][(k + j) % 3]);
                let Some(&j) = side.get(&(b, a)) else {
                    continue;
                };
                if turned[i] || turned[j] {
                    continue;
                }
                let d = tris[j].iter().copied().find(|&v| v != a && v != b);
                let d = d.expect("a triangle has three corners");
                let [qa, qb, qc, qd] = [a, b, c, d].map(|v| dirs[v]);
                if off(c, d) + 0.004 < off(a, b)
                    && room(qa, qd, qc) > ROOM
                    && room(qd, qb, qc) > ROOM
                {
                    tris[i] = [a, d, c];
                    tris[j] = [d, b, c];
                    turned[i] = true;
                    turned[j] = true;
                }
            }
        }
    }
}

/// Adds a stone of radius `r` standing on the ground at (`x`, `z`).
pub(super) fn boulder(b: &mut Builder, rng: &mut Rng, [x, z]: [f32; 2], r: f32, idea: u32) {
    let small = r < 0.9;
    let blocks = if idea == 0 {
        Stone::fused(rng, small)
    } else {
        Stone::bedded(rng, small)
    };
    let s = Stone {
        blocks,
        noise: (rng.unit() * 1e6) as u32,
    };
    let (mut dirs, mut tris, ground) = net(&s, rng, if small { 0.24 } else { 0.115 });
    snap(&s, &mut dirs, &tris, ground);
    flip(&s, &dirs, &mut tris);
    let first = dirs.len() - ground;
    let mut light = Vec::with_capacity(dirs.len() + 1);
    let mut pts: Vec<P3> = dirs
        .iter()
        .enumerate()
        .map(|(i, &d)| {
            let h = s.hit(d);
            let p = d.map(|q| q * h.r);
            // Worn along the edges, here a lot and there not at all.
            let near = (1.0 - h.edge / 0.16).max(0.0);
            let seam = (1.0 - h.seam / 0.2).max(0.0);
            let worn = (0.45 + 1.3 * s.noise(p, 2.7, 1)).clamp(0.0, 1.0);
            let near = near * (1.0 - seam);
            let rough = 0.045 * s.noise(p, 1.9, 2) + 0.03 * s.noise(p, 5.3, 3);
            let k = h.r * (1.0 + rough - 0.085 * near * near * worn);
            let mut q = d.map(|x| x * k);
            q[1] = if i >= first {
                0.0
            } else {
                (q[1] + EYE).max(0.02)
            };
            let tone = 0.74 + 0.16 * s.noise(p, 2.2, 4) + 0.1 * s.noise(p, 7.0, 5);
            light.push(tone * (1.0 + 0.3 * near * worn) * (1.0 - 0.5 * seam * seam));
            q
        })
        .collect();
    // The underside, which no one sees.
    let under = pts.len() as u32;
    pts.push([0.0; 3]);
    light.push(0.5);
    let mut faces: Vec<[u32; 3]> = tris.iter().map(|t| t.map(|v| v as u32)).collect();
    for i in 0..ground {
        faces.push([under, (first + (i + 1) % ground) as u32, (first + i) as u32]);
    }
    for p in &mut pts {
        *p = [x + r * p[0], r * p[1], z + r * p[2]];
    }
    let refs: Vec<&[u32]> = faces.iter().map(|f| f.as_slice()).collect();
    let m = b.mark();
    b.solid(&pts, &refs);
    let i = Cell::new(0);
    b.shade_since(m, |_| light[i.replace(i.get() + 1)]);
}
