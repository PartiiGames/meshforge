//! Command tests for Lindii's re-test #2/#3 follow-ups: the session-wide
//! face budget, error codes and fields, partial `set_modifier`, solidify's
//! selection, short id lists, unclamped bevel and self-intersections.
//! Props only.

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
fn total_face_budget_stops_duplicates() {
    let mut s = Session::new();
    let r = ok(&mut s, json!({"op":"set_limits"}));
    assert_eq!(r["limits"]["max_total_faces"], DEFAULT_MAX_TOTAL_FACES);
    assert_eq!(r["limits"]["total_faces"], 0);
    ok(
        &mut s,
        json!({"op":"set_limits","max_faces":2000,"max_total_faces":5000}),
    );
    // A 1600-face crate passes the per-object limit ...
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"plank","nx":40,"ny":40}),
    );
    ok(
        &mut s,
        json!({"op":"duplicate","object":"plank","name":"p2"}),
    );
    ok(
        &mut s,
        json!({"op":"duplicate","object":"plank","name":"p3"}),
    );
    // ... but a fourth copy would make 6400 in all.
    let e = err(
        &mut s,
        json!({"op":"duplicate","object":"plank","name":"p4"}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["limit_kind"], "total");
    assert_eq!(e["limit"], 5000);
    assert_eq!(e["estimated_faces"], 6400);
    assert!(
        e["message"].as_str().unwrap().contains("max_total_faces"),
        "{e}"
    );
    assert!(s.object("p4").is_none());
    // The per-object error keeps its shape (no limit_kind).
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","nx":50,"ny":50}),
    );
    assert_eq!(e["code"], "budget_exceeded");
    assert!(e.get("limit_kind").is_none(), "{e}");
    // Edits substitute the object's prediction: an array of one object
    // counts its growth only; shrinking never fails.
    ok(&mut s, json!({"op":"set_limits","max_faces":4000}));
    let e = err(
        &mut s,
        json!({"op":"array","object":"plank","count":2,"offset":[2,0,0]}),
    );
    assert_eq!(e["limit_kind"], "total", "{e}");
    ok(&mut s, json!({"op":"delete_object","object":"p3"}));
    ok(
        &mut s,
        json!({"op":"array","object":"plank","count":1,"offset":[2,0,0]}),
    );
    // join without keep_sources replaces its sources: no growth.
    ok(
        &mut s,
        json!({"op":"join","objects":["plank","p2"],"name":"deck"}),
    );
    let r = ok(&mut s, json!({"op":"set_limits"}));
    assert_eq!(r["limits"]["total_faces"], 3200);
    // Out of range.
    let e = err(&mut s, json!({"op":"set_limits","max_total_faces":0}));
    assert_eq!(e["field"], "max_total_faces");
    let mut s2 = Session::with_options(SessionOptions {
        max_total_faces: 10,
        ..Default::default()
    });
    ok(&mut s2, json!({"op":"create_primitive","kind":"cube"}));
    let e = err(&mut s2, json!({"op":"create_primitive","kind":"cube"}));
    assert_eq!(e["limit_kind"], "total");
}

#[test]
fn total_budget_counts_modifier_stacks() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_total_faces":500}));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"post"}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"post","modifier":{"type":"array","count":40,"offset":[2,0,0]}}),
    );
    // 240 evaluated faces; a duplicate of the post copies the cage and the
    // stack, so a second one would bring the total to 480 + ...
    let r = ok(&mut s, json!({"op":"set_limits"}));
    assert_eq!(r["limits"]["total_faces"], 240);
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"post","index":0,"set":{"count":100}}),
    );
    assert_eq!(e["code"], "budget_exceeded");
    assert_eq!(e["limit_kind"], "total");
}

