//! Tidy: merge coplanar faces back into clean convex polygons and dissolve
//! vertices left in the middle of straight edges.
//!
//! Booleans (and imports of triangle meshes) leave flat areas as fans of
//! thin triangles: a wall with a window cut becomes a dozen slivers. Tidy
//! turns each flat area back into a few convex n-gons (a wall around a
//! rectangular window becomes four quads), which shade, bevel and inset
//! cleanly.
//!
//! # Method
//!
//! 1. **Merge.** Interior edges whose two faces are coplanar (normals within
//!    `angle_deg`), carry the same value in every face layer (material,
//!    tags, ...) and are continuous in every corner layer (no UV seam) are
//!    visited longest first. The two faces (or the polygons already merged
//!    from them) are joined when the union is still one simple, convex
//!    polygon (collinear corners allowed), every face in it stays within
//!    `angle_deg` of the polygon's first face, and its corner layers (UVs,
//!    colours) stay one affine map of the plane (one UV chart, no
//!    distortion). This is Hertel and Mehlhorn's diagonal removal
//!    ("Fast triangulation of simple polygons", 1983), at most four times
//!    the minimum number of convex pieces. Passes repeat until nothing
//!    merges, so tidy is idempotent. A vertex left inside a merged polygon
//!    is removed.
//! 2. **Dissolve collinear vertices.** A vertex with exactly two edges that
//!    lies on the straight line between its neighbours (within float
//!    rounding) is removed when its faces keep at least three corners and
//!    its corner and vertex layers are the linear interpolation of its
//!    neighbours'.
//!
//! No vertex moves: the result's positions are a subset of the input's.
//! Edges are never created, only removed (apart from the edge that replaces
//! a dissolved vertex's two). The result is rebuilt and checked: it must
//! validate and keep the boundary-loop count and Euler characteristic;
//! otherwise the mesh is left unchanged.

use crate::attr::{AttrData, AttrLayers};
use crate::handles::{FaceId, VertId};
use crate::math::{cross, dot, length, normalize, sub, Point3, Vec3};
use crate::mesh::{Mesh, DEAD, NONE};

/// Default coplanarity tolerance of [`tidy`] in degrees.
pub const TIDY_DEFAULT_ANGLE_DEG: f32 = 0.5;
/// Largest accepted `angle_deg`.
pub const TIDY_MAX_ANGLE_DEG: f32 = 30.0;

/// Options for [`tidy`].
#[derive(Clone, Debug, PartialEq)]
pub struct TidyOptions {
    /// Two faces count as coplanar when their normals are within this many
    /// degrees (default 0.5; at most [`TIDY_MAX_ANGLE_DEG`]).
    pub angle_deg: f32,
    /// Only these face slots may merge (`true`); `None`: every face.
    pub faces: Option<Vec<bool>>,
    /// Dissolve vertices left in the middle of straight edges (default true).
    pub dissolve_collinear: bool,
}

impl Default for TidyOptions {
    fn default() -> Self {
        TidyOptions {
            angle_deg: TIDY_DEFAULT_ANGLE_DEG,
            faces: None,
            dissolve_collinear: true,
        }
    }
}

/// What [`tidy`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TidyResult {
    /// Faces before.
    pub faces_before: usize,
    /// Faces after.
    pub faces_after: usize,
    /// Triangles before (faces fan-triangulated).
    pub triangles_before: usize,
    /// Triangles after.
    pub triangles_after: usize,
    /// Vertices removed (inside merged polygons, or dissolved from straight
    /// edges).
    pub removed_vertices: usize,
    /// True if the mesh changed (and was renumbered).
    pub changed: bool,
    /// New handle of each old vertex slot (`None`: removed). Empty if
    /// nothing changed.
    pub vertex_map: Vec<Option<VertId>>,
    /// New face of each old face slot: the polygon it was merged into.
    /// Empty if nothing changed.
    pub face_map: Vec<Option<FaceId>>,
}

fn find(uf: &mut [u32], mut x: u32) -> u32 {
    while uf[x as usize] != x {
        let p = uf[x as usize];
        uf[x as usize] = uf[p as usize];
        x = p;
    }
    x
}

/// Number of triangles of a fan triangulation (`sum(degree - 2)`).
fn triangle_count(m: &Mesh) -> usize {
    m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum()
}

/// Float components of value `i` of a layer (`None` for integer layers).
fn comps(d: &AttrData, i: usize) -> Option<([f32; 4], usize)> {
    Some(match d {
        AttrData::F32(v) => ([v[i], 0.0, 0.0, 0.0], 1),
        AttrData::Vec2(v) => ([v[i][0], v[i][1], 0.0, 0.0], 2),
        AttrData::Vec3(v) => ([v[i][0], v[i][1], v[i][2], 0.0], 3),
        AttrData::Vec4(v) => (v[i], 4),
        AttrData::I32(_) => return None,
    })
}

