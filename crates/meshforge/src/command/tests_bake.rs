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

fn decode_png(s: &Session, name: &str) -> (u32, u32, usize, Vec<f32>) {
    let (w, h, c, _, v) = crate::bake::png::decode_png_for_tests(&image_bytes(s, name));
    (w, h, c, v)
}

#[test]
fn bake_normal_tilted_source_reads_the_same_in_tangent_and_object_space() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"low","nx":4,"ny":4,"size_x":2,"size_y":2}));
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"high","nx":16,"ny":16,"size_x":4,"size_y":4}));
    ok(&mut s, json!({"op":"transform","object":"high","rotate_deg":[10,0,0]}));
    let r = ok(&mut s, json!({"op":"bake_normal","object":"low","source":["high"],"size":32,"extrusion":1,
        "height_image":"low_h","bit_depth":16,"margin":0}));
    assert_eq!(r["bake"]["map"], "normal");
    assert_eq!(r["bake"]["misses"], 0, "{r}");
    assert_eq!(r["bake"]["baked_texels"], 32 * 32);
    assert_eq!(r["bake"]["height_image"], "low_h");
    ok(&mut s, json!({"op":"bake_normal","object":"low","source":["high"],"size":32,"extrusion":1,
        "space":"object","image":"low_obj","bit_depth":16,"margin":0}));
    let (w, h, c, t) = decode_png(&s, "low_normal");
    assert_eq!((w, h, c), (32, 32, 3));
    let (_, _, _, o) = decode_png(&s, "low_obj");
    let (sn, cs) = (10f32.to_radians().sin(), 10f32.to_radians().cos());
    for i in 0..(32 * 32) {
        let tn = [0, 1, 2].map(|k| t[i * 3 + k] * 2.0 - 1.0);
        let on = [0, 1, 2].map(|k| o[i * 3 + k] * 2.0 - 1.0);
        for k in 0..3 {
            assert!((tn[k] - on[k]).abs() < 2e-3, "texel {i}: tangent {tn:?} vs object {on:?}");
        }
        assert!(tn[0].abs() < 2e-3 && (tn[1].abs() - sn).abs() < 2e-3 && (tn[2] - cs).abs() < 2e-3, "{tn:?}");
    }
    // Heights: the tilted plane is above the low one on one side, below on the other.
    let (_, _, hc, hv) = decode_png(&s, "low_h");
    assert_eq!(hc, 1);
    let (lo, hi) = hv.iter().fold((1.0f32, 0.0f32), |(a, b), &v| (a.min(v), b.max(v)));
    assert!(lo < 0.1 && hi > 0.9, "{lo} {hi}");
}

#[test]
fn bake_normal_rejects_bad_arguments() {
    let mut s = scene();
    for (cmd, field) in [
        (json!({"op":"bake_normal","object":"floor","source":[]}), "source"),
        (json!({"op":"bake_normal","object":"floor","source":["floor"],"size":8}), "source"),
        (json!({"op":"bake_normal","object":"floor","source":["box"],"size":8,"extrusion":-1}), "extrusion"),
        (json!({"op":"bake_normal","object":"floor","source":["box"],"size":8,"max_distance":-1}), "max_distance"),
        (json!({"op":"bake_normal","object":"floor","source":["box"],"size":8,"samples":0}), "samples"),
        (json!({"op":"bake_normal","object":"floor","source":["box"],"size":8,"samples":300}), "samples"),
        (json!({"op":"bake_normal","object":"floor","source":["box"],"size":8,"height_image":"floor_normal"}), "height_image"),
        (json!({"op":"bake_normal","object":"floor","source":["box"],"size":8,"height_image":"h","height_range":0}), "height_range"),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["field"], field, "{cmd}: {e}");
    }
    let e = err(&mut s, json!({"op":"bake_normal","object":"floor","source":["nope"],"size":8}));
    assert_eq!(e["code"], "unknown_object", "{e}");
    assert!(s.images.is_empty());
}

