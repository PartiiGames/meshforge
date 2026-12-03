//! Named checkpoints: sharing (copy on write), restore as an undo step,
//! bounded memory with a clear error, and the 100k-triangle cost probe.

use super::hints::{self, HintEnv};
use super::*;
use serde_json::Value;
use std::time::Instant;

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

/// Deep copy of the scene, to compare states.
fn scene(s: &Session) -> Vec<SessionObject> {
    s.objects.iter().map(|o| SessionObject::clone(o)).collect()
}

fn shared(s: &Session, cp: usize, name: &str) -> bool {
    let live = s.objects.iter().find(|o| o.name == name).unwrap();
    s.checkpoints[cp]
        .objects
        .iter()
        .any(|o| Arc::ptr_eq(o, live))
}

fn two_crates() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!([
            {"op":"create_primitive","kind":"cube","name":"a"},
            {"op":"create_primitive","kind":"uv_sphere","name":"b"},
            {"op":"set_material","object":"a","name":"wood","color":[0.5,0.3,0.2]}
        ]),
    );
    s
}

#[test]
fn checkpoint_edit_restore_round_trip() {
    let mut s = two_crates();
    let before = scene(&s);
    let r = ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    assert_eq!(r["checkpoints"]["list"][0]["name"], "cp");
    assert_eq!(r["checkpoints"]["list"][0]["objects"], 2);
    let undo_depth = s.history().undo;
    assert_eq!(
        r["history"]["undo"], undo_depth,
        "checkpoint is no undo step"
    );
    // Making a checkpoint copies nothing: every object is shared.
    assert!(shared(&s, 0, "a") && shared(&s, 0, "b"));

    ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces_facing":[0,1,0]}}),
    );
    ok(&mut s, json!({"op":"extrude","object":"a","distance":0.5}));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"torus","name":"c"}),
    );
    ok(&mut s, json!({"op":"delete_object","object":"b"}));
    // Copy on write: the edited object is no longer shared.
    assert!(!shared(&s, 0, "a"));
    let edited = scene(&s);

    let r = ok(&mut s, json!({"op":"restore","name":"cp"}));
    assert_eq!(r["changed_objects"], json!(["a"]));
    assert_eq!(r["created_objects"], json!(["b"]));
    assert_eq!(r["deleted_objects"], json!(["c"]));
    assert_eq!(scene(&s), before);
    assert!(shared(&s, 0, "a") && shared(&s, 0, "b"));
    // restore is one undo step; undo returns to the edited scene.
    let u = ok(&mut s, json!({"op":"undo"}));
    assert_eq!(u["reverted"], json!(["restore cp"]));
    assert_eq!(scene(&s), edited);
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(scene(&s), before);
    // The checkpoint is kept: restore again after more edits.
    ok(&mut s, json!({"op":"delete_object","object":"a"}));
    ok(&mut s, json!({"op":"restore","name":"cp"}));
    assert_eq!(scene(&s), before);
    assert_eq!(s.materials().len(), 1);
}

#[test]
fn restore_only_touches_changed_objects() {
    let mut s = Session::new();
    for i in 0..10 {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"uv_sphere","name":format!("o{i}"),"segments":32,"rings":16}),
        );
    }
    ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    ok(
        &mut s,
        json!({"op":"transform","object":"o3","target":"object","translate":[1,0,0]}),
    );
    // 9 of 10 objects stay shared with the checkpoint.
    let shared_n = (0..10).filter(|i| shared(&s, 0, &format!("o{i}"))).count();
    assert_eq!(shared_n, 9);
    let r = ok(&mut s, json!({"op":"restore","name":"cp"}));
    assert_eq!(r["changed_objects"], json!(["o3"]));
    // The undo entry holds only the one object that differed.
    let one = checkpoints::object_bytes(&s.objects[3]);
    let step = s.undo.back().unwrap();
    assert_eq!(step.bytes, one);
    // Nothing differs now: restore is a no-op without an undo step.
    let depth = s.history().undo;
    let r = ok(&mut s, json!({"op":"restore","name":"cp"}));
    assert!(r["warnings"][0]
        .as_str()
        .unwrap()
        .contains("already matches"));
    assert_eq!(s.history().undo, depth);
}

