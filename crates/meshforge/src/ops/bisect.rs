//! Bisect: cut a mesh along a plane, optionally removing one or both sides
//! and filling the cut (what Blender's Bisect tool does, written from its
//! manual: plane point + normal, Fill, Clear Inner, Clear Outer, Axis
//! Threshold).
//!
//! 1. Every vertex gets its signed distance to the plane; distances within
//!    `threshold` count as on the plane.
//! 2. Every edge whose ends lie strictly on opposite sides is split where
//!    it crosses the plane (vertex layers and skin weights interpolated,
//!    corner layers interpolated on both sides of the edge, so UV seams
//!    stay seams).
//! 3. Every face with vertices on both sides is split along the plane by
//!    new edges between its on-plane vertices. Convex faces take one cut;
//!    a non-convex face may take several (each between on-plane vertices
//!    next to each other along the cut line, through the face's inside).
//! 4. `clear_inner` deletes the faces behind the plane (against the
//!    normal), `clear_outer` those in front; faces lying in the plane stay.
//! 5. `fill` (with exactly one side cleared) closes each new boundary loop
//!    lying in the plane with a face: one n-gon per loop, or triangles when
//!    loops nest (a cut through a hollow part) or a loop touches itself (a
//!    cut through a saddle point). Parts of the remaining side that only
//!    touch at a point there each get their own copy of that vertex, so
//!    the result stays closed and manifold.
//!
//! The mesh is edited in place: existing handles stay valid (deleted faces
//! become tombstones), new elements are appended.

use super::fill_loops::fill_loops;
use super::loop_cut::{split_edge, split_face};
use crate::handles::{EdgeId, FaceId, HalfEdgeId, VertId};
use crate::math::{cross, dot, length, normalize, scale, sub, Point3, Scalar, Vec3};
use crate::mesh::{Mesh, DEAD, NONE};
use std::fmt;

/// Blender's default Axis Threshold for Bisect (absolute distance).
pub const DEFAULT_BISECT_THRESHOLD: Scalar = 1e-4;

/// Options of [`bisect`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BisectOptions {
    /// Close the cut with faces (only when exactly one side is cleared).
    pub fill: bool,
    /// Delete the faces behind the plane (against the normal).
    pub clear_inner: bool,
    /// Delete the faces in front of the plane (along the normal).
    pub clear_outer: bool,
    /// Vertices closer than this to the plane count as on it (>= 0). A
    /// distance, whatever the size of the mesh: lower it for meshes smaller
    /// than about 0.01.
    pub threshold: Scalar,
}

impl Default for BisectOptions {
    fn default() -> Self {
        BisectOptions {
            fill: false,
            clear_inner: false,
            clear_outer: false,
            threshold: DEFAULT_BISECT_THRESHOLD,
        }
    }
}

/// What [`bisect`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BisectResult {
    /// Vertices created where edges crossed the plane (alive ones), then
    /// those `fill` added: copies of vertices where two parts of the
    /// remaining side touch at a point, and middles of cap edges the mesh
    /// already had.
    pub new_vertices: Vec<VertId>,
    /// Edges created across faces along the plane (alive ones).
    pub cut_edges: Vec<EdgeId>,
    /// Faces made by `fill`.
    pub fill_faces: Vec<FaceId>,
    /// Faces deleted by `clear_inner` / `clear_outer`.
    pub removed_faces: usize,
    /// Faces that cross the plane but could not be split (strongly
    /// non-planar faces); they are deleted with a cleared side.
    pub unsplit_faces: usize,
    /// Cut loops `fill` left open: the ones it could not close without the
    /// cap folding over itself, and `loops_into_holes`.
    pub unfilled_loops: usize,
    /// Of `unfilled_loops`, those left open because they run along the edge
    /// of a hole the mesh already had, or leave the plane.
    pub loops_into_holes: usize,
    /// Caps made without finding out whether they fold: the cut's concave
    /// outlines are too long to check (from about 8,000 to 11,000 vertices on,
    /// depending on the shape, all loops together), or have edges so close
    /// together that rounding hides which side is inside. What counts as
    /// rounding grows with the largest coordinate: a shape 0.02 wide at
    /// height 10,000 can overlap itself without being noticed or counted here.
    pub unchecked_caps: usize,
}

/// Why [`bisect`] refused (the mesh is unchanged).
#[derive(Clone, Debug, PartialEq)]
pub enum BisectError {
    /// The plane normal has zero length or is not finite.
    BadNormal,
    /// The plane point or threshold is not finite (or threshold < 0).
    BadArgument(&'static str),
}

impl fmt::Display for BisectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BisectError::BadNormal => {
                write!(f, "the plane normal must be a non-zero finite vector")
            }
            BisectError::BadArgument(w) => write!(f, "{w} must be finite (threshold >= 0)"),
        }
    }
}

