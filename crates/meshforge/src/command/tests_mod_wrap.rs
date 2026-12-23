//! Command tests for the `shrinkwrap` and `wireframe` modifiers: the
//! shrinkwrap target is bound like a boolean's operand (live, undo, rename,
//! delete, hidden, refusals); the wireframe's face prediction drives the
//! budget.

use super::*;
use crate::ops::fit::FitTarget;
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

/// A sphere "shell" around a smaller "body" sphere.
fn shell_and_body(s: &mut Session) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"shell","radius":1.0,"segments":32,"rings":16}),
    );
    ok(
        s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"body","radius":0.5,"segments":24,"rings":12}),
    );
}

/// Largest |distance to `target`'s surface - want| over `name`'s
/// evaluated vertices.
fn worst(s: &Session, name: &str, target: &str, want: f32) -> f32 {
    let m = s.object(name).unwrap().evaluated();
    let t = FitTarget::new(&s.object(target).unwrap().evaluated()).unwrap();
    m.vertices()
        .map(|v| (t.nearest(m.position(v)).unwrap().dist - want).abs())
        .fold(0.0, f32::max)
}

#[test]
fn shrinkwrap_follows_its_target_live() {
    let mut s = Session::new();
    shell_and_body(&mut s);
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"shell","modifier":{"type":"shrinkwrap","target":"body","offset":0.02}}),
    );
    assert_eq!(r["modifiers"]["stack"][0]["target"], "body");
    assert!(r["modifiers"]["stages"][0].get("error").is_none(), "{r}");
    assert!(worst(&s, "shell", "body", 0.02) < 1e-4);
    // The cage is unchanged.
    let cage = &s.object("shell").unwrap().mesh;
    assert!(cage
        .vertices()
        .all(|v| (crate::math::length(cage.position(v)) - 1.0).abs() < 1e-4));
    // Moving the target re-evaluates the shell.
    let r = ok(
        &mut s,
        json!({"op":"transform","object":"body","target":"object","translate":[0.1,0,0]}),
    );
    let ch: Vec<&str> = r["changed_objects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(ch.contains(&"shell"), "{r}");
    assert!(worst(&s, "shell", "body", 0.02) < 1e-4);
    let x = |s: &Session| {
        let m = s.object("shell").unwrap().evaluated();
        m.vertices()
            .map(|v| m.position(v)[0])
            .fold(f32::MIN, f32::max)
    };
    assert!((x(&s) - 0.62).abs() < 1e-3, "{}", x(&s));
    ok(&mut s, json!({"op":"undo"}));
    assert!((x(&s) - 0.52).abs() < 1e-3, "{}", x(&s));
    // A hidden target still binds (it only leaves exports).
    ok(
        &mut s,
        json!({"op":"set_visibility","object":"body","hidden":true}),
    );
    assert!(worst(&s, "shell", "body", 0.02) < 1e-4);
    // apply_modifier bakes it.
    ok(
        &mut s,
        json!({"op":"apply_modifier","object":"shell","index":0}),
    );
    assert!(s.object("shell").unwrap().modifiers.is_empty());
    // The baked cage keeps the offset from the (faceted) body.
    assert!(worst(&s, "shell", "body", 0.02) < 1e-4);
}

#[test]
fn shrinkwrap_targets_are_checked_like_operands() {
    let mut s = Session::new();
    shell_and_body(&mut s);
    let add = |t: &str| json!({"op":"add_modifier","object":"shell","modifier":{"type":"shrinkwrap","target":t}});
    let e = err(&mut s, add("shell"));
    assert_eq!(e["field"], "modifier.target");
    assert!(
        e["reason"]
            .as_str()
            .unwrap()
            .contains("own shrinkwrap target"),
        "{e}"
    );
    let e = err(&mut s, add("nope"));
    assert_eq!(e["field"], "modifier.target");
    assert!(e["valid_range"].as_str().unwrap().contains("body"), "{e}");
    let e = err(&mut s, add(""));
    assert_eq!(e["field"], "modifier.target");
    // Project-only fields need mode project; snap does not apply to
    // nearest_vertex.
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"shell","modifier":{"type":"shrinkwrap","target":"body","axis":"z"}}),
    );
    assert_eq!(e["field"], "modifier.axis", "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"shell","modifier":{"type":"shrinkwrap","target":"body","mode":"nearest_vertex","snap":"inside"}}),
    );
    assert_eq!(e["field"], "modifier.snap", "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"shell","modifier":{"type":"shrinkwrap","target":"body","mode":"project","positive":false}}),
    );
    assert_eq!(e["field"], "modifier.positive", "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"shell","modifier":{"type":"shrinkwrap","target":"body","mode":"project","limit":-1}}),
    );
    assert_eq!(e["field"], "modifier.limit", "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"shell","modifier":{"type":"shrinkwrap","target":"body","mode":"sideways"}}),
    );
    assert_eq!(e["code"], "parse", "{e}");
    // A cycle through a boolean: body cuts with shell, shell wraps to body.
    ok(&mut s, add("body"));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box","size":0.2}),
    );
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"body","modifier":{"type":"boolean","with":"shell","mode":"union"}}),
    );
    assert_eq!(e["field"], "modifier.with");
    assert!(e["reason"].as_str().unwrap().contains("cycle"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"body","modifier":{"type":"shrinkwrap","target":"shell"}}),
    );
    assert!(e["reason"].as_str().unwrap().contains("cycle"), "{e}");
    // set_modifier: a partial change of the target names set.target.
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"shell","index":0,"set":{"target":"shell"}}),
    );
    assert_eq!(e["field"], "set.target", "{e}");
    ok(
        &mut s,
        json!({"op":"set_modifier","object":"shell","index":0,"set":{"target":"box","offset":0.01}}),
    );
    assert!(worst(&s, "shell", "box", 0.01) < 1e-4);
    // The stack read back sets again.
    let q = ok(
        &mut s,
        json!({"op":"query","object":"shell","include":["modifiers"]}),
    );
    let stack = q["query"]["modifiers"]["stack"].clone();
    assert_eq!(stack[0]["type"], "shrinkwrap", "{q}");
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"shell","modifiers":stack}),
    );
}

