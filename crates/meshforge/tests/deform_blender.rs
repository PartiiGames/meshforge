//! The deform modifiers (simple_deform, lattice, wave) against headless
//! Blender 5.0.1's output for the same modifier JSON on small meshes
//! (`testdata/blender/deform_fixtures.json`, written by
//! `bench-blender/deform_fixtures.py`: only Blender's output positions are
//! recorded). Every vertex must land within 1e-5 of the bounding-box
//! diagonal of Blender's position (both sides compute in floating point;
//! Blender in f32, meshforge in f64 rounded to f32).

use meshforge::modifiers::{Modifier, ModifierKind};
use meshforge::Mesh;
use serde_json::Value;

const FIXTURES: &str = include_str!("../../../testdata/blender/deform_fixtures.json");

fn vec3(v: &Value) -> [f32; 3] {
    let a = v.as_array().expect("[x, y, z]");
    [0, 1, 2].map(|i| a[i].as_f64().expect("number") as f32)
}

fn mesh(m: &Value) -> Mesh {
    let pos: Vec<[f32; 3]> = m["positions"]
        .as_array()
        .unwrap()
        .iter()
        .map(vec3)
        .collect();
    let faces: Vec<Vec<u32>> = m["faces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            f.as_array()
                .unwrap()
                .iter()
                .map(|i| i.as_u64().unwrap() as u32)
                .collect()
        })
        .collect();
    let mesh = Mesh::from_polygons(&pos, &faces).expect("fixture mesh builds");
    assert_eq!(mesh.num_vertices(), pos.len(), "builder kept every vertex");
    assert_eq!(mesh.positions(), &pos[..], "builder kept the vertex order");
    mesh
}

#[test]
fn deforms_match_blender() {
    let fx: Value = serde_json::from_str(FIXTURES).unwrap();
    let mut worst: Vec<(f64, String)> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (ci, c) in fx["cases"].as_array().unwrap().iter().enumerate() {
        let base = mesh(&fx["meshes"][c["mesh"].as_str().unwrap()]);
        let kind: ModifierKind = serde_json::from_value(c["modifier"].clone())
            .unwrap_or_else(|e| panic!("case {ci}: {e}"));
        seen.insert(kind.type_name().to_string());
        let mut m = base.clone();
        let out = kind
            .apply(&mut m)
            .unwrap_or_else(|e| panic!("case {ci} {}: {e}", c["modifier"]));
        assert!(out.warnings.is_empty(), "case {ci}: {:?}", out.warnings);
        assert!(!out.renumbered);
        let want: Vec<[f32; 3]> = c["blender"].as_array().unwrap().iter().map(vec3).collect();
        assert_eq!(want.len(), m.vertex_slots());
        let bb = meshforge::Aabb::from_points(want.iter().copied()).unwrap();
        let diag = (0..3)
            .map(|k| ((bb.max[k] - bb.min[k]) as f64).powi(2))
            .sum::<f64>()
            .sqrt();
        let (mut max, mut moved) = (0f64, 0f64);
        for (i, (p, q)) in m.positions().iter().zip(&want).enumerate() {
            let d = (0..3)
                .map(|k| ((p[k] - q[k]) as f64).powi(2))
                .sum::<f64>()
                .sqrt();
            let b = base.positions()[i];
            let mv = (0..3)
                .map(|k| ((b[k] - q[k]) as f64).powi(2))
                .sum::<f64>()
                .sqrt();
            max = max.max(d);
            moved = moved.max(mv);
        }
        let rel = max / diag;
        eprintln!(
            "case {ci:2} {:6} max {:.2e} of diag ({:.1e} abs; Blender moved up to {:.3}) {}",
            c["mesh"].as_str().unwrap(),
            rel,
            max,
            moved,
            c["modifier"]
        );
        assert!(moved > 1e-3, "case {ci}: the fixture should move vertices");
        worst.push((rel, format!("case {ci}: {}", c["modifier"])));
    }
    assert_eq!(seen.len(), 3, "every deform type is covered: {seen:?}");
    worst.sort_by(|a, b| b.0.total_cmp(&a.0));
    let bad: Vec<_> = worst.iter().filter(|w| w.0 > 1e-5).collect();
    assert!(
        bad.is_empty(),
        "differ from Blender by more than 1e-5 of the diagonal: {bad:?}"
    );
}
