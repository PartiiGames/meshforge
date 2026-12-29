//! Geometry behind `place`, `align` and `check_contacts`: exact first
//! contact of a translated mesh ([`sweep`]), exact minimum distance between
//! two triangle meshes ([`closest`]), surface crossing ([`crossing`]),
//! containment ([`inside`]) and the top surface under a point
//! ([`Geo::drop_onto`]). Everything runs on the W3 BVH
//! (`crate::weights::bvh`): its box broad phase and its `f64`
//! closest-point query. Ray and segment tests are `f64` with a relative
//! tolerance for parallel cases, because the contacts agents care about are
//! exactly the degenerate ones (a lid as wide as its box slides along the
//! box's side planes). Only IEEE `+ - * / sqrt` are used, so native and
//! wasm32 agree bit for bit.

use crate::math::{Aabb, Point3, Vec3};
use crate::weights::bvh::Bvh;
use crate::Mesh;

/// Triangulated copies of one or more meshes with a BVH.
pub(crate) struct Geo {
    pub pos: Vec<Point3>,
    pub tris: Vec<[u32; 3]>,
    /// Vertices used by a triangle.
    pub verts: Vec<u32>,
    /// Unique triangle edges (face diagonals included).
    edges: Vec<[u32; 2]>,
    bvh: Bvh,
    /// Bounding box of the used vertices.
    pub bbox: Aabb,
    /// No boundary edges (a solid: containment tests apply).
    pub closed: bool,
}

impl Geo {
    /// `None` without faces.
    pub fn new(m: &Mesh) -> Option<Geo> {
        Self::from_meshes(&[m])
    }

    /// Several meshes as one surface. `None` if none has faces.
    pub fn from_meshes(ms: &[&Mesh]) -> Option<Geo> {
        let mut pos = Vec::new();
        let mut tris = Vec::new();
        let mut closed = true;
        for m in ms {
            let base = pos.len() as u32;
            pos.extend_from_slice(m.positions());
            let t = m.to_triangles();
            if !t.is_empty() {
                closed &= m.boundary_loops().is_empty();
            }
            tris.extend(t.into_iter().map(|t| t.map(|i| i + base)));
        }
        Self::from_parts(pos, tris, closed)
    }

