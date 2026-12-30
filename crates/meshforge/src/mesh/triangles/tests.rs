//! Faces that people make, and awkward ones, split into triangles: none
//! reversed, and nothing changed where nothing was.
//!
//! More of them: `ROUNDS=3000 cargo test --profile loop -p meshforge
//! --features replay-060,rayon --lib triangles:: -- --nocapture`.

use super::{surely_left, turn, Rule};
use crate::ops::{triangulate_faces, NgonMethod, QuadMethod};
use crate::Mesh;
use std::collections::BTreeMap;

type P2 = [f32; 2];

fn rounds(n: u64) -> u64 {
    std::env::var("ROUNDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(n)
}

/// Splitmix64.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    /// `lo..=hi`.
    fn int(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as usize) as i64
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
}

fn on_segment(a: P2, b: P2, q: P2) -> bool {
    turn(a, b, q) == 0.0 && (0..2).all(|k| q[k] >= a[k].min(b[k]) && q[k] <= a[k].max(b[k]))
}

fn touch(a: P2, b: P2, c: P2, d: P2) -> bool {
    let (s, t) = (turn(a, b, c), turn(a, b, d));
    let (u, v) = (turn(c, d, a), turn(c, d, b));
    (((s > 0.0 && t < 0.0) || (s < 0.0 && t > 0.0))
        && ((u > 0.0 && v < 0.0) || (u < 0.0 && v > 0.0)))
        || on_segment(a, b, c)
        || on_segment(a, b, d)
        || on_segment(c, d, a)
        || on_segment(c, d, b)
}

/// No two edges touch but neighbours at their shared corner.
fn is_simple(p: &[P2]) -> bool {
    let m = p.len();
    let at = |i: usize| p[i % m];
    (0..m).all(|i| {
        !on_segment(at(i), at(i + 1), at(i + 2))
            && !on_segment(at(i + 1), at(i + 2), at(i))
            && (i + 2..m).all(|j| (j + 1) % m == i || !touch(at(i), at(i + 1), at(j), at(j + 1)))
    })
}

// ----- outlines (counter-clockwise, f64) ------------------------------------

type Out = Vec<[f64; 2]>;

/// Puts corners on the edges at whole steps, each with chance `p`.
fn split_edges(r: &mut Rng, v: &[[f64; 2]], p: f64) -> Out {
    let mut o = Vec::new();
    for i in 0..v.len() {
        let (a, b) = (v[i], v[(i + 1) % v.len()]);
        o.push(a);
        let n = (b[0] - a[0]).abs().max((b[1] - a[1]).abs()).round() as i64;
        for k in 1..n {
            if r.unit() < p {
                let t = k as f64 / n as f64;
                o.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
            }
        }
    }
    o
}

/// Outline of a random patch of whole cells, all its corners kept (merged quads).
fn cells(r: &mut Rng) -> Out {
    loop {
        let mut set = vec![(0i64, 0i64)];
        for _ in 0..r.int(2, 12) {
            let (x, y) = set[r.below(set.len())];
            let c = [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)][r.below(4)];
            if !set.contains(&c) {
                set.push(c);
            }
        }
        let has = |x, y| set.contains(&(x, y));
        let mut next: BTreeMap<(i64, i64), Vec<(i64, i64)>> = BTreeMap::new();
        for &(x, y) in &set {
            for (gone, a, b) in [
                (!has(x, y - 1), (x, y), (x + 1, y)),
                (!has(x + 1, y), (x + 1, y), (x + 1, y + 1)),
                (!has(x, y + 1), (x + 1, y + 1), (x, y + 1)),
                (!has(x - 1, y), (x, y + 1), (x, y)),
            ] {
                if gone {
                    next.entry(a).or_default().push(b);
                }
            }
        }
        if next.values().any(|v| v.len() > 1) {
            continue;
        }
        let start = *next.keys().next().unwrap();
        let (mut o, mut at) = (Vec::new(), start);
        loop {
            o.push([at.0 as f64, at.1 as f64]);
            at = next[&at][0];
            if at == start {
                break;
            }
        }
        // (A patch with a hole: its outer outline.)
        return o;
    }
}

/// A random simple outline by putting corners into edges.
fn grown(r: &mut Rng, n: usize, mut pick: impl FnMut(&mut Rng, &[[f64; 2]]) -> [f64; 2]) -> Out {
    let f = |p: &[[f64; 2]]| p.iter().map(|q| q.map(|x| x as f32)).collect::<Vec<P2>>();
    let mut o: Out = loop {
        let t = vec![pick(r, &[]), pick(r, &[]), pick(r, &[])];
        if turn(f(&t)[0], f(&t)[1], f(&t)[2]) > 0.0 {
            break t;
        }
    };
    for _ in 0..n * 12 {
        if o.len() >= n {
            break;
        }
        let (q, k) = (pick(r, &o), r.below(o.len()));
        let mut t = o.clone();
        t.insert(k + 1, q);
        if is_simple(&f(&t)) {
            o = t;
        }
    }
    o
}

const LETTERS: &[(&str, &[[i32; 2]])] = &[
    ("L", &[[0, 0], [4, 0], [4, 1], [1, 1], [1, 6], [0, 6]]),
    (
        "T",
        &[
            [2, 0],
            [3, 0],
            [3, 5],
            [5, 5],
            [5, 6],
            [0, 6],
            [0, 5],
            [2, 5],
        ],
    ),
    (
        "E",
        &[
            [0, 0],
            [4, 0],
            [4, 1],
            [1, 1],
            [1, 3],
            [3, 3],
            [3, 4],
            [1, 4],
            [1, 5],
            [4, 5],
            [4, 6],
            [0, 6],
        ],
    ),
    (
        "F",
        &[
            [0, 0],
            [1, 0],
            [1, 3],
            [3, 3],
            [3, 4],
            [1, 4],
            [1, 5],
            [4, 5],
            [4, 6],
            [0, 6],
        ],
    ),
    (
        "H",
        &[
            [0, 0],
            [1, 0],
            [1, 3],
            [3, 3],
            [3, 0],
            [4, 0],
            [4, 6],
            [3, 6],
            [3, 4],
            [1, 4],
            [1, 6],
            [0, 6],
        ],
    ),
    (
        "U",
        &[
            [0, 0],
            [4, 0],
            [4, 6],
            [3, 6],
            [3, 1],
            [1, 1],
            [1, 6],
            [0, 6],
        ],
    ),
    (
        "C",
        &[
            [0, 0],
            [4, 0],
            [4, 1],
            [1, 1],
            [1, 5],
            [4, 5],
            [4, 6],
            [0, 6],
        ],
    ),
    (
        "S",
        &[
            [0, 0],
            [4, 0],
            [4, 4],
            [1, 4],
            [1, 5],
            [4, 5],
            [4, 6],
            [0, 6],
            [0, 3],
            [3, 3],
            [3, 1],
            [0, 1],
        ],
    ),
    (
        "Z",
        &[
            [0, 0],
            [4, 0],
            [4, 1],
            [1, 1],
            [4, 5],
            [4, 6],
            [0, 6],
            [0, 5],
            [3, 5],
            [0, 1],
        ],
    ),
    (
        "N",
        &[
            [0, 0],
            [1, 0],
            [1, 4],
            [3, 0],
            [4, 0],
            [4, 6],
            [3, 6],
            [3, 2],
            [1, 6],
            [0, 6],
        ],
    ),
    (
        "M",
        &[
            [0, 0],
            [1, 0],
            [1, 4],
            [2, 2],
            [3, 4],
            [3, 0],
            [4, 0],
            [4, 6],
            [3, 6],
            [2, 4],
            [1, 6],
            [0, 6],
        ],
    ),
    (
        "W",
        &[
            [1, 0],
            [2, 0],
            [3, 3],
            [4, 0],
            [5, 0],
            [6, 6],
            [5, 6],
            [4, 2],
            [3, 5],
            [2, 2],
            [1, 6],
            [0, 6],
        ],
    ),
    (
        "V",
        &[[2, 0], [3, 0], [5, 6], [4, 6], [2, 1], [1, 6], [0, 6]],
    ),
    (
        "Y",
        &[
            [2, 0],
            [3, 0],
            [3, 3],
            [5, 6],
            [4, 6],
            [2, 4],
            [1, 6],
            [0, 6],
            [2, 3],
        ],
    ),
    (
        "X",
        &[
            [0, 0],
            [1, 0],
            [2, 2],
            [3, 0],
            [4, 0],
            [3, 3],
            [4, 6],
            [3, 6],
            [2, 4],
            [1, 6],
            [0, 6],
            [1, 3],
        ],
    ),
    (
        "K",
        &[
            [0, 0],
            [1, 0],
            [1, 2],
            [3, 0],
            [4, 0],
            [2, 3],
            [4, 6],
            [3, 6],
            [1, 4],
            [1, 6],
            [0, 6],
        ],
    ),
];

