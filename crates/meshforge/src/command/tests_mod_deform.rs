//! Command tests for the deform modifiers: simple_deform, lattice, wave.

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

fn bar(s: &mut Session, name: &str) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":name,"size":[0.4,0.4,2]}),
    );
    ok(s, json!({"op":"subdivide","object":name,"levels":2}));
}

fn evaluated(s: &Session, name: &str) -> Vec<[f32; 3]> {
    s.object(name).unwrap().evaluated().positions().to_vec()
}

#[test]
fn deform_modifiers_evaluate_set_apply_and_undo() {
    let mut s = Session::new();
    bar(&mut s, "a");
    let cage = s.object("a").unwrap().mesh.positions().to_vec();
    let faces = s.object("a").unwrap().mesh.num_faces() as u64;
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"simple_deform","mode":"twist","axis":"z","angle_deg":90}}),
    );
    assert_eq!(r["modifiers"]["evaluated"]["faces"], faces, "{r}");
    assert_eq!(r["modifiers"]["stages"][0]["type"], "simple_deform");
    let twisted = evaluated(&s, "a");
    assert_ne!(twisted, cage);
    assert_eq!(
        s.object("a").unwrap().mesh.positions(),
        &cage[..],
        "the cage stays"
    );
    // A partial change, then the stack read back and set again.
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"a","index":0,"set":{"angle_deg":45}}),
    );
    assert_eq!(r["modifiers"]["stack"][0]["angle_deg"], 45.0, "{r}");
    assert_eq!(r["modifiers"]["stack"][0]["axis"], "z");
    let half = evaluated(&s, "a");
    assert_ne!(half, twisted);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"lattice","resolution":[3,3,4],"points":[{"index":[1,1,3],"offset":[0.3,0,0]},{"index":[0,0,0],"position":[-0.4,-0.4,-1.2]}]}}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"wave","time":3,"height":0.05,"width":0.4,"narrowness":4,"along_normals":true}}),
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"a","include":["modifiers"]}),
    );
    let stack = q["query"]["modifiers"]["stack"].clone();
    assert_eq!(stack.as_array().unwrap().len(), 3, "{q}");
    let all = evaluated(&s, "a");
    bar(&mut s, "b");
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"b","modifiers":stack}),
    );
    assert_eq!(
        evaluated(&s, "b"),
        all,
        "a stack read back gives the same result"
    );
    // Apply bakes the whole stack into the cage, ids kept.
    let r = ok(
        &mut s,
        json!({"op":"apply_modifier","object":"a","all":true}),
    );
    assert_eq!(r["counts"]["faces"], faces);
    assert_eq!(s.object("a").unwrap().mesh.positions(), &all[..]);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.object("a").unwrap().mesh.positions(), &cage[..]);
    assert_eq!(s.object("a").unwrap().modifiers.len(), 3);
}

#[test]
fn deform_modifier_errors_name_the_field() {
    let mut s = Session::new();
    bar(&mut s, "a");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"simple_deform","mode":"taper","angle_deg":10}}),
    );
    assert_eq!(e["field"], "modifier.angle_deg", "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"simple_deform","mode":"twist","limits":[0.8,0.2]}}),
    );
    assert_eq!(e["field"], "modifier.limits", "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"lattice","resolution":[2,2,2],"points":[{"index":[0,2,0],"offset":[0,0,1]}]}}),
    );
    assert_eq!(e["field"], "modifier.points", "{e}");
    assert!(e["message"].to_string().contains("points[0].index"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"lattice","resolution":[1,2,2]}}),
    );
    assert_eq!(e["field"], "modifier.resolution", "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"wave","width":0}}),
    );
    assert_eq!(e["field"], "modifier.width", "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"wave","amplitude":1}}),
    );
    assert_eq!(e["code"], "parse", "{e}");
    // Changing the mode keeps angle_deg, which taper refuses.
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"simple_deform","mode":"bend","angle_deg":30}}),
    );
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"a","index":0,"set":{"mode":"taper"}}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert!(e.to_string().contains(r#"\"angle_deg\": null"#), "{e}");
    // ... and following the hint works.
    ok(
        &mut s,
        json!({"op":"set_modifier","object":"a","index":0,"set":{"mode":"taper","angle_deg":null,"factor":0.3}}),
    );
    // A stage with nothing to do warns and passes its input through.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"flat","nx":4,"ny":4}),
    );
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"flat","modifier":{"type":"simple_deform","mode":"twist","axis":"z"}}),
    );
    let st = &r["modifiers"]["stages"][0];
    assert!(
        st["warnings"].to_string().contains("nothing to deform"),
        "{r}"
    );
}

#[test]
fn a_wave_time_change_recomputes_only_its_stage() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":32,"ny":32,"size_x":4,"size_y":4}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"g","modifiers":[{"type":"simple_deform","mode":"bend","axis":"z","angle_deg":20},{"type":"wave","time":0,"width":0.5,"height":0.1}]}),
    );
    let a = evaluated(&s, "g");
    ok(
        &mut s,
        json!({"op":"set_modifier","object":"g","index":1,"set":{"time":5}}),
    );
    let b = evaluated(&s, "g");
    assert_ne!(a, b);
    let ev = s
        .object("g")
        .unwrap()
        .modifiers
        .evaluate(&s.object("g").unwrap().mesh);
    assert!(ev.stages[0].cached, "the bend stage comes from the cache");
}

/// Export, preview buffers and stats read the evaluated stack in place
/// (`evaluate_view`): the same bytes whether the stack's cache holds the
/// built result or not, and the same as writing the built mesh.
#[test]
fn exports_from_the_view_match_the_built_mesh() {
    let mut s = Session::new();
    bar(&mut s, "a");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"b","radius":0.5}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"simple_deform","mode":"twist","axis":"z","angle_deg":90}}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"wave","height":0.05,"width":0.3,"along_normals":true}}),
    );
    let cold = |s: &Session| s.object("a").unwrap().modifiers.clear_cache();
    let exports = |s: &mut Session| {
        let stl = ok(s, json!({"op":"export_stl","reply":"full"}));
        let glb = ok(s, json!({"op":"export_glb","reply":"full"}));
        let q = ok(s, json!({"op":"query","object":"a","include":["modifiers","counts","bbox","volume"]}));
        (stl, glb, q)
    };
    cold(&s);
    let first = exports(&mut s);
    cold(&s);
    let pv: Vec<_> = [false, true]
        .iter()
        .map(|&flat| s.preview_buffers("a", flat).unwrap())
        .collect();
    // The built mesh, now in the cache.
    let built = s.object("a").unwrap().evaluated();
    let again = exports(&mut s);
    assert_eq!(first.0, again.0, "stl");
    assert_eq!(first.1, again.1, "glb");
    assert_eq!(first.2, again.2, "query");
    for (k, flat) in [false, true].into_iter().enumerate() {
        assert!(pv[k] == preview_buffers(&built, flat), "preview flat {flat}");
        assert!(s.preview_buffers("a", flat).unwrap() == pv[k]);
    }
    let stl = base64::decode(first.0["stl_base64"].as_str().unwrap()).unwrap();
    let b = s.object("b").unwrap().mesh.clone();
    assert_eq!(stl, crate::io::stl::export_stl(&[&built, &b], false).unwrap());
}
