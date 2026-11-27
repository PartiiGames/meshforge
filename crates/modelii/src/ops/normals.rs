//! Face and vertex normals.
//!
//! [`vertex_normals`] gives the same angle-weighted normals as
//! [`Mesh::vertex_normals`] (Thürmer & Wüthrich 1998) with a cheaper kernel:
//! face normals come from closed forms for triangles and quads (Newell for
//! larger faces), and the per-vertex pass walks the one-ring once, reusing
//! each normalised edge for the two corners it bounds and taking corner
//! angles with a polynomial `acos` accurate to 2e-8 rad. Each vertex is an
//! independent gather, so with the `rayon` feature it runs in parallel.

use super::util::{acos_fast, fill};
use crate::attr::{AttrData, AttrDomain, NORMAL};
use crate::math::{cross, dot, normalize, sub, Vec3};
use crate::mesh::{Mesh, DEAD, NONE};

/// Unit face normals by face slot (zero for deleted or degenerate faces).
pub fn face_normals(mesh: &Mesh) -> Vec<Vec3> {
    let mut out = vec![[0.0f32; 3]; mesh.f_he.len()];
    let he = &mesh.he;
    let pos = &mesh.pos;
    fill(&mut out, |f| {
        let h0 = mesh.f_he[f];
        if h0 == DEAD {
            return [0.0; 3];
        }
        let h1 = he[h0 as usize].next;
        let h2 = he[h1 as usize].next;
        let h3 = he[h2 as usize].next;
        let p = |h: u32| pos[he[h as usize].from as usize];
        let n = if h3 == h0 {
            let a = p(h0);
            cross(sub(p(h1), a), sub(p(h2), a))
        } else if he[h3 as usize].next == h0 {
            cross(sub(p(h2), p(h0)), sub(p(h3), p(h1)))
        } else {
            mesh.face_newell(crate::FaceId(f as u32))
        };
        normalize(n)
    });
    out
}

/// Angle-weighted vertex normals by vertex slot (zero for isolated/deleted).
pub fn vertex_normals(mesh: &Mesh) -> Vec<Vec3> {
    let fnorm = face_normals(mesh);
    let he = &mesh.he;
    let pos = &mesh.pos;
    let mut out = vec![[0.0f32; 3]; mesh.v_he.len()];
    fill(&mut out, |v| {
        let h0 = mesh.v_he[v];
        if h0 >= DEAD {
            return [0.0; 3];
        }
        let p = pos[v];
        let x0 = he[h0 as usize];
        // Unit edge toward the previous corner's far vertex.
        let mut ep = if x0.face != NONE {
            normalize(sub(pos[he[x0.prev as usize].from as usize], p))
        } else {
            [0.0; 3]
        };
        let mut acc = [0.0f32; 3];
        let mut h = h0;
        loop {
            let x = he[h as usize];
            let t = he[(h ^ 1) as usize];
            let en = normalize(sub(pos[t.from as usize], p));
            if x.face != NONE {
                let a = acos_fast(dot(en, ep).clamp(-1.0, 1.0));
                let n = fnorm[x.face as usize];
                acc[0] += n[0] * a;
                acc[1] += n[1] * a;
                acc[2] += n[2] * a;
            }
            ep = en;
            h = t.next;
            if h == h0 {
                break;
            }
        }
        normalize(acc)
    });
    out
}

/// Recomputes angle-weighted vertex normals into the vertex layer `normal`
/// (replacing it if present).
pub fn recompute_normals(mesh: &mut Mesh) {
    let n = vertex_normals(mesh);
    let _ = mesh.remove_attr(AttrDomain::Vertex, NORMAL);
    mesh.set_attr(AttrDomain::Vertex, NORMAL, AttrData::Vec3(n))
        .expect("one normal per vertex slot");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_core_normals() {
        for m in [
            Mesh::uv_sphere(1.0, 24, 12),
            Mesh::cylinder(1.0, 2.0, 9, true),
            Mesh::grid(5, 4, 2.0, 1.0),
            Mesh::cube(2.0),
        ] {
            let a = vertex_normals(&m);
            let b = m.vertex_normals();
            for v in m.vertices() {
                let d = dot(a[v.index()], b[v.index()]);
                assert!(d > 1.0 - 1e-6, "{v:?}: {:?} vs {:?}", a[v.index()], b[v.index()]);
            }
        }
    }

    #[test]
    fn recompute_writes_layer() {
        let mut m = Mesh::cube(1.0);
        recompute_normals(&mut m);
        m.validate().unwrap();
        assert!(m.attr(AttrDomain::Vertex, NORMAL).unwrap().as_vec3().is_some());
    }
}
