//! Command tests for the live `boolean` modifier: operands by name, order,
//! re-evaluation after operand edits, undo, rename, delete and refusals.

use super::*;
use crate::ops::signed_volume;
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

fn bx(s: &mut Session, name: &str, size: [f32; 3], center: [f32; 3]) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":name,"size":size,"center":center}),
    );
}

fn vol(s: &Session, name: &str) -> f64 {
    signed_volume(&s.object(name).unwrap().evaluated())
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-4
}

fn changed(r: &Value) -> Vec<String> {
    r["changed_objects"]
        .as_array()
        .map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect())
        .unwrap_or_default()
}

/// plate: 2 x 1 x 1 at the origin; cutter: 1 x 2 x 2 at x = 1 (cuts a
/// quarter of the plate).
fn plate_and_cutter(s: &mut Session) {
    bx(s, "plate", [2.0, 1.0, 1.0], [0.0, 0.0, 0.0]);
    bx(s, "cutter", [1.0, 2.0, 2.0], [1.0, 0.0, 0.0]);
}

#[test]
fn live_difference_follows_the_operand_and_undo() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"difference"}}),
    );
    assert_eq!(r["modifiers"]["stack"][0]["with"], "cutter");
    assert!(r["modifiers"]["stages"][0].get("error").is_none(), "{r}");
    assert!(close(vol(&s, "plate"), 1.5), "{}", vol(&s, "plate"));
    // Non-destructive: the cage and the operand are unchanged.
    assert_eq!(s.object("plate").unwrap().mesh.num_faces(), 6);
    assert!(close(signed_volume(&s.object("plate").unwrap().mesh), 2.0));
    assert!(close(signed_volume(&s.object("cutter").unwrap().mesh), 4.0));
    // Moving the operand re-evaluates the plate, which the reply lists.
    let r = ok(
        &mut s,
        json!({"op":"transform","object":"cutter","target":"object","translate":[0.25,0,0]}),
    );
    assert_eq!(changed(&r), vec!["cutter", "plate"]);
    assert!(close(vol(&s, "plate"), 1.75), "{}", vol(&s, "plate"));
    // Undo moves it back, and the plate follows.
    let r = ok(&mut s, json!({"op":"undo"}));
    assert!(changed(&r).contains(&"plate".to_string()), "{r}");
    assert!(close(vol(&s, "plate"), 1.5));
    ok(&mut s, json!({"op":"redo"}));
    assert!(close(vol(&s, "plate"), 1.75));
    // An edit that changes nothing the plate sees leaves it out.
    bx(&mut s, "other", [1.0, 1.0, 1.0], [5.0, 0.0, 0.0]);
    let r = ok(
        &mut s,
        json!({"op":"transform","object":"other","target":"object","translate":[1,0,0]}),
    );
    assert_eq!(changed(&r), vec!["other"]);
    // apply_modifier bakes the cut into the cage.
    let r = ok(
        &mut s,
        json!({"op":"apply_modifier","object":"plate","index":0}),
    );
    assert_eq!(r["renumbered"], true);
    assert!(s.object("plate").unwrap().modifiers.is_empty());
    assert!(close(signed_volume(&s.object("plate").unwrap().mesh), 1.75));
}

#[test]
fn mirror_before_or_after_the_boolean() {
    // A box at x in [0.5, 1.5]; the cutter takes x in [0.5, 0.75] of it.
    let mut s = Session::new();
    bx(&mut s, "a", [1.0, 1.0, 1.0], [1.0, 0.0, 0.0]);
    bx(&mut s, "cutter", [1.0, 2.0, 2.0], [0.25, 0.0, 0.0]);
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"b"}));
    let mirror = json!({"type":"mirror","axis":"x"});
    let cut = json!({"type":"boolean","with":"cutter","mode":"difference"});
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"a","modifiers":[mirror.clone(), cut.clone()]}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"b","modifiers":[cut, mirror]}),
    );
    assert!(close(vol(&s, "a"), 1.75), "{}", vol(&s, "a"));
    assert!(close(vol(&s, "b"), 1.5), "{}", vol(&s, "b"));
    // move_modifier swaps the order back.
    ok(
        &mut s,
        json!({"op":"move_modifier","object":"b","from":1,"to":0}),
    );
    assert!(close(vol(&s, "b"), 1.75));
}

#[test]
fn the_operand_is_read_with_its_own_modifiers() {
    let mut s = Session::new();
    bx(&mut s, "bar", [4.0, 1.0, 1.0], [1.5, 0.0, 0.0]);
    // A thin slab cutter, repeated 3 times along x by its own array.
    bx(&mut s, "slab", [0.2, 2.0, 2.0], [0.0, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"bar","modifier":{"type":"boolean","with":"slab","mode":"difference"}}),
    );
    assert!(close(vol(&s, "bar"), 4.0 - 0.2), "{}", vol(&s, "bar"));
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"slab","modifier":{"type":"array","count":3,"offset":[1,0,0]}}),
    );
    assert!(changed(&r).contains(&"bar".to_string()), "{r}");
    assert!(close(vol(&s, "bar"), 4.0 - 0.6), "{}", vol(&s, "bar"));
    // Chains: a third object cut by the (cut) bar.
    bx(&mut s, "block", [6.0, 0.5, 0.5], [1.5, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"block","modifier":{"type":"boolean","with":"bar","mode":"intersection"}}),
    );
    // block ∩ (bar - 3 slabs): x in [-0.5, 3.5] minus 3 x 0.2, area 0.25.
    assert!(
        close(vol(&s, "block"), (4.0 - 0.6) * 0.25),
        "{}",
        vol(&s, "block")
    );
    // Disabling the slab's array reaches block through bar.
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"slab","index":0,"enabled":false}),
    );
    assert!(changed(&r).contains(&"block".to_string()), "{r}");
    assert!(close(vol(&s, "block"), (4.0 - 0.2) * 0.25));
}

