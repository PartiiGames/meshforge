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
    // A complete crossing count leaves `crossings_complete` out (like
    // poke_through's `complete`); an older reply without it reads true,
    // and a capped one says false.
    assert!(g.get("crossings_complete").is_none(), "{g}");
    let info: GarmentInfo = serde_json::from_value(g.clone()).unwrap();
    assert!(info.crossings_complete, "{info:?}");
    let capped = GarmentInfo { crossings_complete: false, ..info };
    assert_eq!(serde_json::to_value(&capped).unwrap()["crossings_complete"], false);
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
    // A bad size is named as such, even when the mesh would be over budget.
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":6000,"chest":0.1}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "chest", "{e}");
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":6000,"neck_depth":0.01,"back_neck_depth":0.1}),
    );
    assert_eq!(e["field"], "back_neck_depth", "{e}");
}

#[test]
fn a_strained_shirt_comes_with_a_warning() {
    let mut s = Session::new();
    // Sizes that fit the form badly (from the review's fuzz): p95 strain
    // far over 0.1.
    let r = ok(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":800,"chest":1.3156567,"length":0.6662842,
               "sleeve_length":0.37263322,"cuff":0.296913,"neck_width":0.3207839,"neck_depth":0.07354381,
               "back_neck_depth":0.072924465,"shoulder_width":0.38240138,"shoulder_drop":0.13654752,
               "armhole_depth":0.21415684,"cap_height":0.037}),
    );
    assert!(r["garment"]["p95_strain"].as_f64().unwrap() > 0.1, "{r}");
    let w = r["warnings"].to_string();
    assert!(w.contains("starts stretched"), "{r}");
    // The default shirt has no warning.
    let r = ok(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":800}),
    );
    assert!(!r["warnings"].to_string().contains("stretched"), "{r}");
}

/// A garment carries its pattern as corner UVs (`uv0`, pattern metres),
/// and `export_glb` writes them as `TEXCOORD_0`.
#[test]
fn garment_has_uv0_and_exports_texcoords() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"garment","kind":"dress_form"}));
    ok(&mut s, json!({"op":"garment","kind":"tshirt","form":"dress_form","target_vertices":600}));
    let o = s.objects.iter().find(|o| o.name == "tshirt").unwrap();
    let uv = o.mesh.attr(crate::attr::AttrDomain::Corner, crate::attr::UV0);
    assert!(uv.is_some(), "the tshirt has no uv0");
    let r = ok(&mut s, json!({"op":"export_glb","objects":["tshirt"]}));
    let glb = crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    assert!(glb.windows(10).any(|w| w == b"TEXCOORD_0"), "no TEXCOORD_0 in the GLB");
}

#[test]
fn dress_form_arms_are_optional_and_only_for_the_form() {
    let mut s = Session::new();
    let with = ok(
        &mut s,
        json!({"op":"garment","kind":"dress_form","name":"a"}),
    );
    let without = ok(
        &mut s,
        json!({"op":"garment","kind":"dress_form","name":"b","arms":false}),
    );
    let faces = |s: &Session, n: &str| s.objects[s.require(n).unwrap()].mesh.num_faces();
    assert_eq!(
        faces(&s, "a"),
        crate::ops::garment::dress_form_with_arms(48).1.len(),
        "{with}"
    );
    assert_eq!(
        faces(&s, "b"),
        crate::ops::garment::dress_form(48).1.len(),
        "{without}"
    );
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","arms":true,"target_vertices":800}),
    );
    assert_eq!(e["field"], "arms", "{e}");
    // A shirt on the armless form still sews (sleeves 40 degrees down).
    ok(
        &mut s,
        json!({"op":"garment","kind":"tshirt","form":"b","target_vertices":800}),
    );
}
