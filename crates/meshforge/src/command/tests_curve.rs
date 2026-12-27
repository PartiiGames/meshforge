//! Command tests for curve objects: `curve_create`, `curve_edit`,
//! `curve_to_mesh`, the `curve_deform` modifier and text on a curve.

use super::*;
use serde_json::Value;

fn run(s: &mut Session, cmd: Value) -> Value {
    serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap()
}

#[track_caller]
fn ok(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out["result"].clone()
}

#[track_caller]
fn err(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    out["error"].clone()
}

#[track_caller]
fn err_field(s: &mut Session, cmd: Value, field: &str) {
    let e = err(s, cmd.clone());
    assert_eq!(e["field"], field, "{cmd} -> {e}");
}

/// A straight curve of length 4 along x.
fn line(s: &mut Session, name: &str) {
    ok(
        s,
        json!({"op":"curve_create","name":name,"splines":[{"type":"poly","points":[[0,0,0],[4,0,0]]}]}),
    );
}

fn bounds(s: &Session, name: &str) -> crate::Aabb {
    s.object(name).unwrap().evaluated().bounding_box().unwrap()
}

#[track_caller]
fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-4, "{a} against {b}");
}

#[test]
fn curves_are_objects_without_a_mesh() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"curve_create","splines":[{"points":[[0,0,0],[3,4,0]],"handles":"vector"}]}),
    );
    assert_eq!(r["created_objects"], json!(["curve"]));
    assert_eq!(r["curve"]["length"], 5.0);
    assert_eq!(r["curve"]["splines"][0]["type"], "bezier");
    let q = ok(&mut s, json!({"op":"query","object":"curve"}));
    assert_eq!(q["curve"]["spline_count"], 1);
    assert_eq!(q["stats"]["bbox"]["max"], json!([3.0, 4.0, 0.0]));
    let q = ok(&mut s, json!({"op":"query"}));
    assert!(q.to_string().contains("\"splines\":1"), "{q}");
    err_field(&mut s, json!({"op":"query","object":"curve","include":["volume"]}), "include");
    // Mesh commands refuse it and say what to do.
    for c in [
        json!({"op":"subdivide","object":"curve"}),
        json!({"op":"transform","object":"curve","translate":[1,0,0]}),
        json!({"op":"add_modifier","object":"curve","modifier":{"type":"subdivide"}}),
        json!({"op":"duplicate","object":"curve"}),
    ] {
        let e = err(&mut s, c);
        assert!(e["hint"].as_str().unwrap().contains("curve_to_mesh"), "{e}");
    }
    ok(&mut s, json!({"op":"rename_object","object":"curve","name":"rail"}));
    ok(&mut s, json!({"op":"set_visibility","object":"rail","hidden":true}));
    ok(&mut s, json!({"op":"set_visibility","object":"rail","hidden":false}));
    // Export leaves it out, with a warning.
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box"}));
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert!(r["warnings"].to_string().contains("'rail' is a curve"), "{r}");
    ok(&mut s, json!({"op":"delete_object","object":"rail"}));
    assert!(s.object("rail").is_none());
}

#[test]
fn edits_undo_and_checkpoints_restore_curves() {
    let mut s = Session::new();
    line(&mut s, "c");
    ok(&mut s, json!({"op":"checkpoint","name":"a"}));
    let r = ok(
        &mut s,
        json!({"op":"curve_edit","object":"c","points":[{"index":1,"position":[4,3,0]}]}),
    );
    assert_eq!(r["curve"]["length"], 5.0);
    let r = ok(&mut s, json!({"op":"curve_edit","object":"c","translate":[1,0,0]}));
    assert_eq!(r["curve"]["length"], 5.0);
    assert_eq!(r["stats"]["bbox"]["min"][0], 1.0);
    ok(&mut s, json!({"op":"undo"}));
    let len = |s: &mut Session| ok(s, json!({"op":"query","object":"c"}))["curve"]["length"].clone();
    assert_eq!(len(&mut s), 5.0);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(len(&mut s), 4.0);
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(len(&mut s), 5.0);
    ok(&mut s, json!({"op":"restore","name":"a"}));
    assert_eq!(len(&mut s), 4.0);
    ok(&mut s, json!({"op":"undo","steps":10}));
    assert!(s.object("c").is_none());
    // A failed edit changes nothing.
    ok(&mut s, json!({"op":"redo"}));
    err_field(
        &mut s,
        json!({"op":"curve_edit","object":"c","points":[{"index":0,"position":[9,9,9]},{"index":7}]}),
        "points[1].index",
    );
    assert_eq!(len(&mut s), 4.0);
}

