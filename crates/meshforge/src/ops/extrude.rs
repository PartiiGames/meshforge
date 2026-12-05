//! Region extrude along normals.
//!
//! The selected faces form one or more regions. Every region edge whose other
//! side is not selected (another face or an open boundary) becomes a side
//! wall quad; vertices inside a region simply move, vertices on a region
//! border are duplicated, one copy per selected fan around the vertex, and the
//! copies move with the region. The original faces stay the top faces (same
//! [`FaceId`]s), so nothing is left behind at the base: this is "extrude
//! region, then delete the originals". Euler characteristic is unchanged.
//!
//! Each moved vertex goes `distance` along its angle-weighted normal computed
//! from the selected faces around it only (so border vertices are not tilted
//! by the zero-area side walls).
//!
//! Attributes: copies take the vertex layers and skin weights of their
//! source; side faces copy the face layers of the region face they border.
//! Side wall corners take the corner values of the region edge they hang from
//! (bottom and top corners alike), so a continuous UV map stays continuous
//! and the wall is a zero-height strip in UV space; a corner layer named
//! `normal` (`Vec3`) gets the side face's normal on the wall corners instead.

use super::util::{acos_fast, dup_face, dup_vertex};
use crate::attr::{AttrData, AttrDomain, NORMAL};
use crate::handles::{FaceId, VertId};
use crate::math::{add, dot, normalize, scale, sub, Scalar, Vec3};
use crate::mesh::{Mesh, TopologyError, NONE};

/// What [`extrude_faces`] created.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtrudeResult {
    /// The extruded faces (the input faces, deduplicated, in input order).
    pub top_faces: Vec<FaceId>,
    /// One side wall quad per region border edge.
    pub side_faces: Vec<FaceId>,
    /// New vertices (copies of region border vertices, now on the top).
    pub new_vertices: Vec<VertId>,
    /// Every vertex that moved (region interior vertices and the copies).
    pub moved_vertices: Vec<VertId>,
}

