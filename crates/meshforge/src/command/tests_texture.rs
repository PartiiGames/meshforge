//! `load_image`, texture maps on `set_material`, `paint_vertex_colors`,
//! and their glTF round trip.

use super::*;
use crate::io::gltf;
use serde_json::Value;

/// A real 1x1 RGBA PNG.
const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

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

fn glb_of(r: &Value) -> Vec<u8> {
    base64::decode(r["glb_base64"].as_str().unwrap()).unwrap()
}

fn textured_session() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"crate"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"load_image","name":"wood","data":PNG_1X1}),
    );
    assert_eq!(r["image"]["mime"], "image/png");
    assert_eq!(
        (r["image"]["width"].as_u64(), r["image"]["height"].as_u64()),
        (Some(1), Some(1))
    );
    assert_eq!(r["history"]["undo"], 1, "images are not undo steps: {r}");
    // Different bytes (a trailing byte after IEND), so it stays its own image.
    let mut nrm = base64::decode(PNG_1X1).unwrap();
    nrm.push(0);
    ok(
        &mut s,
        json!({"op":"load_image","name":"nrm","data":base64::encode(&nrm)}),
    );
    ok(
        &mut s,
        json!({"op":"load_image","name":"sky","uri":"textures/sky.jpg"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"set_material","object":"crate","name":"wood","color":[1,1,1],
            "base_color_texture":{"image":"wood","scale":[4,4],"rotation_deg":90,"wrap_u":"mirror","filter":"nearest"},
            "normal_texture":{"image":"nrm","strength":0.5,"uv":0},
            "occlusion_texture":{"image":"wood","strength":0.75},
            "emissive_texture":{"image":"sky"},
            "emissive":[0.2,0.1,0],"emissive_strength":3,
            "alpha_mode":"mask","alpha_cutoff":0.3,"double_sided":true}),
    );
    assert_eq!(r["material"]["base_color_texture"]["image"], "wood");
    assert_eq!(r["material"]["alpha_mode"], "mask");
    s
}

