//! `voxel_remesh`, `skin_mesh` and the remesh, decimate and skin modifiers.

use super::Session;
use serde_json::{json, Value};

fn run(s: &mut Session, c: Value) -> Value {
    serde_json::from_str(&s.apply_json(&c.to_string())).unwrap()
}

fn ok(s: &mut Session, c: Value) -> Value {
    let r = run(s, c);
    assert_eq!(r["ok"], true, "{r}");
    r["result"].clone()
}

fn fails(s: &mut Session, c: Value, field: &str, has: &str) {
    let r = run(s, c);
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["field"], field, "{r}");
    assert!(r["error"].to_string().contains(has), "{r}");
}

fn faces(s: &Session, n: &str) -> usize {
    s.object(n).unwrap().mesh.num_faces()
}

#[test]
fn voxel_remesh_and_undo() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"c","size":1}));
    let r = ok(&mut s, json!({"op":"voxel_remesh","object":"c","voxel_size":0.1,"reply":"full"}));
    assert!(r["warnings"].to_string().contains("uv_unwrap") || r["warnings"].is_null(), "{r}");
    assert_eq!(faces(&s, "c"), 726);
    assert!(s.object("c").unwrap().mesh.boundary_loops().is_empty());
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(faces(&s, "c"), 6);
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(faces(&s, "c"), 726);
}

#[test]
fn voxel_remesh_refusals() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"c","size":1}));
    let c = |v: f32| json!({"op":"voxel_remesh","object":"c","voxel_size":v});
    fails(&mut s, c(0.0), "voxel_size", "> 0");
    fails(&mut s, c(-1.0), "voxel_size", "> 0");
    // 6e6 faces are over the default 200,000.
    fails(&mut s, c(0.001), "voxel_size", "budget_exceeded");
    ok(&mut s, json!({"op":"set_limits","max_faces":16_000_000,"max_total_faces":60_000_000}));
    fails(&mut s, c(0.0007), "voxel_size", "MiB");
    fails(
        &mut s,
        json!({"op":"voxel_remesh","object":"c","voxel_size":0.1,"adaptivity":2}),
        "adaptivity",
        "0..=1",
    );
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"g","nx":2,"ny":2}));
    fails(
        &mut s,
        json!({"op":"voxel_remesh","object":"g","voxel_size":0.1}),
        "voxel_size",
        "solidify",
    );
    assert_eq!(faces(&s, "c"), 6);
}

/// Shape keys are vertex layers, so they follow the new surface.
#[test]
fn shape_keys_survive_a_remesh() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"c","size":1}));
    ok(&mut s, json!({"op":"shape_key_add","object":"c","name":"up"}));
    ok(&mut s, json!({"op":"voxel_remesh","object":"c","voxel_size":0.2}));
    let o = s.object("c").unwrap();
    assert_eq!(
        crate::shape_keys::offsets(&o.mesh, "up").map(<[_]>::len),
        Some(o.mesh.vertex_slots())
    );
}

#[test]
fn skin_mesh_with_a_skeleton() {
    let mut s = Session::new();
    let c = json!({"op":"skin_mesh","name":"critter","points":[[0,0,0],[0,1,0],[0.6,1.6,0],[-0.6,1.6,0]],
        "edges":[[0,1],[1,2],[1,3]],"radius":0.15,"skeleton":"bones"});
    let r = ok(&mut s, c.clone());
    assert_eq!(r["created_objects"], json!(["critter"]), "{r}");
    let o = s.object("critter").unwrap();
    assert!(o.mesh.skin_weights().is_some());
    assert!(o.mesh.boundary_loops().is_empty());
    ok(&mut s, json!({"op":"pose","object":"critter","rotations":{"point_1":[0,0,30]}}));
    let r = run(&mut s, c.clone());
    assert_eq!(r["error"]["code"], "object_exists", "{r}");
    let mut d = c.clone();
    d["name"] = json!("other");
    fails(&mut s, d, "skeleton", "bones");
    ok(&mut s, json!({"op":"undo","steps":2}));
    ok(&mut s, c);
    fails(
        &mut s,
        json!({"op":"skin_mesh","points":[[0,0,0],[1,0,0]],"edges":[[0,2]]}),
        "edges",
        "does not exist",
    );
}

#[test]
fn live_stages() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"b","radius":1,"segments":32,"rings":16}));
    let base = faces(&s, "b");
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"b","modifiers":[
            {"type":"remesh","voxel_size":0.1},
            {"type":"decimate","ratio":0.25}
        ]}),
    );
    let info = s.object("b").unwrap().modifiers_info();
    assert!(info.stages.iter().all(|x| x.error.is_none()), "{:?}", info.stages);
    let (a, z) = (info.stages[0].faces, info.stages[1].faces);
    assert!(a > 1000 && z <= a / 2 + 1 && z > a / 3, "{a} {z}");
    // The cage is untouched and still editable.
    assert_eq!(faces(&s, "b"), base);
    ok(&mut s, json!({"op":"transform","object":"b","target":"object","scale":2}));
    let info = s.object("b").unwrap().modifiers_info();
    assert!(info.stages[0].faces > 3 * a);
    ok(&mut s, json!({"op":"apply_modifier","object":"b","index":0}));
    assert!(faces(&s, "b") > 3 * a);
}

#[test]
fn live_stage_refusals() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"c","size":1}));
    let add = |m: Value| json!({"op":"add_modifier","object":"c","modifier":m});
    for (m, field, has) in [
        (json!({"type":"remesh","voxel_size":0}), "modifier.voxel_size", "> 0"),
        (json!({"type":"remesh","voxel_size":0.1,"adaptivity":-1}), "modifier.adaptivity", "0..=1"),
        (json!({"type":"decimate"}), "modifier.ratio", "exactly one"),
        (json!({"type":"decimate","ratio":0.5,"triangles":4}), "modifier.ratio", "exactly one"),
        (json!({"type":"decimate","ratio":1.5}), "modifier.ratio", "(0, 1]"),
        (json!({"type":"skin","points":[]}), "modifier.points", "points"),
    ] {
        fails(&mut s, add(m), field, has);
    }
    // Too many faces: refused, or an error on the stage once it is live.
    let r = run(&mut s, add(json!({"type":"remesh","voxel_size":0.001})));
    assert_eq!(r["error"]["code"], "budget_exceeded", "{r}");
}

#[test]
fn skin_stage_joins_the_input() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"c","size":0.2,"center":[5,0,0]}));
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"c","modifiers":[
            {"type":"skin","points":[[0,0,0],[0,1,0],[1,2,0]],"radius":0.1,"even":false},
            {"type":"subdivide","levels":1}
        ]}),
    );
    let info = s.object("c").unwrap().modifiers_info();
    assert!(info.stages.iter().all(|x| x.error.is_none()), "{:?}", info.stages);
    assert_eq!(info.stages[0].faces, 6 + 10);
}
