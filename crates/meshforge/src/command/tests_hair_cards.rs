//! `hair_cards` through the command API (fur on a ball: no characters).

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

/// A ball with 3000 interpolated strands (`hair`).
fn furry() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.1,"segments":32,"rings":16}),
    );
    ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"guides","count":120,"length":0.12,"points":8,"seed":2}),
    );
    ok(
        &mut s,
        json!({"op":"hair_interpolate","object":"guides","name":"hair","count":3000}),
    );
    s
}

#[test]
fn cards_per_level_with_uvs_and_tangents() {
    let mut s = furry();
    let r = ok(&mut s, json!({"op":"hair_cards","object":"hair"}));
    let names = json!(["hair_cards_lod0", "hair_cards_lod1", "hair_cards_lod2"]);
    assert_eq!(r["created_objects"], names, "{r}");
    let hc = &r["hair_cards"];
    assert_eq!(hc["objects"], names);
    assert_eq!(hc["cards"], json!([120, 40, 13]), "{r}");
    assert_eq!(hc["strands"], 3000);
    assert_eq!(hc["atlas_grid"], json!([8, 2]));
    let tris: Vec<u64> = hc["triangles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect();
    assert!(tris[0] > tris[1] && tris[1] > tris[2], "{tris:?}");
    for (k, n) in ["hair_cards_lod0", "hair_cards_lod1", "hair_cards_lod2"]
        .iter()
        .enumerate()
    {
        let m = &s.object(n).unwrap().mesh;
        assert_eq!(m.num_faces() as u64, tris[k]);
        assert!(m
            .attr(crate::attr::AttrDomain::Corner, crate::attr::UV0)
            .is_some());
        assert!(m
            .attr(crate::attr::AttrDomain::Corner, crate::attr::TANGENT)
            .is_some());
    }
    // Explicit levels, names and atlas; a second run gets unique names.
    let r = ok(
        &mut s,
        json!({"op":"hair_cards","object":"hair","name":"c","cards":[60,20],"max_segments":[4,2],"atlas_grid":[4,4]}),
    );
    assert_eq!(r["created_objects"], json!(["c_lod0", "c_lod1"]));
    assert_eq!(r["hair_cards"]["cards"], json!([60, 20]));
    assert!(r["hair_cards"]["triangles"][0].as_u64().unwrap() <= 60 * 4 * 2);
    let r = ok(
        &mut s,
        json!({"op":"hair_cards","object":"hair","name":"c","cards":[10]}),
    );
    assert_eq!(r["created_objects"], json!(["c.1_lod0"]));
}

#[test]
fn deterministic_undo_and_export() {
    let mut a = furry();
    let mut b = furry();
    let cmd = json!({"op":"hair_cards","object":"hair","cards":[80,20]});
    ok(&mut a, cmd.clone());
    ok(&mut b, cmd);
    assert_eq!(
        a.object("hair_cards_lod0").unwrap().mesh.positions(),
        b.object("hair_cards_lod0").unwrap().mesh.positions()
    );
    ok(&mut a, json!({"op":"undo"}));
    assert!(a.object("hair_cards_lod0").is_none() && a.object("hair_cards_lod1").is_none());
    ok(&mut a, json!({"op":"redo"}));
    assert!(a.object("hair_cards_lod1").is_some());
    let r = ok(
        &mut a,
        json!({"op":"export_glb","objects":["hair_cards_lod0"]}),
    );
    let glb = crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    let jlen = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&glb[20..20 + jlen]).unwrap();
    let attrs = &doc["meshes"][0]["primitives"][0]["attributes"];
    for k in ["POSITION", "NORMAL", "TEXCOORD_0", "TANGENT"] {
        assert!(attrs.get(k).is_some(), "{k}: {attrs}");
    }
}

#[test]
fn errors_and_budget() {
    let mut s = furry();
    let e = err(&mut s, json!({"op":"hair_cards","object":"ball"}));
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "object", "{e}");
    for (cmd, field) in [
        (
            json!({"op":"hair_cards","object":"hair","cards":[]}),
            "cards",
        ),
        (
            json!({"op":"hair_cards","object":"hair","cards":[10, 20]}),
            "cards",
        ),
        (
            json!({"op":"hair_cards","object":"hair","cards":[0]}),
            "cards",
        ),
        (
            json!({"op":"hair_cards","object":"hair","cards":[1,1,1,1,1,1,1,1,1]}),
            "cards",
        ),
        (
            json!({"op":"hair_cards","object":"hair","max_segments":[0]}),
            "max_segments",
        ),
        (
            json!({"op":"hair_cards","object":"hair","max_segments":[65]}),
            "max_segments",
        ),
        (
            json!({"op":"hair_cards","object":"hair","atlas_grid":[0, 2]}),
            "atlas_grid",
        ),
        (
            json!({"op":"hair_cards","object":"hair","min_width":-1}),
            "min_width",
        ),
        (
            json!({"op":"hair_cards","object":"hair","max_width":1e12}),
            "max_width",
        ),
        (
            json!({"op":"hair_cards","object":"hair","name":" "}),
            "name",
        ),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["code"], "invalid_argument", "{cmd}: {e}");
        assert_eq!(e["field"], field, "{cmd}: {e}");
    }
    let e = err(&mut s, json!({"op":"hair_cards","object":"nope"}));
    assert_eq!(e["code"], "unknown_object", "{e}");
    // Budget: a small face limit refuses before any work.
    ok(&mut s, json!({"op":"set_limits","max_faces":500}));
    let e = err(
        &mut s,
        json!({"op":"hair_cards","object":"hair","cards":[3000]}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert!(s.object("hair_cards_lod0").is_none());
}
