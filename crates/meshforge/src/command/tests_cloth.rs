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
    use super::cloth_cmd::cloth_memory_check;
    use crate::ops::cloth::budget::{CLOTH_BYTES_PER_COLLIDER_TRI, CLOTH_BYTES_PER_VERTEX, CLOTH_PLANE_BYTES, CLOTH_SELF_BYTES_PER_VERTEX};
    let field = |verts: u64, colliders: u64, tris: u64, limit: u64| match cloth_memory_check("cloth_simulate", verts, colliders, tris, true, (false, 0), limit) {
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
    assert!(cloth_memory_check("cloth_simulate", n + 1, 0, 0, true, (false, 0), 1 << 20).is_err());
    assert!(cloth_memory_check("cloth_simulate", n + 1, 0, 0, false, (false, 0), 1 << 20).is_ok());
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
            self_exclusion: None,
            edge_contact: None,
            gravity: None,
            fps: None,
            substeps: None,
            look: None,
            collider_motion: None,
            pin_to: None,
            union_colliders: None,
            regions: None,
            solver_iterations: None,
            shape_stiffness: None,
            shape_radius: None,
            shape_levels: None,
            rest_object: None,
            rest_from_pattern: None,
            rest_bend: None,
            seam_bend_deg: None,
            bend_model_from: None,
            worst_edges: None,
            check_crossings: None,
            untangle: None,
            target_object: None,
            target_strength: None,
            target_max_dist: None,
            target_regions: None,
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
    for p in ["cotton", "silk", "denim", "leather", "rubber", "wool", "jersey", "twill", "twill_structured", "felt"] {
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
/// The tests on the shared GPU device run one at a time: a fault injected
/// on it by one would also stop the other's frames if they overlapped
/// (errors outside a scope carry no owner; `GpuDevice::failure`).
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
static SHARED_GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[test]
fn cloth_backend_choice_and_gpu_fallback() {
    use crate::ops::cloth::gpu::fault::{self, Fault};
    let _one = SHARED_GPU.lock().unwrap_or_else(|p| p.into_inner());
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

#[test]
fn regions_stiffen_tagged_faces_and_check_their_scales() {
    // A strip clamped at one end (two rows pinned), the half next
    // to the pin tagged; with that half 100x stiffer the free end hangs
    // higher than without.
    let tip = |regions: Option<Value>| {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"strip","nx":20,"ny":4,"size_x":0.1,"size_y":0.02}));
        ok(&mut s, json!({"op":"transform","object":"strip","target":"object","rotate_deg":[-90,0,0]}));
        ok(&mut s, json!({"op":"select","object":"strip","select":{"in_box":{"min":[-1,-1,-1],"max":[0.0,1,1]}}}));
        ok(&mut s, json!({"op":"tag","object":"strip","name":"stiff"}));
        let mut c = json!({"op":"cloth_simulate","object":"strip","bend":1e-6,"frames":48,"until_rest":false,
            "pin":{"in_box":{"min":[-1,-1,-1],"max":[-0.044,1,1]},"domain":"vertices"}});
        if let Some(r) = regions {
            c["regions"] = r;
        }
        ok(&mut s, c);
        positions(&s, "strip").iter().map(|p| p[1]).fold(f32::INFINITY, f32::min)
    };
    let plain = tip(None);
    let stiff = tip(Some(json!([{"select":{"tag":"stiff"},"bend_scale":100.0}])));
    assert!(stiff > plain + 0.003, "stiff tip {stiff}, plain {plain}");
    // Scale 1 everywhere: the same as none, bit for bit.
    let ones = tip(Some(json!([{"select":{"tag":"stiff"},"bend_scale":1.0,"stretch_scale":1.0}])));
    assert_eq!(ones.to_bits(), plain.to_bits());

    let mut s = Session::new();
    table_cloth(&mut s, 4, 0.5);
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":2,"regions":[{"select":{"tag":"x"},"bend_scale":-1}]}));
    assert!(e.to_string().contains("bend_scale"), "{e}");
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":2,"regions":[{"select":{"in_box":{"min":[5,5,5],"max":[6,6,6]}},"bend_scale":2}]}));
    assert!(r["warnings"].to_string().contains("region 0 matched nothing"), "{r}");
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":2,"regions":[{"select":{"all":true}}]}));
    assert!(r["warnings"].to_string().contains("region 0 sets neither"), "{r}");
    let many = vec![json!({"select":{"all":true},"bend_scale":2}); cloth_cmd::MAX_CLOTH_REGIONS + 1];
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":2,"regions":many}));
    let cap = format!("at most {}", cloth_cmd::MAX_CLOTH_REGIONS);
    assert!(e.to_string().contains(&cap), "{e}");
}

#[test]
fn shape_matching_holds_a_strip_and_stiff_presets_turn_it_on() {
    // The clamped strip of the regions test, 8 substeps: shape matching
    // (whole cloth, or a region; or a stiff preset) holds it nearly level.
    let tip = |extra: Value| {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"strip","nx":20,"ny":4,"size_x":0.1,"size_y":0.02}));
        ok(&mut s, json!({"op":"transform","object":"strip","target":"object","rotate_deg":[-90,0,0]}));
        ok(&mut s, json!({"op":"select","object":"strip","select":{"in_box":{"min":[-1,-1,-1],"max":[0.0,1,1]}}}));
        ok(&mut s, json!({"op":"tag","object":"strip","name":"root"}));
        let mut c = json!({"op":"cloth_simulate","object":"strip","bend":1e-6,"frames":48,"until_rest":false,"substeps":8,
            "pin":{"in_box":{"min":[-1,-1,-1],"max":[-0.044,1,1]},"domain":"vertices"}});
        for (k, v) in extra.as_object().unwrap() {
            c[k] = v.clone();
        }
        ok(&mut s, c);
        positions(&s, "strip").iter().map(|p| p[1]).fold(f32::INFINITY, f32::min)
    };
    let plain = tip(json!({}));
    let held = tip(json!({"shape_stiffness":1e6}));
    let felt = tip(json!({"preset":"felt"}));
    let off = tip(json!({"preset":"felt","shape_stiffness":0}));
    let root = tip(json!({"regions":[{"select":{"tag":"root"},"shape_stiffness":1e6}]}));
    let iters = tip(json!({"solver_iterations":4}));
    assert!(plain < -0.08, "plain {plain}");
    assert!(held > -0.005, "held {held}");
    assert!(felt > -0.01, "felt {felt}");
    assert!(off < felt - 0.01, "felt without shape matching {off} vs {felt}");
    assert!(root > plain + 0.01 && root < held, "root {root}");
    assert!(iters > plain, "iterations {iters} vs {plain}");
    let mut s = Session::new();
    table_cloth(&mut s, 4, 0.5);
    for (k, v) in [("shape_stiffness", json!(-1)), ("solver_iterations", json!(0)), ("shape_levels", json!(9))] {
        let mut c = json!({"op":"cloth_simulate","object":"cloth","frames":2});
        c[k] = v;
        let e = err(&mut s, c);
        assert_eq!(e["field"], k, "{e}");
    }
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":2,"regions":[{"select":{"tag":"x"},"shape_stiffness":-1}]}));
    assert!(e.to_string().contains("shape_stiffness"), "{e}");
}

