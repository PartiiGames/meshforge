//! Geometry behind `place` and the spatial queries (`clearance`): exact
//! translational contact ("sweep") and exact minimum distance between two
//! triangle meshes, plus surface crossing, containment and a directional
//! penetration depth. Everything runs on the W3 BVH
//! (`crate::weights::bvh`): its box broad phase and its `f64`
//! closest-point query. Ray and segment tests here are `f64` with a
//! relative tolerance for parallel cases, because the contacts agents care
//! about are exactly the degenerate ones (a lid as wide as its crate slides
//! along the crate's side planes).

use crate::math::{Aabb, Point3, Vec3};
use crate::weights::bvh::Bvh;
use crate::Mesh;

/// A triangulated copy of an object's (evaluated) mesh with a BVH.
pub(crate) struct Geo {
    pos: Vec<Point3>,
    tris: Vec<[u32; 3]>,
    /// Vertices used by a triangle.
    verts: Vec<u32>,
    /// Unique triangle edges (face diagonals included).
    edges: Vec<[u32; 2]>,
    bvh: Bvh,
    /// Bounding box of the used vertices.
    pub bbox: Aabb,
    /// No boundary edges (a solid: containment tests apply).
    pub closed: bool,
}

impl Geo {
    /// `None` for a mesh without faces.
    pub fn new(m: &Mesh) -> Option<Geo> {
        let pos = m.positions().to_vec();
        let tris = m.to_triangles();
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
            closed: m.boundary_loops().is_empty(),
            pos,
            tris,
            verts,
            edges,
            bvh,
            bbox,
        })
    }

    fn p(&self, v: u32) -> [f64; 3] {
        d3(self.pos[v as usize])
    }

    fn tri(&self, t: u32) -> [[f64; 3]; 3] {
        self.tris[t as usize].map(|v| self.p(v))
    }

    /// A vertex of the mesh (for containment tests).
    pub fn bbox_point(&self) -> Point3 {
        self.pos[self.verts[0] as usize]
    }

    /// Bounding-box diagonal.
    pub fn diag(&self) -> f32 {
        let s = self.bbox.size();
        (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt()
    }
}

type V = [f64; 3];