#[test]
fn imports_over_budget_are_budget_exceeded() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_faces":1}));
    let quad = crate::io::base64::encode(b"v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3\nf 1 3 4\n");
    let e = err(&mut s, json!({"op":"import_obj","data":quad}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "data");
    // glTF too, and the session-wide limit.
    let mut src = Session::new();
    ok(
        &mut src,
        json!({"op":"create_primitive","kind":"uv_sphere","segments":16,"rings":8}),
    );
    let glb = ok(&mut src, json!({"op":"export_glb"}))["glb_base64"].clone();
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_faces":100}));
    let e = err(&mut s, json!({"op":"import_gltf","data":glb}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_total_faces":300}));
    ok(&mut s, json!({"op":"import_gltf","data":glb, "name":"a"}));
    let e = err(&mut s, json!({"op":"import_gltf","data":glb, "name":"b"}));
    assert_eq!(e["code"], "budget_exceeded");
    assert_eq!(e["limit_kind"], "total");
}

#[test]
fn parse_errors_name_the_nested_field() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"rock"}),
    );
    let e = err(
        &mut s,
        json!({"op":"displace","object":"rock","noise":{"seed":"seven"}}),
    );
    assert_eq!(e["code"], "parse");
    assert_eq!(e["field"], "noise.seed", "{e}");
    assert_eq!(e["expected"], "int");
    assert!(e["message"].as_str().unwrap().contains("noise.seed"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"displace","object":"rock","noise":{"seed":1.5}}),
    );
    assert_eq!(e["field"], "noise.seed");
    let e = err(
        &mut s,
        json!({"op":"displace","object":"rock","noise":{"sead":1}}),
    );
    assert_eq!(e["field"], "noise.sead", "{e}");
    let e = err(&mut s, json!({"op":"extrude","object":"rock"}));
    assert_eq!(e["field"], "distance", "{e}");
    assert_eq!(e["expected"], "number");
    let e = err(
        &mut s,
        json!({"op":"transform","object":"rock","translate":[0,1]}),
    );
    assert_eq!(e["field"], "translate", "{e}");
    assert_eq!(e["expected"], "number[3]");
    let e = err(&mut s, json!({"op":"extrud","object":"rock"}));
    assert_eq!(e["field"], "op");
    // Inside a modifier, and an unknown modifier type.
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"rock","modifier":{"type":"array","count":"five"}}),
    );
    assert_eq!(e["field"], "modifier.count", "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"rock","modifier":{"type":"wave"}}),
    );
    assert_eq!(e["field"], "modifier.type", "{e}");
    assert!(e["expected"].as_str().unwrap().contains("subdivide"), "{e}");
    // Not JSON: no field.
    let out: Value = serde_json::from_str(&s.apply_json("{nope")).unwrap();
    assert!(out["error"].get("field").is_none());
}

#[test]
fn boolean_with_open_operand_is_invalid_argument() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"tube","capped":false}),
    );
    let e = err(
        &mut s,
        json!({"op":"boolean","object":"box","with":"tube","mode":"difference"}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "with");
    let h = e["hint"].as_str().unwrap();
    assert!(
        h.contains("merge_by_distance") && h.contains("solidify"),
        "{h}"
    );
}

#[test]
fn boolean_box_minus_cylinder_validates() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"plate","size":1}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"drill","radius":0.2,"height":2,"segments":24}),
    );
    ok(
        &mut s,
        json!({"op":"boolean","object":"plate","with":"drill","mode":"difference"}),
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"plate","include":["validate"]}),
    );
    assert_eq!(q["query"]["validate"], json!({"valid": true}), "{q}");
}

