//! Weight editing through the command API: `weights_normalize`,
//! `weights_limit`, `weights_clean`, `weights_smooth` and the
//! `vertex_group_*` ops. A tube rigged by hand with `vertex_group_assign`
//! (no `weights` feature needed), plus the bone-heat arm when it is on.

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

fn below(y: f32) -> Value {
    json!({"in_box":{"min":[-9,-9,-9],"max":[9,y,9]},"domain":"vertices"})
}

fn above(y: f32) -> Value {
    json!({"in_box":{"min":[-9,y,-9],"max":[9,9,9]},"domain":"vertices"})
}

/// A tube along y 0..2 (8 rings), skeleton `rig` (upper at 0, lower at 1,
/// tip at 2), weighted by hand: upper below y 1.3, lower above y 0.7, so
/// the rings between carry both at weight 1 (sums of 2).
fn tube() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"tube","radius":0.2,"height":2,"segments":12,"center":[0,1,0]}),
    );
    ok(
        &mut s,
        json!({"op":"loop_cut","object":"tube","select":{"edges":"vertical"},"cuts":7}),
    );
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"rig","joints":[{"name":"upper","head":[0,0,0]},{"name":"lower","parent":"upper","head":[0,1,0],"tail":[0,2,0]}]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"tube","group":"upper","skeleton":"rig","select":below(1.3)}),
    );
    assert_eq!(r["weights"]["kind"], "joint", "{r}");
    assert!(r["weights"]["unweighted"].as_u64().unwrap() > 0, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"tube","group":"lower","select":above(0.7)}),
    );
    assert_eq!(r["weights"]["unweighted"], 0, "{r}");
    assert!(r["weights"]["unnormalized"].as_u64().unwrap() > 0, "{r}");
    assert!(
        r["warnings"].to_string().contains("weights_normalize"),
        "{r}"
    );
    s
}

/// `(bone, weight bits)` per vertex slot.
fn snapshot(s: &Session, object: &str) -> Vec<Vec<(u16, u32)>> {
    let m = &s.object(object).unwrap().mesh;
    let w = m.skin_weights().unwrap();
    (0..w.len())
        .map(|v| {
            w.get(v)
                .iter()
                .map(|i| (i.bone, i.weight.to_bits()))
                .collect()
        })
        .collect()
}

fn sums(s: &Session, object: &str) -> Vec<f32> {
    let m = &s.object(object).unwrap().mesh;
    let w = m.skin_weights().unwrap();
    m.vertices()
        .map(|v| w.get(v.index()).iter().map(|i| i.weight).sum())
        .collect()
}

#[test]
fn a_tube_rigged_by_hand_normalizes_and_poses() {
    let mut s = tube();
    let before = snapshot(&s, "tube");
    let r = ok(&mut s, json!({"op":"weights_normalize","object":"tube"}));
    let w = &r["weights"];
    assert_eq!(w["unnormalized"], 0, "{r}");
    assert!(w["changed"].as_u64().unwrap() > 0, "{r}");
    assert_eq!(w["max_influences"], 2, "{r}");
    for x in sums(&s, "tube") {
        assert!((x - 1.0).abs() < 1e-6, "{x}");
    }
    // The rig bends.
    let p = ok(
        &mut s,
        json!({"op":"pose","object":"tube","rotations":{"lower":[60,0,0]}}),
    );
    assert!(p["pose"]["max_offset"].as_f64().unwrap() > 0.5, "{p}");
    ok(&mut s, json!({"op":"pose","object":"tube","reset":true}));
    // Undo (reset, pose, normalize) and redo restore the exact weights.
    let after = snapshot(&s, "tube");
    ok(&mut s, json!({"op":"undo","steps":3}));
    assert_eq!(snapshot(&s, "tube"), before);
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(snapshot(&s, "tube"), after);
    // A second normalize changes nothing.
    let r = ok(&mut s, json!({"op":"weights_normalize","object":"tube"}));
    assert_eq!(r["weights"]["changed"], 0, "{r}");
}