#[test]
fn work_and_memory_budgets_count_iterations_and_shape_matching() {
    let mut s = Session::new();
    table_cloth(&mut s, 99, 0.5); // 10,000 vertices
    let kind = |s: &Session, v: &Value| match s.check_cloth_work(&serde_json::from_value::<Command>(v.clone()).unwrap()) {
        Ok(()) => "ok".to_string(),
        Err(CommandError::BudgetExceeded { limit_kind, .. }) => limit_kind.unwrap_or_default(),
        Err(e) => format!("{e}"),
    };
    let base = json!({"op":"cloth_simulate","object":"cloth","frames":200,"substeps":32});
    // 10k x 200 x 32 = 64M vertex-substeps: within the work budget; each
    // solver iteration is another pass, so 8 of them are refused.
    assert_eq!(kind(&s, &base), "ok");
    let mut it = base.clone();
    it["solver_iterations"] = json!(2);
    assert_eq!(kind(&s, &it), "ok");
    it["solver_iterations"] = json!(8);
    assert_eq!(kind(&s, &it), "cloth");
    // Each shape-matching level is one more pass: 4 levels (5x) of 64M is
    // over, whether asked for directly, by a stiff preset or by a region.
    let mut sh = base.clone();
    sh["shape_stiffness"] = json!(1e5);
    sh["shape_levels"] = json!(4);
    assert_eq!(kind(&s, &sh), "cloth");
    let mut pr = base.clone();
    pr["preset"] = json!("felt");
    pr["shape_levels"] = json!(4);
    assert_eq!(kind(&s, &pr), "cloth");
    // ... and a stiff preset with shape matching turned off is not charged.
    pr["shape_stiffness"] = json!(0);
    assert_eq!(kind(&s, &pr), "ok");
    let mut rg = base.clone();
    rg["shape_levels"] = json!(4);
    rg["regions"] = json!([{"select":{"tag":"x"},"shape_stiffness":1e4}]);
    assert_eq!(kind(&s, &rg), "cloth");

    // Memory: 300k vertices fit without shape matching (768 B each) and
    // not with four levels (up to 1.5 KiB per vertex per level).
    use super::cloth_cmd::{cloth_memory_check, MAX_CLOTH_BYTES};
    assert!(cloth_memory_check("cloth_simulate", 300_000, 0, 0, false, (false, 0), MAX_CLOTH_BYTES).is_ok());
    assert!(cloth_memory_check("cloth_simulate", 300_000, 0, 0, false, (true, 0), MAX_CLOTH_BYTES).is_ok());
    match cloth_memory_check("cloth_simulate", 300_000, 0, 0, false, (true, 4), MAX_CLOTH_BYTES) {
        Err(CommandError::BudgetExceeded { limit_kind, .. }) => assert_eq!(limit_kind.as_deref(), Some("cloth_memory")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn shape_matching_warnings() {
    let mut s = Session::new();
    table_cloth(&mut s, 4, 0.5);
    // Radius or levels without any shape stiffness.
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":1,"shape_levels":2}));
    assert!(r["warnings"].to_string().contains("do nothing with shape matching off"), "{r}");
    // Every vertex pinned: no cluster has a free vertex to move, none forms.
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":1,"shape_stiffness":1e5,
        "pin":{"in_box":{"min":[-9,-9,-9],"max":[9,9,9]},"domain":"vertices"}}));
    assert!(r["warnings"].to_string().contains("no cluster formed"), "{r}");
}

/// Region stiffness on the GPU: the scales are baked into each
/// constraint's compliance, which the GPU uploads, so a stiffened region
/// hangs higher there as on the CPU, and close to the CPU's result.
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[test]
fn regions_stiffen_on_the_gpu_like_the_cpu() {
    let _one = SHARED_GPU.lock().unwrap_or_else(|p| p.into_inner());
    if let Err(e) = crate::gpu::shared_device() {
        assert!(std::env::var_os("MESHFORGE_REQUIRE_GPU").is_none(), "MESHFORGE_REQUIRE_GPU is set but there is no GPU: {e}");
        eprintln!("skipped: {e}");
        return;
    }
    let tip = |regions: Option<Value>, backend: &str| {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"strip","nx":20,"ny":4,"size_x":0.1,"size_y":0.02}));
        ok(&mut s, json!({"op":"transform","object":"strip","target":"object","rotate_deg":[-90,0,0]}));
        ok(&mut s, json!({"op":"select","object":"strip","select":{"in_box":{"min":[-1,-1,-1],"max":[0.0,1,1]}}}));
        ok(&mut s, json!({"op":"tag","object":"strip","name":"stiff"}));
        let mut c = json!({"op":"cloth_simulate","object":"strip","bend":1e-6,"frames":48,"until_rest":false,"backend":backend,
            "pin":{"in_box":{"min":[-1,-1,-1],"max":[-0.044,1,1]},"domain":"vertices"}});
        if let Some(r) = regions {
            c["regions"] = r;
        }
        let r = ok(&mut s, c);
        assert_eq!(r["cloth"]["backend"], backend, "{r}");
        positions(&s, "strip").iter().map(|p| p[1]).fold(f32::INFINITY, f32::min)
    };
    let stiff = || Some(json!([{"select":{"tag":"stiff"},"bend_scale":100.0}]));
    let (plain_gpu, stiff_gpu, stiff_cpu) = (tip(None, "gpu"), tip(stiff(), "gpu"), tip(stiff(), "cpu"));
    eprintln!("tip y: gpu plain {plain_gpu}, gpu stiff {stiff_gpu}, cpu stiff {stiff_cpu}");
    assert!(stiff_gpu > plain_gpu + 0.003, "gpu: stiff tip {stiff_gpu}, plain {plain_gpu}");
    assert!((stiff_gpu - stiff_cpu).abs() < 0.25 * (stiff_gpu - plain_gpu), "gpu {stiff_gpu} vs cpu {stiff_cpu}");
}

