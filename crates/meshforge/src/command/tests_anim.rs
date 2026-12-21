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
/// object with step / linear shape-key and transform channels, and all-zero
/// targets written without buffer views).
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
    // All-zero targets: a key fresh from the basis ("mirror" above equals
    // its relative key too), written without buffer views.
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"zero","value":0.5}),
    );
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
        ("anim-keys-smooth.glb", json!({"op":"export_glb","objects":["a"],"normals":"smooth"})),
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

/// A GLB with its JSON chunk changed by `f` (the binary chunk kept).
fn repack(b64: &str, f: impl FnOnce(&mut Value)) -> String {
    let b = base64::decode(b64).unwrap();
    let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
    let mut j: Value = serde_json::from_slice(&b[20..20 + n]).unwrap();
    f(&mut j);
    let mut js = serde_json::to_vec(&j).unwrap();
    while js.len() % 4 != 0 {
        js.push(b' ');
    }
    let bin = &b[20 + n..];
    let total = 12 + 8 + js.len() + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(js.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&js);
    out.extend_from_slice(bin);
    base64::encode(&out)
}

/// The largest distance from a point of `q` to the nearest point of `p`.
fn nearest_gap(p: &[Point3], q: &[Point3]) -> f32 {
    q.iter()
        .map(|x| {
            p.iter()
                .map(|y| (0..3).map(|k| (x[k] - y[k]).abs()).fold(0.0, f32::max))
                .fold(f32::MAX, f32::min)
        })
        .fold(0.0, f32::max)
}

/// A key with no offsets (fresh from the basis) and a key equal to its
/// relative key write accessors with neither a buffer view nor a sparse
/// block (glTF reads zeros); they read back as keys with zero offsets.
#[test]
fn all_zero_targets_have_no_buffer_view() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b"}));
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"zero"}));
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"a","name":"same","from_object":"b","relative_to":"up"}),
    );
    let r = ok(&mut s, json!({"op":"export_glb","objects":["a"],"normals":"smooth"}));
    let j = glb_json(r["glb_base64"].as_str().unwrap());
    for p in j["meshes"][0]["primitives"].as_array().unwrap() {
        for k in [1, 2] {
            let acc = &j["accessors"][p["targets"][k]["POSITION"].as_u64().unwrap() as usize];
            assert!(acc.get("bufferView").is_none() && acc.get("sparse").is_none(), "{acc}");
            assert_eq!(acc["min"], json!([0.0, 0.0, 0.0]));
            assert_eq!(acc["max"], json!([0.0, 0.0, 0.0]));
        }
        // The zero key's normal offsets are exact zeros too.
        let acc = &j["accessors"][p["targets"][1]["NORMAL"].as_u64().unwrap() as usize];
        assert!(acc.get("bufferView").is_none() && acc.get("sparse").is_none(), "{acc}");
    }
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_gltf","data":r["glb_base64"],"name":"a"}));
    let o = t.object("a").unwrap();
    assert_eq!(o.shape_keys().len(), 3);
    let z = crate::shape_keys::offsets(&o.mesh, "zero").unwrap();
    assert!(z.iter().all(|d| *d == [0.0; 3]));
    for w in [0.0f32, 1.0] {
        for sess in [&mut s, &mut t] {
            for k in ["up", "zero", "same"] {
                ok(sess, json!({"op":"shape_key_set","object":"a","name":k,"value":w}));
            }
        }
        assert!(nearest_gap(&shown(&s, "a"), &shown(&t, "a")) < 1e-5);
    }
}