const KINDS: &[&str] = &[
    "merged cells",
    "whole-number random",
    "random, near-straight",
    "letters",
    "letters, edges cut",
    "L plan",
    "T plan",
    "U/plus plan",
    "arch",
    "gear",
    "wall with openings",
    "stairs",
    "wall, window by a slit",
    "quad: dart",
    "quad: corner on a side",
    "quad: corner near a side",
    "quad: whole numbers",
    "quad: spike",
];

fn outline(r: &mut Rng, kind: usize) -> Out {
    // Lengths as people type them: tenths, or halves of tenths.
    let len = |r: &mut Rng, lo: f64, hi: f64| (r.range(lo, hi) * 20.0).round() / 20.0;
    match kind {
        0 => cells(r),
        1 => {
            let (n, g) = (r.int(5, 40) as usize, r.int(4, 12));
            grown(r, n, |r, _| [r.int(0, g) as f64, r.int(0, g) as f64])
        }
        2 => {
            let n = r.int(5, 40) as usize;
            grown(r, n, |r, o| {
                if o.is_empty() || r.below(2) == 0 {
                    return [r.unit(), r.unit()];
                }
                // On the line through two corners, or a hair beside it.
                let (a, b, t) = (o[r.below(o.len())], o[r.below(o.len())], r.range(-0.5, 1.5));
                let e = [0.0, 1e-7, 1e-5][r.below(3)];
                [0, 1].map(|k| a[k] + (b[k] - a[k]) * t + r.range(-e, e))
            })
        }
        3 | 4 => {
            let l = LETTERS[r.below(LETTERS.len())].1;
            let l: Out = l.iter().map(|q| q.map(f64::from)).collect();
            if kind == 4 {
                split_edges(r, &l, 0.5)
            } else {
                l
            }
        }
        5..=7 => {
            let (w, h) = (len(r, 3.0, 12.0), len(r, 3.0, 12.0));
            let (a, b) = (len(r, 0.5, w - 0.5), len(r, 0.5, h - 0.5));
            let v = match kind {
                5 => vec![[0.0, 0.0], [w, 0.0], [w, b], [a, b], [a, h], [0.0, h]],
                6 => {
                    let c = len(r, 0.25, a - 0.05);
                    vec![
                        [c, 0.0],
                        [a, 0.0],
                        [a, b],
                        [w, b],
                        [w, h],
                        [0.0, h],
                        [0.0, b],
                        [c, b],
                    ]
                }
                _ if r.below(2) == 0 => {
                    let c = len(r, 0.25, a - 0.05);
                    vec![
                        [0.0, 0.0],
                        [w, 0.0],
                        [w, h],
                        [a, h],
                        [a, b],
                        [c, b],
                        [c, h],
                        [0.0, h],
                    ]
                }
                _ => {
                    let (c, d) = (len(r, 0.25, a - 0.05), len(r, 0.25, b - 0.05));
                    vec![
                        [c, 0.0],
                        [a, 0.0],
                        [a, d],
                        [w, d],
                        [w, b],
                        [a, b],
                        [a, h],
                        [c, h],
                        [c, b],
                        [0.0, b],
                        [0.0, d],
                        [c, d],
                    ]
                }
            };
            if r.below(2) == 0 {
                split_edges(r, &v, 0.4)
            } else {
                v
            }
        }
        8 => {
            let (n, rad) = (r.int(3, 24), len(r, 0.4, 1.5));
            let (w, h, s) = (rad + len(r, 0.2, 1.0), len(r, 0.5, 2.0), rad + 0.3);
            let mut v = vec![[w, 0.0], [w, h + s], [-w, h + s], [-w, 0.0], [-rad, 0.0]];
            for k in 0..=n {
                let a = std::f64::consts::PI * (1.0 - k as f64 / n as f64);
                v.push([rad * a.cos(), h + rad * a.sin()]);
            }
            v.push([rad, 0.0]);
            v
        }
        9 => {
            let (n, ri, top) = (r.int(5, 24), len(r, 0.5, 2.0), r.range(0.15, 0.4));
            let ro = ri + len(r, 0.1, 0.5);
            let mut v = Vec::new();
            for k in 0..n {
                for (t, rad) in [(0.0, ri), (0.5 - top, ro), (0.5, ro), (0.75, ri)] {
                    let a = std::f64::consts::TAU * (k as f64 + t) / n as f64;
                    v.push([rad * a.cos(), rad * a.sin()]);
                }
            }
            v
        }
        10 => {
            // Doors, gaps or battlements along the top and the bottom.
            let (n, w, g) = (r.int(1, 5), len(r, 0.3, 1.5), len(r, 0.3, 1.5));
            let (h, d) = (len(r, 2.0, 4.0), len(r, 0.2, 1.8));
            let (mut v, mut x) = (vec![[0.0, 0.0]], w);
            for _ in 0..n {
                v.extend([[x, 0.0], [x, d], [x + g, d], [x + g, 0.0]]);
                x += g + w;
            }
            v.push([x, 0.0]);
            v.push([x, h]);
            if r.below(2) == 0 {
                for _ in 0..n {
                    x -= w;
                    v.extend([[x, h], [x, h - 0.15], [x - g, h - 0.15], [x - g, h]]);
                    x -= g;
                }
            }
            v.push([0.0, h]);
            v
        }
        11 => {
            let (n, run, rise) = (r.int(2, 18), len(r, 0.2, 0.4), len(r, 0.1, 0.25));
            let mut v = vec![[0.0, 0.0], [run * n as f64, 0.0]];
            for k in (0..n).rev() {
                v.push([run * (k + 1) as f64, rise * (k + 1) as f64]);
                v.push([run * k as f64, rise * (k + 1) as f64]);
            }
            v
        }
        13 => {
            // A reflex corner, near the line between its neighbours or not.
            let (b, c, t) = (
                [len(r, 1.0, 5.0), len(r, 0.0, 1.0)],
                [len(r, 0.0, 2.0), len(r, 2.0, 5.0)],
                r.unit(),
            );
            let k = [1e-7, 1e-5, 1e-3, 0.2][r.below(4)];
            let on = [0, 1].map(|i| c[i] * (1.0 - t));
            vec![
                [0.0, 0.0],
                b,
                c,
                [on[0] + b[0] * k * t, on[1] + b[1] * k * t],
            ]
        }
        14 | 15 => {
            // A triangle with a point on a side, or a hair beside it.
            let v = [0; 3].map(|_| [len(r, 0.0, 6.0), len(r, 0.0, 6.0)]);
            if turn(
                v[0].map(|x| x as f32),
                v[1].map(|x| x as f32),
                v[2].map(|x| x as f32),
            ) < 1.0
            {
                return vec![];
            }
            let t = if r.below(2) == 0 {
                r.int(1, 9) as f64 / 10.0
            } else {
                r.range(0.02, 0.98)
            };
            let e = if kind == 14 {
                0.0
            } else {
                r.range(-1e-6, 1e-6)
            };
            let p = [0, 1].map(|k| v[2][k] + (v[0][k] - v[2][k]) * t + e * v[1][k]);
            vec![v[0], v[1], v[2], p]
        }
        16 => grown(r, 4, |r, _| [r.int(0, 5) as f64, r.int(0, 5) as f64]),
        17 => {
            // Out along a side and back on it.
            let (a, h) = (len(r, 1.0, 5.0), len(r, 0.2, 3.0));
            vec![
                [0.0, 0.0],
                [0.0, a],
                [-h, a * r.range(0.3, 0.9)],
                [0.0, a * r.range(0.05, 0.3)],
            ]
        }
        _ => {
            // Window corners joined to the wall's by a slit there and back.
            let (w, h) = (len(r, 2.0, 6.0), len(r, 2.0, 4.0));
            let (x0, y0) = (len(r, 0.2, w * 0.4), len(r, 0.2, h * 0.4));
            let (x1, y1) = (len(r, w * 0.5, w - 0.2), len(r, h * 0.5, h - 0.2));
            let mut v = vec![
                [0.0, 0.0],
                [x0, y0],
                [x0, y1],
                [x1, y1],
                [x1, y0],
                [x0, y0],
                [0.0, 0.0],
            ];
            v.extend([[w, 0.0], [w, h], [0.0, h]]);
            v
        }
    }
}