#[test]
fn undo_after_checkpoint_keeps_the_checkpoint_intact() {
    let mut s = two_crates();
    ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    let at_cp = scene(&s);
    ok(
        &mut s,
        json!({"op":"transform","object":"a","target":"object","translate":[0,2,0]}),
    );
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"undo"}));
    // Undo went past the checkpoint; restoring still gives its scene.
    ok(&mut s, json!({"op":"restore","name":"cp"}));
    assert_eq!(scene(&s), at_cp);
}

#[test]
fn checkpoint_names_replace_list_and_drop() {
    let mut s = two_crates();
    ok(&mut s, json!({"op":"checkpoint","name":"one"}));
    ok(&mut s, json!({"op":"subdivide","object":"a","levels":2}));
    ok(&mut s, json!({"op":"checkpoint","name":"two"}));
    let r = ok(&mut s, json!({"op":"checkpoint","name":"one"}));
    assert!(r["warnings"][0].as_str().unwrap().contains("replaced"));
    let l = ok(&mut s, json!({"op":"list_checkpoints"}));
    let list = l["checkpoints"]["list"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["name"], "one");
    // Both hold the same objects now: each alone holds only its small
    // skeleton/material lists.
    assert!(list[0]["bytes"].as_u64().unwrap() < 1024, "{l}");
    assert!(l["checkpoints"]["bytes"].as_u64().unwrap() > 0);
    assert_eq!(l["checkpoints"]["max_checkpoints"], 64);
    let r = ok(&mut s, json!({"op":"drop_checkpoint","name":"one"}));
    assert_eq!(r["checkpoints"]["list"].as_array().unwrap().len(), 1);
    let e = err(&mut s, json!({"op":"restore","name":"one"}));
    assert_eq!(e["code"], "unknown_checkpoint");
    assert_eq!(e["available"], json!(["two"]));
    let e = err(&mut s, json!({"op":"checkpoint","name":" "}));
    assert_eq!(e["code"], "invalid_argument");
    let e = err(&mut s, json!({"op":"drop_checkpoint","name":"zz"}));
    assert_eq!(e["code"], "unknown_checkpoint");
}

#[test]
fn checkpoint_memory_is_bounded_with_a_clear_error() {
    let mut s = Session::with_options(SessionOptions {
        checkpoint_memory_cap: 200_000,
        max_checkpoints: 3,
        ..Default::default()
    });
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":40,"ny":40}),
    );
    ok(&mut s, json!({"op":"checkpoint","name":"c1"}));
    // A shared object counts once: a second checkpoint of the same scene
    // costs (almost) nothing.
    ok(&mut s, json!({"op":"checkpoint","name":"c2"}));
    let one = s.checkpoint_bytes();
    ok(
        &mut s,
        json!({"op":"transform","object":"g","target":"object","translate":[1,0,0]}),
    );
    let e = err(&mut s, json!({"op":"checkpoint","name":"c3"}));
    assert_eq!(e["code"], "checkpoint_limit");
    assert_eq!(e["limit_kind"], "memory");
    assert_eq!(e["limit"], 200_000);
    assert!(e["would_hold"].as_u64().unwrap() > 200_000);
    let msg = e["message"].as_str().unwrap();
    assert!(msg.contains("drop_checkpoint") && msg.contains("never dropped automatically"));
    // Nothing was evicted or added.
    assert_eq!(s.checkpoints.len(), 2);
    assert_eq!(s.checkpoint_bytes(), one);
    let h = hints::for_error(&e, None, &Env);
    assert!(h.contains("drop_checkpoint"), "{h}");
    // Dropping both old ones makes room.
    ok(&mut s, json!({"op":"drop_checkpoint","name":"c1"}));
    ok(&mut s, json!({"op":"drop_checkpoint","name":"c2"}));
    ok(&mut s, json!({"op":"checkpoint","name":"c3"}));
    // The count cap.
    ok(&mut s, json!({"op":"checkpoint","name":"c4"}));
    ok(&mut s, json!({"op":"checkpoint","name":"c5"}));
    let e = err(&mut s, json!({"op":"checkpoint","name":"c6"}));
    assert_eq!(e["limit_kind"], "count");
    assert_eq!(e["limit"], 3);
    // Replacing an existing name is not a new checkpoint.
    ok(&mut s, json!({"op":"checkpoint","name":"c5"}));
}

