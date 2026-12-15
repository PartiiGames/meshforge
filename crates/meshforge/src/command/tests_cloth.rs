//! `cloth_simulate` through the command API.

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

fn positions(s: &Session, name: &str) -> Vec<[f32; 3]> {
    let o = s.objects.iter().find(|o| o.name == name).unwrap();
    o.mesh.positions().to_vec()
}

/// A horizontal 1 m cloth (`n` x `n` quads) at height `y`.
fn table_cloth(s: &mut Session, n: u32, y: f32) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"grid","name":"cloth","nx":n,"ny":n,"size_x":1.0,"size_y":1.0}),
    );
    ok(
        s,
        json!({"op":"transform","object":"cloth","target":"object","rotate_deg":[-90,0,0],"translate":[0,y,0]}),
    );
}

#[test]
fn drapes_over_a_ball_and_rests_without_passing_through() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.25,"segments":48,"rings":24}),
    );
    table_cloth(&mut s, 30, 0.35);
    let r = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","colliders":["ball"],"frames":400}),
    );
    let c = &r["cloth"];
    assert_eq!(c["penetrations"], 0, "{r}");
    assert_eq!(c["at_rest"], true, "{r}");
    assert!(c["frames"].as_u64().unwrap() < 400, "{r}");
    // No preset: the solver defaults.
    assert_eq!(c["material"], "default");
    assert_eq!(r["changed_objects"], json!(["cloth"]));
    // The middle rests on the ball's top; the corners hang below it.
    let p = positions(&s, "cloth");
    let mid = p[(15 * 31 + 15) as usize];
    assert!((mid[1] - 0.25).abs() < 0.03, "middle at {mid:?}");
    assert!(p[0][1] < 0.15, "corner at {:?}", p[0]);
    // Undo puts the flat cloth back.
    ok(&mut s, json!({"op":"undo"}));
    assert!(positions(&s, "cloth")
        .iter()
        .all(|q| (q[1] - 0.35).abs() < 1e-5));
}

#[test]
fn pinned_curtain_keeps_its_top_edge() {
    // The grid stands in the xy plane: pin its top row, it hangs.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"curtain","nx":20,"ny":20,"size_x":1.0,"size_y":1.0}),
    );
    // Push it sideways so it swings, then let it settle.
    ok(
        &mut s,
        json!({"op":"transform","object":"curtain","target":"object","rotate_deg":[-30,0,0]}),
    );
    let before = positions(&s, "curtain");
    let top: Vec<usize> = (0..before.len()).filter(|&i| before[i][1] > 0.4).collect();
    assert_eq!(top.len(), 21);
    let r = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"curtain","material":"denim","frames":48,"until_rest":false,
               "pin":{"in_box":{"min":[-1,0.4,-1],"max":[1,1,1]},"domain":"vertices"}}),
    );
    assert_eq!(r["cloth"]["pinned"], 21, "{r}");
    assert_eq!(r["cloth"]["frames"], 48);
    let after = positions(&s, "curtain");
    for &i in &top {
        assert_eq!(after[i], before[i]);
    }
    // It swung towards hanging straight down: the bottom edge is under the top.
    let bottom = after[10];
    assert!(bottom[2].abs() < 0.2, "bottom at {bottom:?}");
    assert!(r["cloth"]["max_strain"].as_f64().unwrap() < 0.1, "{r}");
}

#[test]
fn same_settings_same_shape() {
    let shape = || {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.25}),
        );
        table_cloth(&mut s, 16, 0.3);
        ok(
            &mut s,
            json!({"op":"cloth_simulate","object":"cloth","colliders":["ball"],"frames":30,"material":"silk"}),
        );
        positions(&s, "cloth")
    };
    let (a, b) = (shape(), shape());
    assert!(a.iter().zip(&b).all(|(x, y)| x == y));
}