const PLACES: &[&str] = &[
    "whole/typed",
    "scaled",
    "turned",
    "turned, far 100x",
    "turned, far 10000x",
    "bent 3%",
];

/// Where an outline of size `size` goes: a map of its space.
fn place(r: &mut Rng, size: f64, how: usize) -> impl Fn([f64; 3]) -> [f32; 3] {
    let s = if how == 0 {
        1.0
    } else {
        [0.1, 0.55, 1.6, 1.0 / 3.0, r.range(0.01, 50.0)][r.below(5)]
    };
    let ax = r.below(3);
    let mut m = [[0.0; 3]; 3];
    let mut off = [0.0; 3];
    if how < 2 {
        // On one of the three planes, moved by a typed offset when scaled.
        for (k, row) in m.iter_mut().enumerate() {
            row[(k + ax) % 3] = s;
        }
        if how == 1 {
            off = [0; 3].map(|_| r.int(-20, 20) as f64 * 0.1);
        }
    } else {
        let mut q = [0.0f64; 4];
        loop {
            q.iter_mut().for_each(|x| *x = r.range(-1.0, 1.0));
            let l = q.iter().map(|x| x * x).sum::<f64>();
            if (0.01..=1.0).contains(&l) {
                q.iter_mut().for_each(|x| *x /= l.sqrt());
                break;
            }
        }
        let far = [0.0, 0.0, 1.0, 100.0, 10000.0, 1.0][how] * size * s;
        off = [0; 3].map(|_| r.range(-far, far));
        let [w, x, y, z] = q;
        m = [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - w * z),
                2.0 * (x * z + w * y),
            ],
            [
                2.0 * (x * y + w * z),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - w * x),
            ],
            [
                2.0 * (x * z - w * y),
                2.0 * (y * z + w * x),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ]
        .map(|r| r.map(|c| c * s));
    }
    move |p| [0, 1, 2].map(|k| (m[k][0] * p[0] + m[k][1] * p[1] + m[k][2] * p[2] + off[k]) as f32)
}

fn size_of(o: &Out) -> f64 {
    o.iter()
        .flatten()
        .fold(0.0f64, |m, x| m.max(x.abs()))
        .max(1e-9)
}

/// The first face's corners in the plane it is split in, by vertex.
fn projected(m: &Mesh) -> Vec<P2> {
    let f = m.faces().next().unwrap();
    let (u, v, sign) = super::plane_axes(m.face_newell(f));
    let at = m
        .positions()
        .iter()
        .map(|q| [q[u], q[v] * sign])
        .collect::<Vec<_>>();
    m.face_vertices(f).map(|v| at[v.index()]).collect()
}

/// Whether a triangle is reversed, and by how much of the outline's area.
/// Panics if they do not cover it, each side used as it should be.
fn reversed(m: &Mesh, at: &[P2], tris: &[[u32; 3]]) -> (bool, f64) {
    assert_eq!(tris.len(), at.len() - 2);
    let first: Vec<usize> = m
        .face_vertices(m.faces().next().unwrap())
        .map(|v| v.index())
        .collect();
    let mut by = vec![[0.0; 2]; m.vertex_slots()];
    for (k, &v) in first.iter().enumerate() {
        by[v] = at[k];
    }
    let (mut bad, mut sum, mut neg) = (false, 0.0, 0.0);
    let mut sides = std::collections::BTreeSet::new();
    for t in tris {
        let [a, b, c] = t.map(|i| by[i as usize]);
        let x = turn(a, b, c);
        bad |= x < 0.0;
        sum += x;
        neg -= x.min(0.0);
        for k in 0..3 {
            let side = (t[k] as usize, t[(k + 1) % 3] as usize);
            assert!(sides.insert(side), "{side:?} twice: {tris:?}");
        }
    }
    // Each side of the outline once, each other one there and back.
    let next = |k: usize| (first[k], first[(k + 1) % first.len()]);
    for side in (0..first.len()).map(next) {
        assert!(sides.remove(&side), "{side:?} missing: {tris:?}");
    }
    let back = |s: &(usize, usize)| sides.contains(&(s.1, s.0));
    assert!(sides.iter().all(back), "{tris:?}");
    // They have the area that the outline has.
    let parts = (2..at.len()).map(|k| turn(at[0], at[k - 1], at[k]));
    let (area, size) = parts.fold((0.0, 0.0), |s, x| (s.0 + x, s.1 + x.abs()));
    assert!(
        (sum - area).abs() <= 1e-9 * (size + 2.0 * neg + sum.abs()),
        "{sum}, {area}"
    );
    (bad, neg / sum.abs().max(1e-300))
}