#[inline]
fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-4 * (1.0 + a.abs().max(b.abs()))
}

/// All corner layers at the corners `hs` (half-edge slots) are one affine
/// function of the 2D plane coordinates `uv` (fitted on the first group's
/// corners `fit`). Integer layers must be equal everywhere.
fn affine_ok(layers: &AttrLayers, fit: &[(u32, [f32; 2])], check: &[(u32, [f32; 2])]) -> bool {
    if layers.layers.is_empty() {
        return true;
    }
    // Three well-spread fit corners: the first, the farthest from it, and
    // the one making the largest triangle with both.
    let p0 = fit[0];
    let d2 = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);
    let Some(p1) = fit
        .iter()
        .copied()
        .max_by(|a, b| d2(a.1, p0.1).total_cmp(&d2(b.1, p0.1)))
    else {
        return false;
    };
    let area = |q: [f32; 2]| {
        ((p1.1[0] - p0.1[0]) * (q[1] - p0.1[1]) - (p1.1[1] - p0.1[1]) * (q[0] - p0.1[0])) as f64
    };
    let Some(p2) = fit
        .iter()
        .copied()
        .max_by(|a, b| area(a.1).abs().total_cmp(&area(b.1).abs()))
    else {
        return false;
    };
    let det = area(p2.1);
    if det.abs() <= 1e-12 * (d2(p1.1, p0.1) as f64).max(1e-30) {
        return false;
    }
    for (_, d) in &layers.layers {
        if let AttrData::I32(v) = d {
            let x = v[p0.0 as usize];
            if fit.iter().chain(check).any(|&(h, _)| v[h as usize] != x) {
                return false;
            }
            continue;
        }
        let (c0, n) = comps(d, p0.0 as usize).expect("float layer");
        let (c1, _) = comps(d, p1.0 as usize).expect("float layer");
        let (c2, _) = comps(d, p2.0 as usize).expect("float layer");
        // value(q) = c0 + (c1 - c0) * s + (c2 - c0) * t, with q - p0 =
        // s (p1 - p0) + t (p2 - p0) (Cramer's rule in f64).
        let (ax, ay) = ((p1.1[0] - p0.1[0]) as f64, (p1.1[1] - p0.1[1]) as f64);
        let (bx, by) = ((p2.1[0] - p0.1[0]) as f64, (p2.1[1] - p0.1[1]) as f64);
        for &(h, q) in check {
            let (qx, qy) = ((q[0] - p0.1[0]) as f64, (q[1] - p0.1[1]) as f64);
            let s = (qx * by - qy * bx) / det;
            let t = (ax * qy - ay * qx) / det;
            let (cq, _) = comps(d, h as usize).expect("float layer");
            for k in 0..n {
                let pred = c0[k] as f64
                    + (c1[k] as f64 - c0[k] as f64) * s
                    + (c2[k] as f64 - c0[k] as f64) * t;
                if !close(pred as f32, cq[k]) {
                    return false;
                }
            }
        }
    }
    true
}