struct Env;
impl HintEnv for Env {
    fn run_with(&self, _o: &str, c: &str) -> String {
        c.into()
    }
    fn ops_ref(&self, _op: Option<&str>) -> String {
        "ops".into()
    }
    fn naming(&self) -> String {
        String::new()
    }
    fn empty_session(&self) -> String {
        String::new()
    }
    fn raise_limit(&self, _l: u64, _t: bool) -> String {
        String::new()
    }
}

#[test]
fn unknown_checkpoint_hints() {
    let mut s = Session::new();
    let e = err(&mut s, json!({"op":"restore","name":"x"}));
    assert!(e["message"]
        .as_str()
        .unwrap()
        .contains("there are no checkpoints"));
    let h = hints::for_error(&e, None, &Env);
    assert!(h.contains("\"op\":\"checkpoint\""), "{h}");
    ok(&mut s, json!({"op":"checkpoint","name":"before_bevel"}));
    let e = err(&mut s, json!({"op":"restore","name":"before_bevle"}));
    let h = hints::for_error(&e, None, &Env);
    assert!(h.contains("did you mean 'before_bevel'"), "{h}");
}

/// Resident set size in bytes (Linux; 0 elsewhere).
fn rss() -> usize {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1)?.parse::<usize>().ok())
        .map_or(0, |pages| pages * 4096)
}

/// Cost at 100k triangles. Run with
/// `cargo test --release -p meshforge checkpoint_cost_100k -- --ignored --nocapture`.
#[test]
#[ignore]
fn checkpoint_cost_100k() {
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    // One 100k-triangle object (224 x 224 quads = 100,352 tris) plus nine
    // small props.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"terrain","nx":224,"ny":224}),
    );
    for i in 0..9 {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"uv_sphere","name":format!("p{i}"),"segments":32,"rings":16}),
        );
    }
    let tris: usize = s.objects.iter().map(|o| mesh_tris(&o.mesh)).sum();
    let edit = json!({"op":"displace","object":"terrain","noise":{"seed":1,"amplitude":0.01}});
    let small = json!({"op":"transform","object":"p0","target":"object","translate":[0.1,0,0]});
    let reps = 20;

    // Baseline: the same edits without any checkpoint.
    let t = Instant::now();
    for _ in 0..reps {
        ok(&mut s, edit.clone());
    }
    let edit_plain = ms(t) / reps as f64;

    let r0 = rss();
    let t = Instant::now();
    ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    let cp_ms = ms(t);
    let cp_bytes = s.checkpoint_bytes();
    let r1 = rss();
    // First edit of the big object after the checkpoint pays the copy.
    let t = Instant::now();
    ok(&mut s, edit.clone());
    let first_edit = ms(t);
    let t = Instant::now();
    for _ in 0..reps {
        ok(&mut s, edit.clone());
    }
    let edit_after = ms(t) / reps as f64;
    let r2 = rss();
    let t = Instant::now();
    let r = ok(&mut s, json!({"op":"restore","name":"cp"}));
    let restore_big = ms(t);
    assert_eq!(r["changed_objects"], json!(["terrain"]));
    // A loop that only touches a small prop: restore copies nothing big.
    ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    ok(&mut s, small.clone());
    let t = Instant::now();
    let r = ok(&mut s, json!({"op":"restore","name":"cp"}));
    let restore_small = ms(t);
    assert_eq!(r["changed_objects"], json!(["p0"]));
    // Ten checkpoints of an unchanged scene cost one scene.
    let t = Instant::now();
    for i in 0..10 {
        ok(&mut s, json!({"op":"checkpoint","name":format!("k{i}")}));
    }
    let ten_ms = ms(t);
    let ten_bytes = s.checkpoint_bytes();
    let line = json!({
        "tris": tris,
        "objects": s.objects.len(),
        "checkpoint_ms": cp_ms,
        "checkpoint_bytes": cp_bytes,
        "rss_delta_checkpoint": r1 as i64 - r0 as i64,
        "edit_ms_no_checkpoint": edit_plain,
        "first_edit_after_checkpoint_ms": first_edit,
        "edit_ms_after_copy": edit_after,
        "rss_delta_after_edits": r2 as i64 - r1 as i64,
        "restore_changed_100k_ms": restore_big,
        "restore_changed_small_ms": restore_small,
        "ten_checkpoints_ms": ten_ms,
        "ten_checkpoints_bytes": ten_bytes,
        "history_bytes": s.history_bytes(),
    });
    println!("checkpoint_cost_100k {line}");
    assert!(tris >= 100_000);
    assert!(ten_bytes <= cp_bytes + 4096, "shared objects count once");
}