/// The stiff-cloth options have no GPU path: with `backend: "gpu"` the call
/// runs on the CPU with a warning, the same bits as `backend: "cpu"`.
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[test]
fn stiff_cloth_options_run_on_the_cpu_with_a_gpu_backend() {
    let _one = SHARED_GPU.lock().unwrap_or_else(|p| p.into_inner());
    if let Err(e) = crate::gpu::shared_device() {
        assert!(std::env::var_os("MESHFORGE_REQUIRE_GPU").is_none(), "MESHFORGE_REQUIRE_GPU is set but there is no GPU: {e}");
        eprintln!("skipped: {e}");
        return;
    }
    let run = |extra: Value, backend: &str| {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.25,"segments":32,"rings":16}));
        table_cloth(&mut s, 12, 0.32);
        ok(&mut s, json!({"op":"select","object":"cloth","select":{"in_box":{"min":[-9,-9,-9],"max":[9,9,9]}}}));
        ok(&mut s, json!({"op":"tag","object":"cloth","name":"all"}));
        let mut cmd = json!({"op":"cloth_simulate","object":"cloth","colliders":["ball"],"frames":4,"until_rest":false,"substeps":8,"backend":backend});
        for (k, v) in extra.as_object().unwrap() {
            cmd[k] = v.clone();
        }
        let r = ok(&mut s, cmd);
        (r, positions(&s, "cloth"))
    };
    for extra in [
        json!({"shape_stiffness":1e5}),
        json!({"preset":"felt"}),
        json!({"regions":[{"select":{"tag":"all"},"shape_stiffness":1e5}]}),
        json!({"solver_iterations":2}),
    ] {
        let (r, got) = run(extra.clone(), "gpu");
        assert_eq!(r["cloth"]["backend"], "cpu (no gpu path)", "{extra}: {r}");
        assert!(r["warnings"].to_string().contains("run on the CPU only"), "{extra}: {r}");
        let (rc, want) = run(extra.clone(), "cpu");
        assert_eq!(rc["cloth"]["backend"], "cpu", "{extra}: {rc}");
        assert_eq!(got, want, "{extra}: the fallback differs from a CPU run");
    }
    // Without them the same scene takes the GPU.
    let (r, _) = run(json!({}), "gpu");
    assert_eq!(r["cloth"]["backend"], "gpu", "{r}");
}

#[test]
fn a_non_finite_cloth_vertex_names_the_object() {
    // The commands refuse to make one (transform, the importers), so the
    // test writes it in place: an object edited outside the command layer.
    let mut s = Session::new();
    table_cloth(&mut s, 4, 0.5);
    let o = s.objects.iter_mut().find(|o| o.name == "cloth").unwrap();
    std::sync::Arc::make_mut(o).mesh.positions_mut()[7] = [f32::NAN, 0.0, 0.0];
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":1}));
    assert_eq!(e["field"], "object", "{e}");
    assert!(e["reason"].as_str().unwrap_or("").contains("vertex 7 has a non-finite rest position"), "{e}");
    assert_eq!(e["valid_range"], "finite vertex positions", "{e}");
    assert_eq!(e["hint"], "the object has a non-finite vertex position: rebuild it or restore it from a checkpoint", "{e}");
}

#[test]
fn rest_from_pattern_rests_a_garment_at_its_pattern_lengths() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"garment","kind":"dress_form"}));
    ok(&mut s, json!({"op":"garment","kind":"tshirt","form":"dress_form","target_vertices":600}));
    let start = positions(&s, "tshirt");
    // Zero frames are refused, so a still cloth: no gravity, one frame.
    let r = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"tshirt","colliders":["dress_form"],"pin":{"tag":"shoulders"},
               "rest_from_pattern":true,"seam_bend_deg":5,"gravity":[0,0,0],"frames":1,"substeps":4,"until_rest":false}),
    );
    // The strain reported is against the pattern: the relaxed placement is
    // within a few percent of it, not exactly at it.
    let p95 = r["cloth"]["p95_strain"].as_f64().unwrap();
    assert!(p95 > 0.0 && p95 < 0.1, "{r}");
    assert_eq!(start.len(), positions(&s, "tshirt").len());
    // Undo, then the same with the start as the rest: strain about 0.
    ok(&mut s, json!({"op":"undo"}));
    let r0 = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"tshirt","colliders":["dress_form"],"pin":{"tag":"shoulders"},
               "gravity":[0,0,0],"frames":1,"substeps":4,"until_rest":false}),
    );
    assert!(r0["cloth"]["p95_strain"].as_f64().unwrap() < p95, "{r0} vs {r}");
}

#[test]
fn rest_object_and_its_refusals() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"cloth","nx":8,"ny":8,"size_x":0.5,"size_y":0.5}));
    ok(&mut s, json!({"op":"duplicate","object":"cloth","name":"rest","scale":1.1}));
    let r = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","rest_object":"rest","pin":{"vertices":[0,8]},"frames":2,"until_rest":false}),
    );
    // Rest 10 % longer than the start: the cloth starts compressed.
    assert!(r["cloth"]["max_strain"].as_f64().unwrap() > 0.05, "{r}");
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"other","nx":4,"ny":8,"size_x":0.5,"size_y":0.5}));
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","rest_object":"other","frames":1}));
    assert_eq!(e["field"], "rest_object", "{e}");
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","rest_object":"nope","frames":1}));
    assert_eq!(e["code"], "unknown_object", "{e}");
    // A grid is quads: no pattern rest.
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","rest_from_pattern":true,"frames":1}));
    assert_eq!(e["field"], "rest_from_pattern", "{e}");
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","seam_bend_deg":10,"frames":1}));
    assert_eq!(e["field"], "seam_bend_deg", "{e}");
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","rest_bend":"rest_object","frames":1}));
    assert_eq!(e["field"], "rest_bend", "{e}");
    // rest_bend alone: flat rest angles on the start's lengths.
    ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","rest_bend":"flat","frames":1}));
}

