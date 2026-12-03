//! Health blocks, atomic batches and `"strict":"closed"`. Props only.

use super::*;
use serde_json::Value;

fn run(s: &mut Session, cmd: Value) -> Value {
    serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap()
}

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out
}

fn cube(s: &mut Session, name: &str) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":name}),
    );
}

/// Name, positions (bits), face count and selection of one object.
type ObjectState = (String, Vec<[u32; 3]>, usize, Vec<u32>);

/// Every object's mesh, positions bitwise (to compare whole states).
fn state(s: &Session) -> Vec<ObjectState> {
    s.objects()
        .iter()
        .map(|o| {
            (
                o.name.clone(),
                o.mesh.positions().iter().map(|p| p.map(f32::to_bits)).collect(),
                o.mesh.num_faces(),
                o.selection.ids.clone(),
            )
        })
        .collect()
}

#[test]
fn health_off_by_default_and_unchanged_replies() {
    let mut a = Session::new();
    let mut b = Session::new();
    let cmds = json!([
        {"op":"create_primitive","kind":"cube","name":"box"},
        {"op":"select","object":"box","select":{"faces_facing":[0,1,0]}},
        {"op":"extrude","object":"box","distance":0.2}
    ]);
    let ra = a.apply_json(&cmds.to_string());
    // The batch object form without flags answers byte for byte the same.
    let rb = b.apply_json(&json!({"batch": cmds}).to_string());
    assert_eq!(ra, rb);
    assert!(!ra.contains("health"));
}

#[test]
fn health_per_command_and_session() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"torus","name":"ring","health":true}),
    );
    let h = &r["result"]["health"]["ring"];
    assert_eq!(h["closed"], true, "{r}");
    assert_eq!(h["genus"], 1);
    assert_eq!(h["boundary_edges"], 0);
    assert_eq!(h["shells"], 1);
    assert_eq!(h["inverted_shells"], 0);
    assert_eq!(h["self_intersecting"], false);
    assert!(h["volume"].as_f64().unwrap() > 0.0);
    // Off again for the next command.
    let r = ok(&mut s, json!({"op":"transform","object":"ring","target":"object","translate":[1,0,0]}));
    assert!(r["result"].get("health").is_none());
    // A query with health reports its object.
    let r = ok(&mut s, json!({"op":"query","object":"ring","include":["counts"],"health":true}));
    assert_eq!(r["result"]["health"]["ring"]["closed"], true);
    // Session-wide.
    let r = ok(&mut s, json!({"op":"set_options","health":true}));
    assert_eq!(r["result"]["options"]["health"], true);
    let r = ok(
        &mut s,
        json!({"op":"delete_faces","object":"ring","faces":[0]}),
    );
    let h = &r["result"]["health"]["ring"];
    assert_eq!(h["closed"], false);
    assert_eq!(h["boundary_edges"], 4);
    assert!(h.get("genus").is_none());
    // In a batch, session health goes on the batch reply once.
    let r = ok(
        &mut s,
        json!([{"op":"create_primitive","kind":"cube","name":"c"},
               {"op":"transform","object":"c","target":"object","translate":[3,0,0]}]),
    );
    assert!(r["results"][0].get("health").is_none());
    assert_eq!(r["health"]["c"]["closed"], true);
    assert!((r["health"]["c"]["volume"].as_f64().unwrap() - 1.0).abs() < 1e-5);
    ok(&mut s, json!({"op":"set_options","health":false}));
    let r = ok(&mut s, json!({"op":"set_options"}));
    assert_eq!(r["result"]["options"]["health"], false);
    // Bad flag values are parse errors naming the key.
    let r = run(&mut s, json!({"op":"query","health":1}));
    assert_eq!(r["error"]["field"], "health");
    let r = run(&mut s, json!({"op":"query","strict":"open"}));
    assert_eq!(r["error"]["field"], "strict");
}

