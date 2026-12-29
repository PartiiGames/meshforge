//! Rig constraints through the command API: `constraint_add`,
//! `constraint_set`, `constraint_remove`, `constraint_bake`. A robot arm
//! (a bar on a straight chain of joints), nothing human.

use super::*;
use serde_json::Value;
use std::collections::BTreeMap;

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

/// Joints up +Y one apart (`base`, `upper`, `lower`, `hand`), and two
/// controls under `base` beside the chain; a cube weighted to `hand`.
fn arm() -> Session {
    arm_with(json!([]))
}

/// The same with more joints.
fn arm_with(more: Value) -> Session {
    let mut s = Session::new();
    let mut joints = json!([
        {"name":"base","head":[0,0,0]},
        {"name":"upper","parent":"base","head":[0,1,0]},
        {"name":"lower","parent":"upper","head":[0,2,0]},
        {"name":"hand","parent":"lower","head":[0,3,0]},
        {"name":"ctrl","parent":"base","head":[2,1,0]},
        {"name":"aim","parent":"base","head":[0,1,3]}
    ]);
    let list = joints.as_array_mut().unwrap();
    list.extend(more.as_array().unwrap().iter().cloned());
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"rig","joints":joints}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"arm","size":0.5,"center":[0,3,0]}),
    );
    ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"arm","skeleton":"rig","group":"hand","weight":1}),
    );
    s
}

fn add(s: &mut Session, joint: &str, c: Value) -> Value {
    ok(
        s,
        json!({"op":"constraint_add","object":"arm","joint":joint,"constraint":c}),
    )
}

fn joint(r: &Value, name: &str) -> [f64; 3] {
    let p = &r["constraints"]["joints"][name];
    std::array::from_fn(|k| p[k].as_f64().unwrap_or_else(|| panic!("{name}: {r}")))
}

fn near(a: [f64; 3], b: [f64; 3], eps: f64) {
    assert!((0..3).all(|k| (a[k] - b[k]).abs() < eps), "{a:?} != {b:?}");
}

fn centre(s: &Session, name: &str) -> [f64; 3] {
    mean(s.display_mesh(name).unwrap().positions())
}

fn mean(p: &[Point3]) -> [f64; 3] {
    std::array::from_fn(|k| p.iter().map(|q| q[k] as f64).sum::<f64>() / p.len() as f64)
}

#[test]
fn ik_moves_the_shown_mesh_and_undoes() {
    let mut s = arm();
    let r = add(
        &mut s,
        "hand",
        json!({"type":"ik","target":[1,2,0],"pole":[0,3,0]}),
    );
    assert_eq!(r["constraints"]["list"][0]["name"], "ik_hand");
    assert_eq!(r["changed_objects"], json!(["arm"]));
    near(joint(&r, "hand"), [1.0, 2.0, 0.0], 1e-5);
    // Law of cosines: two unit bones over sqrt(2) meet at a right angle,
    // on the pole's side.
    near(joint(&r, "upper"), [0.0, 1.0, 0.0], 1e-5);
    near(joint(&r, "lower"), [0.0, 2.0, 0.0], 1e-5);
    near(centre(&s, "arm"), [1.0, 2.0, 0.0], 1e-4);
    // The stored mesh is untouched.
    assert_eq!(
        s.object("arm")
            .unwrap()
            .mesh
            .bounding_box()
            .unwrap()
            .center(),
        [0.0, 3.0, 0.0]
    );
    let q = ok(&mut s, json!({"op":"query","object":"arm"}))["query"].clone();
    assert_eq!(q["constraints"]["order"], json!(["ik_hand"]));

    let r = ok(
        &mut s,
        json!({"op":"constraint_set","object":"arm","name":"ik_hand","set":{"influence":0}}),
    );
    near(joint(&r, "hand"), [0.0, 3.0, 0.0], 1e-6);
    ok(&mut s, json!({"op":"undo"}));
    near(centre(&s, "arm"), [1.0, 2.0, 0.0], 1e-4);
    ok(&mut s, json!({"op":"undo"}));
    near(centre(&s, "arm"), [0.0, 3.0, 0.0], 1e-6);
    ok(&mut s, json!({"op":"redo"}));
    near(centre(&s, "arm"), [1.0, 2.0, 0.0], 1e-4);
    ok(
        &mut s,
        json!({"op":"constraint_remove","object":"arm","name":"ik_hand"}),
    );
    near(centre(&s, "arm"), [0.0, 3.0, 0.0], 1e-6);
    assert!(s.object("arm").unwrap().pose.is_none());
}

#[test]
fn unreachable_target_is_straight_and_says_so() {
    let mut s = arm();
    let r = add(&mut s, "hand", json!({"type":"ik","target":[10,1,0]}));
    near(joint(&r, "hand"), [2.0, 1.0, 0.0], 1e-5);
    near(joint(&r, "lower"), [1.0, 1.0, 0.0], 1e-5);
    let d = r["constraints"]["list"][0]["distance"].as_f64().unwrap();
    assert!((d - 8.0).abs() < 1e-4, "{d}");
    assert!(
        r["warnings"][0]
            .as_str()
            .unwrap()
            .contains("short of its target"),
        "{r}"
    );
    // Stretching reaches it.
    let r = ok(
        &mut s,
        json!({"op":"constraint_set","object":"arm","name":"ik_hand","set":{"max_stretch":10}}),
    );
    near(joint(&r, "hand"), [10.0, 1.0, 0.0], 1e-4);
    assert!(r["warnings"].is_null() || r["warnings"] == json!([]), "{r}");
}

/// Two straight arms along +X and -X bend to opposite sides without a
/// pole, and the reply says so; with one, a bend, limits or a single joint
/// there is nothing to say.
#[test]
fn a_straight_limb_without_a_pole_gets_a_warning() {
    let arms = |bend: f64| {
        json!([
            {"name":"up_l","parent":"base","head":[1,1,0]},
            {"name":"low_l","parent":"up_l","head":[2,1,bend]},
            {"name":"hand_l","parent":"low_l","head":[3,1,0]},
            {"name":"up_r","parent":"base","head":[-1,1,0]},
            {"name":"low_r","parent":"up_r","head":[-2,1,bend]},
            {"name":"hand_r","parent":"low_r","head":[-3,1,0]}
        ])
    };
    let warned = |r: &Value| {
        let w = r["warnings"].as_array().cloned().unwrap_or_default();
        let w: Vec<_> = w.iter().map(|w| w.as_str().unwrap().to_string()).collect();
        assert!(w.iter().all(|w| w.contains("\"pole\"")), "{r}");
        w.len()
    };
    let mut s = arm_with(arms(0.0));
    let r = add(&mut s, "hand_l", json!({"type":"ik","target":[2.2,1,0]}));
    assert_eq!(warned(&r), 1, "{r}");
    assert!(
        r["warnings"][0].as_str().unwrap().contains("'ik_hand_l'"),
        "{r}"
    );
    let r = add(&mut s, "hand_r", json!({"type":"ik","target":[-2.2,1,0]}));
    assert_eq!(warned(&r), 1, "only the new one: {r}");
    let (l, x) = (joint(&r, "low_l"), joint(&r, "low_r"));
    assert!(
        l[2].abs() > 0.5 && (l[2] + x[2]).abs() < 1e-5,
        "{l:?} {x:?}"
    );
    // A pole for both: no more warnings, and one side.
    for (n, z) in [("ik_hand_l", 3), ("ik_hand_r", 3)] {
        let r = ok(
            &mut s,
            json!({"op":"constraint_set","object":"arm","name":n,"set":{"pole":[0,1,z]}}),
        );
        assert_eq!(warned(&r), 0, "{r}");
    }
    let r = ok(&mut s, json!({"op":"query","object":"arm"}))["query"].clone();
    assert!(
        joint(&r, "low_l")[2] > 0.5 && joint(&r, "low_r")[2] > 0.5,
        "{r}"
    );

    // One joint cannot bend; a longer chain can.
    let mut s = arm_with(arms(0.0));
    let one = json!({"type":"ik","target":[2,2,0],"chain_length":1});
    assert_eq!(warned(&add(&mut s, "hand_l", one)), 0);
    let longer = json!({"op":"constraint_set","object":"arm","name":"ik_hand_l","set":{"chain_length":2},"rename":"reach"});
    let r = ok(&mut s, longer);
    assert_eq!(warned(&r), 1);
    assert!(
        r["warnings"][0].as_str().unwrap().contains("'reach'"),
        "{r}"
    );
    // Said once, not with every change.
    let r = ok(
        &mut s,
        json!({"op":"constraint_set","object":"arm","name":"reach","set":{"target":[2.5,1,0]}}),
    );
    assert_eq!(warned(&r), 0, "{r}");
    // Limits say which way.
    let hinge = json!({"type":"ik","target":[-2.2,1,0],"limits":{"low_r":{"x":[0,0],"y":[0,150],"z":[0,0]}}});
    assert_eq!(warned(&add(&mut s, "hand_r", hinge)), 0);
    // A bent limb keeps its own side.
    let mut s = arm_with(arms(0.1));
    for (h, x) in [("hand_l", 2.2), ("hand_r", -2.2)] {
        let r = add(&mut s, h, json!({"type":"ik","target":[x,1,0]}));
        assert_eq!(warned(&r), 0, "{r}");
    }
}