#[test]
fn union_colliders_are_static_listed_colliders() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"garment","kind":"dress_form"}));
    table_cloth(&mut s, 6, 1.8);
    let r = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","colliders":["dress_form"],"union_colliders":["dress_form"],"frames":2,"until_rest":false}),
    );
    assert_eq!(r["cloth"]["colliders"], json!(["dress_form"]), "{r}");
    let e = err(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","colliders":["dress_form"],"union_colliders":["box"],"frames":2}),
    );
    assert_eq!(e["field"], "union_colliders", "{e}");
    let e = err(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","colliders":["dress_form"],"union_colliders":["dress_form"],
               "pin":{"vertices":[0]},"pin_to":"dress_form","frames":2}),
    );
    assert_eq!(e["field"], "union_colliders", "{e}");
    assert!(e["message"].as_str().unwrap().contains("moves"), "{e}");
    // A union of one closed shell buries nothing: a warning with a weld hint.
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box","size":0.5,"center":[3.0,0.0,0.0]}));
    let out = run(
        &mut s,
        json!({"op":"cloth_simulate","object":"cloth","colliders":["dress_form","box"],"union_colliders":["dress_form","box"],"frames":2,"until_rest":false}),
    );
    let w = out["result"]["warnings"].to_string();
    assert!(w.contains("'box' buried nothing") && w.contains("weld") && !w.contains("'dress_form' buried"), "{out}");
}

/// The reply's strain extremes and worst edges, and the opt-in crossing
/// check before and after.
#[test]
fn reply_lists_worst_edges_and_opt_in_crossings() {
    let run = |extra: Value| {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"grid","name":"curtain","nx":12,"ny":12,"size_x":1.0,"size_y":1.0}),
        );
        let mut cmd = json!({"op":"cloth_simulate","object":"curtain","frames":12,"until_rest":false,
               "pin":{"vertices":[0,12]}});
        for (k, v) in extra.as_object().unwrap() {
            cmd[k] = v.clone();
        }
        run(&mut s, cmd)
    };
    // By default: the extremes, no list (short replies).
    let r = run(json!({}));
    let c = &r["result"]["cloth"];
    assert!(c.get("worst_edges").is_none() && c.get("crossings").is_none(), "{c}");
    assert!(c["max_stretch"].is_number() && c["max_compression"].is_number(), "{c}");
    let r = run(json!({"worst_edges":8}));
    let c = &r["result"]["cloth"];
    let w = c["worst_edges"].as_array().unwrap();
    assert_eq!(w.len(), 8, "{c}");
    let abs = |e: &Value| e["strain"].as_f64().unwrap().abs();
    assert!(w.windows(2).all(|p| abs(&p[0]) >= abs(&p[1])), "{c}");
    assert_eq!(abs(&w[0]), c["max_strain"].as_f64().unwrap());
    let (hi, lo) = (c["max_stretch"].as_f64().unwrap(), c["max_compression"].as_f64().unwrap());
    assert!(hi >= 0.0 && lo <= 0.0, "{c}");
    assert_eq!(c["max_strain"].as_f64().unwrap(), hi.max(-lo));
    for e in w {
        let (rest, len) = (e["rest"].as_f64().unwrap(), e["length"].as_f64().unwrap());
        assert!((len / rest - 1.0 - e["strain"].as_f64().unwrap()).abs() < 1e-5, "{e}");
    }
    assert!(c.get("crossings").is_none(), "{c}");
    // Fewer, none, too many.
    let r = run(json!({"worst_edges":3,"check_crossings":true}));
    let c = &r["result"]["cloth"];
    assert_eq!(c["worst_edges"].as_array().unwrap().len(), 3, "{c}");
    assert_eq!(c["crossings"]["before"], 0, "{c}");
    assert!(c["crossings"]["after"].as_u64().is_some(), "{c}");
    assert!(c["crossings"]["before_pairs"].as_array().unwrap().is_empty(), "{c}");
    assert_eq!(c["crossings"]["complete"], true, "{c}");
    assert_eq!(c["crossings"]["new"], c["crossings"]["after"], "{c}");
    assert_eq!(c["crossings"]["new_exact"], true, "{c}");
    let r = run(json!({"worst_edges":0}));
    assert!(r["result"]["cloth"].get("worst_edges").is_none(), "{r}");
    let r = run(json!({"worst_edges":2000}));
    assert_eq!(r["error"]["field"], "worst_edges", "{r}");
    // The same call, the same reply.
    assert_eq!(run(json!({"check_crossings":true})), run(json!({"check_crossings":true})));
}

/// The crossing warning compares the pairs, not the counts: a run that
/// untangles one pair and makes another has made a new crossing. Where
/// `before` kept only some pairs, or its scan stopped, only the known range
/// is compared and `new` is a lower bound.
#[test]
fn new_crossings_compare_sets() {
    use super::cloth_cmd::new_crossings;
    use crate::ops::cloth::Crossings;
    let all = |p: &[[u32; 2]]| Crossings { count: p.len(), pairs: p.to_vec(), tests: 100, visits: 100, complete: true };
    assert_eq!(new_crossings(&all(&[[0, 1], [2, 3]]), &all(&[[0, 1], [2, 3]])), (0, true));
    assert_eq!(new_crossings(&all(&[[0, 1], [2, 3]]), &all(&[[0, 1], [4, 5]])), (1, true));
    assert_eq!(new_crossings(&all(&[[0, 1], [2, 3]]), &all(&[])), (0, true));
    assert_eq!(new_crossings(&all(&[]), &all(&[[0, 1], [1, 2]])), (2, true));
    // `before` kept 2 of 5 pairs: [5, 6] and [7, 8] are past its last kept
    // pair, unknown there, so not counted; [0, 2] is known new.
    let kept = Crossings { count: 5, ..all(&[[0, 1], [2, 3]]) };
    let after = all(&[[0, 1], [0, 2], [5, 6], [7, 8]]);
    assert_eq!(new_crossings(&kept, &after), (1, false));
    // `before`'s scan stopped in face 2: only first faces below 2 known.
    let stopped = Crossings { complete: false, ..all(&[[0, 1], [2, 3]]) };
    assert_eq!(new_crossings(&stopped, &all(&[[0, 2], [2, 4], [3, 4]])), (1, false));
    // Stopped before finding any: nothing known.
    let none = Crossings { complete: false, ..all(&[]) };
    assert_eq!(new_crossings(&none, &all(&[[0, 1]])), (0, false));
    // `after` kept only some: what it kept is compared, a lower bound.
    let after_kept = Crossings { count: 9, ..all(&[[0, 2]]) };
    assert_eq!(new_crossings(&all(&[[0, 1]]), &after_kept), (1, false));
}

/// Old replies without `new`, `new_exact` or `complete` still read.
#[test]
fn crossing_reply_defaults() {
    let c: ClothCrossings = serde_json::from_value(json!({"before":1,"after":2,"before_pairs":[],"after_pairs":[]})).unwrap();
    // new_exact false: an old reply cannot say its new count was exact.
    assert_eq!((c.new, c.new_exact, c.complete), (0, false, true));
}

