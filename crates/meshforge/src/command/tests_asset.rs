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

/// Faces of the crown of tree `name`: how many are leaf cards' (a card has
/// a flat four-cornered back; the solid crown is all triangles).
#[cfg(feature = "texgen")]
fn cards(s: &Session, name: &str) -> usize {
    let o = s.object(name).unwrap();
    let mat = s.materials().iter().position(|m| m.name == "leaves");
    let layer = o.mesh.attr(AttrDomain::Face, crate::attr::MATERIAL);
    let layer = layer.unwrap().as_i32().unwrap();
    o.mesh
        .faces()
        .filter(|&f| layer[f.index()] == mat.unwrap() as i32)
        .filter(|&f| o.mesh.face_halfedges(f).count() == 4)
        .count()
}

/// A tree's crown suits the `leaves` material it really gets: cards only
/// for the cut-out atlas, whatever came first.
#[cfg(feature = "texgen")]
#[test]
fn tree_crowns_suit_the_leaves_material() {
    let tree = |s: &mut Session, name: &str, textures: bool| {
        ok(
            s,
            json!({"op":"asset","kind":"tree","name":name,"textures":textures}),
        )
    };
    let warned = |r: &Value| r["warnings"].to_string().contains("'leaves' is reused");
    // Flat first: the second one keeps solid crowns, and says so.
    let mut s = Session::new();
    assert!(!warned(&tree(&mut s, "a", false)));
    assert!(warned(&tree(&mut s, "b", true)));
    assert_eq!((cards(&s, "a"), cards(&s, "b")), (0, 0));
    // Textured first: the second one gets cards.
    let mut s = Session::new();
    assert!(!warned(&tree(&mut s, "a", true)));
    assert!(warned(&tree(&mut s, "b", false)));
    assert!(cards(&s, "a") > 0 && cards(&s, "a") == cards(&s, "b"));
    // Recoloured leaves are still cut out.
    ok(
        &mut s,
        json!({"op":"set_material","object":"a","name":"leaves","color":[0.6,0.3,0.05]}),
    );
    assert!(!warned(&tree(&mut s, "c", true)));
    assert!(cards(&s, "c") > 0);
    // Made opaque, they are not.
    ok(
        &mut s,
        json!({"op":"set_material","object":"a","name":"leaves","alpha_mode":"opaque"}),
    );
    assert!(warned(&tree(&mut s, "d", true)));
    assert_eq!(cards(&s, "d"), 0);
    // A user's own material, also one cut out by another picture.
    for alpha in ["opaque", "mask"] {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":"box"}),
        );
        ok(
            &mut s,
            json!({"op":"generate_texture","name":"mine","preset":"grass"}),
        );
        ok(
            &mut s,
            json!({"op":"set_material","object":"box","name":"leaves","color":[1,0,0],
                "alpha_mode":alpha,"base_color_texture":{"image":"mine_base_color"}}),
        );
        let before = s.materials()[0].clone();
        assert!(warned(&tree(&mut s, "a", true)), "{alpha}");
        assert_eq!(cards(&s, "a"), 0, "{alpha}");
        assert_eq!(s.materials()[0], before, "used as it is");
    }
    // Palms and pines follow the same rule.
    for shape in ["cone", "palm"] {
        let mut s = Session::new();
        tree(&mut s, "a", false);
        ok(
            &mut s,
            json!({"op":"asset","kind":"tree","name":"b","shape":shape}),
        );
        ok(
            &mut s,
            json!({"op":"asset","kind":"tree","name":"c","shape":shape,"textures":false}),
        );
        let n = |k: &str| s.object(k).unwrap().mesh.num_faces();
        assert_eq!(n("b"), n("c"), "{shape}");
    }
}

/// With no room for the atlas the tree is flat and solid, not green squares.
#[cfg(feature = "texgen")]
#[test]
fn a_full_session_gets_solid_trees() {
    use super::texture_cmd::MAX_IMAGES;
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"generate_texture","name":"one","preset":"grass"}),
    );
    let mut k = 0;
    while s.images.len() < MAX_IMAGES {
        let mut i = s.images[0].clone();
        i.name = format!("fill{k}");
        i.image.name.clone_from(&i.name);
        s.images.push(i);
        k += 1;
    }
    let r = ok(&mut s, json!({"op":"asset","kind":"tree"}));
    assert!(r["warnings"].to_string().contains("image limits"), "{r}");
    assert_eq!(s.images.len(), MAX_IMAGES);
    let leaves = s.materials().iter().find(|m| m.name == "leaves").unwrap();
    assert!(leaves.base_color_texture.is_none() && leaves.alpha_mode.is_none());
    assert_eq!(cards(&s, "tree"), 0);
    // Room for one image: the atlas goes first.
    s.images.pop();
    let mut t = Session::new();
    t.images = s.images.clone();
    ok(&mut t, json!({"op":"asset","kind":"tree"}));
    assert!(cards(&t, "tree") > 0);
}

