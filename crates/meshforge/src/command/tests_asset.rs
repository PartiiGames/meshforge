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
        58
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
    ok(&mut s, json!({"op":"set_limits","max_faces":1200}));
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
    assert!(text.len() < 900, "{} bytes: {text}", text.len());
    // Each asset's line stays: its part tags are what edits select by.
    assert_eq!(
        out["results"][0]["new_tags"],
        json!(["body", "frame", "braces"]),
        "{out}"
    );
    assert_eq!(
        out["results"][1]["new_tags"],
        json!(["body", "lid", "hoops"]),
        "{out}"
    );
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
        json!({"name":"chair","tris":828,"shells":21,"tags":{"backrest":92,"legs":134,"seat":208}})
    );
    assert_eq!(
        rows[1],
        json!({"name":"table","tris":792,"shells":18,"tags":{"apron":104,"legs":150,"tabletop":182}})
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
        json!([{"name":"table","tags":{"apron":104,"legs":150,"tabletop":182}}])
    );
    // A brief reply keeps the rows (one call checks the build).
    let out = run(
        &mut s,
        json!({"op":"query","objects":"*","include":["counts","tags"],"reply":"brief"}),
    );
    assert_eq!(
        out["result"]["query"]["scene"][0]["tags"]["legs"], 134,
        "{out}"
    );
}

#[test]
fn every_new_kind_builds_closed_tagged_and_grounded() {
    let kinds = [
        ("fence", vec!["posts", "rails", "pickets"]),
        ("lamp_post", vec!["base", "pole", "lamp", "lamp_cap"]),
        ("potion_bottle", vec!["bottle", "liquid", "cork"]),
        ("sword", vec!["pommel", "grip", "guard", "blade"]),
        ("axe", vec!["handle", "head"]),
        ("shield", vec!["board", "rim", "boss"]),
        ("stool", vec!["seat", "legs", "rungs"]),
        (
            "staircase",
            vec!["treads", "stringers", "posts", "handrails"],
        ),
        ("bridge", vec!["planks", "beams", "posts", "handrails"]),
        ("treasure_chest", vec!["body", "lid", "bands", "lock"]),
        (
            "lantern",
            vec!["frame", "panes", "candle", "flame", "handle"],
        ),
        ("boat", vec!["hull", "gunwales", "seats", "oars"]),
        ("market_stall", vec!["posts", "counter", "awning", "goods"]),
        (
            "well",
            vec!["stones", "water", "posts", "windlass", "bucket", "roof"],
        ),
    ];
    let mut s = Session::new();
    for (i, (k, tags)) in kinds.iter().enumerate() {
        let r = ok(
            &mut s,
            json!({"op":"asset","kind":k,"center":[i as f32 * 5.0, 0, 0]}),
        );
        assert_eq!(r["object"], *k, "{r}");
        assert_eq!(r["new_tags"], json!(tags), "{r}");
    }
    let r = ok(
        &mut s,
        json!({"op":"query","objects":"*","include":["counts","bbox","closed","tags"]}),
    );
    for row in r["query"]["scene"].as_array().unwrap() {
        assert_eq!(row["closed"], true, "{row}");
        assert!(row["bbox"][0][1].as_f64().unwrap().abs() < 1e-5, "{row}");
        let (k, tags) = kinds.iter().find(|(k, _)| row["name"] == *k).unwrap();
        for t in tags {
            assert!(row["tags"][t].as_u64().unwrap() > 0, "{k} {t}: {row}");
        }
    }
    // Materials: the lamp glows, the potion glass is see-through.
    let m = s.materials();
    let lamp = m.iter().find(|m| m.name == "lamp_light").unwrap();
    assert!(lamp.emissive.is_some());
    let glass = m.iter().find(|m| m.name == "bottle_glass").unwrap();
    assert!(glass.color[3] < 1.0);
    // An agent restyles every asset's wood at once: one wood material.
    assert_eq!(m.iter().filter(|m| m.name == "wood").count(), 1);
}