    /// A surface from its triangles; `closed`: no boundary edges.
    pub fn from_parts(pos: Vec<Point3>, tris: Vec<[u32; 3]>, closed: bool) -> Option<Geo> {
        if tris.is_empty() {
            return None;
        }
        let mut verts: Vec<u32> = tris.iter().flatten().copied().collect();
        verts.sort_unstable();
        verts.dedup();
        let mut edges: Vec<[u32; 2]> = tris
            .iter()
            .flat_map(|t| [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]])
            .map(|[a, b]| if a < b { [a, b] } else { [b, a] })
            .collect();
        edges.sort_unstable();
        edges.dedup();
        let bbox = Aabb::from_points(verts.iter().map(|&v| pos[v as usize]))?;
        let bvh = Bvh::new(&pos, &tris);
        Some(Geo {
            closed,
            pos,
            tris,
            verts,
            edges,
            bvh,
            bbox,
        })
    }

    /// A copy with every position mapped by `f` (a rigid move).
    pub fn map(&self, f: impl Fn(V) -> V) -> Geo {
        let pos = self.pos.iter().map(|&p| f3(f(d3(p)))).collect();
        Self::from_parts(pos, self.tris.clone(), self.closed).expect("has triangles")
    }

    pub fn p(&self, v: u32) -> V {
        d3(self.pos[v as usize])
    }

    /// Corners of every triangle.
    pub fn triangles(&self) -> impl Iterator<Item = [V; 3]> + '_ {
        (0..self.tris.len() as u32).map(|t| self.tri(t))
    }

    /// Every used vertex.
    pub fn points(&self) -> impl Iterator<Item = V> + '_ {
        self.verts.iter().map(|&v| self.p(v))
    }

    fn tri(&self, t: u32) -> [V; 3] {
        self.tris[t as usize].map(|v| self.p(v))
    }

    /// Unit normal of triangle `t` (zero for a degenerate one).
    pub fn tri_normal(&self, t: u32) -> V {
        let [a, b, c] = self.tri(t);
        let n = cross(sub(b, a), sub(c, a));
        let l = len(n);
        if l > 0.0 {
            mul(n, 1.0 / l)
        } else {
            [0.0; 3]
        }
    }

    /// Bounding-box diagonal.
    pub fn diag(&self) -> f64 {
        len(sub(d3(self.bbox.max), d3(self.bbox.min)))
    }

    /// The first surface point on the ray `o + t d` (`t > 0`, `t < t_max`):
    /// `t` and the triangle.
    pub fn first_hit(&self, o: V, d: V, t_max: f64) -> Option<(f64, u32)> {
        let (lo, hi) = box_of(&[o, add(o, mul(d, t_max))], 0.0);
        let mut best: Option<(f64, u32)> = None;
        let mut lim = t_max;
        self.bvh.for_each_box_overlap(lo, hi, |t| {
            if let Some(tt) = ray_tri(o, d, &self.tri(t), 0.0, lim) {
                if best.is_none_or(|(bt, bi)| tt < bt || (tt == bt && t < bi)) {
                    best = Some((tt, t));
                    lim = tt;
                }
            }
        });
        best
    }

    /// Triangles whose boxes overlap `[lo, hi]`, sorted.
    pub fn tris_in_box(&self, lo: V, hi: V) -> Vec<u32> {
        let (lo, hi) = box_of(&[lo, hi], 0.0);
        let mut out = Vec::new();
        self.bvh.for_each_box_overlap(lo, hi, |t| out.push(t));
        out.sort_unstable();
        out
    }
}

/// A point in `f64`.
pub(crate) type V = [f64; 3];

pub(crate) fn d3(p: Point3) -> V {
    [p[0] as f64, p[1] as f64, p[2] as f64]
}
pub(crate) fn f3(p: V) -> Point3 {
    [p[0] as f32, p[1] as f32, p[2] as f32]
}
pub(crate) fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub(crate) fn mul(a: V, s: f64) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub(crate) fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub(crate) fn len(a: V) -> f64 {
    dot(a, a).sqrt()
}

/// The box around points (for the BVH broad phase), grown by `r` and by a
/// hair, so rounding to `f32` never drops a triangle that just touches.
fn box_of(pts: &[V], r: f64) -> (Point3, Point3) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in pts {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let pad = |x: f64| r + x.abs() * 1e-6 + 1e-9;
    (
        f3([lo[0] - pad(lo[0]), lo[1] - pad(lo[1]), lo[2] - pad(lo[2])]),
        f3([hi[0] + pad(hi[0]), hi[1] + pad(hi[1]), hi[2] + pad(hi[2])]),
    )
}

/// Distance from `p` to the box (0 inside).
fn box_dist(p: V, b: &Aabb) -> f64 {
    let mut s = 0.0;
    for k in 0..3 {
        let lo = b.min[k] as f64;
        let hi = b.max[k] as f64;
        let e = if p[k] < lo {
            lo - p[k]
        } else if p[k] > hi {
            p[k] - hi
        } else {
            0.0
        };
        s += e * e;
    }
    s.sqrt()
}

/// Whether two boxes overlap once grown by `r`.
pub(crate) fn boxes_near(a: &Aabb, b: &Aabb, r: f32) -> bool {
    (0..3).all(|k| a.min[k] <= b.max[k] + r && b.min[k] <= a.max[k] + r)
}

