//! Wireframe: turns every edge of the faces into a thin strut.
//!
//! The construction (matched to Blender's Wireframe modifier by its
//! documented options and by comparing outputs, never its source):
//!
//! - every vertex `v` that has a face gets two shell vertices on its
//!   (angle-weighted) normal `n_v`, `v + n_v·h·(o + 1)` ("top") and
//!   `v + n_v·h·(o − 1)` ("bottom"), where `h` is half the thickness and `o`
//!   the offset in `[-1, 1]` (0 centres the struts on the surface, 1 puts
//!   them outside, −1 inside);
//! - every face corner gets one vertex inside its face: `v + n_v·h·o` plus
//!   an inset of length `h` towards the face's interior, perpendicular to
//!   the corner's two edges (with `even_thickness`, the point at distance
//!   `h` from both edges, but at most [`MAX_EVEN_INSET`] times `h` from
//!   the corner on corners sharper than about 11.5 degrees; otherwise `h`
//!   along the corner's bisector);
//! - every face edge `a → b` with corner vertices `c_a`, `c_b` gives two
//!   quads, `[c_a, c_b, bottom_b, bottom_a]` and `[c_b, c_a, top_a, top_b]`,
//!   so each edge between two faces becomes a closed four-sided tube;
//! - with `boundary`, every boundary edge also gets an outer vertex per end
//!   (the corner rule applied outside the mesh, with the vertex normal) and
//!   the same two quads, which closes the tubes along open borders;
//! - with `relative_thickness`, `h` at each vertex is scaled by the mean
//!   length of its edges.
//!
//! Faces: `2 × corners + 2 × boundary edges` (with `boundary`), plus the
//! input faces when `replace_original` is off. On a closed mesh every edge
//! has two corners on each side, so that is 4 quads per edge. Vertices:
//! `2 × vertices + corners (+ boundary corners)`, plus the input's when it
//! is kept. Loose vertices and edges (no face) are dropped. Zero-area faces
//! still make their struts (flat ones: their corner vertices sit on the
//! vertex), so the counts hold. Vertex layers and skin weights follow each
//! new vertex's input vertex; corner layers (UVs) are read from the source
//! face at each new vertex's position; face layers (materials) from the
//! source face.

use crate::math::{add, cross, dot, length, normalize, scale, sub, Vec3};
use crate::mesh::Mesh;
use crate::ops::bevel::assemble::Out;
use crate::{FaceId, HalfEdgeId, Remap, VertId};

/// Wireframe options (Blender's Wireframe modifier).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireframeOptions {
    /// Strut thickness (> 0).
    pub thickness: f32,
    /// Strut placement in `[-1, 1]`: 0 centred on the surface, 1 outside,
    /// −1 inside.
    pub offset: f32,
    /// Keep the strut width at sharp face corners.
    pub even_thickness: bool,
    /// Scale the thickness at each vertex by the mean length of its edges.
    pub relative_thickness: bool,
    /// Drop the input faces (true) or keep them with the struts.
    pub replace_original: bool,
    /// Close the struts along open borders.
    pub boundary: bool,
}

impl Default for WireframeOptions {
    /// Blender's defaults: thickness 0.02, offset 0, even, replace, no
    /// boundary.
    fn default() -> Self {
        WireframeOptions {
            thickness: 0.02,
            offset: 0.0,
            even_thickness: true,
            relative_thickness: false,
            replace_original: true,
            boundary: false,
        }
    }
}

/// What [`wireframe`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WireframeResult {
    /// Strut faces made.
    pub strut_faces: usize,
    /// Set when the input had tombstones and was compacted first.
    pub remap: Option<Remap>,
}

/// Why [`wireframe`] refused.
#[derive(Clone, Debug, PartialEq)]
pub enum WireframeError {
    /// `thickness` is not a finite number > 0.
    BadThickness(f32),
    /// `offset` is outside `[-1, 1]` or not finite.
    BadOffset(f32),
    /// The rebuild failed (a bug; the mesh is unchanged).
    Internal(String),
}

impl std::fmt::Display for WireframeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WireframeError::BadThickness(t) => {
                write!(f, "wireframe thickness {t} must be a finite number > 0")
            }
            WireframeError::BadOffset(o) => write!(f, "wireframe offset {o} must be in [-1, 1]"),
            WireframeError::Internal(e) => write!(f, "wireframe failed: {e}"),
        }
    }
}

impl std::error::Error for WireframeError {}

