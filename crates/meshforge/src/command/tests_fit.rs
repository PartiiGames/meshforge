//! `shrinkwrap`, `snap_to_surface` and `check_poke_through` through the
//! command API, on synthetic shapes and the CC0 stock mannequin.

use super::*;
use crate::io::base64;
use serde_json::Value;

#[cfg(feature = "boolean")]
const MANNEQUIN_JSON: &str = include_str!("../../../../testdata/synth/mannequin.json");
const MANNEQUIN_OBJ: &str = include_str!("../../../../testdata/synth/mannequin.obj");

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

fn positions(s: &Session, name: &str) -> Vec<(u32, [f32; 3])> {
    let o = s.objects.iter().find(|o| o.name == name).unwrap();
    o.mesh
        .vertices()
        .map(|v| (v.raw(), o.mesh.position(v)))
        .collect()
}

fn radial(p: [f32; 3]) -> f32 {
    (p[0] * p[0] + p[2] * p[2]).sqrt()
}

fn len(p: [f32; 3]) -> f32 {
    (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt()
}

/// An open tube (radius 1.3) wrapped onto a cylinder (radius 1, 64
/// segments) with an offset: every vertex ends at radius 1 + offset (up to
/// the cylinder's faceting, 1 - cos(pi/64) = 0.0012), at its own height.
#[test]
fn tube_onto_cylinder_matches_the_analytic_distance() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"rod","radius":1,"height":3,"segments":64}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"tube","radius":1.3,"height":1.5,"segments":24,"capped":false,"center":[0,0.2,0]}),
    );
    ok(
        &mut s,
        json!({"op":"loop_cut","object":"tube","select":{"edges":"vertical"},"cuts":5}),
    );
    // Turn it so its vertices fall between the cylinder's.
    ok(
        &mut s,
        json!({"op":"transform","object":"tube","target":"object","rotate_deg":[0,4,0]}),
    );
    let before = positions(&s, "tube");
    let r = ok(
        &mut s,
        json!({"op":"shrinkwrap","object":"tube","target":"rod","offset":0.05}),
    );
    let fit = &r["fit"];
    assert_eq!(fit["target"], "rod");
    assert_eq!(fit["moved"], before.len());
    assert_eq!(fit["flipped"], 0);
    assert!(fit.get("missed").is_none(), "{fit}");
    let md = fit["max_displacement"].as_f64().unwrap();
    assert!((md - 0.25).abs() < 0.003, "{md}");
    let after = positions(&s, "tube");
    assert_eq!(after.len(), before.len());
    for ((i, p), (j, q)) in before.iter().zip(&after) {
        assert_eq!(i, j);
        assert!(
            (radial(*q) - 1.05).abs() < 0.0015,
            "{q:?}: r {}",
            radial(*q)
        );
        assert!((p[1] - q[1]).abs() < 1e-5, "height moved: {p:?} -> {q:?}");
    }
    assert_eq!(r["counts"]["faces"], 24 * 6);
    // Undo puts every vertex back.
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(positions(&s, "tube"), before);
    // Nothing moves inward past the surface with a negative offset either.
    let r = ok(
        &mut s,
        json!({"op":"shrinkwrap","object":"tube","target":"rod","offset":-0.02,"smooth":3}),
    );
    assert_eq!(r["fit"]["flipped"], 0);
    for (_, q) in positions(&s, "tube") {
        assert!((radial(q) - 0.98).abs() < 0.0015, "{q:?}");
    }
}

/// A sphere cap onto a sphere, nearest and project; and wrapping only the
/// faces `select` picks.
#[test]
fn sphere_cap_onto_sphere() {
    for mode in ["nearest", "project"] {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":1,"segments":64,"rings":32}),
        );
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"uv_sphere","name":"cap","radius":1.4,"segments":24,"rings":12}),
        );
        ok(
            &mut s,
            json!({"op":"select","object":"cap","select":{"faces_facing":[0,-1,0],"within_deg":120}}),
        );
        ok(&mut s, json!({"op":"delete_faces","object":"cap"}));
        let r = ok(
            &mut s,
            json!({"op":"shrinkwrap","object":"cap","target":"ball","offset":0.02,"mode":mode}),
        );
        assert_eq!(r["fit"]["flipped"], 0, "{mode}: {r}");
        assert!(r["fit"].get("missed").is_none(), "{mode}: {r}");
        assert!(r["counts"]["vertices"].as_u64().unwrap() > 20);
        for (_, q) in positions(&s, "cap") {
            // Faceting of a 64 x 32 sphere: 1 - cos(pi/32) ~ 0.005.
            assert!((len(q) - 1.02).abs() < 0.006, "{mode}: {q:?} at {}", len(q));
        }
    }
    // Wrap only the top of a whole sphere: the rest stays.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":1,"segments":64,"rings":32}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"shell","radius":1.4,"segments":24,"rings":12}),
    );
    let before = positions(&s, "shell");
    let r = ok(
        &mut s,
        json!({"op":"shrinkwrap","object":"shell","target":"ball","select":{"faces_facing":[0,1,0],"within_deg":45}}),
    );
    let moved = r["fit"]["moved"].as_u64().unwrap() as usize;
    assert!(moved > 0 && moved < before.len(), "{r}");
    let after = positions(&s, "shell");
    let (mut on, mut stayed) = (0, 0);
    for ((_, p), (_, q)) in before.iter().zip(&after) {
        if p == q {
            stayed += 1;
            assert!((len(*q) - 1.4).abs() < 1e-4);
        } else {
            on += 1;
            assert!((len(*q) - 1.0).abs() < 0.006, "{q:?}");
            assert!(q[1] > 0.0);
        }
    }
    assert_eq!(on, moved);
    assert_eq!(on + stayed, before.len());
}