#[test]
fn bake_curvature_and_thickness_of_a_sphere() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":1,"segments":64,"rings":32}));
    let r = ok(&mut s, json!({"op":"bake_curvature","object":"ball","size":64,"scale":0.25,"bit_depth":16,"margin":0}));
    assert_eq!(r["bake"]["map"], "curvature");
    assert_eq!(r["bake"]["scale"], 0.25);
    let (_, _, c, v) = decode_png(&s, "ball_curvature");
    assert_eq!(c, 1);
    // H = 1 on a unit sphere: 0.5 + 1 * 0.25 = 0.75 at baked texels.
    let baked: Vec<f32> = v.into_iter().filter(|&x| x > 0.0).collect();
    let mut sorted = baked.clone();
    sorted.sort_by(f32::total_cmp);
    let med = sorted[sorted.len() / 2];
    assert!((med - 0.75).abs() < 0.02, "median {med}");
    let r = ok(&mut s, json!({"op":"bake_curvature","object":"ball","image":"cav","size":32,"mode":"cavity"}));
    assert!(r["bake"]["scale"].as_f64().unwrap() > 0.0);
    // A unit sphere's thickness through its centre is 2: with distance 4 the mean is ~0.33..0.5.
    let r = ok(&mut s, json!({"op":"bake_thickness","object":"ball","size":32,"samples":32,"distance":4}));
    let m = r["bake"]["mean"].as_f64().unwrap();
    assert!((0.25..0.55).contains(&m), "mean thickness {m}");
    for (cmd, field) in [
        (json!({"op":"bake_curvature","object":"ball","size":8,"scale":-1}), "scale"),
        (json!({"op":"bake_thickness","object":"ball","size":8,"distance":0}), "distance"),
        (json!({"op":"bake_thickness","object":"ball","size":8,"samples":0}), "samples"),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["field"], field, "{cmd}: {e}");
    }
    // Curvature takes no samples.
    let e = err(&mut s, json!({"op":"bake_curvature","object":"ball","size":8,"samples":4}));
    assert_eq!(e["code"], "parse", "{e}");
}

#[test]
fn bakes_refuse_memory_and_png_size_before_baking() {
    let mut s = scene();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"hi","size":1.2}));
    // 16384² normal map: about 16 GB of working memory.
    let e = err(&mut s, json!({"op":"bake_normal","object":"box","source":["hi"],"size":16384}));
    assert_eq!(e["field"], "size", "{e}");
    assert!(e["message"].as_str().unwrap().contains("memory"), "{e}");
    // 8192 x 8256 AO at 16 bits: 129 MB of pixels, more than twice the 64 MB limit.
    let e = err(&mut s, json!({"op":"bake_ao","object":"box","width":8192,"height":8256,"samples":1,"bit_depth":16}));
    assert_eq!(e["field"], "size", "{e}");
    assert!(e["message"].as_str().unwrap().contains("PNG"), "{e}");
    // 5700² normal at 16 bits per channel: memory fits (~2.0 GB), 186 MB of pixels does not.
    let e = err(&mut s, json!({"op":"bake_normal","object":"box","source":["hi"],"size":5700,"bit_depth":16}));
    assert_eq!(e["field"], "size", "{e}");
    assert!(e["message"].as_str().unwrap().contains("PNG"), "{e}");
    assert!(s.images.is_empty());
}