#[test]
fn set_modifier_partial_change() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"fence","size":0.2}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"fence","modifier":{"type":"array","count":8,"axis":"y","angle_deg":360,"center":[2,0,0]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"fence","index":0,"set":{"count":5}}),
    );
    let st = &r["modifiers"]["stack"][0];
    assert_eq!(st["count"], 5, "{r}");
    assert_eq!(st["angle_deg"], 360.0);
    assert_eq!(r["modifiers"]["evaluated"]["faces"], 30);
    // Validated: bad value, unknown key, type change, both forms at once.
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"fence","index":0,"set":{"count":0}}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"fence","index":0,"set":{"cont":3}}),
    );
    assert_eq!(e["field"], "set.cont", "{e}");
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"fence","index":0,"set":{"type":"subdivide"}}),
    );
    assert_eq!(e["field"], "set.type");
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"fence","index":0,"set":{"count":3},"modifier":{"type":"subdivide"}}),
    );
    assert_eq!(e["field"], "set");
    // Whole replacement still works, and undo restores the partial change.
    ok(
        &mut s,
        json!({"op":"set_modifier","object":"fence","index":0,"modifier":{"type":"subdivide","levels":1}}),
    );
    ok(&mut s, json!({"op":"undo"}));
    let q = ok(
        &mut s,
        json!({"op":"query","object":"fence","include":["modifiers"]}),
    );
    assert_eq!(q["query"]["modifiers"]["stack"][0]["count"], 5, "{q}");
}

#[test]
fn solidify_selects_the_inner_shell_after_deletes() {
    // A bowl: a sphere with its top cap deleted (tombstones force a compact).
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"bowl","segments":12,"rings":6}),
    );
    ok(
        &mut s,
        json!({"op":"select","object":"bowl","select":{"faces_facing":[0,1,0],"within_deg":40}}),
    );
    let r = ok(&mut s, json!({"op":"delete_faces","object":"bowl"}));
    let left = r["counts"]["faces"].as_u64().unwrap();
    let r = ok(
        &mut s,
        json!({"op":"solidify","object":"bowl","thickness":0.05}),
    );
    assert_eq!(r["selection"]["count"], left, "{r}");
}

#[test]
fn long_id_lists_are_cut_with_counts() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"tiles","nx":20,"ny":20}),
    );
    let r = ok(
        &mut s,
        json!({"op":"select","object":"tiles","select":{"all":true}}),
    );
    assert_eq!(r["selection"]["count"], 400);
    assert_eq!(
        r["selection"]["ids"].as_array().unwrap().len(),
        MAX_LISTED_IDS
    );
    assert_eq!(r["selection"]["truncated"], true);
    let r = ok(
        &mut s,
        json!({"op":"extrude","object":"tiles","distance":0.1}),
    );
    assert_eq!(r["ids_truncated"], true, "{r}");
    assert!(r["new_faces"].as_array().unwrap().len() <= MAX_LISTED_IDS);
    assert_eq!(r["id_counts"]["new_faces"], 80, "{r}");
}

#[test]
fn unclamped_bevel_warns_and_validate_finds_crossings() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"block"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"block","select":{"all":true},"width":0.8,"clamp":false}),
    );
    let w = r["warnings"].to_string();
    assert!(
        w.contains("clamp is false") && w.contains("crosses itself"),
        "{r}"
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"block","include":["validate"]}),
    );
    let v = &q["query"]["validate"];
    assert_eq!(v["valid"], false, "{v}");
    assert!(v["self_intersections"].as_u64().unwrap() > 0, "{v}");
    assert!(!v["self_intersection_pairs"].as_array().unwrap().is_empty());
    // Clamped: no warning about overlap, and no crossings.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"ok"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"ok","select":{"all":true},"width":0.8}),
    );
    assert!(!r["warnings"].to_string().contains("clamp is false"));
    let q = ok(
        &mut s,
        json!({"op":"query","object":"ok","include":["validate"]}),
    );
    assert_eq!(q["query"]["validate"]["valid"], true, "{q}");
}

#[test]
fn selector_typos_name_the_key() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    let e = err(
        &mut s,
        json!({"op":"select","object":"box","select":{"faces_facing":[0,1,0],"max_angle_deg":40}}),
    );
    assert_eq!(e["field"], "select.max_angle_deg", "{e}");
}