/// Untrusted files: too many targets is refused before reading; a target
/// of the wrong size and primitives with different target counts warn.
#[test]
fn import_bounds_and_warns_on_bad_targets() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b"}));
    let r = ok(&mut s, json!({"op":"export_glb","objects":["a"]}));
    let glb = r["glb_base64"].as_str().unwrap().to_string();
    let many = repack(&glb, |j| {
        let t = j["meshes"][0]["primitives"][0]["targets"][0].clone();
        j["meshes"][0]["primitives"][0]["targets"] = Value::Array(vec![t; 257]);
    });
    let mut t = Session::new();
    let e = err(&mut t, json!({"op":"import_gltf","data":many}));
    assert!(e["message"].as_str().unwrap().contains("257 morph targets"), "{e}");
    assert!(t.object("a").is_none());
    // POSITION pointing at the index accessor (wrong count and width).
    let wrong = repack(&glb, |j| {
        let p = &mut j["meshes"][0]["primitives"][0];
        p["targets"][0]["POSITION"] = p["indices"].clone();
    });
    let r = ok(&mut t, json!({"op":"import_gltf","data":wrong,"name":"w"}));
    let w = r["warnings"].to_string();
    assert!(w.contains("morph target 0: POSITION is not"), "{r}");
    let o = t.object("w").unwrap();
    assert!(crate::shape_keys::offsets(&o.mesh, "up").unwrap().iter().all(|d| *d == [0.0; 3]));
    // A second primitive without targets.
    let two = repack(&glb, |j| {
        let mut p = j["meshes"][0]["primitives"][0].clone();
        p.as_object_mut().unwrap().remove("targets");
        j["meshes"][0]["primitives"].as_array_mut().unwrap().push(p);
    });
    let r = ok(&mut t, json!({"op":"import_gltf","data":two,"name":"two"}));
    assert!(r["warnings"].to_string().contains("has 0 morph target(s)"), "{r}");
}

/// Imported curves keep keyframe's rules: a channel with times that do
/// not increase, or a key count over the limit (refused before it is
/// read), is skipped with a warning; animations past the action limit
/// are dropped with a warning.
#[test]
fn import_skips_bad_curves_and_extra_actions() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b"}));
    ok(&mut s, json!({"op":"keyframe","action":"x","object":"a","time":0,"shape_keys":{"up":0},"transform":{"translation":[0,0,0]}}));
    ok(&mut s, json!({"op":"keyframe","action":"x","object":"a","time":1,"shape_keys":{"up":1},"transform":{"translation":[0,1,0]}}));
    let r = ok(&mut s, json!({"op":"export_glb","objects":["a"]}));
    let glb = r["glb_base64"].as_str().unwrap().to_string();
    let bad = repack(&glb, |j| {
        let accs = j["accessors"].as_array_mut().unwrap();
        // Zeros without a buffer view: times [0, 0] (not increasing) and a
        // count over the key limit.
        accs.push(json!({"componentType":5126,"count":2,"type":"SCALAR"}));
        accs.push(json!({"componentType":5126,"count":(1u64 << 20) + 1,"type":"SCALAR"}));
        let n = accs.len() as u64;
        let a = &mut j["animations"][0];
        let s0 = a["channels"][0]["sampler"].as_u64().unwrap() as usize;
        let s1 = a["channels"][1]["sampler"].as_u64().unwrap() as usize;
        assert_ne!(s0, s1);
        a["samplers"][s0]["input"] = json!(n - 2);
        a["samplers"][s1]["input"] = json!(n - 1);
    });
    let mut t = Session::new();
    let r = ok(&mut t, json!({"op":"import_gltf","data":bad,"name":"a"}));
    assert!(r["warnings"].to_string().contains("2 channel(s) skipped (no keys"), "{r}");
    assert_eq!(r["action"]["channels"], 0, "{r}");
    let many = repack(&glb, |j| {
        let a = j["animations"][0].clone();
        j["animations"] = Value::Array(vec![a; 1030]);
    });
    let mut t = Session::new();
    let r = ok(&mut t, json!({"op":"import_gltf","data":many,"name":"a"}));
    assert!(r["warnings"].to_string().contains("6 animation(s) after the first 1024 were dropped"), "{r}");
    assert_eq!(t.actions.len(), 1024);
    // Already holding actions: the session limit drops the rest.
    let r = ok(&mut t, json!({"op":"import_gltf","data":glb,"name":"c"}));
    assert!(r["warnings"].to_string().contains("1 imported action(s) were dropped"), "{r}");
}