/// A small cube snapped onto a sphere: its bottom centre lands on the
/// surface and, with align_normal, its +Y points along the normal.
#[test]
fn snap_cube_onto_sphere() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"head","radius":1,"segments":64,"rings":32}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"stud","size":0.1,"center":[2,1.5,0.5]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"snap_to_surface","object":"stud","target":"head","align_normal":true}),
    );
    let snap = &r["snap"];
    let n: Vec<f32> = snap["normal"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap() as f32)
        .collect();
    let pt: Vec<f32> = snap["point"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap() as f32)
        .collect();
    assert!((len([pt[0], pt[1], pt[2]]) - 1.0).abs() < 0.006, "{snap}");
    // The normal is the sphere's there (radial, up to faceting), and the
    // point lies towards the old bottom centre (the closest point of a
    // facet is off the radial line by up to ~0.07 here).
    let pl = len([pt[0], pt[1], pt[2]]);
    let a = [2.0f32, 1.45, 0.5];
    let al = len(a);
    for k in 0..3 {
        assert!((n[k] - pt[k] / pl).abs() < 0.02, "{snap}");
        assert!((n[k] - a[k] / al).abs() < 0.1, "{snap}");
    }
    assert!(snap["rotation_deg"].as_f64().unwrap() > 10.0);
    // The cube's centre sits half its size out along the normal, so its
    // bottom face touches the sphere and its up axis is the normal.
    let p = positions(&s, "stud");
    let c = p.iter().fold([0.0f32; 3], |c, (_, q)| {
        [c[0] + q[0] / 8.0, c[1] + q[1] / 8.0, c[2] + q[2] / 8.0]
    });
    for k in 0..3 {
        assert!((c[k] - (pt[k] + 0.05 * n[k])).abs() < 1e-4, "{c:?}");
    }
    // Edges stay 0.1 long (a rigid move).
    for (_, q) in &p {
        let d = len([q[0] - c[0], q[1] - c[1], q[2] - c[2]]);
        assert!((d - 0.05 * 3f32.sqrt()).abs() < 1e-4);
    }
    // An explicit anchor point, no turn, with an offset: a translation.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"bead","size":0.1,"center":[0,3,0]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"snap_to_surface","object":"bead","target":"head","anchor":[0,2.95,0],"offset":0.01}),
    );
    assert_eq!(r["snap"]["rotation_deg"], 0.0);
    let t = r["snap"]["translate"][1].as_f64().unwrap();
    assert!((t - (1.01 - 2.95)).abs() < 1e-4, "{r}");
    // anchor center, sunk halfway in: an eye.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"eye","radius":0.1,"center":[0,0,0]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"snap_to_surface","object":"eye","target":"head","anchor":"center","offset":-0.05}),
    );
    assert!(r["warnings"].as_array().is_none(), "{r}");
    // axis without align_normal warns.
    let r = ok(
        &mut s,
        json!({"op":"snap_to_surface","object":"bead","target":"head","axis":"z"}),
    );
    assert_eq!(r["warnings"].as_array().unwrap().len(), 1);
}