#[test]
fn new_kind_fields_are_checked() {
    let mut s = Session::new();
    let e = err(
        &mut s,
        json!({"op":"asset","kind":"table","shape":"heater"}),
    );
    assert_eq!(e["field"], "shape", "{e}");
    let e = err(&mut s, json!({"op":"asset","kind":"sword","panels":3}));
    assert_eq!(e["field"], "panels", "{e}");
    assert!(e["message"].as_str().unwrap().contains("segments"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"asset","kind":"potion_bottle","fill":0.01}),
    );
    assert_eq!(e["field"], "fill", "{e}");
    let e = err(
        &mut s,
        json!({"op":"asset","kind":"fence","size":[0.05,5,0.05],"panels":32,"pickets":16}),
    );
    assert!(e["field"] == "panels" || e["field"] == "pickets", "{e}");
    let e = err(&mut s, json!({"op":"asset","kind":"bridge","arch":2}));
    assert_eq!(e["field"], "arch", "{e}");
    assert!(s.objects().is_empty());
    let r = ok(
        &mut s,
        json!({"op":"asset","kind":"shield","shape":"heater","size":[0.5,0.7,0.08]}),
    );
    assert_eq!(r["new_tags"], json!(["board", "rim", "boss"]), "{r}");
    ok(
        &mut s,
        json!({"op":"asset","kind":"axe","double":true,"center":[2,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"asset","kind":"staircase","steps":10,"rails":false,"center":[5,0,0]}),
    );
}

#[test]
fn fence_budget_names_pickets() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_faces":300}));
    let e = err(
        &mut s,
        json!({"op":"asset","kind":"fence","panels":10,"pickets":10,"size":[20,1,0.1]}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "pickets", "{e}");
}

#[test]
fn seeded_trees_and_rocks_through_the_command() {
    let mut s = Session::new();
    for (i, seed) in [0u32, 1, 2].iter().enumerate() {
        let r = ok(
            &mut s,
            json!({"op":"asset","kind":"tree","seed":seed,"center":[i as f32 * 3.0, 0, 0]}),
        );
        assert_eq!(r["new_tags"], json!(["trunk", "branches", "leaves"]), "{r}");
    }
    let r = ok(
        &mut s,
        json!({"op":"asset","kind":"tree","shape":"pine","crowns":5,"center":[0,0,4]}),
    );
    assert_eq!(r["new_tags"], json!(["trunk", "leaves"]), "{r}");
    let r = ok(
        &mut s,
        json!({"op":"asset","kind":"rock","pieces":3,"seed":42,"center":[3,0,4]}),
    );
    assert_eq!(r["new_tags"], json!(["rocks"]), "{r}");
    let q = ok(
        &mut s,
        json!({"op":"query","objects":"*","include":["counts","bbox","tags"]}),
    );
    let rows = q["query"]["scene"].as_array().unwrap();
    assert_eq!(rows.len(), 5, "{q}");
    // Same parts and size for every seed; different shapes.
    for row in &rows[..3] {
        assert_eq!(row["shells"], rows[0]["shells"], "{row}");
        let b = &row["bbox"];
        let h = b[1][1].as_f64().unwrap() - b[0][1].as_f64().unwrap();
        assert!((h - 4.0).abs() < 1e-3, "{row}");
    }
    assert_ne!(rows[0]["tags"]["leaves"], json!(null));
    assert_eq!(rows[4]["shells"], 3, "{q}");
    let mesh = |s: &Session, n: &str| {
        let m = &s.object(n).unwrap().mesh;
        m.vertices().map(|v| m.position(v)).collect::<Vec<_>>()
    };
    let (a, b) = (mesh(&s, "tree"), mesh(&s, "tree.1"));
    assert_ne!(a, b, "seeds 0 and 1 differ");
    let mut s2 = Session::new();
    ok(
        &mut s2,
        json!({"op":"asset","kind":"tree","seed":1,"center":[3,0,0]}),
    );
    assert_eq!(mesh(&s2, "tree"), b, "same seed, same tree");
    let e = err(&mut s, json!({"op":"asset","kind":"rock","seed":-1}));
    assert_eq!(e["code"], "parse", "{e}");
    let e = err(&mut s, json!({"op":"asset","kind":"house","seed":3}));
    assert_eq!(e["field"], "seed", "{e}");
}

