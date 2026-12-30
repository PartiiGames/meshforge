//! Seeded random search over the kernel's face triangulation: flat simple
//! outlines that people make (and awkward ones), judged with exact
//! orientation tests. A measuring tool, ignored by default:
//!
//! `cargo test --profile loop --test triangulate_search -- --ignored --nocapture`
//!
//! Judged in the plane projection the kernel clips in, on the f32
//! coordinates it reads. `m - 2` triangles with the outline as border, none
//! reversed, cover every point as often as the outline winds round it: once
//! inside a simple one. So "none reversed" is the whole test; the crossing
//! and area checks here only confirm that.

use meshforge::ops::{triangulate_faces, NgonMethod, QuadMethod};
use meshforge::Mesh;
use robust::{orient2d, Coord};
use std::collections::BTreeMap;
use std::time::Instant;

type P2 = [f32; 2];
type Tri = [u32; 3];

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

/// Twice the signed area of (a, b, c); its sign is exact.
fn orient(a: P2, b: P2, c: P2) -> f64 {
    let q = |p: P2| Coord {
        x: p[0] as f64,
        y: p[1] as f64,
    };
    orient2d(q(a), q(b), q(c))
}

fn on_segment(a: P2, b: P2, q: P2) -> bool {
    orient(a, b, q) == 0.0 && (0..2).all(|k| q[k] >= a[k].min(b[k]) && q[k] <= a[k].max(b[k]))
}

fn touch(a: P2, b: P2, c: P2, d: P2) -> bool {
    let (s, t) = (orient(a, b, c), orient(a, b, d));
    let (u, v) = (orient(c, d, a), orient(c, d, b));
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

// ----- the loops ------------------------------------------------------------

fn cross2(a: P2, b: P2, c: P2) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// A copy of today's loop (`Mesh::triangulate_face_body`), on the projection.
/// The search asserts that it gives what the kernel gives.
fn today(p: &[P2], ring: &mut Vec<u32>, out: &mut Vec<Tri>) {
    ring.clear();
    ring.extend(0..p.len() as u32);
    let at = |h: u32| p[h as usize];
    let m = ring.len();
    if (0..m).all(|i| cross2(at(ring[i]), at(ring[(i + 1) % m]), at(ring[(i + 2) % m])) >= 0.0) {
        out.extend((1..m - 1).map(|i| [ring[0], ring[i], ring[i + 1]]));
        return;
    }
    let (mut i, mut misses) = (0, 0);
    while ring.len() > 3 {
        let m = ring.len();
        let (ia, ib, ic) = ((i + m - 1) % m, i % m, (i + 1) % m);
        let (a, b, c) = (at(ring[ia]), at(ring[ib]), at(ring[ic]));
        let ear = cross2(a, b, c) > 0.0
            && !ring.iter().enumerate().any(|(k, &h)| {
                let q = at(h);
                !(k == ia || k == ib || k == ic || q == a || q == b || q == c)
                    && cross2(a, b, q) >= 0.0
                    && cross2(b, c, q) >= 0.0
                    && cross2(c, a, q) >= 0.0
            });
        if ear || misses >= m {
            out.push([ring[ia], ring[ib], ring[ic]]);
            ring.remove(ib);
            misses = 0;
            i = if ib == 0 { 0 } else { ib - 1 };
        } else {
            i = (i + 1) % m;
            misses += 1;
        }
    }
    out.push([ring[0], ring[1], ring[2]]);
}

fn none_reversed(p: &[P2], tris: &[Tri]) -> bool {
    tris.iter()
        .all(|t| orient(p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]) >= 0.0)
}