/// What the methods make of a mesh: `Mesh::triangulate`, then the command.
fn split(m: &Mesh) -> [Vec<[u32; 3]>; 3] {
    let cmd = |ngon| {
        let mut m = m.clone();
        triangulate_faces(&mut m, None, QuadMethod::Beauty, ngon);
        m.to_triangles()
    };
    [
        m.to_triangles(),
        cmd(NgonMethod::Clip),
        cmd(NgonMethod::Beauty),
    ]
}

/// Up to 0.7.1.
fn old<T>(f: impl FnOnce() -> T) -> Option<T> {
    #[cfg(feature = "replay-060")]
    {
        let _rule = Rule::Old.enter();
        Some(f())
    }
    #[cfg(not(feature = "replay-060"))]
    {
        let _ = (f, Rule::here());
        None
    }
}

#[test]
fn no_triangle_is_reversed_and_good_ones_stay() {
    #[derive(Default, Clone, Copy)]
    struct Row {
        faces: u32,
        /// Reversed up to 0.7.1, and visibly; per method.
        was: [[u32; 2]; 3],
    }
    let rounds = rounds(25);
    let mut rows = vec![[Row::default(); PLACES.len()]; KINDS.len()];
    let (slit, spike) = (12, KINDS.len() - 1);
    let mut left = [0u32; 3];
    // DUMP=file: the faces, a line of position bits each, to split them on
    // other machines too.
    let (dump, mut lines) = (std::env::var("DUMP").ok(), Vec::new());
    for round in 0..rounds {
        for kind in 0..KINDS.len() {
            let mut r = Rng(round.wrapping_mul(1_000_003) ^ ((kind as u64) << 56));
            let mut o = outline(&mut r, kind);
            if o.len() < 4 {
                continue;
            }
            let k = r.below(o.len());
            o.rotate_left(k);
            for how in 0..PLACES.len() {
                let at = place(&mut r, size_of(&o), how);
                let up = if how == 5 { 0.03 * size_of(&o) } else { 0.0 };
                let pos: Vec<[f32; 3]> = o
                    .iter()
                    .map(|p| at([p[0], p[1], r.range(-up, up)]))
                    .collect();
                let Ok(m) = Mesh::from_polygons(&pos, &[(0..pos.len() as u32).collect::<Vec<_>>()])
                else {
                    continue;
                };
                if m.num_faces() != 1 || m.face_degree(m.faces().next().unwrap()) != pos.len() {
                    continue;
                }
                let p = projected(&m);
                let simple = is_simple(&p);
                if !simple && kind != slit && kind != spike {
                    continue;
                }
                let (now, was) = (split(&m), old(|| split(&m)));
                rows[kind][how].faces += 1;
                if dump.is_some() {
                    let bits = pos.iter().flatten().map(|x| x.to_bits().to_string());
                    lines.push(bits.collect::<Vec<_>>().join(" "));
                }
                for i in 0..3 {
                    let n = reversed(&m, &p, &now[i]);
                    if let Some(was) = &was {
                        let w = reversed(&m, &p, &was[i]);
                        rows[kind][how].was[i][0] += w.0 as u32;
                        rows[kind][how].was[i][1] += (w.1 > 1e-6) as u32;
                        assert!(w.0 || now[i] == was[i], "good triangles changed: {pos:?}");
                        assert!(n.1 <= w.1, "worse than before: {pos:?}");
                    }
                    left[i] += n.0 as u32;
                    // (`beauty` looks along the normal: bent faces differ.)
                    // (A quad is judged along its normal too, and rounding far
                    // from the origin bends it.)
                    if simple && (how < 4 || o.len() > 4 && (how == 4 || i < 2)) {
                        assert!(
                            !n.0,
                            "{} {} {i}: {pos:?} -> {:?}",
                            KINDS[kind], PLACES[how], now[i]
                        );
                    }
                }
            }
        }
    }
    for (kind, row) in rows.iter().enumerate() {
        for (how, r) in row.iter().enumerate() {
            println!(
                "ROW {} | {} | faces {} | reversed before, visibly: {:?}",
                KINDS[kind], PLACES[how], r.faces, r.was
            );
        }
    }
    if let Some(f) = dump {
        std::fs::write(f, lines.join("\n")).unwrap();
    }
    println!("LEFT (bent beauty, slits and spikes) {left:?}");
    assert!(rows.iter().flatten().all(|r| r.faces > 0));
}

/// The quick test never calls a flat or right turn a left one, at any size
/// and place, and knows an ordinary left turn.
#[test]
fn surely_left_is_left() {
    let r = &mut Rng(7);
    let (mut sure, mut flat) = (0, 0);
    for _ in 0..rounds(200) * 500 {
        let size = 10f64.powf(r.range(-24.0, 6.0));
        let far = size * 10f64.powf(r.range(-1.0, 3.0));
        let o = [r.range(-far, far), r.range(-far, far)];
        let mut p = || [r.range(-size, size), r.range(-size, size)];
        let (a, b, e) = (p(), p(), p());
        let (t, off) = (r.range(-0.5, 1.5), 10f64.powf(r.range(-9.0, 0.0)));
        let c = [0, 1].map(|k| a[k] + (b[k] - a[k]) * t + e[k] * off);
        let [a, b, c] = [a, b, c].map(|q| [(q[0] + o[0]) as f32, (q[1] + o[1]) as f32]);
        let exact = turn(a, b, c);
        if surely_left(a, b, c) {
            assert!(exact > 0.0, "{a:?} {b:?} {c:?}");
            sure += 1;
        } else if exact > 0.0 {
            flat += 1;
        }
    }
    assert!(sure > 0 && flat > 0, "{sure} sure, {flat} not");
    assert!(surely_left([0.0, 0.0], [1.0, 0.0], [1.0, 1.0]));
    // Products or corners that are too large, or no number: not sure.
    let (big, inf, nan) = (3e38, f32::INFINITY, f32::NAN);
    assert!(!surely_left([0.0, 0.0], [big, 0.0], [big, big]));
    assert!(!surely_left([0.0, 0.0], [inf, 0.0], [1.0, 1.0]));
    assert!(!surely_left([0.0, 0.0], [nan, 0.0], [1.0, 1.0]));
}