/// Unit vectors spanning the plane normal to `n`.
fn plane_basis(n: Vec3) -> (Vec3, Vec3) {
    let a = if n[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = normalize(cross(n, a));
    (u, cross(n, u))
}

/// Merges coplanar faces and dissolves collinear vertices. See the
/// [module docs](self). Positions never move; the mesh is renumbered when
/// it changes (see [`TidyResult::vertex_map`]).
pub fn tidy(mesh: &mut Mesh, opts: &TidyOptions) -> TidyResult {
    let faces_before = mesh.num_faces();
    let triangles_before = triangle_count(mesh);
    let unchanged = TidyResult {
        faces_before,
        faces_after: faces_before,
        triangles_before,
        triangles_after: triangles_before,
        ..Default::default()
    };
    let angle = opts.angle_deg.clamp(0.0, TIDY_MAX_ANGLE_DEG);
    let cos_tol = angle.to_radians().cos().min(1.0 - 1e-7);
    let Some((mut out, (mut vmap, mut fmap))) = pass(mesh, opts, cos_tol) else {
        return unchanged;
    };
    // Dissolving a vertex can make a merge legal (and a merge a dissolve):
    // repeat to a fixed point so that tidy is idempotent. `carry` maps the
    // caller's face mask onto the faces of `out`.
    let carry = |fmap: &[Option<FaceId>], n: usize| {
        opts.faces.as_ref().map(|old| {
            let mut new = vec![false; n];
            for (f, nf) in fmap.iter().enumerate() {
                if let (true, Some(nf)) = (old.get(f).copied().unwrap_or(false), nf) {
                    new[nf.index()] = true;
                }
            }
            new
        })
    };
    for _ in 0..8 {
        let o = TidyOptions {
            faces: carry(&fmap, out.face_slots()),
            ..opts.clone()
        };
        let Some((next, (vm, fm))) = pass(&out, &o, cos_tol) else {
            break;
        };
        for x in vmap.iter_mut() {
            *x = x.and_then(|v| vm[v.index()]);
        }
        for x in fmap.iter_mut() {
            *x = x.and_then(|f| fm[f.index()]);
        }
        out = next;
    }
    let removed = mesh.num_vertices() - out.num_vertices();
    let r = TidyResult {
        faces_before,
        faces_after: out.num_faces(),
        triangles_before,
        triangles_after: triangle_count(&out),
        removed_vertices: removed,
        changed: true,
        vertex_map: vmap,
        face_map: fmap,
    };
    *mesh = out;
    r
}

/// One merge + dissolve pass; `None` if nothing changed.
fn pass(mesh: &Mesh, opts: &TidyOptions, cos_tol: f32) -> Option<(Mesh, Maps)> {
    let mut polys = merge_polygons(mesh, opts, cos_tol)?;
    let mut dissolved = 0;
    if opts.dissolve_collinear {
        dissolved = dissolve_collinear(mesh, &mut polys);
    }
    let merged_any = polys.iter().any(|p| p.members > 1);
    if !merged_any && dissolved == 0 {
        return None;
    }
    rebuild(mesh, &polys)
}

/// One output polygon: its corners as (vertex slot, corner half-edge slot),
/// the face slot whose face attributes it keeps, every old face in it.
struct Poly {
    corners: Vec<(u32, u32)>,
    src: u32,
    members: usize,
    faces: Vec<u32>,
}

/// Step 1: the merged polygons, or `None` if nothing can merge.
fn merge_polygons(m: &Mesh, opts: &TidyOptions, cos_tol: f32) -> Option<Vec<Poly>> {
    let nf = m.face_slots();
    let alive = |f: usize| m.f_he[f] != DEAD;
    let normals: Vec<Vec3> = (0..nf)
        .map(|f| {
            if alive(f) {
                m.face_normal(FaceId(f as u32))
            } else {
                [0.0; 3]
            }
        })
        .collect();
    let cand: Vec<bool> = (0..nf)
        .map(|f| {
            alive(f)
                && opts
                    .faces
                    .as_ref()
                    .is_none_or(|c| c.get(f).copied().unwrap_or(false))
                && normals[f] != [0.0; 3]
        })
        .collect();
    let face_eq = |a: usize, b: usize| m.fattrs.layers.iter().all(|(_, d)| d.values_equal(a, b));
    let corner_eq = |a: u32, b: u32| {
        m.cattrs
            .layers
            .iter()
            .all(|(_, d)| d.values_equal(a as usize, b as usize))
    };
    // Candidate interior edges (as half-edge 2e), longest first.
    let mut edges: Vec<(f32, u32)> = Vec::new();
    for e in 0..(m.he.len() / 2) as u32 {
        let (h, t) = (2 * e, 2 * e + 1);
        let (fh, ft) = (m.he[h as usize].face, m.he[t as usize].face);
        if m.he[h as usize].from == DEAD || fh == NONE || ft == NONE || fh == ft {
            continue;
        }
        let (fa, fb) = (fh as usize, ft as usize);
        if !cand[fa] || !cand[fb] || dot(normals[fa], normals[fb]) < cos_tol || !face_eq(fa, fb) {
            continue;
        }
        // Corners at both ends must agree on both sides (no seam).
        let (nh, nt) = (m.he[h as usize].next, m.he[t as usize].next);
        if !corner_eq(h, nt) || !corner_eq(nh, t) {
            continue;
        }
        let a = m.pos[m.he[h as usize].from as usize];
        let b = m.pos[m.he[t as usize].from as usize];
        edges.push((length(sub(b, a)), h));
    }
    if edges.is_empty() && !opts.dissolve_collinear {
        return None;
    }
    edges.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)));

    let mut uf: Vec<u32> = (0..nf as u32).collect();
    let mut loops: Vec<Vec<u32>> = vec![Vec::new(); nf];
    let mut members: Vec<Vec<u32>> = vec![Vec::new(); nf];
    for f in 0..nf {
        if cand[f] {
            loops[f] = m.face_halfedges(FaceId(f as u32)).map(|h| h.0).collect();
            members[f] = vec![f as u32];
        }
    }
    let mut merged_any = false;
    let mut scratch = MergeScratch::default();
    loop {
        let mut changed = false;
        for &(_, h) in &edges {
            let fa = m.he[h as usize].face;
            let fb = m.he[(h ^ 1) as usize].face;
            let (ra, rb) = (find(&mut uf, fa), find(&mut uf, fb));
            if ra == rb {
                continue;
            }
            let (root, other) = (ra.min(rb), ra.max(rb));
            let n = normals[root as usize];
            if members[other as usize]
                .iter()
                .any(|&f| dot(normals[f as usize], n) < cos_tol)
            {
                continue;
            }
            let Some(joined) = scratch.join(m, &mut uf, &loops[ra as usize], &loops[rb as usize], (ra, rb), n) else {
                continue;
            };
            // Corner layers stay one affine map over the merged polygon.
            if !m.cattrs.layers.is_empty() {
                let (bu, bv) = plane_basis(n);
                let pc = |h: u32| {
                    let p = m.pos[m.he[h as usize].from as usize];
                    (h, [dot(p, bu), dot(p, bv)])
                };
                let fit: Vec<(u32, [f32; 2])> = loops[ra as usize].iter().map(|&h| pc(h)).collect();
                let check: Vec<(u32, [f32; 2])> =
                    loops[rb as usize].iter().map(|&h| pc(h)).collect();
                if !affine_ok(&m.cattrs, &fit, &check) {
                    continue;
                }
            }
            uf[other as usize] = root;
            loops[root as usize] = joined;
            loops[other as usize] = Vec::new();
            let moved = std::mem::take(&mut members[other as usize]);
            members[root as usize].extend(moved);
            changed = true;
            merged_any = true;
        }
        if !changed {
            break;
        }
    }
    if !merged_any && !opts.dissolve_collinear {
        return None;
    }
    let mut polys = Vec::with_capacity(nf);
    for f in 0..nf {
        if !alive(f) {
            continue;
        }
        if cand[f] {
            if find(&mut uf, f as u32) != f as u32 {
                continue;
            }
            let mut faces = std::mem::take(&mut members[f]);
            faces.sort_unstable();
            polys.push(Poly {
                corners: loops[f]
                    .iter()
                    .map(|&h| (m.he[h as usize].from, h))
                    .collect(),
                src: f as u32,
                members: faces.len(),
                faces,
            });
        } else {
            polys.push(Poly {
                corners: m
                    .face_halfedges(FaceId(f as u32))
                    .map(|h| (m.he[h.index()].from, h.0))
                    .collect(),
                src: f as u32,
                members: 1,
                faces: vec![f as u32],
            });
        }
    }
    Some(polys)
}