/// `check_crossings` charges two capped scans to the work budget.
#[test]
fn crossing_scans_are_charged() {
    use crate::ops::cloth::budget::crossing_work;
    use crate::ops::cloth::CROSSING_MAX_TESTS;
    assert_eq!(crossing_work(0, 2), 0);
    // 4950 pairs: each tested (1) and visited (a quarter).
    assert_eq!(crossing_work(100, 2), 2 * (4950 + 4950 / 4));
    // Capped: 2^24 tests and 2^26 visits a scan.
    assert_eq!(crossing_work(1 << 20, 2), 2 * (CROSSING_MAX_TESTS + CROSSING_MAX_TESTS));
    const { assert!(4 * CROSSING_MAX_TESTS <= cloth_cmd::MAX_CLOTH_WORK / 4) };
}

#[test]
fn budget_hints_name_union_colliders_cost() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"garment","kind":"dress_form"}));
    table_cloth(&mut s, 40, 1.8);
    let hint = |v: Value| match s.check_cloth_work(&serde_json::from_value::<Command>(v).unwrap()) {
        Err(CommandError::BudgetExceeded { hint, .. }) => hint,
        r => panic!("{r:?}"),
    };
    let big = json!({"op":"cloth_simulate","object":"cloth","colliders":["dress_form"],"frames":100000,"substeps":256,"union_colliders":["dress_form"]});
    let h = hint(big.clone());
    assert!(h.contains("union_colliders") && h.contains("64 queries per triangle") && h.contains("decimate them"), "{h}");
    let mut plain = big;
    plain.as_object_mut().unwrap().remove("union_colliders");
    assert!(!hint(plain).contains("union_colliders"));
}

/// One warning per case; at the cap only the cap warning (not also "cannot
/// tell") unless the run surely made new crossings.
#[test]
fn crossing_warning_choice() {
    use super::cloth_cmd::{crossing_warnings, CrossingWarning::*};
    assert_eq!(crossing_warnings(0, true, true), &[]);
    assert_eq!(crossing_warnings(3, true, true), &[New]);
    assert_eq!(crossing_warnings(3, false, true), &[New]);
    assert_eq!(crossing_warnings(0, false, true), &[CannotTell]);
    assert_eq!(crossing_warnings(0, false, false), &[Cap]);
    assert_eq!(crossing_warnings(0, true, false), &[Cap]);
    assert_eq!(crossing_warnings(2, false, false), &[New, Cap]);
}

/// The memory refusal with a rest and/or check_crossings: the field of the
/// larger extra, a hint naming each extra present, advice for those only,
/// sizes rounded up (never "about 0 MiB").
#[test]
fn rest_and_crossing_refusal_names_the_larger_extra() {
    use super::cloth_cmd::{approx_size, extra_refusal};
    assert_eq!(approx_size(1), "1 KiB");
    assert_eq!(approx_size(300 << 10), "300 KiB");
    assert_eq!(approx_size((1 << 20) + 1), "2 MiB");
    let mib = 1u64 << 20;
    // Rest only.
    let (f, h) = extra_refusal(1000, 600 * mib, Some("rest_from_pattern"), 500 << 10, 0, 0, "check_crossings");
    assert_eq!(f, "rest_from_pattern");
    assert!(h.contains("the call needs about 600 MiB") && h.contains("a separate rest adds about 500 KiB"), "{h}");
    assert!(h.ends_with("decimate the cloth, or simulate without the rest") && !h.contains("crossing"), "{h}");
    // Crossings only.
    let (f, h) = extra_refusal(1000, 600 * mib, None, 0, 3 * mib, 2000, "check_crossings");
    assert_eq!(f, "check_crossings");
    assert!(h.contains("the crossing check of 2000 cloth triangles adds about 3 MiB") && !h.contains("rest"), "{h}");
    assert!(h.ends_with("decimate the cloth, or leave check_crossings off"), "{h}");
    // Both, the rest larger: its field; both named and advised.
    let (f, h) = extra_refusal(1000, 600 * mib, Some("rest_object"), 5 * mib, 3 * mib, 2000, "check_crossings");
    assert_eq!(f, "rest_object");
    assert!(h.contains("a separate rest adds about 5 MiB") && h.contains("adds about 3 MiB"), "{h}");
    assert!(h.ends_with("decimate the cloth, simulate without the rest, or leave check_crossings off"), "{h}");
    // Both, the crossings larger.
    let (f, h) = extra_refusal(1000, 600 * mib, Some("rest_bend"), mib, 4 * mib, 2000, "check_crossings");
    assert_eq!(f, "check_crossings");
    assert!(h.contains("a separate rest adds about 1 MiB") && h.contains("adds about 4 MiB"), "{h}");
    assert!(!h.contains("about 0 "), "{h}");
}