#[test]
fn health_inverted_and_overlapping() {
    let mut s = Session::new();
    cube(&mut s, "a");
    // Negative scale on one axis turns the cube inside-out.
    let r = run(
        &mut s,
        json!({"op":"transform","object":"a","target":"object","scale":[-1,1,1],"health":true}),
    );
    if r["ok"] == true {
        let h = &r["result"]["health"]["a"];
        // Either the transform keeps the winding outward or reports it.
        let v = h["volume"].as_f64().unwrap();
        assert_eq!(h["inverted_shells"] == 1, v < 0.0, "{h}");
    }
    let mut s = Session::new();
    cube(&mut s, "a");
    cube(&mut s, "b");
    ok(&mut s, json!({"op":"transform","object":"b","target":"object","translate":[0.5,0.3,0]}));
    let r = ok(
        &mut s,
        json!({"op":"join","objects":["a","b"],"name":"ab","health":true}),
    );
    let h = &r["result"]["health"]["ab"];
    assert_eq!(h["shells"], 2, "{r}");
    assert_eq!(h["overlapping_parts"], true);
    assert_eq!(h["self_intersecting"], false);
    assert_eq!(h["genus"], 0);
}

#[test]
fn strict_closed_rejects_delete_faces() {
    let mut s = Session::new();
    cube(&mut s, "box");
    let before = state(&s);
    let hist = s.history();
    let r = run(
        &mut s,
        json!({"op":"delete_faces","object":"box","faces":[0],"strict":"closed"}),
    );
    assert_eq!(r["ok"], false);
    let e = &r["error"];
    assert_eq!(e["code"], "strict_violation", "{r}");
    assert_eq!(e["object"], "box");
    assert_eq!(e["boundary_edges"], 4);
    assert_eq!(e["opened_edges"].as_array().unwrap().len(), 4);
    assert!(e["hint"].as_str().unwrap().contains("solidify"));
    assert!(e["message"].as_str().unwrap().contains("nothing changed"));
    assert_eq!(state(&s), before);
    assert_eq!(s.history(), hist);
    // Open meshes are not guarded: only closed -> open fails.
    ok(&mut s, json!({"op":"delete_faces","object":"box","faces":[0]}));
    ok(
        &mut s,
        json!({"op":"delete_faces","object":"box","faces":[1],"strict":"closed"}),
    );
    // Closed -> closed passes.
    cube(&mut s, "c");
    ok(
        &mut s,
        json!({"op":"subdivide","object":"c","levels":1,"strict":"closed"}),
    );
}

#[cfg(feature = "boolean")]
#[test]
fn strict_closed_catches_boolean_that_empties() {
    let mut s = Session::new();
    cube(&mut s, "part");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"cutter","size":3}),
    );
    let before = state(&s);
    let r = run(
        &mut s,
        json!({"op":"boolean","object":"part","with":"cutter","mode":"difference","strict":"closed"}),
    );
    let e = &r["error"];
    assert_eq!(e["code"], "strict_violation", "{r}");
    assert_eq!(e["faces"], 0);
    assert!(e["hint"].as_str().unwrap().contains("cutter"));
    assert_eq!(state(&s), before);
    // Without strict it succeeds (with a warning) and leaves nothing.
    let r = ok(
        &mut s,
        json!({"op":"boolean","object":"part","with":"cutter","mode":"difference","health":true}),
    );
    assert_eq!(r["result"]["health"]["part"]["closed"], false);
}

