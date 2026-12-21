//! Exact 3D convex hull (Quickhull).
//!
//! [`convex_hull`] returns the convex hull of a point cloud as a closed,
//! manifold, consistently oriented triangle [`Mesh`] (face normals point
//! outwards). The algorithm is Quickhull (C. B. Barber, D. P. Dobkin and
//! H. Huhdanpaa, "The Quickhull algorithm for convex hulls", ACM Transactions
//! on Mathematical Software 22(4), 1996):
//!
//! 1. An initial tetrahedron from the extreme points (min/max per axis, the
//!    point farthest from their line, the point farthest from that plane).
//! 2. Every other point goes into the *outside set* of the first face it is
//!    strictly outside of; points outside no face are interior and dropped.
//! 3. While some face has a non-empty outside set, its farthest point (the
//!    *eye*) is added: the faces it sees are found by a breadth-first search
//!    over face adjacency, their boundary (the *horizon*, a closed edge loop)
//!    is coned to the eye, and the outside points of the removed faces are
//!    reassigned to the new faces only.
//!
//! **Exactness.** Every visibility decision uses the sign of Shewchuk's
//! adaptive-precision `orient3d` predicate (the `robust` crate), on the input
//! coordinates converted exactly from `f32` to `f64`. A point is *outside* a
//! face only when it is strictly on the outer side of the face's plane, so
//! points exactly on a plane (coplanar points on a flat side, collinear points
//! on an edge, duplicates) never create sliver faces and the hull stays
//! convex. Plain `f64` distances are used only to choose which outside point
//! to add next. A final exact pass checks that every hull vertex touches at
//! least three distinct face planes (a true corner); if a point that lies on
//! a flat side or an edge was added along the way, the hull is recomputed from
//! the true corners alone, so the output never has a vertex in the middle of a
//! side or an edge. Adjacent coplanar triangles are kept (a square side is two
//! triangles).
//!
//! **Determinism.** No hashing, no threads: ties are broken by the lowest
//! input index, output vertices are sorted by input index and triangles are
//! sorted canonically, so results are bit-identical across runs and platforms.

use crate::handles::VertId;
use crate::math::Point3;
use crate::mesh::Mesh;
use robust::{orient2d, orient3d, Coord, Coord3D};
use std::fmt;

/// The result of [`convex_hull`] / [`convex_hull_mesh_vertices`].
#[derive(Clone, Debug)]
pub struct HullResult {
    /// The hull: a closed, manifold triangle mesh with outward normals,
    /// holding only the hull's corner points (each once).
    pub mesh: Mesh,
    /// For each output vertex slot `i`, the input it came from: an index into
    /// the input points for [`convex_hull`] (output vertex `i` is at
    /// `points[hull_vertices[i]]`), or a vertex slot id of the source mesh for
    /// [`convex_hull_mesh_vertices`]. Sorted ascending; among exact duplicate
    /// points the lowest index is used.
    pub hull_vertices: Vec<u32>,
    /// Number of input points that are not output vertices: interior points,
    /// points on a flat side or an edge of the hull, and duplicates.
    pub interior_points: usize,
}

/// Why [`convex_hull`] could not build a hull.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HullError {
    /// Fewer than 4 input points.
    TooFewPoints {
        /// Number of points given.
        points: usize,
    },
    /// The points do not span 3D space, so the hull has no volume.
    Degenerate {
        /// `"coincident"` (all points equal), `"collinear"` (all on one
        /// line) or `"coplanar"` (all on one plane).
        kind: &'static str,
    },
    /// A point has a NaN or infinite coordinate.
    NonFinite {
        /// Index of the first such point.
        index: usize,
    },
}

impl fmt::Display for HullError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HullError::TooFewPoints { points } => {
                write!(f, "convex hull needs at least 4 points, got {points}")
            }
            HullError::Degenerate { kind } => {
                write!(f, "convex hull is degenerate: the points are {kind}")
            }
            HullError::NonFinite { index } => {
                write!(f, "point {index} has a non-finite coordinate")
            }
        }
    }
}

impl std::error::Error for HullError {}