/// A known overlapping pair and a known clean pair.
#[test]
fn poke_through_overlapping_and_clean() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"body","radius":1,"segments":48,"rings":24}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"coat","radius":1.1,"segments":32,"rings":16}),
    );
    let r = ok(
        &mut s,
        json!({"op":"check_poke_through","object":"coat","against":"body"}),
    );
    let p = &r["poke_through"];
    assert_eq!(p["clean"], true, "{p}");
    assert_eq!(p["inside"], 0);
    assert_eq!(p["crossings"], 0);
    assert!(p.get("samples").is_none());
    assert_eq!(p["vertices"], 32 * 15 + 2);
    // Read-only: no undo step.
    assert_eq!(r["history"]["undo"], 2);
    // A clearance larger than the gap flags every vertex.
    let r = ok(
        &mut s,
        json!({"op":"check_poke_through","object":"coat","against":"body","clearance":0.2,"limit":3}),
    );
    let p = &r["poke_through"];
    assert_eq!(p["inside"], 32 * 15 + 2, "{p}");
    assert_eq!(p["crossings"], 0);
    assert_eq!(p["samples"].as_array().unwrap().len(), 3);
    // Shifted sideways: the body pokes out on +x.
    ok(
        &mut s,
        json!({"op":"transform","object":"coat","target":"object","translate":[0.3,0,0]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"check_poke_through","object":"coat","against":"body"}),
    );
    let p = &r["poke_through"];
    assert_eq!(p["clean"], false, "{p}");
    assert!(p["inside"].as_u64().unwrap() > 10, "{p}");
    assert!(p["crossings"].as_u64().unwrap() > 10, "{p}");
    let samples = p["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 5);
    let mut last = f64::INFINITY;
    for smp in samples {
        let d = smp["depth"].as_f64().unwrap();
        assert!(d > 0.0 && d <= last, "{p}");
        last = d;
        // Inside the body: on the -x side of the coat.
        let pos = &smp["position"];
        assert!(pos[0].as_f64().unwrap() < 0.0, "{smp}");
    }
    let dmax = p["max_depth"].as_f64().unwrap();
    // The deepest coat vertex is about 1 - (1.1 - 0.3) = 0.2 inside.
    assert!((dmax - 0.2).abs() < 0.02, "{dmax}");
    let pts = p["crossing_points"].as_array().unwrap();
    assert_eq!(pts.len(), 5);
    for q in pts {
        let q: Vec<f32> = q
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_f64().unwrap() as f32)
            .collect();
        // On both surfaces (up to faceting).
        assert!((len([q[0], q[1], q[2]]) - 1.0).abs() < 0.01, "{q:?}");
        assert!((len([q[0] - 0.3, q[1], q[2]]) - 1.1).abs() < 0.02, "{q:?}");
    }
    // Brief replies keep the payload.
    let out: Value = serde_json::from_str(&s.apply_json(
        &json!({"op":"check_poke_through","object":"coat","against":"body","limit":1,"reply":"brief"})
            .to_string(),
    ))
    .unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let line = out.get("result").or_else(|| out["results"].get(0)).unwrap();
    assert_eq!(line["poke_through"]["clean"], false, "{out}");
}

/// A shrinkwrapped garment is clean at its own offset.
#[test]
fn shrinkwrap_then_check_is_clean() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"rod","radius":1,"height":3,"segments":64}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"sleeve","radius":0.6,"height":1,"segments":32,"capped":false}),
    );
    ok(
        &mut s,
        json!({"op":"loop_cut","object":"sleeve","select":{"edges":"vertical"},"cuts":3}),
    );
    // Before: the sleeve is inside the rod.
    let r = ok(
        &mut s,
        json!({"op":"check_poke_through","object":"sleeve","against":"rod"}),
    );
    assert_eq!(r["poke_through"]["inside"], 32 * 5);
    ok(
        &mut s,
        json!({"op":"shrinkwrap","object":"sleeve","target":"rod","offset":0.02}),
    );
    let r = ok(
        &mut s,
        json!({"op":"check_poke_through","object":"sleeve","against":"rod","clearance":0.015}),
    );
    assert_eq!(r["poke_through"]["clean"], true, "{r}");
}

#[test]
fn fit_errors_say_how_to_fix() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a"}),
    );
    let e = err(&mut s, json!({"op":"shrinkwrap","object":"a","target":"a"}));
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "target");
    assert!(e["hint"].as_str().unwrap().contains("onto"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"shrinkwrap","object":"a","target":"body"}),
    );
    assert_eq!(e["code"], "unknown_object");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"b"}),
    );
    let e = err(
        &mut s,
        json!({"op":"shrinkwrap","object":"a","target":"b","smooth":101}),
    );
    assert_eq!(e["field"], "smooth");
    let e = err(
        &mut s,
        json!({"op":"shrinkwrap","object":"a","target":"b","mode":"closest"}),
    );
    assert_eq!(e["code"], "parse");
    let e = err(
        &mut s,
        json!({"op":"check_poke_through","object":"a","against":"b","limit":0}),
    );
    assert_eq!(e["field"], "limit");
    let e = err(
        &mut s,
        json!({"op":"check_poke_through","object":"a","against":"b","clearance":-1}),
    );
    assert_eq!(e["field"], "clearance");
    let e = err(
        &mut s,
        json!({"op":"snap_to_surface","object":"a","target":"b","anchor":"bottom"}),
    );
    assert_eq!(e["code"], "parse");
    let e = err(
        &mut s,
        json!({"op":"snap_to_surface","object":"a","target":"a"}),
    );
    assert_eq!(e["field"], "target");
    // A failed command changes nothing.
    assert_eq!(s.history().undo, 2);
    // An empty select warns.
    let r = ok(
        &mut s,
        json!({"op":"shrinkwrap","object":"a","target":"b","select":{"in_box":{"min":[5,5,5],"max":[6,6,6]}}}),
    );
    assert_eq!(r["warnings"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["fit"]["moved"], 0);
}