#[test]
fn refused_operands_name_the_field() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"plate","mode":"union"}}),
    );
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "modifier.with");
    assert!(e["reason"].as_str().unwrap().contains("its own"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"nope","mode":"union"}}),
    );
    assert_eq!(e["field"], "modifier.with");
    assert!(e["valid_range"].as_str().unwrap().contains("cutter"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"","mode":"union"}}),
    );
    assert_eq!(e["field"], "modifier.with");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter"}}),
    );
    assert_eq!(e["code"], "parse", "{e}");
    // Cycles, direct and through a third object, even when disabled.
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"difference","enabled":false}}),
    );
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"cutter","modifier":{"type":"boolean","with":"plate","mode":"union"}}),
    );
    assert_eq!(e["field"], "modifier.with");
    assert!(e["reason"].as_str().unwrap().contains("cycle"), "{e}");
    bx(&mut s, "third", [1.0, 1.0, 1.0], [0.0, 3.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"cutter","modifier":{"type":"boolean","with":"third","mode":"union"}}),
    );
    let e = err(
        &mut s,
        json!({"op":"set_modifiers","object":"third","modifiers":[{"type":"subdivide"},{"type":"boolean","with":"plate","mode":"union"}]}),
    );
    assert_eq!(e["field"], "modifiers[1].with");
    // set_modifier: a partial change names set.with, a whole one modifier.with.
    bx(&mut s, "fourth", [1.0, 1.0, 1.0], [0.0, -3.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"third","modifier":{"type":"boolean","with":"fourth","mode":"union"}}),
    );
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"third","index":0,"set":{"with":"plate"}}),
    );
    assert_eq!(e["field"], "set.with", "{e}");
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"third","index":0,"modifier":{"type":"boolean","with":"third","mode":"union"}}),
    );
    assert_eq!(e["field"], "modifier.with", "{e}");
    // Nothing changed by the refusals.
    assert_eq!(s.object("third").unwrap().modifiers.len(), 1);
    // cutter -> third -> cutter would close a cycle too.
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"third","index":0,"set":{"with":"cutter"}}),
    );
    assert!(e["reason"].as_str().unwrap().contains("cycle"), "{e}");
}

#[test]
fn rename_follows_and_delete_warns() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"difference"}}),
    );
    ok(
        &mut s,
        json!({"op":"rename_object","object":"cutter","name":"drill"}),
    );
    let st = s.object("plate").unwrap().modifiers.entries().to_vec();
    assert!(
        matches!(&st[0].kind, crate::modifiers::ModifierKind::Boolean { with, .. } if with == "drill")
    );
    assert!(close(vol(&s, "plate"), 1.5));
    ok(&mut s, json!({"op":"undo"}));
    let st = s.object("plate").unwrap().modifiers.entries().to_vec();
    assert!(
        matches!(&st[0].kind, crate::modifiers::ModifierKind::Boolean { with, .. } if with == "cutter")
    );
    assert!(close(vol(&s, "plate"), 1.5));
    // Deleting the operand: the stage passes its input through, warned.
    let r = ok(&mut s, json!({"op":"delete_object","object":"cutter"}));
    let w = r["warnings"].to_string();
    assert!(
        w.contains("'plate' modifier 0 (boolean) used 'cutter'"),
        "{w}"
    );
    assert!(changed(&r).contains(&"plate".to_string()), "{r}");
    assert!(close(vol(&s, "plate"), 2.0));
    let q = ok(
        &mut s,
        json!({"op":"set_modifier","object":"plate","index":0,"enabled":true}),
    );
    let e = q["modifiers"]["stages"][0]["error"].as_str().unwrap();
    assert!(e.contains("'cutter' does not exist"), "{e}");
    assert!(q["warnings"].to_string().contains("failed and was skipped"));
    // A new object under the old name is picked up.
    bx(&mut s, "cutter", [1.0, 2.0, 2.0], [-1.0, 0.0, 0.0]);
    assert!(close(vol(&s, "plate"), 1.5));
    // Undo twice: the deleted cutter at x = 1 is back and cuts again.
    ok(&mut s, json!({"op":"undo","steps":3}));
    assert!(s.object("cutter").is_some());
    assert!(close(vol(&s, "plate"), 1.5));
}

#[test]
fn open_operands_and_inputs_are_reported() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"sheet","nx":2,"ny":2}),
    );
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"sheet","mode":"union"}}),
    );
    let e = r["modifiers"]["stages"][0]["error"].as_str().unwrap();
    assert!(e.contains("operand 'sheet' is open"), "{e}");
    assert!(close(vol(&s, "plate"), 2.0));
    // An open cage, closed by a solidify before the boolean, works.
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"sheet","modifier":{"type":"boolean","with":"cutter","mode":"union"}}),
    );
    let e = r["modifiers"]["stages"][0]["error"].as_str().unwrap();
    assert!(e.contains("the stage's input is open"), "{e}");
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"sheet","index":0,"modifier":{"type":"solidify","thickness":0.1}}),
    );
    assert!(r["modifiers"]["stages"][1].get("error").is_none(), "{r}");
}

