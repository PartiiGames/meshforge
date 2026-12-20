//! Shape keys, keyframes and actions through the command API, and their
//! glTF round trip. Synthetic shapes only (spheres, grids, a capped
//! cylinder leg).

use super::*;
use crate::io::base64;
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

fn shown(s: &Session, name: &str) -> Vec<Point3> {
    s.display_mesh(name).unwrap().positions().to_vec()
}

fn cage(s: &Session, name: &str) -> Vec<Point3> {
    s.object(name).unwrap().mesh.positions().to_vec()
}

fn max_delta(a: &[Point3], b: &[Point3]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(p, q)| (0..3).map(|k| (p[k] - q[k]).abs()).fold(0.0, f32::max))
        .fold(0.0, f32::max)
}

/// A sphere `a` and a copy `b` moved up by 1 (same vertices).
fn sphere_pair() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a","segments":12,"rings":6}),
    );
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"b"}));
    ok(
        &mut s,
        json!({"op":"transform","object":"b","translate":[0,1,0]}),
    );
    s
}

#[test]
fn add_from_object_blends_and_undoes() {
    let mut s = sphere_pair();
    let basis = shown(&s, "a");
    let r = ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":0.5}),
    );
    let k = &r["shape_keys"]["keys"][0];
    assert_eq!(k["name"], "up");
    assert_eq!(k["value"], 0.5);
    assert_eq!(k["slider"], json!([0.0, 1.0]));
    assert!((k["max_offset"].as_f64().unwrap() - 1.0).abs() < 1e-5, "{r}");
    assert_eq!(k["moved_vertices"], s.object("a").unwrap().mesh.num_vertices());
    // The preview shows the blend; the cage stays the basis.
    let p = shown(&s, "a");
    for (x, y) in p.iter().zip(&basis) {
        assert!((x[1] - y[1] - 0.5).abs() < 1e-5);
    }
    assert_eq!(max_delta(&cage(&s, "a"), &basis), 0.0);
    // query reports the keys.
    let q = ok(&mut s, json!({"op":"query","object":"a"}));
    assert_eq!(q["query"]["shape_keys"]["keys"][0]["name"], "up", "{q}");
    // undo / redo.
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.object("a").unwrap().shape_keys().is_empty());
    assert!(crate::shape_keys::offsets(&s.object("a").unwrap().mesh, "up").is_none());
    assert_eq!(max_delta(&shown(&s, "a"), &basis), 0.0);
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(s.object("a").unwrap().shape_keys().len(), 1);
    assert!(max_delta(&shown(&s, "a"), &p) < 1e-6);
}

#[test]
fn set_value_mute_relative_and_rename() {
    let mut s = sphere_pair();
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":1}),
    );
    // A key equal to up, relative to up: contributes nothing.
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"same","from_object":"b","value":1,"relative_to":"up"}),
    );
    let basis = cage(&s, "a");
    let p = shown(&s, "a");
    assert!((p[0][1] - basis[0][1] - 1.0).abs() < 1e-5);
    // Clamped to the slider, with a warning.
    let r = ok(
        &mut s,
        json!({"op":"shape_key_set","object":"a","name":"up","value":3}),
    );
    assert_eq!(r["shape_keys"]["keys"][0]["value"], 1.0);
    assert!(!r["warnings"].as_array().unwrap().is_empty(), "{r}");
    ok(
        &mut s,
        json!({"op":"shape_key_set","object":"a","name":"up","slider_max":2,"value":2}),
    );
    let p = shown(&s, "a");
    assert!((p[0][1] - basis[0][1] - 2.0).abs() < 1e-5);
    ok(
        &mut s,
        json!({"op":"shape_key_set","object":"a","name":"up","mute":true}),
    );
    assert!(max_delta(&shown(&s, "a"), &basis) < 1e-6);
    // Rename keeps the relative link.
    let r = ok(
        &mut s,
        json!({"op":"shape_key_set","object":"a","name":"up","rename":"lift","mute":false}),
    );
    assert_eq!(r["shape_keys"]["keys"][0]["name"], "lift");
    assert_eq!(r["shape_keys"]["keys"][1]["relative_to"], "lift");
    // A cycle is refused.
    let e = err(
        &mut s,
        json!({"op":"shape_key_set","object":"a","name":"lift","relative_to":"same"}),
    );
    assert_eq!(e["field"], "relative_to");
    // "" puts it back on the basis.
    let r = ok(
        &mut s,
        json!({"op":"shape_key_set","object":"a","name":"same","relative_to":""}),
    );
    assert!(r["shape_keys"]["keys"][1].get("relative_to").is_none(), "{r}");
    // Undo walks back through the settings.
    ok(&mut s, json!({"op":"undo","steps":2}));
    assert_eq!(s.object("a").unwrap().shape_keys()[0].name, "up");
    assert!(s.object("a").unwrap().shape_keys()[0].mute);
}

