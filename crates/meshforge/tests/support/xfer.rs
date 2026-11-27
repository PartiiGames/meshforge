//! Shared helpers for the transfer tests: synthetic garment geometry, LBS,
//! generalised winding numbers (Jacobson et al. 2013) and the metrics of
//! design §6.2 (poke-through, seam differences, weight gradients).
#![allow(dead_code, clippy::needless_range_loop)]

use meshforge::weights::{quantize_u8_255, Influences4};
use meshforge::Point3;
use std::f32::consts::PI;

/// An indexed triangle list being built.
#[derive(Clone, Debug, Default)]
pub struct Soup {
    pub p: Vec<Point3>,
    pub i: Vec<u32>,
}

impl Soup {
    pub fn tri(&mut self, a: u32, b: u32, c: u32, flip: bool) {
        if flip {
            self.i.extend([a, c, b]);
        } else {
            self.i.extend([a, b, c]);
        }
    }
    pub fn append(&mut self, o: &Soup) -> u32 {
        let off = self.p.len() as u32;
        self.p.extend_from_slice(&o.p);
        self.i.extend(o.i.iter().map(|&x| x + off));
        off
    }
}

/// Grid of rings along a parametric surface: `f(u, v)` with u in [0, 1]
/// along the axis (`nu + 1` rings) and v in [0, 2π) around (`nv` segments).
/// With `split_seam`, the column at v = 2π duplicates v = 0 (UV seam
/// vertices at identical positions). Returns the index of ring r, column c.
pub fn surface(
    s: &mut Soup,
    nu: u32,
    nv: u32,
    split_seam: bool,
    flip: bool,
    f: impl Fn(f32, f32) -> Point3,
) -> impl Fn(u32, u32) -> u32 {
    let base = s.p.len() as u32;
    let ncol = if split_seam { nv + 1 } else { nv };
    for r in 0..=nu {
        for c in 0..ncol {
            let u = r as f32 / nu as f32;
            let v = 2.0 * PI * (c % nv) as f32 / nv as f32;
            s.p.push(f(u, v));
        }
    }
    let idx = move |r: u32, c: u32| base + r * ncol + if split_seam { c } else { c % nv };
    for r in 0..nu {
        for c in 0..nv {
            let (a, b) = (idx(r, c), idx(r, c + 1));
            let (d, e) = (idx(r + 1, c), idx(r + 1, c + 1));
            s.tri(a, b, e, flip);
            s.tri(a, e, d, flip);
        }
    }
    idx
}

/// Closes ring `r` of a [`surface`] with a fan to a new centre vertex.
pub fn cap(
    s: &mut Soup,
    idx: &impl Fn(u32, u32) -> u32,
    r: u32,
    nv: u32,
    centre: Point3,
    flip: bool,
) {
    let c0 = s.p.len() as u32;
    s.p.push(centre);
    for c in 0..nv {
        s.tri(c0, idx(r, c + 1), idx(r, c), flip);
    }
}

pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Row with two joints, normalised and ordered.
pub fn two(a: u16, b: u16, t: f32) -> Influences4 {
    let (wa, wb) = (1.0 - t, t);
    if wb > wa {
        ([b, a, 0, 0], [wb, wa, 0.0, 0.0])
    } else {
        ([a, b, 0, 0], [wa, wb, 0.0, 0.0])
    }
}

/// A rigid transform: rotation (row-major 3×3) about a pivot.
#[derive(Clone, Copy, Debug)]
pub struct Xf {
    pub r: [[f32; 3]; 3],
    pub t: [f32; 3],
}

impl Xf {
    pub const ID: Xf = Xf {
        r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        t: [0.0; 3],
    };
    /// Rotation by `deg` about `axis` (unit) through `pivot`.
    pub fn rot(axis: [f32; 3], deg: f32, pivot: Point3) -> Xf {
        let (s, c) = deg.to_radians().sin_cos();
        let [x, y, z] = axis;
        let r = [
            [
                c + x * x * (1.0 - c),
                x * y * (1.0 - c) - z * s,
                x * z * (1.0 - c) + y * s,
            ],
            [
                y * x * (1.0 - c) + z * s,
                c + y * y * (1.0 - c),
                y * z * (1.0 - c) - x * s,
            ],
            [
                z * x * (1.0 - c) - y * s,
                z * y * (1.0 - c) + x * s,
                c + z * z * (1.0 - c),
            ],
        ];
        let rp = Self::mul_r(&r, pivot);
        Xf {
            r,
            t: [pivot[0] - rp[0], pivot[1] - rp[1], pivot[2] - rp[2]],
        }
    }
    fn mul_r(r: &[[f32; 3]; 3], p: Point3) -> Point3 {
        [
            r[0][0] * p[0] + r[0][1] * p[1] + r[0][2] * p[2],
            r[1][0] * p[0] + r[1][1] * p[1] + r[1][2] * p[2],
            r[2][0] * p[0] + r[2][1] * p[1] + r[2][2] * p[2],
        ]
    }
    pub fn apply(&self, p: Point3) -> Point3 {
        let q = Self::mul_r(&self.r, p);
        [q[0] + self.t[0], q[1] + self.t[1], q[2] + self.t[2]]
    }
    /// From a column-major glTF 4×4 matrix.
    pub fn from_mat4(m: &[f32; 16]) -> Xf {
        Xf {
            r: [[m[0], m[4], m[8]], [m[1], m[5], m[9]], [m[2], m[6], m[10]]],
            t: [m[12], m[13], m[14]],
        }
    }
}

