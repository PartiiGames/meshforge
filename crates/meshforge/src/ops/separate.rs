//! Splitting a mesh into parts (Blender's Separate: selection, by loose
//! parts, by material).
//!
//! [`split_parts`] takes a part number per face and builds one mesh per
//! part in a single pass over the faces: each part keeps its faces in slot
//! order, the vertices they use in slot order, and every attribute layer,
//! skin weight and marked seam of what it keeps (through
//! [`super::rebuild`]). A vertex shared by faces of two parts is copied
//! into both. Vertices no face uses are dropped.

use super::rebuild::{rebuild, Soup, Src};
use crate::attr::{AttrDomain, MATERIAL};
use crate::mesh::{Mesh, DEAD, NONE};

/// One mesh per part: part `p` holds the live faces `f` with
/// `part_of_face[f] == p` (faces with `NONE` or a part `>= parts` are left
/// out). Parts with no faces come back empty.
pub fn split_parts(mesh: &Mesh, part_of_face: &[u32], parts: usize) -> Vec<Mesh> {
    // Faces grouped by part (counting sort keeps slot order inside a part).
    let nf = mesh.face_slots();
    let mut count = vec![0u32; parts + 1];
    for f in 0..nf {
        let p = part_of_face.get(f).copied().unwrap_or(NONE);
        if mesh.f_he[f] != DEAD && (p as usize) < parts {
            count[p as usize + 1] += 1;
        }
    }
    for p in 0..parts {
        count[p + 1] += count[p];
    }
    let mut order = vec![0u32; count[parts] as usize];
    let mut at = count.clone();
    for f in 0..nf {
        let p = part_of_face.get(f).copied().unwrap_or(NONE);
        if mesh.f_he[f] != DEAD && (p as usize) < parts {
            order[at[p as usize] as usize] = f as u32;
            at[p as usize] += 1;
        }
    }
    // Local vertex ids, valid where `stamp == part + 1`.
    let mut stamp = vec![0u32; mesh.vertex_slots()];
    let mut local = vec![0u32; mesh.vertex_slots()];
    let mut used: Vec<u32> = Vec::new();
    let mut out = Vec::with_capacity(parts);
    for p in 0..parts {
        let faces = &order[count[p] as usize..count[p + 1] as usize];
        if faces.is_empty() {
            out.push(Mesh::new());
            continue;
        }
        // Vertices in slot order: collect, sort, number.
        used.clear();
        let tag = p as u32 + 1;
        for &f in faces {
            for v in mesh.face_vertices(crate::FaceId(f)) {
                if stamp[v.index()] != tag {
                    stamp[v.index()] = tag;
                    used.push(v.raw());
                }
            }
        }
        used.sort_unstable();
        let corners: usize = faces
            .iter()
            .map(|&f| mesh.face_degree(crate::FaceId(f)))
            .sum();
        let mut soup = Soup::with_capacity(used.len(), corners, faces.len());
        for &v in &used {
            local[v as usize] = soup.vertex(mesh.pos[v as usize], Src::copy(v));
        }
        for &f in faces {
            for h in mesh.face_halfedges(crate::FaceId(f)) {
                let v = mesh.he[h.index()].from;
                soup.corner(local[v as usize], Src::copy(h.raw()), h.raw());
            }
            soup.face(f);
        }
        out.push(rebuild(mesh, &soup).0);
    }
    out
}

/// The shells of `mesh` (faces connected through edges) as separate meshes,
/// ordered by their lowest face slot ([`Mesh::shells`]).
pub fn split_loose(mesh: &Mesh) -> Vec<Mesh> {
    let (ids, n) = mesh.shell_ids();
    split_parts(mesh, &ids, n)
}