/// Extrudes the region(s) formed by `faces` by `distance` along the region
/// normals. Fails without changing the mesh if a face handle is dead.
pub fn extrude_faces(
    mesh: &mut Mesh,
    faces: &[FaceId],
    distance: Scalar,
) -> Result<ExtrudeResult, TopologyError> {
    let nf = mesh.f_he.len();
    // Region index of each face slot (NONE outside the region). Lookups
    // below touch only region faces; the per-mesh arrays here are kept to
    // this one (no per-half-edge or per-face-normal dense arrays), so a call
    // on a big mesh with a small region touches few fresh pages.
    let mut reg_idx = vec![NONE; nf];
    let mut region: Vec<u32> = Vec::with_capacity(faces.len());
    for &f in faces {
        if !mesh.is_face_alive(f) {
            return Err(TopologyError::DeadElement);
        }
        if reg_idx[f.index()] == NONE {
            reg_idx[f.index()] = region.len() as u32;
            region.push(f.0);
        }
    }
    let is_reg = |f: u32| f != NONE && reg_idx.get(f as usize).is_some_and(|&i| i != NONE);

    // Region border half-edges (inside a region face, twin outside).
    let nh0 = mesh.he.len();
    let mut bhe: Vec<u32> = Vec::new();
    for &f in &region {
        let h0 = mesh.f_he[f as usize];
        let mut h = h0;
        loop {
            if !is_reg(mesh.he[(h ^ 1) as usize].face) {
                bhe.push(h);
            }
            h = mesh.he[h as usize].next;
            if h == h0 {
                break;
            }
        }
    }
    let nb = bhe.len();
    // Border index of a half-edge (NONE if not a border half-edge): a sorted
    // (half-edge, index) table, nb entries instead of one slot per half-edge.
    let mut bsorted: Vec<(u32, u32)> = bhe
        .iter()
        .enumerate()
        .map(|(k, &h)| (h, k as u32))
        .collect();
    bsorted.sort_unstable();
    let bidx = |h: u32| -> u32 {
        match bsorted.binary_search_by_key(&h, |e| e.0) {
            Ok(i) => bsorted[i].1,
            Err(_) => NONE,
        }
    };
    // nb vertex copies, 2 * nb edges (one vertical, one top per border
    // half-edge), nb side faces: grow each array once, to its final size.
    mesh.reserve_exact(nb, 2 * nb, nb);

    // Fans: each border half-edge `o` starts one selected fan at from(o);
    // walking backwards around the vertex through selected faces ends at an
    // incoming border half-edge. One copy per fan.
    let mut copy = vec![0u32; nb]; // copy of from(bhe[k]) for fan k
    let mut end_fan = vec![NONE; nb]; // fan (at to(bhe[k])) that ends at bhe[k]
    let mut relabel: Vec<(u32, u32)> = Vec::new();
    for k in 0..nb {
        let o = bhe[k];
        let v = mesh.he[o as usize].from;
        let vc = dup_vertex(mesh, v);
        copy[k] = vc;
        let mut x = o;
        let mut steps = 0usize;
        loop {
            let p = mesh.he[x as usize].prev;
            let bp = bidx(p);
            if bp != NONE {
                end_fan[bp as usize] = k as u32;
                break;
            }
            x = p ^ 1;
            relabel.push((x, vc));
            steps += 1;
            if steps > nh0 {
                break; // corrupt rotation; cannot happen on a valid mesh
            }
        }
    }
    for &(x, vc) in &relabel {
        mesh.he[x as usize].from = vc;
    }

    // Original neighbours of each border half-edge, before relinking.
    let nbr: Vec<(u32, u32)> = bhe
        .iter()
        .map(|&h| (mesh.he[h as usize].prev, mesh.he[h as usize].next))
        .collect();

    // Vertical edge per fan: v -> v'.
    let mut vert = vec![0u32; nb];
    for k in 0..nb {
        let v = mesh.he[bhe[k] as usize].from;
        vert[k] = mesh.new_edge(v, copy[k]);
    }
    // Top edge per border half-edge: a' -> b'.
    let mut top = vec![0u32; nb];
    for k in 0..nb {
        let ef = end_fan[k] as usize;
        top[k] = mesh.new_edge(copy[k], copy[ef]);
    }
    let r = |x: u32| -> u32 {
        let b = bidx(x);
        if b == NONE {
            x
        } else {
            top[b as usize]
        }
    };
    // Region loops: swap each border half-edge for its top edge.
    for k in 0..nb {
        let h = bhe[k];
        let t = top[k];
        let (p, n) = nbr[k];
        let f = mesh.he[h as usize].face;
        mesh.he[t as usize].face = f;
        mesh.link(r(p), t);
        mesh.link(t, r(n));
        if mesh.f_he[f as usize] == h {
            mesh.f_he[f as usize] = t;
        }
    }
    // Side walls: h (a->b), up at b, top twin (b'->a'), down at a.
    let mut side_faces = Vec::with_capacity(nb);
    for k in 0..nb {
        let h = bhe[k];
        let src_face = mesh.he[top[k] as usize].face;
        let up = vert[end_fan[k] as usize];
        let tt = top[k] ^ 1;
        let down = vert[k] ^ 1;
        let sf = dup_face(mesh, src_face, h);
        for x in [h, up, tt, down] {
            mesh.he[x as usize].face = sf;
        }
        mesh.link(h, up);
        mesh.link(up, tt);
        mesh.link(tt, down);
        mesh.link(down, h);
        side_faces.push(FaceId(sf));
    }
    // Outgoing half-edges.
    for k in 0..nb {
        let g = vert[k];
        let v = mesh.he[g as usize].from;
        mesh.v_he[v as usize] = g;
        mesh.v_he[copy[k] as usize] = g ^ 1;
    }
    for k in 0..nb {
        let v = mesh.he[vert[k] as usize].from;
        mesh.adjust_outgoing(v);
    }

    // Corner values on the new half-edges.
    for k in 0..nb {
        let h = bhe[k] as usize;
        let n = nbr[k].1 as usize;
        let (t, up, down) = (
            top[k] as usize,
            vert[end_fan[k] as usize] as usize,
            (vert[k] ^ 1) as usize,
        );
        for (_, d) in &mut mesh.cattrs.layers {
            d.copy_value(h, t);
            d.copy_value(h, down);
            d.copy_value(n, up);
            d.copy_value(n, t ^ 1);
        }
    }

    // Move: angle-weighted normals over selected faces only.
    let nv = mesh.v_he.len();
    let mut seen = vec![false; nv];
    let mut moved: Vec<u32> = Vec::new();
    for &f in &region {
        let h0 = mesh.f_he[f as usize];
        let mut h = h0;
        loop {
            let v = mesh.he[h as usize].from;
            if !seen[v as usize] {
                seen[v as usize] = true;
                moved.push(v);
            }
            h = mesh.he[h as usize].next;
            if h == h0 {
                break;
            }
        }
    }
    // Normals of the region faces, in region order.
    let fnorm: Vec<Vec3> = region
        .iter()
        .map(|&f| mesh.face_normal(FaceId(f)))
        .collect();
    let offsets: Vec<Vec3> = moved
        .iter()
        .map(|&v| {
            let p = mesh.pos[v as usize];
            let mut acc = [0.0; 3];
            for h in mesh.vertex_outgoing(VertId(v)) {
                let x = mesh.he[h.index()];
                if !is_reg(x.face) {
                    continue;
                }
                let a = normalize(sub(mesh.pos[mesh.he[h.index() ^ 1].from as usize], p));
                let b = normalize(sub(mesh.pos[mesh.he[x.prev as usize].from as usize], p));
                let ang = acos_fast(dot(a, b).clamp(-1.0, 1.0));
                acc = add(acc, scale(fnorm[reg_idx[x.face as usize] as usize], ang));
            }
            scale(normalize(acc), distance)
        })
        .collect();
    for (i, &v) in moved.iter().enumerate() {
        let p = &mut mesh.pos[v as usize];
        *p = add(*p, offsets[i]);
    }

    // Split normals on the walls follow the wall.
    if matches!(mesh.cattrs.get(NORMAL), Some(AttrData::Vec3(_))) {
        let walls: Vec<(u32, Vec3)> = side_faces
            .iter()
            .map(|&f| (f.0, mesh.face_normal(f)))
            .collect();
        let hs: Vec<[u32; 4]> = walls
            .iter()
            .map(|&(f, _)| {
                let h = mesh.f_he[f as usize];
                let h1 = mesh.he[h as usize].next;
                let h2 = mesh.he[h1 as usize].next;
                let h3 = mesh.he[h2 as usize].next;
                [h, h1, h2, h3]
            })
            .collect();
        let layer = mesh
            .attr_mut(AttrDomain::Corner, NORMAL)
            .and_then(|d| d.as_vec3_mut())
            .expect("checked above");
        for (i, &(_, n)) in walls.iter().enumerate() {
            for &h in &hs[i] {
                layer[h as usize] = n;
            }
        }
    }

    Ok(ExtrudeResult {
        top_faces: region.into_iter().map(FaceId).collect(),
        side_faces,
        new_vertices: copy.into_iter().map(VertId).collect(),
        moved_vertices: moved.into_iter().map(VertId).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::{AttrKind, UV0};
    use crate::skin::{Influence, SkinWeights};

    #[test]
    fn grid_block_counts() {
        // Same shape as the benchmark, smaller: n=8, block [2,6)^2.
        let n = 8u32;
        let mut m = Mesh::grid(n, n, 2.0, 2.0);
        let (v0, e0, f0) = (m.num_vertices(), m.num_edges(), m.num_faces());
        let faces: Vec<FaceId> = (2..6)
            .flat_map(|j| (2..6).map(move |i| FaceId(j * n + i)))
            .collect();
        let r = extrude_faces(&mut m, &faces, 0.2).unwrap();
        m.validate().unwrap();
        assert_eq!(r.side_faces.len(), 16);
        assert_eq!(r.new_vertices.len(), 16);
        assert_eq!(m.num_vertices(), v0 + 16);
        assert_eq!(m.num_edges(), e0 + 32);
        assert_eq!(m.num_faces(), f0 + 16);
        assert_eq!(m.euler_characteristic(), 1);
        for &f in &faces {
            for v in m.face_vertices(f) {
                assert!((m.position(v)[2] - 0.2).abs() < 1e-6);
            }
        }
        // UVs of the top faces are unchanged; side walls copy edge UVs.
        let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
        for &f in &r.side_faces {
            let vals: Vec<[f32; 2]> = m.face_halfedges(f).map(|h| uv[h.index()]).collect();
            assert_eq!(vals[0], vals[3]);
            assert_eq!(vals[1], vals[2]);
        }
        for &f in &r.side_faces {
            let nrm = m.face_normal(f);
            assert!(nrm[2].abs() < 1e-5, "walls are vertical");
        }
    }

    #[test]
    fn whole_plane_and_single_face() {
        let mut m = Mesh::grid(2, 2, 1.0, 1.0);
        let all: Vec<FaceId> = m.faces().collect();
        let r = extrude_faces(&mut m, &all, 1.0).unwrap();
        m.validate().unwrap();
        assert_eq!(r.side_faces.len(), 8);
        assert_eq!(m.euler_characteristic(), 1);
        // Open bottom rim stays at z = 0.
        assert_eq!(m.boundary_loops().len(), 1);
        for h in &m.boundary_loops()[0] {
            assert_eq!(m.position(m.from_vertex(*h))[2], 0.0);
        }
        let mut c = Mesh::cube(2.0);
        let r = extrude_faces(&mut c, &[FaceId(5)], 0.5).unwrap();
        c.validate().unwrap();
        assert_eq!(
            (c.num_vertices(), c.num_edges(), c.num_faces()),
            (12, 20, 10)
        );
        assert_eq!(r.moved_vertices.len(), 4);
        assert_eq!(c.euler_characteristic(), 2);
    }

    #[test]
    fn corner_touching_faces_get_separate_copies() {
        // Two diagonal faces of a 2x2 grid share only the centre vertex.
        let mut m = Mesh::grid(2, 2, 1.0, 1.0);
        let n0 = m.num_vertices();
        let r = extrude_faces(&mut m, &[FaceId(0), FaceId(3)], 0.3).unwrap();
        m.validate().unwrap();
        assert_eq!(r.side_faces.len(), 8);
        assert_eq!(m.num_vertices(), n0 + 8);
        assert_eq!(m.euler_characteristic(), 1);
    }

    #[test]
    fn attributes_and_weights_follow() {
        let mut m = Mesh::grid(3, 3, 1.0, 1.0);
        let n = m.vertex_slots();
        let mut w = SkinWeights::new(n);
        for v in 0..n {
            w.set(
                v,
                &[Influence {
                    bone: v as u16,
                    weight: 1.0,
                }],
            )
            .unwrap();
        }
        m.set_skin_weights(w).unwrap();
        m.add_attr(AttrDomain::Face, "material", AttrKind::I32)
            .as_i32_mut()
            .unwrap()[4] = 7;
        m.add_attr(AttrDomain::Corner, NORMAL, AttrKind::Vec3);
        let r = extrude_faces(&mut m, &[FaceId(4)], 0.5).unwrap();
        m.validate().unwrap();
        let w = m.skin_weights().unwrap();
        for &v in &r.new_vertices {
            // A copy sits above its source and has its weights.
            let p = m.position(v);
            let src = (0..n)
                .find(|&s| {
                    let q = m.positions()[s];
                    q[0] == p[0] && q[1] == p[1] && q[2] == 0.0
                })
                .unwrap();
            assert_eq!(w.get(v.index()), w.get(src));
        }
        let mat = m
            .attr(AttrDomain::Face, "material")
            .unwrap()
            .as_i32()
            .unwrap();
        for &f in &r.side_faces {
            assert_eq!(mat[f.index()], 7);
        }
        let nl = m
            .attr(AttrDomain::Corner, NORMAL)
            .unwrap()
            .as_vec3()
            .unwrap();
        for &f in &r.side_faces {
            for h in m.face_halfedges(f) {
                assert!((dot(nl[h.index()], m.face_normal(f)) - 1.0).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn dead_face_is_refused() {
        let mut m = Mesh::grid(2, 2, 1.0, 1.0);
        m.delete_face(FaceId(0), true).unwrap();
        let before = m.clone();
        assert_eq!(
            extrude_faces(&mut m, &[FaceId(0)], 1.0),
            Err(TopologyError::DeadElement)
        );
        assert_eq!(m, before);
    }
}