#[test]
fn png_pre_check_lets_8k_maps_through() {
    // With the png feature, up to twice the image limit in pixels passes the
    // pre-check; without it (stored blocks, no compression) only 1x. The
    // encoded PNG's real size is checked when it is stored.
    use super::bake_cmd::{check_png_size, PNG_PRECHECK_FACTOR};
    assert!(check_png_size("size", 8192, 8192, 1, 8).is_ok()); // 64 MB of pixels
    assert!(check_png_size("size", 8192, 8200, 1, 8).is_ok() == (PNG_PRECHECK_FACTOR == 2)); // just over 64 MB
    assert!(check_png_size("size", 4096, 4096, 3, 16).is_ok() == (PNG_PRECHECK_FACTOR == 2)); // 96 MB
    assert!(check_png_size("size", 8192, 4096, 1, 16).is_ok()); // 64 MB
    assert!(check_png_size("size", 8192, 8192, 1, 16).is_ok() == (PNG_PRECHECK_FACTOR == 2)); // exactly 128 MB
    assert!(check_png_size("size", 8192, 8256, 1, 16).is_err()); // 129 MB
    assert!(check_png_size("size", 8192, 8192, 3, 8).is_err()); // 192 MB
    #[cfg(feature = "png")]
    assert_eq!(PNG_PRECHECK_FACTOR, 2);
    #[cfg(not(feature = "png"))]
    assert_eq!(PNG_PRECHECK_FACTOR, 1);
}

#[test]
fn storing_a_png_over_the_image_limit_is_refused() {
    // The store-time check on the encoded size: a 65 MB PNG is refused and
    // nothing is stored; 64 MB exactly is accepted.
    use super::texture_cmd::MAX_IMAGE_BYTES;
    let mut s = Session::new();
    let e = s.store_generated_image("big", vec![0u8; 65 << 20], 8192, 8192).unwrap_err();
    let v = serde_json::to_value(&e).unwrap();
    assert_eq!(v["field"], "size", "{v}");
    assert!(e.to_string().contains("65 MB"), "{e}");
    assert!(s.images.is_empty());
    s.store_generated_image("ok", vec![0u8; MAX_IMAGE_BYTES], 8192, 8192).unwrap();
    assert_eq!(s.images.len(), 1);
}

#[test]
fn normal_and_height_maps_are_stored_together_or_not_at_all() {
    // Fill the session to one image short of the count limit: the normal map
    // would fit, the height map would not, so neither is stored.
    use super::texture_cmd::MAX_IMAGES;
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"low","nx":4,"ny":4,"size_x":2,"size_y":2}));
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"high","nx":16,"ny":16,"size_x":4,"size_y":4}));
    for i in 0..MAX_IMAGES - 1 {
        s.store_generated_image(&format!("fill{i}"), vec![0u8; 8], 1, 1).unwrap();
    }
    let e = err(&mut s, json!({"op":"bake_normal","object":"low","source":["high"],"size":8,"extrusion":1,
        "image":"low_n","height_image":"low_h"}));
    assert_eq!(e["field"], "image", "{e}");
    assert_eq!(s.images.len(), MAX_IMAGES - 1);
    assert!(s.image_index("low_n").is_none() && s.image_index("low_h").is_none());
    // Replacing a loaded image keeps the count, so the pair fits once one name is reused.
    let r = ok(&mut s, json!({"op":"bake_normal","object":"low","source":["high"],"size":8,"extrusion":1,
        "image":"fill0","height_image":"low_h"}));
    assert_eq!(r["bake"]["height_image"], "low_h");
    assert_eq!(s.images.len(), MAX_IMAGES);
}

#[cfg(feature = "rayon")]
#[test]
fn bakes_are_identical_on_1_and_8_threads() {
    use crate::bake::*;
    let mesh = Mesh::torus(1.0, 0.35, 48, 24);
    let s = BakeSurface::from_mesh(&mesh, crate::attr::UV0, None).unwrap();
    let high = BakeSurface { uvs: Vec::new(), ..s.clone() };
    let run = || {
        let ao = bake_ao(&s, &[], &AoOptions { width: 96, height: 96, samples: 16, distance: 0.5, ..Default::default() }).unwrap();
        let nb = bake_normal(&s, &[&high], &NormalOptions { width: 96, height: 96, extrusion: 0.05, samples: 4, ..Default::default() }).unwrap();
        let th = bake_thickness(&s, &ThicknessOptions { width: 96, height: 96, samples: 8, distance: 1.0, ..Default::default() }).unwrap();
        let ao_dn = bake_ao(&s, &[], &AoOptions { width: 96, height: 96, samples: 4, distance: 0.5, denoise: 3, ..Default::default() }).unwrap();
        let nt = s.tris.len();
        let lm_obj = LightmapObject { surface: &s, albedo: vec![[0.8; 3]; nt], emission: vec![[0.0; 3]; nt], bake: true, width: 64, height: 64 };
        let lights = [Light::Sun { direction: [0.3, 0.4, -1.0], irradiance: [2.0; 3] }, Light::Point { position: [0.0, 0.0, 0.8], intensity: [5.0; 3] }];
        let lm = |denoise| bake_lightmaps(std::slice::from_ref(&lm_obj), &lights, &LightmapBakeOptions { samples: 4, bounces: 2, denoise, ..Default::default() }).unwrap();
        (ao, nb, th, ao_dn, lm(0), lm(3))
    };
    let pool = |n| rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap();
    let one = pool(1).install(run);
    let many = pool(8).install(run);
    assert_eq!(one, many);
}

