//! Command tests for `garment`. Dress forms only.

use super::*;
use serde_json::Value;

fn run(s: &mut Session, cmd: Value) -> Value {
    serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap()
}

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out["result"].clone()
}

fn err(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    out["error"].clone()
}

#[test]
fn tshirt_on_a_dress_form_object_is_welded_tagged_and_drapes() {
    let mut s = Session::new();
    let f = ok(&mut s, json!({"op":"garment","kind":"dress_form"}));
    assert_eq!(f["object"], "dress_form");
    let r = ok(
        &mut s,
        json!({"op":"garment","kind":"tshirt","form":"dress_form","target_vertices":1500}),
    );
    assert_eq!(r["object"], "tshirt");
    assert_eq!(
        r["new_tags"],
        json!(["front", "back", "sleeves", "shoulders"])
    );
    let g = &r["garment"];
    let n = g["vertices"].as_f64().unwrap();
    assert!((n / 1500.0 - 1.0).abs() < 0.05, "{g}");
    assert!(!g["pins"].as_array().unwrap().is_empty());
    assert!(g["p95_strain"].as_f64().unwrap() < 0.1, "{g}");
    let q = ok(
        &mut s,
        json!({"op":"query","object":"tshirt","include":["counts","validate","tags"]}),
    );
    let q = &q["query"];
    assert_eq!(q["validate"]["valid"], true, "{q}");
    // Hem, two cuffs, the neckline: four open loops, nothing else.
    assert_eq!(q["counts"]["boundary_loops"], 4, "{q}");
    // The same command twice gives the same mesh.
    let mut t = Session::new();
    ok(&mut t, json!({"op":"garment","kind":"dress_form"}));
    let r2 = ok(
        &mut t,
        json!({"op":"garment","kind":"tshirt","form":"dress_form","target_vertices":1500}),
    );
    assert_eq!(r["garment"], r2["garment"]);
    let a = s.preview_buffers("tshirt", false).unwrap();
    let b = t.preview_buffers("tshirt", false).unwrap();
    assert_eq!(a.positions, b.positions);
    // It simulates on the form, pinned at the shoulders.
    let c = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"tshirt","colliders":["dress_form"],"frames":6,"substeps":8,
               "pin":{"tag":"shoulders"}}),
    );
    assert_eq!(c["cloth"]["penetrations"], 0, "{c}");
    assert!(c["cloth"]["pinned"].as_u64().unwrap() > 0, "{c}");
}

#[test]
fn garment_fields_are_checked() {
    let mut s = Session::new();
    let e = err(&mut s, json!({"op":"garment","kind":"tshirt","chest":0.1}));
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "chest");
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"dress_form","chest":1.0}),
    );
    assert_eq!(e["field"], "kind");
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","form":"nope"}),
    );
    assert_eq!(e["code"], "unknown_object", "{e}");
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":100}),
    );
    assert_eq!(e["field"], "target_vertices", "{e}");
    // Over the face budget: refused before any work.
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":6000}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "target_vertices", "{e}");
}
