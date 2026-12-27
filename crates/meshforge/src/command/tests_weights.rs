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

/// Index of object `name` in the session.
fn index_of(s: &Session, name: &str) -> usize {
    s.objects.iter().position(|o| o.name == name).unwrap()
}

/// Vertices of `object` holding one joint more than once.
fn repeats(s: &Session, object: &str) -> Vec<usize> {
    let w = s.object(object).unwrap().mesh.skin_weights().unwrap();
    (0..w.len())
        .filter(|&v| {
            let r = w.get(v);
            (1..r.len()).any(|k| r[..k].iter().any(|x| x.bone == r[k].bone))
        })
        .collect()
}

#[test]
fn a_repeated_joint_over_4_entries_warns_on_a_4_wide_export() {
    use crate::skin::Influence;
    let mut s = tube();
    // Five raw entries, two distinct joints: [0, 0, 0, 0, 1].
    let i = index_of(&s, "tube");
    let m = &mut s.obj_mut(i).mesh;
    let mut w = m.skin_weights().unwrap().clone();
    let row: Vec<Influence> = [0u16, 0, 0, 0, 1]
        .iter()
        .map(|&bone| Influence { bone, weight: 0.2 })
        .collect();
    for v in 0..w.len() {
        w.set(v, &row).unwrap();
    }
    m.set_skin_weights(w).unwrap();
    let ex = ok(
        &mut s,
        json!({"op":"export_glb","objects":["tube"],"max_influences":8}),
    );
    let mut t = Session::new();
    ok(
        &mut t,
        json!({"op":"import_gltf","name":"a","data":ex["glb_base64"]}),
    );
    assert!(!repeats(&t, "a").is_empty(), "the import keeps the repeat");
    // Width 4 trims a real entry (export does not merge repeats): warned.
    let ex = ok(&mut t, json!({"op":"export_glb","objects":["a"]}));
    assert!(
        ex["warnings"]
            .to_string()
            .contains("more than 4 skin influences"),
        "{ex}"
    );
}

#[test]
fn a_joint_repeated_in_an_imported_glb_is_merged() {
    use crate::skin::Influence;
    let mut s = tube();
    // A glTF file with JOINTS_0 = [0, 0, 1, ..]: written from weights that
    // list joint 0 twice on every vertex.
    let i = index_of(&s, "tube");
    let m = &mut s.obj_mut(i).mesh;
    let mut w = m.skin_weights().unwrap().clone();
    for v in 0..w.len() {
        w.set(
            v,
            &[
                Influence {
                    bone: 0,
                    weight: 0.3,
                },
                Influence {
                    bone: 0,
                    weight: 0.2,
                },
                Influence {
                    bone: 1,
                    weight: 0.4,
                },
            ],
        )
        .unwrap();
    }
    m.set_skin_weights(w).unwrap();
    let ex = ok(&mut s, json!({"op":"export_glb","objects":["tube"]}));
    let import = |name: &str| {
        let mut t = Session::new();
        ok(
            &mut t,
            json!({"op":"import_gltf","name":name,"data":ex["glb_base64"]}),
        );
        assert!(!repeats(&t, name).is_empty(), "the import keeps the repeat");
        t
    };
    // Limit 1 keeps one influence per vertex: joint 0 with 0.5 (the sum).
    let mut t = import("a");
    ok(
        &mut t,
        json!({"op":"weights_limit","object":"a","limit":1,"normalize":false}),
    );
    let w = t.object("a").unwrap().mesh.skin_weights().unwrap();
    for v in t.object("a").unwrap().mesh.vertices() {
        let r = w.get(v.index());
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!(r[0].bone, 0);
        assert!((r[0].weight - 0.5 / 0.9).abs() < 1e-5, "{r:?}");
    }
    // Replace sets the joint's one weight (both copies before).
    let mut t = import("b");
    ok(
        &mut t,
        json!({"op":"vertex_group_assign","object":"b","group":"upper","weight":0.25}),
    );
    assert!(repeats(&t, "b").is_empty());
    let w = t.object("b").unwrap().mesh.skin_weights().unwrap();
    for v in t.object("b").unwrap().mesh.vertices() {
        let on0: Vec<f32> = w
            .get(v.index())
            .iter()
            .filter(|x| x.bone == 0)
            .map(|x| x.weight)
            .collect();
        assert_eq!(on0, vec![0.25]);
    }
}