#[test]
fn normalize_with_a_locked_joint_and_everything_locked() {
    let mut s = tube();
    let r = ok(
        &mut s,
        json!({"op":"weights_normalize","object":"tube","lock":["upper"]}),
    );
    // Shared rings: upper locked at 1, lower gets 0 (removed).
    assert!(r["weights"]["removed"].as_u64().unwrap() > 0, "{r}");
    assert_eq!(r["weights"]["max_influences"], 1, "{r}");
    let mut s = tube();
    let r = ok(
        &mut s,
        json!({"op":"weights_normalize","object":"tube","lock":["upper","lower"]}),
    );
    assert_eq!(r["weights"]["changed"], 0, "{r}");
    assert!(r["weights"]["skipped"].as_u64().unwrap() > 0, "{r}");
    assert!(r["warnings"].to_string().contains("locked"), "{r}");
    // Unknown and layer locks.
    let e = err(
        &mut s,
        json!({"op":"weights_normalize","object":"tube","lock":["uper"]}),
    );
    assert_eq!(e["field"], "lock", "{e}");
    assert!(e["hint"].as_str().unwrap().contains("upper"), "{e}");
    ok(
        &mut s,
        json!({"op":"vertex_group_add","object":"tube","group":"mask"}),
    );
    let e = err(
        &mut s,
        json!({"op":"weights_normalize","object":"tube","lock":["mask"]}),
    );
    assert_eq!(e["field"], "lock", "{e}");
}

#[test]
fn limit_clean_and_smooth() {
    let mut s = tube();
    ok(&mut s, json!({"op":"weights_normalize","object":"tube"}));
    // Smooth spreads both joints over more rings; sums stay 1.
    let r = ok(
        &mut s,
        json!({"op":"weights_smooth","object":"tube","factor":0.5,"repeat":4}),
    );
    assert!(r["weights"]["added"].as_u64().unwrap() > 0, "{r}");
    assert_eq!(r["weights"]["unnormalized"], 0, "{r}");
    for x in sums(&s, "tube") {
        assert!((x - 1.0).abs() < 1e-5, "{x}");
    }
    // Limit to 1: every vertex keeps its larger joint, weight 1.
    let r = ok(
        &mut s,
        json!({"op":"weights_limit","object":"tube","limit":1}),
    );
    assert_eq!(r["weights"]["max_influences"], 1, "{r}");
    assert_eq!(r["weights"]["unnormalized"], 0, "{r}");
    ok(&mut s, json!({"op":"undo"}));
    // N bigger than the influences: nothing removed, nothing renormalized.
    let r = ok(
        &mut s,
        json!({"op":"weights_limit","object":"tube","limit":8}),
    );
    assert_eq!(r["weights"]["removed"], 0, "{r}");
    // Clean small weights; keep_single keeps one per vertex.
    let r = ok(
        &mut s,
        json!({"op":"weights_clean","object":"tube","threshold":0.2,"normalize":true}),
    );
    assert!(r["weights"]["removed"].as_u64().unwrap() > 0, "{r}");
    assert_eq!(r["weights"]["unnormalized"], 0, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"weights_clean","object":"tube","threshold":1,"keep_single":true}),
    );
    assert_eq!(r["weights"]["unweighted"], 0, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"weights_clean","object":"tube","threshold":1}),
    );
    assert!(r["weights"]["unweighted"].as_u64().unwrap() > 0, "{r}");
    assert!(r["warnings"].to_string().contains("keep_single"), "{r}");
}

#[test]
fn smooth_one_joint_within_a_selection() {
    let mut s = tube();
    ok(&mut s, json!({"op":"weights_normalize","object":"tube"}));
    let before = snapshot(&s, "tube");
    let r = ok(
        &mut s,
        json!({"op":"weights_smooth","object":"tube","group":"lower","factor":1,"select":above(1.5)}),
    );
    assert_eq!(r["weights"]["group"], "lower", "{r}");
    let after = snapshot(&s, "tube");
    let m = &s.object("tube").unwrap().mesh;
    for v in m.vertices() {
        let y = m.positions()[v.index()][1];
        if y < 1.5 {
            assert_eq!(after[v.index()], before[v.index()], "vertex at y {y} moved");
        }
    }
}

