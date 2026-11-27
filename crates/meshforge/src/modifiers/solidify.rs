//! Solidify: gives a surface thickness.
//!
//! Every vertex gets a twin moved against its (angle-weighted) normal by the
//! thickness; the twins form an inner shell with reversed faces, and each
//! boundary edge gets a rim quad joining the two shells. `offset` in
//! `[-1, 1]` places the shell: `-1` (default) keeps the input surface where
//! it is and grows inwards, `1` grows outwards, `0` is centred. With
//! `even_thickness` the offset of each vertex is divided by the cosine
//! between its normal and its faces' normals, so walls keep their thickness
//! at corners. Layers and skin weights are copied to the twins.

use crate::math::{add, dot, scale, Vec3};
use crate::mesh::Mesh;
use crate::ops::bevel::assemble::Out;
use crate::{FaceId, Remap, VertId};

/// Solidify options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolidifyOptions {
    /// Wall thickness (> 0; 0 is a no-op).
    pub thickness: f32,
    /// Shell placement in `[-1, 1]`; see the module docs.
    pub offset: f32,
    /// Keep the wall thickness at corners.
    pub even_thickness: bool,
    /// Add rim quads along boundary edges.
    pub fill_rim: bool,
}

impl Default for SolidifyOptions {
    fn default() -> Self {
        SolidifyOptions {
            thickness: 0.1,
            offset: -1.0,
            even_thickness: false,
            fill_rim: true,
        }
    }
}

/// What [`solidify`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SolidifyResult {
    /// Inner shell faces (one per input face, same order).
    pub shell_faces: Vec<FaceId>,
    /// Rim quads along boundary edges.
    pub rim_faces: Vec<FaceId>,
    /// Inner shell vertices (one per used input vertex).
    pub shell_vertices: Vec<VertId>,
    /// Set when the input had tombstones and was compacted first.
    pub remap: Option<Remap>,
}

/// Why [`solidify`] refused.
#[derive(Clone, Debug, PartialEq)]
pub enum SolidifyError {
    /// `thickness` is negative or not finite.
    BadThickness(f32),
    /// `offset` is outside `[-1, 1]` or not finite.
    BadOffset(f32),
    /// The rebuild failed (a bug; the mesh is unchanged).
    Internal(String),
}

impl std::fmt::Display for SolidifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SolidifyError::BadThickness(t) => {
                write!(f, "solidify thickness {t} must be finite and >= 0")
            }
            SolidifyError::BadOffset(o) => write!(f, "solidify offset {o} must be in [-1, 1]"),
            SolidifyError::Internal(e) => write!(f, "solidify failed: {e}"),
        }
    }
}

impl std::error::Error for SolidifyError {}

/// Output face count of a solidify over a mesh with `faces` faces and
/// `boundary_edges` boundary edges.
pub fn predict_solidify_faces(faces: usize, boundary_edges: usize, fill_rim: bool) -> usize {
    faces
        .saturating_mul(2)
        .saturating_add(if fill_rim { boundary_edges } else { 0 })
}

