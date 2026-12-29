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
    err_field(
        &mut s,
        json!({"op":"query","object":"curve","include":["volume"]}),
        "include",
    );
    // Mesh commands refuse it and say what to do.
    for c in [
        json!({"op":"subdivide","object":"curve"}),
        json!({"op":"transform","object":"curve","translate":[1,0,0]}),
        json!({"op":"add_modifier","object":"curve","modifier":{"type":"subdivide"}}),
        json!({"op":"duplicate","object":"curve"}),
        json!({"op":"duplicate","object":"curve","linked":true}),
        json!({"op":"export_stl","objects":["curve"]}),
    ] {
        let e = err(&mut s, c);
        assert!(e["hint"].as_str().unwrap().contains("curve_to_mesh"), "{e}");
    }
    ok(
        &mut s,
        json!({"op":"rename_object","object":"curve","name":"rail"}),
    );
    ok(
        &mut s,
        json!({"op":"set_visibility","object":"rail","hidden":true}),
    );
    ok(
        &mut s,
        json!({"op":"set_visibility","object":"rail","hidden":false}),
    );
    // Export leaves it out, with a warning.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert!(
        r["warnings"]
            .to_string()
            .contains("'rail': curves were left out"),
        "{r}"
    );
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
    let r = ok(
        &mut s,
        json!({"op":"curve_edit","object":"c","translate":[1,0,0]}),
    );
    assert_eq!(r["curve"]["length"], 5.0);
    assert_eq!(r["stats"]["bbox"]["min"][0], 1.0);
    ok(&mut s, json!({"op":"undo"}));
    let len =
        |s: &mut Session| ok(s, json!({"op":"query","object":"c"}))["curve"]["length"].clone();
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
    ok(
        &mut s,
        json!({"op":"curve_edit","object":"c","points":[{"index":0,"handles":"auto"}]}),
    );
    ok(
        &mut s,
        json!({"op":"curve_edit","object":"c","points":[{"index":0,"right":[0,2,0]}]}),
    );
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
        let r = ok(
            &mut s,
            json!({"op":"select","object":"c_mesh","select":{"tag":tag}}),
        );
        assert_eq!(r["selection"]["count"], n, "{tag}");
    }
    let r = ok(
        &mut s,
        json!({"op":"curve_to_mesh","object":"c","extrude":0.3}),
    );
    assert_eq!(r["created_objects"], json!(["c_mesh.1"]));
    assert_eq!(r["closed"], false);
    // A plate with a hole.
    ok(
        &mut s,
        json!({"op":"curve_create","name":"f","flat":true,"splines":[
            {"type":"poly","cyclic":true,"points":[[-1,-1,0],[1,-1,0],[1,1,0],[-1,1,0]]},
            {"type":"poly","cyclic":true,"points":[[-0.5,-0.5,0],[0.5,-0.5,0],[0.5,0.5,0],[-0.5,0.5,0]]}]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"curve_to_mesh","object":"f","name":"plate","extrude":0.25}),
    );
    assert_eq!(r["closed"], true);
    let q = ok(
        &mut s,
        json!({"op":"query","object":"plate","include":["volume"]}),
    );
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
        (
            json!({"op":"curve_to_mesh","object":"c","bevel_depth":-1}),
            "bevel_depth",
        ),
        (
            json!({"op":"curve_to_mesh","object":"c","bevel_depth":1,"bevel_resolution":65}),
            "bevel_resolution",
        ),
        (
            json!({"op":"curve_to_mesh","object":"c","bevel_depth":1,"fill":"both"}),
            "fill",
        ),
        (
            json!({"op":"curve_to_mesh","object":"c","bevel_depth":1,"offset":0.1}),
            "offset",
        ),
        (
            json!({"op":"curve_to_mesh","object":"c","bevel_depth":1,"taper_mode":"add"}),
            "taper_mode",
        ),
        (
            json!({"op":"curve_to_mesh","object":"c","profile":[[0,0],[1,0],[2,0]]}),
            "profile",
        ),
        (
            json!({"op":"curve_to_mesh","object":"c","profile":[[0,0],[1,0],[0,1]],"extrude":1}),
            "extrude",
        ),
        (
            json!({"op":"curve_to_mesh","object":"c","profile":[[0,0],[1,0],[0,1]],"profile_object":"tri"}),
            "profile_object",
        ),
    ] {
        err_field(&mut s, c, f);
    }
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    let e = err(
        &mut s,
        json!({"op":"curve_to_mesh","object":"box","bevel_depth":1}),
    );
    assert!(
        e["reason"].as_str().unwrap().contains("not a curve object"),
        "{e}"
    );
    let e = err(
        &mut s,
        json!({"op":"curve_to_mesh","object":"c","bevel_depth":1,"taper":"gone"}),
    );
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
        (
            json!({"points":p,"type":"poly","handles":"auto"}),
            "splines[0].handles",
        ),
        (
            json!({"points":p,"type":"nurbs","order":7}),
            "splines[0].order",
        ),
        (
            json!({"points":p,"type":"nurbs","weights":[1,0]}),
            "splines[0].weights",
        ),
        (
            json!({"points":p,"type":"nurbs","cyclic":true,"endpoint":true}),
            "splines[0].endpoint",
        ),
        (json!({"points":p,"resolution":0}), "splines[0].resolution"),
        (json!({"points":[[0,0,0],[2e9,0,0]]}), "splines[0].points"),
    ] {
        err_field(&mut s, json!({"op":"curve_create","splines":[spline]}), f);
    }
    err_field(&mut s, json!({"op":"curve_create","splines":[]}), "splines");
    line(&mut s, "c");
    err_field(
        &mut s,
        json!({"op":"curve_edit","object":"c","order":3}),
        "order",
    );
    err_field(
        &mut s,
        json!({"op":"curve_edit","object":"c","resolution":0}),
        "resolution",
    );
    err_field(
        &mut s,
        json!({"op":"curve_edit","object":"c","spline":1}),
        "spline",
    );
    // One point has no surface: an error, never an empty mesh.
    ok(
        &mut s,
        json!({"op":"curve_create","name":"dot","splines":[{"points":[[0,0,0]]}]}),
    );
    err(
        &mut s,
        json!({"op":"curve_to_mesh","object":"dot","bevel_depth":1}),
    );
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
    ok(
        &mut s,
        json!({"op":"rename_object","object":"c","name":"way"}),
    );
    ok(
        &mut s,
        json!({"op":"curve_edit","object":"way","translate":[0,1,0]}),
    );
    near(bounds(&s, "road").max[1], 7.0);
    ok(&mut s, json!({"op":"undo"}));
    near(bounds(&s, "road").max[1], 6.0);
    // The cage never moved.
    near(
        s.object("road").unwrap().mesh.bounding_box().unwrap().max[0],
        1.0,
    );
    // Meshes and curves do not stand in for each other.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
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
    near(
        s.object("road").unwrap().mesh.bounding_box().unwrap().max[1],
        6.0,
    );
}