#[test]
fn bad_arguments_are_explained() {
    let mut s = Session::new();
    table_cloth(&mut s, 4, 0.5);
    let e = err(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","colliders":["cloth"]}),
    );
    assert_eq!(e["field"], "colliders");
    let e = err(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","colliders":["nope"]}),
    );
    assert_eq!(e["code"], "unknown_object");
    let e = err(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","frames":0}),
    );
    assert_eq!(e["field"], "frames");
    let e = err(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","substeps":0}),
    );
    assert_eq!(e["field"], "substeps");
    let e = err(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","density":-1}),
    );
    assert_eq!(e["field"], "density");
    let e = err(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","material":"tweed"}),
    );
    assert_eq!(e["code"], "parse", "{e}");
    // Nothing changed.
    assert!(positions(&s, "cloth")
        .iter()
        .all(|q| (q[1] - 0.5).abs() < 1e-5));
    // 4225 vertices x 100000 frames x 256 substeps is over the work cap.
    let mut s = Session::new();
    table_cloth(&mut s, 64, 0.5);
    let e = err(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","frames":100000,"substeps":256}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["limit_kind"], "cloth", "{e}");
    assert_eq!(e["limit"], cloth_cmd::MAX_CLOTH_WORK);
}

#[test]
fn brief_reply_keeps_the_cloth_payload() {
    let mut s = Session::new();
    table_cloth(&mut s, 4, 0.5);
    let out = run(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","frames":2,"until_rest":false,"reply":"brief"}),
    );
    assert_eq!(out["ok"], true, "{out}");
    let line = &out["result"];
    assert_eq!(line["cloth"]["frames"], 2, "{out}");
}

/// The table-cloth example of docs/command-api.md: it settles on the table
/// without passing through it (prints the result the docs quote).
#[test]
fn docs_table_cloth_example() {
    let mut s = Session::new();
    let out: Value = serde_json::from_str(&s.apply_json(
        r#"[
  {"op":"create_primitive","kind":"cylinder","name":"table","radius":0.5,"height":0.8,"segments":64,"center":[0,0.4,0]},
  {"op":"create_primitive","kind":"grid","name":"cloth","nx":120,"ny":120,"size_x":1.6,"size_y":1.6},
  {"op":"transform","object":"cloth","target":"object","rotate_deg":[-90,0,0],"translate":[0,0.81,0]},
  {"op":"cloth_simulate","object":"cloth","colliders":["table"],"frames":240}
]"#,
    ))
    .unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let c = &out["results"][3]["cloth"];
    println!("{c}");
    assert_eq!(c["penetrations"], 0, "{c}");
    assert_eq!(c["at_rest"], true, "{c}");
    assert!(c["p95_strain"].as_f64().unwrap() < 0.05, "{c}");
}

#[test]
fn collider_names_count_once_and_are_capped() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box","size":0.5}),
    );
    table_cloth(&mut s, 8, 0.4);
    let r = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","colliders":["box","box","box"],"frames":2,"until_rest":false}),
    );
    assert_eq!(r["cloth"]["colliders"], json!(["box"]), "{r}");
    for k in 0..=cloth_cmd::MAX_CLOTH_COLLIDERS {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":format!("c{k}"),"size":0.1,"center":[3.0 + k as f32,0,0]}),
        );
    }
    let names: Vec<String> = (0..=cloth_cmd::MAX_CLOTH_COLLIDERS)
        .map(|k| format!("c{k}"))
        .collect();
    let e = err(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","colliders":names,"frames":2}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "colliders", "{e}");
}

/// A `cloth_memory` refusal names the cloth when the cloth needs more, the
/// colliders when they do.
#[test]
fn cloth_memory_names_the_larger_share() {
    assert_eq!(super::cloth_cmd::memory_field(2 << 30, 1 << 20), "object");
    assert_eq!(super::cloth_cmd::memory_field(1 << 20, 2 << 30), "colliders");
}

