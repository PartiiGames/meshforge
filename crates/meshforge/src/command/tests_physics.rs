//! Command tests for `set_physics`, `collider`, `joint` and their glTF
//! extras. Props and machines only.

use super::*;
#[cfg(feature = "boolean")]
use crate::physics::dot;
use crate::physics::Solid;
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

fn v3(v: &Value) -> [f64; 3] {
    std::array::from_fn(|k| v[k].as_f64().unwrap())
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol * b.abs().max(1.0)
}

#[cfg(feature = "boolean")]
/// Runs a batch file (a JSON array of commands) and returns each result.
fn batch(s: &mut Session, text: &str) -> Vec<Value> {
    let cmds: Vec<Value> = serde_json::from_str(text).unwrap();
    cmds.into_iter().map(|c| ok(s, c)).collect()
}

#[cfg(feature = "boolean")]
const GEARS: &str = include_str!("../../../../examples/physics/gear-train.json");
#[cfg(feature = "boolean")]
const ARM: &str = include_str!("../../../../examples/physics/robot-arm.json");

/// The extras of an exported GLB: node extras by node name, and the
/// scene's.
fn glb_extras(s: &mut Session) -> (Vec<(String, Value)>, Value, Vec<u8>) {
    let r = ok(s, json!({"op":"export_glb"}));
    let glb = base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&glb[20..20 + len]).unwrap();
    let nodes = doc["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n.get("extras").is_some())
        .map(|n| (n["name"].as_str().unwrap().to_string(), n["extras"].clone()))
        .collect();
    (nodes, doc["scenes"][0]["extras"].clone(), glb)
}

// ---------------------------------------------------------------------------
// Mass properties
// ---------------------------------------------------------------------------

#[test]
fn unit_cube_density_1000() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"set_physics","object":"c","density":1000}),
    );
    let p = &r["physics"];
    assert_eq!(p["body"], "dynamic");
    assert_eq!(p["mass"], 1000.0);
    assert_eq!(p["volume"], 1.0);
    let i = v3(&p["inertia_diagonal"]);
    for k in 0..3 {
        assert!(close(i[k], 1000.0 / 6.0, 1e-5), "{p}");
    }
    assert_eq!(v3(&p["center_of_mass"]), [0.0; 3]);
    // No colliders yet: a warning says how to add one.
    assert!(r["warnings"][0].as_str().unwrap().contains("collider"));
}

#[test]
fn cylinder_mass_and_inertia() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"c","radius":0.5,"height":2,"segments":128}),
    );
    let p = ok(
        &mut s,
        json!({"op":"set_physics","object":"c","density":1000}),
    )["physics"]
        .clone();
    let m = p["mass"].as_f64().unwrap();
    // The 128-gon's area is 0.04% under the circle's.
    assert!(
        close(m, std::f64::consts::PI * 0.25 * 2.0 * 1000.0, 1e-3),
        "{p}"
    );
    let i = v3(&p["inertia_diagonal"]);
    let mut is = i;
    is.sort_by(f64::total_cmp);
    let axial = 0.5 * m * 0.25;
    let perp = m * (3.0 * 0.25 + 4.0) / 12.0;
    assert!(close(is[0], axial, 2e-3), "{i:?} vs {axial}");
    assert!(
        close(is[1], perp, 2e-3) && close(is[2], perp, 2e-3),
        "{i:?} vs {perp}"
    );
}