#[test]
fn a_deleted_curve_leaves_a_clear_message() {
    let mut s = Session::new();
    line(&mut s, "c");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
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
    let flat = ok(
        &mut s,
        json!({"op":"create_text","text":"HH","name":"a","align":"left"}),
    );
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
    err_field(
        &mut s,
        json!({"op":"create_text","text":"H","curve_offset":1}),
        "curve_offset",
    );
    err_field(
        &mut s,
        json!({"op":"create_text","text":"H","curve":"a"}),
        "curve",
    );
}

/// Curves among parents, linked copies, empties, exports and checkpoints.
#[test]
fn curves_in_a_scene_tree() {
    let mut s = Session::new();
    line(&mut s, "rail");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    ok(&mut s, json!({"op":"add_empty","name":"group"}));
    // No transform, so no place in the tree.
    for (c, f) in [
        (
            json!({"op":"parent","objects":["rail"],"to":"group"}),
            "objects",
        ),
        (
            json!({"op":"parent","objects":["box","rail"],"to":"group"}),
            "objects",
        ),
        (json!({"op":"parent","objects":["box"],"to":"rail"}), "to"),
        (json!({"op":"add_empty","parent":"rail"}), "parent"),
        (
            json!({"op":"set_transform","object":"rail","translate":[1,0,0]}),
            "object",
        ),
        (
            json!({"op":"set_origin","object":"rail","to":"world"}),
            "object",
        ),
        (
            json!({"op":"scatter","objects":["rail"],"on":"box","count":3}),
            "objects",
        ),
        (
            json!({"op":"scatter","objects":["box"],"on":"rail","count":3}),
            "on",
        ),
        (
            json!({"op":"curve_to_mesh","object":"group","bevel_depth":1}),
            "object",
        ),
        (
            json!({"op":"curve_edit","object":"box","translate":[1,0,0]}),
            "object",
        ),
        (
            json!({"op":"create_text","text":"a","curve":"group"}),
            "curve",
        ),
    ] {
        err_field(&mut s, c, f);
    }
    assert!(
        s.object("rail").unwrap().node().is_none(),
        "a refused command left a node"
    );
    ok(
        &mut s,
        json!({"op":"collection","name":"paths","objects":["rail"]}),
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"rail","include":["transform"]}),
    );
    assert_eq!(q["query"]["node"]["kind"], "curve", "{q}");
    assert_eq!(q["query"]["node"]["collections"], json!(["paths"]));
    let q = ok(
        &mut s,
        json!({"op":"query","objects":"*","include":["transform","bbox","counts"]}),
    );
    assert!(q.to_string().contains("\"kind\":\"curve\""), "{q}");

    // A follower keeps to the curve wherever its parent goes, and cannot be
    // linked; its baked mesh can.
    ok(
        &mut s,
        json!({"op":"parent","objects":["box"],"to":"group"}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"box","modifier":{"type":"curve_deform","curve":"rail"}}),
    );
    let e = err(
        &mut s,
        json!({"op":"duplicate","object":"box","name":"two","linked":true}),
    );
    assert!(e.to_string().contains("has modifiers"), "{e}");
    ok(
        &mut s,
        json!({"op":"curve_to_mesh","object":"rail","name":"tube","bevel_depth":0.1,"bevel_resolution":0}),
    );
    ok(
        &mut s,
        json!({"op":"duplicate","object":"tube","name":"tube2","linked":true,"translate":[0,5,0]}),
    );
    // A linked copy, or a set of them, is no curve; a curve is no operand.
    err_field(
        &mut s,
        json!({"op":"curve_to_mesh","object":"tube2","bevel_depth":1}),
        "object",
    );
    err_field(
        &mut s,
        json!({"op":"curve_to_mesh","object":"rail","profile_object":"tube2"}),
        "profile_object",
    );
    err_field(
        &mut s,
        json!({"op":"add_modifier","object":"tube2","modifier":{"type":"curve_deform","curve":"rail"}}),
        "object",
    );
    err_field(
        &mut s,
        json!({"op":"add_modifier","object":"box","modifier":{"type":"shrinkwrap","target":"rail"}}),
        "target",
    );

    // Every writer leaves the curve out and says so.
    for op in ["export_glb", "export_obj", "export_ply", "export_3mf"] {
        let r = ok(&mut s, json!({"op":op}));
        let w = r["warnings"].to_string();
        assert!(
            w.contains("'rail'") && w.contains("curve_to_mesh"),
            "{op}: {w}"
        );
    }
    let whole = ok(&mut s, json!({"op":"export_stl"}));
    ok(&mut s, json!({"op":"checkpoint","name":"a"}));
    ok(&mut s, json!({"op":"delete_object","object":"rail"}));
    assert!(s.object("rail").is_none() && s.object("tube2").is_some());
    ok(&mut s, json!({"op":"restore","name":"a"}));
    assert_eq!(
        s.object("rail").unwrap().node().unwrap().collections,
        ["paths"]
    );
    assert_eq!(
        ok(&mut s, json!({"op":"export_stl"}))["stl_base64"],
        whole["stl_base64"]
    );

    // Only a curve: nothing to write.
    let mut s = Session::new();
    line(&mut s, "rail");
    for op in ["export_glb", "export_obj", "export_stl"] {
        assert_eq!(err(&mut s, json!({"op":op}))["code"], "export", "{op}");
    }
}