#[test]
fn check_cloth_work_refusal_names_the_larger_share() {
    use super::cloth_cmd::{cloth_memory_check, CLOTH_BYTES_PER_COLLIDER_TRI, CLOTH_BYTES_PER_VERTEX, CLOTH_PLANE_BYTES, CLOTH_SELF_BYTES_PER_VERTEX};
    let field = |verts: u64, colliders: u64, tris: u64, limit: u64| match cloth_memory_check("cloth_simulate", verts, colliders, tris, true, limit) {
        Ok(()) => None,
        Err(CommandError::BudgetExceeded { limit_kind, field, estimated_faces, .. }) => {
            assert_eq!(limit_kind.as_deref(), Some("cloth_memory"));
            assert_eq!(
                estimated_faces,
                verts * (CLOTH_BYTES_PER_VERTEX + CLOTH_SELF_BYTES_PER_VERTEX + CLOTH_PLANE_BYTES * colliders) + tris * CLOTH_BYTES_PER_COLLIDER_TRI
            );
            field
        }
        Err(e) => panic!("{e:?}"),
    };
    // Under the limit: no refusal.
    assert_eq!(field(100, 1, 100, 1 << 20), None);
    // A big cloth on a small collider names the cloth object ...
    assert_eq!(field(10_000, 1, 10, 1 << 20).as_deref(), Some("object"));
    // ... a small cloth on a big collider names the colliders.
    assert_eq!(field(10, 1, 10_000, 1 << 20).as_deref(), Some("colliders"));
    // Self-collision's share counts only when it is on.
    let n = (1 << 20) / (CLOTH_BYTES_PER_VERTEX + CLOTH_SELF_BYTES_PER_VERTEX);
    assert!(cloth_memory_check("cloth_simulate", n + 1, 0, 0, true, 1 << 20).is_err());
    assert!(cloth_memory_check("cloth_simulate", n + 1, 0, 0, false, 1 << 20).is_ok());
}

/// `preset` sets density, stiffness and damping; explicit fields override
/// it; `material` is its older name; no preset keeps the solver defaults.
#[test]
fn preset_fills_the_fabric_and_fields_override_it() {
    use crate::ops::cloth::presets::DENIM;
    let args = |v: Value| -> super::cloth_cmd::ClothArgs {
        let Command::ClothSimulate { preset, material, density, stretch, shear, bend, damping, .. } =
            serde_json::from_value::<Command>(v).unwrap()
        else {
            unreachable!()
        };
        super::cloth_cmd::ClothArgs {
            object: "cloth".into(),
            colliders: None,
            pin: None,
            frames: None,
            until_rest: None,
            preset,
            material,
            density,
            stretch,
            shear,
            bend,
            damping,
            thickness: None,
            friction: None,
            self_collision: None,
            gravity: None,
            fps: None,
            substeps: None,
            look: None,
            collider_motion: None,
            pin_to: None,
            #[cfg(feature = "gpu")]
            backend: None,
        }
    };
    let opts = |v: Value| Session::cloth_options(&args(v));
    let o = opts(json!({"op":"cloth_simulate","object":"cloth","preset":"denim"})).unwrap();
    assert_eq!(
        (o.density, o.stretch, o.shear, o.bend, o.damping),
        (DENIM.density, DENIM.stretch, DENIM.shear, DENIM.bend, DENIM.damping)
    );
    let o = opts(json!({"op":"cloth_simulate","object":"cloth","material":"denim","bend":2e-6,"damping":3})).unwrap();
    assert_eq!((o.density, o.shear, o.bend, o.damping), (DENIM.density, DENIM.shear, 2e-6, 3.0));
    let d = crate::ops::cloth::ClothOptions::default();
    let o = opts(json!({"op":"cloth_simulate","object":"cloth"})).unwrap();
    assert_eq!((o.density, o.stretch, o.shear, o.bend, o.damping), (d.density, d.stretch, d.shear, d.bend, d.damping));
    // Every preset name parses and is valid.
    for p in ["cotton", "silk", "denim", "leather", "rubber", "wool", "jersey"] {
        let o = opts(json!({"op":"cloth_simulate","object":"cloth","preset":p})).unwrap();
        assert!(o.validate().is_ok(), "{p}");
    }
    // Both names at once is refused.
    let mut s = Session::new();
    table_cloth(&mut s, 4, 0.5);
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","preset":"silk","material":"silk","frames":2}));
    assert_eq!(e["field"], "material", "{e}");
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","preset":"wool","frames":2,"until_rest":false}));
    assert_eq!(r["cloth"]["material"], "wool", "{r}");
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":2,"until_rest":false}));
    assert_eq!(r["cloth"]["material"], "default", "{r}");
}

