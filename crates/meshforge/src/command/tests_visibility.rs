//! Command tests for `set_visibility`: hidden objects are left out of
//! `export_glb` / `export_stl` (unless `include_hidden`), stay boolean
//! operands, and keep their flag through undo, redo, checkpoints, rename,
//! duplicate and join.

use super::*;
#[cfg(feature = "boolean")]
use crate::ops::signed_volume;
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

fn bx(s: &mut Session, name: &str, size: [f32; 3], center: [f32; 3]) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":name,"size":size,"center":center}),
    );
}

#[cfg(feature = "boolean")]
/// plate: 2 x 1 x 1 at the origin; cutter: 1 x 2 x 2 at x = 1 (cuts a
/// quarter of the plate: 2 -> 1.5).
fn plate_and_cutter(s: &mut Session) {
    bx(s, "plate", [2.0, 1.0, 1.0], [0.0, 0.0, 0.0]);
    bx(s, "cutter", [1.0, 2.0, 2.0], [1.0, 0.0, 0.0]);
}

#[cfg(feature = "boolean")]
fn vol(s: &Session, name: &str) -> f64 {
    signed_volume(&s.object(name).unwrap().evaluated())
}

fn hide(s: &mut Session, name: &str, hidden: bool) -> Value {
    ok(
        s,
        json!({"op":"set_visibility","object":name,"hidden":hidden}),
    )
}

/// The JSON chunk of a GLB.
fn glb_json(b64: &str) -> Value {
    let b = base64::decode(b64).unwrap();
    let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&b[20..20 + n]).unwrap()
}

/// Node names of an `export_glb` reply's file.
fn node_names(r: &Value) -> Vec<String> {
    let doc = glb_json(r["glb_base64"].as_str().unwrap());
    doc["nodes"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|n| n["name"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn hidden_in_query(s: &mut Session, name: &str) -> bool {
    let r = ok(s, json!({"op":"query","object":name,"include":["counts"]}));
    r["query"]["hidden"] == true
}

#[cfg(feature = "boolean")]
#[test]
fn a_hidden_cutter_exports_only_the_host_with_the_cut() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"difference"}}),
    );
    // The optional tip: the operand still exports; nothing is hidden.
    let w = r["warnings"].to_string();
    assert!(
        w.contains("set_visibility") && w.contains("'cutter'"),
        "{r}"
    );
    assert!(!s.object("cutter").unwrap().hidden);
    let before = node_names(&ok(&mut s, json!({"op":"export_glb"})));
    assert_eq!(before, ["plate", "cutter"]);
    let r = hide(&mut s, "cutter", true);
    assert_eq!(r["hidden"], true, "{r}");
    // Visibility is no geometry change: the host is not re-read.
    assert_eq!(r["changed_objects"], json!(["cutter"]), "{r}");
    assert!(r.get("warnings").is_none(), "{r}");
    // The cut stays: the cutter is still the operand.
    assert!(
        (vol(&s, "plate") - 1.5).abs() < 1e-4,
        "{}",
        vol(&s, "plate")
    );
    let all = ok(&mut s, json!({"op":"export_glb"}));
    assert_eq!(node_names(&all), ["plate"]);
    assert!(all.get("warnings").is_none(), "{all}");
    // The same file as exporting the host by name with the cutter shown.
    hide(&mut s, "cutter", false);
    let named = ok(&mut s, json!({"op":"export_glb","objects":["plate"]}));
    assert_eq!(all["glb_base64"], named["glb_base64"]);
    assert!(all["stats"]["tris"].as_u64().unwrap() > 12, "{all}");
    // A tip only for operands that still export.
    hide(&mut s, "cutter", true);
    bx(&mut s, "plug", [0.2, 2.0, 0.2], [-0.5, 0.0, 0.0]);
    let r = ok(
        &mut s,
        json!({"op":"set_modifiers","object":"plate","modifiers":[{"type":"boolean","with":"cutter","mode":"difference"}]}),
    );
    assert!(r.get("warnings").is_none(), "{r}");
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"plug","mode":"difference"}}),
    );
    let w = r["warnings"].to_string();
    assert!(w.contains("'plug'") && !w.contains("'cutter'"), "{r}");
    // A hidden operand's own stack still evaluates.
    hide(&mut s, "plug", true);
    let v = vol(&s, "plate");
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"cutter","modifier":{"type":"transform","translate":[-0.25,0,0]}}),
    );
    assert!(vol(&s, "plate") < v - 0.2, "{} vs {v}", vol(&s, "plate"));
    assert_eq!(
        node_names(&ok(&mut s, json!({"op":"export_glb"}))),
        ["plate"]
    );
}