/// Linear blend skinning with u8-quantised weights (as shipped).
pub fn lbs(p: &[Point3], w: &[Influences4], xf: &[Xf]) -> Vec<Point3> {
    p.iter()
        .zip(w)
        .map(|(&p, (j, wf))| {
            let q = quantize_u8_255(wf);
            let mut o = [0f32; 3];
            for k in 0..4 {
                if q[k] == 0 {
                    continue;
                }
                let t = xf.get(j[k] as usize).copied().unwrap_or(Xf::ID).apply(p);
                let s = q[k] as f32 / 255.0;
                for c in 0..3 {
                    o[c] += s * t[c];
                }
            }
            o
        })
        .collect()
}

/// Generalised winding number of `q` with respect to the triangles `idx` of `p`.
pub fn winding(p: &[Point3], idx: &[u32], q: Point3) -> f64 {
    let mut total = 0f64;
    for t in idx.chunks_exact(3) {
        let a = p[t[0] as usize].map(|x| x as f64);
        let b = p[t[1] as usize].map(|x| x as f64);
        let c = p[t[2] as usize].map(|x| x as f64);
        let q = q.map(|x| x as f64);
        let a = [a[0] - q[0], a[1] - q[1], a[2] - q[2]];
        let b = [b[0] - q[0], b[1] - q[1], b[2] - q[2]];
        let c = [c[0] - q[0], c[1] - q[1], c[2] - q[2]];
        let la = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        let lb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
        let lc = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        let det = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0]);
        let dab = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let dbc = b[0] * c[0] + b[1] * c[1] + b[2] * c[2];
        let dca = c[0] * a[0] + c[1] * a[1] + c[2] * a[2];
        let den = la * lb * lc + dab * lc + dbc * la + dca * lb;
        total += 2.0 * det.atan2(den);
    }
    total / (4.0 * std::f64::consts::PI)
}

/// Garment vertices inside the (posed) body, by winding number > 0.5.
/// Only vertices flagged in `consider` are tested (None = all).
pub fn poke_through(
    body_p: &[Point3],
    body_i: &[u32],
    garment: &[Point3],
    consider: Option<&[bool]>,
) -> Vec<bool> {
    let mut out = vec![false; garment.len()];
    let bb_min = body_p.iter().fold([f32::MAX; 3], |m, p| {
        [m[0].min(p[0]), m[1].min(p[1]), m[2].min(p[2])]
    });
    let bb_max = body_p.iter().fold([f32::MIN; 3], |m, p| {
        [m[0].max(p[0]), m[1].max(p[1]), m[2].max(p[2])]
    });
    for (v, q) in garment.iter().enumerate() {
        if consider.is_some_and(|c| !c[v]) {
            continue;
        }
        if (0..3).any(|k| q[k] < bb_min[k] || q[k] > bb_max[k]) {
            continue;
        }
        out[v] = winding(body_p, body_i, *q) > 0.5;
    }
    out
}

/// Largest distance from a flagged (inside) vertex to the body surface.
pub fn max_depth(body_p: &[Point3], body_i: &[u32], garment: &[Point3], inside: &[bool]) -> f32 {
    let bvh = meshforge::weights::bvh::Bvh::from_indices(body_p, body_i);
    let mut d = 0f32;
    for (v, &q) in garment.iter().enumerate() {
        if inside[v] {
            if let Some(h) = bvh.closest_point(q, f32::INFINITY) {
                d = d.max(h.dist2.sqrt());
            }
        }
    }
    d
}

/// Largest difference between the rows of input vertices at bitwise-equal
/// positions (sum over joints of |Δw|).
pub fn seam_max_diff(p: &[Point3], w: &[Influences4]) -> f32 {
    use std::collections::HashMap;
    let mut by_pos: HashMap<[u32; 3], usize> = HashMap::new();
    let mut worst = 0f32;
    for (v, q) in p.iter().enumerate() {
        let key = q.map(f32::to_bits);
        if let Some(&o) = by_pos.get(&key) {
            worst = worst.max(row_l1(&w[v], &w[o]));
        } else {
            by_pos.insert(key, v);
        }
    }
    worst
}