#[test]
fn weight_layers_add_assign_smooth_rename_remove() {
    let mut s = tube();
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_add","object":"tube","group":"mask"}),
    );
    assert_eq!(r["weights"]["kind"], "layer", "{r}");
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"tube","group":"mask","weight":0.8,"select":above(1.9)}),
    );
    assert_eq!(r["weights"]["kind"], "layer", "{r}");
    let n = r["weights"]["changed"].as_u64().unwrap();
    assert!(n > 0, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"tube","group":"mask","weight":0.5,"mode":"add","select":above(1.9)}),
    );
    assert_eq!(r["weights"]["changed"], n, "{r}");
    let layer = |s: &Session, name: &str| -> Vec<f32> {
        s.object("tube")
            .unwrap()
            .mesh
            .attr(crate::attr::AttrDomain::Vertex, name)
            .and_then(|d| d.as_f32())
            .map(|v| v.to_vec())
            .unwrap_or_default()
    };
    assert!(layer(&s, "mask").contains(&1.0));
    let r = ok(
        &mut s,
        json!({"op":"weights_smooth","object":"tube","group":"mask","repeat":2}),
    );
    assert!(r["weights"]["changed"].as_u64().unwrap() > n, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"weights_clean","object":"tube","group":"mask","threshold":0.1}),
    );
    assert!(r["weights"]["removed"].as_u64().unwrap() > 0, "{r}");
    ok(
        &mut s,
        json!({"op":"vertex_group_rename","object":"tube","group":"mask","to":"scalp"}),
    );
    assert!(layer(&s, "mask").is_empty());
    assert!(!layer(&s, "scalp").is_empty());
    ok(
        &mut s,
        json!({"op":"vertex_group_remove_from","object":"tube","group":"scalp"}),
    );
    assert!(layer(&s, "scalp").iter().all(|&x| x == 0.0));
    ok(
        &mut s,
        json!({"op":"vertex_group_remove","object":"tube","group":"scalp"}),
    );
    assert!(layer(&s, "scalp").is_empty());
    // The skin weights were never touched.
    let r = ok(&mut s, json!({"op":"weights_normalize","object":"tube"}));
    assert_eq!(r["weights"]["unweighted"], 0, "{r}");
    // Undo back to before the remove brings the layer back.
    ok(&mut s, json!({"op":"undo","steps":2}));
    assert!(!layer(&s, "scalp").is_empty());
}

#[test]
fn removing_joints_and_vertices_from_groups() {
    let mut s = tube();
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_remove_from","object":"tube","group":"upper","select":above(0.7)}),
    );
    assert!(r["weights"]["removed"].as_u64().unwrap() > 0, "{r}");
    assert_eq!(r["weights"]["unweighted"], 0, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_remove_from","object":"tube","all":true,"select":below(0.1)}),
    );
    assert!(r["weights"]["unweighted"].as_u64().unwrap() > 0, "{r}");
    assert!(r["warnings"].to_string().contains("no weight"), "{r}");
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_remove","object":"tube","group":"lower"}),
    );
    assert_eq!(r["weights"]["kind"], "joint", "{r}");
    assert!(r["warnings"].to_string().contains("no weight"), "{r}");
    let m = &s.object("tube").unwrap().mesh;
    let w = m.skin_weights().unwrap();
    assert!(m
        .vertices()
        .all(|v| w.get(v.index()).iter().all(|i| i.bone == 0)));
    // The joint stays in the skeleton: it can be assigned again.
    ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"tube","group":"lower","select":above(1.0)}),
    );
}

#[test]
fn empty_selection_warns_and_changes_nothing() {
    let mut s = tube();
    let before = snapshot(&s, "tube");
    let far = json!({"in_box":{"min":[50,50,50],"max":[60,60,60]},"domain":"vertices"});
    for cmd in [
        json!({"op":"weights_normalize","object":"tube","select":far}),
        json!({"op":"weights_limit","object":"tube","limit":1,"select":far}),
        json!({"op":"weights_clean","object":"tube","threshold":1,"select":far}),
        json!({"op":"weights_smooth","object":"tube","select":far}),
        json!({"op":"vertex_group_assign","object":"tube","group":"upper","select":far}),
        json!({"op":"vertex_group_remove_from","object":"tube","all":true,"select":far}),
    ] {
        let r = ok(&mut s, cmd.clone());
        assert_eq!(r["weights"]["vertices"], 0, "{cmd}: {r}");
        assert_eq!(r["weights"]["changed"], 0, "{cmd}: {r}");
        assert!(
            r["warnings"].to_string().contains("no vertex"),
            "{cmd}: {r}"
        );
    }
    assert_eq!(snapshot(&s, "tube"), before);
}

