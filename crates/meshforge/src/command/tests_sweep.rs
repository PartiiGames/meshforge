//! `sweep` / `pipe` through the command API: props only (railing, handle,
//! horn, hoop).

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

fn closed_and_valid(s: &mut Session, name: &str) {
    let q = ok(
        s,
        json!({"op":"query","object":name,"include":["counts","validate"]}),
    );
    assert_eq!(q["query"]["counts"]["boundary_loops"], 0, "{q}");
    assert!(
        q["query"]["validate"]["errors"]
            .as_array()
            .is_none_or(|a| a.is_empty()),
        "{q}"
    );
}

#[test]
fn sweep_railing_reports_groups_and_is_closed() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"sweep","name":"rail","profile":[[-0.03,-0.02],[0.03,-0.02],[0.03,0.02],[-0.03,0.02]],
               "path":[[0,1,0],[1,1,0],[1,1,1]],"smooth":8}),
    );
    assert_eq!(r["created_objects"][0], "rail");
    assert_eq!(r["counts"]["faces"], 16 * 4 + 2);
    assert_eq!(r["face_groups"]["side"], json!([0, 64]));
    assert_eq!(r["face_groups"]["cap_start"], json!([64, 1]));
    assert_eq!(r["face_groups"]["cap_end"], json!([65, 1]));
    closed_and_valid(&mut s, "rail");
    // The end cap can be extruded straight away by id.
    ok(
        &mut s,
        json!({"op":"extrude","object":"rail","faces":[65],"distance":0.1}),
    );
    // Undo removes the object.
    ok(&mut s, json!({"op":"undo","steps":2}));
    assert!(err(&mut s, json!({"op":"query","object":"rail"}))["code"] == "unknown_object");
}

#[test]
fn pipe_tube_alias_hollow_and_closed() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"tube","name":"hoop","path":[[1,0,0],[0,0,1],[-1,0,0],[0,0,-1]],
               "closed":true,"smooth":8,"radius":0.05,"inner_radius":0.04,"segments":12}),
    );
    assert_eq!(r["op"], "pipe");
    assert_eq!(r["counts"]["faces"], 32 * 12 * 2);
    assert!(r["face_groups"].get("cap_start").is_none());
    closed_and_valid(&mut s, "hoop");
    let r = ok(
        &mut s,
        json!({"op":"pipe","path":[[0.5,0.2,0],[0.75,0.2,0],[0.75,0.8,0],[0.5,0.8,0]],"radius":0.04,"segments":12,"smooth":6,"inner_radius":0.03}),
    );
    assert_eq!(r["created_objects"][0], "pipe");
    assert_eq!(r["face_groups"]["cap_end"], json!([18 * 12 * 2 + 12, 12]));
    assert_eq!(r["face_groups"]["side"], json!([0, 18 * 12]));
    assert_eq!(r["face_groups"]["inner"], json!([18 * 12, 18 * 12]));
    closed_and_valid(&mut s, "pipe");
}

#[test]
fn horn_with_taper_and_twist() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"sweep","name":"horn","profile":[[0.1,0],[0,0.1],[-0.1,0],[0,-0.1]],
               "path":[[0,0,0],[0,0.3,0.1],[0.1,0.5,0.4]],"smooth":8,"scale":[1,0.05],"twist_deg":90}),
    );
    assert!(r.get("warnings").is_none(), "{r}");
    closed_and_valid(&mut s, "horn");
}

#[test]
fn errors_say_how_to_fix() {
    let mut s = Session::new();
    let e = err(
        &mut s,
        json!({"op":"sweep","profile":[[0,0],[1,0]],"path":[[0,0,0],[1,0,0]]}),
    );
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "profile");
    assert!(e["hint"].as_str().unwrap().contains("square"));
    let e = err(
        &mut s,
        json!({"op":"pipe","path":[[0,0,0],[0,0,0]],"radius":0.1}),
    );
    assert_eq!(e["field"], "path");
    let e = err(
        &mut s,
        json!({"op":"pipe","path":[[0,0,0],[1,0,0],[0,0,0.001]],"radius":0.1}),
    );
    assert_eq!(e["field"], "path");
    assert!(e["reason"].as_str().unwrap().contains("point 1"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"pipe","path":[[0,0,0],[1,0,0]],"radius":0.1,"inner_radius":0.2}),
    );
    assert_eq!(e["field"], "inner_radius");
    let e = err(
        &mut s,
        json!({"op":"pipe","path":[[0,0,0],[1,0,0]],"radius":-1}),
    );
    assert_eq!(e["field"], "radius");
    let e = err(
        &mut s,
        json!({"op":"sweep","profile":[[0,0],[1,0],[0,1]],"path":[[0,0,0],[1,0,0],[1,1,0]],"closed":true,"scale":[1,2]}),
    );
    assert_eq!(e["field"], "scale");
    // Nothing was created by the failures.
    assert!(s.objects.is_empty());
}