#[test]
fn constraints_run_on_the_pose_and_follow_joint_targets() {
    let mut s = arm();
    add(&mut s, "hand", json!({"type":"ik","target":"ctrl"}));
    near(centre(&s, "arm"), [2.0, 1.0, 0.0], 1e-4);
    // Turning the base carries ctrl round; the hand follows.
    ok(
        &mut s,
        json!({"op":"pose","object":"arm","rotations":{"base":[0,90,0]}}),
    );
    near(centre(&s, "arm"), [0.0, 1.0, -2.0], 1e-4);
    // A reset pose keeps the constraint, and says so.
    let r = ok(&mut s, json!({"op":"pose","object":"arm","reset":true}));
    assert!(
        r["warnings"][0]
            .as_str()
            .unwrap()
            .contains("constraint_remove"),
        "{r}"
    );
    near(centre(&s, "arm"), [2.0, 1.0, 0.0], 1e-4);
}

#[test]
fn list_order_index_and_rename() {
    let mut s = arm();
    add(
        &mut s,
        "ctrl",
        json!({"type":"copy_location","target":[5,0,0]}),
    );
    let r = add(&mut s, "ctrl", json!({"type":"limit_location","x":[0,3]}));
    near(joint(&r, "ctrl"), [3.0, 0.0, 0.0], 1e-6);
    // The limit first: the copy has the last word.
    let r = ok(
        &mut s,
        json!({"op":"constraint_set","object":"arm","name":"limit_location_ctrl","index":0,"rename":"fence"}),
    );
    assert_eq!(
        r["constraints"]["order"],
        json!(["fence", "copy_location_ctrl"])
    );
    near(joint(&r, "ctrl"), [5.0, 0.0, 0.0], 1e-6);
    // Default names are made unique.
    let r = add(
        &mut s,
        "ctrl",
        json!({"type":"copy_location","target":[1,0,0],"influence":0.5}),
    );
    assert_eq!(r["constraints"]["list"][2]["name"], "copy_location_ctrl_2");
    near(joint(&r, "ctrl"), [3.0, 0.0, 0.0], 1e-6);
    let r = ok(
        &mut s,
        json!({"op":"constraint_remove","object":"arm","all":true}),
    );
    assert_eq!(r["constraints"]["list"], json!([]));
}

#[test]
fn child_of_keeps_the_joint_in_place_and_follows_an_object() {
    let mut s = arm();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box","center":[1,0,0]}),
    );
    let r = add(
        &mut s,
        "ctrl",
        json!({"type":"child_of","target_object":"box"}),
    );
    near(joint(&r, "ctrl"), [2.0, 1.0, 0.0], 1e-5);
    // Keyed object motion carries it.
    ok(
        &mut s,
        json!({"op":"keyframe","action":"slide","object":"box","frame":0,"transform":{"translation":[0,0,0]}}),
    );
    ok(
        &mut s,
        json!({"op":"keyframe","action":"slide","object":"box","frame":24,"transform":{"translation":[0,0,4]}}),
    );
    ok(
        &mut s,
        json!({"op":"sample_action","action":"slide","frame":12}),
    );
    let at = |s: &mut Session| {
        joint(
            &ok(s, json!({"op":"query","object":"arm"}))["query"],
            "ctrl",
        )
    };
    near(at(&mut s), [2.0, 1.0, 2.0], 1e-5);
    // A rename keeps the link; undo brings the old name back.
    ok(
        &mut s,
        json!({"op":"rename_object","object":"box","name":"cart"}),
    );
    near(at(&mut s), [2.0, 1.0, 2.0], 1e-5);
    ok(&mut s, json!({"op":"undo"}));
    near(at(&mut s), [2.0, 1.0, 2.0], 1e-5);
    // Without its target it does nothing.
    ok(&mut s, json!({"op":"delete_object","object":"box"}));
    near(at(&mut s), [2.0, 1.0, 0.0], 1e-5);
    ok(&mut s, json!({"op":"undo"}));
    let e = err(
        &mut s,
        json!({"op":"constraint_add","object":"arm","joint":"aim","constraint":{"type":"child_of","target_object":"arm"}}),
    );
    assert_eq!(e["field"], "constraint.target_object");
}

#[test]
fn skeleton_acts_on_every_part() {
    let mut s = arm();
    ok(
        &mut s,
        json!({"op":"duplicate","object":"arm","name":"glove"}),
    );
    let r = add(&mut s, "hand", json!({"type":"ik","target":[1,2,0]}));
    assert!(r["warnings"][0].as_str().unwrap().contains("glove"), "{r}");
    ok(&mut s, json!({"op":"undo"}));
    let r = ok(
        &mut s,
        json!({"op":"constraint_add","skeleton":"rig","joint":"hand","constraint":{"type":"ik","target":[1,2,0]}}),
    );
    assert_eq!(r["constraints"]["objects"], json!(["arm", "glove"]));
    near(centre(&s, "glove"), centre(&s, "arm"), 1e-9);
    ok(&mut s, json!({"op":"undo"}));
    near(centre(&s, "glove"), [0.0, 3.0, 0.0], 1e-6);
}