/// An image that has an asset map's name but shows something else is left
/// alone; the asset's own gets the next free name.
#[cfg(feature = "texgen")]
#[test]
fn a_foreign_image_with_an_asset_name_is_not_used() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"generate_texture","name":"asset_foliage","preset":"grass"}),
    );
    let name = "asset_foliage_base_color";
    let mine = s.image(name).unwrap().data.clone();
    ok(&mut s, json!({"op":"asset","kind":"tree"}));
    assert_eq!(s.image(name).unwrap().data, mine);
    let slot = |s: &Session| {
        let m = s.materials().iter().find(|m| m.name == "leaves").unwrap();
        m.base_color_texture.as_ref().unwrap().image.clone()
    };
    assert_eq!(slot(&s), "asset_foliage_base_color_2");
    assert!(cards(&s, "tree") > 0);
    // The next tree shares it.
    let n = s.images.len();
    ok(
        &mut s,
        json!({"op":"asset","kind":"tree","center":[4,0,0]}),
    );
    assert_eq!(s.images.len(), n);
}

/// The face budget counts the crown a tree will really get.
#[cfg(feature = "texgen")]
#[test]
fn a_flat_tree_is_budgeted_without_leaf_cards() {
    let tree = |textures: bool| json!({"op":"asset","kind":"tree","textures":textures});
    let limit = json!({"op":"set_limits","max_faces":500});
    let mut s = Session::new();
    ok(&mut s, limit.clone());
    ok(&mut s, tree(false));
    // The session's flat `leaves` keeps the next one solid too.
    ok(&mut s, tree(true));
    let mut s = Session::new();
    ok(&mut s, limit.clone());
    let r: Value = serde_json::from_str(&s.apply_json(&tree(true).to_string())).unwrap();
    assert_eq!(r["error"]["code"], "budget_exceeded", "{r}");
    // The cut-out `leaves` gives cards whatever `textures` says.
    let mut s = Session::new();
    ok(&mut s, tree(true));
    ok(&mut s, limit);
    let r: Value = serde_json::from_str(&s.apply_json(&tree(false).to_string())).unwrap();
    assert_eq!(r["error"]["code"], "budget_exceeded", "{r}");
}

/// A tree's materials come in its parts' order, each at its own index.
#[test]
fn tree_materials_keep_their_order() {
    for textures in [true, false] {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"asset","kind":"tree","textures":textures}),
        );
        let names: Vec<_> = s
            .materials()
            .iter()
            .map(|m| (m.index, m.name.as_str()))
            .collect();
        assert_eq!(names, [(0, "bark"), (1, "leaves")]);
    }
}

/// Every leaf card of a wide tree is held by the crown, itself or through
/// other cards (crowns 2 with seed 55 and crowns 7 with seed 80 at [5, 4, 5]
/// left one hanging about 0.1 m off).
#[cfg(feature = "texgen")]
#[test]
fn no_leaf_card_floats_off_a_wide_tree() {
    let work = |crowns: u32| {
        let mut out = Vec::new();
        let mut s = Session::new();
        for seed in 0..100 {
            for size in [json!([5, 4, 5]), json!([3.4, 4, 3.4])] {
                ok(
                    &mut s,
                    json!({"op":"asset","kind":"tree","name":"t","crowns":crowns,"seed":seed,"size":size}),
                );
                assert!(cards(&s, "t") > 40);
                let loose = s.part_report(0.002, &|_| false).floating.unwrap();
                if !loose.is_empty() {
                    out.push(format!("crowns {crowns} seed {seed} size {size}: {}", loose.len()));
                }
                ok(&mut s, json!({"op":"delete_object","object":"t"}));
            }
        }
        out
    };
    let bad: Vec<String> = std::thread::scope(|t| {
        let all: Vec<_> = (1..=8).map(|k| t.spawn(move || work(k))).collect();
        all.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Commands that 0.7.0 ran build the props it built, shapes and materials;
/// later ones in the same session today's.
#[cfg(feature = "replay-060")]
#[test]
fn commands_of_070_build_its_props() {
    use crate::ops::{asset::asset_070, AssetKind, AssetParams};
    for kind in [
        AssetKind::Staircase,
        AssetKind::Bridge,
        AssetKind::PotionBottle,
        AssetKind::Sword,
        AssetKind::Axe,
        AssetKind::Rock,
        AssetKind::Lantern,
    ] {
        let mut s = Session::new();
        s.set_replay_070(true);
        ok(&mut s, json!({"op":"asset","kind":kind.name(),"name":"old"}));
        s.set_replay_070(false);
        let had = s.materials().len();
        ok(&mut s, json!({"op":"asset","kind":kind.name(),"name":"new"}));
        let p = AssetParams {
            textured: cfg!(feature = "texgen"),
            ..AssetParams::default()
        };
        let (old, new) = (asset_070(kind, &p).unwrap(), crate::ops::asset(kind, &p).unwrap());
        let at = |s: &Session, n: &str| s.object(n).unwrap().mesh.positions().to_vec();
        assert_eq!(at(&s, "old"), old.mesh.positions(), "{kind:?}");
        assert_eq!(at(&s, "new"), new.mesh.positions(), "{kind:?}");
        assert_ne!(at(&s, "old"), at(&s, "new"), "{kind:?}");
        let names: Vec<&str> = s.materials()[..had].iter().map(|m| m.name.as_str()).collect();
        let want: Vec<&str> = old.materials.iter().map(|m| m.name).collect();
        assert_eq!(names, want, "{kind:?}");
    }
}