#[test]
fn tight_turn_warns_with_the_point() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"pipe","name":"kink","path":[[0,0,0],[0.2,0,0],[0.2,0,0.2],[0,0,0.2]],"radius":0.5}),
    );
    let w = r["warnings"][0].as_str().unwrap();
    assert!(w.contains("tight turn") && w.contains("path point"), "{w}");
    closed_and_valid(&mut s, "kink");
    let r = ok(
        &mut s,
        json!({"op":"pipe","path":[[0,0,0],[0.2,0,0],[0.2,0,0.2]],"radius":0.5,"tight_turns":"warn"}),
    );
    assert!(r["warnings"][0].as_str().unwrap().contains("folds"));
}

#[test]
fn budget_is_checked_before_building() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    let path: Vec<[f32; 3]> = (0..200).map(|i| [i as f32 * 0.1, 0.0, 0.0]).collect();
    let e = err(
        &mut s,
        json!({"op":"pipe","path":path,"radius":0.05,"segments":16,"smooth":4}),
    );
    assert_eq!(e["code"], "budget_exceeded");
    assert_eq!(e["field"], "segments");
    let e = err(
        &mut s,
        json!({"op":"sweep","profile":[[0,0],[1,0],[0,1]],"path":path,"smooth":64}),
    );
    assert_eq!(e["code"], "budget_exceeded");
    // The prediction is exact for these inputs.
    let p = s
        .predict_faces(&serde_json::from_value(json!({"op":"pipe","path":[[0,0,0],[0,1,0],[1,1,0]],"radius":0.1,"segments":8,"smooth":3})).unwrap())
        .unwrap();
    let r = ok(
        &mut s,
        json!({"op":"pipe","path":[[0,0,0],[0,1,0],[1,1,0]],"radius":0.1,"segments":8,"smooth":3}),
    );
    assert_eq!(r["counts"]["faces"].as_u64().unwrap(), p);
}

#[test]
fn export_carries_uvs() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"pipe","name":"bar","path":[[0,0,0],[0,1,0]],"radius":0.05}),
    );
    let o = &s.objects[0];
    assert!(o
        .mesh
        .attr(crate::attr::AttrDomain::Corner, crate::attr::UV0)
        .is_some());
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert!(r["glb_bytes"].as_u64().unwrap() > 0);
}

/// The batch in `web/test/wasm-session.test.mjs` (`SWEEP_HASH_BATCH`): the
/// vertex positions it builds must hash the same natively (on every CPU) and
/// in wasm (libm trigonometry). Positions, not the GLB: the GLB's JSON key
/// order follows serde_json's `preserve_order` (on in workspace builds) and
/// its normals go through the platform libm.
#[test]
fn sweep_positions_hash_is_pinned() {
    let mut s = Session::new();
    let batch = json!([
        {"op":"sweep","name":"rail","profile":[[-0.03,-0.02],[0.03,-0.02],[0.03,0.02],[-0.03,0.02]],"path":[[0,1,0],[1,1,0],[1,1,1]],"smooth":8,"twist_deg":45},
        {"op":"tube","name":"hoop","path":[[1,0,0],[0,0.3,1],[-1,0,0],[0,-0.2,-1]],"closed":true,"smooth":8,"radius":0.05,"inner_radius":0.04,"segments":12},
        {"op":"pipe","name":"kink","path":[[0,0,0],[0.2,0,0],[0.2,0,0.2],[0,0,0.2]],"radius":0.5}
    ]);
    let out: Value = serde_json::from_str(&s.apply_json(&batch.to_string())).unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for o in &s.objects {
        for v in o.mesh.vertices() {
            for x in o.mesh.position(v) {
                for b in x.to_bits().to_le_bytes() {
                    h ^= b as u64;
                    h = h.wrapping_mul(0x100_0000_01b3);
                }
            }
        }
    }
    if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
        println!("SWEEP_POS_FNV {h:x}");
    }
    assert_eq!(format!("{h:x}"), SWEEP_POS_FNV);
}

const SWEEP_POS_FNV: &str = "ef7dc0109257d3c0";

#[test]
fn sweep_and_pipe_faces_are_tagged() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"pipe","name":"p","path":[[0,0,0],[0,1,0],[1,2,0]],"radius":0.1,"inner_radius":0.05,"segments":8,"smooth":2}),
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"p","include":["tags"]}),
    );
    let t = &q["query"]["tags"];
    assert_eq!(t["side"], 4 * 8, "{t}");
    assert_eq!(t["inner"], 4 * 8, "{t}");
    assert_eq!(t["cap"], 16, "{t}");
    assert_eq!(t["cap_start"], 8, "{t}");
    assert_eq!(t["cap_end"], 8, "{t}");
    let r = ok(
        &mut s,
        json!({"op":"select","object":"p","select":{"tag":"cap_end"}}),
    );
    assert_eq!(r["selection"]["ids"][0], 4 * 8 * 2 + 8);
    // The end cap extrudes straight from the tag.
    ok(&mut s, json!({"op":"extrude","object":"p","distance":0.05}));
    ok(
        &mut s,
        json!({"op":"sweep","name":"r","profile":[[0,0],[0.1,0],[0,0.1]],"path":[[0,0,0],[1,0,0],[1,0,1],[0,0,1]],"closed":true}),
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"r","include":["tags"]}),
    );
    assert_eq!(q["query"]["tags"]["side"], 12);
    assert!(q["query"]["tags"].get("cap").is_none());
}