/// Ray `o + t d` against a triangle: `t` with `t_min < t < t_max`. Rays
/// parallel to the triangle's plane (relative to the sizes involved) miss:
/// those contacts are found by the edge and vertex tests instead.
fn ray_tri(o: V, d: V, v: &[V; 3], t_min: f64, t_max: f64) -> Option<f64> {
    let e1 = sub(v[1], v[0]);
    let e2 = sub(v[2], v[0]);
    let pv = cross(d, e2);
    let det = dot(e1, pv);
    let scale = len(d) * len(e1) * len(e2);
    if det.abs() <= 1e-9 * scale || !det.is_finite() {
        return None;
    }
    let inv = 1.0 / det;
    let tv = sub(o, v[0]);
    const TOL: f64 = 1e-9;
    let u = dot(tv, pv) * inv;
    if !(-TOL..=1.0 + TOL).contains(&u) {
        return None;
    }
    let qv = cross(tv, e1);
    let w = dot(d, qv) * inv;
    if w < -TOL || u + w > 1.0 + TOL {
        return None;
    }
    let t = dot(e2, qv) * inv;
    (t > t_min && t < t_max).then_some(t)
}

/// Segment `p..q` moving along `d` first meets segment `r..s` at `t`
/// (`p + u(q-p) + t d = r + v(s-r)`, `u, v` in `[0,1]`). Parallel cases
/// return `None` (the vertex tests cover them).
fn edge_sweep(p: V, q: V, r: V, s: V, d: V) -> Option<(f64, V)> {
    let a = sub(q, p);
    let b = mul(sub(s, r), -1.0);
    let rhs = sub(r, p);
    let det = dot(a, cross(b, d));
    let scale = len(a) * len(b) * len(d);
    if det.abs() <= 1e-9 * scale || !det.is_finite() {
        return None;
    }
    let u = dot(rhs, cross(b, d)) / det;
    let v = dot(a, cross(rhs, d)) / det;
    let t = dot(a, cross(b, rhs)) / det;
    const TOL: f64 = 1e-9;
    if (-TOL..=1.0 + TOL).contains(&u) && (-TOL..=1.0 + TOL).contains(&v) {
        Some((t, add(r, mul(sub(s, r), v))))
    } else {
        None
    }
}

/// Closest points of segments `p..q` and `r..s`.
fn seg_seg(p: V, q: V, r: V, s: V) -> (V, V) {
    let d1 = sub(q, p);
    let d2 = sub(s, r);
    let w = sub(p, r);
    let a = dot(d1, d1);
    let e = dot(d2, d2);
    let f = dot(d2, w);
    let (mut sc, mut tc);
    if a <= 1e-300 && e <= 1e-300 {
        return (p, r);
    }
    if a <= 1e-300 {
        sc = 0.0;
        tc = (f / e).clamp(0.0, 1.0);
    } else {
        let c = dot(d1, w);
        if e <= 1e-300 {
            tc = 0.0;
            sc = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = dot(d1, d2);
            let den = a * e - b * b;
            sc = if den > 1e-12 * a * e {
                ((b * f - c * e) / den).clamp(0.0, 1.0)
            } else {
                0.0
            };
            tc = (b * sc + f) / e;
            if tc < 0.0 {
                tc = 0.0;
                sc = (-c / a).clamp(0.0, 1.0);
            } else if tc > 1.0 {
                tc = 1.0;
                sc = ((b - c) / a).clamp(0.0, 1.0);
            }
        }
    }
    (add(p, mul(d1, sc)), add(r, mul(d2, tc)))
}