#[test]
fn errors_name_the_field() {
    let mut s = arm();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"rock"}),
    );
    let case = |s: &mut Session, joint: &str, c: Value, field: &str, says: &str| {
        let e = err(
            s,
            json!({"op":"constraint_add","object":"arm","joint":joint,"constraint":c}),
        );
        assert_eq!(e["field"], field, "{c}: {e}");
        assert!(e.to_string().contains(says), "{c}: {e}");
    };
    case(
        &mut s,
        "wrist",
        json!({"type":"limit_scale","x":[0,1]}),
        "joint",
        "hand",
    );
    case(
        &mut s,
        "hand",
        json!({"influence":1}),
        "constraint.type",
        "copy_location",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik"}),
        "constraint.target",
        "needs a target",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"nope"}),
        "constraint.target",
        "ctrl",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","target_object":"rock"}),
        "constraint.target_object",
        "not both",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","x":[0,1]}),
        "constraint.x",
        "ik takes no x",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","influence":1.5}),
        "constraint.influence",
        "0..=1",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","iterations":0}),
        "constraint.iterations",
        "1..=1000",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","chain_length":9}),
        "constraint.chain_length",
        "3 joint(s) above",
    );
    case(
        &mut s,
        "base",
        json!({"type":"ik","target":[1,0,0],"chain_length":1}),
        "constraint.chain_length",
        "0 joint(s) above",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","limits":{"base":{"x":[0,1]}}}),
        "constraint.limits",
        "'base'",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","limits":{"lower":{"x":[9,1]}}}),
        "constraint.limits.lower.x",
        "not a range",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","limits":{"lower":{"x":[0,1]}},"max_stretch":2}),
        "constraint.max_stretch",
        "limits",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","pole":"aim","limits":{"upper":{"x":[0,1]}}}),
        "constraint.pole",
        "'upper'",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","pole_angle":5}),
        "constraint.pole_angle",
        "pole",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"track_to","target":"ctrl","track_axis":"-z"}),
        "constraint.up_axis",
        "track_axis",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"limit_rotation"}),
        "constraint.x",
        "no axis",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"copy_rotation","target":[0,0,0]}),
        "constraint.target_euler",
        "no rotation",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"copy_scale","target":[0,0,0]}),
        "constraint.target",
        "no scale",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"copy_transforms","target":"ctrl","mix":"add"}),
        "constraint.mix",
        "copy_rotation",
    );
    // Loops: itself, its child, and a target the chain carries.
    case(
        &mut s,
        "hand",
        json!({"type":"copy_location","target":"hand"}),
        "constraint.target",
        "loop: hand",
    );
    case(
        &mut s,
        "upper",
        json!({"type":"damped_track","target":"hand"}),
        "constraint.target",
        "loop",
    );
    case(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","chain_length":0}),
        "constraint.target",
        "loop",
    );
    add(
        &mut s,
        "ctrl",
        json!({"type":"copy_location","target":"aim"}),
    );
    case(
        &mut s,
        "aim",
        json!({"type":"copy_location","target":"ctrl"}),
        "constraint.target",
        "loop",
    );
    // Two chains over one joint.
    add(&mut s, "hand", json!({"type":"ik","target":"ctrl"}));
    case(
        &mut s,
        "lower",
        json!({"type":"ik","target":"aim","chain_length":1}),
        "constraint.chain_length",
        "both turn 'upper'",
    );
    // Nothing of that was stored.
    assert_eq!(
        s.object("arm")
            .unwrap()
            .pose
            .as_ref()
            .unwrap()
            .constraints
            .len(),
        2
    );

    let e = err(
        &mut s,
        json!({"op":"constraint_add","object":"rock","joint":"hand","constraint":{"type":"limit_scale","x":[0,1]}}),
    );
    assert_eq!(e["field"], "object");
    let e = err(
        &mut s,
        json!({"op":"constraint_add","object":"arm","name":"ik_hand","joint":"aim","constraint":{"type":"limit_scale","x":[0,1]}}),
    );
    assert_eq!(e["field"], "name");
    let e = err(
        &mut s,
        json!({"op":"constraint_set","object":"arm","name":"ik_hand"}),
    );
    assert_eq!(e["field"], "set");
    let e = err(
        &mut s,
        json!({"op":"constraint_set","object":"arm","name":"ik_hand","set":{"type":"child_of"}}),
    );
    assert_eq!(e["field"], "set.type");
    let e = err(
        &mut s,
        json!({"op":"constraint_set","object":"arm","name":"nope","set":{"mute":true}}),
    );
    assert!(e.to_string().contains("ik_hand"), "{e}");
    let e = err(&mut s, json!({"op":"constraint_remove","object":"arm"}));
    assert_eq!(e["field"], "name");
    let e = err(
        &mut s,
        json!({"op":"constraint_add","object":"arm","joint":"aim","index":7,"constraint":{"type":"limit_scale","x":[0,1]}}),
    );
    assert_eq!(e["field"], "index");
    let e = err(
        &mut s,
        json!({"op":"constraint_add","object":"arm","joint":"aim","constraint":{"type":"limit_scale","xx":[0,1]}}),
    );
    assert_eq!(e["code"], "parse", "{e}");
}

/// The baked action, sampled, against the live constraints at each frame.
#[test]
fn bake_matches_the_live_pose_and_exports() {
    let mut s = arm();
    add(
        &mut s,
        "hand",
        json!({"type":"ik","target":"ctrl","pole":[0,1,3]}),
    );
    for (f, x) in [(0, 0.0), (12, -1.0), (24, -2.5)] {
        ok(
            &mut s,
            json!({"op":"keyframe","action":"reach","skeleton":"rig","frame":f,
            "joints":{"ctrl":{"translation":[x,1.0,0.5]},"base":{"euler":[0,f as f64 * 5.0,0]}}}),
        );
    }
    let r = ok(
        &mut s,
        json!({"op":"constraint_bake","object":"arm","action":"baked","from":"reach"}),
    );
    assert_eq!(r["action"]["name"], "baked");
    assert_eq!(r["action"]["duration"], 1.0);
    let mut live = Vec::new();
    for f in 0..=24 {
        ok(
            &mut s,
            json!({"op":"sample_action","action":"reach","frame":f}),
        );
        live.push(s.display_mesh("arm").unwrap().positions().to_vec());
    }
    // Both on: a warning-free double solve is not what the user wants, so
    // the constraints come off first.
    ok(
        &mut s,
        json!({"op":"constraint_remove","object":"arm","all":true}),
    );
    for (f, want) in live.iter().enumerate() {
        ok(
            &mut s,
            json!({"op":"sample_action","action":"baked","frame":f}),
        );
        for (a, b) in s.display_mesh("arm").unwrap().positions().iter().zip(want) {
            assert!(
                (0..3).all(|k| (a[k] - b[k]).abs() < 1e-5),
                "frame {f}: {a:?} {b:?}"
            );
        }
    }
    // Through glTF.
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert!(
        !r["warnings"].to_string().contains("constraint_bake"),
        "{r}"
    );
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_gltf","data":r["glb_base64"]}));
    let name = t.objects()[0].name.clone();
    ok(
        &mut t,
        json!({"op":"sample_action","action":"baked","frame":18}),
    );
    let back = centre(&t, &name);
    let want = mean(&live[18]);
    near(back, want, 1e-4);
}