#[test]
fn boolean_modifier_budget_counts_the_operand() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":32,"rings":16}),
    );
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"ball","mode":"union"}}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "modifier");
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"union"}}),
    );
}

/// The command-api.md example, run as written.
#[test]
fn doc_example_runs() {
    let mut s = Session::new();
    let out = s.apply_json(r#"[
  {"op":"create_primitive","kind":"cube","name":"bracket","size":[2,0.2,1]},
  {"op":"create_primitive","kind":"cylinder","name":"bore","radius":0.15,"height":1,"center":[0.5,0,0]},
  {"op":"add_modifier","object":"bracket","modifier":{"type":"boolean","with":"bore","mode":"difference"}},
  {"op":"add_modifier","object":"bracket","modifier":{"type":"bevel","width":0.02,"angle_deg":30}},
  {"op":"transform","object":"bore","target":"object","translate":[0.2,0,0]}
]"#);
    assert!(out.contains(r#""ok":true"#), "{out}");
    let p = s.object("bracket").unwrap();
    let info = p.modifiers_info();
    assert!(
        info.stages.iter().all(|st| st.error.is_none()),
        "{:?}",
        info.stages
    );
    let ev = p.evaluated();
    assert!(ev.boundary_loops().is_empty());
    ev.validate().unwrap();
    // The plate (0.4) minus the hole (about 0.014) and the chamfers.
    let v = signed_volume(&ev);
    assert!(v < 0.39 && v > 0.37, "{v}");
}

fn stage_errors(s: &Session, name: &str) -> Vec<String> {
    let o = s.object(name).unwrap();
    o.modifiers
        .evaluate(&o.mesh)
        .stages
        .iter()
        .filter_map(|st| st.error.clone())
        .collect()
}

/// Several boolean stages grow the face estimate by a sum, not a product:
/// a cube with five cylinder cuts, or three sphere cuts, fits the default
/// budget.
#[test]
fn several_cuts_fit_the_budget() {
    let mut s = Session::new();
    bx(&mut s, "block", [2.0, 1.0, 2.0], [0.0, 0.0, 0.0]);
    let mut stack = Vec::new();
    for k in 0..5 {
        let n = format!("bore{k}");
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cylinder","name":n,"radius":0.1,"height":2,"center":[-0.8 + 0.4 * k as f32,0,0]}),
        );
        stack.push(json!({"type":"boolean","with":n,"mode":"difference"}));
    }
    let r = ok(
        &mut s,
        json!({"op":"set_modifiers","object":"block","modifiers":stack}),
    );
    assert!(
        r["modifiers"]["stages"].to_string().find("error").is_none(),
        "{r}"
    );
    assert!(vol(&s, "block") < 4.0 - 0.1, "{}", vol(&s, "block"));
    let mut s = Session::new();
    bx(&mut s, "block", [2.0, 1.0, 2.0], [0.0, 0.0, 0.0]);
    for k in 0..3 {
        let n = format!("ball{k}");
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"uv_sphere","name":n,"radius":0.25,"center":[-0.6 + 0.6 * k as f32,0.5,0]}),
        );
        ok(
            &mut s,
            json!({"op":"add_modifier","object":"block","modifier":{"type":"boolean","with":n,"mode":"difference"}}),
        );
    }
    assert!(stage_errors(&s, "block").is_empty());
}

/// A plate of about 1,500 faces with ten holes: the estimate stays within
/// a small multiple of the real result.
#[test]
fn ten_holes_in_a_plate_are_estimated_by_a_sum() {
    let mut s = Session::new();
    bx(&mut s, "plate", [4.0, 0.4, 4.0], [0.0, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"subdivide","object":"plate","levels":4}),
    );
    let plate_faces = s.object("plate").unwrap().mesh.num_faces();
    assert_eq!(plate_faces, 1536);
    let mut stack = Vec::new();
    for k in 0..10 {
        let n = format!("hole{k}");
        let (x, z) = (-1.0 + 0.5 * (k % 5) as f32, if k < 5 { -0.5 } else { 0.5 });
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cylinder","name":n,"radius":0.1,"height":2,"center":[x,0,z]}),
        );
        stack.push(json!({"type":"boolean","with":n,"mode":"difference"}));
    }
    let before = s.total_faces();
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"plate","modifiers":stack}),
    );
    assert!(stage_errors(&s, "plate").is_empty());
    let estimate = s.total_faces() - (before - plate_faces as u64);
    let real = s.object("plate").unwrap().evaluated().num_faces() as u64;
    assert!(estimate >= real, "estimate {estimate} < real {real}");
    assert!(estimate < 60_000, "estimate {estimate} (real {real})");
}

