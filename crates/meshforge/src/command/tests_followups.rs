//! Command tests for Lindii's re-test #2/#3 follow-ups: the session-wide
//! face budget, error codes and fields, partial `set_modifier`, solidify's
//! selection, short id lists, unclamped bevel and self-intersections; and
//! re-test #4: primitive UVs, evaluated bboxes, field-bound range errors.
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
    // The per-object error says which limit: limit_kind "object".
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","nx":50,"ny":50}),
    );
    assert_eq!(e["code"], "budget_exceeded");
    assert_eq!(e["limit_kind"], "object", "{e}");
    assert!(e["message"].as_str().unwrap().contains("max_faces"), "{e}");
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
        json!({"op":"add_modifier","object":"rock","modifier":{"type":"ocean"}}),
    );
    assert_eq!(e["field"], "modifier.type", "{e}");
    assert!(e["expected"].as_str().unwrap().contains("subdivide"), "{e}");
    // Not JSON: no field.
    let out: Value = serde_json::from_str(&s.apply_json("{nope")).unwrap();
    assert!(out["error"].get("field").is_none());
}

#[cfg(feature = "boolean")]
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

#[cfg(feature = "boolean")]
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

#[cfg(feature = "uv")]
#[test]
fn uv_unwrap_replaces_primitive_uvs_quietly() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"crate"}),
    );
    // Edits keep the primitive's generated UVs "generated".
    ok(
        &mut s,
        json!({"op":"extrude","object":"crate","faces":[0],"distance":0.2}),
    );
    let r = ok(&mut s, json!({"op":"uv_unwrap","object":"crate"}));
    assert!(
        !r["warnings"].to_string().contains("already had UVs"),
        "{r}"
    );
    // A second unwrap would throw the first one away: that warns.
    let r = ok(&mut s, json!({"op":"uv_unwrap","object":"crate"}));
    assert!(r["warnings"].to_string().contains("already had UVs"), "{r}");
    // Undo restores the state before, so the next unwrap warns again
    // (the first unwrap is back).
    ok(&mut s, json!({"op":"undo"}));
    let r = ok(&mut s, json!({"op":"uv_unwrap","object":"crate"}));
    assert!(r["warnings"].to_string().contains("already had UVs"), "{r}");
    // Undo both unwraps: the primitive's UVs are back, quiet again.
    ok(&mut s, json!({"op":"undo","steps":2}));
    let r = ok(&mut s, json!({"op":"uv_unwrap","object":"crate"}));
    assert!(
        !r["warnings"].to_string().contains("already had UVs"),
        "{r}"
    );
    // Duplicates and joins of primitives stay quiet; a join with an
    // unwrapped object warns.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"leg"}),
    );
    ok(
        &mut s,
        json!({"op":"duplicate","object":"leg","name":"leg2"}),
    );
    let r = ok(&mut s, json!({"op":"uv_unwrap","object":"leg2"}));
    assert!(
        !r["warnings"].to_string().contains("already had UVs"),
        "{r}"
    );
    ok(
        &mut s,
        json!({"op":"join","objects":["leg","crate"],"name":"table"}),
    );
    let r = ok(&mut s, json!({"op":"uv_unwrap","object":"table"}));
    assert!(r["warnings"].to_string().contains("already had UVs"), "{r}");
    // Imported UVs warn.
    let mut src = Session::new();
    ok(
        &mut src,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    let glb = ok(&mut src, json!({"op":"export_glb"}))["glb_base64"].clone();
    ok(
        &mut s,
        json!({"op":"import_gltf","data":glb,"name":"imported"}),
    );
    let r = ok(&mut s, json!({"op":"uv_unwrap","object":"imported"}));
    assert!(r["warnings"].to_string().contains("already had UVs"), "{r}");
}