#[test]
fn open_borders_ngons_and_a_full_vertex() {
    // An open grid (borders) and an n-gon disc, rigged to one joint each.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":6,"ny":6}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"circle","name":"disc","segments":9,"fill":"ngon","center":[3,0,0]}),
    );
    let joints: Vec<Value> = (0..10)
        .map(|k| {
            if k == 0 {
                json!({"name":"j0","head":[0,0,0]})
            } else {
                json!({"name":format!("j{k}"),"parent":format!("j{}", k - 1),"head":[0,k as f32 * 0.1,0]})
            }
        })
        .collect();
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"chain","joints":joints}),
    );
    for k in 0..9 {
        ok(
            &mut s,
            json!({"op":"vertex_group_assign","object":"g","group":format!("j{k}"),"weight":0.1 + k as f32 * 0.01,"skeleton":"chain"}),
        );
    }
    // Eight joints per vertex: the ninth took the smallest's place.
    let m = &s.object("g").unwrap().mesh;
    let w = m.skin_weights().unwrap();
    assert!(m.vertices().all(|v| w.get(v.index()).len() == 8));
    // A smaller ninth weight does not fit: skipped, warned.
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"g","group":"j9","weight":0.01}),
    );
    assert_eq!(r["weights"]["changed"], 0, "{r}");
    assert!(r["warnings"].to_string().contains("kept theirs"), "{r}");
    // Smoothing an open grid keeps every vertex at 8 joints and its sum.
    let before = sums(&s, "g");
    ok(
        &mut s,
        json!({"op":"weights_smooth","object":"g","repeat":3}),
    );
    for (a, b) in before.iter().zip(sums(&s, "g")) {
        assert!((a - b).abs() < 1e-5);
    }
    let r = ok(&mut s, json!({"op":"weights_limit","object":"g"}));
    assert_eq!(r["weights"]["max_influences"], 4, "{r}");
    // The n-gon disc.
    ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"disc","group":"j0","skeleton":"chain"}),
    );
    ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"disc","group":"j1","weight":0.5,"select":{"vertices":[0,1,2]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"weights_smooth","object":"disc","factor":1}),
    );
    assert!(r["weights"]["changed"].as_u64().unwrap() > 0, "{r}");
    let r = ok(&mut s, json!({"op":"weights_normalize","object":"disc"}));
    assert_eq!(r["weights"]["unnormalized"], 0, "{r}");
}

#[test]
fn errors_name_the_field() {
    let mut s = tube();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    // Not skinned.
    for cmd in [
        json!({"op":"weights_normalize","object":"box"}),
        json!({"op":"weights_limit","object":"box"}),
        json!({"op":"weights_clean","object":"box","threshold":0.1}),
        json!({"op":"weights_smooth","object":"box"}),
        json!({"op":"vertex_group_remove_from","object":"box","all":true}),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["field"], "object", "{cmd}: {e}");
        assert!(e["hint"].as_str().unwrap().contains("auto_weights"), "{e}");
    }
    let e = err(
        &mut s,
        json!({"op":"vertex_group_assign","object":"box","group":"upper"}),
    );
    assert_eq!(e["field"], "group", "{e}");
    assert!(e["hint"].as_str().unwrap().contains("skeleton"), "{e}");
    // Ranges.
    for (cmd, field) in [
        (
            json!({"op":"weights_limit","object":"tube","limit":0}),
            "limit",
        ),
        (
            json!({"op":"weights_limit","object":"tube","limit":9}),
            "limit",
        ),
        (
            json!({"op":"weights_clean","object":"tube","threshold":1.5}),
            "threshold",
        ),
        (
            json!({"op":"weights_clean","object":"tube","threshold":-0.1}),
            "threshold",
        ),
        (
            json!({"op":"weights_smooth","object":"tube","factor":2}),
            "factor",
        ),
        (
            json!({"op":"weights_smooth","object":"tube","repeat":0}),
            "repeat",
        ),
        (
            json!({"op":"weights_smooth","object":"tube","repeat":1001}),
            "repeat",
        ),
        (
            json!({"op":"vertex_group_assign","object":"tube","group":"upper","weight":1.5}),
            "weight",
        ),
        (
            json!({"op":"vertex_group_remove_from","object":"tube"}),
            "group",
        ),
        (
            json!({"op":"vertex_group_remove_from","object":"tube","group":"upper","all":true}),
            "group",
        ),
        (
            json!({"op":"weights_smooth","object":"tube","group":"elbow"}),
            "group",
        ),
        (
            json!({"op":"vertex_group_remove","object":"tube","group":"elbow"}),
            "group",
        ),
        (
            json!({"op":"vertex_group_rename","object":"tube","group":"upper","to":"arm"}),
            "group",
        ),
        (
            json!({"op":"vertex_group_add","object":"tube","group":"upper"}),
            "group",
        ),
        (
            json!({"op":"vertex_group_add","object":"tube","group":""}),
            "group",
        ),
        (
            json!({"op":"vertex_group_add","object":"tube","group":"shape_key:x"}),
            "group",
        ),
        (
            json!({"op":"vertex_group_assign","object":"tube","group":"elbow"}),
            "group",
        ),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["field"], field, "{cmd}: {e}");
        assert_eq!(e["code"], "invalid_argument", "{cmd}: {e}");
    }
    // Unknown group: the hint names the nearest.
    let e = err(
        &mut s,
        json!({"op":"weights_smooth","object":"tube","group":"lowr"}),
    );
    assert!(e["hint"].as_str().unwrap().contains("lower"), "{e}");
    // Another skeleton.
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"other","joints":[{"name":"a","head":[0,0,0],"tail":[0,1,0]}]}),
    );
    let e = err(
        &mut s,
        json!({"op":"vertex_group_assign","object":"tube","group":"a","skeleton":"other"}),
    );
    assert_eq!(e["field"], "skeleton", "{e}");
    let e = err(
        &mut s,
        json!({"op":"vertex_group_assign","object":"box","group":"a","skeleton":"nope"}),
    );
    assert_eq!(e["field"], "skeleton", "{e}");
    // A rename onto a taken name.
    ok(
        &mut s,
        json!({"op":"vertex_group_add","object":"tube","group":"m1"}),
    );
    ok(
        &mut s,
        json!({"op":"vertex_group_add","object":"tube","group":"m2"}),
    );
    let e = err(
        &mut s,
        json!({"op":"vertex_group_rename","object":"tube","group":"m1","to":"m2"}),
    );
    assert_eq!(e["field"], "to", "{e}");
    // Unknown fields are parse errors.
    let e = err(
        &mut s,
        json!({"op":"weights_limit","object":"tube","limt":2}),
    );
    assert_eq!(e["code"], "parse", "{e}");
}