#[test]
fn bake_in_place_removes_and_undoes_in_one_step() {
    let mut s = arm();
    add(
        &mut s,
        "hand",
        json!({"type":"ik","target":[1,2,0],"pole":[0,3,0]}),
    );
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert!(r["warnings"].to_string().contains("constraint_bake"), "{r}");
    // No source: the pose now, one frame.
    let r = ok(
        &mut s,
        json!({"op":"constraint_bake","object":"arm","action":"still","remove":true}),
    );
    assert_eq!(r["action"]["duration"], 0.0);
    assert_eq!(r["changed_objects"], json!(["arm"]));
    near(centre(&s, "arm"), [0.0, 3.0, 0.0], 1e-6);
    ok(
        &mut s,
        json!({"op":"sample_action","action":"still","frame":0}),
    );
    near(centre(&s, "arm"), [1.0, 2.0, 0.0], 1e-4);
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"undo"}));
    near(centre(&s, "arm"), [1.0, 2.0, 0.0], 1e-4);
    assert_eq!(
        s.object("arm")
            .unwrap()
            .pose
            .as_ref()
            .unwrap()
            .constraints
            .len(),
        1
    );

    let bake = |s: &mut Session, extra: Value| {
        let mut c = json!({"op":"constraint_bake","object":"arm","action":"b"});
        c.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        err(s, c)
    };
    assert_eq!(bake(&mut s, json!({"from":"none"}))["field"], "from");
    assert_eq!(bake(&mut s, json!({"start":5,"end":2}))["field"], "end");
    assert_eq!(bake(&mut s, json!({"start":-1}))["field"], "start");
    assert_eq!(bake(&mut s, json!({"step":0}))["field"], "step");
    assert_eq!(bake(&mut s, json!({"fps":0}))["field"], "fps");
    let e = bake(&mut s, json!({"end":10_000_000}));
    assert_eq!(
        (e["code"].as_str(), e["field"].as_str()),
        (Some("budget_exceeded"), Some("end")),
        "{e}"
    );
    ok(
        &mut s,
        json!({"op":"constraint_bake","object":"arm","action":"b","end":10,"step":3}),
    );
    let e = bake(&mut s, json!({}));
    assert_eq!(e["field"], "action");
    // 0, 3, 6, 9 and the end; a still pose needs one key per channel.
    ok(
        &mut s,
        json!({"op":"constraint_bake","object":"arm","action":"b","from":"b"}),
    );
}

#[test]
fn stretch_to_rest_length_is_the_bind_distance() {
    let mut s = arm();
    let r = add(&mut s, "upper", json!({"type":"stretch_to","target":"aim"}));
    assert_eq!(
        r["constraints"]["list"][0]["constraint"]["rest_length"],
        3.0
    );
    let e = err(
        &mut s,
        json!({"op":"constraint_add","object":"arm","joint":"aim","constraint":{"type":"stretch_to","target":[0,1,3]}}),
    );
    assert_eq!(e["field"], "constraint.rest_length");
}

/// World position of every joint of the skeleton `object` is bound to, as
/// the object is shown.
fn shown(s: &Session, object: &str) -> BTreeMap<String, [f64; 3]> {
    let o = s.object(object).unwrap();
    let skel = s.skeleton(o.skeleton.as_deref().unwrap()).unwrap();
    let world = skel.pose_world(&s.shown_joints(object).unwrap());
    let place = o
        .pose
        .as_ref()
        .map_or(crate::math::MAT4_IDENTITY, |p| p.object_matrix());
    skel.bones
        .iter()
        .zip(&world)
        .map(|(b, m)| {
            let p = crate::math::mat4_transform_point(&place, [m[12], m[13], m[14]]);
            (b.name.clone(), p.map(f64::from))
        })
        .collect()
}

fn far(a: &BTreeMap<String, [f64; 3]>, b: &BTreeMap<String, [f64; 3]>) -> f64 {
    assert!(a.keys().eq(b.keys()), "{a:?} {b:?}");
    a.iter()
        .flat_map(|(n, p)| (0..3).map(move |k| (p[k] - b[n][k]).abs()))
        .fold(0.0, f64::max)
}

/// The built-in dog lifts a paw to an empty that moves: solved live, baked
/// to a clip, exported, read back, and every joint is where it was.
#[cfg(all(feature = "decimate", feature = "uv", feature = "weights"))]
#[test]
fn a_dogs_leg_follows_a_target_through_a_file() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    let rest = shown(&s, "rex");
    let paw = rest["ankle.L"];
    ok(
        &mut s,
        json!({"op":"add_empty","name":"goal","translate":paw}),
    );
    let r = ok(
        &mut s,
        json!({"op":"constraint_add","skeleton":"rex_rig","joint":"ankle.L",
            "constraint":{"type":"ik","target_object":"goal"}}),
    );
    // Nothing jumps while the target is on the paw, and the far version
    // takes the constraint too.
    assert_eq!(r["constraints"]["objects"], json!(["rex", "rex_far"]));
    assert!(far(&shown(&s, "rex"), &rest) < 1e-5);

    // The target is moved by hand.
    let up = [paw[0], paw[1] + 0.06, paw[2] + 0.03];
    ok(
        &mut s,
        json!({"op":"set_transform","object":"goal","translate":up}),
    );
    let now = shown(&s, "rex");
    near(now["ankle.L"], up, 1e-5);
    // Only that leg moved, and its bones kept their lengths.
    for (n, p) in &now {
        if !["knee.L", "ankle.L", "hind_toes.L"].contains(&n.as_str()) {
            near(*p, rest[n], 1e-5);
        }
    }
    let long = |at: &BTreeMap<String, [f64; 3]>, a: &str, b: &str| {
        (0..3)
            .map(|k| (at[a][k] - at[b][k]).powi(2))
            .sum::<f64>()
            .sqrt()
    };
    for (a, b) in [("hip.L", "knee.L"), ("knee.L", "ankle.L")] {
        assert!((long(&now, a, b) - long(&rest, a, b)).abs() < 1e-5);
    }
    ok(&mut s, json!({"op":"undo"}));
    assert!(far(&shown(&s, "rex"), &rest) < 1e-5);

    // And by an action, which moves objects with a mesh.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"ball","size":0.02,"center":paw}),
    );
    ok(
        &mut s,
        json!({"op":"constraint_set","skeleton":"rex_rig","name":"ik_ankle.L","set":{"target_object":"ball"}}),
    );
    for (f, d) in [
        (0, [0.0; 3]),
        (12, [0.0, 0.08, 0.05]),
        (24, [0.02, 0.0, 0.04]),
    ] {
        ok(
            &mut s,
            json!({"op":"keyframe","action":"lift","object":"ball","frame":f,"transform":{"translation":d}}),
        );
    }
    let mut live = Vec::new();
    for f in 0..=24 {
        ok(
            &mut s,
            json!({"op":"sample_action","action":"lift","frame":f}),
        );
        live.push(shown(&s, "rex"));
        near(live[f]["ankle.L"], centre(&s, "ball"), 1e-5);
    }
    assert!((live[12]["ankle.L"][1] - paw[1] - 0.08).abs() < 1e-5);
    let r = ok(
        &mut s,
        json!({"op":"constraint_bake","skeleton":"rex_rig","action":"paw","from":"lift","remove":true}),
    );
    assert_eq!(r["changed_objects"], json!(["rex", "rex_far"]));
    let r = ok(&mut s, json!({"op":"export_glb","objects":["rex"]}));
    assert!(
        !r["warnings"].to_string().contains("constraint_bake"),
        "{r}"
    );
    let mut t = Session::new();
    ok(
        &mut t,
        json!({"op":"import_gltf","data":r["glb_base64"],"name":"it"}),
    );
    let mut worst = 0.0f64;
    for (f, want) in live.iter().enumerate() {
        ok(
            &mut t,
            json!({"op":"sample_action","action":"paw","time":f as f64 / 24.0}),
        );
        worst = worst.max(far(&shown(&t, "it"), want));
    }
    println!("dog: largest joint difference after the file {worst:e} m");
    assert!(worst < 1e-4, "{worst}");
}