#[test]
fn rename_follows_and_delete_warns() {
    let mut s = Session::new();
    shell_and_body(&mut s);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"shell","modifier":{"type":"shrinkwrap","target":"body","mode":"project","negative":true}}),
    );
    // Projected inwards along the normals onto the centred body.
    assert!(worst(&s, "shell", "body", 0.0) < 1e-4);
    ok(
        &mut s,
        json!({"op":"rename_object","object":"body","name":"core"}),
    );
    let o = s.object("shell").unwrap();
    assert_eq!(o.modifiers.operand_names(), vec!["core"]);
    assert!(worst(&s, "shell", "core", 0.0) < 1e-4);
    let r = ok(&mut s, json!({"op":"delete_object","object":"core"}));
    let w = r["warnings"].to_string();
    assert!(w.contains("(shrinkwrap) used 'core'"), "{r}");
    let info = s.object("shell").unwrap().modifiers_info();
    let e = info.stages[0].error.clone().unwrap();
    assert!(e.starts_with("target: "), "{e}");
    // Passed through: the shell is its cage again.
    assert_eq!(
        s.object("shell").unwrap().evaluated().positions(),
        s.object("shell").unwrap().mesh.positions()
    );
    ok(&mut s, json!({"op":"undo"}));
    assert!(worst(&s, "shell", "core", 0.0) < 1e-4);
}

#[test]
fn wireframe_modifier_counts_and_budget() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":2.0}),
    );
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"c","modifier":{"type":"wireframe","thickness":0.1}}),
    );
    assert_eq!(r["modifiers"]["stages"][0]["faces"], 48, "{r}");
    let m = s.object("c").unwrap().evaluated();
    assert!(m.boundary_loops().is_empty());
    assert!(crate::ops::signed_volume(&m) > 0.0);
    ok(
        &mut s,
        json!({"op":"set_modifier","object":"c","index":0,"set":{"replace_original":false}}),
    );
    assert_eq!(s.object("c").unwrap().evaluated().num_faces(), 54);
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"c","index":0,"set":{"offset":2}}),
    );
    assert_eq!(e["field"], "set.offset", "{e}");
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"c","index":0,"set":{"thickness":0}}),
    );
    assert_eq!(e["field"], "set.thickness", "{e}");
    // The budget counts 2 faces per corner: a 100 x 100 grid makes 80,000.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":100,"ny":100}),
    );
    ok(&mut s, json!({"op":"set_limits","max_faces":50000}));
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"g","modifier":{"type":"wireframe"}}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["estimated_faces"], 80000, "{e}");
    ok(&mut s, json!({"op":"set_limits","max_faces":100000}));
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"g","modifier":{"type":"wireframe","boundary":true}}),
    );
    assert_eq!(s.object("g").unwrap().evaluated().num_faces(), 80000 + 800);
    ok(
        &mut s,
        json!({"op":"apply_modifier","object":"g","index":0}),
    );
    assert_eq!(s.object("g").unwrap().mesh.num_faces(), 80800);
}

/// The command-api.md example, run as written.
#[test]
fn doc_example_runs() {
    let mut s = Session::new();
    let out = s.apply_json(
        r#"[
  {"op":"create_primitive","kind":"uv_sphere","name":"core_ball","radius":0.5},
  {"op":"create_primitive","kind":"cylinder","name":"wrap_tube","radius":0.7,"height":0.6,"capped":false},
  {"op":"add_modifier","object":"wrap_tube","modifier":{"type":"shrinkwrap","target":"core_ball","offset":0.01}},
  {"op":"create_primitive","kind":"cube","name":"trellis","size":1,"center":[2,0,0]},
  {"op":"add_modifier","object":"trellis","modifier":{"type":"subdivide","levels":1}},
  {"op":"add_modifier","object":"trellis","modifier":{"type":"wireframe","thickness":0.04}}
]"#,
    );
    assert!(out.contains(r#""ok":true"#), "{out}");
    for name in ["wrap_tube", "trellis"] {
        let info = s.object(name).unwrap().modifiers_info();
        assert!(
            info.stages.iter().all(|st| st.error.is_none()),
            "{name}: {:?}",
            info.stages
        );
    }
    let body = s.object("core_ball").unwrap().evaluated();
    let ft = FitTarget::new(&body).unwrap();
    let sleeve = s.object("wrap_tube").unwrap().evaluated();
    for v in sleeve.vertices() {
        let d = ft.nearest(sleeve.position(v)).unwrap().dist;
        assert!((d - 0.01).abs() < 1e-4, "{d}");
    }
    let cage = s.object("trellis").unwrap().evaluated();
    // 24 quads after one subdivide: 96 corners, 2 faces each.
    assert_eq!(cage.num_faces(), 192);
    assert!(cage.boundary_loops().is_empty());
}