/// Only entries a command adds or changes are checked: after the operand
/// is deleted, the stack can still be edited and set back as queried.
#[test]
fn a_dangling_entry_does_not_block_other_edits() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"plate","modifiers":[{"type":"bevel","width":0.02},{"type":"boolean","with":"cutter","mode":"difference"}]}),
    );
    ok(&mut s, json!({"op":"delete_object","object":"cutter"}));
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"subdivide","levels":1}}),
    );
    let stack = r["modifiers"]["stack"].clone();
    assert_eq!(stack.as_array().unwrap().len(), 3);
    assert!(r["modifiers"]["stages"][1]["error"]
        .as_str()
        .unwrap()
        .contains("'cutter' does not exist"));
    ok(
        &mut s,
        json!({"op":"set_modifier","object":"plate","index":0,"set":{"width":0.03}}),
    );
    // A change to the dangling entry that keeps its operand is allowed too.
    ok(
        &mut s,
        json!({"op":"set_modifier","object":"plate","index":1,"set":{"mode":"union"}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"set_modifiers","object":"plate","modifiers":stack}),
    );
    assert_eq!(r["modifiers"]["stack"], stack);
    // Naming the missing object anew is still refused.
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"gone","mode":"union"}}),
    );
    assert_eq!(e["field"], "modifier.with");
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"plate","index":1,"set":{"with":"gone"}}),
    );
    assert_eq!(e["field"], "set.with");
}

/// A rename can still make a cycle (the check runs when an entry is set,
/// not when another object is renamed): both stages report it and pass
/// their input through, and other edits keep working.
#[test]
fn a_rename_made_cycle_is_a_stage_error() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    bx(&mut s, "x", [0.5, 0.5, 0.5], [3.0, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"difference"}}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"cutter","modifier":{"type":"boolean","with":"x","mode":"union"}}),
    );
    ok(&mut s, json!({"op":"delete_object","object":"x"}));
    // plate -> cutter -> "x"; renaming plate to x closes the loop.
    ok(
        &mut s,
        json!({"op":"rename_object","object":"plate","name":"x"}),
    );
    for n in ["x", "cutter"] {
        let e = stage_errors(&s, n);
        assert!(e.iter().any(|e| e.contains("a cycle")), "{n}: {e:?}");
    }
    assert!(close(vol(&s, "x"), 2.0));
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"x","modifier":{"type":"subdivide","levels":1}}),
    );
    // Removing one side of the loop lets the other cut again.
    ok(
        &mut s,
        json!({"op":"remove_modifier","object":"cutter","index":0}),
    );
    assert!(
        stage_errors(&s, "x").is_empty(),
        "{:?}",
        stage_errors(&s, "x")
    );
}

/// Checkpoints and a batch that fails midway keep bindings in step with
/// the operands.
#[test]
fn checkpoints_and_failed_batches_rebind() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"difference"}}),
    );
    ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    ok(
        &mut s,
        json!({"op":"transform","object":"cutter","target":"object","translate":[0.25,0,0]}),
    );
    assert!(close(vol(&s, "plate"), 1.75));
    let r = ok(&mut s, json!({"op":"restore","name":"cp"}));
    assert!(changed(&r).contains(&"plate".to_string()), "{r}");
    assert!(close(vol(&s, "plate"), 1.5), "{}", vol(&s, "plate"));
    // The second command fails (a coordinate past 1e9) and is rolled back;
    // the first stays, and the plate shows it.
    let out = run(
        &mut s,
        json!([
            {"op":"transform","object":"cutter","target":"object","translate":[0.25,0,0]},
            {"op":"transform","object":"cutter","target":"object","translate":[2e9,0,0]}
        ]),
    );
    assert_eq!(out["ok"], false, "{out}");
    assert_eq!(out["failed_index"], 1);
    assert!(close(vol(&s, "plate"), 1.75), "{}", vol(&s, "plate"));
    // An operand edit that would push the host past the coordinate range
    // is refused: a union with a large far operand, then an array whose
    // copy sits just inside the range until the operand moves.
    bx(&mut s, "far", [100.0, 100.0, 100.0], [200.0, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"plate","modifiers":[{"type":"boolean","with":"far","mode":"union"},{"type":"array","count":2,"offset":[9.99e8,0,0]}]}),
    );
    assert!(stage_errors(&s, "plate").is_empty());
    let e = err(
        &mut s,
        json!({"op":"transform","object":"far","target":"object","translate":[2e6,0,0]}),
    );
    assert!(e["reason"].as_str().unwrap().contains("plate"), "{e}");
}

/// Editing an operand so its host would pass max_faces: the edit runs,
/// the host's stage passes its input through and the reply warns.
#[test]
fn an_operand_grown_past_the_hosts_budget_is_refused_by_the_stage() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":8,"rings":4,"radius":0.4,"center":[1,0,0]}),
    );
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"ball","mode":"union"}}),
    );
    assert!(stage_errors(&s, "plate").is_empty());
    let r = ok(&mut s, json!({"op":"subdivide","object":"ball","levels":2}));
    let w = r["warnings"].to_string();
    assert!(w.contains("over max_faces 1000"), "{r}");
    assert!(changed(&r).contains(&"plate".to_string()), "{r}");
    let e = stage_errors(&s, "plate");
    assert!(e.iter().any(|e| e.contains("max_faces")), "{e:?}");
    assert!(close(vol(&s, "plate"), 2.0));
    // Warned once: later commands neither re-read nor re-warn.
    let src = s.object("plate").unwrap().modifiers.bind_stamp();
    for c in [
        json!({"op":"query","object":"plate"}),
        json!({"op":"create_primitive","kind":"cube","name":"other","center":[0,5,0]}),
        json!({"op":"add_modifier","object":"other","modifier":{"type":"subdivide","levels":1}}),
    ] {
        let r = ok(&mut s, c);
        assert!(!r["warnings"].to_string().contains("over max_faces"), "{r}");
    }
    assert_eq!(s.object("plate").unwrap().modifiers.bind_stamp(), src);
    ok(&mut s, json!({"op":"undo","steps":2}));
    // Undo: the small ball binds again.
    ok(&mut s, json!({"op":"undo"}));
    assert!(stage_errors(&s, "plate").is_empty());
    // Redo brings the refusal back, and says so.
    let r = ok(&mut s, json!({"op":"redo"}));
    assert!(r["warnings"].to_string().contains("over max_faces 1000"), "{r}");
    // Raising the limit binds the big one.
    ok(&mut s, json!({"op":"set_limits","max_faces":100000}));
    assert!(stage_errors(&s, "plate").is_empty());
}