#[test]
fn unhide_restores_export_and_the_scene_node_count() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    bx(&mut s, "b", [1.0; 3], [2.0, 0.0, 0.0]);
    bx(&mut s, "c", [1.0; 3], [4.0, 0.0, 0.0]);
    let base = ok(&mut s, json!({"op":"export_glb"}));
    assert_eq!(node_names(&base), ["a", "b", "c"]);
    hide(&mut s, "b", true);
    hide(&mut s, "c", true);
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert_eq!(node_names(&r), ["a"]);
    let doc = glb_json(r["glb_base64"].as_str().unwrap());
    assert_eq!(doc["meshes"].as_array().unwrap().len(), 1);
    assert_eq!(doc["scenes"][0]["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(r["stats"]["tris"], 12, "{r}");
    // STL too: one cube.
    let r = ok(&mut s, json!({"op":"export_stl"}));
    assert_eq!(r["stats"]["tris"], 12, "{r}");
    hide(&mut s, "b", false);
    assert_eq!(
        node_names(&ok(&mut s, json!({"op":"export_glb"}))),
        ["a", "b"]
    );
    hide(&mut s, "c", false);
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert_eq!(r["glb_base64"], base["glb_base64"]);
    let r = ok(&mut s, json!({"op":"export_stl"}));
    assert_eq!(r["stats"]["tris"], 36, "{r}");
    // Setting the flag it already has: a warning, nothing changes.
    let r = hide(&mut s, "a", false);
    assert!(r["warnings"].to_string().contains("already visible"), "{r}");
    assert!(r.get("changed_objects").is_none(), "{r}");
}

#[test]
fn include_hidden_and_named_exports() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    bx(&mut s, "b", [1.0; 3], [2.0, 0.0, 0.0]);
    hide(&mut s, "b", true);
    let r = ok(&mut s, json!({"op":"export_glb","include_hidden":true}));
    assert_eq!(node_names(&r), ["a", "b"]);
    let r = ok(&mut s, json!({"op":"export_stl","include_hidden":true}));
    assert_eq!(r["stats"]["tris"], 24, "{r}");
    // Named among visible ones: left out, with a warning.
    let r = ok(&mut s, json!({"op":"export_glb","objects":["a","b"]}));
    assert_eq!(node_names(&r), ["a"]);
    let w = r["warnings"].to_string();
    assert!(w.contains("'b'") && w.contains("include_hidden"), "{r}");
    let r = ok(&mut s, json!({"op":"export_stl","objects":["b","a"]}));
    assert_eq!(r["stats"]["tris"], 12, "{r}");
    assert!(r["warnings"].to_string().contains("'b'"), "{r}");
    // Named alone: refused, the field named.
    let e = err(&mut s, json!({"op":"export_glb","objects":["b"]}));
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "objects", "{e}");
    let r = ok(
        &mut s,
        json!({"op":"export_glb","objects":["b"],"include_hidden":true}),
    );
    assert_eq!(node_names(&r), ["b"]);
    // Everything hidden: a default export is refused too.
    hide(&mut s, "a", true);
    let e = err(&mut s, json!({"op":"export_stl"}));
    assert_eq!(e["field"], "include_hidden", "{e}");
    assert!(e["message"].as_str().unwrap().contains("hidden"), "{e}");
    let r = ok(&mut s, json!({"op":"export_stl","include_hidden":true}));
    assert_eq!(r["stats"]["tris"], 24, "{r}");
}

