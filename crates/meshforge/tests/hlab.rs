//! Integration test over the hlab customer samples.
//!
//! The samples are all-rights-reserved and NOT in the repository. Fetch them
//! with `scripts/fetch-hlab-samples.sh` (into git-ignored `testdata/hlab/`).
//! Without them this test prints a note and passes.
//!
//! Run with timings: `cargo test --release -p meshforge --test hlab -- --nocapture`
#![cfg(feature = "gltf")]
#![allow(clippy::needless_range_loop)]

use meshforge::io::gltf::{export_glb, import, import_with, ImportOptions};
use std::path::PathBuf;
use std::time::Instant;

const TIERS: [&str; 5] = ["crowd", "phone", "game", "mobile", "hero"];

fn sample_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/hlab")
}

#[test]
fn hlab_samples_import_validate_roundtrip() {
    let root = sample_root();
    let Ok(dirs) = std::fs::read_dir(&root) else {
        eprintln!(
            "SKIP: {} not found (run scripts/fetch-hlab-samples.sh)",
            root.display()
        );
        return;
    };
    let mut dirs: Vec<PathBuf> = dirs
        .filter_map(|d| d.ok())
        .map(|d| d.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let mut checked = 0;
    for dir in dirs {
        let meta: Option<serde_json::Value> = std::fs::read(dir.join("meta.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        for tier in TIERS {
            let path = dir.join(format!("{tier}.glb"));
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let label = format!("{}/{tier}", dir.file_name().unwrap().to_string_lossy());

            let t0 = Instant::now();
            let (scene, stats) = import_with(&bytes, &ImportOptions::default(), None)
                .unwrap_or_else(|e| panic!("{label}: import failed: {e}"));
            let t_import = t0.elapsed();
            scene
                .validate()
                .unwrap_or_else(|e| panic!("{label}: invalid scene: {e:?}"));

            // One skinned mesh (body + garments merged), Mixamo skeleton.
            assert_eq!(scene.objects.len(), 1, "{label}: object count");
            assert_eq!(scene.skeletons.len(), 1, "{label}: skeleton count");
            let obj = &scene.objects[0];
            let sk = &scene.skeletons[obj.skeleton.expect("skinned")];
            // The brief said 73-102 joints; hero-woman ships 129. Accept anything a u8-joint web export can index.
            assert!(
                (73..=255).contains(&sk.len()),
                "{label}: {} joints",
                sk.len()
            );
            assert_eq!(sk.bones[0].name, "Root", "{label}: synthetic root at 0");
            assert!(sk.bones[0].parent.is_none());
            // Mixamo core plus hlab helper joints (tongue, ik_*, socket_*), all under Root.
            assert!(
                sk.bones[1..].iter().all(|b| b.parent.is_some()),
                "{label}: single root"
            );
            assert!(
                sk.find("mixamorig:Hips").is_some() && sk.find("mixamorig:LeftArm").is_some(),
                "{label}: mixamo names"
            );
            assert!(
                sk.bones
                    .iter()
                    .filter(|b| b.name.starts_with("mixamorig:"))
                    .count()
                    >= 52,
                "{label}: mixamo bones"
            );
            for (i, b) in sk.bones.iter().enumerate() {
                let inv = sk
                    .inverse_bind(i)
                    .unwrap_or_else(|| panic!("{label}: bone {i} bind singular"));
                let id = meshforge::math::mat4_mul(&b.bind, &inv);
                for k in 0..16 {
                    let e = if k % 5 == 0 { 1.0 } else { 0.0 };
                    assert!(
                        (id[k] - e).abs() < 1e-3,
                        "{label}: bind*inverse != I for bone {i}"
                    );
                }
            }
            let m = &obj.mesh;
            let w = m.skin_weights().expect("weights");
            assert!(w.max_influences() <= 4, "{label}: >4 influences");
            for v in m.vertices() {
                let infl = w.get(v.index());
                assert!(!infl.is_empty(), "{label}: vertex {v:?} unweighted");
                let s: f32 = infl.iter().map(|i| i.weight).sum();
                assert!((s - 1.0).abs() < 0.02, "{label}: weights sum {s}");
            }
            let st = &stats[0];
            if let Some(tris) = meta.as_ref().and_then(|m| {
                m.pointer(&format!("/tiers/{tier}/triangles")).or_else(|| {
                    (tier == "hero")
                        .then(|| m.pointer("/hero/triangles"))
                        .flatten()
                })
            }) {
                // meta.json is informational and can lag the GLB (seen on mobile tiers): note, don't fail.
                if st.source_triangles as u64 != tris.as_u64().unwrap_or(0) {
                    eprintln!(
                        "NOTE {label}: GLB has {} triangles, meta.json says {tris}",
                        st.source_triangles
                    );
                }
            }
            assert_eq!(
                m.num_faces() + st.dropped_faces,
                st.source_triangles,
                "{label}: no face lost"
            );

            // Roundtrip.
            let t1 = Instant::now();
            let glb = export_glb(&scene).unwrap_or_else(|e| panic!("{label}: export failed: {e}"));
            let t_export = t1.elapsed();
            let back = import(&glb).unwrap_or_else(|e| panic!("{label}: re-import failed: {e}"));
            back.validate()
                .unwrap_or_else(|e| panic!("{label}: re-imported scene invalid: {e:?}"));
            let bm = &back.objects[0].mesh;
            assert_eq!(
                bm.num_vertices(),
                m.num_vertices(),
                "{label}: roundtrip vertex count"
            );
            assert_eq!(
                bm.num_faces(),
                m.num_faces(),
                "{label}: roundtrip face count"
            );
            assert_eq!(
                bm.positions(),
                m.positions(),
                "{label}: roundtrip positions"
            );
            let (ja, wa) = w.to_fixed4();
            let (jb, wb) = bm.skin_weights().unwrap().to_fixed4();
            assert_eq!(ja, jb, "{label}: roundtrip joints");
            for (a, b) in wa.iter().zip(&wb) {
                for k in 0..4 {
                    assert!((a[k] - b[k]).abs() < 1e-6, "{label}: roundtrip weights");
                }
            }
            let bsk = &back.skeletons[0];
            assert_eq!(bsk.len(), sk.len());
            for (a, b) in bsk.bones.iter().zip(&sk.bones) {
                assert_eq!((&a.name, a.parent), (&b.name, b.parent));
                for k in 0..16 {
                    assert!(
                        (a.bind[k] - b.bind[k]).abs() < 1e-4,
                        "{label}: roundtrip bind"
                    );
                }
            }
            eprintln!(
                "{label:<24} {:>3} joints {:>7} tris {:>7} src verts -> {:>7} verts | welded {:>6} split {:>5} nm-edges {:>4} dropped {:>3} | import {:>7.2} ms  export {:>7.2} ms  glb {:>6} KB -> {:>6} KB",
                sk.len(),
                st.source_triangles,
                st.source_vertices,
                m.num_vertices(),
                st.welded_vertices,
                st.split_vertices,
                st.nonmanifold_edges,
                st.dropped_faces,
                t_import.as_secs_f64() * 1e3,
                t_export.as_secs_f64() * 1e3,
                bytes.len() / 1024,
                glb.len() / 1024,
            );
            checked += 1;
        }
    }
    eprintln!("hlab: checked {checked} files");
}