#[derive(Default)]
struct MergeScratch {
    rest: Vec<u32>,
    by_from: std::collections::HashMap<u32, u32, crate::hash::FxBuild>,
}

impl MergeScratch {
    /// The boundary loop of the union of polygons `a` and `b` (half-edge
    /// loops), if it is one simple convex polygon in the plane normal to
    /// `n`. Starts at `a`'s first kept half-edge.
    fn join(
        &mut self,
        m: &Mesh,
        uf: &mut [u32],
        a: &[u32],
        b: &[u32],
        (ra, rb): (u32, u32),
        n: Vec3,
    ) -> Option<Vec<u32>> {
        // Is the twin of h in the polygon with root r?
        let mut across = |h: u32, r: u32| {
            let f = m.he[(h ^ 1) as usize].face;
            f != NONE && find(uf, f) == r
        };
        self.rest.clear();
        let mut shared = 0;
        for &h in a {
            if across(h, rb) {
                shared += 1;
            } else {
                self.rest.push(h);
            }
        }
        if shared == 0 {
            return None;
        }
        for &h in b {
            if !across(h, ra) {
                self.rest.push(h);
            }
        }
        if self.rest.len() < 3 {
            return None;
        }
        self.by_from.clear();
        for &h in &self.rest {
            if self.by_from.insert(m.he[h as usize].from, h).is_some() {
                return None; // a vertex visited twice: not simple
            }
        }
        let start = self.rest[0];
        let mut out = Vec::with_capacity(self.rest.len());
        let mut h = start;
        loop {
            out.push(h);
            if out.len() > self.rest.len() {
                return None;
            }
            let to = m.he[(h ^ 1) as usize].from;
            h = *self.by_from.get(&to)?;
            if h == start {
                break;
            }
        }
        if out.len() != self.rest.len() {
            return None; // two loops: the union encloses a hole
        }
        convex(m, &out, n).then_some(out)
    }
}