#[test]
fn undo_redo_and_checkpoints_keep_the_flag() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    bx(&mut s, "b", [1.0; 3], [2.0, 0.0, 0.0]);
    ok(&mut s, json!({"op":"checkpoint","name":"shown"}));
    hide(&mut s, "b", true);
    assert!(hidden_in_query(&mut s, "b"));
    ok(&mut s, json!({"op":"checkpoint","name":"hid"}));
    let r = ok(&mut s, json!({"op":"undo"}));
    assert_eq!(r["reverted"], json!(["set_visibility b"]), "{r}");
    assert!(r["changed_objects"].to_string().contains("\"b\""), "{r}");
    assert!(!hidden_in_query(&mut s, "b"));
    assert_eq!(
        node_names(&ok(&mut s, json!({"op":"export_glb"}))),
        ["a", "b"]
    );
    ok(&mut s, json!({"op":"redo"}));
    assert!(hidden_in_query(&mut s, "b"));
    assert_eq!(node_names(&ok(&mut s, json!({"op":"export_glb"}))), ["a"]);
    // Checkpoints: each keeps the flag it was made with.
    ok(&mut s, json!({"op":"restore","name":"shown"}));
    assert!(!hidden_in_query(&mut s, "b"));
    ok(&mut s, json!({"op":"restore","name":"hid"}));
    assert!(hidden_in_query(&mut s, "b"));
    ok(&mut s, json!({"op":"undo"}));
    assert!(!hidden_in_query(&mut s, "b"));
    // Undo after an edit of the hidden object restores both.
    ok(&mut s, json!({"op":"redo"}));
    ok(
        &mut s,
        json!({"op":"transform","object":"b","target":"object","translate":[0,1,0]}),
    );
    assert!(hidden_in_query(&mut s, "b"));
    ok(&mut s, json!({"op":"undo"}));
    assert!(hidden_in_query(&mut s, "b"));
}

#[test]
fn rename_duplicate_and_join_carry_the_flag() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    bx(&mut s, "cut", [1.0; 3], [2.0, 0.0, 0.0]);
    hide(&mut s, "cut", true);
    ok(
        &mut s,
        json!({"op":"rename_object","object":"cut","name":"cutter"}),
    );
    assert!(hidden_in_query(&mut s, "cutter"));
    ok(&mut s, json!({"op":"undo"}));
    assert!(hidden_in_query(&mut s, "cut"));
    ok(&mut s, json!({"op":"redo"}));
    ok(
        &mut s,
        json!({"op":"duplicate","object":"cutter","name":"cutter2","translate":[0,2,0]}),
    );
    assert!(hidden_in_query(&mut s, "cutter2"));
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"a2"}));
    assert!(!hidden_in_query(&mut s, "a2"));
    // Hidden only when every source is.
    ok(
        &mut s,
        json!({"op":"join","objects":["cutter","cutter2"],"name":"cutters","keep_sources":true}),
    );
    assert!(hidden_in_query(&mut s, "cutters"));
    ok(
        &mut s,
        json!({"op":"join","objects":["a2","cutter2"],"name":"mixed"}),
    );
    assert!(!hidden_in_query(&mut s, "mixed"));
    assert_eq!(
        node_names(&ok(&mut s, json!({"op":"export_glb"}))),
        ["a", "mixed"]
    );
}

#[test]
fn query_listings_and_brief_summaries_show_the_flag() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    bx(&mut s, "b", [1.0; 3], [2.0, 0.0, 0.0]);
    // Visible objects carry no key (replies unchanged).
    let r = ok(&mut s, json!({"op":"query","include":["objects"]}));
    assert!(r["query"]["objects"].is_array(), "{r}");
    assert!(!r.to_string().contains("hidden"), "{r}");
    let r = ok(&mut s, json!({"op":"query","objects":"*"}));
    assert!(!r.to_string().contains("hidden"), "{r}");
    hide(&mut s, "b", true);
    let r = ok(&mut s, json!({"op":"query","include":["objects"]}));
    let objs = r["query"]["objects"].as_array().unwrap();
    assert!(objs[0].get("hidden").is_none(), "{r}");
    assert_eq!(objs[1]["hidden"], true, "{r}");
    let r = ok(&mut s, json!({"op":"query","objects":"*"}));
    let rows = r["query"]["scene"].as_array().unwrap();
    assert!(rows[0].get("hidden").is_none(), "{r}");
    assert_eq!(rows[1]["hidden"], true, "{r}");
    let r = ok(&mut s, json!({"op":"query","object":"b"}));
    assert_eq!(r["query"]["hidden"], true, "{r}");
    // Brief: the summary shows the flag; a batch line that only sets it
    // is dropped (the summary says it).
    s.set_reply_mode(ReplyMode::Brief);
    let out: Value = serde_json::from_str(
        &s.apply_json(r#"{"op":"set_visibility","object":"a","hidden":true}"#),
    )
    .unwrap();
    assert_eq!(out["result"]["hidden"], true, "{out}");
    assert_eq!(out["objects"][0]["name"], "a", "{out}");
    assert_eq!(out["objects"][0]["hidden"], true, "{out}");
    let out: Value = serde_json::from_str(&s.apply_json(
        r#"[{"op":"set_visibility","object":"a","hidden":false},{"op":"set_visibility","object":"b","hidden":false}]"#,
    ))
    .unwrap();
    assert_eq!(out["ok"], true, "{out}");
    assert!(out["results"].as_array().unwrap().is_empty(), "{out}");
    let objs = out["objects"].as_array().unwrap();
    assert_eq!(objs.len(), 2, "{out}");
    assert!(objs.iter().all(|o| o.get("hidden").is_none()), "{out}");
}

