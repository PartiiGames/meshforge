//! Property tests: random soups and edit sequences always yield valid meshes,
//! and glb export/import preserves what it should.

use meshforge::io::obj::import_obj;
use meshforge::{BuildError, FaceId, Mesh, Point3, VertId};
use proptest::prelude::*;

/// Positions on a coarse lattice so coincident points and shared edges are common.
fn positions(max: usize) -> impl Strategy<Value = Vec<Point3>> {
    prop::collection::vec(
        (0i8..4, 0i8..4, 0i8..3).prop_map(|(x, y, z)| [x as f32, y as f32, z as f32]),
        1..max,
    )
}

/// Polygon soup with indices that are sometimes out of range.
fn soup() -> impl Strategy<Value = (Vec<Point3>, Vec<Vec<u32>>)> {
    positions(24).prop_flat_map(|p| {
        let n = p.len() as u32;
        let faces = prop::collection::vec(prop::collection::vec(0..n + 1, 0..7), 0..40);
        (Just(p), faces)
    })
}

/// Triangle soup with in-range indices.
#[cfg(feature = "gltf")]
fn tri_soup() -> impl Strategy<Value = (Vec<Point3>, Vec<[u32; 3]>)> {
    positions(24).prop_flat_map(|p| {
        let n = p.len() as u32;
        (Just(p), prop::collection::vec([0..n, 0..n, 0..n], 0..48))
    })
}