#[test]
fn a_deformed_mesh_outlives_its_curve() {
    let mut s = Session::new();
    line(&mut s, "c");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    let plain = bounds(&s, "box");
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"box","modifier":{"type":"curve_deform","curve":"c","bounds":true}}),
    );
    let bent = bounds(&s, "box");
    assert_ne!(plain, bent);
    let r = ok(&mut s, json!({"op":"delete_object","object":"c"}));
    assert!(r["warnings"].to_string().contains("curve"), "{r}");
    assert_eq!(
        bounds(&s, "box"),
        plain,
        "the stage passes its input through"
    );
    // A mesh that takes the name is no curve; a curve that does is followed.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    assert_eq!(bounds(&s, "box"), plain);
    ok(&mut s, json!({"op":"undo","steps":2}));
    assert_eq!(bounds(&s, "box"), bent);
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(bounds(&s, "box"), plain);
    line(&mut s, "c");
    assert_eq!(bounds(&s, "box"), bent);
}

#[test]
fn a_curve_may_be_its_own_profile_and_taper() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"curve_create","name":"c","splines":[{"points":[[0,1,0],[1,2,0],[2,1,0]]}]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"curve_to_mesh","object":"c","profile_object":"c","taper":"c"}),
    );
    assert_eq!(r["closed"], false);
    ok(
        &mut s,
        json!({"op":"curve_to_mesh","object":"c","bevel_depth":0.1,"taper":"c"}),
    );
}