#[test]
fn hair_objects_can_be_hidden() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"head","radius":0.1}),
    );
    ok(
        &mut s,
        json!({"op":"hair_generate","object":"head","name":"fur","count":50,"length":0.03}),
    );
    hide(&mut s, "fur", true);
    let r = ok(&mut s, json!({"op":"query","object":"fur"}));
    assert_eq!(r["query"]["hidden"], true, "{r}");
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert!(r["stats"].get("line_segments").is_none(), "{r}");
    let r = ok(&mut s, json!({"op":"export_glb","include_hidden":true}));
    assert!(r["stats"]["line_segments"].as_u64().unwrap() > 0, "{r}");
}

/// The tip is given only when a command binds a visible operand the host
/// did not already use: add_modifier and set_modifier as set_modifiers.
#[cfg(feature = "boolean")]
#[test]
fn the_tip_names_only_newly_bound_visible_operands() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    bx(&mut s, "plug", [0.2, 2.0, 0.2], [-0.5, 0.0, 0.0]);
    let tip = |r: &Value| r["warnings"].to_string().contains("set_visibility");
    let add = |s: &mut Session, with: &str| {
        ok(
            s,
            json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":with,"mode":"difference"}}),
        )
    };
    assert!(tip(&add(&mut s, "cutter")));
    // The same operand again: already used, no tip.
    assert!(!tip(&add(&mut s, "cutter")));
    // set_modifier: a mode change keeps the operand (no tip) ...
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"plate","index":1,"set":{"mode":"intersection"}}),
    );
    assert!(!tip(&r), "{r}");
    // ... an operand the stack already uses (no tip) ...
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"plate","index":1,"modifier":{"type":"boolean","with":"cutter","mode":"union"}}),
    );
    assert!(!tip(&r), "{r}");
    // ... a new visible one (tip naming it) ...
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"plate","index":1,"set":{"with":"plug"}}),
    );
    let w = r["warnings"].to_string();
    assert!(w.contains("'plug'") && !w.contains("'cutter'"), "{r}");
    // ... and a new hidden one (no tip).
    bx(&mut s, "pin", [0.1, 2.0, 0.1], [-0.8, 0.0, 0.0]);
    hide(&mut s, "pin", true);
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"plate","index":1,"set":{"with":"pin"}}),
    );
    assert!(!tip(&r), "{r}");
}

#[test]
fn a_no_op_set_visibility_adds_no_undo_step() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    let depth = |r: &Value| r["history"]["undo"].as_u64().unwrap();
    let r = hide(&mut s, "a", true);
    let d = depth(&r);
    let r = hide(&mut s, "a", true);
    assert!(r["warnings"].to_string().contains("already hidden"), "{r}");
    assert_eq!(depth(&r), d, "{r}");
    let r = hide(&mut s, "a", false);
    assert_eq!(depth(&r), d + 1, "{r}");
}

#[test]
fn separate_keeps_a_hidden_cutter_hidden() {
    let mut s = Session::new();
    bx(&mut s, "c1", [1.0; 3], [0.0; 3]);
    bx(&mut s, "c2", [1.0; 3], [3.0, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"join","objects":["c1","c2"],"name":"cutters"}),
    );
    hide(&mut s, "cutters", true);
    let r = ok(
        &mut s,
        json!({"op":"separate","object":"cutters","by":"loose"}),
    );
    let made = r["created_objects"][0].as_str().unwrap().to_string();
    assert!(hidden_in_query(&mut s, "cutters"));
    assert!(hidden_in_query(&mut s, &made), "{r}");
    // A visible object's pieces stay visible.
    bx(&mut s, "v1", [1.0; 3], [0.0, 3.0, 0.0]);
    bx(&mut s, "v2", [1.0; 3], [3.0, 3.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"join","objects":["v1","v2"],"name":"vis"}),
    );
    let r = ok(&mut s, json!({"op":"separate","object":"vis","by":"loose"}));
    let made = r["created_objects"][0].as_str().unwrap().to_string();
    assert!(!hidden_in_query(&mut s, &made), "{r}");
}