/// `target_object` through the command: the reply's `target_distance`,
/// the refusals, the bounds, the stability warning and the work charge.
#[test]
fn target_pull_through_the_command() {
    let mut s = Session::new();
    table_cloth(&mut s, 16, 0.5);
    // The goal: a sheet 2 cm under the cloth.
    table_cloth_named(&mut s, "goal", 0.48);
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","target_object":"goal","gravity":[0,0,0],"frames":24,"substeps":16}));
    let d = &r["cloth"]["target_distance"];
    for k in ["mean", "p95", "max"] {
        assert!(d[k].as_f64().is_some_and(|x| (0.0..0.02).contains(&x)), "{k}: {r}");
    }
    // Pulled most of the way (20 1/s for 1 s: a 50 ms time constant).
    assert!(d["mean"].as_f64().unwrap() < 0.002, "{r}");
    assert!(!r["warnings"].to_string().contains("ring or fold"), "{r}");
    // Without it: no target_distance.
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","gravity":[0,0,0],"frames":2}));
    assert!(r["cloth"].get("target_distance").is_none(), "{r}");
    // Strength x substep over 0.2: warned, naming the substeps needed
    // (200 / (24 x 4) = 2.1; 200 / (24 x 0.2) = 41.7, so 42).
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","target_object":"goal","target_strength":200,"gravity":[0,0,0],"frames":2,"substeps":4}));
    let w = r["warnings"].to_string();
    assert!(w.contains("ring or fold") && w.contains("substeps 42"), "{w}");
    // The largest weight counts: 20 x 10 / (24 x 4) = 2.1 is over; 200
    // x 0.1 / (24 x 8) = 0.10 under (200 alone would be over).
    let all = json!({"all": true});
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","target_object":"goal","target_strength":20,"target_regions":[{"select":all,"weight":10}],"gravity":[0,0,0],"frames":2,"substeps":4}));
    assert!(r["warnings"].to_string().contains("ring or fold"), "{r}");
    // Pinned vertices are not pulled, so their weights do not count.
    // (20 x 10 / (24 x 8) = 1.04 on vertex 0 alone; 0.10 when it is pinned.)
    let v0 = json!({"vertices":[0]});
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","target_object":"goal","target_strength":20,"target_regions":[{"select":v0,"weight":10}],"gravity":[0,0,0],"frames":2,"substeps":8}));
    assert!(r["warnings"].to_string().contains("ring or fold"), "{r}");
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","target_object":"goal","target_strength":20,"target_regions":[{"select":v0,"weight":10}],"pin":v0,"gravity":[0,0,0],"frames":2,"substeps":8}));
    assert!(!r["warnings"].to_string().contains("ring or fold"), "{r}");
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","target_object":"goal","target_strength":200,"target_regions":[{"select":all,"weight":0.1}],"gravity":[0,0,0],"frames":2,"substeps":8}));
    assert!(!r["warnings"].to_string().contains("ring or fold"), "{r}");
    // Refusals.
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","target_object":"nope","frames":2}));
    assert_eq!(e["code"], "unknown_object", "{e}");
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","target_object":"cloth","frames":2}));
    assert_eq!(e["field"], "target_object", "{e}");
    assert!(e.to_string().contains("the cloth itself"), "{e}");
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"bare","nx":1,"ny":1}));
    ok(&mut s, json!({"op":"delete_faces","object":"bare","faces":[0],"keep_isolated_vertices":true}));
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","target_object":"bare","frames":2}));
    assert_eq!(e["field"], "target_object", "{e}");
    assert!(e.to_string().contains("no faces"), "{e}");
    for f in ["target_strength", "target_max_dist", "target_regions"] {
        let v = if f == "target_regions" { json!([{"select":all,"weight":1}]) } else { json!(1) };
        let mut c = json!({"op":"cloth_simulate","object":"cloth","frames":2});
        c[f] = v;
        let e = err(&mut s, c);
        assert_eq!(e["field"], f, "{e}");
        assert!(e.to_string().contains("needs a target_object"), "{e}");
    }
    // Bounds.
    for (f, v) in [
        ("target_strength", json!(-1)),
        ("target_strength", json!(1e5)),
        ("target_max_dist", json!(0)),
        ("target_max_dist", json!(2000)),
        ("target_regions", json!([{"select":all,"weight":-1}])),
        ("target_regions", json!([{"select":all,"weight":1001}])),
        ("target_regions", json!(vec![json!({"select":all,"weight":1}); 65])),
    ] {
        let mut c = json!({"op":"cloth_simulate","object":"cloth","target_object":"goal","frames":2});
        c[f] = v.clone();
        let e = err(&mut s, c);
        assert_eq!(e["field"], f, "{f} {v}: {e}");
    }
    // 64 regions are fine.
    ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","target_object":"goal","target_regions":vec![json!({"select":all,"weight":1}); 64],"gravity":[0,0,0],"frames":1}));
    // The work charge: the target counts as one more collider, so a run
    // the cloth alone may make (289 x 10,000 x 62 = 179M vertex-substeps,
    // under the 268M cap) is over it with a target (twice that).
    assert_eq!(cloth_cmd::MAX_CLOTH_WORK, 1 << 28);
    let check = |s: &Session, v: Value| s.check_cloth_work(&serde_json::from_value::<Command>(v).unwrap());
    let base = json!({"op":"cloth_simulate","object":"cloth","frames":10000,"substeps":62,"self_collision":false});
    assert!(check(&s, base.clone()).is_ok());
    let mut t = base.clone();
    t["target_object"] = json!("goal");
    assert!(matches!(check(&s, t), Err(CommandError::BudgetExceeded { .. })));
}

fn table_cloth_named(s: &mut Session, name: &str, y: f32) {
    ok(s, json!({"op":"create_primitive","kind":"grid","name":name,"nx":16,"ny":16,"size_x":1.0,"size_y":1.0}));
    ok(s, json!({"op":"transform","object":name,"target":"object","rotate_deg":[-90,0,0],"translate":[0,y,0]}));
}

/// bend_model_from: "start" keeps hinges bent at the start dihedral under a
/// flat rest, so the garment settles differently from the default; each is
/// deterministic.
#[test]
fn bend_model_from_start_changes_the_flat_rest_run() {
    let sim = |extra: Value| {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"garment","kind":"dress_form"}));
        ok(&mut s, json!({"op":"garment","kind":"tshirt","form":"dress_form","target_vertices":600}));
        let mut cmd = json!({"op":"cloth_simulate","object":"tshirt","colliders":["dress_form"],"pin":{"tag":"shoulders"},
               "rest_from_pattern":true,"frames":2,"substeps":8,"until_rest":false});
        for (k, v) in extra.as_object().unwrap() {
            cmd[k] = v.clone();
        }
        ok(&mut s, cmd);
        positions(&s, "tshirt")
    };
    let target = sim(json!({}));
    assert_eq!(target, sim(json!({"bend_model_from":"target"})));
    let start = sim(json!({"bend_model_from":"start"}));
    assert_eq!(start, sim(json!({"bend_model_from":"start"})));
    assert_ne!(start, target);
    // A pattern rest with rest_bend "start" has the start's angles: refused,
    // unless a seam angle makes the seams differ.
    let mut s = Session::new();
    ok(&mut s, json!({"op":"garment","kind":"dress_form"}));
    ok(&mut s, json!({"op":"garment","kind":"tshirt","form":"dress_form","target_vertices":600}));
    let pat = json!({"op":"cloth_simulate","object":"tshirt","rest_from_pattern":true,"rest_bend":"start","bend_model_from":"start",
                     "frames":1,"substeps":2,"until_rest":false});
    let e = err(&mut s, pat.clone());
    assert_eq!(e["field"], "bend_model_from", "{e}");
    let mut seamed = pat;
    seamed["seam_bend_deg"] = json!(5);
    ok(&mut s, seamed);
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"cloth","nx":4,"ny":4,"size_x":0.5,"size_y":0.5}));
    err(&mut s, json!({"op":"cloth_simulate","object":"cloth","bend_model_from":"sideways","frames":1}));
    // Only with rest angles other than the start's.
    for extra in [json!({}), json!({"rest_bend":"start"})] {
        let mut cmd = json!({"op":"cloth_simulate","object":"cloth","bend_model_from":"start","frames":1});
        for (k, v) in extra.as_object().unwrap() {
            cmd[k] = v.clone();
        }
        let e = err(&mut s, cmd);
        assert_eq!(e["field"], "bend_model_from", "{e}");
    }
    ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","bend_model_from":"start","rest_bend":"flat","frames":1}));
    // A rest_object with rest_bend "start": the start's angles, refused;
    // with its own angles (the default), accepted.
    ok(&mut s, json!({"op":"duplicate","object":"cloth","name":"rest","scale":1.1}));
    let e = err(&mut s, json!({"op":"cloth_simulate","object":"cloth","rest_object":"rest","rest_bend":"start","bend_model_from":"start","frames":1}));
    assert_eq!(e["field"], "bend_model_from", "{e}");
    ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","rest_object":"rest","bend_model_from":"start","frames":1}));
}