/// Two operands: growing the first re-checks the second (the host would
/// otherwise reach well past max_faces with no warning).
#[test]
fn growing_one_operand_rechecks_the_others() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    for (n, x) in [("a", 1.0), ("b", -1.0)] {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"uv_sphere","name":n,"segments":8,"rings":4,"radius":0.4,"center":[x,0,0]}),
        );
    }
    // 1000: both small spheres fit (estimate 886), and after `a` is
    // subdivided `a` alone fits (982) but `a` and `b` together do not
    // (1966).
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"plate","modifiers":[{"type":"boolean","with":"a","mode":"union"},{"type":"boolean","with":"b","mode":"union"}]}),
    );
    assert!(stage_errors(&s, "plate").is_empty());
    let r = ok(&mut s, json!({"op":"subdivide","object":"a","levels":1}));
    let w = r["warnings"].to_string();
    assert!(w.contains("operand 'b' would take 'plate'"), "{r}");
    let e = stage_errors(&s, "plate");
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].contains("operand 'b'"), "{e:?}");
    assert!(s.object("plate").unwrap().evaluated().num_faces() <= 1000);
}

/// An empty host is estimated on a unit cube, so a later array counts.
#[test]
fn an_empty_host_still_counts_later_stages() {
    let mut s = Session::new();
    bx(&mut s, "e", [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"delete_faces","object":"e","faces":[0,1,2,3,4,5]}),
    );
    assert_eq!(s.object("e").unwrap().mesh.num_faces(), 0);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"big","segments":32,"rings":16,"center":[0,3,0]}),
    );
    ok(&mut s, json!({"op":"set_limits","max_faces":100000}));
    let e = err(
        &mut s,
        json!({"op":"set_modifiers","object":"e","modifiers":[{"type":"boolean","with":"big","mode":"union"},{"type":"array","count":1000,"offset":[2,0,0]}]}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    // A count that fits runs.
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"e","modifiers":[{"type":"boolean","with":"big","mode":"union"},{"type":"array","count":3,"offset":[2,0,0]}]}),
    );
    assert!(stage_errors(&s, "e").is_empty());
    let faces = s.object("big").unwrap().mesh.num_faces();
    assert_eq!(s.object("e").unwrap().evaluated().num_faces(), 3 * faces);
}

/// Hosts sharing a cutter: one edit of the cutter that takes the session
/// past max_total_faces warns, and the total counts what the hosts bind.
#[test]
fn a_shared_cutter_edit_warns_about_the_total() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":8,"rings":4,"radius":0.4,"center":[0.5,0,0]}),
    );
    for k in 0..3 {
        let n = format!("h{k}");
        bx(&mut s, &n, [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]);
        ok(
            &mut s,
            json!({"op":"add_modifier","object":n,"modifier":{"type":"boolean","with":"ball","mode":"union"}}),
        );
    }
    ok(
        &mut s,
        json!({"op":"set_limits","max_faces":100000,"max_total_faces":6000}),
    );
    let r = ok(&mut s, json!({"op":"subdivide","object":"ball","levels":2}));
    assert!(
        r["warnings"].to_string().contains("over max_total_faces 6000"),
        "{r}"
    );
    assert!(s.total_faces() > 6000);
    // Moving the cutter rebinds every host but adds nothing: no warning
    // while the session stays over.
    let r = ok(
        &mut s,
        json!({"op":"transform","object":"ball","target":"object","translate":[0.05,0,0]}),
    );
    assert!(changed(&r).contains(&"h0".to_string()), "{r}");
    assert!(!r["warnings"].to_string().contains("over max_total_faces"), "{r}");
    // Undo goes back under; redo takes the session past it again and
    // warns, as the command did.
    let r = ok(&mut s, json!({"op":"undo","steps":2}));
    assert!(!r["warnings"].to_string().contains("over max_total_faces"), "{r}");
    assert!(s.total_faces() <= 6000);
    let r = ok(&mut s, json!({"op":"redo","steps":2}));
    assert!(r["warnings"].to_string().contains("over max_total_faces"), "{r}");
}