/// Boundary edges of `m`: edges with a face on exactly one side.
fn boundary_edges(m: &Mesh) -> usize {
    m.edges()
        .filter(|e| {
            let (a, b) = (e.halfedge(0), e.halfedge(1));
            m.is_boundary_halfedge(a) != m.is_boundary_halfedge(b)
        })
        .count()
}

/// Output face count of [`wireframe`] on `m`, exactly: twice the face
/// corners, plus twice the boundary edges with `boundary`, plus the input
/// faces unless `replace_original`.
pub fn predict_wireframe_faces(m: &Mesh, boundary: bool, replace_original: bool) -> usize {
    let corners: usize = m.faces().map(|f| m.face_degree(f)).sum();
    let mut n = corners.saturating_mul(2);
    if boundary {
        n = n.saturating_add(boundary_edges(m).saturating_mul(2));
    }
    if !replace_original {
        n = n.saturating_add(m.num_faces());
    }
    n
}

/// The longest even-thickness inset, in units of the half thickness: the
/// even inset of a corner of angle `a` is `1 / sin(a / 2)`, which would
/// reach thousands near a hairpin. 10 caps corners sharper than about
/// 11.5 degrees and leaves every other corner exact.
pub const MAX_EVEN_INSET: f32 = 10.0;

/// The unit direction of half-edge `h` (zero if it has no length).
fn dir(m: &Mesh, h: HalfEdgeId) -> Vec3 {
    normalize(sub(
        m.position(m.to_vertex(h)),
        m.position(m.from_vertex(h)),
    ))
}

/// The inset of a corner whose incoming and outgoing edges run along the
/// unit directions `d_in` and `d_out`, in the plane normal to `n`: towards
/// the side `n × d` points to. Even: the point at distance 1 from both
/// edge lines; otherwise the unit bisector.
fn inset(n: Vec3, d_in: Vec3, d_out: Vec3, even: bool) -> Vec3 {
    let p1 = normalize(cross(n, d_in));
    let p2 = normalize(cross(n, d_out));
    let s = add(p1, p2);
    if even {
        // Length sqrt(2 / c): it grows without bound as the corner closes
        // into a hairpin, so it is capped at MAX_EVEN_INSET along the
        // bisector (corners sharper than about 11.5 degrees).
        let c = 1.0 + dot(p1, p2);
        let u = normalize(s);
        if u != [0.0; 3] {
            if c * MAX_EVEN_INSET * MAX_EVEN_INSET > 2.0 {
                return scale(s, 1.0 / c);
            }
            return scale(u, MAX_EVEN_INSET);
        }
    } else {
        let u = normalize(s);
        if u != [0.0; 3] {
            return u;
        }
    }
    // An exact fold-back (d_out = -d_in, so p2 = -p1 and s = 0; or a
    // zero-area face, where p1 = p2 = 0): no bisector exists, so the inset
    // goes to the first edge's side at length 1 (or nowhere).
    p1
}

