//! Rig constraints through the command API: `constraint_add`,
//! `constraint_set`, `constraint_remove`, `constraint_bake`. A robot arm
//! (a bar on a straight chain of joints), nothing human.

use super::*;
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

/// Joints up +Y one apart (`base`, `upper`, `lower`, `hand`), and two
/// controls under `base` beside the chain; a cube weighted to `hand`.
fn arm() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"rig","joints":[
            {"name":"base","head":[0,0,0]},
            {"name":"upper","parent":"base","head":[0,1,0]},
            {"name":"lower","parent":"upper","head":[0,2,0]},
            {"name":"hand","parent":"lower","head":[0,3,0]},
            {"name":"ctrl","parent":"base","head":[2,1,0]},
            {"name":"aim","parent":"base","head":[0,1,3]}
        ]}),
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
        for (a, b) in s
            .display_mesh("arm")
            .unwrap()
            .positions()
            .iter()
            .zip(want)
        {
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