/// `transform` turns and scales shape-key offsets with their vertices,
/// also through `duplicate` with a rotation (which copies the keys).
#[test]
fn transform_and_duplicate_turn_the_keys() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":1}));
    let before = shown(&s, "a");
    let turn = |p: &Point3| -> Point3 { [-2.0 * p[1], 2.0 * p[0], 2.0 * p[2]] };
    let want: Vec<Point3> = before.iter().map(turn).collect();
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"c","rotate_deg":[0,0,90],"scale":2,"pivot":"origin"}));
    assert_eq!(s.object("c").unwrap().shape_keys().len(), 1);
    assert!(max_delta(&shown(&s, "c"), &want) < 1e-5);
    ok(&mut s, json!({"op":"transform","object":"a","target":"object","rotate_deg":[0,0,90],"scale":2,"pivot":"origin"}));
    assert!(max_delta(&shown(&s, "a"), &want) < 1e-5);
    // The offset itself now points along -x, twice as long.
    let d = crate::shape_keys::offsets(&s.object("a").unwrap().mesh, "up").unwrap()[0];
    assert!((d[0] + 2.0).abs() < 1e-5 && d[1].abs() < 1e-5, "{d:?}");
    ok(&mut s, json!({"op":"undo"}));
    assert!(max_delta(&shown(&s, "a"), &before) < 1e-6);
}

/// The `mirror` edit reflects shape-key offsets on the mirrored half, so a
/// key that pushes one half out pushes both out.
#[test]
fn mirror_edit_reflects_key_offsets() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"g","nx":3,"ny":2,"center":[1,0,0]}));
    ok(&mut s, json!({"op":"duplicate","object":"g","name":"g2","translate":[0.25,0,0.1]}));
    ok(&mut s, json!({"op":"shape_key_add","object":"g","name":"out","from_object":"g2","value":1}));
    ok(&mut s, json!({"op":"mirror","object":"g","axis":"x"}));
    let p = shown(&s, "g");
    let reflected: Vec<Point3> = p.iter().map(|q| [-q[0], q[1], q[2]]).collect();
    assert!(nearest_gap(&p, &reflected) < 1e-5);
    // Left half moved left, right half right.
    let m = &s.object("g").unwrap().mesh;
    let off = crate::shape_keys::offsets(m, "out").unwrap();
    for (q, d) in m.positions().iter().zip(off) {
        assert!((d[0] - 0.25 * q[0].signum()).abs() < 1e-6 && (d[2] - 0.1).abs() < 1e-6, "{q:?} {d:?}");
    }
}

/// `join` merges keys by name: parts without a key get zero offsets, and
/// no offset layer is left without a key.
#[test]
fn join_merges_keys_by_name() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":0.5}));
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"c","translate":[3,0,0]}));
    ok(&mut s, json!({"op":"shape_key_add","object":"c","name":"only_c","from_object":"b"}));
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"d","center":[-3,0,0]}));
    let nv = |s: &Session, n: &str| s.object(n).unwrap().mesh.num_vertices();
    let (na, nc) = (nv(&s, "a"), nv(&s, "c"));
    ok(&mut s, json!({"op":"join","objects":["a","c","d"],"name":"j"}));
    let o = s.object("j").unwrap();
    let names: Vec<&str> = o.shape_keys().iter().map(|k| k.name.as_str()).collect();
    assert_eq!(names, ["up", "only_c"]);
    assert_eq!(o.shape_keys()[0].value, 0.5);
    let layers: Vec<String> = o
        .mesh
        .vattrs
        .layers
        .iter()
        .filter(|(n, _)| n.starts_with(crate::shape_keys::LAYER_PREFIX))
        .map(|(n, _)| n.clone())
        .collect();
    assert_eq!(layers.len(), 2, "{layers:?}");
    let up = crate::shape_keys::offsets(&o.mesh, "up").unwrap();
    let moved = up.iter().filter(|d| **d != [0.0; 3]).count();
    assert_eq!(moved, na + nc);
    let only = crate::shape_keys::offsets(&o.mesh, "only_c").unwrap();
    assert_eq!(only.iter().filter(|d| **d != [0.0; 3]).count(), nc);
}