#[test]
fn atomic_batch_rolls_back_everything() {
    let mut s = Session::new();
    cube(&mut s, "box");
    ok(&mut s, json!({"op":"select","object":"box","select":{"faces_facing":[0,1,0]}}));
    ok(&mut s, json!({"op":"transform","object":"box","translate":[0,1,0]}));
    ok(&mut s, json!({"op":"undo"}));
    let before = state(&s);
    let hist = s.history();
    assert_eq!(hist.redo, 1);
    let limits = s.max_faces();
    let r = run(
        &mut s,
        json!({"batch":[
            {"op":"set_limits","max_faces":5000},
            {"op":"extrude","object":"box","distance":0.5},
            {"op":"create_primitive","kind":"uv_sphere","name":"ball"},
            {"op":"select","object":"box","select":{"all":true}},
            {"op":"bevel","object":"nope","width":0.1}
        ],"atomic":true}),
    );
    assert_eq!(r["ok"], false);
    assert_eq!(r["failed_index"], 4);
    assert_eq!(r["rolled_back"], true);
    assert_eq!(r["results"].as_array().unwrap().len(), 4);
    assert_eq!(state(&s), before);
    assert_eq!(s.history(), hist);
    assert_eq!(s.max_faces(), limits);
    assert!(s.object("ball").is_none());
    // The redo history survived: redo still works.
    ok(&mut s, json!({"op":"redo"}));

    // A successful atomic batch is one undo step.
    let before = state(&s);
    let h0 = s.history().undo;
    let r = ok(
        &mut s,
        json!({"batch":[
            {"op":"extrude","object":"box","distance":0.5},
            {"op":"create_primitive","kind":"uv_sphere","name":"ball"}
        ],"atomic":true,"health":true}),
    );
    assert!(r.get("rolled_back").is_none());
    assert_eq!(r["health"]["box"]["closed"], true, "{r}");
    assert_eq!(r["health"]["ball"]["closed"], true);
    assert_eq!(s.history().undo, h0 + 1);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(state(&s), before);

    // undo inside an atomic batch is refused before anything runs.
    let r = run(
        &mut s,
        json!({"batch":[{"op":"create_primitive","kind":"cube","name":"z"},{"op":"undo"}],"atomic":true}),
    );
    assert_eq!(r["failed_index"], 1);
    assert_eq!(r["error"]["field"], "atomic");
    assert!(s.object("z").is_none());

    // Non-atomic batches keep their old behaviour: earlier commands stay.
    let r = run(
        &mut s,
        json!([{"op":"create_primitive","kind":"cube","name":"z"},{"op":"bevel","object":"nope","width":0.1}]),
    );
    assert!(r.get("rolled_back").is_none());
    assert!(s.object("z").is_some());
}

#[test]
fn batch_strict_checks_the_end_state() {
    let mut s = Session::new();
    cube(&mut s, "box");
    cube(&mut s, "other");
    let before = state(&s);
    // Opening then deleting the object is fine; leaving it open is not.
    let r = run(
        &mut s,
        json!({"batch":[
            {"op":"transform","object":"other","target":"object","translate":[2,0,0]},
            {"op":"delete_faces","object":"box","faces":[0]},
            {"op":"transform","object":"other","target":"object","translate":[0,1,0]}
        ],"strict":"closed"}),
    );
    assert_eq!(r["ok"], false);
    assert_eq!(r["rolled_back"], true);
    assert_eq!(r["failed_index"], 1, "{r}");
    assert_eq!(r["error"]["code"], "strict_violation");
    assert_eq!(r["error"]["op"], "delete_faces");
    assert_eq!(state(&s), before);
    let r = ok(
        &mut s,
        json!({"batch":[
            {"op":"delete_faces","object":"box","faces":[0]},
            {"op":"delete_object","object":"box"}
        ],"strict":"closed"}),
    );
    assert_eq!(r["results"].as_array().unwrap().len(), 2);
    // Unknown batch keys are parse errors.
    let r = run(&mut s, json!({"batch":[],"atomc":true}));
    assert_eq!(r["error"]["code"], "parse");
    assert_eq!(r["error"]["field"], "atomc");
}

#[test]
fn atomic_survives_tiny_history_caps() {
    let mut s = Session::with_options(SessionOptions {
        undo_max_steps: 1,
        undo_memory_cap: 1,
        ..SessionOptions::default()
    });
    cube(&mut s, "box");
    let before = state(&s);
    let r = run(
        &mut s,
        json!({"batch":[
            {"op":"subdivide","object":"box","levels":2},
            {"op":"extrude","object":"box","faces":[0],"distance":0.3},
            {"op":"bevel","object":"nope","width":0.1}
        ],"atomic":true}),
    );
    assert_eq!(r["rolled_back"], true);
    assert_eq!(state(&s), before);
}

#[test]
fn hints_name_the_failed_command_in_a_batch_object() {
    let cmds = json!({"batch":[{"op":"query"},{"op":"bevel","object":"x"}],"atomic":true});
    let (c, prefix) = hints::failed_command(&cmds, Some(1), false);
    assert_eq!(c.unwrap()["op"], "bevel");
    assert!(prefix.starts_with("command 1 (bevel)"));
}