#[test]
fn apply_named_and_all() {
    let mut s = sphere_pair();
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":0.25}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"zero"}),
    );
    let basis = cage(&s, "a");
    // Apply up: the basis moves by the full key (value 1), the key goes.
    let r = ok(
        &mut s,
        json!({"op":"shape_key_apply","object":"a","name":"up"}),
    );
    assert_eq!(r["shape_keys"]["keys"].as_array().unwrap().len(), 1);
    let now = cage(&s, "a");
    for (x, y) in now.iter().zip(&basis) {
        assert!((x[1] - y[1] - 1.0).abs() < 1e-5);
    }
    ok(&mut s, json!({"op":"undo"}));
    // Apply all: the current blend (0.25) becomes the basis.
    let blend = shown(&s, "a");
    let r = ok(&mut s, json!({"op":"shape_key_apply","object":"a"}));
    assert!(r["shape_keys"]["keys"].as_array().unwrap().is_empty());
    assert!(max_delta(&cage(&s, "a"), &blend) < 1e-6);
    assert!(s.object("a").unwrap().shape_keys().is_empty());
    let e = err(
        &mut s,
        json!({"op":"shape_key_apply","object":"a"}),
    );
    assert_eq!(e["field"], "object");
}

#[test]
fn remove_named_all_and_errors() {
    let mut s = sphere_pair();
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":1}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"rel","relative_to":"up"}),
    );
    let basis = cage(&s, "a");
    let e = err(&mut s, json!({"op":"shape_key_remove","object":"a"}));
    assert_eq!(e["field"], "name");
    let e = err(
        &mut s,
        json!({"op":"shape_key_remove","object":"a","name":"up","all":true}),
    );
    assert_eq!(e["field"], "all");
    let e = err(
        &mut s,
        json!({"op":"shape_key_remove","object":"a","name":"nope"}),
    );
    assert_eq!(e["field"], "name");
    let r = ok(
        &mut s,
        json!({"op":"shape_key_remove","object":"a","name":"up"}),
    );
    // rel now relative to the basis.
    assert!(r["shape_keys"]["keys"][0].get("relative_to").is_none(), "{r}");
    ok(
        &mut s,
        json!({"op":"shape_key_remove","object":"a","all":true}),
    );
    assert!(s.object("a").unwrap().shape_keys().is_empty());
    assert_eq!(max_delta(&cage(&s, "a"), &basis), 0.0);
    assert_eq!(max_delta(&shown(&s, "a"), &basis), 0.0);
}

#[test]
fn add_errors_name_fields() {
    let mut s = sphere_pair();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    let e = err(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"k","from_object":"c"}),
    );
    assert_eq!(e["field"], "from_object");
    let e = err(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"","from":"basis"}),
    );
    assert_eq!(e["field"], "name");
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"k"}));
    let e = err(&mut s, json!({"op":"shape_key_add","object":"a","name":"k"}));
    assert_eq!(e["field"], "name");
    let e = err(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"j","relative_to":"zz"}),
    );
    assert_eq!(e["field"], "relative_to");
    let e = err(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"j","slider_min":2,"slider_max":1}),
    );
    assert_eq!(e["field"], "slider_min");
    let e = err(
        &mut s,
        json!({"op":"shape_key_set","object":"zz","name":"k","value":1}),
    );
    assert_eq!(e["code"], "unknown_object");
}

#[test]
fn mix_copies_the_current_blend() {
    let mut s = sphere_pair();
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":0.5}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"mix","from":"mix","value":1}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_set","object":"a","name":"up","value":0}),
    );
    let basis = cage(&s, "a");
    let p = shown(&s, "a");
    for (x, y) in p.iter().zip(&basis) {
        assert!((x[1] - y[1] - 0.5).abs() < 1e-5);
    }
}