#[test]
fn brief_replies_keep_the_weights_payload() {
    let mut s = tube();
    let out: Value = serde_json::from_str(
        &s.apply_json(r#"{"op":"weights_normalize","object":"tube","reply":"brief"}"#),
    )
    .unwrap();
    assert_eq!(out["ok"], true, "{out}");
    assert!(out.to_string().contains("\"weights\""), "{out}");
}

#[test]
fn same_bits_every_run() {
    let run_once = || {
        let mut s = tube();
        for c in [
            json!({"op":"weights_normalize","object":"tube"}),
            json!({"op":"weights_smooth","object":"tube","factor":0.37,"repeat":5}),
            json!({"op":"weights_clean","object":"tube","threshold":0.05,"keep_single":true,"normalize":true}),
            json!({"op":"weights_limit","object":"tube","limit":1,"normalize":false}),
        ] {
            ok(&mut s, c);
        }
        snapshot(&s, "tube")
    };
    assert_eq!(run_once(), run_once());
}

#[cfg(feature = "weights")]
#[test]
fn bone_heat_weights_edit_cleanly() {
    use crate::io::base64;
    const ARM_OBJ: &str = include_str!("../../../../testdata/synth/arm.obj");
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"import_obj","name":"arm","data":base64::encode(ARM_OBJ.as_bytes())}),
    );
    ok(
        &mut s,
        json!({"op":"auto_weights","objects":["arm"],"skeleton":"rig","joints":[{"name":"upper","head":[0,0,0]},{"name":"lower","parent":"upper","head":[0,1,0],"tail":[0,2,0]}]}),
    );
    // Bone heat already sums to 1 with at most 4 influences.
    let r = ok(&mut s, json!({"op":"weights_normalize","object":"arm"}));
    assert_eq!(r["weights"]["unnormalized"], 0, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"weights_smooth","object":"arm","factor":0.5,"repeat":2}),
    );
    assert_eq!(r["weights"]["unnormalized"], 0, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"weights_limit","object":"arm","limit":1}),
    );
    assert_eq!(r["weights"]["max_influences"], 1, "{r}");
    let p = ok(
        &mut s,
        json!({"op":"pose","object":"arm","rotations":{"lower":[45,0,0]}}),
    );
    assert!(p["pose"]["max_offset"].as_f64().unwrap() > 0.3, "{p}");
}