#[test]
fn offset_part_center_of_mass() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":[1,2,3],"center":[2,3,4]}),
    );
    let p = ok(&mut s, json!({"op":"set_physics","object":"c","mass":12.5}))["physics"].clone();
    let c = v3(&p["center_of_mass"]);
    for (a, b) in c.iter().zip([2.0, 3.0, 4.0]) {
        assert!(close(*a, b, 1e-6), "{c:?}");
    }
    assert_eq!(p["mass"], 12.5);
    assert_eq!(p["density"], 2.08333);
    // An L-shaped prism: bar [0,2]x[0,1] + block [0,1]x[1,2], depth 1 (y).
    ok(
        &mut s,
        json!({"op":"loft","name":"l","sections":[
            {"points":[[0,0],[2,0],[2,1],[1,1],[1,2],[0,2]],"y":0},{"y":1}]}),
    );
    let p = ok(
        &mut s,
        json!({"op":"set_physics","object":"l","density":1000}),
    )["physics"]
        .clone();
    let c = v3(&p["center_of_mass"]);
    // x and z (loft's outline plane) at 2.5/3; y at 0.5.
    for (a, b) in c.iter().zip([2.5 / 3.0, 0.5, 2.5 / 3.0]) {
        assert!(close(*a, b, 1e-5), "{c:?}");
    }
    assert!(close(p["mass"].as_f64().unwrap(), 3000.0, 1e-6));
}

// ---------------------------------------------------------------------------
// Colliders
// ---------------------------------------------------------------------------

#[test]
fn auto_picks_box_capsule_and_hull() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box","size":[1,0.5,2]}),
    );
    let r = ok(&mut s, json!({"op":"collider","object":"box"}));
    let c = &r["physics"]["colliders"][0];
    assert_eq!(c["shape"], "box", "{r}");
    assert_eq!(c["fit"]["over"], 0.0);
    assert_eq!(c["fit"]["under"], 0.0);
    assert_eq!(v3(&c["half_extents"]), [0.5, 0.25, 1.0]);
    assert!(r["physics"]["chose"].as_str().unwrap().starts_with("box"));
    assert_eq!(r["physics"]["candidates"].as_array().unwrap().len(), 5);

    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"capsule","name":"cap","radius":0.25,"height":1.5,"segments":32,"rings":8}),
    );
    let r = ok(&mut s, json!({"op":"collider","object":"cap"}));
    let c = &r["physics"]["colliders"][0];
    assert_eq!(c["shape"], "capsule", "{r}");
    assert!(close(c["radius"].as_f64().unwrap(), 0.25, 1e-5));
    assert!(close(c["half_height"].as_f64().unwrap(), 0.5, 1e-5));
    // Along local Y = world Y: identity rotation.
    assert_eq!(c["rotation"], json!([0.0, 0.0, 0.0, 1.0]));

    // A wedge (triangular prism): no primitive fits, so a hull.
    ok(
        &mut s,
        json!({"op":"loft","name":"wedge","sections":[{"points":[[0,0],[1,0],[0,1]],"y":0},{"y":1}]}),
    );
    let r = ok(&mut s, json!({"op":"collider","object":"wedge"}));
    let c = &r["physics"]["colliders"][0];
    assert_eq!(c["shape"], "convex", "{r}");
    assert_eq!(c["vertices"], 6);
    assert_eq!(c["fit"]["over"], 0.0);
    assert_eq!(c["fit"]["under"], 0.0);
    assert!(r["physics"]["chose"]
        .as_str()
        .unwrap()
        .contains("no primitive"));
}

