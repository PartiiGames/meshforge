//! `generate_texture`: images in the session, material wiring, glTF export,
//! determinism and argument errors.

use super::*;
#[cfg(feature = "texgen")]
use crate::io::gltf;
use serde_json::Value;

fn run(s: &mut Session, cmd: Value) -> Value {
    serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap()
}

#[cfg_attr(not(feature = "texgen"), allow(dead_code))]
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

#[cfg(feature = "texgen")]
#[test]
fn preset_on_object_exports_textured_material() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"crate"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"generate_texture","preset":"wood","size":32,"seed":5,"object":"crate","uv_scale":[2,2]}),
    );
    let t = &r["texture"];
    assert_eq!(t["width"], 32);
    assert_eq!(t["seed"], 5);
    let names: Vec<&str> = t["images"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["wood_base_color", "wood_normal", "wood_orm"]);
    assert_eq!(r["material"]["name"], "wood");
    assert_eq!(
        r["material"]["base_color_texture"]["image"],
        "wood_base_color"
    );
    assert_eq!(r["assigned_faces"], 6);
    let out = ok(&mut s, json!({"op":"export_glb"}));
    let glb = base64::decode(out["glb_base64"].as_str().unwrap()).unwrap();
    let set = gltf::read_material_set(&glb, None).unwrap();
    let m = &set.materials[0];
    assert_eq!(set.images.len(), 3);
    let orm = m.metallic_roughness_texture.unwrap().image;
    assert_eq!(
        m.occlusion_texture.unwrap().image,
        orm,
        "one image, two maps"
    );
    assert_eq!(
        m.base_color_texture.unwrap().transform.unwrap().scale,
        [2.0, 2.0]
    );
    let png = set.images[m.base_color_texture.unwrap().image]
        .data
        .as_ref()
        .unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
}

#[cfg(feature = "texgen")]
#[test]
fn deterministic_replace_and_recipe() {
    let mut s = Session::new();
    let recipe = json!({"size":16,"fields":[{"name":"n","layers":[{"pattern":{"type":"voronoi","scale":4}}]}],
        "base_color":[{"field":"n","ramp":[{"pos":0,"color":"#203040"},{"pos":1,"color":"#e0d0c0"}]}]});
    let a = ok(
        &mut s,
        json!({"op":"generate_texture","name":"cells","recipe":recipe}),
    );
    assert_eq!(
        a["texture"]["images"].as_array().unwrap().len(),
        2,
        "no height: no normal map"
    );
    let bytes_a = s
        .images
        .iter()
        .find(|i| i.name == "cells_base_color")
        .unwrap()
        .image
        .data
        .clone();
    let b = ok(
        &mut s,
        json!({"op":"generate_texture","name":"cells","recipe":recipe}),
    );
    assert!(b["warnings"].to_string().contains("replaced image"));
    assert_eq!(s.images.len(), 2);
    let bytes_b = s
        .images
        .iter()
        .find(|i| i.name == "cells_base_color")
        .unwrap()
        .image
        .data
        .clone();
    assert_eq!(bytes_a, bytes_b);
    ok(
        &mut s,
        json!({"op":"generate_texture","name":"cells","recipe":recipe,"seed":9}),
    );
    let bytes_c = s
        .images
        .iter()
        .find(|i| i.name == "cells_base_color")
        .unwrap()
        .image
        .data
        .clone();
    assert_ne!(bytes_a, bytes_c);
}

#[cfg(feature = "texgen")]
#[test]
fn triplanar_bakes_onto_the_object_uvs() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"crate"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"generate_texture","name":"skin","preset":"stone","size":64,"object":"crate","projection":"triplanar","scale":0.5}),
    );
    let t = &r["texture"];
    assert_eq!(t["projection"], "triplanar");
    assert_eq!(t["tileable"], false);
    let cov = t["uv_coverage"].as_f64().unwrap();
    assert!(cov > 0.05 && cov <= 1.0, "{cov}");
    assert_eq!(
        r["material"]["base_color_texture"]["image"],
        "skin_base_color"
    );
    assert!(r["material"]["base_color_texture"].get("scale").is_none());
    // Errors.
    let e = err(
        &mut s,
        json!({"op":"generate_texture","preset":"stone","projection":"triplanar"}),
    );
    assert_eq!(e["field"], "object");
    let e = err(
        &mut s,
        json!({"op":"generate_texture","preset":"stone","scale":2}),
    );
    assert_eq!(e["field"], "scale");
    let e = err(
        &mut s,
        json!({"op":"generate_texture","preset":"stone","object":"crate","projection":"triplanar","uv_scale":[2,2]}),
    );
    assert_eq!(e["field"], "uv_scale");
}

#[test]
fn argument_errors() {
    let mut s = Session::new();
    if crate::command::types::unavailable_feature("generate_texture").is_some() {
        let e = err(&mut s, json!({"op":"generate_texture","preset":"wood"}));
        assert_eq!(e["code"], "unsupported_op");
        return;
    }
    for (cmd, field) in [
        (json!({"op":"generate_texture"}), "preset"),
        (json!({"op":"generate_texture","preset":"plaid"}), "preset"),
        (
            json!({"op":"generate_texture","preset":"wood","recipe":{}}),
            "recipe",
        ),
        (
            json!({"op":"generate_texture","preset":"wood","size":5000}),
            "size",
        ),
        (
            json!({"op":"generate_texture","preset":"wood","size":0}),
            "size",
        ),
        (
            json!({"op":"generate_texture","recipe":{"bogus":1}}),
            "recipe",
        ),
        (
            json!({"op":"generate_texture","recipe":{"normal":{}}}),
            "recipe",
        ),
        (
            json!({"op":"generate_texture","preset":"wood","material":"m"}),
            "object",
        ),
        (
            json!({"op":"generate_texture","preset":"wood","name":" "}),
            "name",
        ),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["field"], field, "{cmd}: {e}");
    }
    let e = err(
        &mut s,
        json!({"op":"generate_texture","preset":"wood","object":"nope"}),
    );
    assert_eq!(e["code"], "unknown_object");
    // Too much work: 4096^2 texels x many layers.
    let layers: Vec<Value> = (0..80)
        .map(|_| json!({"pattern":{"type":"noise"}}))
        .collect();
    let e = err(
        &mut s,
        json!({"op":"generate_texture","size":4096,"recipe":{"fields":[{"name":"a","layers":layers[..32]},{"name":"b","layers":layers[32..64]},{"name":"c","layers":layers[64..]}]}}),
    );
    assert_eq!(e["field"], "size", "{e}");
    assert!(s.images.is_empty(), "nothing stored on errors");
}