/// The faces the fault was found on, from every first corner.
#[test]
fn a_diagonal_through_a_corner_reverses_nothing() {
    let l: &[P2] = &[
        [2.8, 2.5],
        [1.2, 2.5],
        [1.2, 1.4],
        [1.2, 0.3],
        [2.8, 0.3],
        [2.8, 1.4],
        [4.4, 1.4],
        [4.4, 2.5],
    ];
    let quad: &[P2] = &[[0.0, 0.0], [0.0, 0.2], [-0.0354, 0.1458], [0.0, 0.0219]];
    for (o, faulty) in [(l, 2), (quad, 4)] {
        let mut before = 0;
        for k in 0..o.len() {
            let mut p = o.to_vec();
            p.rotate_left(k);
            let pos: Vec<[f32; 3]> = p.iter().map(|q| [q[0], q[1], 0.0]).collect();
            let m = Mesh::from_polygons(&pos, &[(0..p.len() as u32).collect::<Vec<_>>()]).unwrap();
            let p = projected(&m);
            for t in split(&m) {
                assert!(!reversed(&m, &p, &t).0, "from corner {k}: {t:?}");
            }
            before += old(|| m.to_triangles()).is_some_and(|t| reversed(&m, &p, &t).0) as u32;
        }
        #[cfg(feature = "replay-060")]
        assert_eq!(before, faulty);
        let _ = (before, faulty);
    }
}

/// A random outline that touches itself but does not cross itself, from
/// triangles of a grid put together over their sides, each at most once; two
/// that lie side by side but were not put together have a slit between them.
/// With `corners`, some are put on at a corner, once per place (so that the
/// ways through it do not cross). Corners in line go by chance, so that others
/// lie on sides. `size`: least and most cells of the grid along a side.
fn put_together(r: &mut Rng, corners: bool, size: [i64; 2]) -> Option<Vec<P2>> {
    type C = (i64, i64);
    let n = r.int(size[0], size[1]);
    let missing = [0.0, 0.1, 0.3][r.below(3)];
    let stop = [0.0, 0.05, 0.1, 0.2][r.below(4)];
    let mut tris: Vec<[C; 3]> = Vec::new();
    for x in 0..n {
        for y in 0..n {
            let q = [(x, y), (x + 1, y), (x + 1, y + 1), (x, y + 1)];
            let s = r.below(2);
            for k in [0, 2] {
                if r.unit() >= missing {
                    tris.push([0, 1, 2].map(|i| q[(s + k + i) % 4]));
                }
            }
        }
    }
    if tris.is_empty() {
        return None;
    }
    let mut o = tris.swap_remove(r.below(tris.len())).to_vec();
    let mut taken: Vec<C> = Vec::new();
    while r.unit() >= stop {
        let (mut sides, mut tips) = (Vec::new(), Vec::new());
        for (k, &a) in o.iter().enumerate() {
            let b = o[(k + 1) % o.len()];
            for (j, t) in tris.iter().enumerate() {
                for h in 0..3 {
                    if (t[h], t[(h + 1) % 3]) == (b, a) {
                        sides.push((k, j, h));
                    }
                    if corners && t[h] == a && !taken.contains(&a) {
                        tips.push((k, j, h));
                    }
                }
            }
        }
        if !tips.is_empty() && (sides.is_empty() || r.unit() < 0.3) {
            let (k, j, h) = tips[r.below(tips.len())];
            let t = tris.swap_remove(j);
            taken.push(o[k]);
            let _ = o.splice(k + 1..k + 1, [t[(h + 1) % 3], t[(h + 2) % 3], t[h]]);
        } else if !sides.is_empty() {
            let (k, j, h) = sides[r.below(sides.len())];
            o.insert(k + 1, tris.swap_remove(j)[(h + 2) % 3]);
        } else {
            break;
        }
    }
    let gone = [0.0, 0.3, 0.6, 1.0][r.below(4)];
    let mut i = 0;
    while i < o.len() && o.len() > 4 {
        let (a, b, c) = (o[(i + o.len() - 1) % o.len()], o[i], o[(i + 1) % o.len()]);
        let (d, e) = ((b.0 - a.0, b.1 - a.1), (c.0 - b.0, c.1 - b.1));
        let straight = d.0 * e.1 == d.1 * e.0 && d.0 * e.0 + d.1 * e.1 > 0;
        if straight && r.unit() < gone {
            o.remove(i);
        } else {
            i += 1;
        }
    }
    if o.len() < 5 {
        return None;
    }
    // Sheared and stretched by whole numbers: exact in `f32`.
    let mut a = [0; 4].map(|_| r.int(-9, 9));
    if a[0] * a[3] - a[1] * a[2] <= 0 {
        a = [1, 0, 0, 1];
    }
    let k = r.below(o.len());
    o.rotate_left(k);
    let map = |p: &C| [p.0 * a[0] + p.1 * a[1], p.0 * a[2] + p.1 * a[3]].map(|x| x as f32);
    Some(o.iter().map(map).collect())
}

fn flat(p: &[P2]) -> Mesh {
    let pos: Vec<[f32; 3]> = p.iter().map(|q| [q[0], q[1], 0.0]).collect();
    Mesh::from_polygons(&pos, &[(0..p.len() as u32).collect::<Vec<_>>()]).unwrap()
}

/// What `knife` and `boolean` can leave, from every first corner: two parts
/// that meet at a corner (the second as it occurred), one with two corners on
/// other sides, one with slits. Old logs keep what they had.
#[test]
fn a_face_that_touches_itself_is_not_folded() {
    let six: &[P2] = &[
        [0.0, 0.0],
        [2.0, 0.0],
        [0.0, 2.0],
        [2.0, 4.0],
        [0.0, 4.0],
        [0.0, 2.0],
    ];
    let seven: &[P2] = &[
        [29999.771, -14999.758],
        [29999.883, -14999.752],
        [29999.771, -14999.623],
        [29999.924, -14999.686],
        [29999.924, -14999.475],
        [29999.771, -14999.475],
        [29999.771, -14999.623],
    ];
    let whole = |o: &[[i8; 2]]| o.iter().map(|p| p.map(f32::from)).collect::<Vec<P2>>();
    let on_sides = whole(&[[1, 0], [2, 0], [2, 2], [1, 1], [0, 2], [0, 1], [2, 1]]);
    let slits = whole(&[
        [1, 3],
        [2, 3],
        [1, 3],
        [1, 2],
        [1, 4],
        [0, 4],
        [0, 1],
        [1, 1],
        [2, 2],
        [1, 1],
        [2, 1],
        [0, 1],
        [0, 0],
        [3, 0],
        [3, 1],
        [3, 0],
        [4, 0],
        [4, 1],
        [3, 2],
        [4, 1],
        [4, 4],
        [3, 3],
        [4, 4],
        [1, 4],
    ]);
    for (o, faulty) in [(six, 5), (seven, 6), (&on_sides[..], 7), (&slits[..], 24)] {
        let mut before = 0;
        for k in 0..o.len() {
            let mut p = o.to_vec();
            p.rotate_left(k);
            let m = flat(&p);
            for t in split(&m) {
                assert!(!reversed(&m, &p, &t).0, "from corner {k}: {t:?}");
            }
            #[cfg(feature = "command")]
            assert_eq!(m.crossed_outlines(), None, "from corner {k}");
            before += old(|| m.to_triangles()).is_some_and(|t| reversed(&m, &p, &t).0) as u32;
        }
        #[cfg(feature = "replay-060")]
        assert_eq!(before, faulty);
        let _ = (before, faulty);
    }
}