#[test]
fn edited_weights_export_to_glb() {
    use crate::io::base64;
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"c","radius":0.2,"height":2,"segments":8,"center":[0,1,0]}),
    );
    ok(
        &mut s,
        json!({"op":"loop_cut","object":"c","select":{"edges":"vertical"},"cuts":7}),
    );
    let joints: Vec<Value> = (0..7)
        .map(|k| {
            let mut j = json!({"name":format!("j{k}"),"head":[0, k as f32 * 2.0 / 7.0, 0]});
            if k > 0 {
                j["parent"] = json!(format!("j{}", k - 1));
            }
            if k == 6 {
                j["tail"] = json!([0, 2, 0]);
            }
            j
        })
        .collect();
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"rig","joints":joints}),
    );
    // Overlapping bands: the middle rings carry 6 joints.
    for k in 0..7 {
        let lo = k as f32 * 0.15;
        ok(
            &mut s,
            json!({"op":"vertex_group_assign","object":"c","group":format!("j{k}"),"weight":0.1 + 0.05 * k as f32,"skeleton":"rig","select":{"in_box":{"min":[-9,lo,-9],"max":[9,lo + 1.2,9]},"domain":"vertices"}}),
        );
    }
    let r = ok(&mut s, json!({"op":"weights_normalize","object":"c"}));
    let most = r["weights"]["max_influences"].as_u64().unwrap();
    assert!((5..=8).contains(&most), "{r}");
    // The top ring unweighted, and a weight layer.
    ok(
        &mut s,
        json!({"op":"vertex_group_remove_from","object":"c","all":true,"select":above(1.95)}),
    );
    ok(
        &mut s,
        json!({"op":"vertex_group_add","object":"c","group":"mask"}),
    );
    ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"c","group":"mask","weight":0.5,"select":below(0.5)}),
    );
    // Default: 4 per vertex, with a warning.
    let ex = ok(&mut s, json!({"op":"export_glb"}));
    assert!(
        ex["warnings"]
            .to_string()
            .contains("more than 4 skin influences"),
        "{ex}"
    );
    let glb = base64::decode(ex["glb_base64"].as_str().unwrap()).unwrap();
    let back = crate::io::gltf::import(&glb).unwrap();
    assert_eq!(
        back.objects[0]
            .mesh
            .skin_weights()
            .unwrap()
            .max_influences(),
        4
    );
    // 8: JOINTS_1 holds the rest.
    let ex = ok(&mut s, json!({"op":"export_glb","max_influences":8}));
    assert!(
        !ex["warnings"].to_string().contains("skin influences"),
        "{ex}"
    );
    let glb = base64::decode(ex["glb_base64"].as_str().unwrap()).unwrap();
    let text = String::from_utf8_lossy(&glb);
    assert!(text.contains("JOINTS_1"), "no JOINTS_1");
    let back = crate::io::gltf::import(&glb).unwrap();
    let bm = &back.objects[0].mesh;
    let w = bm.skin_weights().unwrap();
    assert_eq!(w.max_influences() as u64, most);
    // Every vertex sums to 1 (glTF requires it); unweighted vertices bind fully
    // to joint 0, as in the 4-wide path.
    let mut top = 0;
    for v in bm.vertices() {
        let r = w.get(v.index());
        let sum: f32 = r.iter().map(|x| x.weight).sum();
        assert!((sum - 1.0).abs() < 1e-4, "{sum}");
        if bm.position(v)[1] > 1.95 {
            top += 1;
            assert_eq!(r.len(), 1, "{r:?}");
            assert_eq!(r[0].bone, 0);
            assert_eq!(r[0].weight, 1.0);
        }
    }
    assert!(top > 0);
    let e = err(&mut s, json!({"op":"export_glb","max_influences":6}));
    assert_eq!(e["field"], "max_influences", "{e}");
}

#[test]
fn a_layer_and_a_joint_of_the_same_name_after_a_later_bind() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"c","radius":0.2,"height":2,"center":[0,1,0]}),
    );
    // A layer named like a joint that comes later.
    ok(
        &mut s,
        json!({"op":"vertex_group_add","object":"c","group":"lower"}),
    );
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"rig","joints":[{"name":"upper","head":[0,0,0]},{"name":"lower","parent":"upper","head":[0,1,0],"tail":[0,2,0]}]}),
    );
    ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"c","group":"upper","skeleton":"rig"}),
    );
    // The layer wins while it exists.
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"c","group":"lower","weight":0.5,"select":above(1.0)}),
    );
    assert_eq!(r["weights"]["kind"], "layer", "{r}");
    let w = s.object("c").unwrap().mesh.skin_weights().unwrap();
    assert!(w.iter().all(|(_, r)| r.iter().all(|x| x.bone == 0)));
    let r = ok(
        &mut s,
        json!({"op":"weights_smooth","object":"c","group":"lower"}),
    );
    assert_eq!(r["weights"]["kind"], "layer", "{r}");
    // Removed, the name means the joint.
    ok(
        &mut s,
        json!({"op":"vertex_group_remove","object":"c","group":"lower"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"c","group":"lower","weight":0.5,"select":above(1.0)}),
    );
    assert_eq!(r["weights"]["kind"], "joint", "{r}");
    // A new layer of a joint's name is refused.
    let e = err(
        &mut s,
        json!({"op":"vertex_group_add","object":"c","group":"lower"}),
    );
    assert_eq!(e["field"], "group", "{e}");
}

