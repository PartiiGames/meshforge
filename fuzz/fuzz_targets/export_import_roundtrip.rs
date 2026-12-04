//! `export_glb` then `import` (and the embedded `.gltf` form, and the
//! command API's `import_gltf`) on scenes of small edited primitives with
//! optional material and UV layers, under every normals mode. The result
//! must match: same objects and names, and (when the source has no two
//! vertices at the same position, so the importer's weld is a no-op) the
//! same triangles with the same positions, UVs and materials. The export
//! stats, `estimate_triangles` and both import paths must agree.
#![no_main]

mod common;

use common::{any_primitive, base64, check_mesh, check_session, subset, transform, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::attr::{AttrDomain, AttrKind, MATERIAL, UV0};
use meshforge::command::{Session, SessionOptions};
use meshforge::io::gltf::{self, ExportNormals, ExportOptions};
use meshforge::ops::extrude_faces;
use meshforge::{FaceId, Mesh, Scene};
use std::collections::HashSet;

type Corner = ([u32; 3], [u32; 2]);

/// Triangles as (corner position+UV bits, rotated to start at the smallest
/// corner so the winding is kept) plus material, sorted.
fn tri_set(m: &Mesh) -> Vec<([Corner; 3], i32)> {
    let uv = m.attr(AttrDomain::Corner, UV0).and_then(|a| a.as_vec2());
    let mat = m.attr(AttrDomain::Face, MATERIAL).and_then(|a| a.as_i32());
    let mut out = Vec::new();
    for t in m.triangulate() {
        let f = m.face(t[0]).expect("triangle corner has a face");
        let c: [Corner; 3] = t.map(|h| {
            let p = m.position(m.from_vertex(h)).map(f32::to_bits);
            let u = uv.map_or([0; 2], |uv| uv[h.index()].map(f32::to_bits));
            (p, u)
        });
        let k = (0..3).min_by_key(|&i| c[i]).unwrap();
        let c = [c[k], c[(k + 1) % 3], c[(k + 2) % 3]];
        out.push((c, mat.map_or(-1, |m| m[f.index()])));
    }
    out.sort();
    out
}

fn distinct_positions(m: &Mesh) -> bool {
    let mut seen = HashSet::new();
    m.vertices()
        .all(|v| seen.insert(m.position(v).map(f32::to_bits)))
}

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let flags = b.u8();
    let mut scene = Scene::new();
    for k in 0..1 + b.below(3) {
        let mut m = any_primitive(&mut b);
        transform(&mut m, &mut b);
        if b.bool() {
            let faces: Vec<FaceId> = m.faces().collect();
            let sel: Vec<FaceId> = subset(&mut b, faces.len())
                .into_iter()
                .map(|i| faces[i])
                .collect();
            let _ = extrude_faces(&mut m, &sel, b.finite_in(0.05, 0.5));
        }
        if b.bool() {
            let n = m.face_slots();
            let vals: Vec<i32> = (0..n).map(|_| (b.u8() % 4) as i32).collect();
            let layer = m.add_attr(AttrDomain::Face, MATERIAL, AttrKind::I32);
            if let Some(d) = layer.as_i32_mut() {
                d.copy_from_slice(&vals);
            }
        }
        if b.bool() {
            m.remove_attr(AttrDomain::Corner, UV0);
        }
        check_mesh(&m, "source");
        scene.add_object(&format!("obj{k}"), m, None);
    }
    let opts = ExportOptions {
        normals: [
            ExportNormals::Keep,
            ExportNormals::Smooth,
            ExportNormals::Flat,
            ExportNormals::Auto(b.f32_in(0.0, 180.0)),
        ][flags as usize % 4],
        ..Default::default()
    };
    let (glb, stats) = match gltf::export_glb_with_stats(&scene, &opts) {
        Ok(x) => x,
        Err(e) => panic!("export of a valid scene failed: {e}"),
    };
    let total_tris: usize = scene
        .objects
        .iter()
        .map(|o| o.mesh.to_triangles().len())
        .sum();
    assert_eq!(stats.triangles, total_tris, "export stats triangles");
    assert_eq!(
        gltf::estimate_triangles(&glb).expect("estimate"),
        total_tris as u64,
        "estimate_triangles"
    );

    let back =
        gltf::import(&glb).unwrap_or_else(|e| panic!("re-import of our own GLB failed: {e}"));
    assert_eq!(back.objects.len(), scene.objects.len(), "object count");
    for (src, got) in scene.objects.iter().zip(&back.objects) {
        assert_eq!(src.name, got.name, "object name");
        check_mesh(&got.mesh, "imported");
        if distinct_positions(&src.mesh) {
            assert!(
                tri_set(&src.mesh) == tri_set(&got.mesh),
                "{}: triangles differ after the round trip",
                src.name
            );
        }
    }
    if flags & 0x10 != 0 {
        let gltf_text = gltf::export_gltf_embedded(&scene).expect("embedded export");
        let back2 = gltf::import(gltf_text.as_bytes()).expect("embedded re-import");
        for (a, c) in back.objects.iter().zip(&back2.objects) {
            assert!(
                tri_set(&a.mesh) == tri_set(&c.mesh),
                "glb and embedded gltf import differ"
            );
        }
    }
    if flags & 0x20 != 0 {
        let mut s = Session::with_options(SessionOptions {
            max_faces: 20_000,
            max_total_faces: 60_000,
            ..Default::default()
        });
        let r = s.apply_json(&format!(
            r#"{{"op":"import_gltf","data":"{}","name":"in"}}"#,
            base64(&glb)
        ));
        assert!(
            r.contains("\"ok\":true"),
            "import_gltf of our own GLB failed: {r}"
        );
        check_session(&s, "import_gltf");
        let r = s.apply_json(r#"{"op":"export_glb"}"#);
        assert!(
            r.contains("\"ok\":true"),
            "export_glb after import failed: {r}"
        );
    }
});