/// A rotation key set before existing keys makes the whole curve
/// continuous (every key in the hemisphere of the one before), for linear
/// and cubic curves.
#[test]
fn rotation_keys_stay_continuous_after_inserting_before() {
    let h = |deg: f32| {
        let r = deg.to_radians() / 2.0;
        json!([0.0, 0.0, r.sin(), r.cos()])
    };
    for interp in ["linear", "cubic"] {
        let mut s = sphere_pair();
        let act = format!("spin_{interp}");
        ok(&mut s, json!({"op":"keyframe","action":act,"object":"a","time":1,"interpolation":interp,"transform":{"rotation":h(10.0)}}));
        ok(&mut s, json!({"op":"keyframe","action":act,"object":"a","time":2,"transform":{"rotation":h(20.0)}}));
        // The identity written as -q, before the others.
        ok(&mut s, json!({"op":"keyframe","action":act,"object":"a","time":0,"transform":{"rotation":[0,0,0,-1]}}));
        let c = &s.actions.iter().find(|a| a.name == act).unwrap().channels[0].curve;
        assert_eq!(c.keys(), 3);
        for k in 1..3 {
            let (p, q) = (c.value(k - 1), c.value(k));
            let d: f32 = (0..4).map(|i| p[i] * q[i]).sum();
            assert!(d > 0.9, "{interp} keys {k}: {d}");
        }
        // Halfway through the first second: about 5 degrees, not 185.
        let mut q = [0.0; 4];
        c.sample(0.5, true, &mut q);
        let angle = 2.0 * q[3].abs().min(1.0).acos().to_degrees();
        assert!(angle < 6.0, "{interp}: {angle}");
    }
}

/// A one-key cubic channel is written as STEP; a muted key keeps its
/// value through the round trip.
#[test]
fn one_key_cubic_exports_as_step_and_mute_keeps_value() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":0.7}));
    ok(&mut s, json!({"op":"shape_key_set","object":"a","name":"up","mute":true}));
    ok(&mut s, json!({"op":"keyframe","action":"hold","object":"a","time":0.5,"interpolation":"cubic","transform":{"translation":[0,1,0]}}));
    let r = ok(&mut s, json!({"op":"export_glb","objects":["a"]}));
    let j = glb_json(r["glb_base64"].as_str().unwrap());
    assert_eq!(j["meshes"][0]["weights"], json!([0.0]));
    let a = &j["animations"][0];
    let smp = &a["samplers"][0];
    assert_eq!(smp["interpolation"], "STEP");
    let n_out = j["accessors"][smp["output"].as_u64().unwrap() as usize]["count"].as_u64();
    assert_eq!(n_out, Some(1));
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_gltf","data":r["glb_base64"],"name":"a"}));
    let k = &t.object("a").unwrap().shape_keys()[0];
    assert!(k.mute);
    assert_eq!(k.value, 0.7);
}

/// Transform channels of a skinned object are left out of the export with
/// a warning (glTF ignores a skinned mesh's own transform).
#[cfg(feature = "weights")]
#[test]
fn skinned_object_transform_channels_warn() {
    const LEG_OBJ: &str = include_str!("../../../../testdata/synth/arm.obj");
    let mut s = Session::new();
    ok(&mut s, json!({"op":"import_obj","name":"leg","data":base64::encode(LEG_OBJ.as_bytes())}));
    ok(
        &mut s,
        json!({"op":"auto_weights","objects":["leg"],"skeleton":"rig","joints":[
            {"name":"hip","head":[0,0,0]},
            {"name":"knee","parent":"hip","head":[0,1,0],"tail":[0,2,0]}
        ]}),
    );
    ok(&mut s, json!({"op":"keyframe","action":"walk","object":"leg","time":0,"transform":{"translation":[0,0,0]},"joints":{"knee":{"euler":[0,0,0]}}}));
    ok(&mut s, json!({"op":"keyframe","action":"walk","object":"leg","time":1,"transform":{"translation":[0,0,1]},"joints":{"knee":{"euler":[30,0,0]}}}));
    let r = ok(&mut s, json!({"op":"export_glb","objects":["leg"]}));
    assert!(r["warnings"].to_string().contains("drive skinned objects"), "{r}");
    let j = glb_json(r["glb_base64"].as_str().unwrap());
    let paths: Vec<&str> = j["animations"][0]["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["target"]["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["rotation"], "{paths:?}");
}

/// The shape-key budget passes ordinary objects.
#[test]
fn shape_key_budget_allows_ordinary_objects() {
    let s = sphere_pair();
    let cmd: Command = serde_json::from_value(
        json!({"op":"shape_key_add","object":"a","name":"k","from_object":"b"}),
    )
    .unwrap();
    assert!(s.check_shape_key_work(&cmd).is_ok());
}

/// Pairwise distances between the first vertices of `p` (a rigid motion
/// keeps them).
fn distances(p: &[Point3]) -> Vec<f32> {
    let n = p.len().min(24);
    let mut out = Vec::new();
    for i in 0..n {
        for j in i + 1..n {
            out.push((0..3).map(|k| (p[i][k] - p[j][k]).powi(2)).sum::<f32>().sqrt());
        }
    }
    out
}