/// How far `a`, translated by `off`, can move along unit `d` before it
/// touches `b`: the smallest `t` in `(0, t_max)` and the contact point, or
/// `None` if it never does. Exact for triangle meshes: first contact is
/// vertex-face (either way) or edge-edge.
pub(crate) fn sweep(a: &Geo, off: V, b: &Geo, d: V, t_max: f64) -> Option<(f64, V)> {
    let nd = mul(d, -1.0);
    let mut best = t_max;
    let mut hit: Option<V> = None;
    let mut tris = Vec::new();
    let ray = |o: V, dir: V, g: &Geo, best: &mut f64, tris: &mut Vec<u32>| -> Option<f64> {
        let (lo, hi) = box_of(&[o, add(o, mul(dir, *best))], 0.0);
        tris.clear();
        g.bvh.for_each_box_overlap(lo, hi, |t| tris.push(t));
        tris.sort_unstable();
        let mut found = None;
        for &t in tris.iter() {
            if let Some(tt) = ray_tri(o, dir, &g.tri(t), 0.0, *best) {
                *best = tt;
                found = Some(tt);
            }
        }
        found
    };
    for &v in &a.verts {
        let o = add(a.p(v), off);
        if let Some(t) = ray(o, d, b, &mut best, &mut tris) {
            hit = Some(add(o, mul(d, t)));
        }
    }
    for &v in &b.verts {
        // B's vertex moving along -d against A (A at its offset).
        let o = b.p(v);
        if ray(sub(o, off), nd, a, &mut best, &mut tris).is_some() {
            hit = Some(o);
        }
    }
    for e in &a.edges {
        let p = add(a.p(e[0]), off);
        let q = add(a.p(e[1]), off);
        let (lo, hi) = box_of(&[p, q, add(p, mul(d, best)), add(q, mul(d, best))], 0.0);
        tris.clear();
        b.bvh.for_each_box_overlap(lo, hi, |t| tris.push(t));
        tris.sort_unstable();
        for &t in &tris {
            let tv = b.tris[t as usize];
            for (i, j) in [(0, 1), (1, 2), (2, 0)] {
                if let Some((tt, x)) = edge_sweep(p, q, b.p(tv[i]), b.p(tv[j]), d) {
                    if tt > 0.0 && tt < best {
                        best = tt;
                        hit = Some(x);
                    }
                }
            }
        }
    }
    hit.map(|x| (best, x))
}

/// Minimum distance between the surfaces of `a` and `b`, with the closest
/// points (on `a`, on `b`). Exact: vertex-surface both ways plus edge-edge.
/// Surfaces that cross can report a distance above 0 (an edge through a
/// face): check [`crossing`] for that. Parts farther than `cap` from the
/// other mesh's box are skipped, so the result is exact up to `cap` and
/// `> cap` (not exact) beyond it.
pub(crate) fn closest(a: &Geo, b: &Geo, cap: f64) -> (f64, V, V) {
    let mut acc = Closest {
        best: cap.max(0.0),
        found: false,
        pa: a.p(a.verts[0]),
        pb: b.p(b.verts[0]),
    };
    acc.vertices(a, b, false);
    acc.vertices(b, a, true);
    let Closest {
        mut best,
        mut found,
        mut pa,
        mut pb,
    } = acc;
    let mut tris = Vec::new();
    for e in &a.edges {
        let p = a.p(e[0]);
        let q = a.p(e[1]);
        let (lo, hi) = box_of(&[p, q], best);
        if !boxes_near(&Aabb { min: lo, max: hi }, &b.bbox, 0.0) {
            continue;
        }
        tris.clear();
        b.bvh.for_each_box_overlap(lo, hi, |t| tris.push(t));
        tris.sort_unstable();
        for &t in &tris {
            let tv = b.tris[t as usize];
            for (i, j) in [(0, 1), (1, 2), (2, 0)] {
                let (x, y) = seg_seg(p, q, b.p(tv[i]), b.p(tv[j]));
                let dd = len(sub(x, y));
                if dd < best {
                    best = dd;
                    found = true;
                    (pa, pb) = (x, y);
                }
            }
        }
    }
    if !found {
        return (f64::INFINITY, pa, pb);
    }
    (best, pa, pb)
}

/// Running minimum of [`closest`].
struct Closest {
    best: f64,
    found: bool,
    pa: V,
    pb: V,
}