/// One mesh per material index used by a face (face layer `material`,
/// ascending; faces without a material, -1, come first). Returns the
/// indices with the meshes. A mesh without a material layer is one part,
/// index -1.
pub fn split_by_material(mesh: &Mesh) -> Vec<(i32, Mesh)> {
    let mats = mesh
        .attr(AttrDomain::Face, MATERIAL)
        .and_then(|d| d.as_i32());
    let key = |f: usize| mats.map_or(-1, |m| m[f]);
    let mut keys: Vec<i32> = mesh.faces().map(|f| key(f.index())).collect();
    keys.sort_unstable();
    keys.dedup();
    let part: Vec<u32> = (0..mesh.face_slots())
        .map(|f| {
            if mesh.f_he[f] == DEAD {
                NONE
            } else {
                keys.binary_search(&key(f)).expect("listed") as u32
            }
        })
        .collect();
    let meshes = split_parts(mesh, &part, keys.len());
    keys.into_iter().zip(meshes).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::AttrData;
    use crate::FaceId;

    fn two_cubes() -> Mesh {
        let a = Mesh::cube(1.0);
        let mut b = Mesh::cube(1.0);
        for p in b.positions_mut() {
            p[0] += 3.0;
        }
        crate::ops::join_meshes(&[&a, &b]).unwrap()
    }

    #[test]
    fn loose_parts_are_whole_cubes_with_uvs() {
        let m = two_cubes();
        let parts = split_loose(&m);
        assert_eq!(parts.len(), 2);
        for (k, p) in parts.iter().enumerate() {
            p.validate().unwrap();
            assert_eq!((p.num_vertices(), p.num_faces()), (8, 6));
            assert!(p.boundary_loops().is_empty());
            let x = p.bounding_box().unwrap().min[0];
            assert_eq!(x, -0.5 + 3.0 * k as f32);
            assert_eq!(
                p.attr(AttrDomain::Corner, "uv0").map(|d| d.len()),
                Some(p.halfedge_slots())
            );
        }
        // Same corner UVs as the source's first cube.
        let uv_src = m.attr(AttrDomain::Corner, "uv0").unwrap().as_vec2().unwrap();
        let uv0 = parts[0].attr(AttrDomain::Corner, "uv0").unwrap().as_vec2().unwrap();
        let f0 = FaceId(0);
        let a: Vec<[f32; 2]> = m.face_halfedges(f0).map(|h| uv_src[h.index()]).collect();
        let b: Vec<[f32; 2]> = parts[0]
            .face_halfedges(f0)
            .map(|h| uv0[h.index()])
            .collect();
        assert_eq!(a, b);
    }

    #[test]
    fn selection_split_copies_shared_vertices() {
        let m = Mesh::grid(4, 1, 4.0, 1.0);
        let part: Vec<u32> = vec![0, 0, 1, 1];
        let p = split_parts(&m, &part, 2);
        assert_eq!((p[0].num_vertices(), p[0].num_faces()), (6, 2));
        assert_eq!((p[1].num_vertices(), p[1].num_faces()), (6, 2));
        // The cut column is in both.
        let xs = |m: &Mesh| {
            let b = m.bounding_box().unwrap();
            (b.min[0], b.max[0])
        };
        assert_eq!(xs(&p[0]), (-2.0, 0.0));
        assert_eq!(xs(&p[1]), (0.0, 2.0));
        // NONE and out-of-range parts are dropped; an empty part is empty.
        let p = split_parts(&m, &[0, NONE, 7, 0], 2);
        assert_eq!(p[0].num_faces(), 2);
        assert_eq!(p[1].num_faces(), 0);
    }

    #[test]
    fn by_material_groups_faces() {
        let mut m = Mesh::cube(1.0);
        let mut v = vec![-1i32; m.face_slots()];
        v[1] = 2;
        v[3] = 2;
        v[4] = 0;
        m.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(v)).unwrap();
        let parts = split_by_material(&m);
        let keys: Vec<i32> = parts.iter().map(|p| p.0).collect();
        assert_eq!(keys, vec![-1, 0, 2]);
        let faces: Vec<usize> = parts.iter().map(|p| p.1.num_faces()).collect();
        assert_eq!(faces, vec![3, 1, 2]);
        for (k, p) in &parts {
            let d = p.attr(AttrDomain::Face, MATERIAL).unwrap().as_i32().unwrap();
            assert!(d.iter().all(|x| x == k));
        }
        // No layer: one part.
        let c = Mesh::cube(1.0);
        let p = split_by_material(&c);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].1.num_faces(), 6);
    }

    #[test]
    fn deterministic_and_skips_dead_faces() {
        let mut m = two_cubes();
        m.delete_face(FaceId(0), true).unwrap();
        let a = split_loose(&m);
        let b = split_loose(&m);
        assert_eq!(a, b);
        assert_eq!(a[0].num_faces(), 5);
        assert_eq!(a[0].num_vertices(), 8);
    }
}