/// Grid (an open border) in XY: the vertices right of x = 0 lifted along
/// +Z make the key "right"; its mirror lifts the left ones.
#[test]
fn mirror_left_right_on_an_open_grid() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":4,"ny":2,"size_x":2,"size_y":1}),
    );
    ok(&mut s, json!({"op":"duplicate","object":"g","name":"g2"}));
    let pos = cage(&s, "g2");
    let right: Vec<u32> = (0..pos.len() as u32)
        .filter(|&i| pos[i as usize][0] > 0.01)
        .collect();
    ok(
        &mut s,
        json!({"op":"transform","object":"g2","vertices":right,"translate":[0,0,0.3]}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"g","name":"right","from_object":"g2"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"shape_key_mirror","object":"g","name":"right","new_name":"left"}),
    );
    let sk = &r["shape_keys"];
    assert_eq!(sk["mirrored"], pos.len());
    assert_eq!(sk["unmatched"], 0);
    assert_eq!(sk["keys"][1]["name"], "left");
    assert_eq!(sk["keys"][1]["value"], 0.0);
    let m = &s.object("g").unwrap().mesh;
    let off = crate::shape_keys::offsets(m, "left").unwrap();
    for (p, d) in m.positions().iter().zip(off) {
        let want = if p[0] < -0.01 { 0.3 } else { 0.0 };
        assert!((d[2] - want).abs() < 1e-6, "{p:?} {d:?}");
        assert_eq!(d[0], 0.0);
    }
    // In place, then twice: back to the start.
    ok(
        &mut s,
        json!({"op":"shape_key_mirror","object":"g","name":"right"}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_mirror","object":"g","name":"right"}),
    );
    let m = &s.object("g").unwrap().mesh;
    let a = crate::shape_keys::offsets(m, "right").unwrap().to_vec();
    for (p, d) in m.positions().iter().zip(&a) {
        let want = if p[0] > 0.01 { 0.3 } else { 0.0 };
        assert!((d[2] - want).abs() < 1e-6);
    }
    let e = err(
        &mut s,
        json!({"op":"shape_key_mirror","object":"g","name":"right","tolerance":0}),
    );
    assert_eq!(e["field"], "tolerance");
}

/// Unmatched vertices (an asymmetric mesh) keep their offsets and warn.
#[test]
fn mirror_warns_on_asymmetric_mesh() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","center":[0.3,0,0]}),
    );
    ok(&mut s, json!({"op":"shape_key_add","object":"c","name":"k"}));
    let r = ok(
        &mut s,
        json!({"op":"shape_key_mirror","object":"c","name":"k"}),
    );
    assert_eq!(r["shape_keys"]["unmatched"], 8);
    assert!(!r["warnings"].as_array().unwrap().is_empty());
}

/// A capped cylinder (n-gon caps) keeps its keys through an edit that adds
/// vertices: new vertices take zero offsets.
#[test]
fn keys_follow_edits_on_ngons() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"c","segments":8}),
    );
    ok(&mut s, json!({"op":"duplicate","object":"c","name":"d"}));
    ok(
        &mut s,
        json!({"op":"transform","object":"d","scale":[2,1,2]}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"c","name":"wide","from_object":"d","value":1}),
    );
    let before = s.object("c").unwrap().mesh.num_vertices();
    ok(&mut s, json!({"op":"subdivide","object":"c"}));
    let m = &s.object("c").unwrap().mesh;
    assert!(m.num_vertices() > before);
    let off = crate::shape_keys::offsets(m, "wide").unwrap();
    assert_eq!(off.len(), m.vertex_slots());
    assert!(shown(&s, "c").iter().all(|p| p.iter().all(|x| x.is_finite())));
}