/// A key that stretches the object (offsets differ per vertex) keeps its
/// shape when `place` tilts the object onto a slope and when
/// `snap_to_surface` turns it to a normal; undo puts the offsets back.
#[test]
fn place_and_snap_turn_the_keys() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"ramp","nx":4,"ny":4,"size_x":10,"size_y":10}));
    ok(&mut s, json!({"op":"transform","object":"ramp","target":"object","rotate_deg":[-90,0,20],"pivot":"origin"}));
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box","size":0.5,"center":[0,3,0]}));
    ok(&mut s, json!({"op":"duplicate","object":"box","name":"tall","scale":[1,2,1]}));
    ok(&mut s, json!({"op":"shape_key_add","object":"box","name":"tall","from_object":"tall","value":1}));
    let before = distances(&shown(&s, "box"));
    let offsets = crate::shape_keys::offsets(&s.object("box").unwrap().mesh, "tall").unwrap().to_vec();
    let r = ok(&mut s, json!({"op":"place","object":"box","on":"ramp","align_normal":true}));
    assert!(r["placement"]["rotation_deg"].as_f64().unwrap() > 10.0, "{r}");
    let after = distances(&shown(&s, "box"));
    for (a, b) in before.iter().zip(&after) {
        assert!((a - b).abs() < 1e-4, "place: {a} {b}");
    }
    ok(&mut s, json!({"op":"undo"}));
    let back = crate::shape_keys::offsets(&s.object("box").unwrap().mesh, "tall").unwrap();
    assert_eq!(back, &offsets[..]);
    ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":2,"center":[4,0,0]}));
    let r = ok(&mut s, json!({"op":"snap_to_surface","object":"box","target":"ball","align_normal":true}));
    assert!(r["snap"]["rotation_deg"].as_f64().unwrap() > 10.0, "{r}");
    let after = distances(&shown(&s, "box"));
    for (a, b) in before.iter().zip(&after) {
        assert!((a - b).abs() < 1e-4, "snap: {a} {b}");
    }
    ok(&mut s, json!({"op":"undo"}));
    let back = crate::shape_keys::offsets(&s.object("box").unwrap().mesh, "tall").unwrap();
    assert_eq!(back, &offsets[..]);
}

/// A negative, uneven scale maps the keyed shape exactly like the basis.
#[test]
fn transform_scale_with_a_flip_maps_the_keys() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"wide","scale":[1.5,1,0.5],"pivot":"origin"}));
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"wide","from_object":"wide","value":1}));
    let want: Vec<Point3> = shown(&s, "a").iter().map(|p| [p[0], 2.0 * p[1], -p[2]]).collect();
    ok(&mut s, json!({"op":"transform","object":"a","target":"object","scale":[1,2,-1],"pivot":"origin"}));
    assert!(max_delta(&shown(&s, "a"), &want) < 1e-5);
}

/// `mirror` with a welded seam: seam vertices keep no offset across the
/// plane, the rest are reflected, and the keyed shape is symmetric.
#[test]
fn mirror_with_merged_seam_keeps_keys_symmetric() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"g","nx":3,"ny":2,"size_x":1,"size_y":1,"center":[0.5,0,0]}));
    ok(&mut s, json!({"op":"duplicate","object":"g","name":"g2","translate":[0.2,0,0.1]}));
    ok(&mut s, json!({"op":"shape_key_add","object":"g","name":"k","from_object":"g2","value":1}));
    let r = ok(&mut s, json!({"op":"mirror","object":"g","axis":"x"}));
    assert!(r.to_string().contains("merged") || s.object("g").unwrap().mesh.num_vertices() < 24, "{r}");
    let m = &s.object("g").unwrap().mesh;
    let off = crate::shape_keys::offsets(m, "k").unwrap();
    let mut seam = 0;
    for v in m.vertices() {
        let (p, d) = (m.positions()[v.index()], off[v.index()]);
        if p[0].abs() < 1e-6 {
            seam += 1;
            assert_eq!(d[0], 0.0, "{p:?} {d:?}");
        } else {
            assert!((d[0] - 0.2 * p[0].signum()).abs() < 1e-6, "{p:?} {d:?}");
        }
        assert!((d[2] - 0.1).abs() < 1e-6);
    }
    assert_eq!(seam, 3);
    let p = shown(&s, "g");
    let reflected: Vec<Point3> = p.iter().map(|q| [-q[0], q[1], q[2]]).collect();
    assert!(nearest_gap(&p, &reflected) < 1e-5);
}