#[test]
fn bbox_reports_the_evaluated_stack() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"post","size":0.2,"center":[2,0,0]}),
    );
    assert_eq!(r["stats"]["tris"], 12, "{r}");
    assert!(r["stats"].get("cage_tris").is_none(), "{r}");
    // Without modifiers: bbox is the mesh, no cage_bbox, no cage_* counts.
    let q = ok(
        &mut s,
        json!({"op":"query","object":"post","include":["bbox"]}),
    );
    assert!(q["query"].get("cage_bbox").is_none(), "{q}");
    let r = ok(
        &mut s,
        json!({"op":"query","object":"post","include":["counts"]}),
    );
    assert!(r["query"]["counts"].get("evaluated").is_none(), "{r}");
    // A radial fence: eight posts on a ring of radius 2 around the origin.
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"post","modifier":{"type":"array","count":8,"axis":"y"}}),
    );
    let close = |v: &Value, x: f64| (v.as_f64().unwrap() - x).abs() < 1e-4;
    let st = &r["stats"];
    assert!(close(&st["bbox"]["min"][0], -2.1), "{st}");
    assert!(close(&st["bbox"]["max"][0], 2.1), "{st}");
    assert!(close(&st["cage_bbox"]["min"][0], 1.9), "{st}");
    assert!(close(&st["cage_bbox"]["max"][0], 2.1), "{st}");
    // Counts match the box: the eight posts, and the one post as cage_*.
    assert_eq!(
        (&st["tris"], &st["vertices"], &st["faces"]),
        (&json!(96), &json!(64), &json!(48)),
        "{st}"
    );
    assert_eq!(
        (&st["cage_tris"], &st["cage_vertices"], &st["cage_faces"]),
        (&json!(12), &json!(8), &json!(6)),
        "{st}"
    );
    // The result's counts stay the cage's (ids index it).
    assert_eq!(r["counts"]["faces"], 6, "{r}");
    let q = ok(
        &mut s,
        json!({"op":"query","object":"post","include":["bbox","counts"]}),
    );
    assert_eq!(q["query"]["counts"]["faces"], 6, "{q}");
    assert_eq!(
        q["query"]["counts"]["evaluated"],
        json!({"vertices":64,"edges":96,"faces":48,"triangles":96}),
        "{q}"
    );
    assert!(close(&q["query"]["bbox"]["min"][0], -2.1), "{q}");
    assert!(close(&q["query"]["cage_bbox"]["min"][0], 1.9), "{q}");
    // Edits report the same pair.
    let r = ok(
        &mut s,
        json!({"op":"transform","object":"post","target":"object","translate":[0,1,0]}),
    );
    assert!(close(&r["stats"]["bbox"]["min"][0], -2.1), "{r}");
    assert!(close(&r["stats"]["cage_bbox"]["min"][1], 0.9), "{r}");
    assert_eq!(r["stats"]["tris"], 96, "{r}");
    assert_eq!(r["stats"]["cage_tris"], 12, "{r}");
}

#[test]
fn modifier_integer_errors_say_the_bound() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"fence","size":0.2}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"fence","modifier":{"type":"array","count":4}}),
    );
    for (count, want) in [
        (json!(-1), "count >= 1"),
        (json!(0), "count >= 1"),
        (json!(20000), "count <= 10000"),
    ] {
        let e = err(
            &mut s,
            json!({"op":"set_modifier","object":"fence","index":0,"set":{"count":count}}),
        );
        assert_eq!(e["code"], "invalid_argument", "{e}");
        assert_eq!(e["field"], "set.count", "{e}");
        assert!(
            e["valid_range"].as_str().unwrap().contains(want),
            "{count}: {e}"
        );
        assert!(
            e["message"].as_str().unwrap().contains(want),
            "{count}: {e}"
        );
    }
    // A fraction: a whole number.
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"fence","index":0,"set":{"count":2.5}}),
    );
    assert!(
        e["message"].as_str().unwrap().contains("whole number"),
        "{e}"
    );
    // A wrong type names the type.
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"fence","index":0,"set":{"offset":"far"}}),
    );
    assert_eq!(e["field"], "set.offset", "{e}");
    assert_eq!(e["valid_range"], "number[3]", "{e}");
    // A whole definition and the op itself: the parser names the bound too.
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"fence","modifier":{"type":"array","count":-1}}),
    );
    assert_eq!(e["field"], "modifier.count", "{e}");
    assert_eq!(e["expected"], "int, count >= 1", "{e}");
    let e = err(&mut s, json!({"op":"array","object":"fence","count":-3}));
    assert_eq!(e["field"], "count", "{e}");
    assert_eq!(e["expected"], "int, count >= 1", "{e}");
}

#[test]
fn overlapping_parts_warn_but_stay_valid() {
    // Two boxes joined into one object, overlapping: kitbashing.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"crate"}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"lid","size":0.6,"center":[0.2,0.5,0]}),
    );
    ok(
        &mut s,
        json!({"op":"join","objects":["crate","lid"],"name":"crate"}),
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"crate","include":["validate"]}),
    );
    let v = &q["query"]["validate"];
    assert_eq!(v["valid"], true, "{v}");
    assert!(v["overlapping_parts"].as_u64().unwrap() > 0, "{v}");
    assert!(!v["overlapping_part_pairs"].as_array().unwrap().is_empty());
    assert!(v.get("self_intersections").is_none(), "{v}");
    assert!(v.get("errors").is_none(), "{v}");
    assert!(
        v["warnings"][0].as_str().unwrap().contains("boolean union"),
        "{v}"
    );
}