impl std::error::Error for BisectError {}

/// Signed side of every vertex slot: -1 behind, 0 on, 1 in front; plus the
/// distances. Dead slots get 0.
fn sides(mesh: &Mesh, point: Point3, n: Vec3, thr: Scalar) -> (Vec<f64>, Vec<i8>) {
    let n64 = [n[0] as f64, n[1] as f64, n[2] as f64];
    let p64 = [point[0] as f64, point[1] as f64, point[2] as f64];
    let thr = thr as f64;
    let mut d = vec![0.0f64; mesh.v_he.len()];
    let mut s = vec![0i8; mesh.v_he.len()];
    super::util::fill(&mut d, |i| {
        if mesh.v_he[i] == DEAD {
            return 0.0;
        }
        let q = mesh.pos[i];
        (q[0] as f64 - p64[0]) * n64[0]
            + (q[1] as f64 - p64[1]) * n64[1]
            + (q[2] as f64 - p64[2]) * n64[2]
    });
    for (si, &di) in s.iter_mut().zip(&d) {
        *si = if di > thr {
            1
        } else if di < -thr {
            -1
        } else {
            0
        };
    }
    (d, s)
}

/// Cuts `mesh` with the plane through `point` with normal `normal` (see the
/// module docs).
pub fn bisect(
    mesh: &mut Mesh,
    point: Point3,
    normal: Vec3,
    opts: &BisectOptions,
) -> Result<BisectResult, BisectError> {
    if !normal.iter().all(|x| x.is_finite()) || length(normal) <= 1e-20 {
        return Err(BisectError::BadNormal);
    }
    if !point.iter().all(|x| x.is_finite()) {
        return Err(BisectError::BadArgument("point"));
    }
    if !(opts.threshold.is_finite() && opts.threshold >= 0.0) {
        return Err(BisectError::BadArgument("threshold"));
    }
    let n = normalize(normal);
    let (mut d, mut s) = sides(mesh, point, n, opts.threshold);
    let mut res = BisectResult::default();

    // 2. Split crossing edges (edge slots appended by splits join the plane
    //    at their new vertex, so they never cross).
    let ne = mesh.he.len() / 2;
    for e in 0..ne {
        let h = 2 * e as u32;
        let a = mesh.he[h as usize].from;
        if a == DEAD {
            continue;
        }
        let b = mesh.he[h as usize ^ 1].from;
        if s[a as usize] * s[b as usize] >= 0 {
            continue;
        }
        let (da, db) = (d[a as usize], d[b as usize]);
        let t = (da / (da - db)) as Scalar;
        let m = split_edge(mesh, h, t.clamp(0.0, 1.0));
        // Land exactly on the plane (up to rounding).
        let p = mesh.pos[m as usize];
        let off = dot(sub(p, point), n);
        mesh.pos[m as usize] = sub(p, scale(n, off));
        debug_assert_eq!(m as usize, d.len());
        d.push(0.0);
        s.push(0);
        res.new_vertices.push(VertId(m));
    }

    // 3. Split faces with vertices on both sides.
    let mut cut: Vec<u32> = Vec::new();
    let nf = mesh.f_he.len();
    let mut stack: Vec<u32> = Vec::new();
    let mut scratch = Scratch::default();
    for f in 0..nf {
        let h0 = mesh.f_he[f];
        if h0 == DEAD {
            continue;
        }
        // Fast scan: sides and the first two on-plane corners.
        let (mut pos, mut neg, mut zeros) = (false, false, 0u32);
        let mut z = [NONE; 2];
        let mut h = h0;
        loop {
            let v = mesh.he[h as usize].from as usize;
            match s[v] {
                1 => pos = true,
                -1 => neg = true,
                _ => {
                    if (zeros as usize) < 2 {
                        z[zeros as usize] = h;
                    }
                    zeros += 1;
                }
            }
            h = mesh.he[h as usize].next;
            if h == h0 {
                break;
            }
        }
        if !(pos && neg) {
            continue;
        }
        if zeros == 2
            && mesh.he[z[0] as usize].next != z[1]
            && mesh.he[z[1] as usize].next != z[0]
            && try_split(mesh, z[0], z[1], &mut cut).is_some()
        {
            continue;
        }
        stack.clear();
        stack.push(f as u32);
        while let Some(g) = stack.pop() {
            match split_general(mesh, g, &s, n, &mut cut, &mut scratch) {
                Step::Done => {}
                Step::Cut(nf) => {
                    stack.push(g);
                    stack.push(nf);
                }
                Step::Failed => res.unsplit_faces += 1,
            }
        }
    }

    // 4. Clear sides.
    let clearing = opts.clear_inner || opts.clear_outer;
    let mut was_boundary: Vec<bool> = Vec::new();
    if clearing {
        if opts.fill && opts.clear_inner != opts.clear_outer {
            was_boundary = mesh.he.iter().map(|x| x.face == NONE).collect();
        }
        let nf = mesh.f_he.len();
        for f in 0..nf {
            let h0 = mesh.f_he[f];
            if h0 == DEAD {
                continue;
            }
            let (mut pos, mut neg) = (false, false);
            let mut h = h0;
            loop {
                match s[mesh.he[h as usize].from as usize] {
                    1 => pos = true,
                    -1 => neg = true,
                    _ => {}
                }
                h = mesh.he[h as usize].next;
                if h == h0 {
                    break;
                }
            }
            if (opts.clear_outer && pos) || (opts.clear_inner && neg) {
                mesh.delete_face(FaceId(f as u32), true).expect("live face");
                res.removed_faces += 1;
            }
        }
        // Isolated vertices on a cleared side go too.
        for v in 0..mesh.v_he.len() {
            if mesh.v_he[v] == NONE
                && ((opts.clear_outer && s[v] > 0) || (opts.clear_inner && s[v] < 0))
            {
                mesh.delete_isolated_vertex(VertId(v as u32))
                    .expect("isolated vertex");
            }
        }
    }

    // 5. Fill the new boundary loops lying in the plane.
    if opts.fill && clearing && opts.clear_inner != opts.clear_outer {
        let mut seen = vec![false; mesh.he.len()];
        let mut loops: Vec<Vec<VertId>> = Vec::new();
        for h0 in 0..mesh.he.len() {
            let x = mesh.he[h0];
            if x.from == DEAD || x.face != NONE || seen[h0] || was_boundary[h0] {
                continue;
            }
            // A loop running into a hole the mesh already had is left open
            // (filling it would close that old hole too).
            let mut l = Vec::new();
            let (mut on_plane, mut fresh) = (true, true);
            for hh in mesh.loop_halfedges(HalfEdgeId(h0 as u32)) {
                seen[hh.index()] = true;
                fresh &= !was_boundary[hh.index()];
                let v = mesh.from_vertex(hh);
                on_plane &= s[v.index()] == 0;
                l.push(v);
            }
            if on_plane && fresh {
                loops.push(l);
            } else {
                res.loops_into_holes += 1;
            }
        }
        // Remaining side in front (clear_inner): the cap faces backwards.
        let fill_n = if opts.clear_inner { scale(n, -1.0) } else { n };
        let fo = fill_loops(mesh, &loops, fill_n);
        res.fill_faces = fo.faces;
        res.unfilled_loops = fo.unfilled + res.loops_into_holes;
        res.unchecked_caps = fo.unchecked;
        res.new_vertices.extend(fo.new_vertices);
    }

    res.new_vertices.retain(|&v| mesh.is_vertex_alive(v));
    res.cut_edges = cut
        .into_iter()
        .map(|h| EdgeId(h >> 1))
        .filter(|&e| mesh.is_edge_alive(e))
        .collect();
    Ok(res)
}