/// `join` keeps every part's shape: a key whose settings differ from an
/// earlier part's same-named key is renamed, with a warning.
#[test]
fn join_renames_clashing_keys() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b","value":0.5}));
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"rel","from_object":"b","relative_to":"up","value":0.3}));
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"c","translate":[3,0,0]}));
    ok(&mut s, json!({"op":"shape_key_set","object":"c","name":"up","value":0.2}));
    let mut want = shown(&s, "a");
    want.extend(shown(&s, "c"));
    let r = ok(&mut s, json!({"op":"join","objects":["a","c"],"name":"j"}));
    let w = r["warnings"].to_string();
    assert!(w.contains("kept as 'up.001'"), "{r}");
    // "rel" of c is relative to the renamed key, so it is kept apart too.
    assert!(w.contains("kept as 'rel.001'"), "{r}");
    let o = s.object("j").unwrap();
    let names: Vec<&str> = o.shape_keys().iter().map(|k| k.name.as_str()).collect();
    assert_eq!(names, ["up", "rel", "up.001", "rel.001"]);
    assert_eq!(o.shape_keys()[3].relative_to.as_deref(), Some("up.001"));
    assert!(nearest_gap(&want, &shown(&s, "j")) < 1e-5);
    assert!(nearest_gap(&shown(&s, "j"), &want) < 1e-5);
}

/// Animation import checks each output against its path before reading
/// (a rotation sampler with VEC3 output is skipped) and stops reading at
/// the whole-import budget, repeated channels included.
#[test]
fn import_bounds_animation_outputs_and_total() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"keyframe","action":"x","object":"a","time":0,"transform":{"translation":[0,0,0],"euler":[0,0,0]}}));
    ok(&mut s, json!({"op":"keyframe","action":"x","object":"a","time":1,"transform":{"translation":[0,1,0],"euler":[0,90,0]}}));
    let r = ok(&mut s, json!({"op":"export_glb","objects":["a"]}));
    let glb = r["glb_base64"].as_str().unwrap().to_string();
    let sampler_of = |j: &Value, path: &str| -> usize {
        let a = &j["animations"][0];
        let c = a["channels"].as_array().unwrap().iter().find(|c| c["target"]["path"] == path).unwrap();
        c["sampler"].as_u64().unwrap() as usize
    };
    let wrong = repack(&glb, |j| {
        let (sr, st) = (sampler_of(j, "rotation"), sampler_of(j, "translation"));
        let out = j["animations"][0]["samplers"][st]["output"].clone();
        j["animations"][0]["samplers"][sr]["output"] = out;
    });
    let mut t = Session::new();
    let r = ok(&mut t, json!({"op":"import_gltf","data":wrong,"name":"a"}));
    assert!(r["warnings"].to_string().contains("1 channel(s) skipped (no keys"), "{r}");
    assert_eq!(r["action"]["channels"], 1, "{r}");
    // Three channels of 2^20 cubic rotation keys (zeros without buffer
    // views; the same accessors repeated) pass the 2^25-float budget on
    // the third.
    let big = repack(&glb, |j| {
        let accs = j["accessors"].as_array_mut().unwrap();
        let k = 1u64 << 20;
        accs.push(json!({"componentType":5126,"count":k,"type":"SCALAR"}));
        accs.push(json!({"componentType":5126,"count":3 * k,"type":"VEC4"}));
        let n = accs.len() as u64;
        let a = &mut j["animations"][0];
        a["samplers"] = json!([{"input":n - 2,"output":n - 1,"interpolation":"CUBICSPLINE"}]);
        let ch = json!({"sampler":0,"target":{"node":0,"path":"rotation"}});
        a["channels"] = json!([ch, ch, ch]);
    });
    let mut t = Session::new();
    let r = ok(&mut t, json!({"op":"import_gltf","data":big,"name":"a"}));
    assert!(r["warnings"].to_string().contains("1 animation channel(s) were left out"), "{r}");
}