/// Exact convex hull of `points` (Quickhull with exact `orient3d`; see the
/// [module docs](self)).
///
/// Returns a closed, manifold triangle mesh whose vertices are the hull's
/// corner points in ascending input order, with triangles counter-clockwise
/// seen from outside. Interior points, points on a flat side or an edge of
/// the hull, and duplicates are left out.
///
/// # Errors
///
/// [`HullError::NonFinite`] for a NaN or infinite coordinate,
/// [`HullError::TooFewPoints`] for fewer than 4 points, and
/// [`HullError::Degenerate`] when the points are all coincident, collinear or
/// coplanar.
pub fn convex_hull(points: &[Point3]) -> Result<HullResult, HullError> {
    if let Some(index) = points.iter().position(|p| !p.iter().all(|c| c.is_finite())) {
        return Err(HullError::NonFinite { index });
    }
    if points.len() < 4 {
        return Err(HullError::TooFewPoints {
            points: points.len(),
        });
    }
    let pts: Vec<[f64; 3]> = points
        .iter()
        .map(|p| [p[0] as f64, p[1] as f64, p[2] as f64])
        .collect();
    let all: Vec<u32> = (0..points.len() as u32).collect();
    let mut tris = quickhull(&pts, &all)?;
    if let Some(corners) = non_corner_cleanup(&pts, &tris) {
        // A point on a flat side or an edge became a vertex: redo the hull on
        // the true corners only (they are all strictly extreme).
        tris = quickhull(&pts, &corners)?;
    }

    let mut hull_vertices: Vec<u32> = tris.iter().flatten().copied().collect();
    hull_vertices.sort_unstable();
    hull_vertices.dedup();
    let slot = |i: u32| -> u32 {
        hull_vertices
            .binary_search(&i)
            .expect("triangle corner is a hull vertex") as u32
    };
    let mut triangles: Vec<[u32; 3]> = tris
        .iter()
        .map(|t| {
            let s = [slot(t[0]), slot(t[1]), slot(t[2])];
            // Rotate (keeping the winding) so the smallest index is first.
            if s[1] < s[0] && s[1] < s[2] {
                [s[1], s[2], s[0]]
            } else if s[2] < s[0] && s[2] < s[1] {
                [s[2], s[0], s[1]]
            } else {
                s
            }
        })
        .collect();
    triangles.sort_unstable();
    let positions: Vec<Point3> = hull_vertices.iter().map(|&i| points[i as usize]).collect();
    let mesh = Mesh::from_polygons(&positions, &triangles)
        .expect("hull triangles index valid, finite positions");
    let interior_points = points.len() - hull_vertices.len();
    Ok(HullResult {
        mesh,
        hull_vertices,
        interior_points,
    })
}

/// Convex hull of some vertices of `mesh`: the given vertices, or every live
/// vertex when `vertices` is `None`. Dead or out-of-range vertex ids in the
/// list are skipped; a vertex listed twice counts once.
///
/// [`HullResult::hull_vertices`] holds vertex slot ids of `mesh` (`VertId::raw`)
/// and [`HullResult::interior_points`] counts the gathered vertices that are
/// not hull vertices.
///
/// # Errors
///
/// As [`convex_hull`], counting the gathered vertices.
pub fn convex_hull_mesh_vertices(
    mesh: &Mesh,
    vertices: Option<&[VertId]>,
) -> Result<HullResult, HullError> {
    let ids: Vec<VertId> = match vertices {
        Some(list) => {
            let mut ids: Vec<VertId> = list
                .iter()
                .copied()
                .filter(|&v| mesh.is_vertex_alive(v))
                .collect();
            ids.sort_unstable_by_key(|v| v.raw());
            ids.dedup();
            ids
        }
        None => mesh.vertices().collect(),
    };
    let positions: Vec<Point3> = ids.iter().map(|&v| mesh.position(v)).collect();
    let mut result = convex_hull(&positions)?;
    for h in &mut result.hull_vertices {
        *h = ids[*h as usize].raw();
    }
    Ok(result)
}

const NONE: u32 = u32::MAX;