#[test]
fn decompose_l_shape_covers_it_with_two_hulls() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"loft","name":"l","sections":[
            {"points":[[0,0],[2,0],[2,1],[1,1],[1,2],[0,2]],"y":0},{"y":1}]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"collider","object":"l","shape":"decompose"}),
    );
    let cols = r["physics"]["colliders"].as_array().unwrap();
    assert!(cols.len() >= 2, "{r}");
    for c in cols {
        assert_eq!(c["shape"], "convex");
        assert_eq!(c["fit"]["under"], 0.0, "{r}");
    }
    // Every vertex is in some hull, and the hulls add up to the volume.
    let o = &s.objects[s.find("l").unwrap()];
    let p = o.physics.as_ref().unwrap();
    let solid = Solid::from_mesh(&o.mesh);
    let mut vol = 0.0;
    for c in &p.colliders {
        let physics_cmd::ColliderShape::Shape(crate::physics::fit::Shape::Convex(h)) = &c.shape
        else {
            panic!("hull")
        };
        vol += h.volume();
    }
    assert!(close(vol, 3.0, 1e-9), "{vol}");
    for v in &solid.pos {
        assert!(
            p.colliders.iter().any(|c| match &c.shape {
                physics_cmd::ColliderShape::Shape(crate::physics::fit::Shape::Convex(h)) =>
                    h.contains(*v, 1e-9),
                _ => false,
            }),
            "{v:?} uncovered"
        );
    }
    assert!(r["physics"]["chose"]
        .as_str()
        .unwrap()
        .starts_with("decompose"));
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[test]
fn trimesh_only_on_static_bodies() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    ok(
        &mut s,
        json!({"op":"set_physics","object":"c","body":"dynamic"}),
    );
    let e = err(
        &mut s,
        json!({"op":"collider","object":"c","shape":"trimesh"}),
    );
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "shape");
    assert!(e["hint"].as_str().unwrap().contains("decompose"), "{e}");
    // The other way round: a static trimesh body cannot turn dynamic.
    ok(
        &mut s,
        json!({"op":"set_physics","object":"c","body":"static"}),
    );
    ok(
        &mut s,
        json!({"op":"collider","object":"c","shape":"trimesh"}),
    );
    let e = err(
        &mut s,
        json!({"op":"set_physics","object":"c","body":"kinematic"}),
    );
    assert_eq!(e["field"], "body");
    assert!(e["hint"].as_str().unwrap().contains("decompose"), "{e}");
}

#[test]
fn density_on_an_open_mesh_is_an_error() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"sheet"}),
    );
    let e = err(
        &mut s,
        json!({"op":"set_physics","object":"sheet","density":500}),
    );
    assert_eq!(e["field"], "density");
    assert!(e["reason"].as_str().unwrap().contains("open"), "{e}");
    assert!(e["hint"].as_str().unwrap().contains("mass"), "{e}");
    // Mass is fine (centre of mass and inertia left to the engine).
    let r = ok(
        &mut s,
        json!({"op":"set_physics","object":"sheet","mass":2}),
    );
    assert_eq!(r["physics"]["mass"], 2.0);
    assert!(r["warnings"][0].as_str().unwrap().contains("open"));
    // Both mass and density: an error.
    let e = err(
        &mut s,
        json!({"op":"set_physics","object":"sheet","mass":1,"density":2}),
    );
    assert_eq!(e["field"], "density");
    // Decompose needs a closed mesh.
    let e = err(
        &mut s,
        json!({"op":"collider","object":"sheet","shape":"decompose"}),
    );
    assert!(e["hint"].as_str().unwrap().contains("convex"), "{e}");
    // An option of another shape.
    let e = err(
        &mut s,
        json!({"op":"collider","object":"sheet","shape":"box","max_hulls":3}),
    );
    assert_eq!(e["field"], "max_hulls");
}