/// Splits the face of corners `ha`, `hb` (non-adjacent) unless the two
/// vertices already share an edge. Records the new edge.
fn try_split(mesh: &mut Mesh, ha: u32, hb: u32, cut: &mut Vec<u32>) -> Option<u32> {
    let va = VertId(mesh.he[ha as usize].from);
    let vb = VertId(mesh.he[hb as usize].from);
    if mesh.find_halfedge(va, vb).is_some() {
        return None;
    }
    let (e, nf) = split_face(mesh, ha, hb);
    cut.push(e);
    Some(nf)
}

#[derive(Default)]
struct Scratch {
    hs: Vec<u32>,
    p2: Vec<[f64; 2]>,
    zeros: Vec<(f64, usize)>,
}

enum Step {
    /// Nothing (left) to split.
    Done,
    /// Split off this new face.
    Cut(u32),
    /// Mixed but no valid cut found.
    Failed,
}

/// One cut of a face with vertices on both sides: between two on-plane
/// corners next to each other along the cut line, not adjacent in the face,
/// with the chord's midpoint inside the face.
fn split_general(
    mesh: &mut Mesh,
    f: u32,
    s: &[i8],
    n: Vec3,
    cut: &mut Vec<u32>,
    sc: &mut Scratch,
) -> Step {
    sc.hs.clear();
    sc.hs.extend(mesh.face_halfedges(FaceId(f)).map(|h| h.0));
    let k = sc.hs.len();
    let side = |h: u32| s[mesh.he[h as usize].from as usize];
    let pos = sc.hs.iter().any(|&h| side(h) > 0);
    let neg = sc.hs.iter().any(|&h| side(h) < 0);
    if !(pos && neg) {
        return Step::Done;
    }
    let fnrm = mesh.face_newell(FaceId(f));
    let line = cross(n, fnrm);
    if length(line) <= 1e-12 * length(fnrm).max(1e-30) {
        return Step::Failed;
    }
    // 2D frame of the face (drop its dominant axis).
    let ax = if fnrm[0].abs() >= fnrm[1].abs() && fnrm[0].abs() >= fnrm[2].abs() {
        0
    } else if fnrm[1].abs() >= fnrm[2].abs() {
        1
    } else {
        2
    };
    let (iu, iv) = [(1, 2), (2, 0), (0, 1)][ax];
    let p = |h: u32| mesh.pos[mesh.he[h as usize].from as usize];
    sc.p2.clear();
    sc.p2
        .extend(sc.hs.iter().map(|&h| [p(h)[iu] as f64, p(h)[iv] as f64]));
    sc.zeros.clear();
    for (i, &h) in sc.hs.iter().enumerate() {
        if side(h) == 0 {
            sc.zeros.push((dot(p(h), line) as f64, i));
        }
    }
    sc.zeros
        .sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for w in 0..sc.zeros.len().saturating_sub(1) {
        let (i, j) = (sc.zeros[w].1, sc.zeros[w + 1].1);
        if (i + 1) % k == j || (j + 1) % k == i {
            continue;
        }
        let (a, b) = (sc.p2[i], sc.p2[j]);
        if a == b {
            continue;
        }
        let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        if !point_in_polygon(&sc.p2, mid) {
            continue;
        }
        let (ha, hb) = (sc.hs[i], sc.hs[j]);
        if let Some(nf) = try_split(mesh, ha, hb, cut) {
            return Step::Cut(nf);
        }
    }
    Step::Failed
}