/// The triangles by the command and how many faces it says are folded.
fn by_command(m: &Mesh, ngon: NgonMethod) -> (Vec<[u32; 3]>, usize) {
    let mut m = m.clone();
    let r = triangulate_faces(&mut m, None, QuadMethod::Beauty, ngon);
    (m.to_triangles(), r.folded)
}

/// Checks the face `p` by all methods: whether one of them left it folded.
/// Such a one is said, others are not.
fn left_folded(p: &[P2]) -> bool {
    let m = flat(p);
    let folded = reversed(&m, p, &m.to_triangles()).0;
    #[cfg(feature = "command")]
    assert_eq!(m.crossed_outlines().is_some(), folded, "{p:?}");
    let mut any = folded;
    for ngon in [NgonMethod::Clip, NgonMethod::Beauty] {
        let (tris, said) = by_command(&m, ngon);
        let folded = reversed(&m, p, &tris).0;
        assert_eq!(said, folded as usize, "{ngon:?} {p:?} -> {tris:?}");
        any |= folded;
    }
    any
}

#[test]
fn outlines_that_touch_themselves_are_split_right() {
    // Up to here every split can be tried within the limits.
    const ALWAYS: usize = 64;
    for (what, corners, size, count) in [
        ("over sides", false, [1, 4], rounds(300) * 5),
        ("over corners too", true, [1, 4], rounds(300) * 5),
        ("large, over sides", false, [7, 12], 40),
        ("large, over corners too", true, [7, 12], 40),
    ] {
        let mut r = Rng(11);
        let (mut all, mut before, mut left, mut most, mut tries) = (0, 0, 0, 0, 0u64);
        while all < count {
            tries += 1;
            assert!(tries < count * 100, "{what}: only {all}");
            let Some(p) = put_together(&mut r, corners, size) else {
                continue;
            };
            if is_simple(&p) {
                continue;
            }
            all += 1;
            most = most.max(p.len());
            let m = flat(&p);
            before += old(|| m.to_triangles()).is_some_and(|t| reversed(&m, &p, &t).0) as u64;
            if left_folded(&p) {
                assert!(p.len() > ALWAYS, "{what}: {p:?}");
                left += 1;
            }
        }
        println!("TOUCHING {what}: {all} of {tries}, to {most} corners, before folded {before}, now {left}");
        #[cfg(feature = "replay-060")]
        assert!(before > 0, "{what}: {before} of {all}");
    }
}

/// An outline that winds round a place twice can have triangles that are all
/// turned right but overlap: they are not taken for a split.
#[test]
fn triangles_that_overlap_are_refused() {
    use crate::ops::triangulate::split_exact;
    let five = [
        [6.0, 21.0],
        [16.0, 2.0],
        [3.0, 28.0],
        [6.0, 8.0],
        [29.0, 14.0],
    ];
    let six = [
        [5.0, 0.0],
        [7.0, 5.0],
        [1.0, 1.0],
        [8.0, 3.0],
        [5.0, 9.0],
        [5.0, 1.0],
    ];
    for p in [&five[..], &six[..]] {
        let (_, done) = split_exact(p, &mut |_| true, &mut Vec::new());
        assert!(!done, "{p:?}");
    }
    // Rounded signs fold the second one: it stays so, and is said.
    assert!(left_folded(&six));
    let m = flat(&six);
    if let Some(was) = old(|| m.to_triangles()) {
        assert_eq!(was, m.to_triangles());
    }
    #[cfg(feature = "command")]
    assert!(m.crossed_outlines().is_some());
    // Two halves that cancel out leave no normal: said as well.
    let eight = [[0.0, 0.0], [2.0, 2.0], [2.0, 1.0], [2.0, 0.0], [0.0, 2.0]];
    let m = flat(&eight);
    #[cfg(feature = "command")]
    assert!(m.crossed_outlines().is_some());
    for ngon in [NgonMethod::Clip, NgonMethod::Beauty] {
        assert_eq!(by_command(&m, ngon).1, 1, "{ngon:?}");
        // Without a normal one plane is looked at first: this one is in it.
        let up = eight.map(|p| [0.0, p[0], p[1]]);
        let mut m = Mesh::from_polygons(&up, &[(0..5).collect::<Vec<u32>>()]).unwrap();
        let r = triangulate_faces(&mut m, None, QuadMethod::Beauty, ngon);
        assert_eq!(r.folded, 1, "{ngon:?}");
        // All in line has no area to fold.
        let line = eight.map(|p| [p[0] + p[1], 0.0, 0.0]);
        let mut m = Mesh::from_polygons(&line, &[(0..5).collect::<Vec<u32>>()]).unwrap();
        let r = triangulate_faces(&mut m, None, QuadMethod::Beauty, ngon);
        assert_eq!(r.folded, 0, "{ngon:?}");
    }
}

/// Two parts with `n` corners on their far sides that meet at the origin.
fn lobes(n: i32) -> Vec<P2> {
    let y = |x: i32| (2 * n) as f32 + (x * (2 * n - x)) as f32 / 1024.0;
    let mut o: Vec<P2> = (0..=n).map(|i| [(2 * i) as f32, -y(2 * i)]).collect();
    o.push([0.0, 0.0]);
    o.extend((0..=n).rev().map(|i| [(2 * i) as f32, y(2 * i)]));
    o.push([0.0, 0.0]);
    o
}

/// A face that is too large to be split right keeps the triangles that it had,
/// and it is said; the search ends when it is told to.
#[test]
fn too_large_a_face_stays_as_it_was_and_is_said() {
    use crate::ops::triangulate::{split_exact, MAX_SEARCH_CORNERS};
    let p = lobes(30);
    assert!(!reversed(&flat(&p), &p, &flat(&p).to_triangles()).0);
    let p = lobes(150);
    assert!(p.len() > MAX_SEARCH_CORNERS);
    let m = flat(&p);
    let now = m.to_triangles();
    assert!(reversed(&m, &p, &now).0 && left_folded(&p));
    if let Some(was) = old(|| m.to_triangles()) {
        assert!(now == was);
    }
    #[cfg(feature = "command")]
    {
        let w = m.crossed_outlines().unwrap();
        assert!(w.contains("touches itself and has too many corners"), "{w}");
    }
    let square = |p: &[P2]| (p.len() * p.len()) as u64;
    let mut out = Vec::new();
    let (steps, done) = split_exact(&p, &mut |s| s < 16 * square(&p), &mut out);
    assert!(!done && steps <= 17 * square(&p), "{steps}");
    // However little it may take.
    let p = lobes(30);
    let (all, done) = split_exact(&p, &mut |_| true, &mut Vec::new());
    assert!(done && all <= 16 * square(&p), "{all}");
    for most in [0, 1, 100, all / 2, all - 1] {
        let (steps, done) = split_exact(&p, &mut |s| s < most, &mut Vec::new());
        let over = steps.saturating_sub(most);
        assert!(over <= 2 * p.len() as u64, "{steps} of {most}");
        assert!(!done || most == all - 1, "{most} of {all}");
    }
}