#[test]
fn joint_errors_have_hints() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a"}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","center":[3,0,0]}),
    );
    // A cube is equally round every way: no axis.
    let e = err(
        &mut s,
        json!({"op":"joint","type":"hinge","a":"a","b":"b","anchor":"axis_of:b"}),
    );
    assert_eq!(e["field"], "anchor");
    assert!(e["reason"].as_str().unwrap().contains("axis_of:b"), "{e}");
    assert!(e["hint"].as_str().unwrap().contains("query"), "{e}");
    // A point anchor has no axis for "auto".
    let e = err(
        &mut s,
        json!({"op":"joint","type":"hinge","a":"a","b":"b","anchor":[1,0,0]}),
    );
    assert_eq!(e["field"], "axis");
    // Limits of another joint type.
    let e = err(
        &mut s,
        json!({"op":"joint","type":"hinge","a":"a","b":"b","anchor":[1,0,0],"axis":[0,1,0],"limits":{"min":0}}),
    );
    assert_eq!(e["field"], "limits.min");
    let e = err(
        &mut s,
        json!({"op":"joint","type":"ball","a":"a","b":"b","anchor":[1,0,0],"motor":{"speed_dps":1}}),
    );
    assert_eq!(e["field"], "motor");
    let e = err(&mut s, json!({"op":"joint","type":"fixed","a":"a","b":"a"}));
    assert_eq!(e["field"], "b");
    let e = err(
        &mut s,
        json!({"op":"joint","type":"hinge","a":"a","b":"b","anchor":"middle_of:b"}),
    );
    assert!(e["hint"].as_str().unwrap().contains("axis_of"), "{e}");
    // A point plus an axis is fine; a fixed joint needs neither.
    let r = ok(
        &mut s,
        json!({"op":"joint","type":"hinge","a":"a","b":"b","anchor":[1,0,0],"axis":[0,2,0]}),
    );
    assert_eq!(v3(&r["physics"]["joint"]["axis"]), [0.0, 1.0, 0.0]);
    assert!(
        r["warnings"][0].as_str().unwrap().contains("dynamic"),
        "{r}"
    );
    let r = ok(
        &mut s,
        json!({"op":"joint","type":"fixed","a":"a","b":"b","name":"weld"}),
    );
    assert_eq!(v3(&r["physics"]["joint"]["anchor"]), [3.0, 0.0, 0.0]);
}

// ---------------------------------------------------------------------------
// Machines: joints from geometry
// ---------------------------------------------------------------------------

#[cfg(feature = "boolean")]
/// Joint `name`'s anchor and axis, as stored.
fn joint(s: &Session, name: &str) -> ([f64; 3], [f64; 3], String) {
    for o in &s.objects {
        if let Some(p) = &o.physics {
            if let Some(j) = p.joints.iter().find(|j| j.name == name) {
                return (j.anchor, j.axis, j.found.clone());
            }
        }
    }
    panic!("no joint {name}")
}

#[cfg(feature = "boolean")]
fn com(s: &Session, name: &str) -> [f64; 3] {
    let o = &s.objects[s.find(name).unwrap()];
    o.physics
        .as_ref()
        .unwrap()
        .props
        .as_ref()
        .unwrap()
        .center_of_mass
}

#[cfg(feature = "boolean")]
fn line_dist(p: [f64; 3], d: [f64; 3], q: [f64; 3]) -> f64 {
    let w = crate::physics::sub(q, p);
    crate::physics::len(crate::physics::cross(w, d))
}