/// Is the loop a simple convex polygon (collinear corners allowed) seen
/// along `n`?
fn convex(m: &Mesh, lp: &[u32], n: Vec3) -> bool {
    let (bu, bv) = plane_basis(n);
    let p = |h: u32| {
        let q = m.pos[m.he[h as usize].from as usize];
        [dot(q, bu) as f64, dot(q, bv) as f64]
    };
    let k = lp.len();
    let pts: Vec<[f64; 2]> = lp.iter().map(|&h| p(h)).collect();
    let mut turn = 0.0f64;
    for i in 0..k {
        let a = pts[(i + k - 1) % k];
        let b = pts[i];
        let c = pts[(i + 1) % k];
        let e1 = [b[0] - a[0], b[1] - a[1]];
        let e2 = [c[0] - b[0], c[1] - b[1]];
        let cr = e1[0] * e2[1] - e1[1] * e2[0];
        let dt = e1[0] * e2[0] + e1[1] * e2[1];
        let l = (e1[0].hypot(e1[1])) * (e2[0].hypot(e2[1]));
        if l == 0.0 {
            return false;
        }
        // Reflex beyond float rounding, or a spike back along the edge.
        if cr < -1e-5 * l || (cr.abs() <= 1e-5 * l && dt <= 0.0) {
            return false;
        }
        turn += cr.atan2(dt);
    }
    (turn - std::f64::consts::TAU).abs() < 1e-3
}

/// A vertex in one polygon: (polygon, position, previous corner, next
/// corner), corners as (vertex, corner half-edge).
type Around = (u32, usize, (u32, u32), (u32, u32));

/// Step 2: removes vertices with two edges that lie on the straight line
/// between their neighbours. Returns how many were removed.
fn dissolve_collinear(m: &Mesh, polys: &mut [Poly]) -> usize {
    if m.weights.is_some() {
        return 0;
    }
    let nv = m.vertex_slots();
    // Incidences: polygons around each vertex.
    let mut at: Vec<Vec<u32>> = vec![Vec::new(); nv];
    for (i, p) in polys.iter().enumerate() {
        for &(v, _) in &p.corners {
            at[v as usize].push(i as u32);
        }
    }
    let diag = m
        .bounding_box()
        .map(|b| length(sub(b.max, b.min)))
        .unwrap_or(0.0);
    let mut removed = 0;
    loop {
        let mut changed = false;
        for v in 0..nv as u32 {
            let ps = &at[v as usize];
            if ps.is_empty() || ps.len() > 2 {
                continue;
            }
            // Neighbours (prev, next) of v in each polygon.
            let mut nb: Vec<Around> = Vec::with_capacity(2);
            for &pi in ps {
                let c = &polys[pi as usize].corners;
                let Some(i) = c.iter().position(|x| x.0 == v) else {
                    continue;
                };
                let k = c.len();
                if k < 4 {
                    nb.clear();
                    break;
                }
                nb.push((pi, i, c[(i + k - 1) % k], c[(i + 1) % k]));
            }
            if nb.len() != ps.len() || nb.is_empty() {
                continue;
            }
            let (u, w) = (nb[0].2 .0, nb[0].3 .0);
            if u == w {
                continue;
            }
            if nb.len() == 2 && (nb[1].2 .0 != w || nb[1].3 .0 != u) {
                continue; // more than two edges at v
            }
            if nb.len() == 1 && !on_boundary(m, v) {
                continue;
            }
            let (pu, pv, pw) = (m.pos[u as usize], m.pos[v as usize], m.pos[w as usize]);
            let uw = sub(pw, pu);
            let luw = length(uw);
            if luw == 0.0 {
                continue;
            }
            let t = dot(sub(pv, pu), uw) / (luw * luw);
            if !(t > 0.0 && t < 1.0) {
                continue;
            }
            let dist = length(cross(sub(pv, pu), uw)) / luw;
            if dist > (1e-5 * luw).max(1e-6 * diag) {
                continue;
            }
            // Corner and vertex layers interpolate linearly along u-w.
            let lerp_ok = |layers: &AttrLayers, a: usize, b: usize, c: usize| {
                layers.layers.iter().all(|(_, d)| match d {
                    AttrData::I32(x) => x[a] == x[b] && x[b] == x[c],
                    _ => {
                        let (ca, n) = comps(d, a).expect("float");
                        let (cb, _) = comps(d, b).expect("float");
                        let (cc, _) = comps(d, c).expect("float");
                        (0..n).all(|k| close(ca[k] + (cc[k] - ca[k]) * t, cb[k]))
                    }
                })
            };
            if !lerp_ok(&m.vattrs, u as usize, v as usize, w as usize) {
                continue;
            }
            // In each polygon the corners run prev -> v -> next; prev is u in
            // the first polygon and w in the second.
            let ok = nb.iter().all(|&(pi, i, prev, next)| {
                let cv = polys[pi as usize].corners[i].1;
                let (cu, cw) = if prev.0 == u { (prev.1, next.1) } else { (next.1, prev.1) };
                lerp_ok(&m.cattrs, cu as usize, cv as usize, cw as usize)
            });
            if !ok {
                continue;
            }
            for &(pi, i, _, _) in &nb {
                polys[pi as usize].corners.remove(i);
            }
            at[v as usize].clear();
            removed += 1;
            changed = true;
        }
        if !changed {
            break;
        }
    }
    removed
}