/// A swivel chair whose seat turns to a lamp that is carried round it.
fn chair() -> Session {
    let mut s = Session::new();
    for (name, size, centre) in [
        ("foot", [0.6, 0.1, 0.6], [0.0, 0.05, 0.0]),
        ("seat", [0.5, 0.1, 0.5], [0.0, 0.5, 0.0]),
    ] {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":name,"size":size,"center":centre}),
        );
    }
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"swivel","joints":[
            {"name":"post","head":[0,0,0]},{"name":"top","parent":"post","head":[0,0.5,0]}]}),
    );
    for (o, j) in [("foot", "post"), ("seat", "top")] {
        ok(
            &mut s,
            json!({"op":"vertex_group_assign","object":o,"skeleton":"swivel","group":j,"weight":1}),
        );
    }
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"lamp","size":0.2,"center":[0,0.5,2]}),
    );
    ok(
        &mut s,
        json!({"op":"constraint_add","skeleton":"swivel","joint":"top",
            "constraint":{"type":"damped_track","target_object":"lamp","track_axis":"z"}}),
    );
    s
}

#[test]
fn a_chair_turns_to_a_lamp_through_a_file() {
    let mut s = chair();
    let front = |s: &Session, o: &str| {
        // The seat's front edge: its corners with the bind's largest z.
        let (at, now) = (&s.object(o).unwrap().mesh, s.display_mesh(o).unwrap());
        let p: Vec<Point3> = at
            .positions()
            .iter()
            .zip(now.positions())
            .filter(|(b, _)| b[2] > 0.2)
            .map(|(_, p)| *p)
            .collect();
        mean(&p)
    };
    near(front(&s, "seat"), [0.0, 0.5, 0.25], 1e-6);
    // Round to the right, a quarter turn; the foot stays.
    ok(
        &mut s,
        json!({"op":"transform","object":"lamp","target":"object","translate":[3,0,-2]}),
    );
    near(front(&s, "seat"), [0.25, 0.5, 0.0], 1e-6);
    near(front(&s, "foot"), [0.0, 0.05, 0.3], 1e-6);
    ok(&mut s, json!({"op":"undo"}));

    for (f, d) in [
        (0, [0.0; 3]),
        (24, [2.0, 0.0, -2.0]),
        (48, [0.5, 1.0, -4.0]),
    ] {
        ok(
            &mut s,
            json!({"op":"keyframe","action":"carry","object":"lamp","frame":f,"transform":{"translation":d}}),
        );
    }
    let mut live = Vec::new();
    for f in 0..=48 {
        ok(
            &mut s,
            json!({"op":"sample_action","action":"carry","frame":f}),
        );
        live.push(front(&s, "seat"));
    }
    near(live[24], [0.25, 0.5, 0.0], 1e-6);
    ok(
        &mut s,
        json!({"op":"constraint_bake","skeleton":"swivel","action":"turn","from":"carry","remove":true}),
    );
    let r = ok(&mut s, json!({"op":"export_glb","objects":["foot","seat"]}));
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_gltf","data":r["glb_base64"]}));
    let seat = t
        .objects()
        .iter()
        .map(|o| o.name.clone())
        .find(|n| n.contains("seat"))
        .unwrap();
    for (f, want) in live.iter().enumerate() {
        ok(
            &mut t,
            json!({"op":"sample_action","action":"turn","time":f as f64 / 24.0}),
        );
        near(front(&t, &seat), *want, 1e-4);
    }
}

/// Targets of every kind: turned, scaled and linked objects count with
/// their own transform; a deleted one is named, and undo brings it back.
#[test]
fn target_objects_count_with_their_transform() {
    let mut s = arm();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box","center":[1,2,0]}),
    );
    ok(
        &mut s,
        json!({"op":"duplicate","object":"box","name":"twin","linked":true,"translate":[0,0,1]}),
    );
    add(
        &mut s,
        "ctrl",
        json!({"type":"copy_location","target_object":"twin"}),
    );
    near(shown(&s, "arm")["ctrl"], [1.0, 2.0, 1.0], 1e-6);
    ok(
        &mut s,
        json!({"op":"set_transform","object":"twin","translate":[0,0,3],"space":"world"}),
    );
    near(shown(&s, "arm")["ctrl"], [1.0, 2.0, 3.0], 1e-6);
    // A turned empty turns what copies it.
    ok(
        &mut s,
        json!({"op":"add_empty","name":"dial","rotate_deg":[0,0,90],"translate":[0,0,0]}),
    );
    add(
        &mut s,
        "upper",
        json!({"type":"copy_rotation","target_object":"dial"}),
    );
    near(shown(&s, "arm")["lower"], [-1.0, 1.0, 0.0], 1e-6);

    let r = ok(&mut s, json!({"op":"delete_object","object":"dial"}));
    assert!(
        r["warnings"].to_string().contains("copy_rotation_upper"),
        "{r}"
    );
    near(shown(&s, "arm")["lower"], [0.0, 2.0, 0.0], 1e-6);
    ok(&mut s, json!({"op":"undo"}));
    near(shown(&s, "arm")["lower"], [-1.0, 1.0, 0.0], 1e-6);
}

/// A rig moved, turned and scaled as a whole takes its constraints along:
/// the shown joints are the old ones, moved. Undo brings the bits back.
#[test]
fn a_moved_rig_takes_its_constraints_along() {
    let mut s = arm();
    add(
        &mut s,
        "lower",
        json!({"type":"stretch_to","target":"aim","bulge":0.5}),
    );
    add(&mut s, "hand", json!({"type":"child_of","target":"ctrl"}));
    ok(
        &mut s,
        json!({"op":"keyframe","action":"go","skeleton":"rig","frame":0,
            "joints":{"ctrl":{"translation":[0.3,0.5,-0.2],"euler":[10,40,-20]},"aim":{"translation":[0,0.4,0.6]}}}),
    );
    ok(
        &mut s,
        json!({"op":"sample_action","action":"go","frame":0}),
    );
    let was = shown(&s, "arm");
    let bits = s.display_mesh("arm").unwrap().positions().to_vec();
    let (t, deg) = ([2.0, 0.5, -1.0], [0.0, 120.0, 30.0]);
    ok(
        &mut s,
        json!({"op":"transform","object":"arm","target":"object","translate":t,"rotate_deg":deg,"scale":1.5,"pivot":"origin"}),
    );
    let a = super::scene_cmd::trs_affine(t, deg, [1.5; 3]);
    let want: BTreeMap<String, [f64; 3]> = was
        .iter()
        .map(|(n, p)| (n.clone(), a.point(p.map(|x| x as f32)).map(f64::from)))
        .collect();
    let d = far(&shown(&s, "arm"), &want);
    assert!(d < 1e-5, "{d}");
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.display_mesh("arm").unwrap().positions(), &bits[..]);
}