fn stack_types(s: &Session, name: &str) -> Vec<String> {
    let o = s.objects.iter().find(|o| o.name == name).unwrap();
    o.modifiers
        .entries()
        .iter()
        .map(|e| serde_json::to_value(&e.kind).unwrap()["type"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn look_adds_subdivide_and_solidify_once_and_undo_restores() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.25,"segments":32,"rings":16}),
    );
    table_cloth(&mut s, 12, 0.35);
    ok(&mut s, json!({"op":"add_modifier","object":"cloth","modifier":{"type":"transform"}}));
    let r = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","colliders":["ball"],"frames":30,"look":{}}),
    );
    assert_eq!(r["cloth"]["penetrations"], 0, "{r}");
    assert_eq!(stack_types(&s, "cloth"), ["transform", "subdivide", "solidify"]);
    // The base mesh stays the thin sheet; the evaluated one is a closed slab.
    let o = s.objects.iter().find(|o| o.name == "cloth").unwrap();
    assert_eq!(o.mesh.num_faces(), 144);
    let ev = o.evaluated();
    assert!(ev.boundary_loops().is_empty());
    assert_eq!(ev.num_faces(), 2 * 4 * 144 + 2 * 48);
    // The default 3 mm centred wall stays inside the 5 mm collision gap.
    assert!(!r["warnings"].to_string().contains("look"), "{r}");
    // Again with another look: replaced, not stacked.
    let r = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","colliders":["ball"],"frames":5,"look":{"thickness":0.02,"subdivide":2}}),
    );
    assert_eq!(stack_types(&s, "cloth"), ["transform", "subdivide", "solidify"]);
    let w = r["warnings"].to_string();
    assert!(w.contains("look's wall reaches 0.0100"), "{w}");
    // Undo brings back the previous look; zero removes it.
    ok(&mut s, json!({"op":"undo"}));
    let o = s.objects.iter().find(|o| o.name == "cloth").unwrap();
    assert_eq!(serde_json::to_value(&o.modifiers.entries()[1].kind).unwrap()["levels"], 1);
    ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","frames":1,"look":{"thickness":0,"subdivide":0}}),
    );
    assert_eq!(stack_types(&s, "cloth"), ["transform"]);
    // Export evaluates the stack: the GLB has the slab's triangles.
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":1,"look":{"subdivide":0}}));
    assert!(r["warnings"].as_array().is_some());
    let g = ok(&mut s, json!({"op":"export_glb","objects":["cloth"]}));
    let bytes = crate::io::base64::decode(g["glb_base64"].as_str().unwrap()).unwrap();
    let sc = crate::io::gltf::import(&bytes).unwrap();
    assert_eq!(sc.objects[0].mesh.num_faces(), 2 * (2 * 144 + 4 * 12));
}

#[test]
fn look_bad_options_and_budget() {
    let mut s = Session::new();
    table_cloth(&mut s, 8, 0.35);
    for (look, field) in [
        (json!({"offset":2}), "look.offset"),
        (json!({"thickness":-1}), "look.thickness"),
        (json!({"subdivide":4}), "look.subdivide"),
    ] {
        let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":1,"look":look}));
        assert_eq!(e["field"], field, "{e}");
    }
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":1,"look":{"color":1}}));
    assert_eq!(e["code"], "parse", "{e}");
    // Refused before it runs: nothing moved, no modifier added.
    assert!(positions(&s, "cloth").iter().all(|q| (q[1] - 0.35).abs() < 1e-6));
    assert!(stack_types(&s, "cloth").is_empty());
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":1,"look":{"subdivide":2}}));
    assert_eq!((e["code"].as_str(), e["field"].as_str()), (Some("budget_exceeded"), Some("modifier")), "{e}");
    ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":1,"look":{"subdivide":1}}));
}