fn names(s: &Session) -> Vec<String> {
    s.objects().iter().map(|o| o.name.clone()).collect()
}

#[test]
fn batch_is_one_undo_step_with_the_option() {
    let drill = json!([
        {"op":"create_primitive","kind":"cube","name":"block","size":1.5},
        {"op":"create_primitive","kind":"cylinder","name":"drill","radius":0.3,"height":3},
        {"op":"transform","object":"drill","target":"object","translate":[0,0,0.1]},
        {"op":"delete_object","object":"drill"}
    ]);
    // Default: one step per command (the CLI and Rust users).
    let mut s = Session::new();
    ok(&mut s, drill.clone());
    assert_eq!(s.history().undo, 4);

    let mut s = Session::with_options(SessionOptions {
        batch_undo_step: true,
        ..Default::default()
    });
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"torus","name":"t"}),
    );
    ok(&mut s, drill.clone());
    assert_eq!(s.history().undo, 2, "the batch is one step");
    let u = ok(&mut s, json!({"op":"undo"}));
    assert_eq!(u["reverted"], json!(["create_primitive block (+3 more)"]));
    assert_eq!(names(&s), vec!["t"]);
    let r = ok(&mut s, json!({"op":"redo"}));
    assert_eq!(r["reapplied"], json!(["create_primitive block (+3 more)"]));
    assert_eq!(names(&s), vec!["t", "block"]);
    // Single commands are unchanged: one step each.
    ok(
        &mut s,
        json!({"op":"transform","object":"block","target":"object","translate":[1,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"transform","object":"block","target":"object","translate":[1,0,0]}),
    );
    assert_eq!(s.history().undo, 4);
    // A failing batch keeps the commands before the failure, as one step.
    let mut s2 = Session::with_options(SessionOptions {
        batch_undo_step: true,
        ..Default::default()
    });
    let r = run(
        &mut s2,
        json!([
            {"op":"create_primitive","kind":"cube","name":"a"},
            {"op":"create_primitive","kind":"cube","name":"b"},
            {"op":"extrude","object":"nope","distance":1}
        ]),
    );
    assert_eq!(r["failed_index"], 2);
    assert_eq!(s2.history().undo, 1);
    ok(&mut s2, json!({"op":"undo"}));
    assert!(names(&s2).is_empty());
    // undo inside a batch closes the step; later commands open a new one.
    ok(
        &mut s2,
        json!([
            {"op":"create_primitive","kind":"cube","name":"c"},
            {"op":"create_primitive","kind":"cube","name":"d"},
            {"op":"undo"},
            {"op":"create_primitive","kind":"cube","name":"e"}
        ]),
    );
    assert_eq!(names(&s2), vec!["e"]);
    assert_eq!(s2.history().undo, 1);
}

#[cfg(feature = "boolean")]
#[test]
fn boolean_walls_take_the_target_material_when_the_cutter_has_none() {
    use crate::attr::MATERIAL;
    let mats = |s: &Session, o: &str| -> Vec<i32> {
        let m = &s.object(o).unwrap().mesh;
        let l = m
            .attr(AttrDomain::Face, MATERIAL)
            .unwrap()
            .as_i32()
            .unwrap();
        m.faces().map(|f| l[f.raw() as usize]).collect()
    };
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"block","size":1.5}),
    );
    ok(
        &mut s,
        json!({"op":"set_material","object":"block","name":"paint","color":[0.1,0.4,1.0]}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"drill","radius":0.3,"height":3,"segments":16}),
    );
    ok(
        &mut s,
        json!({"op":"boolean","object":"block","with":"drill","mode":"difference"}),
    );
    let m = mats(&s, "block");
    assert!(m.len() > 6);
    assert!(m.iter().all(|&x| x == 0), "every face is paint: {m:?}");
    assert!(
        s.object("drill")
            .unwrap()
            .mesh
            .attr(AttrDomain::Face, MATERIAL)
            .is_none(),
        "the cutter object is unchanged"
    );
    // A cutter with its own material keeps it on the walls.
    ok(
        &mut s,
        json!({"op":"set_material","object":"drill","name":"metal","color":[0.6,0.6,0.6]}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b2","size":1.5}),
    );
    ok(
        &mut s,
        json!({"op":"set_material","object":"b2","name":"paint","color":[0.1,0.4,1.0]}),
    );
    ok(
        &mut s,
        json!({"op":"boolean","object":"b2","with":"drill","mode":"difference"}),
    );
    let m = mats(&s, "b2");
    assert!(m.contains(&0) && m.contains(&1), "{m:?}");
}