#[test]
fn handles_through_commands() {
    let mut s = Session::new();
    // One side given: free, the other mirrored.
    ok(
        &mut s,
        json!({"op":"curve_create","name":"c","splines":[{"points":[[0,0,0],[2,0,0]],"right":[[0,1,0],[2,-1,0]]}]}),
    );
    let get = |s: &Session, i: usize| s.object("c").unwrap().curve().unwrap().splines[0].points[i];
    let p = get(&s, 0);
    assert_eq!((p.left, p.right), ([0.0, -1.0, 0.0], [0.0, 1.0, 0.0]));
    assert_eq!(p.left_type, crate::curve::HandleType::Free);
    // Handles move with their point; aligned turns the right one.
    ok(
        &mut s,
        json!({"op":"curve_edit","object":"c","points":[{"index":0,"offset":[1,0,0]},{"index":1,"handles":"aligned","left":[1,0,0]}]}),
    );
    assert_eq!(get(&s, 0).right, [1.0, 1.0, 0.0]);
    let p = get(&s, 1);
    assert_eq!(p.left, [1.0, 0.0, 0.0]);
    near(p.right[0], 3.0);
    near(p.right[1], 0.0);
    // Placing an automatic handle frees it.
    ok(&mut s, json!({"op":"curve_edit","object":"c","points":[{"index":0,"handles":"auto"}]}));
    ok(&mut s, json!({"op":"curve_edit","object":"c","points":[{"index":0,"right":[0,2,0]}]}));
    assert_eq!(get(&s, 0).right_type, crate::curve::HandleType::Free);
    assert_eq!(get(&s, 0).left_type, crate::curve::HandleType::Auto);
}

#[test]
fn curve_to_mesh_makes_solids_with_tags() {
    let mut s = Session::new();
    line(&mut s, "c");
    let r = ok(
        &mut s,
        json!({"op":"curve_to_mesh","object":"c","bevel_depth":0.5,"bevel_resolution":2}),
    );
    assert_eq!(r["created_objects"], json!(["c_mesh"]));
    assert_eq!(r["closed"], true);
    assert_eq!(r["counts"]["faces"], 8 + 2);
    let b = bounds(&s, "c_mesh");
    near(b.max[0], 4.0);
    near(b.max[2], 0.5);
    for (tag, n) in [("side", 8), ("cap", 2), ("cap_start", 1), ("cap_end", 1)] {
        let r = ok(&mut s, json!({"op":"select","object":"c_mesh","select":{"tag":tag}}));
        assert_eq!(r["selection"]["count"], n, "{tag}");
    }
    let r = ok(&mut s, json!({"op":"curve_to_mesh","object":"c","extrude":0.3}));
    assert_eq!(r["created_objects"], json!(["c_mesh.1"]));
    assert_eq!(r["closed"], false);
    // A plate with a hole.
    ok(
        &mut s,
        json!({"op":"curve_create","name":"f","flat":true,"splines":[
            {"type":"poly","cyclic":true,"points":[[-1,-1,0],[1,-1,0],[1,1,0],[-1,1,0]]},
            {"type":"poly","cyclic":true,"points":[[-0.5,-0.5,0],[0.5,-0.5,0],[0.5,0.5,0],[-0.5,0.5,0]]}]}),
    );
    let r = ok(&mut s, json!({"op":"curve_to_mesh","object":"f","name":"plate","extrude":0.25}));
    assert_eq!(r["closed"], true);
    let q = ok(&mut s, json!({"op":"query","object":"plate","include":["volume"]}));
    near(q["query"]["volume"].as_f64().unwrap() as f32, 1.5);
    // Undo removes the mesh and keeps the curve.
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.object("plate").is_none() && s.object("f").is_some());
}