/// L1 distance between two rows as joint→weight maps.
pub fn row_l1(a: &Influences4, b: &Influences4) -> f32 {
    let mut s = 0f32;
    for k in 0..4 {
        if a.1[k] > 0.0 {
            let o = (0..4)
                .find(|&m| b.0[m] == a.0[k] && b.1[m] > 0.0)
                .map_or(0.0, |m| b.1[m]);
            s += (a.1[k] - o).abs();
        }
    }
    for k in 0..4 {
        if b.1[k] > 0.0 && !(0..4).any(|m| a.0[m] == b.0[k] && a.1[m] > 0.0) {
            s += b.1[k];
        }
    }
    s
}

/// Over edges with both ends selected: (max, mean) of `|Δw|₁ / length`.
pub fn edge_gradient(
    p: &[Point3],
    idx: &[u32],
    w: &[Influences4],
    sel: &dyn Fn(usize) -> bool,
) -> (f32, f32) {
    let (mut mx, mut sum, mut cnt) = (0f32, 0f64, 0usize);
    for t in idx.chunks_exact(3) {
        for k in 0..3 {
            let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
            if !sel(a) || !sel(b) {
                continue;
            }
            let d = dist(p[a], p[b]);
            if d <= 0.0 {
                continue;
            }
            let g = row_l1(&w[a], &w[b]) / d;
            mx = mx.max(g);
            sum += g as f64;
            cnt += 1;
        }
    }
    (
        mx,
        if cnt > 0 {
            (sum / cnt as f64) as f32
        } else {
            0.0
        },
    )
}

/// Max over edges of posed length / rest length (tears stretch edges).
pub fn max_edge_stretch(rest: &[Point3], posed: &[Point3], idx: &[u32]) -> f32 {
    let mut mx = 0f32;
    for t in idx.chunks_exact(3) {
        for k in 0..3 {
            let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
            let d0 = dist(rest[a], rest[b]);
            if d0 > 1e-9 {
                mx = mx.max(dist(posed[a], posed[b]) / d0);
            }
        }
    }
    mx
}

pub fn dist(a: Point3, b: Point3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The current practice the transfer replaces: copy the nearest source vertex.
pub fn nearest_vertex_copy(
    src_p: &[Point3],
    src_w: &[Influences4],
    dst: &[Point3],
) -> Vec<Influences4> {
    dst.iter()
        .map(|&q| {
            let mut best = (f32::MAX, 0usize);
            for (i, &p) in src_p.iter().enumerate() {
                let d = (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2);
                if d < best.0 {
                    best = (d, i);
                }
            }
            src_w[best.1]
        })
        .collect()
}

/// Rows are finite, non-negative, descending and sum to 1.
pub fn assert_rows_valid(w: &[Influences4], label: &str) {
    for (v, (_, x)) in w.iter().enumerate() {
        let s: f32 = x.iter().sum();
        assert!(
            x.iter().all(|a| a.is_finite() && *a >= 0.0),
            "{label}: row {v} {x:?}"
        );
        assert!((s - 1.0).abs() < 1e-5, "{label}: row {v} sums to {s}");
        assert!(
            x.windows(2).all(|p| p[0] >= p[1]),
            "{label}: row {v} not descending"
        );
    }
}

impl Xf {
    /// `self ∘ o`: apply `o` first.
    pub fn then_after(&self, o: &Xf) -> Xf {
        let mut r = [[0f32; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                r[i][j] = (0..3).map(|k| self.r[i][k] * o.r[k][j]).sum();
            }
        }
        let t = self.apply(o.t);
        Xf { r, t }
    }
}

/// A skeleton as names, parents and bind positions (identity bind rotations).
#[derive(Clone, Debug, Default)]
pub struct Rig {
    pub names: Vec<String>,
    pub parent: Vec<Option<usize>>,
    pub pos: Vec<Point3>,
}

impl Rig {
    pub fn find(&self, n: &str) -> usize {
        self.names
            .iter()
            .position(|x| x == n || x.strip_prefix("mixamorig:") == Some(n))
            .unwrap_or_else(|| panic!("no joint {n}"))
    }
    /// World skinning transforms from local rotations `(joint, axis, deg)`
    /// about each joint's bind position (forward kinematics, parents first).
    pub fn pose(&self, rots: &[(usize, [f32; 3], f32)]) -> Vec<Xf> {
        let mut out: Vec<Xf> = vec![Xf::ID; self.names.len()];
        for j in 0..self.names.len() {
            let local = rots.iter().filter(|r| r.0 == j).fold(Xf::ID, |acc, r| {
                acc.then_after(&Xf::rot(r.1, r.2, self.pos[j]))
            });
            let parent = self.parent[j].map_or(Xf::ID, |p| out[p]);
            out[j] = parent.then_after(&local);
        }
        out
    }
}

pub fn normalize3(a: [f32; 3]) -> [f32; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l > 0.0 {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        [0.0; 3]
    }
}

pub fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Area-weighted vertex normals.
pub fn vertex_normals(p: &[Point3], idx: &[u32]) -> Vec<[f32; 3]> {
    let mut n = vec![[0f32; 3]; p.len()];
    for t in idx.chunks_exact(3) {
        let f = cross3(
            sub3(p[t[1] as usize], p[t[0] as usize]),
            sub3(p[t[2] as usize], p[t[0] as usize]),
        );
        for &v in t {
            for k in 0..3 {
                n[v as usize][k] += f[k];
            }
        }
    }
    n.into_iter().map(normalize3).collect()
}

/// Minimal OBJ reader: `v` and `f` (polygons fanned), 1-based or negative indices.
pub fn read_obj(text: &str) -> Soup {
    let mut s = Soup::default();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                let c: Vec<f32> = it.take(3).map(|x| x.parse().unwrap()).collect();
                s.p.push([c[0], c[1], c[2]]);
            }
            Some("f") => {
                let n = s.p.len() as i64;
                let ids: Vec<u32> = it
                    .map(|t| {
                        let i: i64 = t.split('/').next().unwrap().parse().unwrap();
                        (if i < 0 { n + i } else { i - 1 }) as u32
                    })
                    .collect();
                for k in 1..ids.len().saturating_sub(1) {
                    s.i.extend([ids[0], ids[k], ids[k + 1]]);
                }
            }
            _ => {}
        }
    }
    s
}