#[test]
fn keyframe_shape_keys_and_transform_then_sample() {
    let mut s = sphere_pair();
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b"}),
    );
    let basis = cage(&s, "a");
    let r = ok(
        &mut s,
        json!({"op":"keyframe","action":"bob","object":"a","frame":0,"shape_keys":{"up":0},"transform":{"translation":[0,0,0]}}),
    );
    assert_eq!(r["action"]["name"], "bob");
    assert_eq!(r["action"]["fps"], 24.0);
    ok(
        &mut s,
        json!({"op":"keyframe","action":"bob","object":"a","frame":24,"shape_keys":{"up":1},"transform":{"translation":[2,0,0]}}),
    );
    ok(
        &mut s,
        json!({"op":"keyframe","action":"bob","object":"a","time":0,"interpolation":"step","transform":{"euler":[0,0,0]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"keyframe","action":"bob","object":"a","time":2,"transform":{"euler":[0,90,0]}}),
    );
    assert_eq!(r["action"]["duration"], 2.0);
    assert_eq!(r["action"]["channels"], 3);
    // Half way: weight 0.5, moved 1 along x.
    let r = ok(
        &mut s,
        json!({"op":"sample_action","action":"bob","frame":12}),
    );
    assert_eq!(r["action"]["posed"], json!(["a"]));
    assert_eq!(s.object("a").unwrap().shape_keys()[0].value, 0.5);
    let p = shown(&s, "a");
    for (x, y) in p.iter().zip(&basis) {
        assert!((x[0] - y[0] - 1.0).abs() < 1e-5, "{x:?} {y:?}");
        assert!((x[1] - y[1] - 0.5).abs() < 1e-5);
    }
    // Step rotation: still the first key until t = 2.
    ok(
        &mut s,
        json!({"op":"sample_action","action":"bob","time":1.9}),
    );
    // One undo step per sample.
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.object("a").unwrap().shape_keys()[0].value, 0.5);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.object("a").unwrap().shape_keys()[0].value, 0.0);
    // Remove a key; delete the action; undo brings it back.
    let r = ok(
        &mut s,
        json!({"op":"keyframe","action":"bob","object":"a","time":2,"remove":true,"transform":{}}),
    );
    assert_eq!(r["action"]["duration"], 1.0);
    let r = ok(&mut s, json!({"op":"delete_action","action":"bob"}));
    assert_eq!(r["action"]["actions"], json!([]));
    ok(&mut s, json!({"op":"undo"}));
    let q = ok(&mut s, json!({"op":"query"}));
    assert_eq!(q["query"]["actions"], json!(["bob"]), "{q}");
}

#[test]
fn keyframe_errors_name_fields() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"up"}));
    let e = err(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":0}),
    );
    assert_eq!(e["field"], "joints");
    let e = err(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":0,"frame":1,"shape_keys":{"up":1}}),
    );
    assert_eq!(e["field"], "frame");
    let e = err(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":-1,"shape_keys":{"up":1}}),
    );
    assert_eq!(e["field"], "time");
    let e = err(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":0,"shape_keys":{"nope":1}}),
    );
    assert_eq!(e["field"], "shape_keys");
    let e = err(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":0,"joints":{"j":{"euler":[0,0,1]}}}),
    );
    assert_eq!(e["field"], "joints");
    let e = err(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":0,"transform":{"rotation":[0,0,1]}}),
    );
    assert_eq!(e["field"], "transform.rotation");
    let e = err(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":0,"transform":{"rotation":[0,0,0,1],"euler":[0,0,0]}}),
    );
    assert!(e["field"].as_str().unwrap().starts_with("transform"), "{e}");
    ok(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":0,"shape_keys":{"up":1}}),
    );
    let e = err(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":0,"fps":30,"shape_keys":{"up":1}}),
    );
    assert_eq!(e["field"], "fps");
    let e = err(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":1,"interpolation":"cubic","shape_keys":{"up":1}}),
    );
    assert_eq!(e["field"], "interpolation");
    let e = err(&mut s, json!({"op":"sample_action","action":"nope"}));
    assert_eq!(e["field"], "action");
    let e = err(&mut s, json!({"op":"delete_action","action":"nope"}));
    assert_eq!(e["field"], "action");
}