/// Turns `mesh` into struts along its face edges (see the module docs).
/// Loose vertices and edges without faces are dropped.
pub fn wireframe(
    mesh: &mut Mesh,
    opts: &WireframeOptions,
) -> Result<WireframeResult, WireframeError> {
    let t = opts.thickness;
    if !(t.is_finite() && t > 0.0) {
        return Err(WireframeError::BadThickness(t));
    }
    if !(opts.offset.is_finite() && (-1.0..=1.0).contains(&opts.offset)) {
        return Err(WireframeError::BadOffset(opts.offset));
    }
    let mut res = WireframeResult::default();
    if mesh.num_faces() == 0 {
        return Ok(res);
    }
    if mesh.has_garbage() {
        res.remap = Some(mesh.compact());
    }
    let m: &Mesh = mesh;
    let nv = m.vertex_slots();
    let nh = m.halfedge_slots();
    let normals = m.vertex_normals();
    let fnorm = m.face_normals();
    let o = opts.offset;
    // Half the thickness per vertex.
    let half: Vec<f32> = (0..nv)
        .map(|v| {
            if !opts.relative_thickness {
                return t * 0.5;
            }
            let v = VertId(v as u32);
            let (mut s, mut k) = (0.0f32, 0u32);
            for h in m.vertex_outgoing(v) {
                s += length(sub(m.position(m.to_vertex(h)), m.position(v)));
                k += 1;
            }
            if k == 0 {
                t * 0.5
            } else {
                t * 0.5 * s / k as f32
            }
        })
        .collect();
    let mut used = vec![false; nv];
    for f in m.faces() {
        for v in m.face_vertices(f) {
            used[v.index()] = true;
        }
    }
    let mut out = Out::new(m);
    let faces: Vec<FaceId> = m.faces().collect();
    let mut verts = Vec::new();
    let mut src = Vec::new();
    if !opts.replace_original {
        for &f in &faces {
            verts.clear();
            src.clear();
            for h in m.face_halfedges(f) {
                verts.push(m.from_vertex(h).0);
                src.push(h.0);
            }
            out.push_face_copy(&verts, &src, f.0);
        }
    }
    // Shell vertices: top and bottom per used vertex. Replacing, the
    // input's slot becomes the top one (its layers copy exactly).
    let mut top = vec![u32::MAX; nv];
    let mut bot = vec![u32::MAX; nv];
    for v in 0..nv {
        if !used[v] {
            if opts.replace_original {
                out.removed[v] = true;
            }
            continue;
        }
        let p = m.pos[v];
        let (pt, pb) = (
            add(p, scale(normals[v], half[v] * (o + 1.0))),
            add(p, scale(normals[v], half[v] * (o - 1.0))),
        );
        if opts.replace_original {
            out.pos[v] = pt;
            top[v] = v as u32;
        } else {
            top[v] = out.add_vertex(pt, &[(v as u32, 1.0)]);
        }
        bot[v] = out.add_vertex(pb, &[(v as u32, 1.0)]);
    }
    // One vertex per corner (by the half-edge leaving it), and per
    // boundary corner (by the boundary half-edge leaving it).
    let mut corner = vec![u32::MAX; nh];
    let mid = |v: usize| add(m.pos[v], scale(normals[v], half[v] * o));
    for &f in &faces {
        let n = fnorm[f.index()];
        for h in m.face_halfedges(f) {
            let v = m.from_vertex(h).index();
            let d = inset(n, dir(m, m.prev(h)), dir(m, h), opts.even_thickness);
            corner[h.index()] = out.add_vertex(add(mid(v), scale(d, half[v])), &[(v as u32, 1.0)]);
        }
    }
    // Boundary half-edges (no face, a face on the other side).
    let bnd: Vec<HalfEdgeId> = if opts.boundary {
        m.halfedges()
            .filter(|&h| m.is_boundary_halfedge(h) && !m.is_boundary_halfedge(m.twin(h)))
            .collect()
    } else {
        Vec::new()
    };
    for &h in &bnd {
        let v = m.from_vertex(h).index();
        let d = inset(
            normals[v],
            dir(m, m.prev(h)),
            dir(m, h),
            opts.even_thickness,
        );
        corner[h.index()] = out.add_vertex(add(mid(v), scale(d, half[v])), &[(v as u32, 1.0)]);
    }
    let mut struts = 0usize;
    for &f in &faces {
        for h in m.face_halfedges(f) {
            let hn = m.next(h);
            let (a, b) = (m.from_vertex(h).index(), m.from_vertex(hn).index());
            let (ca, cb) = (corner[h.index()], corner[hn.index()]);
            out.push_face(&[ca, cb, bot[b], bot[a]], &[h.0, hn.0, hn.0, h.0], f.0);
            out.push_face(&[cb, ca, top[a], top[b]], &[hn.0, h.0, h.0, hn.0], f.0);
            struts += 2;
        }
    }
    for &h in &bnd {
        let hn = m.next(h);
        let (a, b) = (m.from_vertex(h).index(), m.from_vertex(hn).index());
        let (oa, ob) = (corner[h.index()], corner[hn.index()]);
        // The face across: its half-edge b -> a, and the one leaving a.
        let ht = m.twin(h);
        let f = m.face(ht).map_or(0, |f| f.0);
        let ha = m.next(ht);
        if oa == u32::MAX || ob == u32::MAX {
            continue;
        }
        out.push_face(&[oa, ob, bot[b], bot[a]], &[ha.0, ht.0, ht.0, ha.0], f);
        out.push_face(&[ob, oa, top[a], top[b]], &[ht.0, ha.0, ha.0, ht.0], f);
        struts += 2;
    }
    let keep = if opts.replace_original {
        0
    } else {
        faces.len()
    };
    let (nm, _) = out.finish(false, keep).map_err(WireframeError::Internal)?;
    *mesh = nm;
    res.strut_faces = struts;
    Ok(res)
}

#[cfg(test)]
mod tests;