/// The batch in `web/test/wasm-session.test.mjs` (`FIT_HASH_BATCH`): vertex
/// positions after shrinkwrap and snap hash the same natively and in wasm.
/// Built from pipes (libm trigonometry) and a cube, not the std-trig
/// primitives.
#[test]
fn fit_positions_hash_is_pinned() {
    let mut s = Session::new();
    let batch = json!([
        {"op":"pipe","name":"rod","path":[[0,-1,0],[0,1,0]],"radius":0.5,"segments":48},
        {"op":"pipe","name":"wrap","path":[[0,-0.6,0],[0,-0.3,0],[0,0,0],[0,0.3,0],[0,0.6,0]],"radius":0.8,"segments":20,"caps":false},
        {"op":"shrinkwrap","object":"wrap","target":"rod","offset":0.02,"smooth":2},
        {"op":"create_primitive","kind":"cube","name":"stud","size":0.1,"center":[0.9,0.3,0.4]},
        {"op":"snap_to_surface","object":"stud","target":"rod","align_normal":true}
    ]);
    let out: Value = serde_json::from_str(&s.apply_json(&batch.to_string())).unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["wrap", "stud"] {
        for (_, p) in positions(&s, name) {
            for x in p {
                for b in x.to_bits().to_le_bytes() {
                    h ^= b as u64;
                    h = h.wrapping_mul(0x100_0000_01b3);
                }
            }
        }
    }
    if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
        println!("FIT_POS_FNV {h:x}");
    }
    assert_eq!(format!("{h:x}"), FIT_POS_FNV);
}

const FIT_POS_FNV: &str = "4e9523856822b92a";

/// The committed mannequin is the one the batch builds: closed, valid,
/// under 10k triangles.
#[cfg(feature = "boolean")]
#[test]
fn mannequin_is_closed_and_regenerates() {
    let mut s = Session::new();
    let out: Value = serde_json::from_str(&s.apply_json(MANNEQUIN_JSON)).unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let q = out["results"].as_array().unwrap().last().unwrap()["query"].clone();
    assert_eq!(q["closed"], true, "{q}");
    let tris = q["counts"]["triangles"].as_u64().unwrap();
    assert!(tris < 10_000, "{q}");
    assert_eq!(s.objects.len(), 1);
    let built = s.objects[0].mesh.num_vertices();
    let mut s2 = Session::new();
    let r = ok(
        &mut s2,
        json!({"op":"import_obj","name":"body","data":base64::encode(MANNEQUIN_OBJ.as_bytes())}),
    );
    assert_eq!(
        r["counts"]["vertices"], built,
        "testdata/synth/mannequin.obj is stale: run scripts/gen-mannequin.sh"
    );
    let q = ok(
        &mut s2,
        json!({"op":"query","object":"body","include":["counts","closed","valid","bbox"]}),
    );
    assert_eq!(q["query"]["closed"], true, "{q}");
    let h = q["query"]["bbox"]["size"][1].as_f64().unwrap();
    assert!((1.6..1.9).contains(&h), "{q}");
}

/// The agent flow from the docs: a shirt from a tube, shrinkwrapped onto
/// the mannequin, then checked.
#[test]
fn shirt_from_a_tube_on_the_mannequin() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"import_obj","name":"body","data":base64::encode(MANNEQUIN_OBJ.as_bytes())}),
    );
    let flow = json!([
        {"op":"create_primitive","kind":"cylinder","name":"shirt","radius":0.17,"height":0.3,"segments":32,"capped":false,"center":[0,1.1,0]},
        {"op":"transform","object":"shirt","target":"object","scale":[1,1,0.65]},
        {"op":"loop_cut","object":"shirt","select":{"edges":"vertical"},"cuts":8},
        {"op":"shrinkwrap","object":"shirt","target":"body","offset":0.01,"smooth":2},
        {"op":"check_poke_through","object":"shirt","against":"body","clearance":0.005}
    ]);
    let out: Value = serde_json::from_str(&s.apply_json(&flow.to_string())).unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let res = out["results"].as_array().unwrap();
    let fit = &res[3]["fit"];
    assert_eq!(fit["flipped"], 0, "{fit}");
    assert_eq!(fit["moved"], 32 * 10, "{fit}");
    let p = &res[4]["poke_through"];
    assert_eq!(p["clean"], true, "{p}");
}