/// A rig and the object its joint is a child of, moved together (one
/// parent): the shown joints are the old ones, moved, whatever parts the
/// joint follows. Then each moved alone.
#[test]
fn a_child_of_target_moved_with_the_rig_counts_once() {
    let parts: [(&str, Value); 5] = [
        ("all", json!({})),
        ("no turn", json!({"use_rotation":false})),
        ("no scale", json!({"use_scale":false})),
        (
            "only the place",
            json!({"use_rotation":false,"use_scale":false}),
        ),
        (
            "only the turn",
            json!({"use_location":false,"use_scale":false}),
        ),
    ];
    let moves = [
        ([2.0, 0.5, -1.0], [0.0; 3], 1.0),
        ([0.0; 3], [20.0, 130.0, -35.0], 1.0),
        ([0.0; 3], [0.0; 3], 1.7),
        ([-1.0, 3.0, 0.4], [70.0, -15.0, 200.0], 0.6),
    ];
    for (what, uses) in &parts {
        for (t, deg, size) in moves {
            for (keyed, mesh) in [(false, true), (true, true), (false, false)] {
                let mut s = arm_with(json!([{"name":"tip","parent":"ctrl","head":[2.5,1.2,0.3]}]));
                let prop = if mesh {
                    json!({"op":"create_primitive","kind":"cube","name":"prop","size":[0.4,0.2,0.6],"center":[2,1,0.5]})
                } else {
                    json!({"op":"add_empty","name":"prop","translate":[2,1,0.5],"rotate_deg":[10,0,40]})
                };
                ok(&mut s, prop);
                if mesh {
                    ok(
                        &mut s,
                        json!({"op":"set_transform","object":"prop","rotate_deg":[0,30,10]}),
                    );
                }
                let mut c = json!({"type":"child_of","target_object":"prop"});
                c.as_object_mut()
                    .unwrap()
                    .extend(uses.as_object().unwrap().clone());
                let rest = shown(&s, "arm");
                add(&mut s, "ctrl", c);
                assert!(far(&shown(&s, "arm"), &rest) < 1e-5, "{what}");
                if keyed {
                    for (f, d, r) in [
                        (0, [0.0; 3], [0.0; 3]),
                        (10, [0.5, 0.2, -0.3], [0.0, 50.0, 25.0]),
                    ] {
                        ok(
                            &mut s,
                            json!({"op":"keyframe","action":"go","object":"prop","frame":f,"transform":{"translation":d,"euler":r}}),
                        );
                    }
                    ok(
                        &mut s,
                        json!({"op":"sample_action","action":"go","frame":6}),
                    );
                    assert!(far(&shown(&s, "arm"), &rest) > 0.05, "{what}");
                }
                let was = shown(&s, "arm");
                ok(&mut s, json!({"op":"add_empty","name":"group"}));
                ok(
                    &mut s,
                    json!({"op":"parent","objects":["arm","prop"],"to":"group"}),
                );
                assert!(far(&shown(&s, "arm"), &was) < 1e-5, "{what}");
                ok(
                    &mut s,
                    json!({"op":"set_transform","object":"group","translate":t,"rotate_deg":deg,"scale":size}),
                );
                let a = super::scene_cmd::trs_affine(t, deg, [size; 3]);
                let want: BTreeMap<String, [f64; 3]> = was
                    .iter()
                    .map(|(n, p)| (n.clone(), a.point(p.map(|x| x as f32)).map(f64::from)))
                    .collect();
                let now = shown(&s, "arm");
                let d = far(&now, &want);
                assert!(d < 2e-5, "{what} {t:?} {deg:?} {size} {keyed} {mesh}: {d}");
                // With every part followed, the keys keep fitting too.
                if keyed && *what == "all" {
                    ok(
                        &mut s,
                        json!({"op":"sample_action","action":"go","frame":0}),
                    );
                    let at = a.point(rest["tip"].map(|x| x as f32)).map(f64::from);
                    near(shown(&s, "arm")["tip"], at, 3e-5);
                }
                ok(&mut s, json!({"op":"undo"}));
                if keyed && *what == "all" {
                    ok(&mut s, json!({"op":"undo"}));
                }
                assert!(far(&shown(&s, "arm"), &was) < 1e-6, "{what}");
            }
        }
    }

    // Only the prop moves: the joint follows it.
    let mut s = arm();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"prop","center":[2,1,0.5]}),
    );
    add(
        &mut s,
        "ctrl",
        json!({"type":"child_of","target_object":"prop"}),
    );
    ok(
        &mut s,
        json!({"op":"transform","object":"prop","target":"object","translate":[0,2,1]}),
    );
    near(shown(&s, "arm")["ctrl"], [2.0, 3.0, 1.0], 1e-5);
    // Only the rig moves: the joint keeps the offset it had to the prop, on
    // top of the rig's move.
    ok(
        &mut s,
        json!({"op":"transform","object":"arm","target":"object","translate":[5,0,0]}),
    );
    near(shown(&s, "arm")["ctrl"], [7.0, 3.0, 1.0], 1e-5);
}

/// A pose stays under a bake whose action only moves the target, as it does
/// when that action is sampled.
#[cfg(all(feature = "decimate", feature = "uv", feature = "weights"))]
#[test]
fn a_bake_keeps_the_pose_when_only_the_target_is_keyed() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    let rest = shown(&s, "rex");
    ok(
        &mut s,
        json!({"op":"pose","skeleton":"rex_rig","rotations":{"neck.1":[25,30,0],"hip.R":[-20,0,0]}}),
    );
    let posed = shown(&s, "rex");
    assert!(far(&posed, &rest) > 0.02);
    let paw = posed["ankle.L"];
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"ball","size":0.02,"center":paw}),
    );
    ok(
        &mut s,
        json!({"op":"constraint_add","skeleton":"rex_rig","joint":"ankle.L",
            "constraint":{"type":"ik","target_object":"ball"}}),
    );
    for (f, d) in [(0, [0.0; 3]), (8, [0.0, 0.07, 0.04])] {
        ok(
            &mut s,
            json!({"op":"keyframe","action":"lift","object":"ball","frame":f,"transform":{"translation":d}}),
        );
    }
    let mut live = Vec::new();
    for f in 0..=8 {
        ok(
            &mut s,
            json!({"op":"sample_action","action":"lift","frame":f}),
        );
        live.push(shown(&s, "rex"));
    }
    near(live[8]["head"], posed["head"], 1e-6);
    ok(
        &mut s,
        json!({"op":"constraint_bake","skeleton":"rex_rig","action":"paw","from":"lift","remove":true}),
    );
    for (f, want) in live.iter().enumerate() {
        ok(
            &mut s,
            json!({"op":"sample_action","action":"paw","frame":f}),
        );
        let d = far(&shown(&s, "rex"), want);
        assert!(d < 1e-5, "frame {f}: {d}");
    }
}

/// From a turned point to an object, and what has no place is refused.
#[test]
fn a_target_can_change_kind_and_needs_a_place() {
    let mut s = arm();
    ok(
        &mut s,
        json!({"op":"add_empty","name":"dial","rotate_deg":[0,0,90]}),
    );
    add(
        &mut s,
        "upper",
        json!({"type":"copy_rotation","target":[0,0,0],"target_euler":[0,0,-90]}),
    );
    near(shown(&s, "arm")["lower"], [1.0, 1.0, 0.0], 1e-6);
    let to = |s: &mut Session, set: Value| {
        ok(
            s,
            json!({"op":"constraint_set","object":"arm","name":"copy_rotation_upper","set":set}),
        )
    };
    let r = to(&mut s, json!({"target_object":"dial"}));
    assert!(
        r["constraints"]["list"][0]["constraint"]["target_euler"].is_null(),
        "{r}"
    );
    near(shown(&s, "arm")["lower"], [-1.0, 1.0, 0.0], 1e-6);
    to(&mut s, json!({"target":[0,0,0],"target_euler":[0,0,180]}));
    to(&mut s, json!({"target":"ctrl"}));
    near(shown(&s, "arm")["lower"], [0.0, 2.0, 0.0], 1e-6);

    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"ball","center":[3,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"fuzz","count":20,"length":0.1,"points":4}),
    );
    for (key, c) in [
        (
            "target_object",
            json!({"type":"damped_track","target_object":"fuzz"}),
        ),
        (
            "target_object",
            json!({"type":"stretch_to","target_object":"fuzz"}),
        ),
        (
            "target_object",
            json!({"type":"child_of","target_object":"fuzz"}),
        ),
        (
            "pole_object",
            json!({"type":"ik","target":"ctrl","pole_object":"fuzz"}),
        ),
    ] {
        let e = err(
            &mut s,
            json!({"op":"constraint_add","object":"arm","joint":"hand","constraint":c}),
        );
        assert_eq!(e["field"], format!("constraint.{key}"), "{e}");
        assert!(e["message"].to_string().contains("a hair object"), "{e}");
        assert!(e["hint"].to_string().contains("add_empty"), "{e}");
    }
    let e = err(
        &mut s,
        json!({"op":"constraint_set","object":"arm","name":"copy_rotation_upper","set":{"target_object":"fuzz"}}),
    );
    assert_eq!(e["field"], "set.target_object");
    // A target that loses its mesh later: the constraint rests, says so and
    // can still be muted.
    to(&mut s, json!({"target_object":"ball"}));
    let faces: Vec<u32> = (0..6).collect();
    ok(
        &mut s,
        json!({"op":"delete_faces","object":"ball","faces":faces}),
    );
    near(shown(&s, "arm")["lower"], [0.0, 2.0, 0.0], 1e-6);
    let r = to(&mut s, json!({"mute":true}));
    assert!(r["warnings"].to_string().contains("no vertices"), "{r}");
}