impl Closest {
    /// Vertices of `x` against the surface of `y` (`swap`: `x` is `b`).
    fn vertices(&mut self, x: &Geo, y: &Geo, swap: bool) {
        for &v in &x.verts {
            let p = x.p(v);
            if box_dist(p, &y.bbox) > self.best {
                continue;
            }
            let lim = if self.found {
                let r = self.best as f32;
                r * r * 1.0001 + f32::MIN_POSITIVE
            } else {
                f32::INFINITY
            };
            if let Some(h) = y.bvh.closest_point_f64(x.pos[v as usize], lim) {
                let q = d3(h.point);
                let dd = len(sub(p, q));
                if dd < self.best || (!self.found && dd <= self.best) {
                    self.best = dd;
                    self.found = true;
                    (self.pa, self.pb) = if swap { (q, p) } else { (p, q) };
                }
            }
        }
    }
}

/// A point where an edge of one mesh passes through a face of the other
/// (the surfaces cross), ignoring crossings within `eps` of the edge's
/// ends: a part sunk less than `eps` into another only touches it.
pub(crate) fn crossing(a: &Geo, b: &Geo, eps: f64) -> Option<V> {
    let one = |x: &Geo, y: &Geo| -> Option<V> {
        let mut tris = Vec::new();
        for e in &x.edges {
            let p = x.p(e[0]);
            let q = x.p(e[1]);
            let l = len(sub(q, p));
            if l <= 2.0 * eps {
                continue;
            }
            let tm = eps / l;
            let (lo, hi) = box_of(&[p, q], 0.0);
            if !boxes_near(&Aabb { min: lo, max: hi }, &y.bbox, 0.0) {
                continue;
            }
            tris.clear();
            y.bvh.for_each_box_overlap(lo, hi, |t| tris.push(t));
            tris.sort_unstable();
            for &t in &tris {
                let tri = y.tri(t);
                if let Some(tt) = ray_tri(p, sub(q, p), &tri, tm, 1.0 - tm) {
                    let x = add(p, mul(sub(q, p), tt));
                    // A hit within `eps` of the triangle's border is a
                    // touch along it (a box's top edge under a lid's
                    // diagonal), not a crossing.
                    if inner_margin(x, &tri) > eps {
                        return Some(x);
                    }
                }
            }
        }
        None
    };
    one(a, b).or_else(|| one(b, a))
}

/// How two touching surfaces support each other: the vertices of either
/// within `tol` of the other's surface (at least 1: an edge resting across
/// an edge touches at one point) and their spread (the diagonal of their
/// box; 0 for a single point, a box's base diagonal for a box on a floor).
pub(crate) fn support(a: &Geo, b: &Geo, tol: f64) -> (usize, f64) {
    let mut pts: Vec<V> = Vec::new();
    for (x, y) in [(a, b), (b, a)] {
        for &v in &x.verts {
            let p = x.p(v);
            if box_dist(p, &y.bbox) > tol {
                continue;
            }
            let r = (tol as f32) * 1.0001 + f32::MIN_POSITIVE;
            if let Some(h) = y.bvh.closest_point_f64(x.pos[v as usize], r * r) {
                if len(sub(d3(h.point), p)) <= tol {
                    pts.push(p);
                }
            }
        }
    }
    (pts.len().max(1), spread(&pts))
}

/// Whether `a` is an open mesh whose box holds all of `b`'s box (then
/// "inside" cannot be told).
pub(crate) fn contains_open(a: &Geo, b: &Geo) -> bool {
    !a.closed && (0..3).all(|k| a.bbox.min[k] <= b.bbox.min[k] && b.bbox.max[k] <= a.bbox.max[k])
}