#[cfg(feature = "gltf")]
fn glb_roundtrip(m: &Mesh, weld: bool) -> Mesh {
    use meshforge::io::gltf::{export_glb, import_with, ImportOptions};
    let glb = export_glb(&meshforge::Scene::from_mesh("m", m.clone())).unwrap();
    let (s, _) = import_with(&glb, &ImportOptions { weld }, None).unwrap();
    s.validate().unwrap();
    assert_eq!(s.objects.len(), 1);
    s.objects.into_iter().next().unwrap().mesh
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn polygon_soup_builds_valid_or_errors((p, faces) in soup()) {
        match Mesh::from_polygons_with_report(&p, &faces) {
            Err(BuildError::IndexOutOfRange { face, index }) => {
                prop_assert!(index as usize >= p.len());
                prop_assert!(faces[face].contains(&index));
            }
            Err(e) => prop_assert!(false, "unexpected error {e}"),
            Ok((m, r)) => {
                if let Err(e) = m.validate() { prop_assert!(false, "{e:?}"); }
                prop_assert_eq!(m.num_faces() + r.dropped_faces.len(), faces.len());
                prop_assert_eq!(r.vertex_origin.len(), m.vertex_slots());
                for v in m.vertices() {
                    prop_assert_eq!(m.position(v), p[r.vertex_origin[v.index()] as usize]);
                }
                // Queries never panic and agree with counts.
                let shells = m.shells();
                prop_assert_eq!(shells.iter().map(Vec::len).sum::<usize>(), m.num_faces());
                let tris = m.to_triangles();
                let expect: usize = m.faces().map(|f| m.face_degree(f) - 2).sum();
                prop_assert_eq!(tris.len(), expect);
                let bl: usize = m.boundary_loops().iter().map(Vec::len).sum();
                prop_assert_eq!(bl, m.halfedges().filter(|&h| m.is_boundary_halfedge(h)).count());
                let _ = m.vertex_normals();
                let _ = m.to_tri_mesh();
            }
        }
    }

    #[cfg(feature = "gltf")]
    #[test]
    fn triangle_soup_glb_roundtrip((p, tris) in tri_soup()) {
        let flat: Vec<u32> = tris.iter().flatten().copied().collect();
        let m = Mesh::from_triangles(&p, &flat).unwrap();
        m.validate().unwrap();
        let back = glb_roundtrip(&m, false);
        prop_assert_eq!(back.num_vertices(), m.num_vertices());
        prop_assert_eq!(back.num_faces(), m.num_faces());
        prop_assert_eq!(back.positions(), m.positions());
    }

    #[cfg(feature = "gltf")]
    #[test]
    fn primitives_glb_roundtrip(seg in 3u32..24, rings in 2u32..12, nx in 1u32..12, ny in 1u32..12) {
        for m in [Mesh::uv_sphere(1.5, seg, rings), Mesh::cylinder(0.5, 2.0, seg, true), Mesh::grid(nx, ny, 3.0, 2.0), Mesh::cube(1.0)] {
            m.validate().unwrap();
            let back = glb_roundtrip(&m, true);
            let tris: usize = m.faces().map(|f| m.face_degree(f) - 2).sum();
            prop_assert_eq!(back.num_vertices(), m.num_vertices());
            prop_assert_eq!(back.num_faces(), tris);
            prop_assert_eq!(back.euler_characteristic(), m.euler_characteristic());
            prop_assert_eq!(back.positions(), m.positions());
        }
    }

    #[test]
    fn random_add_delete_compact(ops in prop::collection::vec((0u8..4, 0u32..64, 0u32..64, 0u32..64, 0u32..64), 1..80)) {
        let mut m = Mesh::new();
        let verts: Vec<VertId> = (0..16).map(|i| m.add_vertex([(i % 4) as f32, (i / 4) as f32, 0.0])).collect();
        for (op, a, b, c, d) in ops {
            match op {
                0 | 1 => {
                    let mut f = vec![verts[a as usize % 16], verts[b as usize % 16], verts[c as usize % 16]];
                    if op == 1 { f.push(verts[d as usize % 16]); }
                    let _ = m.add_face(&f);
                }
                2 => {
                    let live: Vec<FaceId> = m.faces().collect();
                    if !live.is_empty() {
                        m.delete_face(live[a as usize % live.len()], false).unwrap();
                    }
                }
                _ => {
                    // Compact, then re-key the vertex list (vertices are never deleted here).
                    let r = m.compact();
                    prop_assert!(verts.iter().all(|&v| r.vertex(v) == Some(v)));
                }
            }
            if let Err(e) = m.validate() { prop_assert!(false, "{e:?}"); }
        }
    }

    #[test]
    fn obj_text_never_panics(lines in prop::collection::vec(
        prop_oneof![
            (0i8..3, 0i8..3, 0i8..3).prop_map(|(x, y, z)| format!("v {x} {y} {z}")),
            (0i8..2, 0i8..2).prop_map(|(u, v)| format!("vt {u} {v}")),
            Just("vn 0 0 1".to_string()),
            prop::collection::vec(-6i32..8, 0..6).prop_map(|ix| {
                let s: Vec<String> = ix.iter().map(|i| format!("{i}/{i}/1")).collect();
                format!("f {}", s.join(" "))
            }),
            Just("g part".to_string()),
            "[ -~]{0,12}",
        ], 0..40)) {
        let text = lines.join("\n");
        if let Ok(m) = import_obj(text.as_bytes()) {
            if let Err(e) = m.validate() { prop_assert!(false, "{e:?}"); }
        }
    }
}

#[cfg(feature = "gltf")]
proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Corrupting a valid .glb must give Ok or Err, never a panic.
    #[test]
    fn corrupted_glb_never_panics(edits in prop::collection::vec((any::<usize>(), any::<u8>()), 1..16), truncate in any::<usize>()) {
        let m = Mesh::uv_sphere(1.0, 6, 4);
        let mut glb = meshforge::io::gltf::export_glb(&meshforge::Scene::from_mesh("s", m)).unwrap();
        for (at, byte) in edits {
            let i = at % glb.len();
            glb[i] = byte;
        }
        let keep = glb.len() - truncate % 64.min(glb.len());
        glb.truncate(keep);
        if let Ok(s) = meshforge::io::gltf::import(&glb) {
            for o in &s.objects {
                if let Err(e) = o.mesh.validate() { prop_assert!(false, "{e:?}"); }
            }
        }
    }
}