#[cfg(feature = "uv")]
#[test]
fn bake_lightmap_sun_on_floor_matches_cos_over_pi_and_box_shadows() {
    let mut s = scene();
    ok(&mut s, json!({"op":"uv_lightmap","object":"floor","resolution":64}));
    // No material: albedo 0.8. A slanted sun (45° down along +x) of
    // strength 2: open floor reads 2 cos45° / π; the box's shadow beside it
    // gets only light bounced off the box.
    let r = ok(&mut s, json!({"op":"bake_lightmap","objects":["floor"],"lights":[{"type":"sun","direction":[1,0,-1],"strength":2}],
        "size":64,"samples":4,"bounces":1,"margin":0,"exposure":0.25}));
    assert_eq!(r["lightmap"]["objects"], json!(["floor"]));
    assert_eq!(r["lightmap"]["scene_triangles"], 140, "{r}");
    assert_eq!(r["lightmap"]["images"], json!(["floor_lightmap"]));
    let mx = r["lightmap"]["max_value"].as_f64().unwrap();
    let open = 2.0 * std::f64::consts::FRAC_1_SQRT_2 / std::f64::consts::PI;
    // Bounce light off the box can only add.
    assert!(mx >= open - 1e-3 && mx < open * 1.5, "max {mx}");
    let (_, _, c, v) = decode_png(&s, "floor_lightmap");
    assert_eq!(c, 3);
    let lit = |v: &[f32]| v.chunks(3).filter(|p| p[0] > 0.0).count();
    let slanted = lit(&v);
    // Every lit texel reads the open-floor value or more (bounce adds).
    let mn = v.chunks(3).map(|p| p[0]).filter(|&x| x > 0.0).fold(1.0f32, f32::min);
    assert!((mn as f64 - 0.25 * open).abs() < 2e-3, "min lit {mn}");
    // With a straight-down sun only the box's footprint is dark; slanted, its
    // shadow beside it is dark too (one bounce from it sees only the box's
    // shaded side), so fewer texels are lit.
    ok(&mut s, json!({"op":"bake_lightmap","objects":["floor"],"lights":[{"type":"sun","direction":[0,0,-1],"strength":2}],
        "size":64,"samples":4,"bounces":1,"margin":0,"exposure":0.25}));
    let (_, _, _, v2) = decode_png(&s, "floor_lightmap");
    assert!(slanted + 50 < lit(&v2), "slanted {slanted} vs straight {}", lit(&v2));
    for (cmd, field) in [
        (json!({"op":"bake_lightmap","objects":["box"],"size":8}), "uv"),
        (json!({"op":"bake_lightmap","objects":["floor"],"size":8,"lights":[{"type":"sun","direction":[0,0,0]}]}), "lights[0]"),
        (json!({"op":"bake_lightmap","objects":["floor"],"size":8,"lights":[{"type":"point","position":[0,0,1],"power":-1}]}), "lights[0]"),
        (json!({"op":"bake_lightmap","objects":["floor"],"size":8,"bounces":17}), "bounces"),
        (json!({"op":"bake_lightmap","objects":["floor"],"size":8,"exposure":0}), "exposure"),
        (json!({"op":"bake_lightmap","objects":[],"size":8}), "objects"),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["field"], field, "{cmd}: {e}");
    }
}