/// Diagonal of the box around `pts` (0 for none or one).
pub(crate) fn spread(pts: &[V]) -> f64 {
    if pts.len() < 2 {
        return 0.0;
    }
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in pts {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    len(sub(hi, lo))
}

/// A point of `a`'s surface (a vertex, an edge midpoint or a triangle
/// centre) inside the closed mesh `b` deeper than `eps`: the solids
/// overlap. Catches overlaps whose surfaces only cross along borders (two
/// boxes with flush sides pushed into each other) and parts wholly inside.
pub(crate) fn sunk_point(a: &Geo, b: &Geo, eps: f64) -> Option<V> {
    if !b.closed {
        return None;
    }
    let near = |p: V| (0..3).all(|k| p[k] > b.bbox.min[k] as f64 && p[k] < b.bbox.max[k] as f64);
    let deep = |p: V| -> bool {
        near(p)
            && inside(b, p)
            && b.bvh
                .closest_point_f64(f3(p), f32::INFINITY)
                .is_some_and(|h| len(sub(d3(h.point), p)) > eps)
    };
    let verts = a.verts.iter().map(|&v| a.p(v));
    let mids = a.edges.iter().map(|e| mul(add(a.p(e[0]), a.p(e[1])), 0.5));
    let cents = a.tris.iter().map(|t| {
        let [x, y, z] = t.map(|v| a.p(v));
        mul(add(add(x, y), z), 1.0 / 3.0)
    });
    verts.chain(mids).chain(cents).find(|&p| deep(p))
}

/// Distance from `x` (a point in triangle `v`'s plane, inside it) to the
/// nearest of its edges' lines.
fn inner_margin(x: V, v: &[V; 3]) -> f64 {
    let mut m = f64::INFINITY;
    for i in 0..3 {
        let a = v[i];
        let b = v[(i + 1) % 3];
        let e = sub(b, a);
        let l = len(e);
        if l > 0.0 {
            m = m.min(len(cross(e, sub(x, a))) / l);
        }
    }
    m
}

/// Whether point `p` is inside the closed mesh `g` (ray parity along a
/// fixed skew direction). Always false for an open mesh: only closed
/// containers contain.
pub(crate) fn inside(g: &Geo, p: V) -> bool {
    if !g.closed || (0..3).any(|k| p[k] < g.bbox.min[k] as f64 || p[k] > g.bbox.max[k] as f64) {
        return false;
    }
    let d = [0.5773, 0.5774, 0.5776f64];
    let far = 4.0 * g.diag() + 1.0;
    let (lo, hi) = box_of(&[p, add(p, mul(d, far))], 0.0);
    let mut ts = Vec::new();
    g.bvh.for_each_box_overlap(lo, hi, |t| {
        if let Some(tt) = ray_tri(p, d, &g.tri(t), 0.0, far) {
            ts.push(tt);
        }
    });
    // A ray through a shared edge hits both triangles at the same t.
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|x, y| (*x - *y).abs() <= 1e-9 * far);
    ts.len() % 2 == 1
}

/// 2D convex hull (Andrew's monotone chain), counter-clockwise, without
/// collinear points. Fewer than 3 distinct points come back as they are
/// (deduplicated).
pub(crate) fn hull2(mut pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cr = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut h: Vec<[f64; 2]> = Vec::with_capacity(pts.len() * 2);
    for &p in &pts {
        while h.len() >= 2 && cr(h[h.len() - 2], h[h.len() - 1], p) <= 0.0 {
            h.pop();
        }
        h.push(p);
    }
    let lower = h.len() + 1;
    for &p in pts.iter().rev().skip(1) {
        while h.len() >= lower && cr(h[h.len() - 2], h[h.len() - 1], p) <= 0.0 {
            h.pop();
        }
        h.push(p);
    }
    h.pop();
    h
}

/// Whether `p` is inside (or on) the counter-clockwise convex polygon
/// `h` (3+ points), within `eps`.
pub(crate) fn in_hull(h: &[[f64; 2]], p: [f64; 2], eps: f64) -> bool {
    (0..h.len()).all(|i| {
        let a = h[i];
        let b = h[(i + 1) % h.len()];
        let e = [b[0] - a[0], b[1] - a[1]];
        let l = (e[0] * e[0] + e[1] * e[1]).sqrt();
        l == 0.0 || (e[0] * (p[1] - a[1]) - e[1] * (p[0] - a[0])) / l >= -eps
    })
}