#[test]
fn profiles_and_tapers_by_name() {
    let mut s = Session::new();
    line(&mut s, "c");
    ok(
        &mut s,
        json!({"op":"curve_create","name":"half","splines":[{"type":"poly","points":[[0,1,0],[1,0.5,0]]}]}),
    );
    ok(
        &mut s,
        json!({"op":"curve_create","name":"tri","splines":[{"type":"poly","cyclic":true,"points":[[-1,0,0],[1,0,0],[0,1,0]]}]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"curve_to_mesh","object":"c","name":"m","profile_object":"tri","taper":"half"}),
    );
    assert_eq!(r["closed"], true);
    let m = s.object("m").unwrap();
    for v in m.mesh.vertices() {
        let p = m.mesh.position(v);
        let k = 1.0 - p[0] / 8.0;
        assert!(p[2] == 0.0 || (p[2] - k).abs() < 1e-5, "{p:?}");
    }
    for (c, f) in [
        (json!({"op":"curve_to_mesh","object":"c"}), "bevel_depth"),
        (json!({"op":"curve_to_mesh","object":"c","bevel_depth":-1}), "bevel_depth"),
        (json!({"op":"curve_to_mesh","object":"c","bevel_depth":1,"bevel_resolution":65}), "bevel_resolution"),
        (json!({"op":"curve_to_mesh","object":"c","bevel_depth":1,"fill":"both"}), "fill"),
        (json!({"op":"curve_to_mesh","object":"c","bevel_depth":1,"offset":0.1}), "offset"),
        (json!({"op":"curve_to_mesh","object":"c","bevel_depth":1,"taper_mode":"add"}), "taper_mode"),
        (json!({"op":"curve_to_mesh","object":"c","profile":[[0,0],[1,0],[2,0]]}), "profile"),
        (json!({"op":"curve_to_mesh","object":"c","profile":[[0,0],[1,0],[0,1]],"extrude":1}), "extrude"),
        (json!({"op":"curve_to_mesh","object":"c","profile":[[0,0],[1,0],[0,1]],"profile_object":"tri"}), "profile_object"),
    ] {
        err_field(&mut s, c, f);
    }
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box"}));
    let e = err(&mut s, json!({"op":"curve_to_mesh","object":"box","bevel_depth":1}));
    assert!(e["reason"].as_str().unwrap().contains("not a curve object"), "{e}");
    let e = err(&mut s, json!({"op":"curve_to_mesh","object":"c","bevel_depth":1,"taper":"gone"}));
    assert_eq!(e["code"], "unknown_object");
}

#[test]
fn bad_splines_name_their_field() {
    let mut s = Session::new();
    let p = json!([[0, 0, 0], [1, 0, 0]]);
    for (spline, f) in [
        (json!({"points":[]}), "splines[0].points"),
        (json!({"points":p,"radius":[1]}), "splines[0].radius"),
        (json!({"points":p,"radius":[1,-1]}), "splines[0].radius"),
        (json!({"points":p,"handles":["auto"]}), "splines[0].handles"),
        (json!({"points":p,"handles":"free"}), "splines[0].left"),
        (json!({"points":p,"weights":[1,1]}), "splines[0].weights"),
        (json!({"points":p,"type":"poly","handles":"auto"}), "splines[0].handles"),
        (json!({"points":p,"type":"nurbs","order":7}), "splines[0].order"),
        (json!({"points":p,"type":"nurbs","weights":[1,0]}), "splines[0].weights"),
        (json!({"points":p,"type":"nurbs","cyclic":true,"endpoint":true}), "splines[0].endpoint"),
        (json!({"points":p,"resolution":0}), "splines[0].resolution"),
        (json!({"points":[[0,0,0],[2e9,0,0]]}), "splines[0].points"),
    ] {
        err_field(&mut s, json!({"op":"curve_create","splines":[spline]}), f);
    }
    err_field(&mut s, json!({"op":"curve_create","splines":[]}), "splines");
    line(&mut s, "c");
    err_field(&mut s, json!({"op":"curve_edit","object":"c","order":3}), "order");
    err_field(&mut s, json!({"op":"curve_edit","object":"c","resolution":0}), "resolution");
    err_field(&mut s, json!({"op":"curve_edit","object":"c","spline":1}), "spline");
    // One point has no surface: an error, never an empty mesh.
    ok(&mut s, json!({"op":"curve_create","name":"dot","splines":[{"points":[[0,0,0]]}]}));
    err(&mut s, json!({"op":"curve_to_mesh","object":"dot","bevel_depth":1}));
}