/// One hull triangle during construction.
struct Face {
    /// Point indices, counter-clockwise seen from outside.
    v: [u32; 3],
    /// Neighbouring face across edge `k` = (`v[k]`, `v[(k + 1) % 3]`).
    adj: [u32; 3],
    /// Unnormalised outward normal (`f64`, only for picking the farthest point).
    normal: [f64; 3],
    alive: bool,
    /// Visibility test stamp (the iteration that last tested this face).
    stamp: u32,
    visible: bool,
    /// Points strictly outside this face (and assigned to it).
    outside: Vec<u32>,
    /// Farthest outside point and its (unnormalised) distance.
    far: u32,
    far_dist: f64,
}

#[inline]
fn c3(p: &[f64; 3]) -> Coord3D<f64> {
    Coord3D {
        x: p[0],
        y: p[1],
        z: p[2],
    }
}

/// Exact orientation: negative when `d` is strictly above the plane of
/// (`a`, `b`, `c`), seen counter-clockwise from above; zero when coplanar.
#[inline]
fn orient(a: &[f64; 3], b: &[f64; 3], c: &[f64; 3], d: &[f64; 3]) -> f64 {
    orient3d(c3(a), c3(b), c3(c), c3(d))
}

#[inline]
fn sub(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn cross(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn dot(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Exactly collinear: all three axis projections have zero 2D orientation.
fn collinear(a: &[f64; 3], b: &[f64; 3], c: &[f64; 3]) -> bool {
    let proj = |p: &[f64; 3], i: usize, j: usize| Coord { x: p[i], y: p[j] };
    [(0, 1), (1, 2), (2, 0)]
        .iter()
        .all(|&(i, j)| orient2d(proj(a, i, j), proj(b, i, j), proj(c, i, j)) == 0.0)
}

impl Face {
    fn new(pts: &[[f64; 3]], v: [u32; 3]) -> Face {
        let a = &pts[v[0] as usize];
        let b = &pts[v[1] as usize];
        let c = &pts[v[2] as usize];
        Face {
            v,
            adj: [NONE; 3],
            normal: cross(&sub(b, a), &sub(c, a)),
            alive: true,
            stamp: 0,
            visible: false,
            outside: Vec::new(),
            far: NONE,
            far_dist: f64::NEG_INFINITY,
        }
    }

    /// `q` strictly outside (exact).
    #[inline]
    fn sees(&self, pts: &[[f64; 3]], q: u32) -> bool {
        orient(
            &pts[self.v[0] as usize],
            &pts[self.v[1] as usize],
            &pts[self.v[2] as usize],
            &pts[q as usize],
        ) < 0.0
    }

    /// Adds `q` (known to be strictly outside) to the outside set.
    #[inline]
    fn push(&mut self, pts: &[[f64; 3]], q: u32) {
        let d = dot(
            &self.normal,
            &sub(&pts[q as usize], &pts[self.v[0] as usize]),
        );
        if d > self.far_dist || (d == self.far_dist && q < self.far) {
            self.far_dist = d;
            self.far = q;
        }
        self.outside.push(q);
    }
}

/// Initial tetrahedron from `cand` (sorted ascending), or the degeneracy kind.
#[allow(clippy::needless_range_loop)]
fn simplex(pts: &[[f64; 3]], cand: &[u32]) -> Result<[u32; 4], HullError> {
    let p = |i: u32| &pts[i as usize];
    // Min / max per axis; strict comparisons keep the lowest index on ties.
    let mut ext = [cand[0]; 6];
    for &i in cand {
        let q = p(i);
        for axis in 0..3 {
            if q[axis] < p(ext[2 * axis])[axis] {
                ext[2 * axis] = i;
            }
            if q[axis] > p(ext[2 * axis + 1])[axis] {
                ext[2 * axis + 1] = i;
            }
        }
    }
    if (0..3).all(|axis| p(ext[2 * axis])[axis] == p(ext[2 * axis + 1])[axis]) {
        return Err(HullError::Degenerate { kind: "coincident" });
    }
    let (mut i0, mut i1, mut best) = (ext[0], ext[1], -1.0f64);
    for (k, &a) in ext.iter().enumerate() {
        for &b in &ext[k + 1..] {
            let d = sub(p(a), p(b));
            let d2 = dot(&d, &d);
            if d2 > best {
                best = d2;
                (i0, i1) = (a.min(b), a.max(b));
            }
        }
    }
    let (a, b) = (p(i0), p(i1));
    let ab = sub(b, a);

    // Farthest from the line a-b, checked exactly.
    let mut i2 = NONE;
    let mut best = -1.0f64;
    for &i in cand {
        let c = cross(&sub(p(i), a), &ab);
        let d2 = dot(&c, &c);
        if d2 > best {
            best = d2;
            i2 = i;
        }
    }
    if collinear(a, b, p(i2)) {
        i2 = cand
            .iter()
            .copied()
            .find(|&i| !collinear(a, b, p(i)))
            .ok_or(HullError::Degenerate { kind: "collinear" })?;
    }
    let c = p(i2);

    // Farthest from the plane a-b-c, checked exactly.
    let n = cross(&ab, &sub(c, a));
    let mut i3 = NONE;
    let mut best = -1.0f64;
    for &i in cand {
        let d = dot(&n, &sub(p(i), a)).abs();
        if d > best {
            best = d;
            i3 = i;
        }
    }
    if orient(a, b, c, p(i3)) == 0.0 {
        i3 = cand
            .iter()
            .copied()
            .find(|&i| orient(a, b, c, p(i)) != 0.0)
            .ok_or(HullError::Degenerate { kind: "coplanar" })?;
    }
    Ok([i0, i1, i2, i3])
}

/// Quickhull over the points `cand` (sorted ascending). Returns the hull's
/// triangles as point indices, counter-clockwise seen from outside.
#[allow(clippy::needless_range_loop)]
fn quickhull(pts: &[[f64; 3]], cand: &[u32]) -> Result<Vec<[u32; 3]>, HullError> {
    let [a, b, c, d] = simplex(pts, cand)?;
    // Orient so (a, b, c) is counter-clockwise from outside: d below it.
    let (b, c) = if orient(
        &pts[a as usize],
        &pts[b as usize],
        &pts[c as usize],
        &pts[d as usize],
    ) > 0.0
    {
        (b, c)
    } else {
        (c, b)
    };
    let mut faces: Vec<Face> = [[a, b, c], [a, d, b], [b, d, c], [c, d, a]]
        .iter()
        .map(|&v| Face::new(pts, v))
        .collect();
    // Tetrahedron adjacency: the face holding the reversed edge.
    for f in 0..4 {
        for k in 0..3 {
            let (u, w) = (faces[f].v[k], faces[f].v[(k + 1) % 3]);
            let g = (0..4)
                .find(|&g| (0..3).any(|j| faces[g].v[j] == w && faces[g].v[(j + 1) % 3] == u))
                .expect("tetrahedron is closed");
            faces[f].adj[k] = g as u32;
        }
    }
    for &q in cand {
        if let Some(f) = faces.iter_mut().find(|f| f.sees(pts, q)) {
            f.push(pts, q);
        }
    }

    let mut iter = 0u32;
    let mut visible: Vec<u32> = Vec::new();
    let mut horizon: Vec<(u32, usize)> = Vec::new();
    let mut starts: Vec<(u32, u32)> = Vec::new();
    let mut orphans: Vec<u32> = Vec::new();
    let mut cur = 0usize;
    while cur < faces.len() {
        if !faces[cur].alive || faces[cur].outside.is_empty() {
            cur += 1;
            continue;
        }
        iter += 1;
        let eye = faces[cur].far;
        let e = pts[eye as usize];

        // Visible region: BFS over adjacency, strict orient3d.
        visible.clear();
        horizon.clear();
        faces[cur].stamp = iter;
        faces[cur].visible = true;
        visible.push(cur as u32);
        let mut k = 0;
        while k < visible.len() {
            let f = visible[k] as usize;
            k += 1;
            for edge in 0..3 {
                let g = faces[f].adj[edge] as usize;
                if faces[g].stamp != iter {
                    faces[g].stamp = iter;
                    let fg = &faces[g];
                    let vis = orient(
                        &pts[fg.v[0] as usize],
                        &pts[fg.v[1] as usize],
                        &pts[fg.v[2] as usize],
                        &e,
                    ) < 0.0;
                    faces[g].visible = vis;
                    if vis {
                        visible.push(g as u32);
                    }
                }
                if !faces[g].visible {
                    horizon.push((f as u32, edge));
                }
            }
        }

        // Cone the horizon to the eye: new face (u, w, eye) per horizon edge.
        let first_new = faces.len();
        starts.clear();
        for &(f, edge) in &horizon {
            let fv = faces[f as usize].v;
            let (u, w) = (fv[edge], fv[(edge + 1) % 3]);
            let n = faces[f as usize].adj[edge];
            let id = faces.len() as u32;
            let mut nf = Face::new(pts, [u, w, eye]);
            nf.adj[0] = n;
            faces.push(nf);
            let nb = &mut faces[n as usize];
            let j = (0..3)
                .find(|&j| nb.v[j] == w && nb.v[(j + 1) % 3] == u)
                .expect("horizon neighbour holds the reversed edge");
            nb.adj[j] = id;
            starts.push((u, id));
        }
        starts.sort_unstable();
        for id in first_new..faces.len() {
            let w = faces[id].v[1];
            let s = starts
                .binary_search_by_key(&w, |&(u, _)| u)
                .expect("horizon is a closed loop");
            let next = starts[s].1;
            faces[id].adj[1] = next;
            faces[next as usize].adj[2] = id as u32;
        }

        // Retire the visible faces; reassign their outside points.
        orphans.clear();
        for &f in &visible {
            let face = &mut faces[f as usize];
            face.alive = false;
            // Take (not append) so the dead face frees its buffer.
            orphans.extend_from_slice(&std::mem::take(&mut face.outside));
        }
        for &q in &orphans {
            if q == eye {
                continue;
            }
            if let Some(f) = faces[first_new..].iter_mut().find(|f| f.sees(pts, q)) {
                f.push(pts, q);
            }
        }
        cur += 1;
    }
    Ok(faces.iter().filter(|f| f.alive).map(|f| f.v).collect())
}

/// Exact corner check: a hull vertex is a true corner when its triangles lie
/// in at least three distinct planes (one plane: inside a flat side; two:
/// inside an edge). Returns the corners (sorted) when some vertex is not one,
/// `None` when every vertex is a corner.
fn non_corner_cleanup(pts: &[[f64; 3]], tris: &[[u32; 3]]) -> Option<Vec<u32>> {
    let coplanar = |t: &[u32; 3], s: &[u32; 3]| {
        s.iter().all(|&q| {
            orient(
                &pts[t[0] as usize],
                &pts[t[1] as usize],
                &pts[t[2] as usize],
                &pts[q as usize],
            ) == 0.0
        })
    };
    // Per vertex: (vertex, triangle index), sorted by vertex.
    let mut inc: Vec<(u32, u32)> = tris
        .iter()
        .enumerate()
        .flat_map(|(t, v)| v.iter().map(move |&q| (q, t as u32)))
        .collect();
    inc.sort_unstable();
    let mut corners = Vec::new();
    let mut all = true;
    for group in inc.chunk_by(|x, y| x.0 == y.0) {
        let t1 = &tris[group[0].1 as usize];
        let mut t2: Option<&[u32; 3]> = None;
        let mut corner = false;
        for &(_, t) in &group[1..] {
            let s = &tris[t as usize];
            if coplanar(t1, s) {
                continue;
            }
            match t2 {
                None => t2 = Some(s),
                Some(t2) if !coplanar(t2, s) => {
                    corner = true;
                    break;
                }
                Some(_) => {}
            }
        }
        if corner {
            corners.push(group[0].0);
        } else {
            all = false;
        }
    }
    (!all).then_some(corners)
}

#[cfg(test)]
mod tests;