/// Export writes keys as morph targets and actions as animations; import
/// reads both back.
#[test]
fn glb_round_trip_keys_and_actions() {
    let mut s = sphere_pair();
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":0.25}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"rel","from_object":"b","relative_to":"up","slider_min":-1}),
    );
    ok(
        &mut s,
        json!({"op":"keyframe","action":"bob","object":"a","time":0,"interpolation":"cubic","shape_keys":{"up":0},"transform":{"translation":[0,0,0]}}),
    );
    ok(
        &mut s,
        json!({"op":"keyframe","action":"bob","object":"a","time":1,"shape_keys":{"up":1},"transform":{"translation":[0,2,0]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"export_glb","objects":["a"],"normals":"smooth"}),
    );
    let glb = r["glb_base64"].as_str().unwrap().to_string();
    let mut t = Session::new();
    let r = ok(&mut t, json!({"op":"import_gltf","data":glb,"name":"a"}));
    assert_eq!(r["action"]["actions"], json!(["bob"]), "{r}");
    let dst = t.object("a").unwrap();
    assert_eq!(dst.shape_keys().len(), 2);
    assert_eq!(dst.shape_keys()[0].name, "up");
    assert_eq!(dst.shape_keys()[0].value, 0.25);
    assert_eq!(dst.shape_keys()[1].relative_to.as_deref(), Some("up"));
    assert_eq!(dst.shape_keys()[1].slider_min, -1.0);
    // Same blend at the same weights, matched by position.
    for w in [0.0f32, 0.5, 1.0] {
        for sess in [&mut s, &mut t] {
            ok(
                sess,
                json!({"op":"shape_key_set","object":"a","name":"up","value":w}),
            );
        }
        let (p, q) = (shown(&s, "a"), shown(&t, "a"));
        let worst = q
            .iter()
            .map(|x| {
                p.iter()
                    .map(|y| (0..3).map(|k| (x[k] - y[k]).abs()).fold(0.0, f32::max))
                    .fold(f32::MAX, f32::min)
            })
            .fold(0.0, f32::max);
        assert!(worst < 1e-5, "weight {w}: {worst}");
    }
    // The action samples the same on both sides.
    for time in [0.0f32, 0.3, 0.5, 1.0] {
        let a = ok(
            &mut s,
            json!({"op":"sample_action","action":"bob","time":time}),
        );
        let b = ok(
            &mut t,
            json!({"op":"sample_action","action":"bob","time":time}),
        );
        let (ka, kb) = (
            s.object("a").unwrap().shape_keys()[0].value,
            t.object("a").unwrap().shape_keys()[0].value,
        );
        assert!((ka - kb).abs() < 1e-5, "t {time}: {ka} {kb} ({a} {b})");
        let ya = a["pose"]["bbox"]["min"][1].as_f64().unwrap();
        let yb = b["pose"]["bbox"]["min"][1].as_f64().unwrap();
        assert!((ya - yb).abs() < 1e-4, "t {time}: {ya} {yb}");
    }
    // animations: false leaves them out (keys still written).
    let r = ok(
        &mut s,
        json!({"op":"export_glb","objects":["a"],"animations":false}),
    );
    let mut u = Session::new();
    let r2 = ok(
        &mut u,
        json!({"op":"import_gltf","data":r["glb_base64"],"name":"a"}),
    );
    assert!(r2.get("action").is_none() || r2["action"].is_null(), "{r2}");
    assert_eq!(u.object("a").unwrap().shape_keys().len(), 2);
}

/// Shape keys export through a mirror modifier: the key follows the
/// mirrored half too.
#[test]
fn export_evaluates_keys_through_modifiers() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":2,"ny":1,"size_x":1,"size_y":1,"center":[0.5,0,0]}),
    );
    ok(&mut s, json!({"op":"duplicate","object":"g","name":"h"}));
    ok(
        &mut s,
        json!({"op":"transform","object":"h","translate":[0,0,0.5]}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"g","name":"lift","from_object":"h"}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"g","modifiers":[{"type":"mirror","axis":"x"}]}),
    );
    let r = ok(&mut s, json!({"op":"export_glb","objects":["g"]}));
    let bytes = base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    let (scene, _, _) =
        crate::io::gltf::import_full(&bytes, &crate::io::gltf::ImportOptions::default(), None)
            .unwrap();
    let o = &scene.objects[0];
    assert_eq!(o.shape_keys.len(), 1);
    let off = crate::shape_keys::offsets(&o.mesh, "lift").unwrap();
    let live: Vec<_> = o.mesh.vertices().map(|v| off[v.index()]).collect();
    assert!(live.len() > 6);
    assert!(live.iter().all(|d| (d[2] - 0.5).abs() < 1e-5), "{live:?}");
}

#[test]
fn checkpoint_restores_actions() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"up"}));
    ok(&mut s, json!({"op":"checkpoint","name":"c"}));
    ok(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":0,"shape_keys":{"up":1}}),
    );
    ok(&mut s, json!({"op":"restore","name":"c"}));
    let q = ok(&mut s, json!({"op":"query"}));
    assert!(q["query"].get("actions").is_none_or(Value::is_null), "{q}");
    ok(&mut s, json!({"op":"undo"}));
    let q = ok(&mut s, json!({"op":"query"}));
    assert_eq!(q["query"]["actions"], json!(["x"]));
}

