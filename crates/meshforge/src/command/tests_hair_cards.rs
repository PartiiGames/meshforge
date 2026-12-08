//! `hair_cards` through the command API (fur on a ball: no characters).

use super::*;
use super::texture_cmd::AlphaModeArg;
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

#[test]
fn baked_textures_go_into_gltf() {
    let mut s = furry();
    let e = err(
        &mut s,
        json!({"op":"hair_cards","object":"hair","bake":{"size":[8,8]}}),
    );
    assert_eq!(e["field"], "bake.size", "{e}");
    let e = err(
        &mut s,
        json!({"op":"hair_cards","object":"hair","bake":{"alpha_cutoff":2}}),
    );
    assert_eq!(e["field"], "bake.alpha_cutoff", "{e}");
    assert!(s.materials().is_empty(), "a failed bake changes nothing");
    let r = ok(
        &mut s,
        json!({"op":"hair_cards","object":"hair","bake":{"size":[256,128],"alpha_cutoff":0.25}}),
    );
    let hc = &r["hair_cards"];
    assert_eq!(hc["material"], "hair_cards", "{r}");
    assert_eq!(
        hc["images"],
        json!(["hair_cards_color", "hair_cards_flow", "hair_cards_data"])
    );
    let m = &s.materials()[0];
    assert_eq!(m.base_color_texture.as_ref().unwrap().image, "hair_cards_color");
    assert_eq!(m.anisotropy_texture.as_ref().unwrap().image, "hair_cards_flow");
    assert_eq!(m.alpha_cutoff, Some(0.25));
    assert!(m.double_sided);
    // Every level uses the material.
    for n in ["hair_cards_lod0", "hair_cards_lod1", "hair_cards_lod2"] {
        let mesh = &s.object(n).unwrap().mesh;
        let layer = mesh
            .attr(crate::attr::AttrDomain::Face, crate::attr::MATERIAL)
            .and_then(|a| a.as_i32())
            .unwrap();
        assert!(layer.iter().all(|&x| x == 0), "{n}");
    }
    let r = ok(
        &mut s,
        json!({"op":"export_glb","objects":["hair_cards_lod0"]}),
    );
    let glb = crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    let jlen = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&glb[20..20 + jlen]).unwrap();
    assert!(
        doc["extensionsUsed"]
            .as_array()
            .unwrap()
            .contains(&json!("KHR_materials_anisotropy")),
        "{}",
        doc["extensionsUsed"]
    );
    let mj = &doc["materials"][0];
    assert_eq!(mj["alphaMode"], "MASK");
    assert_eq!(mj["doubleSided"], true);
    let an = &mj["extensions"]["KHR_materials_anisotropy"];
    assert_eq!(an["anisotropyStrength"], 1.0, "{an}");
    assert!(an["anisotropyTexture"]["index"].is_u64(), "{an}");
    // Colour and flow are exported (the data map stays in the session).
    assert_eq!(doc["images"].as_array().unwrap().len(), 2);
    let set = crate::io::gltf::read_material_set(&glb, None).unwrap();
    let gm = &set.materials[0];
    let bc = &set.images[gm.base_color_texture.unwrap().image];
    let h = crate::io::image::sniff(bc.data.as_ref().unwrap()).unwrap();
    assert_eq!((h.width, h.height), (256, 128));
    // Import keeps the anisotropy map.
    let an = gm.anisotropy_texture.expect("anisotropy map read back");
    assert_eq!(set.images[an.image].name, "hair_cards_flow");
    assert_eq!(gm.anisotropy_strength, 1.0);
}

#[test]
fn coverage_alpha_makes_a_blended_material() {
    let mut s = furry();
    let e = err(
        &mut s,
        json!({"op":"hair_cards","object":"hair","bake":{"alpha":"coverage","alpha_cutoff":0.3}}),
    );
    assert_eq!(e["field"], "bake.alpha_cutoff", "{e}");
    let e = err(&mut s, json!({"op":"hair_cards","object":"hair","bake":{"alpha":"mean"}}));
    assert!(e.to_string().contains("alpha"), "{e}");
    assert!(s.materials().is_empty(), "a failed bake changes nothing");
    ok(&mut s, json!({"op":"hair_cards","object":"hair","bake":{"size":[256,128],"alpha":"coverage"}}));
    let m = &s.materials()[0];
    assert_eq!(m.alpha_mode, Some(AlphaModeArg::Blend));
    assert_eq!(m.alpha_cutoff, None);
    let r = ok(&mut s, json!({"op":"export_glb","objects":["hair_cards_lod0"]}));
    let glb = crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    let jlen = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&glb[20..20 + jlen]).unwrap();
    assert_eq!(doc["materials"][0]["alphaMode"], "BLEND");
    // The default stays alpha-tested.
    let mut s = furry();
    ok(&mut s, json!({"op":"hair_cards","object":"hair","bake":{"size":[256,128],"alpha":"union"}}));
    assert_eq!(s.materials()[0].alpha_mode, Some(AlphaModeArg::Mask));
    assert_eq!(s.materials()[0].alpha_cutoff, Some(0.3));
}

