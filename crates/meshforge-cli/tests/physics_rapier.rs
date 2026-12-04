//! Exported physics extras are valid for Rapier (the engine Partii pins):
//! build the gear train and the robot arm of `examples/physics/` with the
//! JSON API, export a GLB, load its `extras.physics` into a Rapier world
//! (bodies, mass properties, colliders, joints) the way a game would, and
//! step it. Also a CLI round trip: `meshforge apply` writes the GLB, a
//! second run reads it back with `--in` and the extras come out the same.
//! Content: machines only.

use meshforge::command::Session;
use meshforge::io::gltf;
use rapier3d::na::{Quaternion, UnitQuaternion};
use rapier3d::prelude::*;
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

const GEARS: &str = include_str!("../../../examples/physics/gear-train.json");
const ARM: &str = include_str!("../../../examples/physics/robot-arm.json");

fn build(batch: &str) -> (Session, Vec<u8>) {
    let mut s = Session::new();
    let r: Value = serde_json::from_str(&s.apply_json(batch)).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    let r: Value =
        serde_json::from_str(&s.apply_json(r#"{"op":"export_glb","reply":"full"}"#)).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    let glb = b64(r["result"]["glb_base64"].as_str().unwrap());
    (s, glb)
}

fn b64(s: &str) -> Vec<u8> {
    let val = |c: u8| -> u32 {
        match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("base64"),
        }
    };
    let b: Vec<u8> = s.bytes().filter(|&c| c != b'=').collect();
    let mut out = Vec::new();
    for ch in b.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in ch.iter().enumerate() {
            n |= val(c) << (18 - 6 * i);
        }
        let k = ch.len() - 1;
        for i in 0..k {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    out
}

fn doc(glb: &[u8]) -> Value {
    let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&glb[20..20 + len]).unwrap()
}

fn f(v: &Value) -> f32 {
    v.as_f64().unwrap() as f32
}

fn vec3(v: &Value) -> Vector<Real> {
    vector![f(&v[0]), f(&v[1]), f(&v[2])]
}

fn quat(v: &Value) -> UnitQuaternion<Real> {
    UnitQuaternion::from_quaternion(Quaternion::new(f(&v[3]), f(&v[0]), f(&v[1]), f(&v[2])))
}

/// (name, body a, body b, anchor, axis) of one joint.
type JointInfo = (
    String,
    RigidBodyHandle,
    RigidBodyHandle,
    Point<Real>,
    Vector<Real>,
);

struct World {
    bodies: RigidBodySet,
    colliders: ColliderSet,
    joints: ImpulseJointSet,
    multibody: MultibodyJointSet,
    pipeline: PhysicsPipeline,
    islands: IslandManager,
    broad: DefaultBroadPhase,
    narrow: NarrowPhase,
    ccd: CCDSolver,
    params: IntegrationParameters,
    /// Body per glTF node (by node name).
    handles: Vec<(String, RigidBodyHandle)>,
    /// (name, a, b, anchor, axis) per joint.
    joint_list: Vec<JointInfo>,
}

impl World {
    fn body(&self, name: &str) -> &RigidBody {
        let h = self.handles.iter().find(|(n, _)| n == name).unwrap().1;
        &self.bodies[h]
    }

    fn step(&mut self, n: usize) {
        for _ in 0..n {
            self.pipeline.step(
                &vector![0.0, -9.81, 0.0],
                &self.params,
                &mut self.islands,
                &mut self.broad,
                &mut self.narrow,
                &mut self.bodies,
                &mut self.colliders,
                &mut self.joints,
                &mut self.multibody,
                &mut self.ccd,
                None,
                &(),
                &(),
            );
        }
    }

    fn assert_finite(&self) {
        for (n, h) in &self.handles {
            let b = &self.bodies[*h];
            let p = b.position();
            let ok = p.translation.vector.iter().all(|x| x.is_finite())
                && p.rotation.coords.iter().all(|x| x.is_finite())
                && b.linvel().iter().all(|x| x.is_finite())
                && b.angvel().iter().all(|x| x.is_finite());
            assert!(ok, "{n} is not finite: {p:?}");
        }
    }
}

/// Loads `extras.physics` into a Rapier world, as a game would.
fn load(glb: &[u8]) -> World {
    let d = doc(glb);
    let mut w = World {
        bodies: RigidBodySet::new(),
        colliders: ColliderSet::new(),
        joints: ImpulseJointSet::new(),
        multibody: MultibodyJointSet::new(),
        pipeline: PhysicsPipeline::new(),
        islands: IslandManager::new(),
        broad: DefaultBroadPhase::new(),
        narrow: NarrowPhase::new(),
        ccd: CCDSolver::new(),
        params: IntegrationParameters::default(),
        handles: Vec::new(),
        joint_list: Vec::new(),
    };
    // Collision groups: one bit per group name.
    let mut groups: Vec<String> = Vec::new();
    for n in d["nodes"].as_array().unwrap() {
        let f = &n["extras"]["physics"]["collisionFilter"];
        for g in f["collisionSystems"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(f["collideWithSystems"].as_array().into_iter().flatten())
        {
            let g = g.as_str().unwrap().to_string();
            if !groups.contains(&g) {
                groups.push(g);
            }
        }
    }
    let bits = |list: &Value| -> Group {
        let mut g = Group::empty();
        for x in list.as_array().into_iter().flatten() {
            let i = groups
                .iter()
                .position(|n| n == x.as_str().unwrap())
                .unwrap();
            g |= Group::from_bits_truncate(1 << i);
        }
        g
    };
    let mut node_handle: Vec<Option<RigidBodyHandle>> =
        vec![None; d["nodes"].as_array().unwrap().len()];
    for (ni, n) in d["nodes"].as_array().unwrap().iter().enumerate() {
        let Some(p) = n["extras"].get("physics") else {
            continue;
        };
        assert_eq!(p["v"], 1);
        let mut rb = match p["body"].as_str().unwrap() {
            "dynamic" => RigidBodyBuilder::dynamic(),
            "kinematic" => RigidBodyBuilder::kinematic_position_based(),
            _ => RigidBodyBuilder::fixed(),
        };
        if let Some(m) = p.get("motion") {
            assert_eq!(m["isKinematic"], p["body"] == "kinematic");
            let mp = MassProperties::with_principal_inertia_frame(
                vec3(&m["centerOfMass"]).into(),
                f(&m["mass"]),
                vec3(&m["inertiaDiagonal"]),
                quat(&m["inertiaOrientation"]),
            );
            rb = rb.additional_mass_properties(mp);
        }
        let h = w.bodies.insert(rb.build());
        node_handle[ni] = Some(h);
        w.handles.push((n["name"].as_str().unwrap().to_string(), h));
        let groups = match p.get("collisionFilter") {
            Some(f) => InteractionGroups::new(
                bits(&f["collisionSystems"]),
                if f.get("collideWithSystems").is_some() {
                    bits(&f["collideWithSystems"])
                } else {
                    Group::ALL
                },
            ),
            None => InteractionGroups::all(),
        };
        for c in p["colliders"].as_array().unwrap() {
            let r = &c["rapier"];
            let g = &c["geometry"];
            let b = match r["shape"].as_str().unwrap() {
                "cuboid" => {
                    let h = vec3(&r["halfExtents"]);
                    ColliderBuilder::cuboid(h.x, h.y, h.z)
                }
                "ball" => ColliderBuilder::ball(f(&r["radius"])),
                "capsule_y" => ColliderBuilder::capsule_y(f(&r["halfHeight"]), f(&r["radius"])),
                "cylinder" => ColliderBuilder::cylinder(f(&r["halfHeight"]), f(&r["radius"])),
                "convex_hull" | "trimesh" => {
                    let mi = g["mesh"].as_u64().unwrap() as usize;
                    let (pos, idx) = gltf::read_mesh_triangles(glb, mi).unwrap();
                    let pts: Vec<Point<Real>> =
                        pos.iter().map(|p| point![p[0], p[1], p[2]]).collect();
                    if r["shape"] == "trimesh" {
                        assert_eq!(p["body"], "static", "trimesh only on static bodies");
                        let tris: Vec<[u32; 3]> =
                            idx.chunks(3).map(|t| [t[0], t[1], t[2]]).collect();
                        ColliderBuilder::trimesh(pts, tris)
                    } else {
                        assert_eq!(g["convexHull"], true);
                        ColliderBuilder::convex_hull(&pts).expect("valid hull")
                    }
                }
                s => panic!("unknown shape {s}"),
            };
            let mut b = b.density(0.0).collision_groups(groups);
            if let Some(t) = c.get("translation") {
                b = b.position(Isometry::from_parts(vec3(t).into(), quat(&c["rotation"])));
            }
            if let Some(m) = p.get("physicsMaterial") {
                if let Some(x) = m.get("dynamicFriction") {
                    b = b.friction(f(x));
                }
                if let Some(x) = m.get("restitution") {
                    b = b.restitution(f(x));
                }
            }
            w.colliders.insert_with_parent(b.build(), h, &mut w.bodies);
        }
    }
    for j in d["scenes"][0]["extras"]["physics"]["joints"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let a = node_handle[j["node"].as_u64().unwrap() as usize].unwrap();
        let b = node_handle[j["connectedNode"].as_u64().unwrap() as usize].unwrap();
        let anchor: Point<Real> = vec3(&j["anchor"]).into();
        let axis = vec3(&j["axis"]);
        let ua = UnitVector::new_normalize(axis);
        // Bodies sit at the origin (meshforge nodes are untransformed), so
        // the anchor is the same in both bodies' frames.
        let collide = j["enableCollision"].as_bool().unwrap();
        let joint: GenericJoint = match j["type"].as_str().unwrap() {
            "hinge" => {
                let mut jb = RevoluteJointBuilder::new(ua)
                    .local_anchor1(anchor)
                    .local_anchor2(anchor)
                    .contacts_enabled(collide);
                for l in j["limits"].as_array().unwrap() {
                    if l["angularAxes"] == json!([0]) {
                        jb = jb.limits([f(&l["min"]), f(&l["max"])]);
                    }
                }
                if let Some(d) = j["drives"].get(0) {
                    assert_eq!(d["type"], "angular");
                    jb = jb.motor_velocity(f(&d["velocityTarget"]), f(&d["damping"]));
                    if let Some(m) = d.get("maxForce") {
                        jb = jb.motor_max_force(f(m));
                    }
                }
                jb.into()
            }
            "fixed" => FixedJointBuilder::new()
                .local_anchor1(anchor)
                .local_anchor2(anchor)
                .contacts_enabled(collide)
                .into(),
            "slider" => PrismaticJointBuilder::new(ua)
                .local_anchor1(anchor)
                .local_anchor2(anchor)
                .contacts_enabled(collide)
                .into(),
            _ => SphericalJointBuilder::new()
                .local_anchor1(anchor)
                .local_anchor2(anchor)
                .contacts_enabled(collide)
                .into(),
        };
        w.joints.insert(a, b, joint, true);
        w.joint_list
            .push((j["name"].as_str().unwrap().to_string(), a, b, anchor, axis));
    }
    w
}

#[test]
fn gear_train_turns_about_its_hinge_in_rapier() {
    let (_s, glb) = build(GEARS);
    let mut w = load(&glb);
    assert_eq!(w.handles.len(), 3);
    assert_eq!(w.joint_list.len(), 2);
    // Rapier applies mass properties on the first step.
    w.step(1);
    let c0 = *w.body("gear24").center_of_mass();
    let m = w.body("gear24").mass();
    assert!(m > 150.0 && m < 250.0, "steel gear mass {m}");
    w.step(89);
    w.assert_finite();
    let g = w.body("gear24");
    let axis = w
        .joint_list
        .iter()
        .find(|j| j.0 == "frame_gear24")
        .unwrap()
        .4
        .normalize();
    let om = *g.angvel();
    // Turning at the motor's 90 deg/s about the hinge axis, nothing else.
    let along = om.dot(&axis);
    assert!(
        (along - std::f32::consts::FRAC_PI_2).abs() < 0.1,
        "spin {along} rad/s, {om:?}"
    );
    assert!((om - axis * along).norm() < 1e-2, "wobble {om:?}");
    // It turned (about 2.3 rad in 1.5 s) and its centre stayed on the axle.
    let turned = g.rotation().angle();
    assert!(turned > 1.5, "turned {turned} rad");
    assert!(
        (g.center_of_mass() - c0).norm() < 2e-3,
        "drift {:?}",
        g.center_of_mass() - c0
    );
    // The other gear hangs on its hinge (gears do not collide with each
    // other: groups) and stays put.
    let g15 = w.body("gear15");
    assert!(g15.linvel().norm() < 1e-2, "{:?}", g15.linvel());
}

#[test]
fn robot_arm_holds_together_in_rapier() {
    let (_s, glb) = build(ARM);
    let mut w = load(&glb);
    assert_eq!(w.joint_list.len(), 4);
    w.step(120);
    w.assert_finite();
    // Every joint's anchor is where both bodies say it is.
    for (name, a, b, anchor, _) in &w.joint_list {
        let pa = w.bodies[*a].position() * anchor;
        let pb = w.bodies[*b].position() * anchor;
        assert!((pa - pb).norm() < 1e-2, "{name}: {pa:?} vs {pb:?}");
    }
    // The arm fell forward or back on its shoulder, within the joint limit.
    let arm = w.body("arm");
    let turned = arm.rotation().angle();
    assert!(
        turned <= std::f32::consts::FRAC_PI_2 + 0.05,
        "shoulder {turned} rad"
    );
}

const BIN: &str = env!("CARGO_BIN_EXE_meshforge");

fn cli(dir: &std::path::Path, args: &[&str]) -> Value {
    let mut c = Command::new(BIN);
    c.args(args)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped());
    let mut child = c.spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"").unwrap();
    let o = child.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(
        o.status.success(),
        "{out}\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    serde_json::from_str(out.trim()).unwrap()
}

#[test]
fn cli_round_trip_keeps_physics() {
    let d = std::env::temp_dir().join(format!("meshforge-physics-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("gears.json"), GEARS).unwrap();
    cli(&d, &["apply", "gears.json", "-o", "gears.glb"]);
    let a = std::fs::read(d.join("gears.glb")).unwrap();
    // Read it back and write it again: the same extras.
    let q = cli(
        &d,
        &[
            "apply",
            "-e",
            r#"{"op":"query","object":"gear24","include":["physics"]}"#,
            "--in",
            "gears.glb",
            "-o",
            "again.glb",
        ],
    );
    let ph = &q["result"]["query"]["physics"];
    assert_eq!(ph["body"], "dynamic", "{q}");
    assert_eq!(ph["joints"][0]["name"], "frame_gear24");
    let b = std::fs::read(d.join("again.glb")).unwrap();
    let (da, db) = (doc(&a), doc(&b));
    let extras = |d: &Value| -> Vec<Value> {
        d["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["extras"].clone())
            .collect()
    };
    assert_eq!(extras(&da), extras(&db));
    assert_eq!(da["scenes"][0]["extras"], db["scenes"][0]["extras"]);
    // Collider hulls stay meshes no node draws.
    assert_eq!(
        da["meshes"].as_array().unwrap().len(),
        db["meshes"].as_array().unwrap().len()
    );
    let _ = std::fs::remove_dir_all(&d);
}