#[test]
fn review_follow_ups_bind_clean_and_work_cap() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"prop"}),
    );
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"rig","joints":[{"name":"hand","head":[0,0,0],"tail":[0,1,0]}]}),
    );
    // Nothing chosen: no binding, and the reply says so.
    let r = ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"prop","group":"hand","skeleton":"rig","select":{"in_box":{"min":[50,50,50],"max":[51,51,51]},"domain":"vertices"}}),
    );
    assert!(r["warnings"].to_string().contains("not bound"), "{r}");
    assert!(s.object("prop").unwrap().skeleton.is_none());
    assert!(s.object("prop").unwrap().mesh.skin_weights().is_none());
    // Clean on a layer ignores keep_single and normalize, and says so.
    ok(
        &mut s,
        json!({"op":"vertex_group_add","object":"prop","group":"m"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"weights_clean","object":"prop","group":"m","threshold":0.1,"keep_single":true}),
    );
    assert!(r["warnings"].to_string().contains("keep_single"), "{r}");
    // The work cap: vertices x repeat.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":400,"ny":400}),
    );
    ok(
        &mut s,
        json!({"op":"vertex_group_assign","object":"g","group":"hand","skeleton":"rig"}),
    );
    let e = err(
        &mut s,
        json!({"op":"weights_smooth","object":"g","repeat":1000}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "repeat", "{e}");
    assert!(!e.to_string().contains("selection"), "{e}");
    // Out of range comes before the work cap.
    let e = err(
        &mut s,
        json!({"op":"weights_smooth","object":"g","repeat":1001}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "repeat", "{e}");
    let e = err(
        &mut s,
        json!({"op":"weights_smooth","object":"g","repeat":1000,"factor":1.5}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "factor", "{e}");
    // NaN can't come through JSON: build the command directly.
    let nan = Command::WeightsSmooth {
        object: "g".into(),
        group: None,
        factor: Some(f32::NAN),
        repeat: Some(1000),
        select: None,
    };
    assert!(s.check_weight_edit_work(&nan).is_ok());
    // factor 0 does no passes, so it is never over the cap.
    ok(
        &mut s,
        json!({"op":"weights_smooth","object":"g","repeat":1000,"factor":0}),
    );
}

/// A bar along x with `arm_l` (positive side) and `arm_r`, the left half
/// weighted by a falloff, the right half bound to `arm_r` alone.
fn bar() -> Session {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_skeleton","name":"rig","joints":[
        {"name":"mid","head":[0,0,0]},
        {"name":"arm_l","parent":"mid","head":[1,0,0]},
        {"name":"arm_r","parent":"mid","head":[-1,0,0]}]}));
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"bar","nx":8,"ny":2,"size_x":4,"size_y":2}));
    ok(&mut s, json!({"op":"vertex_group_assign","object":"bar","group":"mid","skeleton":"rig"}));
    for (x, w) in [(0.9, 0.25), (1.9, 0.75)] {
        ok(&mut s, json!({"op":"vertex_group_assign","object":"bar","group":"arm_l","weight":w,
            "select":{"in_box":{"min":[x,-9,-9],"max":[9,9,9]},"domain":"vertices"}}));
    }
    ok(&mut s, json!({"op":"weights_normalize","object":"bar","lock":["arm_l"]}));
    s
}

/// (position, weight on `joint`) of every vertex.
fn on(s: &Session, joint: u16) -> Vec<(Point3, f32)> {
    let m = &s.object("bar").unwrap().mesh;
    let w = m.skin_weights().unwrap();
    m.vertices()
        .map(|v| {
            let x = w.get(v.index()).iter().find(|i| i.bone == joint);
            (m.position(v), x.map_or(0.0, |i| i.weight))
        })
        .collect()
}