fn d3(p: Point3) -> V {
    [p[0] as f64, p[1] as f64, p[2] as f64]
}
fn f3(p: V) -> Point3 {
    [p[0] as f32, p[1] as f32, p[2] as f32]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn mul(a: V, s: f64) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn len(a: V) -> f64 {
    dot(a, a).sqrt()
}

/// The box around points (for the BVH broad phase), grown by `r`.
fn box_of(pts: &[V], r: f64) -> (Point3, Point3) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in pts {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (f3(sub(lo, [r; 3])), f3(add(hi, [r; 3])))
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

/// How far `a`, translated by `off`, can move along `d` (any length; the
/// result is in units of `|d|`) before it touches `b`: the smallest `t` in
/// `(0, t_max)` and the contact point (world space), or `None` if it never
/// does. Exact for triangle meshes: first contact is vertex-face (either
/// way) or edge-edge.
pub(crate) fn sweep(a: &Geo, off: Vec3, b: &Geo, d: Vec3, t_max: f32) -> Option<(f32, Point3)> {
    let off = d3(off);
    let d = d3(d);
    let nd = mul(d, -1.0);
    let mut best = t_max as f64;
    let mut hit: Option<V> = None;
    let mut tris = Vec::new();
    let ray = |o: V, dir: V, g: &Geo, best: &mut f64, tris: &mut Vec<u32>| -> Option<f64> {
        let (lo, hi) = box_of(&[o, add(o, mul(dir, *best))], 0.0);
        tris.clear();
        g.bvh.for_each_box_overlap(lo, hi, |t| tris.push(t));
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
    hit.map(|x| (best as f32, f3(x)))
}

/// Minimum distance between the surfaces of `a` and `b`, with the closest
/// points (on `a`, on `b`). Exact: vertex-surface both ways plus
/// edge-edge. Surfaces that cross can report a distance above 0 (an edge
/// through a face): check [`crossing`] for that.
pub(crate) fn closest(a: &Geo, b: &Geo) -> (f32, Point3, Point3) {
    let mut best2 = f32::INFINITY;
    let mut pa = a.pos[a.verts[0] as usize];
    let mut pb = b.pos[b.verts[0] as usize];
    for &v in &a.verts {
        let p = a.pos[v as usize];
        if let Some(h) = b.bvh.closest_point_f64(p, best2) {
            if h.dist2 < best2 {
                (best2, pa, pb) = (h.dist2, p, h.point);
            }
        }
    }
    for &v in &b.verts {
        let p = b.pos[v as usize];
        if let Some(h) = a.bvh.closest_point_f64(p, best2) {
            if h.dist2 < best2 {
                (best2, pa, pb) = (h.dist2, h.point, p);
            }
        }
    }
    let mut best = (best2 as f64).sqrt();
    let mut tris = Vec::new();
    for e in &a.edges {
        let p = a.p(e[0]);
        let q = a.p(e[1]);
        let (lo, hi) = box_of(&[p, q], best);
        tris.clear();
        b.bvh.for_each_box_overlap(lo, hi, |t| tris.push(t));
        for &t in &tris {
            let tv = b.tris[t as usize];
            for (i, j) in [(0, 1), (1, 2), (2, 0)] {
                let (x, y) = seg_seg(p, q, b.p(tv[i]), b.p(tv[j]));
                let dd = len(sub(x, y));
                if dd < best {
                    best = dd;
                    (pa, pb) = (f3(x), f3(y));
                }
            }
        }
    }
    (best as f32, pa, pb)
}

/// A point where an edge of one mesh passes through a face of the other
/// (the surfaces cross), ignoring touches within `eps` of the edge's ends.
pub(crate) fn crossing(a: &Geo, b: &Geo, eps: f32) -> Option<Point3> {
    let one = |x: &Geo, y: &Geo| -> Option<Point3> {
        let mut tris = Vec::new();
        for e in &x.edges {
            let p = x.p(e[0]);
            let q = x.p(e[1]);
            let l = len(sub(q, p));
            if l <= 2.0 * eps as f64 {
                continue;
            }
            let tm = eps as f64 / l;
            let (lo, hi) = box_of(&[p, q], 0.0);
            tris.clear();
            y.bvh.for_each_box_overlap(lo, hi, |t| tris.push(t));
            for &t in &tris {
                if let Some(tt) = ray_tri(p, sub(q, p), &y.tri(t), tm, 1.0 - tm) {
                    return Some(f3(add(p, mul(sub(q, p), tt))));
                }
            }
        }
        None
    };
    one(a, b).or_else(|| one(b, a))
}

/// Whether point `p` is inside the closed mesh `g` (ray parity along a
/// fixed skew direction).
pub(crate) fn inside(g: &Geo, p: Point3) -> bool {
    if !g.closed || (0..3).any(|k| p[k] < g.bbox.min[k] || p[k] > g.bbox.max[k]) {
        return false;
    }
    let o = d3(p);
    let d = [0.5773, 0.5774, 0.5776f64];
    let far = 4.0 * g.diag() as f64 + 1.0;
    let (lo, hi) = box_of(&[o, add(o, mul(d, far))], 0.0);
    let mut ts = Vec::new();
    g.bvh.for_each_box_overlap(lo, hi, |t| {
        if let Some(tt) = ray_tri(o, d, &g.tri(t), 0.0, far) {
            ts.push(tt);
        }
    });
    // A ray through a shared edge hits both triangles at the same t.
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|x, y| (*x - *y).abs() <= 1e-9 * far);
    ts.len() % 2 == 1
}

/// Directions tried for the penetration depth: the 26 axis, edge and corner
/// directions of a cube.
fn directions() -> Vec<V> {
    let mut out = Vec::with_capacity(26);
    for x in -1i32..=1 {
        for y in -1i32..=1 {
            for z in -1i32..=1 {
                if (x, y, z) != (0, 0, 0) {
                    let v = [x as f64, y as f64, z as f64];
                    out.push(mul(v, 1.0 / len(v)));
                }
            }
        }
    }
    out
}

/// How far `a` must move, and in which unit direction, to stop
/// overlapping `b` (as solids, or as surfaces when open): the shortest
/// push-out among the 26 cube directions and the direction from `b`'s box
/// centre to `a`'s. Exact when the best push-out is along one of those
/// (boxes, and spheres along the centre line); otherwise an upper bound.
pub(crate) fn penetration(a: &Geo, b: &Geo) -> Option<(f32, Point3)> {
    let mut dirs = directions();
    let c = sub(d3(a.bbox.center()), d3(b.bbox.center()));
    if len(c) > 1e-9 {
        dirs.insert(0, mul(c, 1.0 / len(c)));
    }
    // Far enough that `a` moved by `far` along any direction clears `b`.
    let far = (a.diag() + b.diag()) as f64 * 1.01 + 1e-3;
    let mut best: Option<(f64, V)> = None;
    for d in dirs {
        let off = mul(d, far);
        if let Some((t, _)) = sweep(a, f3(off), b, f3(mul(d, -1.0)), (far * 1.001) as f32) {
            let s = (far - t as f64).max(0.0);
            if best.is_none_or(|(bs, _)| s < bs - 1e-12) {
                best = Some((s, d));
            }
        }
    }
    best.map(|(s, d)| (s as f32, f3(d)))
}

/// One cross-section polyline.
pub(crate) struct SectionLine {
    /// Points in order (a closed line does not repeat its first point).
    pub points: Vec<Point3>,
    pub closed: bool,
    /// Closed lines: area enclosed, signed: positive for an outer boundary
    /// of a closed outward-facing mesh (counter-clockwise seen from the
    /// plane normal's side), negative for a hole.
    pub signed_area: f64,
    /// Length along the line (closing segment included).
    pub length: f64,
}

/// Cuts the mesh's triangles with the plane through `point` with unit
/// normal `n` and chains the pieces into polylines. Vertices exactly on
/// the plane count as being on its positive side, so every crossing point
/// lies on one mesh edge and lines chain exactly (by edge) with no welding
/// tolerance.
pub(crate) fn section(m: &Mesh, point: Point3, n: Vec3) -> Vec<SectionLine> {
    use std::collections::BTreeMap;
    let pos = m.positions();
    let (o, n) = (d3(point), d3(n));
    let side = |v: u32| dot(sub(d3(pos[v as usize]), o), n);
    let cut = |i: u32, j: u32| -> V {
        let (i, j) = if i < j { (i, j) } else { (j, i) };
        let (si, sj) = (side(i), side(j));
        let (pi, pj) = (d3(pos[i as usize]), d3(pos[j as usize]));
        add(pi, mul(sub(pj, pi), si / (si - sj)))
    };
    let key = |i: u32, j: u32| if i < j { (i, j) } else { (j, i) };
    // Segment per crossed triangle, from where its boundary leaves the
    // positive side to where it enters (keyed by those edges).
    let mut next: BTreeMap<(u32, u32), ((u32, u32), V)> = BTreeMap::new();
    let mut ends: std::collections::BTreeSet<(u32, u32)> = Default::default();
    for t in m.to_triangles() {
        let pos_side = t.map(|v| side(v) >= 0.0);
        if pos_side.iter().all(|&s| s) || pos_side.iter().all(|&s| !s) {
            continue;
        }
        let (mut exit, mut enter) = (None, None);
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            match (pos_side[k], pos_side[(k + 1) % 3]) {
                (true, false) => exit = Some((a, b)),
                (false, true) => enter = Some((a, b)),
                _ => {}
            }
        }
        let (Some(x), Some(e)) = (exit, enter) else {
            continue;
        };
        let (kx, ke) = (key(x.0, x.1), key(e.0, e.1));
        next.insert(kx, (ke, cut(x.0, x.1)));
        ends.insert(ke);
    }
    // Basis of the plane with u x v = n, for areas.
    let helper = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let u = {
        let c = cross(helper, n);
        mul(c, 1.0 / len(c))
    };
    let v = cross(n, u);
    let mut out = Vec::new();
    let mut used: std::collections::BTreeSet<(u32, u32)> = Default::default();
    // Open lines first (starting where no segment ends), then cycles.
    let starts: Vec<(u32, u32)> = next
        .keys()
        .filter(|k| !ends.contains(k))
        .chain(next.keys())
        .copied()
        .collect();
    for s in starts {
        if used.contains(&s) {
            continue;
        }
        let mut pts: Vec<V> = Vec::new();
        let mut k = s;
        let mut closed = false;
        loop {
            if !used.insert(k) {
                closed = k == s;
                break;
            }
            match next.get(&k) {
                Some(&(nk, p)) => {
                    pts.push(p);
                    k = nk;
                }
                None => {
                    // The last point: the edge the previous segment entered.
                    let (i, j) = k;
                    pts.push(cut(i, j));
                    break;
                }
            }
        }
        // Drop repeated points, and points where the line runs straight on (where it crosses a
        // quad's triangulation diagonal, or a vertex mid-way along a flat
        // face): they carry no shape.
        let straight = |a: V, b: V, c: V| {
            let (d1, d2) = (sub(b, a), sub(c, b));
            // A repeat of the previous point (the plane through a vertex
            // cuts several of its edges there) goes too.
            len(d1) <= 1e-9 * (1.0 + len(a))
                || (dot(d1, d2) > 0.0 && len(cross(d1, d2)) <= 1e-6 * len(d1) * len(d2))
        };
        let mut i = 0;
        while pts.len() > 3 && i < pts.len() {
            let np = pts.len();
            if !closed && (i == 0 || i == np - 1) {
                i += 1;
                continue;
            }
            let (a, c) = (pts[(i + np - 1) % np], pts[(i + 1) % np]);
            if straight(a, pts[i], c) {
                pts.remove(i);
            } else {
                i += 1;
            }
        }
        let mut length = 0.0;
        let mut area2 = 0.0;
        let np = pts.len();
        let segs = if closed { np } else { np.saturating_sub(1) };
        for i in 0..segs {
            let (a, b) = (pts[i], pts[(i + 1) % np]);
            length += len(sub(b, a));
            if closed {
                let (pa, pb) = (sub(a, o), sub(b, o));
                area2 += dot(pa, u) * dot(pb, v) - dot(pb, u) * dot(pa, v);
            }
        }
        out.push(SectionLine {
            points: pts.into_iter().map(f3).collect(),
            closed,
            signed_area: area2 / 2.0,
            length,
        });
    }
    out
}