#[test]
fn modifier_cache_is_counted_and_not_carried_into_copies() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"box","modifier":{"type":"subdivide","levels":3}}),
    );
    // Evaluate once so the stack caches its output.
    ok(
        &mut s,
        json!({"op":"query","object":"box","include":["counts"]}),
    );
    let o = s.objects.iter().find(|o| o.name == "box").unwrap();
    assert!(!o.modifiers.cached_meshes().is_empty(), "stack cached");
    let cached = checkpoints::object_bytes(o);
    let bare = checkpoints::object_bytes(&{
        let c = SessionObject::clone(o);
        c.modifiers.clear_cache();
        c
    });
    assert!(cached > bare + 10_000, "cache counted: {cached} vs {bare}");
    ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    // The first edit copies the object; the copy starts without the
    // (now stale) cache, while the checkpoint keeps its own.
    ok(
        &mut s,
        json!({"op":"transform","object":"box","target":"object","translate":[1,0,0]}),
    );
    assert!(!shared(&s, 0, "box"));
    assert!(!s.checkpoints[0].objects[0]
        .modifiers
        .cached_meshes()
        .is_empty());
}

#[test]
fn restore_warns_over_max_total_faces() {
    let mut s = two_crates();
    ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    ok(&mut s, json!({"op":"set_limits","max_total_faces":1}));
    let r = ok(&mut s, json!({"op":"restore","name":"cp"}));
    // Restore of an unchanged scene is a no-op; change it first.
    assert!(r["warnings"][0]
        .as_str()
        .unwrap()
        .contains("already matches"));
    ok(&mut s, json!({"op":"set_limits","max_total_faces":1000000}));
    let names: Vec<String> = s.objects.iter().map(|o| o.name.clone()).collect();
    ok(&mut s, json!({"op":"delete_object","object":names[0]}));
    ok(&mut s, json!({"op":"set_limits","max_total_faces":1}));
    let r = ok(&mut s, json!({"op":"restore","name":"cp"}));
    let w = r["warnings"].as_array().unwrap();
    assert!(
        w.iter()
            .any(|w| w.as_str().unwrap().contains("over max_total_faces 1")),
        "{r}"
    );
}

#[test]
fn checkpoint_info_bytes_are_what_dropping_frees() {
    let mut s = two_crates();
    ok(&mut s, json!({"op":"checkpoint","name":"a"}));
    let name = s.objects[0].name.clone();
    ok(
        &mut s,
        json!({"op":"transform","object":name,"target":"object","translate":[1,0,0]}),
    );
    ok(&mut s, json!({"op":"checkpoint","name":"b"}));
    let info = s.checkpoints_info();
    let total = info.bytes;
    for (i, c) in info.list.iter().enumerate() {
        let cp = s.checkpoints.remove(i);
        assert_eq!(total - s.checkpoint_bytes(), c.bytes, "{}", c.name);
        s.checkpoints.insert(i, cp);
    }
    assert_eq!(total, s.checkpoint_bytes());
}