/// Even-odd inside test (points on the outline: either way).
pub(super) fn point_in_polygon(poly: &[[f64; 2]], q: [f64; 2]) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > q[1]) != (b[1] > q[1]) {
            let x = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if q[0] < x {
                c = !c;
            }
        }
    }
    c
}

/// Upper bound of the faces [`bisect`] leaves (for the face budget), from
/// one pass over the faces without allocating per face.
pub fn predict_bisect_faces(mesh: &Mesh, point: Point3, normal: Vec3, opts: &BisectOptions) -> u64 {
    if !normal.iter().all(|x| x.is_finite()) || length(normal) <= 1e-20 {
        return mesh.num_faces() as u64;
    }
    let n = normalize(normal);
    let thr = opts.threshold.max(0.0) as f64;
    let side = |v: u32| {
        let q = mesh.pos[v as usize];
        let d = (q[0] as f64 - point[0] as f64) * n[0] as f64
            + (q[1] as f64 - point[1] as f64) * n[1] as f64
            + (q[2] as f64 - point[2] as f64) * n[2] as f64;
        (d > thr) as i8 - (d < -thr) as i8
    };
    let mut faces = 0u64;
    let mut extra = 0u64;
    let mut cut_corners = 0u64;
    for f in mesh.faces() {
        faces += 1;
        let (mut pos, mut neg, mut zc, mut deg, mut cross) = (false, false, 0u64, 0u64, 0u64);
        let mut prev = side(mesh.he[mesh.he[mesh.f_he[f.index()] as usize].prev as usize].from);
        for h in mesh.face_halfedges(f) {
            let sv = side(mesh.he[h.index()].from);
            pos |= sv > 0;
            neg |= sv < 0;
            deg += 1;
            cross += (sv * prev < 0) as u64;
            // On-plane corners and crossing edges: the cut's end points.
            zc += (sv == 0) as u64 + (sv * prev < 0) as u64;
            prev = sv;
        }
        cut_corners += zc;
        if pos && neg {
            // Non-crossing cuts split an m-gon into at most m - 2 pieces
            // (m: corners after the crossing edges are split).
            extra += (deg + cross).saturating_sub(3).max(1);
        }
    }
    let fill = if opts.fill { cut_corners } else { 0 };
    faces.saturating_add(extra).saturating_add(fill)
}

#[cfg(test)]
mod tests;