/// The same walk with exact signs. A corner at the place of an ear's end
/// blocks it if its outline enters the ear there (`cones`; only outlines that
/// touch themselves have such corners). False if it found no ear.
fn exact(p: &[P2], cones: bool, ring: &mut Vec<u32>, out: &mut Vec<Tri>) -> bool {
    ring.clear();
    ring.extend(0..p.len() as u32);
    let at = |h: u32| p[h as usize];
    let (mut i, mut misses) = (0, 0);
    while ring.len() > 3 {
        let m = ring.len();
        if misses >= m {
            return false;
        }
        let (ia, ib, ic) = ((i + m - 1) % m, i % m, (i + 1) % m);
        let (a, b, c) = (at(ring[ia]), at(ring[ib]), at(ring[ic]));
        let ear = orient(a, b, c) > 0.0
            && !ring.iter().enumerate().any(|(k, &h)| {
                if k == ia || k == ib || k == ic {
                    return false;
                }
                let q = at(h);
                let enters = |from: P2, to: P2| {
                    cones
                        && [ring[(k + 1) % m], ring[(k + m - 1) % m]]
                            .iter()
                            .any(|&n| orient(q, to, at(n)) > 0.0 && orient(from, q, at(n)) > 0.0)
                };
                if q == a {
                    return enters(c, b);
                }
                if q == b {
                    return enters(a, c);
                }
                if q == c {
                    return enters(b, a);
                }
                orient(a, b, q) >= 0.0 && orient(b, c, q) >= 0.0 && orient(c, a, q) >= 0.0
            });
        if ear {
            out.push([ring[ia], ring[ib], ring[ic]]);
            ring.remove(ib);
            misses = 0;
            i = if ib == 0 { 0 } else { ib - 1 };
        } else {
            i = (i + 1) % m;
            misses += 1;
        }
    }
    out.push([ring[0], ring[1], ring[2]]);
    none_reversed(p, &out[out.len() - 1..])
}

/// What is proposed: today's triangles unless one is reversed and the exact
/// walk finds some without.
fn proposed(p: &[P2], ring: &mut Vec<u32>, out: &mut Vec<Tri>) -> (bool, bool) {
    today(p, ring, out);
    if none_reversed(p, out) {
        return (false, true);
    }
    let mut other = Vec::with_capacity(out.len());
    let ok = exact(p, true, ring, &mut other);
    if ok {
        *out = other;
    }
    (true, ok)
}

// ----- judging --------------------------------------------------------------

/// Twice the reversed area over the outline's, and if anything is reversed.
fn judge(p: &[P2], tris: &[Tri], simple: bool) -> (bool, f64) {
    assert_eq!(tris.len(), p.len() - 2, "m - 2 triangles");
    let m = p.len() as u32;
    let area = |t: &Tri| {
        let [a, b, c] = t.map(|k| p[k as usize].map(f64::from));
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let reversed = !none_reversed(p, tris);
    let signed: f64 = tris.iter().map(area).sum();
    let abs: f64 = tris.iter().map(|t| area(t).abs()).sum();
    let face: f64 = (1..m - 1).map(|i| area(&[0, i, i + 1])).sum();
    assert!(
        (signed - face).abs() <= 1e-9 * abs.max(face.abs()),
        "signed areas {signed} {face}"
    );
    if simple && !reversed {
        assert!((abs - face).abs() <= 1e-9 * abs, "areas {abs} {face}");
        let at = |k: u32| p[k as usize];
        let mut d: Vec<(u32, u32)> = (0..m).map(|i| (i, (i + 1) % m)).collect();
        for t in tris {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if a < b && b != a + 1 && !(a == 0 && b == m - 1) {
                    d.push((a, b));
                }
            }
        }
        for i in 0..d.len() {
            for j in i + 1..d.len() {
                let ((a, b), (c, e)) = (d[i], d[j]);
                if a == c || a == e || b == c || b == e {
                    continue;
                }
                let (s, t) = (orient(at(a), at(b), at(c)), orient(at(a), at(b), at(e)));
                let (u, v) = (orient(at(c), at(e), at(a)), orient(at(c), at(e), at(b)));
                assert!(
                    s == 0.0
                        || t == 0.0
                        || u == 0.0
                        || v == 0.0
                        || (s > 0.0) == (t > 0.0)
                        || (u > 0.0) == (v > 0.0),
                    "diagonals cross"
                );
            }
        }
    }
    (reversed, (abs - signed.abs()) / face.abs().max(1e-300))
}