fn line(name: &str, points: Value) -> Value {
    json!({"op":"curve_create","name":name,"splines":[{"type":"poly","points":points}]})
}

/// A joint, an action and an object may share a name: `target` is the
/// joint and `from` the action, whatever the scene holds.
#[test]
fn joints_and_actions_may_be_called_like_a_curve_or_hair() {
    for hair in [false, true] {
        let mut s = arm_with(json!([{"name":"tail","parent":"base","head":[1,2,1]}]));
        if hair {
            ok(
                &mut s,
                json!({"op":"create_primitive","kind":"cube","name":"ball","center":[3,0,0]}),
            );
            ok(
                &mut s,
                json!({"op":"hair_generate","object":"ball","name":"tail","count":20,"length":0.1,"points":4}),
            );
        } else {
            ok(&mut s, line("tail", json!([[0, 0, 0], [1, 1, 0]])));
        }
        let r = add(
            &mut s,
            "hand",
            json!({"type":"ik","target":"tail","pole":"tail"}),
        );
        near(joint(&r, "hand"), [1.0, 2.0, 1.0], 1e-5);
        ok(
            &mut s,
            json!({"op":"constraint_set","object":"arm","name":"ik_hand","set":{"target":"tail","influence":0.9}}),
        );
        ok(
            &mut s,
            json!({"op":"keyframe","action":"tail","skeleton":"rig","frame":4,"joints":{"tail":{"translation":[0,0.2,0]}}}),
        );
        ok(
            &mut s,
            json!({"op":"constraint_bake","object":"arm","action":"out","from":"tail"}),
        );
        // The object itself is still refused.
        let e = err(
            &mut s,
            json!({"op":"constraint_add","object":"tail","joint":"hand","constraint":{"type":"limit_scale","x":[0,1]}}),
        );
        assert_eq!(e["field"], "object", "{e}");
    }
}

/// A curve object has no place either: both fields say so, in add and set.
#[test]
fn a_curve_is_no_target() {
    let mut s = arm();
    ok(&mut s, line("rail", json!([[0, 0, 0], [1, 1, 0]])));
    add(
        &mut s,
        "hand",
        json!({"type":"ik","target":[1,2,0],"pole":"aim"}),
    );
    let bits = s.display_mesh("arm").unwrap().positions().to_vec();
    for key in ["target_object", "pole_object"] {
        let mut c = json!({"type":"ik","target":[1,2,0],"chain_length":1});
        if key == "target_object" {
            c.as_object_mut().unwrap().remove("target");
        }
        c[key] = json!("rail");
        for (cmd, field) in [
            (
                json!({"op":"constraint_add","object":"arm","joint":"ctrl","constraint":c}),
                "constraint",
            ),
            (
                json!({"op":"constraint_set","object":"arm","name":"ik_hand","set":{key:"rail"}}),
                "set",
            ),
        ] {
            let e = err(&mut s, cmd);
            assert_eq!(e["field"], format!("{field}.{key}"), "{e}");
            assert!(e["message"].to_string().contains("a curve object"), "{e}");
            assert!(e["hint"].to_string().contains("add_empty"), "{e}");
        }
    }
    assert_eq!(s.display_mesh("arm").unwrap().positions(), &bits[..]);
}

/// Constraints pose a rig whose mesh is laid along a curve; every step of
/// both undoes and redoes to the same bits.
#[test]
fn constraints_and_a_curve_deform_work_on_one_mesh() {
    let mut s = arm();
    let shown_bits = |s: &Session| -> Vec<u32> {
        s.display_mesh("arm")
            .unwrap()
            .positions()
            .iter()
            .flatten()
            .map(|x| {
                assert!(x.is_finite());
                x.to_bits()
            })
            .collect()
    };
    let mut steps = vec![shown_bits(&s)];
    for cmd in [
        line("rail", json!([[0, 0, 0], [1, 0.5, 0], [3, 0, 1]])),
        json!({"op":"add_modifier","object":"arm","modifier":{"type":"curve_deform","curve":"rail"}}),
        json!({"op":"constraint_add","object":"arm","joint":"hand","constraint":{"type":"ik","target":[1,2,0],"pole":"aim"}}),
        json!({"op":"curve_edit","object":"rail","translate":[0,0.5,0]}),
        json!({"op":"constraint_set","object":"arm","name":"ik_hand","set":{"target":[-1,2,0.5]}}),
        json!({"op":"constraint_bake","object":"arm","action":"still","remove":true}),
    ] {
        let place = shown(&s, "arm");
        let edits_curve = cmd["op"] == "curve_edit";
        ok(&mut s, cmd);
        steps.push(shown_bits(&s));
        if edits_curve {
            // The curve moves the mesh, not the joints.
            assert_eq!(shown(&s, "arm"), place);
        }
    }
    for i in [1, 2, 3, 4, 5] {
        assert!(steps[i] != steps[i + 1], "step {i}");
    }
    for i in (0..steps.len() - 1).rev() {
        ok(&mut s, json!({"op":"undo"}));
        assert!(shown_bits(&s) == steps[i], "undo to {i}");
    }
    for (i, want) in steps.iter().enumerate().skip(1) {
        ok(&mut s, json!({"op":"redo"}));
        assert!(shown_bits(&s) == *want, "redo to {i}");
    }
}

/// What a bake may cost, by frames, samples and work; every constraint
/// counts.
#[test]
fn bakes_that_cost_too_much_are_refused() {
    let mut s = arm();
    let bake = |s: &mut Session, frames: u64| {
        run(
            s,
            json!({"op":"constraint_bake","object":"arm","action":"b","fps":1000,"end":frames - 1}),
        )
    };
    let over = |r: Value| {
        assert_eq!(r["error"]["code"], "budget_exceeded", "{r}");
        assert_eq!(r["error"]["field"], "end", "{r}");
        r["error"]["limit"].as_u64().unwrap()
    };
    use super::constraint_cmd::{MAX_BAKE_SAMPLES, MAX_BAKE_WORK};
    let keys = crate::anim::MAX_KEYS as u64;
    assert_eq!(over(bake(&mut s, keys + 1)), keys);
    assert_eq!(
        over(bake(&mut s, MAX_BAKE_SAMPLES / 6 + 1)),
        MAX_BAKE_SAMPLES
    );
    let list: Vec<Value> = (0..300)
        .map(|i| {
            json!({"op":"constraint_add","object":"arm","joint":"aim","name":format!("c{i}"),
                "constraint":{"type":"copy_rotation","target":"ctrl"}})
        })
        .collect();
    ok(&mut s, Value::Array(list));
    let most = MAX_BAKE_WORK / (6 + 4 * 300);
    assert_eq!(over(bake(&mut s, most + 1)), MAX_BAKE_WORK);
    assert_eq!(bake(&mut s, 3)["ok"], true);
}