/// The search is for outlines that touch themselves: clipping is enough for
/// all others.
#[test]
fn simple_outlines_need_no_search() {
    let mut r = Rng(13);
    let mut all = 0;
    while all < rounds(300) * 10 {
        let kind = r.below(KINDS.len());
        let o = outline(&mut r, kind);
        let mut p: Vec<P2> = o.iter().map(|q| q.map(|x| x as f32)).collect();
        if p.len() < 4 || !is_simple(&p) {
            continue;
        }
        let around: f64 = (2..p.len()).map(|i| turn(p[0], p[i - 1], p[i])).sum();
        if around < 0.0 {
            p.reverse();
        }
        let k = r.below(p.len());
        p.rotate_left(k);
        let (_, done) = crate::ops::triangulate::clip(&p, Some(&mut |_| true), &mut Vec::new());
        assert!(done, "{p:?}");
        all += 1;
    }
}

/// A worker thread has the rule that the parallel part handed on, and a test
/// notices one that has none.
#[cfg(all(feature = "replay-060", feature = "rayon"))]
#[test]
fn workers_split_by_the_rule_of_their_caller() {
    let l = [
        [2.8f32, 2.5],
        [1.2, 2.5],
        [1.2, 1.4],
        [1.2, 0.3],
        [2.8, 0.3],
        [2.8, 1.4],
        [4.4, 1.4],
        [4.4, 2.5],
    ];
    let pos = l.map(|p| [p[0], p[1], 0.0]);
    let m = Mesh::from_polygons(&pos, &[(0..8).collect::<Vec<u32>>()]).unwrap();
    let make = || m.to_triangles();
    let (today, was) = (make(), old(make).unwrap());
    assert_ne!(today, was);
    // (Threads of its own: those that all tests share do other work too.)
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    let by = |rule: Rule| {
        pool.install(|| {
            let _rule = rule.enter();
            crate::ops::util::join(make, make)
        })
    };
    for _ in 0..64 {
        assert_eq!(by(Rule::Today), (today.clone(), today.clone()));
        assert_eq!(by(Rule::Old), (was.clone(), was.clone()));
        // Nobody's after that.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pool.install(make)));
        assert!(r.is_err(), "nobody said which rule");
    }
    assert_eq!(make(), today);
    // An export is by today's, whoever does it.
    let scene = crate::Scene::from_mesh("l", m.clone());
    let glb = || crate::io::gltf::export_glb(&scene).unwrap();
    assert_eq!(old(glb).unwrap(), glb());
    let stl = || crate::io::stl::export_stl(&[&m], false).unwrap();
    assert_eq!(old(stl).unwrap(), stl());
}

#[cfg(feature = "boolean")]
fn volume(m: &Mesh) -> f64 {
    let p = m.positions();
    let o = p[0].map(f64::from);
    let sum = m.to_triangles().iter().fold(0.0, |s, t| {
        let [a, b, c] = t.map(|i| [0, 1, 2].map(|k| p[i as usize][k] as f64 - o[k]));
        s + a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0])
    });
    sum / 6.0
}

/// The prism from `o` up to height `h`.
#[cfg(feature = "boolean")]
fn prism(o: &Out, h: [f64; 2], at: &dyn Fn([f64; 3]) -> [f32; 3]) -> Mesh {
    let n = o.len() as u32;
    let pos: Vec<[f32; 3]> = h
        .iter()
        .flat_map(|&z| o.iter().map(move |p| at([p[0], p[1], z])))
        .collect();
    let mut faces: Vec<Vec<u32>> = vec![(n..2 * n).collect(), (0..n).rev().collect()];
    faces.extend((0..n).map(|i| vec![i, (i + 1) % n, (i + 1) % n + n, i + n]));
    Mesh::from_polygons(&pos, &faces).unwrap()
}

#[cfg(feature = "boolean")]
#[test]
fn booleans_on_such_faces_are_closed_or_say_so() {
    use crate::ops::{boolean_with_report, BooleanOp, BooleanOptions};
    // Of the bars, the L and the random solids, each operation by itself: all,
    // refused, with holes that it says.
    let (mut count, mut before, mut bad) = ([[0; 3]; 3], 0, Vec::new());
    let mut check = |a: &Mesh, b: &Mesh, what: &str| {
        const SAID: &str = "has holes and says so";
        let ops = [
            BooleanOp::Difference,
            BooleanOp::Intersection,
            BooleanOp::Union,
        ];
        // The volume, or that it is refused or has holes.
        let one = |op: BooleanOp| -> Result<f64, String> {
            let r = boolean_with_report(a, b, op, &BooleanOptions::default());
            let r = r.map_err(|e| format!("{e:?}"))?;
            let (m, open) = (&r.mesh, !r.mesh.boundary_loops().is_empty());
            if r.warnings.iter().any(|w| w.contains("has holes")) != open {
                return Err(format!("is open: {open}, says {:?}", r.warnings));
            }
            if open {
                return Err(SAID.into());
            }
            Ok(if m.num_faces() == 0 { 0.0 } else { volume(m) })
        };
        let (bar, l) = (what.starts_with("bar from"), what.starts_with("L from"));
        let n = &mut count[if bar { 0 } else { 1 + usize::from(!l) }];
        before += old(|| ops.map(one)).map_or(0, |r| r.iter().filter(|r| r.is_err()).count());
        let made = ops.map(one);
        for (op, r) in ops.iter().zip(&made) {
            n[0] += 1;
            match r {
                Ok(_) => {}
                // Turned, some prisms cross themselves by their rounding:
                // refused, as ever.
                Err(e) if e == "SelfIntersecting" && what.contains("turned") => n[1] += 1,
                // A triangle without area along a side leaves holes, as ever.
                Err(e) if e == SAID && !l => n[2] += 1,
                Err(e) => bad.push(format!("{what}: {op:?} {e}")),
            }
        }
        let (va, vb) = (volume(a), volume(b));
        let [d, i, u] = made.map(|r| r.unwrap_or(f64::NAN));
        // (Not a number, so not larger, where one is missing.)
        for off in [d + i - va, u + i - va - vb, u - d - vb] {
            if off.abs() > 2e-5 * (va + vb) {
                bad.push(format!("{what}: volumes off by {off} of {va} and {vb}"));
            }
        }
    };
    let l: Out = [
        [2.8f32, 2.5],
        [1.2, 2.5],
        [1.2, 1.4],
        [1.2, 0.3],
        [2.8, 0.3],
        [2.8, 1.4],
        [4.4, 1.4],
        [4.4, 2.5],
    ]
    .map(|p| p.map(f64::from))
    .to_vec();
    let plain = |p: [f64; 3]| p.map(|x| x as f32);
    let square = |c: [f64; 2], s: f64| -> Out {
        [[-s, -s], [s, -s], [s, s], [-s, s]]
            .map(|d| [c[0] + d[0], c[1] + d[1]])
            .to_vec()
    };
    for k in 0..8 {
        let mut o = l.clone();
        o.rotate_left(k);
        let a = prism(&o, [0.0, 1.0], &plain);
        for (c, s) in [([2.4, 1.1], 0.2), ([3.4, 1.25], 0.1), ([2.8, 1.4], 0.2)] {
            check(
                &a,
                &prism(&square(c, s), [1.0 - s, 1.0 + s], &plain),
                &format!("L from {k}, cut at {c:?}"),
            );
        }
    }
    // A corner halfway along two sides: a triangle without area.
    let o = [
        [0.0, 0.0],
        [1.0, 0.0],
        [2.0, 0.0],
        [2.0, 1.0],
        [1.0, 1.0],
        [0.0, 1.0],
    ];
    for k in 0..6 {
        let mut o = o.to_vec();
        o.rotate_left(k);
        let a = prism(&o, [0.0, 0.6], &plain);
        for (c, s) in [([0.38, 1.0], 0.14), ([2.0, 0.0], 0.17), ([1.0, 1.0], 0.2)] {
            check(
                &a,
                &prism(&square(c, s), [0.6 - s, 0.6 + s], &plain),
                &format!("bar from {k}, cut at {c:?}"),
            );
        }
    }
    for round in 0..rounds(12) {
        for kind in (0..KINDS.len()).filter(|k| *k != 12 && *k != KINDS.len() - 1) {
            let mut r = Rng(round.wrapping_mul(7_000_003) ^ ((kind as u64) << 48));
            let mut o = outline(&mut r, kind);
            let flat =
                |o: &Out| is_simple(&o.iter().map(|p| p.map(|x| x as f32)).collect::<Vec<P2>>());
            if o.len() < 4 || !flat(&o) {
                continue;
            }
            // (Some of the random ones run clockwise.)
            let turns =
                |i: usize| o[i][0] * o[(i + 1) % o.len()][1] - o[i][1] * o[(i + 1) % o.len()][0];
            if (0..o.len()).map(turns).sum::<f64>() < 0.0 {
                o.reverse();
            }
            let k = r.below(o.len());
            o.rotate_left(k);
            let size = size_of(&o);
            let how = r.below(3);
            let at = place(&mut r, size, how);
            // Over a side or a diagonal.
            let (p, q, t) = (o[r.below(o.len())], o[r.below(o.len())], r.unit());
            let c = [0, 1].map(|k| p[k] + (q[k] - p[k]) * t);
            let s = size * r.range(0.02, 0.2);
            let a = prism(&o, [0.0, 0.3 * size], &at);
            if !is_simple(&projected(&a)) {
                continue;
            }
            let b = prism(&square(c, s), [0.3 * size - s, 0.3 * size + s], &at);
            check(&a, &b, &format!("{} {}, {round}", KINDS[kind], PLACES[how]));
        }
    }
    println!(
        "CUTS all, refused, with holes that it says: bars {:?}, L {:?}, random {:?}; before {before} refused or with holes; {} bad",
        count[0],
        count[1],
        count[2],
        bad.len()
    );
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    let [all, refused, holes] = count[2];
    assert!(
        all > 300 && (refused + holes) * 100 <= all,
        "{refused} refused, {holes} open of {all}"
    );
    #[cfg(feature = "replay-060")]
    assert!(before > 0);
}