/// `self_exclusion` and `untangle` through `cloth_simulate`: the rest
/// exclusion changes the run (rings is the default, bit for bit), the
/// untangle reply counts crossings before and after, and both are charged
/// to the work budget.
#[test]
fn self_exclusion_and_untangle_through_the_command() {
    let sim = |extra: Value| {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.25,"segments":24,"rings":12}));
        table_cloth(&mut s, 16, 0.4);
        let mut cmd = json!({"op":"cloth_simulate","object":"cloth","colliders":["ball"],"frames":24,"until_rest":false,"self_collision":true});
        for (k, v) in extra.as_object().unwrap() {
            cmd[k] = v.clone();
        }
        let r = ok(&mut s, cmd);
        (r, positions(&s, "cloth"))
    };
    let (_, plain) = sim(json!({}));
    let (_, rings) = sim(json!({"self_exclusion":"rings"}));
    assert_eq!(plain, rings);
    let (r, rest) = sim(json!({"self_exclusion":"rest","untangle":true}));
    assert_ne!(rest, rings);
    let u = &r["cloth"]["untangle"];
    let (before, after) = (u["before"].as_u64().unwrap(), u["after"].as_u64().unwrap());
    assert!(after <= before && u["complete"] == true && u["before_complete"] == true, "{u}");
    if after == before {
        assert_eq!(u["moved"], 0, "{u}");
    }
    assert!(r["cloth"].get("crossings").is_none());
    assert_eq!(sim(json!({"self_exclusion":"rest","untangle":true})).1, rest);
    let e = {
        let mut s = Session::new();
        table_cloth(&mut s, 4, 0.4);
        err(&mut s, json!({"op":"cloth_simulate","object":"cloth","self_exclusion":"near"}))
    };
    assert!(e["message"].as_str().unwrap().contains("self_exclusion") || e["field"] == "self_exclusion", "{e}");
    // Work: 17 x 17 vertices, one collider, 32 substeps, 5000 frames fit
    // with the rings and not with the rest exclusion (5 more per vertex
    // and substep), nor with an untangle of 1000 rounds' worth.
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.25,"segments":24,"rings":12}));
    table_cloth(&mut s, 16, 0.4);
    let work = |s: &Session, v: Value| s.check_cloth_work(&serde_json::from_value::<Command>(v).unwrap());
    let base = json!({"op":"cloth_simulate","object":"cloth","colliders":["ball"],"frames":5000,"self_collision":true});
    assert!(work(&s, base.clone()).is_ok());
    let mut rest = base.clone();
    rest["self_exclusion"] = json!("rest");
    // The rest exclusion's work is the larger part: it is named.
    match work(&s, rest) {
        Err(CommandError::BudgetExceeded { field, hint, .. }) => {
            assert_eq!(field.as_deref(), Some("self_exclusion"));
            assert!(hint.contains("self_exclusion rest adds") && hint.contains("use self_exclusion rings"), "{hint}");
        }
        r => panic!("{r:?}"),
    }
    let mut unt = base;
    unt["untangle"] = json!(true);
    unt["frames"] = json!(1);
    assert!(work(&s, unt).is_ok());
}

/// A work refusal caused by untangle alone (one frame of a 160 x 160
/// sheet: the run is small, its untangle's scans are not) names untangle.
#[test]
fn an_untangle_too_big_for_the_work_budget_is_named() {
    let mut s = Session::new();
    table_cloth(&mut s, 160, 0.4);
    let work = |s: &Session, v: Value| s.check_cloth_work(&serde_json::from_value::<Command>(v).unwrap());
    let base = json!({"op":"cloth_simulate","object":"cloth","frames":1});
    assert!(work(&s, base.clone()).is_ok());
    let mut unt = base;
    unt["untangle"] = json!(true);
    match work(&s, unt) {
        Err(CommandError::BudgetExceeded { field, hint, limit_kind, .. }) => {
            assert_eq!(field.as_deref(), Some("untangle"));
            assert_eq!(limit_kind.as_deref(), Some("cloth"));
            assert!(hint.contains("untangle adds") && hint.contains("leave untangle off"), "{hint}");
        }
        r => panic!("{r:?}"),
    }
    // The pure rule: frames while the run itself is the larger part.
    use super::cloth_cmd::work_refusal;
    assert_eq!(work_refusal(10, 0, 1, 32, 100, [0, 0, 0, 0]).0, "frames");
    assert_eq!(work_refusal(10, 0, 1, 32, 100, [0, 0, 99, 0]).0, "frames");
    assert_eq!(work_refusal(10, 0, 1, 32, 100, [101, 0, 200, 0]).0, "untangle");
    assert_eq!(work_refusal(10, 0, 1, 32, 100, [300, 0, 200, 0]).0, "check_crossings");
    assert_eq!(work_refusal(10, 0, 1, 32, 100, [0, 0, 200, 300]).0, "edge_contact");
}

/// A strip folded over itself, as OBJ text: the lower layer flat at y = 0
/// (columns 0 to 15), the upper layer (16 to 30) back over it at height
/// `upper(u, v)` (column, row).
fn strip_obj(upper: &dyn Fn(u32, u32) -> f32) -> String {
    let (nu, nv, e) = (30u32, 10u32, 0.02f32);
    let w = nu + 1;
    let mut t = String::new();
    for v in 0..=nv {
        for u in 0..=nu {
            let p = if u <= 15 {
                [u as f32 * e, 0.0, v as f32 * e]
            } else {
                [(30 - u) as f32 * e + 0.0033, upper(u, v), v as f32 * e + 0.0071]
            };
            t.push_str(&format!("v {} {} {}\n", p[0], p[1], p[2]));
        }
    }
    for v in 0..nv {
        for u in 0..nu {
            let a = v * w + u + 1;
            t.push_str(&format!("f {} {} {}\nf {} {} {}\n", a, a + 1, a + w + 1, a, a + w + 1, a + w));
        }
    }
    t
}