fn on_boundary(m: &Mesh, v: u32) -> bool {
    let h = m.v_he[v as usize];
    h < DEAD && m.he[h as usize].face == NONE
}

/// Old-to-new maps of [`rebuild`].
type Maps = (Vec<Option<VertId>>, Vec<Option<FaceId>>);

/// Builds the mesh of `polys` over the vertices they use (in slot order),
/// carrying every layer. `None` if the result is not clean, does not
/// validate, or changes the boundary-loop count or Euler characteristic.
fn rebuild(m: &Mesh, polys: &[Poly]) -> Option<(Mesh, Maps)> {
    let nv = m.vertex_slots();
    let mut used = vec![false; nv];
    for p in polys {
        for &(v, _) in &p.corners {
            used[v as usize] = true;
        }
    }
    let mut new_id = vec![NONE; nv];
    let mut vslot: Vec<u32> = Vec::new();
    for v in 0..nv {
        if used[v] {
            new_id[v] = vslot.len() as u32;
            vslot.push(v as u32);
        }
    }
    let mut flat: Vec<u32> = Vec::new();
    let mut corner_he: Vec<u32> = Vec::new();
    let mut offsets: Vec<u32> = vec![0];
    for p in polys {
        for &(v, h) in &p.corners {
            flat.push(new_id[v as usize]);
            corner_he.push(h);
        }
        offsets.push(flat.len() as u32);
    }
    let positions: Vec<Point3> = vslot.iter().map(|&v| m.pos[v as usize]).collect();
    let (mut out, report) = Mesh::from_flat_polygons(&positions, &flat, &offsets).ok()?;
    if !report.is_clean() || out.num_faces() != polys.len() {
        return None;
    }
    let vsrc: Vec<u32> = report
        .vertex_origin
        .iter()
        .map(|&i| vslot[i as usize])
        .collect();
    let csrc: Vec<u32> = report
        .corner_origin
        .iter()
        .map(|&c| if c == NONE { NONE } else { corner_he[c as usize] })
        .collect();
    let fsrc: Vec<u32> = report
        .face_origin
        .iter()
        .map(|&i| polys[i as usize].src)
        .collect();
    let gather = |l: &AttrLayers, src: &[u32]| AttrLayers {
        layers: l
            .layers
            .iter()
            .map(|(n, d)| (n.clone(), d.gather(src)))
            .collect(),
    };
    out.vattrs = gather(&m.vattrs, &vsrc);
    out.cattrs = gather(&m.cattrs, &csrc);
    out.fattrs = gather(&m.fattrs, &fsrc);
    out.weights = m.weights.as_ref().map(|w| w.gather(&vsrc));
    if out.validate().is_err()
        || out.boundary_loops().len() != m.boundary_loops().len()
        || out.euler_characteristic() != m.euler_characteristic()
    {
        return None;
    }
    let mut vmap: Vec<Option<VertId>> = vec![None; nv];
    for (new, &old) in vsrc.iter().enumerate() {
        vmap[old as usize] = Some(VertId(new as u32));
    }
    let mut fmap: Vec<Option<FaceId>> = vec![None; m.face_slots()];
    for (new, &pi) in report.face_origin.iter().enumerate() {
        for &f in &polys[pi as usize].faces {
            fmap[f as usize] = Some(FaceId(new as u32));
        }
    }
    Some((out, (vmap, fmap)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::{AttrDomain, AttrKind, MATERIAL, UV0};

    /// Every result position is an input position (nothing moved).
    fn positions_subset(before: &Mesh, after: &Mesh) {
        let set: std::collections::HashSet<[u32; 3]> = before
            .vertices()
            .map(|v| before.position(v).map(f32::to_bits))
            .collect();
        for v in after.vertices() {
            assert!(set.contains(&after.position(v).map(f32::to_bits)), "vertex {v:?} moved");
        }
    }

    fn check(before: &Mesh, after: &Mesh) {
        after.validate().unwrap();
        assert_eq!(after.boundary_loops().len(), before.boundary_loops().len());
        assert_eq!(after.euler_characteristic(), before.euler_characteristic());
        positions_subset(before, after);
        let (vb, va) = (volume(before), volume(after));
        assert!((vb - va).abs() <= 1e-5 * vb.abs().max(1.0), "volume {vb} -> {va}");
        // Idempotent: a second tidy changes nothing.
        let mut again = after.clone();
        let r2 = tidy(&mut again, &TidyOptions::default());
        assert!(!r2.changed, "second tidy changed the mesh: {r2:?}");
        assert_eq!(&again, after);
    }

    fn volume(m: &Mesh) -> f64 {
        let p = m.positions();
        m.to_triangles()
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|v| p[v as usize].map(|x| x as f64));
                (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]))
                    / 6.0
            })
            .sum()
    }

    fn faces_facing(m: &Mesh, n: Vec3) -> Vec<FaceId> {
        m.faces().filter(|&f| dot(m.face_normal(f), n) > 0.999).collect()
    }

    /// No triangle of the export triangulation has (almost) zero area.
    #[cfg(feature = "boolean")]
    fn no_sliver_triangles(m: &Mesh) {
        let p = m.positions();
        for t in m.to_triangles() {
            let [a, b, c] = t.map(|v| p[v as usize]);
            let ar = length(cross(sub(b, a), sub(c, a)));
            let l = length(sub(b, a)).max(length(sub(c, a))).max(length(sub(c, b)));
            assert!(ar > 1e-4 * l * l, "sliver triangle {t:?}: area {ar}, edge {l}");
        }
    }

    #[cfg(feature = "boolean")]
    fn scaled(mut m: Mesh, s: [f32; 3], t: [f32; 3]) -> Mesh {
        for p in m.positions_mut() {
            *p = [p[0] * s[0] + t[0], p[1] * s[1] + t[1], p[2] * s[2] + t[2]];
        }
        m
    }

    /// A 2 x 2 x 0.2 wall in the XY plane.
    #[cfg(feature = "boolean")]
    fn wall() -> Mesh {
        scaled(Mesh::cube(1.0), [2.0, 2.0, 0.2], [0.0; 3])
    }

    #[cfg(feature = "boolean")]
    fn diff(a: &Mesh, b: &Mesh) -> Mesh {
        use crate::ops::{boolean, BooleanOp, BooleanOptions};
        boolean(a, b, BooleanOp::Difference, &BooleanOptions::default()).unwrap()
    }

    #[cfg(feature = "boolean")]
    #[test]
    fn window_in_wall_becomes_quads() {
        let w = wall();
        let window = scaled(Mesh::cube(1.0), [0.8, 0.8, 1.0], [0.1, 0.2, 0.0]);
        let before = diff(&w, &window);
        let front_before = faces_facing(&before, [0.0, 0.0, 1.0]).len();
        let mut m = before.clone();
        let r = tidy(&mut m, &TidyOptions::default());
        assert!(r.changed);
        check(&before, &m);
        no_sliver_triangles(&m);
        let front = faces_facing(&m, [0.0, 0.0, 1.0]);
        assert!(front_before >= 8, "front was {front_before} faces");
        assert!(front.len() <= 4, "front is {} faces", front.len());
        for f in front {
            assert_eq!(m.face_degree(f), 4, "front face {f:?} is not a quad");
        }
        // Window: 4 reveal quads, wall: 4 + 4 front/back + 4 sides.
        assert_eq!(m.num_faces(), 16, "{r:?}");
        assert_eq!(r.triangles_after, 32);
        // UVs survive and stay one chart per face (corners keep their values).
        assert!(m.attr(AttrDomain::Corner, UV0).is_some());
    }

    #[cfg(feature = "boolean")]
    #[test]
    fn cylinder_cut() {
        let w = wall();
        // A cylinder along Z through the wall.
        let mut c = Mesh::cylinder(0.4, 1.0, 24, true);
        for p in c.positions_mut() {
            *p = [p[0] + 0.1, -p[2], p[1]];
        }
        let before = diff(&w, &c);
        let mut m = before.clone();
        let r = tidy(&mut m, &TidyOptions::default());
        check(&before, &m);
        no_sliver_triangles(&m);
        let fb = faces_facing(&before, [0.0, 0.0, 1.0]).len();
        let fa = faces_facing(&m, [0.0, 0.0, 1.0]).len();
        // Convex pieces can hold one circle edge each: 24 is the minimum.
        assert!(fa <= 24 && 2 * fa <= fb, "front {fb} -> {fa} faces");
        // The bore: 24 quads, one per cylinder side.
        let bore = m
            .faces()
            .filter(|&f| m.face_normal(f)[2].abs() < 1e-3 && {
                let c = m.face_centroid(f);
                ((c[0] - 0.1).powi(2) + c[1].powi(2)).sqrt() < 0.45
            })
            .collect::<Vec<_>>();
        assert_eq!(bore.len(), 24);
        assert!(bore.iter().all(|&f| m.face_degree(f) == 4));
        assert!(r.triangles_after < r.triangles_before);
    }

    #[test]
    fn coplanar_different_materials_stay_separate() {
        // A cube as 12 triangles; the two top triangles get different materials.
        let c = Mesh::cube(2.0);
        let mut m = Mesh::from_triangles(
            c.positions(),
            &c.to_triangles().concat(),
        )
        .unwrap();
        let top: Vec<FaceId> = faces_facing(&m, [0.0, 1.0, 0.0]);
        assert_eq!(top.len(), 2);
        let mat = m.add_attr(AttrDomain::Face, MATERIAL, AttrKind::I32);
        let AttrData::I32(v) = mat else { unreachable!() };
        v[top[1].index()] = 1;
        let before = m.clone();
        let r = tidy(&mut m, &TidyOptions::default());
        check(&before, &m);
        assert_eq!(m.num_faces(), 7, "{r:?}");
        assert_eq!(faces_facing(&m, [0.0, 1.0, 0.0]).len(), 2);
        let mats = m.attr(AttrDomain::Face, MATERIAL).unwrap().as_i32().unwrap();
        assert_eq!(mats.iter().filter(|&&x| x == 1).count(), 1);
    }

    #[test]
    fn uv_seam_and_distortion_block_merges() {
        // Two triangles of one square: continuous affine UVs merge; a UV
        // that breaks the affine map does not.
        let p = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
        let base = Mesh::from_triangles(&p, &[0, 1, 2, 0, 2, 3]).unwrap();
        let set_uv = |m: &mut Mesh, skew: f32| {
            let pos = m.positions().to_vec();
            let he: Vec<(usize, u32)> = m
                .halfedges()
                .map(|h| (h.index(), m.from_vertex(h).raw()))
                .collect();
            let d = m.add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2);
            let AttrData::Vec2(uv) = d else { unreachable!() };
            for (h, v) in he {
                let q = pos[v as usize];
                uv[h] = [q[0], q[1] + if v == 3 { skew } else { 0.0 }];
            }
        };
        let mut a = base.clone();
        set_uv(&mut a, 0.0);
        assert!(tidy(&mut a, &TidyOptions::default()).changed);
        assert_eq!(a.num_faces(), 1);
        let mut b = base.clone();
        set_uv(&mut b, 0.3);
        assert!(!tidy(&mut b, &TidyOptions::default()).changed);
        assert_eq!(b.num_faces(), 2);
    }

    #[test]
    fn collinear_vertex_is_dissolved_and_tags_survive() {
        // A cube with an extra vertex in the middle of one edge (two
        // pentagons), as 3D triangles fans: tidy gives back 6 quads.
        let c = Mesh::cube(2.0);
        let mut p = c.positions().to_vec();
        p.push([0.0, -1.0, -1.0]); // middle of edge 0-1
        let faces: Vec<Vec<u32>> = vec![
            vec![0, 2, 3, 1, 8],
            vec![4, 5, 7, 6],
            vec![0, 8, 1, 5, 4],
            vec![2, 6, 7, 3],
            vec![0, 4, 6, 2],
            vec![1, 3, 7, 5],
        ];
        let mut m = Mesh::from_polygons(&p, &faces).unwrap();
        let t = m.add_attr(AttrDomain::Face, "tags", AttrKind::I32);
        let AttrData::I32(v) = t else { unreachable!() };
        for (i, x) in v.iter_mut().enumerate() {
            *x = 1 << i;
        }
        let before = m.clone();
        let r = tidy(&mut m, &TidyOptions::default());
        assert!(r.changed);
        assert_eq!(r.removed_vertices, 1);
        check(&before, &m);
        assert_eq!(m.num_faces(), 6);
        assert!(m.faces().all(|f| m.face_degree(f) == 4));
        let mut tags: Vec<i32> = m.attr(AttrDomain::Face, "tags").unwrap().as_i32().unwrap().to_vec();
        tags.sort_unstable();
        assert_eq!(tags, (0..6).map(|i| 1 << i).collect::<Vec<i32>>());
    }

    #[test]
    fn curved_surfaces_and_quads_meshes_untouched() {
        let mut s = Mesh::uv_sphere(1.0, 16, 8);
        let before = s.clone();
        assert!(!tidy(&mut s, &TidyOptions::default()).changed);
        assert_eq!(s, before);
        // A triangulated sphere is not merged either (faces 11+ degrees apart).
        let mut t = Mesh::from_triangles(s.positions(), &s.to_triangles().concat()).unwrap();
        let tb = t.clone();
        let r = tidy(&mut t, &TidyOptions::default());
        assert!(!r.changed || t.num_faces() < tb.num_faces());
    }

    #[test]
    fn face_mask_limits_merging() {
        let c = Mesh::cube(2.0);
        let mut m = Mesh::from_triangles(c.positions(), &c.to_triangles().concat()).unwrap();
        let mut mask = vec![false; m.face_slots()];
        for f in faces_facing(&m, [0.0, 1.0, 0.0]) {
            mask[f.index()] = true;
        }
        let r = tidy(
            &mut m,
            &TidyOptions {
                faces: Some(mask),
                ..Default::default()
            },
        );
        assert!(r.changed);
        assert_eq!(m.num_faces(), 11);
    }
}
