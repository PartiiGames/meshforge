//! Command tests for the shape builders: `revolve` / `lathe`, `loft`. Props only.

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

fn closed(s: &mut Session, o: &str) -> bool {
    let q = ok(
        s,
        json!({"op":"query","object":o,"include":["validate","counts"]}),
    );
    let v = &q["query"]["validate"];
    assert_eq!(v["valid"], true, "{o}: {v}");
    for k in ["zero_area_faces", "degenerate_edges", "self_intersections"] {
        assert_eq!(v[k].as_u64().unwrap_or(0), 0, "{o}: {v}");
    }
    q["query"]["counts"]["boundary_loops"].as_u64().unwrap_or(0) == 0
}

/// Faces `{"tag":tag}` selects.
fn tagged(s: &mut Session, o: &str, tag: &str) -> Vec<u64> {
    let r = ok(s, json!({"op":"select","object":o,"select":{"tag":tag}}));
    r["selection"]["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect()
}

fn tag_count(s: &mut Session, o: &str, tag: &str) -> usize {
    if tag == "cap_top" || tag == "cap_bottom" {
        return tagged(s, o, tag).len();
    }
    let q = ok(s, json!({"op":"query","object":o,"include":["tags"]}));
    q["query"]["tags"][tag].as_u64().unwrap_or(0) as usize
}

const VASE: &str = r#"[[0,0],[0.3,0],[0.4,0.3],[0.15,0.8],[0.2,1]]"#;

#[test]
fn revolve_vase_reply_tags_and_budget() {
    let mut s = Session::new();
    let prof: Value = serde_json::from_str(VASE).unwrap();
    let r = ok(
        &mut s,
        json!({"op":"revolve","name":"vase","profile":prof,"segments":24}),
    );
    assert_eq!(r["created_objects"][0], "vase");
    assert_eq!(r["counts"]["faces"], 4 * 24 + 1);
    assert!(r.get("face_tags").is_none(), "{r}");
    // Tags by name: the top cap and the sides.
    assert_eq!(tagged(&mut s, "vase", "cap_top"), vec![96]);
    assert_eq!(tagged(&mut s, "vase", "top"), vec![96]);
    assert_eq!(tagged(&mut s, "vase", "side").len(), 96);
    assert!(tagged(&mut s, "vase", "cap_bottom").is_empty());
    assert_eq!(r["closed"], true);
    assert!(r.get("warnings").is_none(), "{r}");
    assert!(closed(&mut s, "vase"));
    // Predicted before running.
    assert_eq!(
        s.predict_faces(&serde_json::from_value(json!({"op":"revolve","profile":prof})).unwrap()),
        Some(97)
    );
    // Budget: fails before building.
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    let e = err(
        &mut s,
        json!({"op":"lathe","name":"big","profile":prof,"segments":4096}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "segments");
    assert!(s.object("big").is_none());
}

#[test]
fn lathe_alias_mug_pawn_and_axis() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"lathe","name":"mug","profile":[[0,0],[0.4,0],[0.4,1],[0.35,1],[0.35,0.1],[0,0.1]],"segments":16}),
    );
    assert_eq!(r["op"], "revolve");
    assert!(r.get("face_tags").is_none(), "{r}");
    assert!(closed(&mut s, "mug"));
    // {"tag":"inner"} selects the mug's inside: inner wall and floor,
    // none on the outer wall or the rim.
    let inner = tagged(&mut s, "mug", "inner");
    assert_eq!(inner.len(), 32);
    let m = &s.object("mug").unwrap().mesh;
    for &f in &inner {
        let c = m.face_centroid(crate::FaceId::new(f as u32));
        let rr = (c[0] * c[0] + c[2] * c[2]).sqrt();
        assert!(rr < 0.36 && c[1] > 0.05, "face {f} at {c:?} is not inside");
    }
    // A chess pawn: base, collar, neck, head, top pole; sharp base edge.
    ok(
        &mut s,
        json!({"op":"revolve","name":"pawn","profile":[[0,0],[0.35,0],[0.35,0.1],[0.2,0.2],[0.12,0.5],[0.25,0.55],[0.1,0.6],[0.18,0.75],[0.16,0.88],[0.08,0.95],[0,0.97]],"sharp":[1,2],"segments":20,"center":[1,0,0]}),
    );
    assert!(closed(&mut s, "pawn"));
    assert!(s
        .object("pawn")
        .unwrap()
        .mesh
        .attr(AttrDomain::Corner, NORMAL)
        .is_some());
    // A lamp post lying along X, partial: open with a warning.
    let r = ok(
        &mut s,
        json!({"op":"revolve","name":"half","profile":[[0.1,0],[0.1,3]],"axis":"x","angle_deg":180,"segments":8}),
    );
    assert_eq!(r["closed"], false);
    assert!(r["warnings"][0].as_str().unwrap().contains("open"));
    let bb = &r["stats"]["bbox"];
    assert!((bb["size"][0].as_f64().unwrap() - 3.0).abs() < 1e-5, "{bb}");
}

#[test]
fn revolve_tags_survive_edits_and_undo() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"revolve","name":"barrel","profile":[[0.4,0],[0.5,0.5],[0.4,1]],"segments":16}),
    );
    let top = tagged(&mut s, "barrel", "cap_top")[0];
    ok(
        &mut s,
        json!({"op":"inset","object":"barrel","faces":[top],"thickness":0.05,"depth":-0.05}),
    );
    assert!(closed(&mut s, "barrel"));
    // The inset face and its ring inherit the cap's tag.
    assert!(tag_count(&mut s, "barrel", "cap_top") >= 2);
    assert_eq!(tag_count(&mut s, "barrel", "cap_bottom"), 1);
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.object("barrel").is_none());
}