#[test]
fn mirror_copies_a_side_and_swaps_back() {
    let mut s = bar();
    let before = (on(&s, 0), on(&s, 1), on(&s, 2));
    assert!(before.2.iter().all(|x| x.1 == 0.0));
    let r = ok(&mut s, json!({"op":"weights_mirror","object":"bar","from":"positive"}));
    assert!(r["weights"].get("unmatched").is_none(), "{r}");
    assert_eq!(r["weights"]["unnormalized"], 0, "{r}");
    let (l, r2) = (on(&s, 1), on(&s, 2));
    assert_eq!(l, before.1, "the source side is untouched");
    for (p, w) in &r2 {
        let twin = l.iter().find(|(q, _)| *q == [-p[0], p[1], p[2]]).unwrap();
        assert_eq!(*w, twin.1, "{p:?}");
    }
    // Symmetric now: swapping the sides changes nothing.
    let r = ok(&mut s, json!({"op":"weights_mirror","object":"bar"}));
    assert_eq!(r["weights"]["changed"], 0, "{r}");
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!((on(&s, 0), on(&s, 1), on(&s, 2)), before);
    // Swapping twice is where it started; once puts it on the other side.
    ok(&mut s, json!({"op":"weights_mirror","object":"bar"}));
    assert!(on(&s, 1).iter().all(|x| x.1 == 0.0));
    ok(&mut s, json!({"op":"weights_mirror","object":"bar"}));
    assert_eq!((on(&s, 0), on(&s, 1), on(&s, 2)), before);
}

#[test]
fn mirror_warns_about_unmatched_vertices_and_joints() {
    let mut s = bar();
    ok(&mut s, json!({"op":"transform","object":"bar","target":"object","translate":[0.3,0,0]}));
    let r = ok(&mut s, json!({"op":"weights_mirror","object":"bar"}));
    assert_eq!(r["weights"]["unmatched"], r["weights"]["vertices"], "{r}");
    assert_eq!(r["weights"]["changed"], 0);
    assert!(r["warnings"][0].as_str().unwrap().contains("tolerance"), "{r}");
    let e = err(&mut s, json!({"op":"weights_mirror","object":"bar","group":"arm_l"}));
    assert_eq!(e["field"], "group");
    let e = err(&mut s, json!({"op":"weights_mirror","object":"bar","tolerance":0}));
    assert_eq!(e["field"], "tolerance");
}

#[test]
fn adjust_levels_inverts_and_quantizes() {
    let mut s = bar();
    let before = on(&s, 1);
    // Blender's levels: (w + offset) x gain, clamped.
    ok(&mut s, json!({"op":"weights_adjust","object":"bar","group":"arm_l","offset":-0.25,"gain":1.5}));
    for ((_, a), (_, b)) in on(&s, 1).iter().zip(&before) {
        let want = if *b == 0.75 { 0.75 } else { 0.0 };
        assert_eq!(*a, want, "{b}");
    }
    ok(&mut s, json!({"op":"undo"}));
    // Invert fills the vertices without the joint and empties full ones.
    let r = ok(&mut s, json!({"op":"weights_adjust","object":"bar","group":"arm_l","invert":true}));
    for ((_, a), (_, b)) in on(&s, 1).iter().zip(&before) {
        assert_eq!(*a, 1.0 - b);
    }
    assert!(r["weights"]["added"].as_u64().unwrap() > 0, "{r}");
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"weights_adjust","object":"bar","steps":2,"normalize":true}));
    assert!(on(&s, 1).iter().all(|x| [0.0, 0.5, 1.0].contains(&x.1)));
    // A layer: a mask inverted.
    ok(&mut s, json!({"op":"vertex_group_add","object":"bar","group":"mask"}));
    let r = ok(&mut s, json!({"op":"weights_adjust","object":"bar","group":"mask","invert":true}));
    assert_eq!(r["weights"]["changed"], r["weights"]["vertices"], "{r}");
    for (c, f) in [
        (json!({}), "gain"),
        (json!({"invert":true}), "invert"),
        (json!({"offset":2}), "offset"),
        (json!({"gain":-1}), "gain"),
        (json!({"steps":0}), "steps"),
        (json!({"gain":2,"group":"nope"}), "group"),
    ] {
        let mut cmd = json!({"op":"weights_adjust","object":"bar"});
        cmd.as_object_mut().unwrap().extend(c.as_object().unwrap().clone());
        assert_eq!(err(&mut s, cmd)["field"], f);
    }
}