/// High-segment cutters: the estimate stays at or above the real count,
/// for one bore and for two crossing bores, and every host stack gets the
/// session's max_faces as its hard stage limit.
#[test]
fn high_segment_bores_are_estimated_from_above() {
    let mut s = Session::new();
    bx(&mut s, "block", [2.0, 2.0, 2.0], [0.0, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"bore1","radius":0.5,"height":3,"segments":1024}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"bore2","radius":0.3,"height":3,"segments":2048}),
    );
    ok(
        &mut s,
        json!({"op":"transform","object":"bore2","target":"object","rotate_deg":[0,0,90]}),
    );
    let others = |s: &Session| {
        (s.object("bore1").unwrap().mesh.num_faces() + s.object("bore2").unwrap().mesh.num_faces())
            as u64
    };
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"block","modifier":{"type":"boolean","with":"bore1","mode":"difference"}}),
    );
    let e = stage_errors(&s, "block");
    assert!(e.is_empty(), "{e:?}");
    let est1 = s.total_faces() - others(&s);
    let real1 = s.object("block").unwrap().evaluated().num_faces() as u64;
    assert!(est1 >= real1, "one bore: estimate {est1} < real {real1}");
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"block","modifier":{"type":"boolean","with":"bore2","mode":"difference"}}),
    );
    let e = stage_errors(&s, "block");
    assert!(e.is_empty(), "{e:?}");
    let est2 = s.total_faces() - others(&s);
    let real2 = s.object("block").unwrap().evaluated().num_faces() as u64;
    assert!(est2 >= real2, "crossing: estimate {est2} < real {real2}");
    println!("bores: one {real1} real / {est1} est, crossing {real2} real / {est2} est");
    assert_eq!(
        s.object("block").unwrap().modifiers.face_limit(),
        Some(s.max_faces() as usize)
    );
    // Below the real count: both stages pass their input through.
    ok(
        &mut s,
        json!({"op":"set_limits","max_faces":(real1 - 1)}),
    );
    let e = stage_errors(&s, "block");
    assert!(!e.is_empty() && e.iter().all(|e| e.contains("max_faces")), "{e:?}");
    assert!((s.object("block").unwrap().evaluated().num_faces() as u64) < real1);
}

/// The typed apply path starts `rebound` afresh each call.
#[test]
fn typed_apply_clears_rebound() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"difference"}}),
    );
    let t: Command = serde_json::from_value(
        json!({"op":"transform","object":"cutter","target":"object","translate":[0.1,0,0]}),
    )
    .unwrap();
    s.apply(t).unwrap();
    assert_eq!(s.rebound, vec!["plate".to_string()]);
    let q: Command = serde_json::from_value(json!({"op":"query","object":"cutter"})).unwrap();
    s.apply(q).unwrap();
    assert!(s.rebound.is_empty());
    // A failed command's rollback is not recorded either.
    let bad: Command = serde_json::from_value(
        json!({"op":"transform","object":"cutter","target":"object","translate":[2e9,0,0]}),
    )
    .unwrap();
    assert!(s.apply(bad).is_err());
    assert!(s.rebound.is_empty(), "{:?}", s.rebound);
}

/// Brief replies list an object changed only through its operand.
#[test]
fn brief_replies_list_hosts_of_a_moved_operand() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"difference"}}),
    );
    let out = run(
        &mut s,
        json!({"op":"transform","object":"cutter","target":"object","translate":[0.25,0,0],"reply":"brief"}),
    );
    let names: Vec<&str> = out["objects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"plate"), "{out}");
    let plate = out["objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "plate")
        .unwrap();
    assert!(plate["tris"].as_u64().unwrap() > 12, "{plate}");
    // A read-only query lists nothing and rebinding is skipped.
    let key = s
        .object("plate")
        .unwrap()
        .modifiers
        .operand_source("cutter");
    assert!(key.is_some());
    let out = run(
        &mut s,
        json!({"op":"query","object":"cutter","reply":"brief"}),
    );
    assert!(
        out["objects"].as_array().is_none_or(|a| a.is_empty()),
        "{out}"
    );
    assert_eq!(
        s.object("plate")
            .unwrap()
            .modifiers
            .operand_source("cutter"),
        key
    );
}

/// Deep operand chains bind without recursion.
#[test]
fn a_long_operand_chain_binds() {
    let mut s = Session::new();
    let n = 300;
    let mut cmds = Vec::new();
    for k in 0..n {
        cmds.push(json!({"op":"create_primitive","kind":"cube","name":format!("c{k}"),"size":[1,1,1],"center":[0.01 * k as f32,0,0]}));
    }
    for k in 0..n - 1 {
        cmds.push(json!({"op":"add_modifier","object":format!("c{k}"),"modifier":{"type":"boolean","with":format!("c{}", k + 1),"mode":"union","enabled":false}}));
    }
    let out = run(&mut s, Value::Array(cmds));
    assert_eq!(out["ok"], true);
    ok(
        &mut s,
        json!({"op":"set_modifier","object":"c0","index":0,"enabled":true}),
    );
    assert!(stage_errors(&s, "c0").is_empty());
}

/// Joining an operand away (keep_sources false) warns like delete_object.
#[test]
fn joining_an_operand_away_warns() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    bx(&mut s, "other", [0.5, 0.5, 0.5], [0.0, 3.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"difference"}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"join","objects":["other","cutter"],"keep_sources":false}),
    );
    assert!(
        r["warnings"]
            .to_string()
            .contains("'plate' modifier 0 (boolean) used 'cutter'"),
        "{r}"
    );
}

/// A quad-heavy host near the default limit: the boolean's work bound
/// counts its quads twice, but only the real result is held to max_faces.
#[test]
fn a_quad_heavy_host_near_the_default_limit_is_cut() {
    let mut s = Session::new();
    bx(&mut s, "body", [2.0, 2.0, 2.0], [0.0, 0.0, 0.0]);
    ok(&mut s, json!({"op":"subdivide","object":"body","levels":4}));
    ok(&mut s, json!({"op":"subdivide","object":"body","levels":3}));
    let quads = s.object("body").unwrap().mesh.num_faces();
    assert_eq!(quads, 98_304);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"drill","radius":0.1,"height":4,"center":[0.013,0.007,0]}),
    );
    assert_eq!(s.max_faces(), 200_000);
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"body","modifier":{"type":"boolean","with":"drill","mode":"difference"}}),
    );
    assert!(r["modifiers"]["stages"][0].get("error").is_none(), "{}", r["modifiers"]);
    let real = s.object("body").unwrap().evaluated().num_faces();
    assert!(real > quads && real < 120_000, "{real}");
}

