//! Face and vertex normals.
//!
//! [`vertex_normals`] gives the same angle-weighted normals as
//! [`Mesh::vertex_normals`] (Thürmer & Wüthrich 1998) with a cheaper kernel:
//! face normals come from closed forms for triangles and quads (Newell for
//! larger faces), and the per-vertex pass walks the one-ring once, reusing
//! each normalised edge for the two corners it bounds and taking corner
//! angles with a polynomial `acos` accurate to 2e-8 rad. Each vertex is an
//! independent gather, so with the `rayon` feature it runs in parallel.

use super::util::{acos_fast, fill, fill_chunks};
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
    fill_chunks(&mut out, 4096, |base, chunk| {
        // Pass 1 walks the rings and stores each corner's cosine and face;
        // pass 2 turns the cosines into angles in a branch-free loop the
        // compiler vectorises (the acos polynomial is the expensive part);
        // pass 3 sums the weighted face normals per vertex.
        let mut cosv: Vec<f32> = Vec::with_capacity(chunk.len() * 5);
        let mut face: Vec<u32> = Vec::with_capacity(chunk.len() * 5);
        let mut end: Vec<u32> = Vec::with_capacity(chunk.len());
        for v in base..base + chunk.len() {
            let h0 = mesh.v_he[v];
            if h0 < DEAD {
                let p = pos[v];
                let x0 = he[h0 as usize];
                let mut ep = sub(pos[he[x0.prev as usize].from as usize], p);
                let mut lp = dot(ep, ep);
                let mut h = h0;
                loop {
                    let x = he[h as usize];
                    let t = he[(h ^ 1) as usize];
                    let en = sub(pos[t.from as usize], p);
                    let ln = dot(en, en);
                    if x.face != NONE {
                        // Degenerate corners: 0 / tiny = 0 (their face normal is zero too).
                        cosv.push(dot(en, ep) / (ln * lp).max(1e-30).sqrt());
                        face.push(x.face);
                    }
                    ep = en;
                    lp = ln;
                    h = t.next;
                    if h == h0 {
                        break;
                    }
                }
            }
            end.push(face.len() as u32);
        }
        for c in cosv.iter_mut() {
            *c = acos_fast(c.max(-1.0).min(1.0));
        }
        let mut k = 0usize;
        for (o, &e) in chunk.iter_mut().zip(&end) {
            let mut acc = [0.0f32; 3];
            while k < e as usize {
                let n = fnorm[face[k] as usize];
                let a = cosv[k];
                acc[0] += n[0] * a;
                acc[1] += n[1] * a;
                acc[2] += n[2] * a;
                k += 1;
            }
            *o = normalize(acc);
        }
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