/// What cannot be split right is said, and what can is not.
#[cfg(all(feature = "boolean", feature = "command"))]
#[test]
fn crossed_outlines_and_holes_are_said() {
    use crate::ops::{boolean_with_report, BooleanOp};
    let mut thin = 0;
    let plain = |p: [f64; 3]| p.map(|x| x as f32);
    let l: Out = vec![
        [2.8, 2.5],
        [1.2, 2.5],
        [1.2, 1.4],
        [1.2, 0.3],
        [2.8, 0.3],
        [2.8, 1.4],
        [4.4, 1.4],
        [4.4, 2.5],
    ];
    let a = prism(&l, [0.0, 1.0], &plain);
    assert_eq!(a.crossed_outlines(), None);
    // Two sides cross.
    let crossed = vec![[0.0, 0.0], [4.0, 0.0], [4.0, 3.0], [1.0, -1.0], [0.0, 3.0]];
    let w = prism(&crossed, [0.0, 1.0], &plain).crossed_outlines();
    assert!(
        w.as_ref().is_some_and(|w| w.starts_with("2 faces")),
        "{w:?}"
    );
    // As much of it faces up as down.
    let bow = [
        [0.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let bow = Mesh::from_polygons(&bow, &[[0u32, 1, 2, 3]]).unwrap();
    assert!(bow.crossed_outlines().is_some());
    // Good ones, long and thin, turned and tiny, with corners in line.
    let mut r = Rng(5);
    for width in [1e-2, 1e-3, 3e-4, 1e-4, 1e-5] {
        for round in 0..200 {
            let mut o: Out = vec![
                [0.0, 0.0],
                [r.range(0.1, 0.9), 0.0],
                [1.0, 0.0],
                [1.0, width],
                [0.0, width],
            ];
            if round % 2 == 0 {
                o.insert(4, [r.range(0.1, 0.9), width]);
            }
            let k = r.below(o.len());
            o.rotate_left(k);
            let (s, t) = (r.range(0.0, 6.0).sin_cos(), r.range(0.0, 6.0).sin_cos());
            let size = [10.0, 1.0, 1e-3][r.below(3)];
            let at = |p: &[f64; 2]| {
                let (x, y) = (p[0] * s.1 - p[1] * s.0, p[0] * s.0 + p[1] * s.1);
                [x, y * t.1, y * t.0].map(|c| (c * size) as f32)
            };
            let pos: Vec<[f32; 3]> = o.iter().map(at).collect();
            let m = Mesh::from_polygons(&pos, &[(0..o.len() as u32).collect::<Vec<_>>()]).unwrap();
            // (Rounding may really cross the thinnest.)
            if is_simple(&projected(&m)) {
                thin += 1;
                assert_eq!(m.crossed_outlines(), None, "{width} {round}: {pos:?}");
            }
        }
    }
    assert!(thin > 700, "{thin}");
    let cut = prism(
        &vec![[2.2, 0.9], [2.6, 0.9], [2.6, 1.3], [2.2, 1.3]],
        [0.8, 1.2],
        &plain,
    );
    let warnings = |a: &Mesh, b: &Mesh| {
        let r = boolean_with_report(a, b, BooleanOp::Difference, &Default::default());
        r.unwrap().warnings
    };
    assert_eq!(warnings(&a, &cut), Vec::<String>::new());
    // A corner halfway along a side leaves holes.
    let bar = vec![
        [-1.6, 1.55],
        [-1.6, 1.0],
        [-1.05, 1.0],
        [-0.5, 1.0],
        [-0.5, 1.55],
        [-1.05, 1.55],
    ];
    let bar = prism(&bar, [-0.85, -0.37], &plain);
    let bit = prism(
        &vec![
            [-1.436, 1.471],
            [-1.278, 1.471],
            [-1.278, 1.629],
            [-1.436, 1.629],
        ],
        [-0.449, -0.291],
        &plain,
    );
    let w = warnings(&bar, &bit);
    assert!(w.len() == 1 && w[0].contains("has holes"), "{w:?}");
}