#[test]
fn textured_material_exports_images_samplers_and_transforms() {
    let mut s = textured_session();
    let glb = glb_of(&ok(&mut s, json!({"op":"export_glb"})));
    let set = gltf::read_material_set(&glb, None).unwrap();
    assert_eq!(set.materials.len(), 1);
    let m = &set.materials[0];
    // wood (embedded), nrm (embedded), sky (uri).
    assert_eq!(set.images.len(), 3);
    let bc = m.base_color_texture.unwrap();
    let img = &set.images[bc.image];
    assert_eq!(
        &**img.data.as_ref().unwrap(),
        &base64::decode(PNG_1X1).unwrap()[..]
    );
    let tr = bc.transform.unwrap();
    assert_eq!(tr.scale, [4.0, 4.0]);
    assert!((tr.rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
    assert_eq!(bc.sampler.wrap_s, gltf::WRAP_MIRROR);
    assert_eq!(bc.sampler.wrap_t, gltf::WRAP_REPEAT);
    assert_eq!(bc.sampler.mag_filter, Some(gltf::FILTER_NEAREST));
    assert_eq!(m.normal_texture.unwrap().scale, 0.5);
    assert_eq!(m.occlusion_texture.unwrap().scale, 0.75);
    assert_eq!(
        m.occlusion_texture.unwrap().image,
        bc.image,
        "one image, two maps"
    );
    let em = &set.images[m.emissive_texture.unwrap().image];
    assert_eq!(em.uri.as_deref(), Some("textures/sky.jpg"));
    assert_eq!(em.mime_type, "image/jpeg");
    assert_eq!(m.emissive, [0.2, 0.1, 0.0]);
    assert_eq!(m.emissive_strength, 3.0);
    assert_eq!(m.alpha_mode, Some(gltf::AlphaMode::Mask));
    assert_eq!(m.alpha_cutoff, 0.3);
    assert!(m.double_sided);

    // Re-import into a fresh session, export again: same material, same bytes.
    let mut t = Session::new();
    let r = ok(
        &mut t,
        json!({"op":"import_gltf","data":base64::encode(&glb),"name":"crate"}),
    );
    assert!(r.get("warnings").is_none(), "{r}");
    let before = s.materials()[0].clone();
    let after = t.materials()[0].clone();
    assert_eq!(after.base_color_texture.as_ref().unwrap().image, "wood");
    assert_eq!(
        MaterialInfo {
            base_color_texture: None,
            normal_texture: None,
            occlusion_texture: None,
            emissive_texture: None,
            ..before.clone()
        },
        MaterialInfo {
            base_color_texture: None,
            normal_texture: None,
            occlusion_texture: None,
            emissive_texture: None,
            ..after.clone()
        }
    );
    let glb2 = glb_of(&ok(&mut t, json!({"op":"export_glb"})));
    let set2 = gltf::read_material_set(&glb2, None).unwrap();
    assert_eq!(set2.images, {
        let mut i = set.images.clone();
        // Import names images after the glTF image names, so they match.
        for (a, b) in i.iter_mut().zip(&set2.images) {
            a.name = b.name.clone();
        }
        i
    });
    assert_eq!(set2.materials, set.materials);
}

#[test]
fn set_material_texture_errors_and_clear() {
    let mut s = textured_session();
    let e = err(
        &mut s,
        json!({"op":"set_material","object":"crate","name":"x","base_color_texture":{"image":"nope"}}),
    );
    assert_eq!(e["field"], "base_color_texture.image");
    assert!(e.to_string().contains("one of: wood"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"set_material","object":"crate","name":"x","base_color_texture":{"uv":0}}),
    );
    assert_eq!(e["field"], "base_color_texture.image");
    let e = err(
        &mut s,
        json!({"op":"set_material","object":"crate","name":"x","base_color_texture":{"image":"wood","strength":2}}),
    );
    assert_eq!(e["field"], "base_color_texture.strength");
    let e = err(
        &mut s,
        json!({"op":"set_material","object":"crate","name":"x","base_color_texture":{"image":"wood","uv":9}}),
    );
    assert_eq!(e["field"], "base_color_texture.uv");
    let e = err(
        &mut s,
        json!({"op":"set_material","object":"crate","name":"wood","normal_texture":{"image":"wood"},"clear_textures":["normal"]}),
    );
    assert_eq!(e["field"], "clear_textures");
    // A failed set_material changes nothing.
    assert_eq!(s.materials().len(), 1);
    let r = ok(
        &mut s,
        json!({"op":"set_material","object":"crate","name":"wood","clear_textures":["normal","emissive"],"roughness":0.3}),
    );
    assert!(r["material"].get("normal_texture").is_none(), "{r}");
    assert!(r["material"].get("emissive_texture").is_none());
    assert_eq!(r["material"]["base_color_texture"]["image"], "wood", "kept");
    assert!((r["material"]["roughness"].as_f64().unwrap() - 0.3).abs() < 1e-6);
    // Undo restores the maps.
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.materials()[0].normal_texture.is_some());
}