/// With untangle, the reply's at_rest, rest_frame and rms_speed are the
/// run's. The cloth: the strip of the core's untangle tests (folded, a
/// 3 x 3 patch of the upper layer pushed through the lower), its rest the
/// unpushed fold (`rest_object`), and nothing to move it in the run: no
/// gravity, no pins (so no attachments), stretch and bend 0 (no
/// constraints), self_collision off. The run so comes to rest still
/// crossed, and the untangle then clears it from the rest's lengths (as
/// the core's `the_simulation_untangles_and_refuses_another_mesh` does):
/// the reply still says at rest, with the run's rest frame and speed and
/// no "still moving" warning. On this all-triangle mesh check_crossings'
/// face pairs are the untangle's triangle pairs, before and after.
#[test]
fn untangle_keeps_the_runs_rest_in_the_reply() {
    let pushed = |u: u32, v: u32| if (22..=24).contains(&u) && (4..=6).contains(&v) { -0.015 } else { 0.04 };
    let sim = |extra: Value| {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"import_obj","name":"cloth","data":crate::io::base64::encode(strip_obj(&pushed).as_bytes())}));
        ok(&mut s, json!({"op":"import_obj","name":"flat","data":crate::io::base64::encode(strip_obj(&|_, _| 0.04).as_bytes())}));
        let mut cmd = json!({"op":"cloth_simulate","object":"cloth","rest_object":"flat","frames":48,"gravity":[0,0,0],
            "stretch":0,"bend":0,"self_collision":false,"check_crossings":true});
        for (k, v) in extra.as_object().unwrap() {
            cmd[k] = v.clone();
        }
        ok(&mut s, cmd)
    };
    let plain = sim(json!({}));
    let p = &plain["cloth"];
    assert_eq!(p["at_rest"], true, "{plain}");
    assert!(p["rest_frame"].as_u64().is_some(), "{plain}");
    // Nothing moved in the run: as crossed after as before.
    let crossed = p["crossings"]["before"].as_u64().unwrap();
    assert!(crossed > 0 && p["crossings"]["after"] == crossed && p["crossings"]["complete"] == true, "{plain}");
    let r = sim(json!({"untangle":true}));
    let (c, u) = (&r["cloth"], &r["cloth"]["untangle"]);
    assert!(u["moved"].as_u64().unwrap() > 0, "{u}");
    assert_eq!((u["before"].as_u64(), u["after"].as_u64()), (Some(crossed), Some(0)), "{u}");
    assert_eq!((&u["before_complete"], &u["complete"]), (&json!(true), &json!(true)), "{u}");
    assert_eq!(c["crossings"]["after"], u["after"], "{r}");
    assert_eq!(c["crossings"]["before"], u["before"], "{r}");
    // The run's rest, though the untangle moved the cloth.
    assert_eq!(c["at_rest"], true, "{r}");
    assert_eq!(c["rest_frame"], p["rest_frame"], "{r}");
    assert_eq!(c["rms_speed"], p["rms_speed"], "{r}");
    assert_eq!(c["frames"], p["frames"], "{r}");
    assert!(!r["warnings"].to_string().contains("still moving"), "{r}");
    // self_exclusion without self_collision does nothing, and says so.
    let mut s = Session::new();
    table_cloth(&mut s, 4, 0.4);
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","frames":2,"self_exclusion":"rest"}));
    assert!(r["warnings"].to_string().contains("self_exclusion does nothing with self_collision off"), "{r}");
}

/// The memory refusal names self_exclusion or untangle when theirs is the
/// larger extra.
#[test]
fn self_exclusion_and_untangle_refusals_say_what_to_drop() {
    use super::cloth_cmd::extra_refusal;
    let mib = 1u64 << 20;
    let (f, h) = extra_refusal(1000, 600 * mib, None, 0, 3 * mib, 2000, "self_exclusion");
    assert_eq!(f, "self_exclusion");
    assert!(h.ends_with("decimate the cloth, or use self_exclusion rings"), "{h}");
    let (f, h) = extra_refusal(1000, 600 * mib, None, 0, 3 * mib, 2000, "untangle");
    assert_eq!(f, "untangle");
    assert!(h.ends_with("decimate the cloth, or leave untangle off"), "{h}");
}

/// `edge_contact` through `cloth_simulate`: a coarse cloth (25 cm quads)
/// dropped on a cube turned 45° so that a sharp edge points up between two
/// rows of its vertices. Six frames after it lands: without it the edge
/// passes between the vertices and they rest on the faces below the edge
/// (0.23 m); with it the cloth is caught on the edge (0.354 m). Later the
/// cloth, balanced on a knife edge, slides off either way, so the test
/// stops early. Off is the default, bit for bit.
#[test]
fn edge_contact_through_the_command() {
    let sim = |extra: Value| {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box","size":0.5}));
        ok(&mut s, json!({"op":"transform","object":"box","target":"object","rotate_deg":[45,0,0]}));
        table_cloth(&mut s, 4, 0.45);
        ok(&mut s, json!({"op":"transform","object":"cloth","target":"object","translate":[0,0,0.125]}));
        let mut cmd = json!({"op":"cloth_simulate","object":"cloth","colliders":["box"],"frames":6,"until_rest":false});
        for (k, v) in extra.as_object().unwrap() {
            cmd[k] = v.clone();
        }
        ok(&mut s, cmd);
        positions(&s, "cloth")
    };
    let top = |p: &[[f32; 3]]| p.iter().map(|q| q[1]).fold(f32::NEG_INFINITY, f32::max);
    let (plain, off, on) = (sim(json!({})), sim(json!({"edge_contact":false})), sim(json!({"edge_contact":true})));
    assert_eq!(plain, off);
    // The edge is at 0.25 x sqrt(2) = 0.354.
    let (t_off, t_on) = (top(&off), top(&on));
    assert!(t_off < 0.28, "without edge contact the cloth falls past the edge: {t_off}");
    assert!(t_on > 0.31 && t_on > t_off + 0.05, "with edge contact the cloth stays on the edge: {t_on} (off {t_off})");
}
