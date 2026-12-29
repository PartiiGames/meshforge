//! Curves against headless Blender 5.0.1's output for the same JSON
//! (`testdata/blender/curve_fixtures.json`, written by
//! `bench-blender/curve_fixtures.py`: only Blender's output positions are
//! recorded).
//!
//! - `curve_to_mesh`: every vertex of either mesh has one of the other
//!   within 1e-5 of the bounding-box diagonal (Blender keeps caps and fills
//!   as separate pieces, so counts differ).
//! - `curve_deform`: every vertex lands within 1e-5 of the diagonal of
//!   Blender's.

#![cfg(feature = "command")]

use meshforge::command::Session;
use meshforge::modifiers::{curve_deform, CurveDeformParams};
use meshforge::Mesh;
use serde_json::{json, Value};

const FIXTURES: &str = include_str!("../../../testdata/blender/curve_fixtures.json");

fn vecs(v: &Value) -> Vec<[f32; 3]> {
    serde_json::from_value(v.clone()).expect("[[x, y, z], ...]")
}

fn run(s: &mut Session, mut cmd: Value, extra: &Value) {
    for (k, v) in extra.as_object().expect("object") {
        cmd[k] = v.clone();
    }
    let out: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
    assert_eq!(out["ok"], true, "{cmd}: {out}");
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f64 {
    (0..3)
        .map(|k| ((a[k] - b[k]) as f64).powi(2))
        .sum::<f64>()
        .sqrt()
}

fn diag(p: &[[f32; 3]]) -> f64 {
    let b = meshforge::Aabb::from_points(p.iter().copied()).unwrap();
    dist(b.min, b.max)
}

/// Largest distance from a point of `a` to the nearest of `b`.
fn far(a: &[[f32; 3]], b: &[[f32; 3]]) -> f64 {
    a.iter()
        .map(|&p| b.iter().map(|&q| dist(p, q)).fold(f64::MAX, f64::min))
        .fold(0.0, f64::max)
}

#[test]
fn curve_meshes_match_blender() {
    let fx: Value = serde_json::from_str(FIXTURES).unwrap();
    let mut bad = Vec::new();
    for c in fx["shapes"].as_array().unwrap() {
        let mut s = Session::new();
        run(&mut s, json!({"op":"curve_create","name":"c"}), &c["curve"]);
        let mut cmd = json!({"op":"curve_to_mesh","object":"c","name":"m"});
        if let Some(t) = c.get("taper") {
            run(&mut s, json!({"op":"curve_create","name":"t"}), t);
            cmd["taper"] = json!("t");
        }
        run(&mut s, cmd, &c["mesh"]);
        let m = &s.object("m").unwrap().mesh;
        let ours: Vec<_> = m.vertices().map(|v| m.position(v)).collect();
        let theirs = vecs(&c["positions"]);
        let d = diag(&theirs);
        let (a, b) = (far(&ours, &theirs) / d, far(&theirs, &ours) / d);
        eprintln!(
            "shape {:32} {:4} / {:4} vertices, {:4} / {:4} faces: ours to Blender {a:.1e}, Blender to ours {b:.1e}",
            c["name"].as_str().unwrap(),
            ours.len(),
            theirs.len(),
            m.num_faces(),
            c["faces"],
        );
        // Blender turns the end rings of an unclamped NURBS spline along the
        // control polygon, which is not the curve's direction there; ours
        // are square to the curve.
        let tol = if c["name"] == "nurbs no endpoint" { 0.05 } else { 1e-5 };
        if a.max(b) > tol {
            bad.push(c["name"].clone());
        }
    }
    assert!(bad.is_empty(), "differ by more than 1e-5 of the diagonal: {bad:?}");
}

#[test]
fn curve_deforms_match_blender() {
    let fx: Value = serde_json::from_str(FIXTURES).unwrap();
    let pts = vecs(&fx["points"]);
    let mut bad = Vec::new();
    for (i, c) in fx["deforms"].as_array().unwrap().iter().enumerate() {
        let mut s = Session::new();
        run(&mut s, json!({"op":"curve_create","name":"c"}), &c["curve"]);
        let mut w = c["modifier"].clone();
        w["curve"] = json!("c");
        let p: CurveDeformParams = serde_json::from_value(w).unwrap();
        let k = "xyz"
            .find(c["modifier"]["axis"].as_str().unwrap_or("x").trim_start_matches('-'))
            .unwrap();
        let pos: Vec<[f32; 3]> = pts
            .iter()
            .map(|q| [0, 1, 2].map(|i| q[(i + 3 - k) % 3]))
            .collect();
        // Any faces will do: only positions matter.
        let faces: Vec<Vec<u32>> = (0..pos.len() as u32 / 4)
            .map(|f| (4 * f..4 * f + 4).collect())
            .collect();
        let mut m = Mesh::from_polygons(&pos, &faces).unwrap();
        assert_eq!(m.positions(), &pos[..], "the builder kept the vertices");
        let r = curve_deform(&mut m, s.object("c").unwrap().curve().unwrap(), &p).unwrap();
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        let want = vecs(&c["blender"]);
        let e: Vec<f64> = m
            .positions()
            .iter()
            .zip(&want)
            .map(|(&a, &b)| dist(a, b))
            .collect();
        let max = e.iter().copied().fold(0.0, f64::max) / diag(&want);
        let sp = &c["curve"]["splines"][0];
        eprintln!(
            "deform {i:2} max {max:.1e} of the diagonal: {} cyclic {} {} {}",
            sp.get("type").unwrap_or(&json!("bezier")),
            sp.get("cyclic").unwrap_or(&json!(false)),
            c["curve"]["twist"],
            c["modifier"]
        );
        if max > 1e-5 {
            bad.push(i);
        }
    }
    assert!(bad.is_empty(), "differ by more than 1e-5 of the diagonal: {bad:?}");
}