#[cfg(feature = "boolean")]
#[test]
fn gear_train_hinges_from_each_gears_axis() {
    let mut s = Session::new();
    let res = batch(&mut s, GEARS);
    let last = res.last().unwrap();
    assert_eq!(last["physics"]["joint"]["type"], "hinge");
    let (p24, d24, f24) = joint(&s, "frame_gear24");
    let (p15, d15, f15) = joint(&s, "frame_gear15");
    assert!(
        f24.starts_with("axis_of:gear24: its symmetry axis (inertia"),
        "{f24}"
    );
    assert!(
        f15.starts_with("axis_of:gear15: its symmetry axis (inertia"),
        "{f15}"
    );
    // Parallel, along +Z (the gears were turned 90 degrees about X)...
    assert!(dot(d24, d15) > 1.0 - 1e-9, "{d24:?} {d15:?}");
    assert!(d24[2] > 1.0 - 1e-9, "{d24:?}");
    // ...and through each gear's centre (centre of mass and the bore).
    for (p, d, g, c) in [
        (p24, d24, "gear24", [1.5, 0.75]),
        (p15, d15, "gear15", [2.03, 0.75]),
    ] {
        assert!(line_dist(p, d, com(&s, g)) < 1e-6, "{g}");
        assert!(line_dist(p, d, [c[0], c[1], -0.4]) < 1e-4, "{g}: {p:?}");
    }
    // The pivot search finds the same axes from the frame's axles in the
    // gears' bores.
    let r = ok(
        &mut s,
        json!({"op":"joint","type":"hinge","a":"frame","b":"gear24","name":"pivot24"}),
    );
    let j = &r["physics"]["joint"];
    assert!(
        j["found"]
            .as_str()
            .unwrap()
            .starts_with("pivot: the shared axis"),
        "{j}"
    );
    let (pp, dp, _) = joint(&s, "pivot24");
    assert!(dot(dp, d24) > 1.0 - 1e-6);
    assert!(line_dist(p24, d24, pp) < 1e-4);
    // hole_of names the bore.
    let r = ok(
        &mut s,
        json!({"op":"joint","type":"hinge","a":"frame","b":"gear15","name":"hole15","anchor":"hole_of:gear15"}),
    );
    let (ph, dh, _) = joint(&s, "hole15");
    assert!(dot(dh, d15) > 1.0 - 1e-6, "{r}");
    assert!(line_dist(p15, d15, ph) < 1e-4);
    // The motor and the exported extras.
    let (nodes, scene, _) = glb_extras(&mut s);
    let joints = scene["physics"]["joints"].as_array().unwrap();
    let j = joints.iter().find(|j| j["name"] == "frame_gear24").unwrap();
    assert_eq!(j["drives"][0]["type"], "angular");
    assert!(close(
        j["drives"][0]["velocityTarget"].as_f64().unwrap(),
        90f64.to_radians(),
        1e-12
    ));
    assert_eq!(j["limits"][0]["linearAxes"], json!([0, 1, 2]));
    let gear = &nodes.iter().find(|n| n.0 == "gear24").unwrap().1["physics"];
    assert_eq!(gear["body"], "dynamic");
    assert_eq!(gear["motion"]["isKinematic"], false);
    assert_eq!(gear["colliders"][0]["geometry"]["convexHull"], true);
    assert_eq!(
        gear["collisionFilter"]["collisionSystems"],
        json!(["gears"])
    );
    let frame = &nodes.iter().find(|n| n.0 == "frame").unwrap().1["physics"];
    assert!(frame.get("motion").is_none(), "static: no motion");
    assert_eq!(frame["colliders"][0]["geometry"]["convexHull"], false);
}

#[cfg(feature = "boolean")]
#[test]
fn robot_arm_pivots_from_cylinders() {
    let mut s = Session::new();
    batch(&mut s, ARM);
    let expect = [
        ("waist", [0.0, 1.0, 0.0], [0.0, 0.0, 0.0]),
        ("shoulder", [0.0, 0.0, 1.0], [0.0, 0.74, 0.0]),
        ("elbow", [0.0, 0.0, 1.0], [0.0, 1.3, 0.0]),
        ("wrist", [1.0, 0.0, 0.0], [0.55, 1.3, 0.0]),
    ];
    for (name, axis, through) in expect {
        let (p, d, found) = joint(&s, name);
        assert!(dot(d, axis) > 1.0 - 1e-6, "{name}: {d:?} ({found})");
        assert!(line_dist(p, d, through) < 1e-4, "{name}: {p:?} ({found})");
        assert!(found.starts_with("pivot"), "{name}: {found}");
    }
    let q = ok(
        &mut s,
        json!({"op":"query","object":"arm","include":["physics"]}),
    );
    let ph = &q["query"]["physics"];
    assert_eq!(ph["joints"].as_array().unwrap().len(), 2, "{ph}");
    assert_eq!(ph["joints"][0]["limits"]["min_deg"], -90.0);
    assert!(ph["round"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["kind"] == "shaft"));
    // The gripper (cylinder, palm, two fingers) needs several hulls.
    let g = ok(
        &mut s,
        json!({"op":"query","object":"gripper","include":["physics"]}),
    );
    assert!(
        g["query"]["physics"]["colliders"].as_array().unwrap().len() >= 2,
        "{g}"
    );
    // Undo takes the last joint off again.
    ok(&mut s, json!({"op":"undo"}));
    let q = ok(
        &mut s,
        json!({"op":"query","object":"gripper","include":["physics"]}),
    );
    assert!(q["query"]["physics"].get("joints").is_none(), "{q}");
}