#[test]
fn join_warns_about_unpainted_parts() {
    // Goal 5: a chair apron and a boat rail came out grey because their
    // parts had no material; the join reply names them.
    let mut s = Session::new();
    for (n, c) in [("seat", 0.0), ("apron", 1.0), ("rail", 2.0)] {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":n,"center":[c,0,0]}),
        );
    }
    ok(
        &mut s,
        json!({"op":"set_material","object":"seat","name":"oak","color":[0.5,0.3,0.1]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"join","objects":["seat","apron","rail"],"name":"chair"}),
    );
    let w = r["warnings"].as_array().unwrap_or_else(|| panic!("{r}"));
    assert_eq!(w.len(), 1, "{r}");
    let w = w[0].as_str().unwrap();
    assert!(
        w.contains("'apron', 'rail'") && w.contains("set_material") && !w.contains("'seat'"),
        "{w}"
    );
    // All painted, or none painted: nothing to say.
    for paint in [true, false] {
        let mut s = Session::new();
        for n in ["a", "b"] {
            ok(
                &mut s,
                json!({"op":"create_primitive","kind":"cube","name":n}),
            );
            if paint {
                ok(
                    &mut s,
                    json!({"op":"set_material","object":n,"name":"red","color":[1,0,0]}),
                );
            }
        }
        let r = ok(&mut s, json!({"op":"join","objects":["a","b"]}));
        assert!(r.get("warnings").is_none(), "paint {paint}: {r}");
    }
}

#[test]
fn validate_reports_vertices_touching_on_one_surface() {
    // A cube whose corner 0 is moved onto the opposite corner: one closed
    // surface meeting itself at a point (no shared edge).
    let mut m = Mesh::cube(1.0);
    let (a, b) = {
        let vs: Vec<VertId> = m.vertices().collect();
        let p0 = m.position(vs[0]);
        let far = *vs
            .iter()
            .max_by(|x, y| {
                let d = |v: VertId| crate::math::length(sub(m.position(v), p0));
                d(**x).total_cmp(&d(**y))
            })
            .unwrap();
        (vs[0], far)
    };
    let target = m.position(b);
    m.set_position(a, target);
    let info = ops_ext::validate_info(&m);
    assert_eq!(info.touching_vertices, 1, "{info:?}");
    let pair = [a.raw().min(b.raw()), a.raw().max(b.raw())];
    assert_eq!(info.touching_vertex_pairs, vec![pair]);
    // A warning: visible with the pairs and the fix, `valid` unchanged.
    assert!(info.valid, "{info:?}");
    assert!(info.errors.is_empty(), "{info:?}");
    assert!(
        info.warnings
            .iter()
            .any(|e| e.contains("touch") && e.contains("overlapping")),
        "{info:?}"
    );
    assert!(!info.touching_vertices_capped);
    // A plain cube, and two cubes touching at a corner (separate shells,
    // kitbashing), have none.
    let cube = Mesh::cube(1.0);
    assert_eq!(ops_ext::validate_info(&cube).touching_vertices, 0);
    let mut moved = Mesh::cube(1.0);
    for v in moved.vertices().collect::<Vec<_>>() {
        let p = moved.position(v);
        moved.set_position(v, [p[0] + 1.0, p[1] + 1.0, p[2] + 1.0]);
    }
    let both = crate::ops::join_meshes(&[&cube, &moved]).unwrap();
    assert_eq!(ops_ext::validate_info(&both).touching_vertices, 0);
}

#[test]
fn touching_vertices_is_bounded_on_a_mesh_scaled_to_zero() {
    // A 64x64-segment sphere (about 4000 vertices, one shell) scaled to a
    // point: every vertex pair touches. The count stops at 10000 ("10000+")
    // instead of testing ~8M pairs one by one with a neighbour walk each.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"dot","segments":64,"rings":64}),
    );
    let idx = s.find("dot").unwrap();
    let m = &mut s.obj_mut(idx).mesh;
    for v in m.vertices().collect::<Vec<_>>() {
        m.set_position(v, [0.0; 3]);
    }
    let t0 = std::time::Instant::now();
    let info = ops_ext::validate_info(&s.objects[idx].mesh);
    assert_eq!(info.touching_vertices, 10_000, "{info:?}");
    assert!(info.touching_vertices_capped);
    assert_eq!(info.touching_vertex_pairs.len(), 16);
    assert!(
        info.warnings.iter().any(|w| w.starts_with("10000+ ")),
        "{:?}",
        info.warnings
    );
    assert!(t0.elapsed().as_secs_f64() < 20.0, "{:?}", t0.elapsed());
    // Through the command surface too.
    let q = ok(
        &mut s,
        json!({"op":"query","object":"dot","include":["validate"]}),
    );
    assert_eq!(q["query"]["validate"]["touching_vertices_capped"], true);
}