/// Raising the limit re-reads a nested host's operand: `outer` uses
/// `inner`, which uses `drill`; `inner`'s stage limit changes, so does its
/// stamp as an operand.
#[test]
fn a_limit_change_rebinds_nested_hosts() {
    let mut s = Session::new();
    bx(&mut s, "outer", [2.0, 1.0, 1.0], [0.0, 0.0, 0.0]);
    bx(&mut s, "inner", [1.0, 2.0, 2.0], [1.0, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"drill","radius":0.2,"height":4,"center":[1,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"inner","modifier":{"type":"boolean","with":"drill","mode":"difference"}}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"outer","modifier":{"type":"boolean","with":"inner","mode":"difference"}}),
    );
    let j = s.find("inner").unwrap();
    let before = s.operand_stamp(j);
    ok(&mut s, json!({"op":"set_limits","max_faces":300000}));
    let after = s.operand_stamp(j);
    assert_ne!(before, after);
    let outer = s.object("outer").unwrap();
    assert_eq!(outer.modifiers.operand_source("inner"), Some(after));
    let inner = s.object("inner").unwrap();
    let Some(crate::modifiers::Operand::Mesh(bound)) = outer.modifiers.bound_operand("inner")
    else {
        panic!("inner is not bound");
    };
    assert_eq!(
        crate::modifiers::mesh_content_hash(&bound),
        crate::modifiers::mesh_content_hash(&inner.evaluated())
    );
}

/// Removing an object's last boolean drops its stage limit: a big array
/// after raising max_faces runs.
#[test]
fn removing_the_boolean_drops_the_stage_limit() {
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    ok(&mut s, json!({"op":"subdivide","object":"plate","levels":4}));
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"difference"}}),
    );
    assert_eq!(s.object("plate").unwrap().modifiers.face_limit(), Some(200_000));
    ok(
        &mut s,
        json!({"op":"remove_modifier","object":"plate","index":0}),
    );
    assert_eq!(s.object("plate").unwrap().modifiers.face_limit(), None);
    ok(&mut s, json!({"op":"set_limits","max_faces":1000000}));
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"array","count":200,"offset":[3,0,0]}}),
    );
    assert!(r["modifiers"]["stages"][0].get("error").is_none(), "{}", r["modifiers"]);
    assert_eq!(s.object("plate").unwrap().evaluated().num_faces(), 200 * 1536);
}

/// A stage the face limit refuses is reported in the reply's warnings: a
/// bevel after the boolean is estimated on the base (an ico sphere with no
/// sharp edges) but bevels the cut's rim, so the operand is accepted at
/// binding and the bevel's real output is over the limit.
#[test]
fn a_stage_refused_by_the_limit_is_warned() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"ico_sphere","name":"ball","radius":1,"subdivisions":3}),
    );
    bx(&mut s, "box", [1.0, 1.0, 1.0], [0.8, 0.8, 0.8]);
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"ball","modifiers":[{"type":"merge","distance":0.0001},{"type":"boolean","with":"box","mode":"difference"},{"type":"bevel","width":0.005,"segments":64,"angle_deg":50}]}),
    );
    let o = s.object("ball").unwrap();
    let ev = o.modifiers.evaluate(&o.mesh);
    assert!(ev.stages.iter().all(|x| x.error.is_none()));
    let real = ev.mesh.num_faces() as u64;
    let est = s.total_faces() - s.object("box").unwrap().mesh.num_faces() as u64;
    assert!(real > est, "real {real}, estimate {est}");
    let r = ok(&mut s, json!({"op":"set_limits","max_faces":est}));
    let w = r["warnings"].to_string();
    assert!(w.contains("'ball' modifier 2 (bevel): the stage would make about"), "{r}");
    let e = stage_errors(&s, "ball");
    assert_eq!(e.len(), 1, "{e:?}");
    // A modifier command on the host lists the stage once (its own
    // "failed and was skipped" line, not a second limit line).
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"ball","index":2,"modifier":{"type":"bevel","width":0.006,"segments":64,"angle_deg":50}}),
    );
    let w = r["warnings"].to_string();
    assert_eq!(w.matches("modifier 2 (bevel)").count(), 1, "{r}");
    assert!(w.contains("failed and was skipped: the stage would make about"), "{r}");
    // Moving the cutter rebinds the ball: the refusal is reported again.
    let r = ok(
        &mut s,
        json!({"op":"transform","object":"box","target":"object","translate":[0.01,0,0]}),
    );
    assert!(changed(&r).contains(&"ball".to_string()), "{r}");
    let w = r["warnings"].to_string();
    assert!(w.contains("'ball' modifier 2 (bevel): the stage would make about"), "{r}");
    // apply_modifier with an index lists no failed stages itself: the
    // later refused stage (now modifier 1) still warns.
    let r = ok(
        &mut s,
        json!({"op":"apply_modifier","object":"ball","index":0}),
    );
    let w = r["warnings"].to_string();
    assert!(w.contains("'ball' modifier 1 (bevel): the stage would make about"), "{r}");
}