/// Solidifies `mesh`. Input faces keep their ids (the outer shell); the inner
/// shell and rim are appended.
pub fn solidify(mesh: &mut Mesh, opts: &SolidifyOptions) -> Result<SolidifyResult, SolidifyError> {
    let t = opts.thickness;
    if !(t.is_finite() && t >= 0.0) {
        return Err(SolidifyError::BadThickness(t));
    }
    if !(opts.offset.is_finite() && (-1.0..=1.0).contains(&opts.offset)) {
        return Err(SolidifyError::BadOffset(opts.offset));
    }
    let mut res = SolidifyResult::default();
    if t == 0.0 || mesh.num_faces() == 0 {
        return Ok(res);
    }
    if mesh.has_garbage() {
        res.remap = Some(mesh.compact());
    }
    let m: &Mesh = mesh;
    let nv = m.vertex_slots();
    let nf = m.face_slots();
    let normals = m.vertex_normals();
    let fnorm = m.face_normals();
    // Per-vertex offset length factor for even thickness.
    let factor = |v: usize| -> f32 {
        if !opts.even_thickness {
            return 1.0;
        }
        let n = normals[v];
        let mut sum = 0.0;
        let mut cnt = 0;
        for f in m.vertex_faces(VertId(v as u32)) {
            sum += dot(n, fnorm[f.index()]).max(0.0);
            cnt += 1;
        }
        if cnt == 0 {
            return 1.0;
        }
        1.0 / (sum / cnt as f32).max(0.25)
    };
    let outer_shift = t * (opts.offset + 1.0) * 0.5;
    let inner_shift = t * (opts.offset - 1.0) * 0.5;
    let shift = |v: usize, s: f32| -> Vec3 { scale(normals[v], s * factor(v)) };
    let mut out = Out::new(m);
    let used: Vec<bool> = (0..nv)
        .map(|v| {
            m.is_vertex_alive(VertId(v as u32)) && m.vertex_faces(VertId(v as u32)).next().is_some()
        })
        .collect();
    if outer_shift != 0.0 {
        for v in 0..nv {
            if used[v] {
                out.pos[v] = add(m.pos[v], shift(v, outer_shift));
            }
        }
    }
    let mut twin = vec![u32::MAX; nv];
    for v in 0..nv {
        if used[v] {
            twin[v] = out.add_vertex(add(m.pos[v], shift(v, inner_shift)), &[(v as u32, 1.0)]);
        }
    }
    let faces: Vec<FaceId> = m.faces().collect();
    let mut verts = Vec::new();
    let mut src = Vec::new();
    for &f in &faces {
        verts.clear();
        src.clear();
        for h in m.face_halfedges(f) {
            verts.push(m.from_vertex(h).0);
            src.push(h.0);
        }
        out.push_face_copy(&verts, &src, f.0);
    }
    for &f in &faces {
        verts.clear();
        src.clear();
        let hs: Vec<_> = m.face_halfedges(f).collect();
        for h in hs.iter().rev() {
            verts.push(twin[m.from_vertex(*h).index()]);
            src.push(h.0);
        }
        out.push_face_copy(&verts, &src, f.0);
    }
    let mut rims = 0usize;
    if opts.fill_rim {
        for loop_ in m.boundary_loops() {
            for h in loop_ {
                // `hb` is the face-less half-edge; its twin `hi` (a -> b) lies
                // in a face, so the rim walks b -> a -> a' -> b'.
                let (hb, hi) = if m.face(h).is_none() {
                    (h, m.twin(h))
                } else {
                    (m.twin(h), h)
                };
                let a = m.from_vertex(hi).index();
                let b = m.from_vertex(hb).index();
                let hn = m.next(hi);
                let fsrc = m.face(hi).expect("twin of a boundary half-edge has a face");
                out.push_face_copy(
                    &[b as u32, a as u32, twin[a], twin[b]],
                    &[hn.0, hi.0, hi.0, hn.0],
                    fsrc.0,
                );
                rims += 1;
            }
        }
    }
    let (nm, _) = out.finish(false, nf).map_err(SolidifyError::Internal)?;
    let live = faces.len();
    res.shell_faces = (nf..nf + live).map(|f| FaceId(f as u32)).collect();
    res.rim_faces = (nf + live..nf + live + rims)
        .map(|f| FaceId(f as u32))
        .collect();
    res.shell_vertices = (nv..nm.vertex_slots()).map(|v| VertId(v as u32)).collect();
    *mesh = nm;
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::length;

    #[test]
    fn grid_becomes_closed_slab() {
        let mut m = Mesh::grid(3, 2, 3.0, 2.0);
        let nb = m.boundary_loops()[0].len();
        let r = solidify(&mut m, &SolidifyOptions::default()).unwrap();
        m.validate().unwrap();
        assert_eq!(m.boundary_loops().len(), 0);
        assert_eq!(m.num_faces(), predict_solidify_faces(6, nb, true));
        assert_eq!(r.rim_faces.len(), nb);
        assert_eq!(m.euler_characteristic(), 2);
        let bb = m.bounding_box().unwrap();
        assert!(
            (bb.min[2] + 0.1).abs() < 1e-6 && bb.max[2].abs() < 1e-6,
            "{bb:?}"
        );
        // Inner faces point down, outer up.
        for &f in &r.shell_faces {
            assert!(m.face_normal(f)[2] < -0.999);
        }
        for f in 0..6 {
            assert!(m.face_normal(FaceId(f))[2] > 0.999);
        }
        for &f in &r.rim_faces {
            let n = m.face_normal(f);
            let c = m.face_centroid(f);
            assert!(n[2].abs() < 1e-5 && n[0] * c[0] + n[1] * c[1] > 0.0);
        }
    }

    #[test]
    fn closed_offsets_and_even() {
        let mut m = Mesh::cube(2.0);
        solidify(
            &mut m,
            &SolidifyOptions {
                thickness: 0.2,
                offset: 0.0,
                ..Default::default()
            },
        )
        .unwrap();
        m.validate().unwrap();
        assert_eq!(m.num_faces(), 12);
        assert_eq!(m.shells().len(), 2);
        // Even thickness: the inner cube's faces sit exactly 0.2 inside.
        let mut m = Mesh::cube(2.0);
        let o = SolidifyOptions {
            thickness: 0.2,
            even_thickness: true,
            ..Default::default()
        };
        let r = solidify(&mut m, &o).unwrap();
        for v in &r.shell_vertices {
            let p = m.position(*v);
            assert!(p.iter().all(|c| (c.abs() - 0.8).abs() < 1e-3), "{p:?}");
        }
        assert!(length(m.position(r.shell_vertices[0])) > 0.0);
        assert!(solidify(
            &mut m,
            &SolidifyOptions {
                thickness: -1.0,
                ..Default::default()
            }
        )
        .is_err());
        assert!(solidify(
            &mut m,
            &SolidifyOptions {
                offset: 2.0,
                ..Default::default()
            }
        )
        .is_err());
        let before = m.clone();
        solidify(
            &mut m,
            &SolidifyOptions {
                thickness: 0.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(m, before);
    }
}