/// Joining parts with more than 256 distinct keys in all keeps the first
/// 256 and strips every other offset layer (dropped keys, a stray layer
/// with no key) before the parts are joined, so the joined mesh holds
/// exactly vertex slots x 256 offsets.
#[test]
fn join_over_256_keys_strips_dropped_and_stray_layers() {
    let mut s = Session::new();
    for p in 0..3 {
        let name = format!("p{p}");
        ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":name,"nx":1,"ny":1,"center":[p * 2,0,0]}));
        for k in 0..100 {
            ok(&mut s, json!({"op":"shape_key_add","object":name,"name":format!("p{p}_k{k}")}));
        }
    }
    let i = s.find("p2").unwrap();
    let slots = s.objects[i].mesh.vertex_slots();
    crate::shape_keys::set_offsets(&mut s.obj_mut(i).mesh, "ghost", vec![[1.0, 0.0, 0.0]; slots]);
    let cmd: Command = serde_json::from_value(json!({"op":"join","objects":["p0","p1","p2"],"name":"j"})).unwrap();
    assert!(s.check_shape_key_work(&cmd).is_ok());
    let r = ok(&mut s, json!({"op":"join","objects":["p0","p1","p2"],"name":"j"}));
    assert!(r["warnings"].to_string().contains("44 shape key(s) were left out"), "{r}");
    let o = s.object("j").unwrap();
    assert_eq!(o.shape_keys().len(), 256);
    let layers: Vec<&String> = o
        .mesh
        .vattrs
        .layers
        .iter()
        .map(|(n, _)| n)
        .filter(|n| n.starts_with(crate::shape_keys::LAYER_PREFIX))
        .collect();
    assert_eq!(layers.len(), 256, "{layers:?}");
    assert!(!layers.iter().any(|n| n.ends_with("ghost") || n.ends_with("p2_k56")));
    for k in o.shape_keys() {
        assert!(crate::shape_keys::offsets(&o.mesh, &k.name).is_some(), "{}", k.name);
    }
}

/// A renamed clashing key stays within the 128-byte name limit.
#[test]
fn join_rename_keeps_names_within_the_limit() {
    let mut s = sphere_pair();
    let long = "ä".repeat(64); // 128 bytes
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":long,"value":0.5}));
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"c","translate":[3,0,0]}));
    ok(&mut s, json!({"op":"shape_key_set","object":"c","name":long,"value":0.2}));
    ok(&mut s, json!({"op":"join","objects":["a","c"],"name":"j"}));
    let o = s.object("j").unwrap();
    let n = o.shape_keys()[1].name.clone();
    assert!(n.len() <= 128 && n.ends_with(".001"), "{n} ({} bytes)", n.len());
    // The name is usable in later commands.
    ok(&mut s, json!({"op":"shape_key_set","object":"j","name":n,"value":1}));
}

/// Shape keys and sharp edges together through `join` and `separate`: the
/// parts keep both (the rebuild copies sharp edges, the keys ride along as
/// vertex layers).
#[test]
fn join_and_separate_keep_keys_and_sharp_edges() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"a"}));
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"t","translate":[0,2,0]}));
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"lift","from_object":"t","value":0.25}));
    ok(&mut s, json!({"op":"shade_smooth","object":"a"}));
    ok(&mut s, json!({"op":"mark_sharp","object":"a","angle_deg":30}));
    let sharp0 = s.object("a").unwrap().mesh.sharp_edges().len();
    assert!(sharp0 > 0);
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"c","translate":[3,0,0]}));
    let check = |s: &Session, n: &str, parts: usize| {
        let o = s.object(n).unwrap();
        assert_eq!(o.mesh.sharp_edges().len(), sharp0 * parts, "{n}");
        let names: Vec<&str> = o.shape_keys().iter().map(|k| k.name.as_str()).collect();
        assert_eq!(names, ["lift"], "{n}");
        assert_eq!(o.shape_keys()[0].value, 0.25, "{n}");
        let d = crate::shape_keys::offsets(&o.mesh, "lift").unwrap();
        assert_eq!(d.len(), o.mesh.num_vertices(), "{n}");
        for v in d {
            assert!(max_delta(&[*v], &[[0.0, 2.0, 0.0]]) < 1e-5, "{n}: {v:?}");
        }
    };
    ok(&mut s, json!({"op":"join","objects":["a","c"],"name":"j"}));
    check(&s, "j", 2);
    let r = ok(&mut s, json!({"op":"separate","object":"j","by":"loose"}));
    assert_eq!(r["created_objects"], json!(["j.1"]), "{r}");
    check(&s, "j", 1);
    check(&s, "j.1", 1);
}