#[test]
fn the_face_budget_is_checked_before_building() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    ok(
        &mut s,
        json!({"op":"curve_create","name":"c","resolution":1024,"splines":[{"points":[[0,0,0],[1,1,0],[2,0,0]]}]}),
    );
    let e = err(
        &mut s,
        json!({"op":"curve_to_mesh","object":"c","bevel_depth":0.1,"bevel_resolution":64}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
}

#[test]
fn curve_deform_follows_edits_renames_and_deletes() {
    let mut s = Session::new();
    line(&mut s, "c");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"road","nx":16,"ny":2,"size_x":2,"size_y":0.5}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"road","modifier":{"type":"curve_deform","curve":"c","stretch":true,"bounds":true}}),
    );
    let b = bounds(&s, "road");
    near(b.min[0], 0.0);
    near(b.max[0], 4.0);
    ok(
        &mut s,
        json!({"op":"curve_edit","object":"c","points":[{"index":1,"position":[0,6,0]}]}),
    );
    near(bounds(&s, "road").max[1], 6.0);
    ok(&mut s, json!({"op":"rename_object","object":"c","name":"way"}));
    ok(&mut s, json!({"op":"curve_edit","object":"way","translate":[0,1,0]}));
    near(bounds(&s, "road").max[1], 7.0);
    ok(&mut s, json!({"op":"undo"}));
    near(bounds(&s, "road").max[1], 6.0);
    // The cage never moved.
    near(s.object("road").unwrap().mesh.bounding_box().unwrap().max[0], 1.0);
    // Meshes and curves do not stand in for each other.
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box"}));
    err(
        &mut s,
        json!({"op":"add_modifier","object":"road","modifier":{"type":"curve_deform","curve":"box"}}),
    );
    err(
        &mut s,
        json!({"op":"add_modifier","object":"road","modifier":{"type":"boolean","mode":"union","with":"way"}}),
    );
    err(
        &mut s,
        json!({"op":"add_modifier","object":"road","modifier":{"type":"curve_deform","curve":"nope"}}),
    );
    // Applying bakes it.
    ok(&mut s, json!({"op":"apply_modifier","object":"road"}));
    near(s.object("road").unwrap().mesh.bounding_box().unwrap().max[1], 6.0);
}

#[test]
fn a_deleted_curve_leaves_a_clear_message() {
    let mut s = Session::new();
    line(&mut s, "c");
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box"}));
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"box","modifier":{"type":"curve_deform","curve":"c"}}),
    );
    let out = run(&mut s, json!({"op":"delete_object","object":"c"}));
    // Refused or reported, as for a boolean's operand; never silent.
    assert!(out.to_string().contains("box"), "{out}");
}

#[test]
fn text_follows_a_curve() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"curve_create","name":"up","splines":[{"type":"poly","points":[[1,0,0],[1,10,0]]}]}),
    );
    let flat = ok(&mut s, json!({"op":"create_text","text":"HH","name":"a","align":"left"}));
    let r = ok(
        &mut s,
        json!({"op":"create_text","text":"HH","name":"b","align":"left","curve":"up"}),
    );
    assert!(r.get("warnings").is_none(), "{r}");
    assert_eq!(flat["counts"], r["counts"]);
    let (a, b) = (bounds(&s, "a"), bounds(&s, "b"));
    // Reads upwards, letters to the left of the line, front still +z.
    near(b.max[1] - b.min[1], a.max[0] - a.min[0]);
    near(b.max[0], 1.0);
    near(b.min[0], 0.0);
    near(b.max[2], a.max[2]);
    let r = ok(
        &mut s,
        json!({"op":"create_text","text":"HH","name":"c","align":"left","curve":"up","curve_offset":9.5}),
    );
    assert!(r["warnings"].to_string().contains("past the curve"), "{r}");
    err_field(&mut s, json!({"op":"create_text","text":"H","curve_offset":1}), "curve_offset");
    err_field(&mut s, json!({"op":"create_text","text":"H","curve":"a"}), "curve");
}