#[test]
fn load_image_errors_and_replace() {
    let mut s = Session::new();
    let e = err(
        &mut s,
        json!({"op":"load_image","data":base64::encode(b"GIF89a....")}),
    );
    assert_eq!(e["field"], "data");
    let e = err(&mut s, json!({"op":"load_image","path":"x.png"}));
    assert_eq!(e["field"], "path");
    let e = err(&mut s, json!({"op":"load_image","uri":"textures/x.tga"}));
    assert_eq!(e["field"], "uri");
    let e = err(&mut s, json!({"op":"load_image"}));
    assert_eq!(e["field"], "data");
    let r = ok(&mut s, json!({"op":"load_image","data":PNG_1X1}));
    assert_eq!(r["image"]["name"], "image");
    let r = ok(&mut s, json!({"op":"load_image","data":PNG_1X1}));
    assert_eq!(r["image"]["name"], "image.1", "unnamed loads never replace");
    let r = ok(
        &mut s,
        json!({"op":"load_image","name":"image","data":PNG_1X1}),
    );
    assert_eq!(r["warnings"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["image"]["loaded"], json!(["image", "image.1"]));
}

#[test]
fn vertex_colors_paint_survive_edits_and_export() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"paint_vertex_colors","object":"c","faces":[0],"color":[1,0,0]}),
    );
    assert_eq!(r["painted_corners"], 4);
    let r = ok(
        &mut s,
        json!({"op":"paint_vertex_colors","object":"c","faces":[1],
            "gradient":{"colors":[[0,0,0],[1,1,1,0.5]],"from":[0,-0.5,0],"to":[0,0.5,0]}}),
    );
    assert_eq!(r["painted_corners"], 4);
    ok(&mut s, json!({"op":"subdivide","object":"c","levels":1}));
    let glb = glb_of(&ok(&mut s, json!({"op":"export_glb"})));
    let doc_json = {
        let n = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        serde_json::from_slice::<Value>(&glb[20..20 + n]).unwrap()
    };
    assert!(doc_json["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"].is_number());
    let back = gltf::import(&glb).unwrap();
    let c = back.objects[0]
        .mesh
        .attr(crate::AttrDomain::Corner, crate::attr::COLOR0)
        .unwrap()
        .as_vec4()
        .unwrap()
        .to_vec();
    assert!(c.contains(&[1.0, 0.0, 0.0, 1.0]), "red kept");
    assert!(c.contains(&[1.0; 4]), "unpainted corners white");

    // Selection by vertices, radial, then remove.
    ok(
        &mut s,
        json!({"op":"select","object":"c","select":{"vertices":[0]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"paint_vertex_colors","object":"c","target":"selection",
            "gradient":{"kind":"radial","colors":[[0,0,1],[0,1,0]],"center":[0,0,0],"radius":1}}),
    );
    assert!(r["painted_corners"].as_u64().unwrap() >= 3, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"paint_vertex_colors","object":"c","remove":true}),
    );
    assert_eq!(r["painted_corners"], 0);
    let r = ok(
        &mut s,
        json!({"op":"paint_vertex_colors","object":"c","remove":true}),
    );
    assert!(r["warnings"].is_array());
}

#[test]
fn paint_vertex_colors_errors() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    for (cmd, field) in [
        (json!({"op":"paint_vertex_colors","object":"c"}), "color"),
        (
            json!({"op":"paint_vertex_colors","object":"c","color":[2,0,0]}),
            "color",
        ),
        (
            json!({"op":"paint_vertex_colors","object":"c","color":[1,0,0],"gradient":{"colors":[[0,0,0],[1,1,1]],"from":[0,0,0],"to":[1,0,0]}}),
            "gradient",
        ),
        (
            json!({"op":"paint_vertex_colors","object":"c","gradient":{"colors":[[0,0,0]],"from":[0,0,0],"to":[1,0,0]}}),
            "gradient.colors",
        ),
        (
            json!({"op":"paint_vertex_colors","object":"c","gradient":{"colors":[[0,0,0],[1,1,1]],"from":[0,0,0]}}),
            "gradient.to",
        ),
        (
            json!({"op":"paint_vertex_colors","object":"c","gradient":{"colors":[[0,0,0],[1,1,1]],"from":[0,0,0],"to":[0,0,0]}}),
            "gradient.to",
        ),
        (
            json!({"op":"paint_vertex_colors","object":"c","gradient":{"kind":"radial","colors":[[0,0,0],[1,1,1]],"center":[0,0,0],"radius":0}}),
            "gradient.radius",
        ),
        (
            json!({"op":"paint_vertex_colors","object":"c","gradient":{"colors":[[0,0,0],[1,1,1]],"from":[0,0,0],"to":[2e9,0,0]}}),
            "gradient.to",
        ),
        (
            json!({"op":"paint_vertex_colors","object":"c","color":[1,0,0],"faces":[0],"vertices":[0]}),
            "faces",
        ),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["field"], field, "{cmd}: {e}");
    }
    let e = err(
        &mut s,
        json!({"op":"paint_vertex_colors","object":"c","color":[1,0,0],"faces":[99]}),
    );
    assert_eq!(e["code"], "face_not_found");
}