/// A zero key on an object with sharp edges or flat faces writes zero
/// NORMAL deltas: the key's normals use the same shading as the basis.
#[test]
fn zero_key_on_shaded_object_has_zero_normal_deltas() {
    for flat in [false, true] {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"a"}));
        ok(&mut s, json!({"op":"subdivide","object":"a","levels":1}));
        ok(&mut s, json!({"op":"shade_smooth","object":"a"}));
        if flat {
            ok(&mut s, json!({"op":"shade_flat","object":"a","faces":[0,1,2]}));
        } else {
            ok(&mut s, json!({"op":"mark_sharp","object":"a","angle_deg":30}));
        }
        ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"zero"}));
        for normals in ["object", "smooth", "auto"] {
            let r = ok(&mut s, json!({"op":"export_glb","objects":["a"],"normals":normals}));
            let j = glb_json(r["glb_base64"].as_str().unwrap());
            for p in j["meshes"][0]["primitives"].as_array().unwrap() {
                let acc = &j["accessors"][p["targets"][0]["NORMAL"].as_u64().unwrap() as usize];
                assert!(
                    acc.get("bufferView").is_none() && acc.get("sparse").is_none(),
                    "flat {flat} normals {normals}: {acc}"
                );
            }
        }
    }
}

/// Spin turns each copy's shape-key offsets with it: a radial key on the
/// profile stays radial on every ring, so the far ring of a half turn
/// points the other way.
#[test]
fn spin_turns_shape_key_offsets() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"g","center":[1.5,0,0]}));
    ok(&mut s, json!({"op":"duplicate","object":"g","name":"t","translate":[0.25,0,0]}));
    ok(&mut s, json!({"op":"shape_key_add","object":"g","name":"out","from_object":"t"}));
    ok(&mut s, json!({"op":"spin","object":"g","angle_deg":180,"steps":6}));
    let o = s.object("g").unwrap();
    let d = crate::shape_keys::offsets(&o.mesh, "out").unwrap();
    let mut far = 0;
    for v in o.mesh.vertices() {
        let p = o.mesh.position(v);
        let r = (p[0] * p[0] + p[2] * p[2]).sqrt();
        let want = [0.25 * p[0] / r, 0.0, 0.25 * p[2] / r];
        assert!(max_delta(&[d[v.index()]], &[want]) < 1e-5, "{p:?}: {:?}", d[v.index()]);
        // The far ring: turned by 180 degrees, back in the XY plane.
        if p[0] < 0.0 && p[2].abs() < 1e-3 {
            far += 1;
            assert!(d[v.index()][0] < -0.24, "{p:?}: {:?}", d[v.index()]);
        }
    }
    assert!(far >= 4, "{far}");
}

/// convex_hull: replacing the whole object drops its shape keys with a
/// warning (undo brings them back); a partial hull keeps them and warns
/// that the hull part has zero offsets.
#[test]
fn convex_hull_and_shape_keys() {
    let mut s = sphere_pair();
    ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"up","from_object":"b"}));
    let r = ok(&mut s, json!({"op":"convex_hull","object":"a","reply":"full"}));
    assert!(r["warnings"].to_string().contains("were removed"), "{r}");
    let o = s.object("a").unwrap();
    assert!(o.shape_keys().is_empty());
    assert!(!crate::shape_keys::has_offsets(&o.mesh));
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.object("a").unwrap().shape_keys().len(), 1);
    let ids: Vec<u32> = (0..30).collect();
    let r = ok(
        &mut s,
        json!({"op":"convex_hull","object":"a","vertices":ids,"reply":"full"}),
    );
    assert!(r["warnings"].to_string().contains("does not follow"), "{r}");
    let o = s.object("a").unwrap();
    assert_eq!(o.shape_keys().len(), 1);
    let d = crate::shape_keys::offsets(&o.mesh, "up").unwrap();
    assert_eq!(d.len(), o.mesh.vertex_slots());
    assert!(d.iter().any(|x| *x != [0.0; 3]));
}