// ---------------------------------------------------------------------------
// Round trip
// ---------------------------------------------------------------------------

#[cfg(feature = "boolean")]
#[test]
fn export_import_keeps_the_extras() {
    let mut s = Session::new();
    batch(&mut s, GEARS);
    ok(
        &mut s,
        json!({"op":"collider","object":"gear15","shape":"decompose","max_hulls":3}),
    );
    ok(
        &mut s,
        json!({"op":"set_physics","object":"gear15","restitution":0.2}),
    );
    let (nodes, scene, glb) = glb_extras(&mut s);
    assert_eq!(nodes.len(), 3);
    let mut t = Session::new();
    let r = ok(
        &mut t,
        json!({"op":"import_gltf","data":base64::encode(&glb)}),
    );
    // Collider hulls are not imported as objects.
    let mut made: Vec<&str> = r["created_objects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    made.sort_unstable();
    assert_eq!(made, ["frame", "gear15", "gear24"], "{r}");
    let (nodes2, scene2, _) = glb_extras(&mut t);
    assert_eq!(nodes, nodes2);
    assert_eq!(scene, scene2);
    // And the import reads them: same mass and joints in query.
    let a = ok(
        &mut s,
        json!({"op":"query","object":"gear15","include":["physics"]}),
    );
    let b = ok(
        &mut t,
        json!({"op":"query","object":"gear15","include":["physics"]}),
    );
    for k in [
        "body",
        "mass",
        "center_of_mass",
        "inertia_diagonal",
        "joints",
        "colliders",
    ] {
        assert_eq!(a["query"]["physics"][k], b["query"]["physics"][k], "{k}");
    }
}

#[test]
fn stale_physics_is_reported() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    ok(
        &mut s,
        json!({"op":"set_physics","object":"c","density":10}),
    );
    ok(&mut s, json!({"op":"collider","object":"c","shape":"box"}));
    ok(
        &mut s,
        json!({"op":"transform","object":"c","target":"object","scale":2}),
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"c","include":["physics"]}),
    );
    assert_eq!(q["query"]["physics"]["stale"], json!(["mass", "colliders"]));
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert_eq!(r["warnings"].as_array().unwrap().len(), 2, "{r}");
    // clear removes it all.
    let r = ok(
        &mut s,
        json!({"op":"set_physics","object":"c","clear":true}),
    );
    assert_eq!(r["physics"]["cleared"], true);
    let (nodes, scene, _) = glb_extras(&mut s);
    assert!(nodes.is_empty());
    assert!(scene.is_null());
}

#[test]
fn rename_carries_joints_and_undo_restores_them() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"base"}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"wheel","center":[0,1,0]}),
    );
    ok(&mut s, json!({"op":"set_physics","object":"wheel"}));
    ok(
        &mut s,
        json!({"op":"joint","type":"hinge","a":"base","b":"wheel","anchor":"axis_of:wheel"}),
    );
    ok(
        &mut s,
        json!({"op":"rename_object","object":"base","name":"stand"}),
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"wheel","include":["physics"]}),
    );
    assert_eq!(q["query"]["physics"]["joints"][0]["a"], "stand", "{q}");
    let (_, scene, _) = glb_extras(&mut s);
    assert_eq!(scene["physics"]["joints"][0]["a"], "stand");
    ok(&mut s, json!({"op":"undo"}));
    let q = ok(
        &mut s,
        json!({"op":"query","object":"wheel","include":["physics"]}),
    );
    assert_eq!(q["query"]["physics"]["joints"][0]["a"], "base", "{q}");
    ok(&mut s, json!({"op":"redo"}));
    let q = ok(
        &mut s,
        json!({"op":"query","object":"wheel","include":["physics"]}),
    );
    assert_eq!(q["query"]["physics"]["joints"][0]["a"], "stand", "{q}");
}
