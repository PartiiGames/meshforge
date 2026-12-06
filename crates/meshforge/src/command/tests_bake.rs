//! `bake_ao`: the image it stores, its use as an occlusion map, determinism
//! and argument checks.

use super::*;
use crate::io::gltf;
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

/// A 4 x 4 floor (grid in XY, facing +Z) with a unit box standing on it.
fn scene() -> Session {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"floor","nx":8,"ny":8,"size_x":4,"size_y":4}));
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box","size":1}));
    ok(&mut s, json!({"op":"transform","object":"box","translate":[0,0,0.5]}));
    s
}

fn image_bytes(s: &Session, name: &str) -> Vec<u8> {
    let i = s.image_index(name).expect("image stored");
    s.images[i].image.data.as_ref().unwrap().to_vec()
}

#[test]
fn bake_stores_png_and_box_darkens_floor() {
    let mut s = scene();
    let r = ok(&mut s, json!({"op":"bake_ao","object":"floor","size":64,"samples":32,"distance":2}));
    assert_eq!(r["image"]["name"], "floor_ao");
    assert_eq!(r["image"]["mime"], "image/png");
    assert_eq!(r["bake"]["map"], "ao");
    assert_eq!(r["bake"]["baked_texels"], 64 * 64);
    assert_eq!(r["history"]["undo"], 3, "a bake is not an undo step: {r}");
    let with_box = r["bake"]["mean"].as_f64().unwrap();
    assert!(with_box < 0.98, "the box occludes the floor: mean {with_box}");
    let png = image_bytes(&s, "floor_ao");
    assert_eq!(&png[1..4], b"PNG");
    // Alone (no occluders), a flat floor is fully open.
    let r = ok(&mut s, json!({"op":"bake_ao","object":"floor","image":"alone","size":64,"samples":8,"occluders":[]}));
    assert_eq!(r["bake"]["mean"], 1.0);
    assert_eq!(r["image"]["loaded"], json!(["floor_ao", "alone"]));
}

#[test]
fn bake_is_deterministic_and_replaces_by_name() {
    let mut s = scene();
    let cmd = json!({"op":"bake_ao","object":"box","size":32,"samples":16,"distance":1,"seed":3});
    ok(&mut s, cmd.clone());
    let a = image_bytes(&s, "box_ao");
    let r = ok(&mut s, cmd);
    assert!(r["warnings"].to_string().contains("replaced"), "{r}");
    assert_eq!(image_bytes(&s, "box_ao"), a);
    assert_eq!(s.images.len(), 1);
    ok(&mut s, json!({"op":"bake_ao","object":"box","size":32,"samples":16,"distance":1,"seed":4,"bit_depth":16}));
    assert_ne!(image_bytes(&s, "box_ao"), a);
}

#[test]
fn baked_image_exports_as_occlusion_map() {
    let mut s = scene();
    ok(&mut s, json!({"op":"bake_ao","object":"floor","size":32,"samples":8,"image":"floor_occ"}));
    ok(&mut s, json!({"op":"set_material","object":"floor","name":"ground","color":[0.5,0.5,0.5],
        "occlusion_texture":{"image":"floor_occ"}}));
    let r = ok(&mut s, json!({"op":"export_glb","objects":["floor"]}));
    let glb = base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    let set = gltf::read_material_set(&glb, None).unwrap();
    let occ = set.materials[0].occlusion_texture.unwrap();
    let img = &set.images[occ.image];
    assert_eq!(img.mime_type, "image/png");
    assert_eq!(&**img.data.as_ref().unwrap(), &image_bytes(&s, "floor_occ")[..]);
}

#[test]
fn bake_rejects_bad_arguments() {
    let mut s = scene();
    for (cmd, field) in [
        (json!({"op":"bake_ao","object":"floor","distance":0}), "distance"),
        (json!({"op":"bake_ao","object":"floor","distance":-1}), "distance"),
        (json!({"op":"bake_ao","object":"floor","size":0}), "size"),
        (json!({"op":"bake_ao","object":"floor","size":20000}), "size"),
        (json!({"op":"bake_ao","object":"floor","size":16384,"samples":65536}), "samples"),
        (json!({"op":"bake_ao","object":"floor","uv":9}), "uv"),
        (json!({"op":"bake_ao","object":"floor","uv":1,"size":8}), "uv"),
        (json!({"op":"bake_ao","object":"floor","bit_depth":12,"size":8}), "bit_depth"),
        (json!({"op":"bake_ao","object":"floor","image":" ","size":8}), "image"),
        (json!({"op":"bake_ao","object":"floor","samples":0,"size":8}), "samples"),
        (json!({"op":"bake_ao","object":"floor","margin":5000,"size":8}), "margin"),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["field"], field, "{cmd}: {e}");
    }
    let e = err(&mut s, json!({"op":"bake_ao","object":"nope"}));
    assert_eq!(e["code"], "unknown_object", "{e}");
    let e = err(&mut s, json!({"op":"bake_ao","object":"floor","occluders":["nope"],"size":8}));
    assert_eq!(e["code"], "unknown_object", "{e}");
    assert!(s.images.is_empty());
}