#[test]
fn revolve_errors_say_how_to_fix() {
    let mut s = Session::new();
    for (cmd, field) in [
        (json!({"op":"revolve","profile":[[0.5,0]]}), "profile"),
        (
            json!({"op":"revolve","profile":[[0.5,0],[-0.2,1]]}),
            "profile[1]",
        ),
        (
            json!({"op":"revolve","profile":[[0.5,0],[0,0.5],[0.5,1]]}),
            "profile[1]",
        ),
        (
            json!({"op":"revolve","profile":[[0.5,0],[0.5,1]],"angle_deg":400}),
            "angle_deg",
        ),
        (
            json!({"op":"revolve","profile":[[0.5,0],[0.5,1]],"segments":2}),
            "segments",
        ),
        (
            json!({"op":"revolve","profile":[[0.5,0],[0.5,1]],"sharp":[5]}),
            "sharp",
        ),
        (
            json!({"op":"revolve","profile":[[0,0],[0.5,0],[0,1],[0.5,1]],"closed":true}),
            "profile",
        ),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["code"], "invalid_argument", "{cmd}: {e}");
        assert_eq!(e["field"], field, "{cmd}: {e}");
        assert!(e["hint"].as_str().is_some_and(|h| !h.is_empty()), "{e}");
    }
    assert!(s.objects.is_empty());
}

#[test]
fn loft_blade_trunk_reply_and_budget() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"loft","name":"blade","sections":[{"points":[[-0.04,0],[0,-0.008],[0.04,0],[0,0.008]],"y":0},{"y":0.7,"scale":0.8},{"y":0.85,"scale":0.05}]}),
    );
    assert_eq!(r["counts"]["faces"], 10, "{r}");
    assert_eq!(
        tagged(&mut s, "blade", "side"),
        (0..8).collect::<Vec<u64>>()
    );
    assert_eq!(tagged(&mut s, "blade", "cap_start"), vec![8]);
    assert_eq!(tagged(&mut s, "blade", "cap_end"), vec![9]);
    assert_eq!(tagged(&mut s, "blade", "cap"), vec![8, 9]);
    assert_eq!(r["closed"], true);
    assert!(closed(&mut s, "blade"));
    // Different point counts, tilt, twist, per-axis scale, clockwise outline.
    let r = ok(
        &mut s,
        json!({"op":"loft","name":"trunk","sections":[
            {"points":[[0.3,0],[0.21,0.21],[0,0.3],[-0.21,0.21],[-0.3,0],[-0.21,-0.21],[0,-0.3],[0.21,-0.21]],"y":0,"scale":1.2},
            {"y":0.3,"rotate_deg":10},
            {"points":[[0.2,0],[0,-0.2],[-0.2,0],[0,0.2]],"y":1.5,"scale":[1,0.8],"offset":[0.1,0,0]},
            {"y":2.5,"scale":0.5,"offset":[0.25,0,0],"rotate_deg":[0,0,-10]}]}),
    );
    assert_eq!(r["counts"]["faces"], 8 * 3 + 2, "{r}");
    assert!(closed(&mut s, "trunk"));
    assert_eq!(tag_count(&mut s, "trunk", "side"), 24);
    // Open tube.
    let r = ok(
        &mut s,
        json!({"op":"loft","name":"sleeve","caps":false,"sections":[{"points":[[-0.5,-0.5],[0.5,-0.5],[0.5,0.5],[-0.5,0.5]]},{}]}),
    );
    assert_eq!(r["closed"], false);
    assert_eq!(r["counts"]["faces"], 4);
    // Budget before building.
    ok(&mut s, json!({"op":"set_limits","max_faces":100}));
    let ring: Vec<[f32; 2]> = (0..64)
        .map(|i| {
            let a = i as f32 * std::f32::consts::TAU / 64.0;
            [a.cos(), a.sin()]
        })
        .collect();
    let e = err(
        &mut s,
        json!({"op":"loft","name":"big","sections":[{"points":ring},{},{}]}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "sections");
}

#[test]
fn loft_errors_say_how_to_fix() {
    let mut s = Session::new();
    let sq = json!([[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]]);
    for (cmd, field) in [
        (json!({"op":"loft","sections":[{"points":sq}]}), "sections"),
        (
            json!({"op":"loft","sections":[{"y":0},{"y":1}]}),
            "sections[0].points",
        ),
        (
            json!({"op":"loft","sections":[{"points":[[0,0],[1,0]]},{"y":1}]}),
            "sections[0].points",
        ),
        (
            json!({"op":"loft","sections":[{"points":sq,"y":0},{"y":0}]}),
            "sections[1]",
        ),
        (
            json!({"op":"loft","sections":[{"points":sq},{"scale":0}]}),
            "sections[1]",
        ),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["code"], "invalid_argument", "{cmd}: {e}");
        assert_eq!(e["field"], field, "{cmd}: {e}");
        assert!(e["hint"].as_str().is_some_and(|h| !h.is_empty()), "{e}");
    }
    // Unknown section key: a parse error naming the allowed keys.
    let e = err(
        &mut s,
        json!({"op":"loft","sections":[{"points":sq,"height":1},{}]}),
    );
    assert_eq!(e["code"], "parse", "{e}");
    assert!(s.objects.is_empty());
}

#[test]
fn builder_tag_bits_match_the_builtin_table() {
    for (name, bit) in crate::ops::TAG_BITS {
        let i = super::tags::BUILTIN.iter().position(|n| n == name).unwrap();
        assert_eq!(*bit, 1u32 << i, "{name}");
    }
    assert_eq!(crate::ops::shape_tags::TAG_LAYER, super::tags::TAG_LAYER);
}