/// The largest curves stay quick and within memory: refused, or done.
#[test]
fn extreme_sizes_are_refused_or_quick() {
    let mut s = Session::new();
    let pts = |n: usize, d: f64| {
        (0..n)
            .map(|i| json!([i as f64 * d, (i % 2) as f64, 0]))
            .collect::<Vec<_>>()
    };
    // 2,000 points at resolution 1024 pass the limit on samples.
    let e = err(
        &mut s,
        json!({"op":"curve_create","splines":[{"points":pts(2000, 1.0),"resolution":1024}]}),
    );
    assert!(
        e["reason"].as_str().unwrap().contains("at most 1000000"),
        "{e}"
    );
    // A taper with as many samples as the path it scales.
    ok(
        &mut s,
        json!({"op":"curve_create","name":"long","splines":[{"type":"poly","points":pts(90_000, 0.5)}]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"curve_to_mesh","object":"long","extrude":1,"taper":"long"}),
    );
    assert!(r["counts"]["faces"].as_u64().unwrap() > 80_000, "{r}");
    // All points in one place.
    let same = vec![json!([3, 3, 3]); 50_000];
    ok(
        &mut s,
        json!({"op":"curve_create","name":"dot","splines":[{"points":same,"cyclic":true}]}),
    );
    err(
        &mut s,
        json!({"op":"curve_to_mesh","object":"dot","bevel_depth":1}),
    );
    let mut most = vec![json!([3, 3, 3]); 40_000];
    most.push(json!([4, 3, 3]));
    ok(
        &mut s,
        json!({"op":"curve_create","name":"two","splines":[{"type":"poly","points":most}]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"curve_to_mesh","object":"two","bevel_depth":0.1,"bevel_resolution":0}),
    );
    assert_eq!(r["counts"]["faces"], 4 + 2);
    // Thousands of outlines to nest: too much work, said so.
    let rings: Vec<Value> = (0..20_000)
        .map(|i| {
            let x = i as f64 * 2.0;
            json!({"type":"poly","cyclic":true,"points":[[x,0,0],[x+1.0,0,0],[x,1,0]]})
        })
        .collect();
    ok(
        &mut s,
        json!({"op":"curve_create","name":"many","flat":true,"splines":rings}),
    );
    err_field(
        &mut s,
        json!({"op":"curve_to_mesh","object":"many"}),
        "fill",
    );
}

