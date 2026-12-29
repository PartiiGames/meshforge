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
const EYE: f32 = 0.2;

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
    /// Layers of rock on a tilted bed, broken off along the same joints: each
    /// is a convex block, and going up some sides step back.
    fn new(rng: &mut Rng, small: bool) -> Stone {
        let lean = rng.range(0.0, TAU);
        let bed = unit(lean, 0.5 * PI - rng.range(0.08, 0.2));
        let yaw = rng.range(0.0, TAU);
        // The joints, and how often a layer steps back from each.
        let mut sides: Vec<(P3, f32)> = Vec::new();
        let mut steps = Vec::new();
        for i in 0..7 {
            let a = yaw + TAU * (i as f32 + rng.range(-0.3, 0.3)) / 7.0;
            sides.push((unit(a, rng.range(0.04, 0.24)), rng.range(0.78, 1.0)));
            steps.push([0.12, 0.45, 0.8][(rng.unit() * 3.0) as usize]);
        }
        let layers = if small { 2 } else { 4 };
        // A slope broken across all layers, and corners off the upper ones.
        let mut cuts = vec![(unit(lean + rng.range(-1.2, 1.2), rng.range(0.6, 0.85)), 0.9)];
        for _ in 0..3 {
            let up = rng.range(0.35, 0.8);
            cuts.push((unit(rng.range(0.0, TAU), up), rng.range(0.86, 1.0)));
        }
        let mut top = 0.0;
        let mut blocks = Vec::new();
        for k in 0..layers {
            // Thick below, uneven above.
            let thick = if k == 0 { 1.2 } else { rng.range(0.5, 1.4) };
            top += thick * 0.95 / layers as f32;
            // Two blocks to a layer: at a corner between a side where the one
            // reaches further and a side where the other does, a piece is gone.
            for half in 0..2 {
                let mut b: Vec<(P3, f32)> = sides
                    .iter()
                    .enumerate()
                    .map(|(i, &(n, w))| {
                        let short = (i / 2 + k + half) % 2 == 1;
                        let turn = [0, 1, 2].map(|_| rng.range(-0.13, 0.13));
                        let n = norm([0, 1, 2].map(|k| n[k] + turn[k]));
                        let less = if short { rng.range(0.08, 0.26) } else { 0.0 };
                        (n, (w - less).max(0.3))
                    })
                    .collect();
                b.push((bed, top - 0.07 * half as f32));
                b.extend(&cuts[..if 2 * k < layers { 1 } else { 4 }]);
                blocks.push(b);
            }
            for ((_, w), often) in sides.iter_mut().zip(&steps) {
                if rng.unit() < *often {
                    *w = (*w - rng.range(0.06, 0.24)).max(0.35);
                }
            }
        }
        Stone {
            blocks,
            noise: (rng.unit() * 1e6) as u32,
        }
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

/// Weights of the points in a triangle at which [`fit`] looks.
const LOOK: [[f32; 3]; 7] = [
    [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0],
    [2.0 / 3.0, 1.0 / 6.0, 1.0 / 6.0],
    [1.0 / 6.0, 2.0 / 3.0, 1.0 / 6.0],
    [1.0 / 6.0, 1.0 / 6.0, 2.0 / 3.0],
    [3.0 / 7.0, 3.0 / 7.0, 1.0 / 7.0],
    [1.0 / 7.0, 3.0 / 7.0, 3.0 / 7.0],
    [3.0 / 7.0, 1.0 / 7.0, 3.0 / 7.0],
];

/// Moves the corners `at` (from the point the blocks hold) in or out, those
/// from `first` on excepted, and changes their tones `light`, until the
/// large triangles lie in the middle of the `skin` they stand for.
fn fit(
    skin: impl Fn(P3) -> (f32, f32),
    at: &mut [P3],
    light: &mut [f32],
    tris: &[[usize; 3]],
    first: usize,
) {
    for _ in 0..8 {
        let mut sum = vec![[0.0f32; 3]; at.len()];
        for t in tris {
            for w in LOOK {
                let q = [0, 1, 2].map(|k| (0..3).map(|c| w[c] * at[t[c]][k]).sum::<f32>());
                let tone: f32 = (0..3).map(|c| w[c] * light[t[c]]).sum();
                let l = dot(q, q).sqrt();
                let (r, there) = skin(q.map(|x| x / l));
                for c in 0..3 {
                    let w = w[c] * w[c];
                    let s = &mut sum[t[c]];
                    *s = [
                        s[0] + w,
                        s[1] + w * (r / l - 1.0),
                        s[2] + w * (there - tone),
                    ];
                }
            }
        }
        for (i, [w, out, tone]) in sum.into_iter().enumerate() {
            if i < first {
                at[i] = at[i].map(|x| x * (1.0 + 0.8 * out / w));
            }
            light[i] += 0.8 * tone / w;
        }
    }
}

/// Adds a stone of radius `r` standing on the ground at (`x`, `z`); gives
/// for each of its faces 128 times the layer, and in it the block and joint.
pub(super) fn boulder(b: &mut Builder, rng: &mut Rng, [x, z]: [f32; 2], r: f32) -> Vec<usize> {
    let small = r < 0.9;
    let s = Stone::new(rng, small);
    let apart = if small { 0.21 } else { 0.0955 } * if b.far { 2.1 } else { 1.0 };
    // (Its own dice: near and far are the same stones.)
    let (mut dirs, mut tris, ground) = net(&s, &mut Rng::new(s.noise, 0x6e65_74), apart);
    snap(&s, &mut dirs, &tris, ground);
    flip(&s, &dirs, &mut tris);
    let first = dirs.len() - ground;
    // Where direction `d` leaves the worn stone, and how light it is there.
    let skin = |d: P3| {
        let h = s.hit(d);
        let p = d.map(|q| q * h.r);
        // Worn along the edges, here a lot and there not at all.
        let near = (1.0 - h.edge / 0.16).max(0.0);
        let seam = (1.0 - h.seam / 0.2).max(0.0);
        let worn = (0.45 + 1.3 * s.noise(p, 2.7, 1)).clamp(0.0, 1.0);
        let near = near * (1.0 - seam);
        let rough = 0.045 * s.noise(p, 1.9, 2) + 0.03 * s.noise(p, 5.3, 3);
        let k = h.r * (1.0 + rough - 0.085 * near * near * worn);
        // No two layers are quite the same colour.
        let layer = (h.side / 128) as f32 * 0.618_034;
        let tone = 0.8 + 0.13 * s.noise(p, 2.2, 4) + 0.1 * s.noise(p, 7.0, 5);
        let tone = tone * (0.86 + 0.14 * (layer - layer.floor()));
        (
            k,
            tone * (1.0 + 0.4 * near * worn) * (1.0 - 0.6 * seam * seam),
        )
    };
    let mut light = Vec::with_capacity(dirs.len() + 1);
    let mut pts: Vec<P3> = dirs
        .iter()
        .enumerate()
        .map(|(i, &d)| {
            let (k, tone) = skin(d);
            light.push(tone);
            let q = d.map(|x| x * k);
            [q[0], if i >= first { -EYE } else { q[1] }, q[2]]
        })
        .collect();
    if b.far {
        fit(skin, &mut pts, &mut light, &tris, first);
    }
    for (i, q) in pts.iter_mut().enumerate() {
        q[1] = if i >= first {
            0.0
        } else {
            (q[1] + EYE).max(0.02)
        };
    }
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
    let joint = |t: &[usize; 3]| {
        let m = [0, 1, 2].map(|k| t.iter().map(|&v| dirs[v][k]).sum::<f32>());
        s.hit(norm(m)).side
    };
    tris.iter()
        .map(joint)
        .chain((0..ground).map(|_| 1023))
        .collect()
}