#[test]
fn no_asset_part_tag_is_a_built_in_tag() {
    // Built-in tags are rewritten by edits (extrude, bevel, boolean) and
    // shared with primitives: a part tag must never be one.
    use crate::ops::{asset, AssetKind, AssetParams, AssetShape};
    let d = AssetParams::default();
    let mut cases: Vec<(AssetKind, AssetParams)> =
        AssetKind::ALL.iter().map(|&k| (k, d.clone())).collect();
    cases.push((
        AssetKind::Chair,
        AssetParams {
            arms: Some(true),
            ..d.clone()
        },
    ));
    cases.push((
        AssetKind::Tree,
        AssetParams {
            shape: Some(AssetShape::Cone),
            ..d.clone()
        },
    ));
    cases.push((
        AssetKind::Rock,
        AssetParams {
            pieces: Some(4),
            ..d.clone()
        },
    ));
    for (k, p) in cases {
        let o = asset(k, &p).unwrap();
        for t in &o.tags {
            assert!(
                !tags::BUILTIN.contains(t),
                "{k:?}: part tag {t} is a built-in tag"
            );
        }
    }
}

/// Names of the session's images.
#[cfg(feature = "texgen")]
fn images(s: &Session) -> Vec<String> {
    s.images.iter().map(|i| i.name.clone()).collect()
}

#[cfg(feature = "texgen")]
#[test]
fn assets_come_textured_and_share_their_images() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"asset","kind":"barrel"}));
    let first = images(&s);
    assert!(
        first.iter().any(|n| n == "asset_wood_grain_base_color"),
        "{first:?}"
    );
    let m = s.materials().iter().find(|m| m.name == "wood").unwrap();
    assert!(m.base_color_texture.is_some());
    // Another barrel: nothing new. A chest: the same wood and iron.
    ok(
        &mut s,
        json!({"op":"asset","kind":"barrel","center":[2,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"asset","kind":"treasure_chest","center":[4,0,0]}),
    );
    assert_eq!(images(&s), first);
    // The pictures are small.
    let bytes: usize = s
        .images
        .iter()
        .map(|i| i.image.data.as_ref().unwrap().len())
        .sum();
    assert!(bytes < 300_000, "{bytes}");
    // Recolour keeps the picture: the colour tints it.
    ok(
        &mut s,
        json!({"op":"set_material","object":"barrel","name":"wood","color":[0.1,0.2,0.6]}),
    );
    let m = s.materials().iter().find(|m| m.name == "wood").unwrap();
    assert_eq!(m.color, [0.1, 0.2, 0.6, 1.0]);
    assert!(m.base_color_texture.is_some());
}

#[cfg(feature = "texgen")]
#[test]
fn textures_false_gives_flat_colours() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"asset","kind":"tree","textures":false}));
    assert!(images(&s).is_empty());
    assert!(s.materials().iter().all(|m| m.base_color_texture.is_none()));
    let m = &s.object("tree").unwrap().mesh;
    assert!(m.attr(AttrDomain::Corner, "color0").is_none());
    // The colours are the flat ones, not the textures' tints.
    let leaves = s.materials().iter().find(|m| m.name == "leaves").unwrap();
    assert!(leaves.color[1] < 0.6, "{:?}", leaves.color);
}

#[cfg(feature = "texgen")]
#[test]
fn leaves_are_cut_out_by_alpha() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"asset","kind":"tree"}));
    ok(
        &mut s,
        json!({"op":"asset","kind":"tree","shape":"palm","center":[4,0,0]}),
    );
    let leaves = s.materials().iter().find(|m| m.name == "leaves").unwrap();
    assert_eq!(leaves.alpha_mode, Some(crate::command::AlphaModeArg::Mask));
    assert_eq!(
        images(&s).iter().filter(|n| n.contains("foliage")).count(),
        1,
        "one atlas for every tree"
    );
}