/// Closing a NURBS and opening it again gives the same curve.
#[test]
fn a_nurbs_opened_again_reaches_its_ends() {
    for endpoint in [true, false] {
        let mut s = Session::new();
        let p = json!([[0, 0, 0], [1, 2, 0], [3, 2, 0], [4, 0, 1]]);
        ok(
            &mut s,
            json!({"op":"curve_create","name":"n","splines":[{"type":"nurbs","points":p,"endpoint":endpoint}]}),
        );
        let length = |s: &mut Session| {
            ok(s, json!({"op":"query","object":"n"}))["curve"]["length"]
                .as_f64()
                .unwrap()
        };
        let open = length(&mut s);
        ok(
            &mut s,
            json!({"op":"curve_edit","object":"n","cyclic":true}),
        );
        assert_ne!(length(&mut s), open);
        ok(
            &mut s,
            json!({"op":"curve_edit","object":"n","cyclic":false}),
        );
        assert_eq!(length(&mut s), open);
        // One made cyclic opens with its ends reached, the default.
        ok(
            &mut s,
            json!({"op":"curve_create","name":"c","splines":[{"type":"nurbs","points":p,"cyclic":true}]}),
        );
        ok(
            &mut s,
            json!({"op":"curve_edit","object":"c","cyclic":false}),
        );
        ok(
            &mut s,
            json!({"op":"curve_edit","object":"n","endpoint":true}),
        );
        let c = ok(&mut s, json!({"op":"query","object":"c"}));
        assert_eq!(c["curve"]["length"], length(&mut s));
    }
}

/// `n` bars across `n` bars, 1 wide and 1 apart.
fn crossing_bars(n: usize) -> Vec<Value> {
    let bar = |i: usize, up: bool| {
        let (a, b) = (i as f64 * 2.0, i as f64 * 2.0 + 1.0);
        let p = [[-1.0, a], [80.0, a], [80.0, b], [-1.0, b]];
        let p: Vec<Value> = p
            .iter()
            .map(|q| {
                if up {
                    json!([q[1], q[0], 0])
                } else {
                    json!([q[0], q[1], 0])
                }
            })
            .collect();
        json!({"type":"poly","cyclic":true,"points":p})
    };
    (0..2 * n).map(|i| bar(i / 2, i % 2 == 0)).collect()
}

/// More crossings than the fill's allowance: refused, saying what helps.
#[test]
fn too_many_crossings_are_refused_with_their_own_hint() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"curve_create","name":"c","flat":true,"splines":crossing_bars(40)}),
    );
    let e = err(
        &mut s,
        json!({"op":"curve_to_mesh","object":"c","extrude":1}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "fill", "{e}");
    let hint = e["hint"].as_str().unwrap();
    assert!(hint.contains("outlines that cross"), "{e}");
    assert_eq!(s.objects().len(), 1);
    // An outline without an area keeps the other hint.
    ok(
        &mut s,
        json!({"op":"curve_create","name":"l","flat":true,"splines":[
            {"type":"poly","cyclic":true,"points":[[0,0,0],[1,0,0],[2,0,0]]}]}),
    );
    let e = err(
        &mut s,
        json!({"op":"curve_to_mesh","object":"l","extrude":1}),
    );
    assert!(e["hint"].as_str().unwrap().contains("three points"), "{e}");
}