/// `cloth_simulate` with `backend` (feature `gpu`): which backend runs and
/// why, and the CPU fallback when the GPU fails (faults injected). One
/// test, in order: the faults mark the shared device failed, which the
/// next call replaces.
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[test]
fn cloth_backend_choice_and_gpu_fallback() {
    use crate::ops::cloth::gpu::fault::{self, Fault};
    let dev = match crate::gpu::shared_device() {
        Ok(d) => d,
        Err(e) => {
            assert!(std::env::var_os("MESHFORGE_REQUIRE_GPU").is_none(), "MESHFORGE_REQUIRE_GPU is set but there is no GPU: {e}");
            eprintln!("skipped: {e}");
            return;
        }
    };
    let software = dev.summary().software;
    eprintln!("adapter: {} (software: {software})", dev.summary().name);
    let scene = || {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.25,"segments":32,"rings":16}));
        table_cloth(&mut s, 12, 0.32);
        s
    };
    let sim = |s: &mut Session, extra: Value| {
        let mut cmd = json!({"op":"cloth_simulate","object":"cloth","colliders":["ball"],"frames":6,"until_rest":false});
        for (k, v) in extra.as_object().unwrap() {
            cmd[k] = v.clone();
        }
        ok(s, cmd)
    };
    let warnings = |r: &Value| r["warnings"].as_array().cloned().unwrap_or_default().iter().map(|w| w.as_str().unwrap_or("").to_string()).collect::<Vec<_>>();

    // Forced gpu runs on any adapter, software included.
    let r = sim(&mut scene(), json!({"backend":"gpu"}));
    assert_eq!(r["cloth"]["backend"], "gpu", "{r}");
    assert_eq!(r["cloth"]["frames"], 6, "{r}");
    // auto never picks a software adapter; on hardware it waits for the
    // measured size threshold (none yet).
    let r = sim(&mut scene(), json!({"backend":"auto"}));
    let want = if software { "cpu (software adapter)" } else { "cpu (below size)" };
    assert_eq!(r["cloth"]["backend"], want, "{r}");
    // cpu is the default.
    let r = sim(&mut scene(), json!({}));
    assert_eq!(r["cloth"]["backend"], "cpu", "{r}");
    // Self-collision has no GPU path.
    let r = sim(&mut scene(), json!({"backend":"gpu","self_collision":true}));
    assert_eq!(r["cloth"]["backend"], "cpu (no gpu path)", "{r}");

    // An error outside any error scope while building (wgpu's default
    // handler would panic): the CPU runs it, with a warning.
    fault::set(Some(Fault::UncapturedAtSetup));
    let r = sim(&mut scene(), json!({"backend":"gpu"}));
    fault::set(None);
    assert_eq!(r["cloth"]["backend"], "cpu (gpu failed)", "{r}");
    assert!(warnings(&r).iter().any(|w| w.contains("GPU setup failed")), "{r}");
    assert_eq!(r["cloth"]["frames"], 6, "{r}");

    // The failed device was dropped from the cache: a new one runs.
    let r = sim(&mut scene(), json!({"backend":"gpu"}));
    assert_eq!(r["cloth"]["backend"], "gpu", "{r}");

    // The same at frame 3: frames 1-2 on the GPU, 3-6 on the CPU.
    fault::set(Some(Fault::UncapturedAtFrame(3)));
    let r = sim(&mut scene(), json!({"backend":"gpu"}));
    fault::set(None);
    assert_eq!(r["cloth"]["backend"], "cpu (gpu failed)", "{r}");
    assert!(warnings(&r).iter().any(|w| w.contains("GPU failed at frame 3")), "{r}");
    assert_eq!(r["cloth"]["frames"], 6, "{r}");

    // Non-finite positions read back at frame 2: not an error, the CPU
    // carries on from frame 1.
    fault::set(Some(Fault::NonFiniteAtFrame(2)));
    let mut s = scene();
    let r = sim(&mut s, json!({"backend":"gpu"}));
    fault::set(None);
    assert_eq!(r["cloth"]["backend"], "cpu (gpu failed)", "{r}");
    assert!(warnings(&r).iter().any(|w| w.contains("GPU failed at frame 2") && w.contains("non-finite")), "{r}");
    assert_eq!(r["cloth"]["frames"], 6, "{r}");
    assert!(positions(&s, "cloth").iter().flatten().all(|c| c.is_finite()));

    // A finite blow-up read back (2e9, past MAX_COORDINATE) at frame 3:
    // also a GPU failure, not "unstable"; the CPU carries on.
    fault::set(Some(Fault::HugeAtFrame(3)));
    let mut s = scene();
    let r = sim(&mut s, json!({"backend":"gpu"}));
    fault::set(None);
    assert_eq!(r["cloth"]["backend"], "cpu (gpu failed)", "{r}");
    assert!(warnings(&r).iter().any(|w| w.contains("GPU failed at frame 3") && w.contains("from the origin")), "{r}");
    assert_eq!(r["cloth"]["frames"], 6, "{r}");
    assert!(positions(&s, "cloth").iter().flatten().all(|c| c.abs() < 1e3));
}