/// A 2048-segment bore at max_faces just above its estimate, reached by a
/// cutter move: the boolean's work bound (about 17 x its result) stays
/// under the work cap (16 x max_faces, at least 65,536), so it is
/// accepted; a refusal would at least be warned about.
#[test]
fn a_fine_bore_at_its_estimate_is_cut_or_warned() {
    let mut s = Session::new();
    bx(&mut s, "block", [2.0, 2.0, 2.0], [0.0, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"bore","radius":0.5,"height":3,"segments":2048}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"block","modifier":{"type":"boolean","with":"bore","mode":"difference"}}),
    );
    let est = s.total_faces() - s.object("bore").unwrap().mesh.num_faces() as u64;
    ok(&mut s, json!({"op":"set_limits","max_faces":est + 1}));
    let r = ok(
        &mut s,
        json!({"op":"transform","object":"bore","target":"object","translate":[0.01,0.003,0]}),
    );
    assert!(changed(&r).contains(&"block".to_string()), "{r}");
    let e = stage_errors(&s, "block");
    assert!(e.is_empty(), "{e:?} {r}");
    assert!(s.object("block").unwrap().evaluated().num_faces() as u64 <= est);
}

/// Every host a command rebinds is evaluated by the coordinate check, a
/// boolean-only one too, so a stage the limit refuses there is reported.
/// The typed apply builds no summary, so the stage cache shows whether
/// the check evaluated it.
#[test]
fn boolean_only_hosts_are_checked_after_limits_and_growth() {
    let typed = |s: &mut Session, v: Value| {
        let c: Command = serde_json::from_value(v).unwrap();
        s.apply(c).unwrap()
    };
    let mut s = Session::new();
    plate_and_cutter(&mut s);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"plate","modifier":{"type":"boolean","with":"cutter","mode":"difference"}}),
    );
    let cached = |s: &Session| {
        let o = s.object("plate").unwrap();
        o.modifiers.evaluate(&o.mesh).stages[0].cached
    };
    // A move of the cutter, set_limits and a cutter that grew all
    // evaluate the host.
    typed(&mut s, json!({"op":"transform","object":"cutter","target":"object","translate":[0.1,0,0]}));
    assert!(cached(&s));
    let r = typed(&mut s, json!({"op":"set_limits","max_faces":150000}));
    assert!(r.changed_objects.contains(&"plate".to_string()));
    assert!(cached(&s));
    typed(&mut s, json!({"op":"subdivide","object":"cutter","levels":1}));
    assert!(cached(&s));
    // Below the output: set_limits warns about the plate.
    let real = s.object("plate").unwrap().evaluated().num_faces();
    let r = ok(&mut s, json!({"op":"set_limits","max_faces":real - 1}));
    let w = r["warnings"].to_string();
    assert!(w.contains("'plate'") && w.contains("max_faces"), "{r}");
    assert!(stage_errors(&s, "plate").iter().all(|e| e.contains("max_faces")));
    // A cutter grown past the limit warns too (1000: the 24-face cutter
    // fits, about 320 estimated; the 384-face one does not, about 2700).
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    assert!(stage_errors(&s, "plate").is_empty());
    let r = ok(&mut s, json!({"op":"subdivide","object":"cutter","levels":2}));
    let w = r["warnings"].to_string();
    assert!(w.contains("'plate'") && w.contains("max_faces"), "{r}");
}

/// Undo and redo report stages the face limit refuses in the state they
/// restore: shrink the bevel, lower max_faces (not in the history), undo
/// the shrink, and the bevel is over the limit again.
#[test]
fn undo_and_redo_report_limit_refusals() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"ico_sphere","name":"ball","radius":1,"subdivisions":3}),
    );
    bx(&mut s, "box", [1.0, 1.0, 1.0], [0.8, 0.8, 0.8]);
    let bevel = |segments: u32| {
        json!({"type":"bevel","width":0.005,"segments":segments,"angle_deg":50})
    };
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"ball","modifiers":[{"type":"merge","distance":0.0001},{"type":"boolean","with":"box","mode":"difference"},bevel(64)]}),
    );
    let est = s.total_faces() - s.object("box").unwrap().mesh.num_faces() as u64;
    let refused = "'ball' modifier 2 (bevel): the stage would make about";
    // (1) Shrink: one bevel segment fits under the estimate.
    ok(
        &mut s,
        json!({"op":"set_modifier","object":"ball","index":2,"modifier":bevel(1)}),
    );
    // (2) Lower max_faces to the estimate: nothing is refused.
    let r = ok(&mut s, json!({"op":"set_limits","max_faces":est}));
    assert!(!r["warnings"].to_string().contains("'ball'"), "{r}");
    assert!(stage_errors(&s, "ball").is_empty());
    // (3) Undo the shrink: the 64-segment bevel is over the limit.
    let r = ok(&mut s, json!({"op":"undo"}));
    assert!(r["warnings"].to_string().contains(refused), "{r}");
    // Redo to the small bevel: nothing to report.
    let r = ok(&mut s, json!({"op":"redo"}));
    assert!(!r["warnings"].to_string().contains(refused), "{r}");
    // Grow it again, undo, then redo into the refused state: redo warns.
    ok(
        &mut s,
        json!({"op":"set_modifier","object":"ball","index":2,"modifier":bevel(64)}),
    );
    let r = ok(&mut s, json!({"op":"undo"}));
    assert!(!r["warnings"].to_string().contains(refused), "{r}");
    let r = ok(&mut s, json!({"op":"redo"}));
    assert!(r["warnings"].to_string().contains(refused), "{r}");
}