/// Merging crossing outlines can make more faces than their points promise.
#[test]
fn crossing_outlines_keep_to_the_face_budget() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    ok(
        &mut s,
        json!({"op":"curve_create","name":"c","flat":true,"splines":crossing_bars(12)}),
    );
    let e = err(
        &mut s,
        json!({"op":"curve_to_mesh","object":"c","extrude":1}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(s.objects().len(), 1);
    ok(&mut s, json!({"op":"set_limits","max_faces":200_000}));
    let r = ok(
        &mut s,
        json!({"op":"curve_to_mesh","object":"c","extrude":1}),
    );
    assert!(r["counts"]["faces"].as_u64().unwrap() > 1000, "{r}");
    assert_eq!(r["closed"], true);
}

/// Small deterministic generator (xorshift64*).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 33) % n as u64) as usize
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    fn pick<T: Clone>(&mut self, v: &[T]) -> T {
        v[self.below(v.len())].clone()
    }
    /// Mostly an ordinary number, sometimes one at or past a limit.
    fn num(&mut self) -> Value {
        if self.one_in(500) {
            return self.pick(&[
                json!(1e9),
                json!(-1e9),
                json!(2e9),
                json!(1e-30),
                json!(-1e-12),
                json!(1e39),
                json!(1e-45),
                json!(1e300),
                json!(null),
                json!("1"),
                json!(-0.0),
            ]);
        }
        if self.one_in(4) {
            return json!(self.below(3) as i64 - 1);
        }
        json!((self.below(2001) as f64 - 1000.0) / 250.0)
    }
    fn point(&mut self) -> Value {
        json!([self.num(), self.num(), self.num()])
    }
    fn nums(&mut self, n: usize) -> Value {
        (0..n).map(|_| self.num()).collect()
    }
    fn spline(&mut self) -> Value {
        let kind = self.pick(&["bezier", "poly", "nurbs"]);
        let n = if self.one_in(30) {
            self.below(2)
        } else {
            2 + self.below(6)
        };
        let mut pts: Vec<Value> = (0..n).map(|_| self.point()).collect();
        if n > 1 && self.one_in(4) {
            let (a, b) = (self.below(n), self.below(n));
            pts[a] = pts[b].clone();
        }
        if self.one_in(40) {
            pts = vec![self.point(); 2000];
            pts.push(self.point());
        }
        let n = pts.len();
        let mut s = json!({"type":kind,"points":pts,"cyclic":self.one_in(2)});
        if self.one_in(2) {
            s["resolution"] = self.pick(&[
                json!(1),
                json!(2),
                json!(5),
                json!(12),
                json!(1024),
                json!(0),
                json!(9999),
            ]);
        }
        if self.one_in(3) {
            s["tilt_deg"] = self.nums(n);
        }
        if self.one_in(3) {
            s["radius"] = (0..n)
                .map(|_| self.pick(&[json!(0), json!(1), json!(0.5), json!(3)]))
                .collect();
        }
        if kind == "bezier" && self.one_in(2) {
            let t = |r: &mut Rng| r.pick(&["auto", "vector", "aligned", "free"]);
            s["handles"] = (0..n).map(|_| json!(t(self))).collect();
            s["handles_right"] = json!(t(self));
            s["left"] = (0..n).map(|_| self.point()).collect();
            if self.one_in(2) {
                s["right"] = (0..n).map(|_| self.point()).collect();
            }
        }
        if kind == "nurbs" && self.one_in(2) {
            s["order"] = json!(1 + self.below(7));
            s["weights"] = (0..n)
                .map(|_| self.pick(&[json!(1), json!(1e-6), json!(1e6), json!(2)]))
                .collect();
        }
        s
    }
    fn command(&mut self, s: &Session) -> Value {
        let curves = ["c0", "c1", "c2"];
        let meshes = ["m0", "m1", "m2"];
        let any = ["c0", "c1", "c2", "m0", "m1", "m2", "gone"];
        // Mostly names that are there.
        let there = |v: &[&'static str], curve: bool| -> Vec<&'static str> {
            let is = |n: &str| s.object(n).is_some_and(|o| o.curve().is_some() == curve);
            let have: Vec<_> = v.iter().copied().filter(|n| is(n)).collect();
            if have.is_empty() {
                v.to_vec()
            } else {
                have
            }
        };
        let odd = self.one_in(12);
        let curve = if odd {
            self.pick(&any)
        } else {
            self.pick(&there(&curves, true))
        };
        let new = self.pick(if odd { &any[..] } else { &curves[..] });
        let old = self.pick(&there(&meshes, false));
        let mesh = if self.one_in(12) {
            self.pick(&any)
        } else {
            self.pick(&meshes)
        };
        match self.below(24) {
            0..=4 => {
                let splines: Vec<Value> = (0..1 + self.below(3)).map(|_| self.spline()).collect();
                json!({"op":"curve_create","name":new,"splines":splines,"flat":self.one_in(2),
                    "twist":self.pick(&["minimum", "z_up", "y_up"])})
            }
            5..=6 => {
                let mut c = json!({"op":"curve_edit","object":curve});
                match self.below(5) {
                    0 => c["splines"] = json!([self.spline()]),
                    1 => c["translate"] = self.point(),
                    2 => c["flat"] = json!(self.one_in(2)),
                    3 => c["cyclic"] = json!(self.one_in(2)),
                    _ => {
                        let k = self.pick(&["position", "offset", "left", "right"]);
                        let mut p = json!({"index":self.below(6),"radius":self.num(),"tilt_deg":self.num()});
                        p[k] = self.point();
                        c["points"] = json!([p]);
                    }
                }
                c
            }
            7..=12 => {
                let mut c = json!({"op":"curve_to_mesh","object":curve,"name":mesh});
                match self.below(8) {
                    0 => c["profile_object"] = json!(self.pick(&any)),
                    1 => c["profile"] = (0..2 + self.below(5)).map(|_| self.nums(2)).collect(),
                    _ => {
                        c["bevel_depth"] =
                            self.pick(&[json!(0), json!(0.1), json!(2), json!(1e-20), json!(1e9)]);
                        c["bevel_resolution"] =
                            self.pick(&[json!(0), json!(1), json!(4), json!(12), json!(64)]);
                        if self.one_in(40) {
                            c["bevel_resolution"] = json!(65);
                        }
                        c["extrude"] = self.pick(&[json!(0), json!(0.2), json!(1e-9)]);
                    }
                }
                if self.one_in(6) {
                    c["taper"] = json!(self.pick(&any[..4]));
                    c["taper_mode"] = json!(self.pick(&["override", "multiply", "add"]));
                }
                if self.one_in(30) {
                    c["offset"] = self.num();
                }
                if self.one_in(8) {
                    c["fill"] = json!(self.pick(&["both", "front", "back", "none"]));
                }
                c["caps"] = json!(self.one_in(2));
                c
            }
            13..=15 => {
                json!({"op":"add_modifier","object":old,"modifier":{"type":"curve_deform","curve":curve,
                "axis":self.pick(&["x", "y", "z", "-x", "-y", "-z"]),"stretch":self.one_in(2),
                "bounds":self.one_in(2),"radius":self.one_in(2)}})
            }
            16 => {
                json!({"op":"create_text","text":"Ab","name":mesh,"curve":curve,"curve_offset":self.num()})
            }
            17 => json!({"op":"create_primitive","kind":"cube","name":mesh}),
            18 => json!({"op":"delete_object","object":self.pick(&any)}),
            19 => json!({"op":"rename_object","object":self.pick(&any),"name":self.pick(&any)}),
            20 => json!({"op":self.pick(&["undo", "redo"]),"steps":1 + self.below(3)}),
            21 => match self.below(4) {
                0 => json!({"op":"checkpoint","name":"p"}),
                1 => json!({"op":"restore","name":"p"}),
                2 => {
                    json!({"op":"duplicate","object":old,"name":self.pick(&meshes),"linked":self.one_in(2)})
                }
                _ => json!({"op":"parent","objects":[self.pick(&any)],"to":self.pick(&any)}),
            },
            22 => json!({"op":self.pick(&["export_glb", "export_obj", "export_stl"])}),
            _ => json!({"op":"query","object":self.pick(&any)}),
        }
    }
}

/// Positions of every object, evaluated, as bits, and every curve.
fn state(s: &Session) -> Vec<(String, Vec<[u32; 3]>, Option<crate::curve::Curve>)> {
    s.objects()
        .iter()
        .map(|o| {
            let m = o.evaluated();
            let p = m
                .vertices()
                .map(|v| m.position(v).map(f32::to_bits))
                .collect();
            (o.name.clone(), p, o.curve().cloned())
        })
        .collect()
}

/// 1,000 sessions of 20 random commands: each succeeds or says why not,
/// leaves only valid, finite meshes, and none takes long. A tenth of them run
/// twice and undo everything.
#[test]
fn random_curve_commands() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let mut done = std::collections::BTreeMap::<String, [usize; 2]>::new();
    let mut refused = std::collections::BTreeMap::<String, usize>::new();
    for round in 0..1000 {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"set_limits","max_faces":20_000,"max_total_faces":60_000}),
        );
        let mut log = Vec::new();
        for k in 0..20 {
            // Something to work on first.
            let cmd = match k {
                0 => json!({"op":"curve_create","name":"c0","splines":[r.spline()]}),
                1 => json!({"op":"curve_create","name":"c1","flat":true,"splines":[
                    {"cyclic":true,"points":[[1,0,0],[0,1,0],[-1,0,0],[0,-1,0]]},
                    {"points":[[2,0,0],[3,0.5,0],[4,0,0]],"resolution":3}]}),
                2 => json!({"op":"create_primitive","kind":"cube","name":"m0"}),
                _ => r.command(&s),
            };
            // A new object's name must be free: mostly, make it so.
            let taken = cmd["name"].as_str().is_some_and(|n| s.object(n).is_some());
            if taken && cmd["op"] != "rename_object" && !r.one_in(10) {
                let c = json!({"op":"delete_object","object":cmd["name"]});
                ok(&mut s, c.clone());
                log.push(c);
            }
            let t = std::time::Instant::now();
            let out = run(&mut s, cmd.clone());
            let ms = t.elapsed().as_millis();
            assert!(ms < 20_000, "{ms} ms: {cmd}");
            let good = out["ok"] == true;
            done.entry(cmd["op"].as_str().unwrap().into()).or_default()[usize::from(good)] += 1;
            if good {
                for o in s.objects() {
                    let m = o.evaluated();
                    m.validate()
                        .unwrap_or_else(|e| panic!("round {round}: {}: {e:?} after {cmd}", o.name));
                    assert!(
                        m.positions().iter().flatten().all(|x| x.is_finite()),
                        "round {round}: {} after {cmd}",
                        o.name
                    );
                    if let Some(c) = o.curve() {
                        assert!(c.check().is_ok() && m.num_faces() == 0, "{cmd}");
                    }
                }
            } else {
                let e = &out["error"];
                assert!(
                    e["message"].as_str().is_some_and(|m| m.len() > 10),
                    "{cmd}: {out}"
                );
                assert_ne!(e["code"], "internal", "{cmd}: {out}");
                let why = format!("{} {} {}", cmd["op"], e["code"], e["field"]);
                *refused.entry(why).or_default() += 1;
            }
            log.push(cmd);
        }
        if round % 10 == 0 {
            let mut again = Session::new();
            ok(
                &mut again,
                json!({"op":"set_limits","max_faces":20_000,"max_total_faces":60_000}),
            );
            for c in &log {
                run(&mut again, c.clone());
            }
            assert_eq!(
                state(&s),
                state(&again),
                "round {round}: a second run differs"
            );
            let end = state(&s);
            let steps = s.history().undo;
            for _ in 0..steps {
                ok(&mut s, json!({"op":"undo"}));
            }
            assert!(
                s.objects().is_empty(),
                "round {round}: undo left {} objects",
                s.objects().len()
            );
            for _ in 0..steps {
                ok(&mut s, json!({"op":"redo"}));
            }
            assert_eq!(state(&s), end, "round {round}: undo and redo");
        }
    }
    eprintln!("[refused, done] {done:?}\n{refused:?}");
    // The mix reaches what it is for.
    for (op, least) in [
        ("curve_create", 1000),
        ("curve_to_mesh", 1500),
        ("add_modifier", 1000),
        ("create_text", 300),
    ] {
        assert!(done[op][1] >= least, "{op}: {done:?}");
    }
}