/// How long the largest bakes the work cap lets through take. Run it in
/// release: `cargo test --release -- --ignored largest_bakes --nocapture`.
#[test]
#[ignore = "a measurement, about a minute"]
fn largest_bakes_take_about_ten_seconds() {
    use super::constraint_cmd::{MAX_BAKE_SAMPLES, MAX_BAKE_WORK};
    let time = |s: &mut Session, what: &str, per_frame: u64, joints: u64| {
        // A tenth of the cap, at most what the samples allow.
        let frames = (MAX_BAKE_WORK / 10 / per_frame)
            .min(MAX_BAKE_SAMPLES / joints - 2)
            .max(2);
        for (f, d) in [(0, [0.0; 3]), (frames - 1, [0.3, -1.4, 0.8])] {
            ok(
                s,
                json!({"op":"keyframe","action":"go","skeleton":"rig","frame":f as f64 / 100.0,
                    "joints":{"ctrl":{"translation":d,"euler":d.map(|x| x * 50.0)}}}),
            );
        }
        let t = std::time::Instant::now();
        ok(
            s,
            json!({"op":"constraint_bake","object":"arm","action":"b","from":"go","step":0.01,"end":(frames - 1) as f64 / 100.0}),
        );
        let t = t.elapsed().as_secs_f64();
        let ns = t * 1e9 / (frames * per_frame) as f64;
        println!(
            "bake {what}: {frames} frames x {per_frame} worked, {t:.2} s, {ns:.0} ns each, {:.1} s at the cap",
            ns * MAX_BAKE_WORK as f64 / 1e9
        );
    };
    let bones = |n: usize| -> Value {
        (0..n)
            .map(|i| {
                let parent = if i == 0 { "base".into() } else { format!("k{}", i - 1) };
                json!({"name":format!("k{i}"),"parent":parent,"head":[-1.0 - 0.1 * i as f64, 0.02 * (i % 3) as f64, 0]})
            })
            .collect()
    };
    let mut s = arm_with(bones(100));
    time(&mut s, "joints only", 106, 106);
    for (kind, more) in [
        ("copy_transforms", json!({"space":"local"})),
        ("child_of", json!({})),
        ("limit_rotation", json!({"x":[-5,5],"y":[-5,5]})),
        ("copy_rotation", json!({"mix":"add","influence":0.5})),
        ("track_to", json!({})),
        ("stretch_to", json!({"rest_length":1})),
    ] {
        let mut s = arm();
        for i in 0..500 {
            let mut c = json!({"type":kind});
            if kind != "limit_rotation" {
                c["target"] = json!("ctrl");
            }
            c.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            ok(
                &mut s,
                json!({"op":"constraint_add","object":"arm","joint":"aim","name":format!("c{i}"),"constraint":c}),
            );
        }
        time(&mut s, kind, 6 + 4 * 500, 6);
    }
    for n in [6usize, 30, 100] {
        for limited in [false, true] {
            // Out of reach within its limits, so every step runs.
            let mut s = arm_with(bones(n));
            let mut c = json!({"type":"ik","target":"ctrl","chain_length":n - 1,"tolerance":1e-9});
            if limited {
                c["limits"] = (0..n - 1)
                    .map(|i| (format!("k{i}"), json!({"x":[-3,3],"y":[-3,3],"z":[-3,3]})))
                    .collect::<serde_json::Map<_, _>>()
                    .into();
            }
            add(&mut s, &format!("k{}", n - 1), c);
            let what = format!("ik {n} limited {limited}");
            time(
                &mut s,
                &what,
                (6 + n + (n - 1) * if limited { 200 } else { 100 }) as u64,
                (6 + n) as u64,
            );
        }
    }
}

/// Random commands on a small rig that bad numbers, missing targets,
/// joints on one spot and loops are thrown at: each one works or is
/// refused with a reason, and what is shown has no broken number.
#[test]
fn random_constraint_commands_never_break_the_scene() {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let mut pick = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as usize % n
    };
    let joints = ["base", "upper", "lower", "hand", "ctrl", "aim", "dot"];
    let types = [
        "copy_location",
        "copy_rotation",
        "copy_scale",
        "copy_transforms",
        "limit_location",
        "limit_rotation",
        "limit_scale",
        "damped_track",
        "track_to",
        "stretch_to",
        "child_of",
        "ik",
    ];
    let numbers = [0.0, 1.0, -1.0, 0.5, 45.0, -170.0, 1e-20, 1e9, 3e38];
    let (mut worked, mut refused) = (0, 0);
    for _ in 0..40 {
        let mut s = arm_with(json!([{"name":"dot","parent":"hand","head":[0,3.0001,0]}]));
        ok(
            &mut s,
            json!({"op":"add_empty","name":"goal","translate":[1,1,1]}),
        );
        for _ in 0..25 {
            let n = numbers[pick(numbers.len())];
            let j = joints[pick(joints.len())];
            let mut c = json!({"type": types[pick(types.len())]});
            match pick(6) {
                0 => c["target_object"] = json!("goal"),
                1 => c["target"] = json!([n, 1, 0]),
                2 => {}
                _ => c["target"] = json!(joints[pick(joints.len())]),
            }
            match pick(9) {
                0 => c["influence"] = json!(n),
                1 => c["x"] = json!([n, numbers[pick(numbers.len())]]),
                2 => c["rest_length"] = json!(n),
                3 => c["pole"] = json!([0, n, 0]),
                4 => c["chain_length"] = json!(pick(5)),
                5 => c["limits"] = json!({"lower":{"x":[-n, n]}}),
                6 => c["max_stretch"] = json!(n),
                _ => {}
            }
            let cmd = match pick(8) {
                0 => json!({"op":"set_transform","object":"goal","translate":[n,0,0],"scale":n}),
                1 => json!({"op":"sample_action","action":"go","frame":pick(12)}),
                2 => json!({"op":"keyframe","action":"go","skeleton":"rig","frame":pick(12),
                    "joints":{j:{"translation":[n,0,0],"scale":[n,1,1]}}}),
                3 => json!({"op":"constraint_bake","object":"arm","action":"out","from":"go"}),
                4 => json!({"op":"transform","object":"arm","target":"object","scale":n}),
                5 => json!({"op":"undo"}),
                _ => json!({"op":"constraint_add","object":"arm","joint":j,"constraint":c}),
            };
            let r = run(&mut s, cmd.clone());
            if r["ok"] == true {
                worked += 1;
            } else {
                refused += 1;
                assert_ne!(r["error"]["code"], "internal", "{cmd}: {r}");
                assert!(
                    r["error"]["message"]
                        .as_str()
                        .is_some_and(|m| !m.is_empty()),
                    "{cmd}: {r}"
                );
            }
            // Undone past the start.
            let Some(m) = s.display_mesh("arm") else {
                break;
            };
            assert!(
                m.positions().iter().flatten().all(|x| x.is_finite()),
                "{cmd}: {r}"
            );
        }
    }
    println!("{worked} worked, {refused} refused");
    assert!(worked > 200 && refused > 100, "{worked} {refused}");
}
