//! Command tests for `asset`. Props only.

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
fn asset_reply_tags_materials_and_query() {
    let mut s = Session::new();
    let r = ok(&mut s, json!({"op":"asset","kind":"chair"}));
    assert_eq!(r["object"], "chair");
    assert_eq!(r["created_objects"], json!(["chair"]));
    assert_eq!(r["new_tags"], json!(["seat", "legs", "backrest"]));
    let q = ok(
        &mut s,
        json!({"op":"query","object":"chair","include":["counts","bbox","closed","tags","validate"]}),
    );
    let q = &q["query"];
    assert_eq!(q["validate"]["valid"], true, "{q}");
    assert_eq!(
        q["counts"]["boundary_loops"].as_u64().unwrap_or(0),
        0,
        "{q}"
    );
    for t in ["seat", "legs", "backrest"] {
        assert!(q["tags"][t].as_u64().unwrap() > 0, "{t}: {q}");
    }
    let m = s.materials();
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].name, "wood");
    // Every face has the wood material.
    let o = s.object("chair").unwrap();
    let layer = o
        .mesh
        .attr(AttrDomain::Face, crate::attr::MATERIAL)
        .unwrap()
        .as_i32()
        .unwrap();
    assert!(o.mesh.faces().all(|f| layer[f.index()] == 0));
}

#[test]
fn asset_reuses_an_existing_material_unchanged_and_names_are_unique() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    ok(
        &mut s,
        json!({"op":"set_material","object":"c","name":"wood","color":[0.1,0.2,0.3]}),
    );
    ok(&mut s, json!({"op":"asset","kind":"table"}));
    ok(
        &mut s,
        json!({"op":"asset","kind":"table","center":[3,0,0]}),
    );
    assert!(s.object("table.1").is_some());
    let wood: Vec<_> = s.materials().iter().filter(|m| m.name == "wood").collect();
    assert_eq!(wood.len(), 1);
    assert_eq!(wood[0].color, [0.1, 0.2, 0.3, 1.0]);
    ok(&mut s, json!({"op":"asset","kind":"barrel","name":"b1"}));
    assert!(s.materials().iter().any(|m| m.name == "metal"));
    let e = err(&mut s, json!({"op":"asset","kind":"barrel","name":"b1"}));
    assert_eq!(e["code"], "object_exists", "{e}");
}

#[test]
fn asset_part_tags_drive_follow_up_edits() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"asset","kind":"house","size":[6,5.5,5]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"select","object":"house","select":{"tag":"chimney"}}),
    );
    assert_eq!(
        r["selection"]["count"].as_u64().unwrap_or(
            r["selection"]["ids"]
                .as_array()
                .map_or(0, |a| a.len() as u64)
        ),
        6
    );
    ok(
        &mut s,
        json!({"op":"transform","object":"house","translate":[0,1,0]}),
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"house","include":["bbox"]}),
    );
    let max_y = q["query"]["bbox"]["max"][1].as_f64().unwrap();
    assert!((max_y - 6.5).abs() < 1e-4, "{q}");
    ok(
        &mut s,
        json!({"op":"set_material","object":"house","name":"roof","color":[0.1,0.3,0.6]}),
    );
    // set_material, transform, asset (select is not an undo step).
    for _ in 0..3 {
        ok(&mut s, json!({"op":"undo"}));
    }
    assert!(s.object("house").is_none());
    assert!(
        s.materials().is_empty(),
        "undo removes the asset's materials too"
    );
}

#[test]
fn asset_errors_are_actionable() {
    let mut s = Session::new();
    let e = err(&mut s, json!({"op":"asset","kind":"chair","hoops":3}));
    assert_eq!(e["field"], "hoops");
    assert!(
        e["message"].as_str().unwrap().contains("seat_height"),
        "{e}"
    );
    let e = err(&mut s, json!({"op":"asset","kind":"house","floors":7}));
    assert_eq!(e["field"], "floors");
    let e = err(&mut s, json!({"op":"asset","kind":"sofa"}));
    assert_eq!(e["code"], "parse", "{e}");
    let e = err(&mut s, json!({"op":"asset","kind":"crate","size":[1,0,1]}));
    assert_eq!(e["field"], "size[1]");
    assert!(s.objects().is_empty());
    assert!(
        s.materials().is_empty(),
        "a failed asset leaves no material"
    );
}

#[test]
fn asset_budget_refuses_before_building() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_faces":200}));
    let e = err(&mut s, json!({"op":"asset","kind":"barrel"}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "segments", "{e}");
    ok(&mut s, json!({"op":"asset","kind":"crate"}));
}

#[test]
fn asset_brief_reply_is_one_summary() {
    let mut s = Session::new();
    let batch = json!([
        {"op":"asset","kind":"crate","reply":"brief"},
        {"op":"asset","kind":"barrel","center":[1,0,0],"reply":"brief"}
    ]);
    let out: Value = serde_json::from_str(&s.apply_json(&batch.to_string())).unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let text = out.to_string();
    assert!(text.len() < 700, "{} bytes: {text}", text.len());
}

#[test]
fn scene_query_lists_every_assets_parts_and_tags() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"asset","kind":"chair"}));
    ok(
        &mut s,
        json!({"op":"asset","kind":"table","center":[2,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"plain"}),
    );
    ok(
        &mut s,
        json!({"op":"tag","object":"plain","name":"x","faces":[0]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"query","objects":"*","include":["counts","tags"]}),
    );
    let rows = r["query"]["scene"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{r}");
    // The documented example (docs/command-api.md, scene table).
    assert_eq!(
        rows[0],
        json!({"name":"chair","tris":72,"shells":6,"tags":{"backrest":6,"legs":24,"seat":6}})
    );
    assert_eq!(
        rows[1],
        json!({"name":"table","tris":108,"shells":9,"tags":{"apron":24,"legs":24,"tabletop":6}})
    );
    assert_eq!(rows[2]["tags"]["x"], 1, "{r}");
    // The same counts as the one-object query.
    let one = ok(
        &mut s,
        json!({"op":"query","object":"plain","include":["tags"]}),
    );
    assert_eq!(one["query"]["tags"], rows[2]["tags"]);
    // A list of names, tags alone.
    let r = ok(
        &mut s,
        json!({"op":"query","objects":["table"],"include":["tags"]}),
    );
    assert_eq!(
        r["query"]["scene"],
        json!([{"name":"table","tags":{"apron":24,"legs":24,"tabletop":6}}])
    );
    // A brief reply keeps the rows (one call checks the build).
    let out = run(
        &mut s,
        json!({"op":"query","objects":"*","include":["counts","tags"],"reply":"brief"}),
    );
    assert_eq!(
        out["result"]["query"]["scene"][0]["tags"]["legs"], 24,
        "{out}"
    );
}