#[test]
fn bake_lightmap_checks_before_building_and_caps_lights() {
    let mut s = scene();
    // The box has no uv1, but the PNG size check comes first: 8192² at
    // 16 bits per channel could reach ~400 MB.
    let e = err(&mut s, json!({"op":"bake_lightmap","objects":["box"],"size":8192}));
    assert_eq!(e["field"], "size", "{e}");
    let sun = json!({"type":"sun","direction":[0,0,-1]});
    let e = err(&mut s, json!({"op":"bake_lightmap","objects":["floor"],"size":8,"lights":vec![sun.clone(); 65]}));
    assert_eq!(e["field"], "lights", "{e}");
    // The ray estimate counts lights: 4096² x 64 x 4 x 1 fits, x 65 does not.
    let e = err(&mut s, json!({"op":"bake_lightmap","objects":["floor"],"size":4096,"bit_depth":8,"samples":64,"bounces":3,"lights":vec![sun; 64]}));
    assert_eq!(e["field"], "samples", "{e}");
    assert!(e["message"].as_str().unwrap().contains("lights"), "{e}");
    assert!(s.images.is_empty());
}

#[cfg(feature = "uv")]
#[test]
fn bake_lightmap_warns_on_an_empty_target() {
    let mut s = scene();
    ok(&mut s, json!({"op":"uv_lightmap","object":"floor","resolution":16}));
    ok(&mut s, json!({"op":"uv_lightmap","object":"box","resolution":16}));
    ok(&mut s, json!({"op":"delete_faces","object":"box","faces":[0,1,2,3,4,5]}));
    let r = ok(&mut s, json!({"op":"bake_lightmap","size":8,"samples":1,"bounces":0}));
    assert_eq!(r["lightmap"]["objects"], json!(["floor"]), "{r}");
    let w = r["warnings"].to_string();
    assert!(w.contains("'box' has no triangles"), "{r}");
}

#[cfg(feature = "uv")]
#[test]
fn bake_lightmap_stores_all_or_nothing() {
    use super::texture_cmd::{SessionImage, MAX_TOTAL_IMAGE_BYTES};
    let prep = || {
        let mut s = scene();
        ok(&mut s, json!({"op":"uv_lightmap","object":"floor","resolution":16}));
        ok(&mut s, json!({"op":"uv_lightmap","object":"box","resolution":16}));
        s
    };
    let cmd = json!({"op":"bake_lightmap","lights":[{"type":"sun","direction":[1,0,-1],"strength":2}],"size":16,"samples":2,"bounces":1});
    let mut s = prep();
    ok(&mut s, cmd.clone());
    let (pf, pb) = (image_bytes(&s, "floor_lightmap").len(), image_bytes(&s, "box_lightmap").len());
    // Fill the session so the floor's PNG fits and the box's does not.
    let mut s = prep();
    let fake = |name: String, data: std::sync::Arc<[u8]>| SessionImage {
        name: name.clone(),
        image: gltf::Image { name, mime_type: "image/png".into(), data: Some(data), uri: None },
        width: 1,
        height: 1,
    };
    let chunk: std::sync::Arc<[u8]> = vec![0u8; 2 << 20].into();
    let mut used = 0;
    for k in 0..200 {
        s.images.push(fake(format!("fill{k}"), chunk.clone()));
        used += chunk.len();
    }
    let rest = MAX_TOTAL_IMAGE_BYTES - used - (pf + pb - 1);
    s.images.push(fake("rest".into(), vec![0u8; rest].into()));
    let e = err(&mut s, cmd);
    assert_eq!(e["field"], "objects", "{e}");
    assert_eq!(s.images.len(), 201, "nothing stored after a refusal");
    assert!(s.image_index("floor_lightmap").is_none());
}