/// The projection the kernel clips face 0 in.
fn projected(m: &Mesh) -> Vec<P2> {
    let f = m.faces().next().unwrap();
    let n = m.face_newell(f);
    let ax = if n[0].abs() >= n[1].abs() && n[0].abs() >= n[2].abs() {
        0
    } else if n[1].abs() >= n[2].abs() {
        1
    } else {
        2
    };
    let sign = if n[ax] < 0.0 { -1.0 } else { 1.0 };
    m.face_vertices(f)
        .map(|v| {
            let q = m.position(v);
            [q[(ax + 1) % 3], q[(ax + 2) % 3] * sign]
        })
        .collect()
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
        if orient(f(&t)[0], f(&t)[1], f(&t)[2]) > 0.0 {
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

fn place(r: &mut Rng, o: &Out, how: usize) -> Vec<[f32; 3]> {
    let size = o
        .iter()
        .flatten()
        .fold(0.0f64, |m, x| m.max(x.abs()))
        .max(1e-9);
    let s = if how == 0 {
        1.0
    } else {
        [0.1, 0.55, 1.6, 1.0 / 3.0, r.range(0.01, 50.0)][r.below(5)]
    };
    if how < 2 {
        // On one of the three planes, moved by a typed offset when scaled.
        let ax = r.below(3);
        let off = if how == 0 {
            [0.0; 3]
        } else {
            [0; 3].map(|_| r.int(-20, 20) as f64 * 0.1)
        };
        return o
            .iter()
            .map(|q| {
                let v = [q[0] * s, q[1] * s, 0.0];
                [0, 1, 2].map(|k| (v[(k + ax) % 3] + off[k]) as f32)
            })
            .collect();
    }
    // A random turn (unit quaternion) and move.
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
    let off = [0; 3].map(|_| r.range(-far, far));
    let [w, x, y, z] = q;
    o.iter()
        .map(|p| {
            let up = if how == 5 {
                r.range(-0.03, 0.03) * size * s
            } else {
                0.0
            };
            let v = [p[0] * s, p[1] * s, up];
            let m = [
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
            ];
            [0, 1, 2].map(|k| (m[k][0] * v[0] + m[k][1] * v[1] + m[k][2] * v[2] + off[k]) as f32)
        })
        .collect()
}

#[derive(Default, Clone)]
struct Row {
    faces: u64,
    touching: u64,
    bad: u64,
    seen: u64,
    clip: u64,
    clip_seen: u64,
    beauty_only: u64,
    after: u64,
    exact_stuck: u64,
    exact_plain_stuck: u64,
    exact_differs: u64,
    zero: u64,
    worst: f64,
    fan_bad: u64,
}

#[test]
#[ignore = "a measurement"]
fn search() {
    let rounds: u64 = std::env::var("ROUNDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2000);
    let slits = KINDS.len() - 1;
    let mut rows = vec![Row::default(); KINDS.len() * PLACES.len()];
    let mut small: BTreeMap<usize, (usize, String)> = BTreeMap::new();
    let (mut ring, mut a, mut b, mut c) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for round in 0..rounds {
        for kind in 0..KINDS.len() {
            let mut r = Rng(round.wrapping_mul(1_000_003) ^ ((kind as u64) << 56));
            let mut o = outline(&mut r, kind);
            if o.len() < 5 {
                continue;
            }
            let k = r.below(o.len());
            o.rotate_left(k);
            for how in 0..PLACES.len() {
                let pos = place(&mut r, &o, how);
                let face: Vec<u32> = (0..pos.len() as u32).collect();
                let Ok(mesh) = Mesh::from_polygons(&pos, &[face]) else {
                    continue;
                };
                if mesh.num_faces() != 1
                    || mesh.face_vertices(mesh.faces().next().unwrap()).count() != pos.len()
                {
                    continue;
                }
                let p = projected(&mesh);
                let row = &mut rows[kind * PLACES.len() + how];
                let simple = is_simple(&p);
                if !simple && kind != slits {
                    row.touching += 1;
                    continue;
                }
                row.faces += 1;
                let tris: Vec<Tri> = mesh.to_triangles();
                a.clear();
                today(&p, &mut ring, &mut a);
                // The face may start at another corner than the list did.
                let first: Vec<u32> = mesh
                    .face_vertices(mesh.faces().next().unwrap())
                    .map(|v| v.raw())
                    .collect();
                let named: Vec<Tri> = a.iter().map(|t| t.map(|i| first[i as usize])).collect();
                assert_eq!(named, tris, "the copy is not the kernel's loop: {pos:?}");
                let (bad, area) = judge(&p, &a, simple);
                row.zero += a
                    .iter()
                    .any(|t| orient(p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]) == 0.0)
                    as u64;
                if bad {
                    row.bad += 1;
                    row.seen += (area > 1e-6) as u64;
                    row.worst = row.worst.max(area);
                    row.fan_bad += a.iter().all(|t| t[0] == 0) as u64;
                    if area > 1e-6 && small.get(&kind).is_none_or(|s| s.0 > pos.len()) {
                        small.insert(
                            kind,
                            (
                                pos.len(),
                                format!("{} area {area:.3e} {pos:?} -> {a:?}", PLACES[how]),
                            ),
                        );
                    }
                }
                // The exact walk alone: where would it change good results?
                c.clear();
                let ok = exact(&p, true, &mut ring, &mut c);
                row.exact_stuck += !ok as u64;
                if ok {
                    judge(&p, &c, simple);
                    row.exact_differs += (!bad && c != a) as u64;
                }
                c.clear();
                row.exact_plain_stuck += !exact(&p, false, &mut ring, &mut c) as u64;
                b.clear();
                let (redone, ok) = proposed(&p, &mut ring, &mut b);
                assert!(redone || a == b);
                assert_eq!(redone, bad);
                row.after += !ok as u64;
                // The `triangulate` command's own code.
                let mut bads = [(false, 0.0); 2];
                for (i, ngon) in [NgonMethod::Clip, NgonMethod::Beauty]
                    .into_iter()
                    .enumerate()
                {
                    let mut m = mesh.clone();
                    triangulate_faces(&mut m, None, QuadMethod::Beauty, ngon);
                    // (Vertices keep their order; the projection is of the face's.)
                    let mut at = vec![[0.0; 2]; pos.len()];
                    for (k, &v) in first.iter().enumerate() {
                        at[v as usize] = p[k];
                    }
                    let t = m.to_triangles();
                    if t.len() == pos.len() - 2 {
                        bads[i] = judge_soup(&at, &t);
                    } else {
                        bads[i] = (true, 1.0);
                    }
                }
                row.clip += bads[0].0 as u64;
                row.clip_seen += (bads[0].1 > 1e-6) as u64;
                row.beauty_only += (bads[1].0 && !bads[0].0) as u64;
            }
        }
    }
    println!("SEARCH rounds {rounds}");
    println!("kind | place | faces | skipped (touching once rounded) | reversed | of these > 1e-6 of the face | worst area | in the fan path | zero-area tri | proposed still reversed | exact walk stuck | without cones | exact differs where today is fine | command clip reversed | > 1e-6 | reversed only after beauty");
    for (k, r) in rows.iter().enumerate() {
        println!(
            "ROW {} | {} | {} | {} | {} | {} | {:.2e} | {} | {} | {} | {} | {} | {} | {} | {} | {}",
            KINDS[k / PLACES.len()],
            PLACES[k % PLACES.len()],
            r.faces,
            r.touching,
            r.bad,
            r.seen,
            r.worst,
            r.fan_bad,
            r.zero,
            r.after,
            r.exact_stuck,
            r.exact_plain_stuck,
            r.exact_differs,
            r.clip,
            r.clip_seen,
            r.beauty_only
        );
    }
    for (k, (n, s)) in &small {
        println!("SMALL {} {n} corners: {s}", KINDS[*k]);
    }
}

fn judge_soup(p: &[P2], tris: &[Tri]) -> (bool, f64) {
    let area = |t: &Tri| {
        let [a, b, c] = t.map(|k| p[k as usize].map(f64::from));
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let (s, a) = tris
        .iter()
        .map(area)
        .fold((0.0, 0.0), |(s, a), x| (s + x, a + x.abs()));
    (!none_reversed(p, tris), (a - s.abs()) / s.abs().max(1e-300))
}

/// The ticket's L (a merged 2 x 2 grid with one cell missing), from every
/// first corner.
#[test]
#[ignore = "shows today's fault"]
fn ticket() {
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
    let mut bad = 0;
    for k in 0..8 {
        let mut q = l;
        q.rotate_left(k);
        let pos: Vec<[f32; 3]> = q.iter().map(|p| [p[0], p[1], 0.0]).collect();
        let m = Mesh::from_polygons(&pos, &[(0..8).collect::<Vec<u32>>()]).unwrap();
        let t = m.to_triangles();
        let (rev, area) = judge_soup(&q, &t);
        bad += rev as u32;
        println!("TICKET first corner {k}: reversed {rev}, area {area:.3} of the face, {t:?}");
    }
    println!("TICKET {bad} of 8 first corners reversed");
}

/// Today's loop alone, with the check behind it, and all exact (ns per face).
#[test]
#[ignore = "a measurement"]
fn timing() {
    let mut sets: Vec<(String, Vec<Vec<P2>>)> = Vec::new();
    let flat = |o: &Out| {
        o.iter()
            .map(|q| [q[0] as f32 * 0.55 + 0.1, q[1] as f32 * 0.55 + 0.3])
            .collect::<Vec<P2>>()
    };
    for n in [5usize, 8, 32, 256] {
        let o: Out = (0..n)
            .map(|i| (std::f64::consts::TAU * i as f64 / n as f64).sin_cos())
            .map(|(s, c)| [c, s])
            .collect();
        sets.push((format!("disc {n}"), vec![flat(&o); 64]));
    }
    for kind in [0, 3, 5, 8, 9, 11] {
        let mut r = Rng(kind as u64);
        sets.push((
            KINDS[kind].into(),
            (0..256).map(|_| flat(&outline(&mut r, kind))).collect(),
        ));
    }
    let mut r = Rng(7);
    let big: Out = (0..1000)
        .map(|i| (i, r.range(0.7, 1.0)))
        .map(|(i, d)| {
            let (s, c) = (std::f64::consts::TAU * i as f64 / 1000.0).sin_cos();
            [c * d, s * d]
        })
        .collect();
    sets.push(("star 1000".into(), vec![flat(&big)]));
    for (name, set) in &sets {
        let corners: usize = set.iter().map(Vec::len).sum();
        let reps = (4_000_000 / corners).max(20) / if corners == 1000 { 100 } else { 1 };
        let mut best = [f64::MAX; 3];
        let (mut ring, mut out) = (Vec::new(), Vec::new());
        for _ in 0..7 {
            for (which, b) in best.iter_mut().enumerate() {
                let t = Instant::now();
                for _ in 0..reps {
                    for p in set {
                        out.clear();
                        match which {
                            0 => today(p, &mut ring, &mut out),
                            1 => {
                                proposed(p, &mut ring, &mut out);
                            }
                            _ => {
                                exact(p, true, &mut ring, &mut out);
                            }
                        }
                        std::hint::black_box(&out);
                    }
                }
                *b = b.min(t.elapsed().as_secs_f64() * 1e9 / (reps * set.len()) as f64);
            }
        }
        println!("TIME {name}: {:.1} corners, today {:.0} ns, with the check {:.0} ns ({:+.1}%), all exact {:.0} ns",
            corners as f64 / set.len() as f64, best[0], best[1], 100.0 * (best[1] / best[0] - 1.0), best[2]);
    }
}

/// What commands make of a closed prism over the ticket's L (volume 5.28,
/// area 21.36), from each first corner.
#[cfg(feature = "command")]
#[test]
#[ignore = "shows today's fault"]
fn commands() {
    use meshforge::command::Session;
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
    let base64 = |s: &str| {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut o = String::new();
        for c in s.as_bytes().chunks(3) {
            let v = (0..3).fold(0u32, |v, k| v << 8 | *c.get(k).unwrap_or(&0) as u32);
            for k in 0..4 {
                o.push(if k <= c.len() {
                    A[(v >> (18 - 6 * k) & 63) as usize] as char
                } else {
                    '='
                });
            }
        }
        o
    };
    // A cutter: centre and size, and the commands to try.
    let cut = |x: f32, y: f32, s: f32, mode: &str| {
        vec![
            format!(
                r#"{{"op":"create_primitive","kind":"cube","name":"c","size":{s},"center":[{x},{y},1]}}"#
            ),
            format!(r#"{{"op":"boolean","object":"p","with":"c","mode":"{mode}"}}"#),
        ]
    };
    let tests: Vec<(&str, Vec<String>)> = vec![
        ("nothing", vec![]),
        ("cut inside (5.248)", cut(2.4, 1.1, 0.4, "difference")),
        (
            "cut beside, over the reversed triangle (5.28)",
            cut(3.4, 1.25, 0.2, "difference"),
        ),
        (
            "join beside, over the reversed triangle (5.288)",
            cut(3.4, 1.25, 0.2, "union"),
        ),
        (
            "cut across the inner corner",
            cut(2.8, 1.4, 0.4, "difference"),
        ),
        (
            "triangulate clip",
            vec![r#"{"op":"triangulate","object":"p","ngon_method":"clip"}"#.into()],
        ),
        (
            "triangulate beauty",
            vec![r#"{"op":"triangulate","object":"p"}"#.into()],
        ),
        (
            "decimate",
            vec![r#"{"op":"decimate","object":"p","ratio":0.6}"#.into()],
        ),
        (
            "uv_unwrap",
            vec![r#"{"op":"uv_unwrap","object":"p"}"#.into()],
        ),
    ];
    for (name, cmds) in &tests {
        for k in 0..8u32 {
            let mut t = String::new();
            for z in [0, 1] {
                for q in &l {
                    t += &format!("v {} {} {z}\n", q[0], q[1]);
                }
            }
            let ring = (0..8).map(|i| (i + k) % 8).collect::<Vec<_>>();
            let list = |v: Vec<u32>| {
                v.iter()
                    .map(|i| (i + 1).to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            t += &format!(
                "f {}\nf {}\n",
                list(ring.iter().map(|i| i + 8).collect()),
                list(ring.iter().rev().copied().collect())
            );
            for i in 0..8 {
                t += &format!("f {}\n", list(vec![i, (i + 1) % 8, (i + 1) % 8 + 8, i + 8]));
            }
            let mut s = Session::new();
            let mut last = s.apply_json(&format!(
                r#"{{"op":"import_obj","name":"p","data":"{}"}}"#,
                base64(&t)
            ));
            for c in cmds {
                last = s.apply_json(c);
            }
            let q = s.apply_json(
                r#"{"op":"query","object":"p","include":["counts","volume","validate"]}"#,
            );
            let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
            println!(
                "CMD {name} | first {k} | {} | {}",
                cut(&q, 420),
                if cmds.is_empty() {
                    String::new()
                } else {
                    cut(&last, 700)
                }
            );
        }
    }
}