/// Parameter `s` in `[0, 1]` along `a..b` where it crosses `c..d` (2D), if
/// they cross.
pub(crate) fn seg_cross2(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Option<f64> {
    let r = [b[0] - a[0], b[1] - a[1]];
    let s = [d[0] - c[0], d[1] - c[1]];
    let den = r[0] * s[1] - r[1] * s[0];
    let scale = (r[0] * r[0] + r[1] * r[1]).sqrt() * (s[0] * s[0] + s[1] * s[1]).sqrt();
    if den.abs() <= 1e-12 * scale || !den.is_finite() {
        return None;
    }
    let w = [c[0] - a[0], c[1] - a[1]];
    let t = (w[0] * s[1] - w[1] * s[0]) / den;
    let u = (w[0] * r[1] - w[1] * r[0]) / den;
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some(t)
}

/// An orthonormal pair perpendicular to unit `d` (fixed choice per `d`).
pub(crate) fn basis(d: V) -> (V, V) {
    let a = if d[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    // For d = -Y: u = +X... v = -Z; for d = +Y: u = +X, v = +Z.
    let v = cross(d, a);
    let v = mul(v, 1.0 / len(v));
    let u = cross(v, d);
    (u, v)
}

/// Unit vector, `None` if zero or not finite.
pub(crate) fn unit(v: Vec3) -> Option<V> {
    let v = d3(v);
    let l = len(v);
    (l > 0.0 && l.is_finite()).then(|| mul(v, 1.0 / l))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(c: [f32; 3], s: f32) -> Mesh {
        let mut m = Mesh::cube(s);
        let ids: Vec<_> = m.vertices().collect();
        for v in ids {
            let p = m.position(v);
            m.set_position(v, [p[0] + c[0], p[1] + c[1], p[2] + c[2]]);
        }
        m
    }

    #[test]
    fn sweep_closest_crossing_inside() {
        let a = Geo::new(&cube([0.0, 2.0, 0.0], 1.0)).unwrap();
        let b = Geo::new(&cube([0.3, 0.0, 0.0], 1.0)).unwrap();
        let (t, _) = sweep(&a, [0.0; 3], &b, [0.0, -1.0, 0.0], 10.0).unwrap();
        assert!((t - 1.0).abs() < 1e-9, "{t}");
        let (d, _, _) = closest(&a, &b, f64::INFINITY);
        assert!((d - 1.0).abs() < 1e-6, "{d}");
        assert!(crossing(&a, &b, 1e-4).is_none());
        let c = Geo::new(&cube([0.0, 0.5, 0.0], 1.0)).unwrap();
        assert!(crossing(&c, &b, 1e-4).is_some());
        assert!(inside(&b, [0.3, 0.0, 0.0]));
        assert!(!inside(&b, [2.0, 0.0, 0.0]));
        // Capped: far parts are not measured.
        let (d, _, _) = closest(&a, &b, 0.5);
        assert!(d > 0.5);
    }

    #[test]
    fn hull_and_crossings() {
        let h = hull2(vec![
            [0.0, 0.0],
            [1.0, 0.0],
            [1.0, 1.0],
            [0.0, 1.0],
            [0.5, 0.5],
        ]);
        assert_eq!(h.len(), 4);
        assert!(in_hull(&h, [0.5, 0.5], 0.0));
        assert!(!in_hull(&h, [1.5, 0.5], 1e-9));
        let s = seg_cross2([0.0, 0.0], [2.0, 0.0], [1.0, -1.0], [1.0, 1.0]).unwrap();
        assert!((s - 0.5).abs() < 1e-12);
        let (u, v) = basis([0.0, -1.0, 0.0]);
        assert!((dot(u, v)).abs() < 1e-12 && (len(u) - 1.0).abs() < 1e-12);
    }
}