/// Splits vertices along a plane like a UV seam: triangles whose centroid is
/// on the positive side get duplicates (identical positions) of the vertices
/// they share with negative-side triangles.
pub fn split_seam(s: &mut Soup, normal: [f32; 3], d: f32) {
    let side = |t: &[u32], p: &[Point3]| {
        let c = [0, 1, 2]
            .map(|k| (p[t[0] as usize][k] + p[t[1] as usize][k] + p[t[2] as usize][k]) / 3.0);
        c[0] * normal[0] + c[1] * normal[1] + c[2] * normal[2] > d
    };
    let mut neg_used = vec![false; s.p.len()];
    for t in s.i.chunks_exact(3) {
        if !side(t, &s.p) {
            for &v in t {
                neg_used[v as usize] = true;
            }
        }
    }
    let mut dup = vec![u32::MAX; s.p.len()];
    for ti in 0..s.i.len() / 3 {
        if !side(&s.i[3 * ti..3 * ti + 3], &s.p) {
            continue;
        }
        for k in 0..3 {
            let v = s.i[3 * ti + k] as usize;
            if neg_used[v] {
                if dup[v] == u32::MAX {
                    dup[v] = s.p.len() as u32;
                    let q = s.p[v];
                    s.p.push(q);
                }
                s.i[3 * ti + k] = dup[v];
            }
        }
    }
}

/// Inside test by ray parity on a BVH (majority of three directions); fast
/// enough for whole bodies. Works for closed bodies; nested shells (eyes in
/// the head) only disturb points inside them.
pub fn inside_by_rays(bvh: &meshforge::weights::bvh::Bvh, q: Point3) -> bool {
    const DIRS: [[f32; 3]; 3] = [
        [0.5773, 0.5774, 0.5773],
        [-0.2673, 0.5345, -0.8018],
        [0.8165, -0.4082, -0.4083],
    ];
    let mut votes = 0;
    for d in DIRS {
        let mut t = 0f32;
        let mut hits = 0;
        while let Some(h) = bvh.intersect_closest(q, d, t, f32::INFINITY) {
            hits += 1;
            t = h.t + 1e-6;
            if hits > 1000 {
                break;
            }
        }
        votes += hits % 2;
    }
    votes >= 2
}

/// LBS with 4×4 skinning matrices and u8-quantised weights.
pub fn lbs_mats(p: &[Point3], w: &[Influences4], mats: &[meshforge::Mat4]) -> Vec<Point3> {
    p.iter()
        .zip(w)
        .map(|(&p, (j, wf))| {
            let q = quantize_u8_255(wf);
            let mut o = [0f32; 3];
            for k in 0..4 {
                if q[k] == 0 {
                    continue;
                }
                let t = mats
                    .get(j[k] as usize)
                    .map_or(p, |m| meshforge::math::mat4_transform_point(m, p));
                let s = q[k] as f32 / 255.0;
                for c in 0..3 {
                    o[c] += s * t[c];
                }
            }
            o
        })
        .collect()
}