/// The same commands give the same bits (blend and sampling).
#[test]
fn deterministic_blend_and_sample() {
    let go = || {
        let mut s = sphere_pair();
        ok(
            &mut s,
            json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":0.3}),
        );
        ok(
            &mut s,
            json!({"op":"keyframe","action":"r","object":"a","time":0,"interpolation":"cubic","transform":{"euler":[0,0,0]},"shape_keys":{"up":0}}),
        );
        ok(
            &mut s,
            json!({"op":"keyframe","action":"r","object":"a","time":1,"transform":{"euler":[10,80,30]},"shape_keys":{"up":0.7}}),
        );
        ok(
            &mut s,
            json!({"op":"keyframe","action":"r","object":"a","time":2,"transform":{"euler":[0,170,0]},"shape_keys":{"up":0.2}}),
        );
        ok(
            &mut s,
            json!({"op":"sample_action","action":"r","time":1.37}),
        );
        shown(&s, "a")
            .iter()
            .flatten()
            .map(|x| x.to_bits())
            .collect::<Vec<u32>>()
    };
    assert_eq!(go(), go());
}

#[cfg(feature = "weights")]
mod rigged {
    use super::*;

    const LEG_OBJ: &str = include_str!("../../../../testdata/synth/arm.obj");

    fn leg() -> Session {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"import_obj","name":"leg","data":base64::encode(LEG_OBJ.as_bytes())}),
        );
        ok(
            &mut s,
            json!({"op":"auto_weights","objects":["leg"],"skeleton":"rig","joints":[
                {"name":"hip","head":[0,0,0]},
                {"name":"knee","parent":"hip","head":[0,1,0],"tail":[0,2,0]}
            ]}),
        );
        s
    }

    /// Sampling an action poses like `pose` with the same rotation.
    #[test]
    fn sampled_joint_matches_pose() {
        let mut s = leg();
        ok(
            &mut s,
            json!({"op":"keyframe","action":"kick","object":"leg","time":0,"joints":{"knee":{"euler":[0,0,0]}}}),
        );
        ok(
            &mut s,
            json!({"op":"keyframe","action":"kick","object":"leg","time":1,"joints":{"knee":{"euler":[60,0,0]}}}),
        );
        let r = ok(
            &mut s,
            json!({"op":"sample_action","action":"kick","time":1}),
        );
        assert_eq!(r["pose"]["keyed_joints"], json!(["knee"]), "{r}");
        let a = shown(&s, "leg");
        let mut t = leg();
        ok(
            &mut t,
            json!({"op":"pose","object":"leg","rotations":{"knee":[60,0,0]}}),
        );
        let b = shown(&t, "leg");
        assert!(max_delta(&a, &b) < 1e-4, "{}", max_delta(&a, &b));
        // Half way: slerp gives 30 degrees.
        ok(
            &mut s,
            json!({"op":"sample_action","action":"kick","time":0.5}),
        );
        ok(
            &mut t,
            json!({"op":"pose","object":"leg","rotations":{"knee":[30,0,0]}}),
        );
        assert!(max_delta(&shown(&s, "leg"), &shown(&t, "leg")) < 1e-4);
    }

    /// Joint channels survive export and import (skin, IBMs, animation).
    #[test]
    fn rigged_glb_round_trip() {
        let mut s = leg();
        ok(
            &mut s,
            json!({"op":"keyframe","action":"kick","object":"leg","time":0,"interpolation":"cubic","joints":{"knee":{"euler":[0,0,0]},"hip":{"translation":[0,0,0]}}}),
        );
        ok(
            &mut s,
            json!({"op":"keyframe","action":"kick","object":"leg","time":0.5,"joints":{"knee":{"euler":[45,0,10]},"hip":{"translation":[0,0.2,0]}}}),
        );
        ok(
            &mut s,
            json!({"op":"keyframe","action":"kick","object":"leg","time":1,"joints":{"knee":{"euler":[90,0,0]},"hip":{"translation":[0,0,0]}}}),
        );
        let r = ok(&mut s, json!({"op":"export_glb","objects":["leg"]}));
        let mut t = Session::new();
        ok(
            &mut t,
            json!({"op":"import_gltf","data":r["glb_base64"],"name":"leg"}),
        );
        for time in [0.0f32, 0.25, 0.5, 0.8, 1.0] {
            for sess in [&mut s, &mut t] {
                ok(
                    sess,
                    json!({"op":"sample_action","action":"kick","time":time}),
                );
            }
            let (p, q) = (shown(&s, "leg"), shown(&t, "leg"));
            let worst = q
                .iter()
                .map(|x| {
                    p.iter()
                        .map(|y| (0..3).map(|k| (x[k] - y[k]).abs()).fold(0.0, f32::max))
                        .fold(f32::MAX, f32::min)
                })
                .fold(0.0, f32::max);
            assert!(worst < 1e-3, "t {time}: {worst}");
        }
    }
}