/// Largest |n . t| over the exported TANGENT / NORMAL of the first mesh
/// (`None` when no TANGENT is written). Reads the GLB's float accessors
/// directly (tightly packed, as the exporter writes them).
fn worst_tangent_dot(glb: &[u8]) -> Option<f32> {
    let jlen = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&glb[20..20 + jlen]).unwrap();
    let bin = &glb[20 + jlen + 8..];
    let floats = |acc: u64, comps: usize| -> Vec<f32> {
        let a = &doc["accessors"][acc as usize];
        let v = &doc["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
        let off = v["byteOffset"].as_u64().unwrap_or(0) as usize + a["byteOffset"].as_u64().unwrap_or(0) as usize;
        let stride = v["byteStride"].as_u64().unwrap_or(4 * comps as u64) as usize;
        let n = a["count"].as_u64().unwrap() as usize;
        (0..n)
            .flat_map(|i| (0..comps).map(move |c| (i, c)))
            .map(|(i, c)| {
                let o = off + i * stride + 4 * c;
                f32::from_le_bytes(bin[o..o + 4].try_into().unwrap())
            })
            .collect()
    };
    let attrs = &doc["meshes"][0]["primitives"][0]["attributes"];
    let t = floats(attrs.get("TANGENT")?.as_u64()?, 4);
    let n = floats(attrs["NORMAL"].as_u64()?, 3);
    Some(
        n.chunks(3)
            .zip(t.chunks(4))
            .map(|(n, t)| (n[0] * t[0] + n[1] * t[1] + n[2] * t[2]).abs())
            .fold(0.0, f32::max),
    )
}

#[test]
fn tangents_follow_edits() {
    let mut s = furry();
    ok(&mut s, json!({"op":"hair_cards","object":"hair","cards":[60,20]}));
    let export = |s: &mut Session, o: &str| {
        let r = ok(s, json!({"op":"export_glb","objects":[o]}));
        crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap()
    };
    let d = worst_tangent_dot(&export(&mut s, "hair_cards_lod0")).expect("tangents written");
    assert!(d < 0.05, "fresh cards n.t {d}");
    // A transform modifier turns the tangents with the normals (and a
    // mirror flips w).
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"hair_cards_lod0","modifier":{"type":"transform","rotate_deg":[90,0,30],"scale":[-1,2,1]}}),
    );
    let d = worst_tangent_dot(&export(&mut s, "hair_cards_lod0")).expect("tangents kept");
    assert!(d < 0.05, "after the transform modifier n.t {d}");
    // A destructive transform drops stored normals and their tangents.
    ok(
        &mut s,
        json!({"op":"transform","object":"hair_cards_lod1","target":"object","rotate_deg":[90,0,0]}),
    );
    if let Some(d) = worst_tangent_dot(&export(&mut s, "hair_cards_lod1")) {
        assert!(d < 0.05, "after transform n.t {d}");
    }
}

#[test]
fn merge_modifier_drops_welded_tangents() {
    let mut s = furry();
    ok(&mut s, json!({"op":"hair_cards","object":"hair","cards":[60,20]}));
    let export = |s: &mut Session, o: &str| {
        let r = ok(s, json!({"op":"export_glb","objects":[o]}));
        crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap()
    };
    // A merge that welds nothing keeps the tangents.
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"hair_cards_lod1","modifier":{"type":"merge","distance":1e-7}}),
    );
    assert!(worst_tangent_dot(&export(&mut s, "hair_cards_lod1")).is_some(), "no weld keeps TANGENT");
    // One that welds drops them (corner frames of the old topology).
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"hair_cards_lod0","modifier":{"type":"merge","distance":0.5}}),
    );
    assert_eq!(worst_tangent_dot(&export(&mut s, "hair_cards_lod0")), None);
}

#[test]
fn exported_tangents_are_orthogonal_to_exported_normals() {
    let mut s = furry();
    ok(&mut s, json!({"op":"hair_cards","object":"hair","cards":[60,20]}));
    for normals in ["auto", "flat", "smooth", "keep"] {
        let r = ok(
            &mut s,
            json!({"op":"export_glb","objects":["hair_cards_lod0"],"normals":normals}),
        );
        let glb = crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
        let d = worst_tangent_dot(&glb).unwrap_or_else(|| panic!("normals {normals}: no TANGENT"));
        assert!(d < 1e-4, "normals {normals}: n.t {d}");
    }
}