/// The JSON chunk of a GLB.
fn glb_json(b64: &str) -> Value {
    let b = base64::decode(b64).unwrap();
    let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&b[20..20 + n]).unwrap()
}

/// The file has what the glTF spec asks for: targets with POSITION and
/// NORMAL accessors, target names, mesh weights, samplers whose output
/// count fits the interpolation (3x keys for CUBICSPLINE).
#[test]
fn glb_structure_of_targets_and_animations() {
    let mut s = sphere_pair();
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":0.5}),
    );
    ok(
        &mut s,
        json!({"op":"keyframe","action":"c","object":"a","time":0,"interpolation":"cubic","transform":{"translation":[0,0,0]}}),
    );
    ok(
        &mut s,
        json!({"op":"keyframe","action":"c","object":"a","time":1,"transform":{"translation":[1,0,0]}}),
    );
    ok(
        &mut s,
        json!({"op":"keyframe","action":"c","object":"a","time":0,"interpolation":"step","shape_keys":{"up":0}}),
    );
    ok(
        &mut s,
        json!({"op":"keyframe","action":"c","object":"a","time":0.5,"shape_keys":{"up":1}}),
    );
    let r = ok(&mut s, json!({"op":"export_glb","objects":["a"]}));
    let j = glb_json(r["glb_base64"].as_str().unwrap());
    let mesh = &j["meshes"][0];
    assert_eq!(mesh["weights"], json!([0.5]));
    assert_eq!(mesh["extras"]["targetNames"], json!(["up"]));
    for p in mesh["primitives"].as_array().unwrap() {
        let t = &p["targets"][0];
        assert!(t["POSITION"].is_u64() && t["NORMAL"].is_u64(), "{p}");
        let acc = &j["accessors"][t["POSITION"].as_u64().unwrap() as usize];
        assert!(acc["min"].is_array() && acc["max"].is_array());
    }
    let anim = &j["animations"][0];
    assert_eq!(anim["name"], "c");
    let mut paths = Vec::new();
    for c in anim["channels"].as_array().unwrap() {
        let smp = &anim["samplers"][c["sampler"].as_u64().unwrap() as usize];
        let n_in = j["accessors"][smp["input"].as_u64().unwrap() as usize]["count"]
            .as_u64()
            .unwrap();
        let n_out = j["accessors"][smp["output"].as_u64().unwrap() as usize]["count"]
            .as_u64()
            .unwrap();
        let path = c["target"]["path"].as_str().unwrap().to_string();
        match smp["interpolation"].as_str().unwrap() {
            "CUBICSPLINE" => assert_eq!(n_out, 3 * n_in),
            _ => assert_eq!(n_out, n_in),
        }
        paths.push((path, smp["interpolation"].as_str().unwrap().to_string()));
    }
    paths.sort();
    assert_eq!(
        paths,
        vec![
            ("translation".to_string(), "CUBICSPLINE".to_string()),
            ("weights".to_string(), "STEP".to_string()),
        ]
    );
    // morph_normals: false drops NORMAL.
    let r = ok(
        &mut s,
        json!({"op":"export_glb","objects":["a"],"morph_normals":false}),
    );
    let j = glb_json(r["glb_base64"].as_str().unwrap());
    assert!(j["meshes"][0]["primitives"][0]["targets"][0]
        .get("NORMAL")
        .is_none());
}

/// Renaming an object or a shape key keeps the action on it; undo puts
/// both names back.
#[test]
fn renames_carry_action_channels() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b"}));
    ok(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":0,"shape_keys":{"up":0}}),
    );
    ok(
        &mut s,
        json!({"op":"keyframe","action":"x","object":"a","time":1,"shape_keys":{"up":1},"transform":{"translation":[0,0,0]}}),
    );
    ok(&mut s, json!({"op":"rename_object","object":"a","name":"ball"}));
    ok(
        &mut s,
        json!({"op":"shape_key_set","object":"ball","name":"up","rename":"lift"}),
    );
    let r = ok(&mut s, json!({"op":"sample_action","action":"x","time":1}));
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    assert_eq!(s.object("ball").unwrap().shape_keys()[0].value, 1.0);
    ok(&mut s, json!({"op":"undo","steps":3}));
    let r = ok(&mut s, json!({"op":"sample_action","action":"x","time":1}));
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    assert_eq!(s.object("a").unwrap().shape_keys()[0].value, 1.0);
}

/// With `MESHFORGE_ANIM_GLB_OUT=<dir>`: writes sample files for the Khronos
/// glTF validator (a rigged leg with cubic and linear joint channels and an
/// object with step / linear shape-key and transform channels).
#[cfg(feature = "weights")]
#[test]
fn write_validation_samples() {
    let Some(dir) = std::env::var_os("MESHFORGE_ANIM_GLB_OUT") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    const LEG_OBJ: &str = include_str!("../../../../testdata/synth/arm.obj");
    let mut s = sphere_pair();
    ok(
        &mut s,
        json!({"op":"import_obj","name":"leg","data":base64::encode(LEG_OBJ.as_bytes())}),
    );
    ok(
        &mut s,
        json!({"op":"auto_weights","objects":["leg"],"skeleton":"rig","joints":[
            {"name":"hip","head":[0,0,0]},
            {"name":"knee","parent":"hip","head":[0,1,0],"tail":[0,2,0]}
        ]}),
    );
    for (t, k, h) in [(0.0, 0.0, 0.0), (0.5, 45.0, 0.2), (1.0, 90.0, 0.0)] {
        ok(
            &mut s,
            json!({"op":"keyframe","action":"kick","object":"leg","time":t,"interpolation":"cubic","joints":{"knee":{"euler":[k,0,0]}}}),
        );
        ok(
            &mut s,
            json!({"op":"keyframe","action":"kick","object":"leg","time":t,"joints":{"hip":{"translation":[0,h,0]}}}),
        );
    }
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b"}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"mirror","from_object":"b","relative_to":"up"}),
    );
    for (t, w) in [(0.0, 0.0), (0.5, 1.0), (1.0, 0.25)] {
        ok(
            &mut s,
            json!({"op":"keyframe","action":"kick","object":"a","time":t,"interpolation":"step","shape_keys":{"up":w},"transform":{"euler":[0,w*90.0,0],"scale":[1,1.0+w,1]}}),
        );
    }
    ok(
        &mut s,
        json!({"op":"keyframe","action":"bob","object":"a","time":0,"shape_keys":{"mirror":0}}),
    );
    ok(
        &mut s,
        json!({"op":"keyframe","action":"bob","object":"a","time":2,"shape_keys":{"mirror":1}}),
    );
    for (name, cmd) in [
        ("anim-all.glb", json!({"op":"export_glb","objects":["leg","a"]})),
        ("anim-leg.glb", json!({"op":"export_glb","objects":["leg"]})),
        ("anim-keys-no-normals.glb", json!({"op":"export_glb","objects":["a"],"morph_normals":false})),
    ] {
        let r = ok(&mut s, cmd);
        let b = base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
        std::fs::write(dir.join(name), b).unwrap();
    }
}

/// A key that moves a few vertices is written as a sparse accessor and
/// reads back exactly.
#[test]
fn sparse_morph_targets_round_trip() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":20,"ny":20}),
    );
    ok(&mut s, json!({"op":"duplicate","object":"g","name":"h"}));
    ok(
        &mut s,
        json!({"op":"transform","object":"h","vertices":[0,5,17],"translate":[0,0,0.25]}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"g","name":"poke","from_object":"h","value":0.5}),
    );
    let r = ok(&mut s, json!({"op":"export_glb","objects":["g"],"normals":"smooth"}));
    let j = glb_json(r["glb_base64"].as_str().unwrap());
    let t = &j["meshes"][0]["primitives"][0]["targets"][0];
    let acc = &j["accessors"][t["POSITION"].as_u64().unwrap() as usize];
    assert_eq!(acc["sparse"]["count"], 3, "{acc}");
    assert!(acc.get("bufferView").is_none());
    assert_eq!(acc["max"][2].as_f64().unwrap(), 0.25);
    let mut u = Session::new();
    ok(&mut u, json!({"op":"import_gltf","data":r["glb_base64"],"name":"g"}));
    let (p, q) = (shown(&s, "g"), shown(&u, "g"));
    let worst = q
        .iter()
        .map(|x| {
            p.iter()
                .map(|y| (0..3).map(|k| (x[k] - y[k]).abs()).fold(0.0, f32::max))
                .fold(f32::MAX, f32::min)
        })
        .fold(0.0, f32::max);
    assert!(worst < 1e-6, "{worst}");
}
