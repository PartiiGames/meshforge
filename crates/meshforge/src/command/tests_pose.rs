//! `pose` through the command API, and `export_glb`'s `pose_clip`.
//! Synthetic data only: the capped cylinder of `testdata/synth/arm.obj`
//! (y 0..2, radius 0.2) as a two-bone leg, hip at y 0 and knee at y 1.
// The tests that weight the leg need the `weights` feature.
#![cfg_attr(not(feature = "weights"), allow(dead_code, unused_imports))]

use super::*;
use crate::io::base64;
use serde_json::Value;

const LEG_OBJ: &str = include_str!("../../../../testdata/synth/arm.obj");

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

fn leg_joints() -> Value {
    json!([
        {"name":"hip","head":[0,0,0]},
        {"name":"knee","parent":"hip","head":[0,1,0],"tail":[0,2,0]}
    ])
}

/// The leg imported and weighted (hip, knee, knee_end).
#[cfg(feature = "weights")]
fn leg() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"import_obj","name":"leg","data":base64::encode(LEG_OBJ.as_bytes())}),
    );
    ok(
        &mut s,
        json!({"op":"auto_weights","objects":["leg"],"skeleton":"rig","joints":leg_joints()}),
    );
    s
}

fn display_positions(s: &Session, name: &str) -> Vec<Point3> {
    s.display_mesh(name).unwrap().positions().to_vec()
}

fn bits(p: &[Point3]) -> Vec<u32> {
    p.iter().flatten().map(|x| x.to_bits()).collect()
}

/// Closed-mesh volume of the display mesh.
fn volume(s: &Session, name: &str) -> f64 {
    super::volume_area(&s.display_mesh(name).unwrap()).0
}

/// `p` rotated by `deg` about X around the knee (y = 1).
fn about_knee(p: Point3, deg: f32) -> Point3 {
    let (sn, c) = deg.to_radians().sin_cos();
    let (y, z) = (p[1] - 1.0, p[2]);
    [p[0], 1.0 + c * y - sn * z, sn * y + c * z]
}

fn dist(a: Point3, b: Point3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[cfg(feature = "weights")]
#[test]
fn knee_bend_60_skins_smoothly() {
    let mut s = leg();
    let bind = display_positions(&s, "leg");
    let v0 = volume(&s, "leg");
    let r = ok(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee":[60,0,0]}}),
    );
    let p = &r["pose"];
    assert_eq!(p["skeleton"], "rig");
    assert_eq!(p["rotations"]["knee"], json!([60.0, 0.0, 0.0]));
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    // The foot swings forward (+Z) and up; the bind box stays as it was.
    assert!(p["bbox"]["max"][2].as_f64().unwrap() > 0.8, "{p}");
    assert!(p["bbox"]["max"][1].as_f64().unwrap() < 1.8, "{p}");
    assert!((p["bind_bbox"]["max"][1].as_f64().unwrap() - 2.0).abs() < 1e-5);
    assert!(p["max_offset"].as_f64().unwrap() > 0.9, "{p}");
    let posed = display_positions(&s, "leg");
    assert!(
        posed.iter().flatten().all(|x| x.is_finite()),
        "NaN in the pose"
    );
    // The mesh itself is still the bind pose.
    assert_eq!(bits(s.object("leg").unwrap().mesh.positions()), bits(&bind));
    let m = s.object("leg").unwrap().mesh.clone();
    for v in m.vertices() {
        let (b, q) = (bind[v.index()], posed[v.index()]);
        if b[1] <= 0.15 {
            // The thigh near the hip (almost) does not move.
            assert!(dist(b, q) < 0.02, "{b:?} moved to {q:?}");
        }
        if b[1] >= 1.7 {
            // The shin end follows the knee rotation.
            let want = about_knee(b, 60.0);
            assert!(dist(want, q) < 0.05, "{b:?}: {q:?}, want {want:?}");
        }
    }
    // Smooth: no edge stretches or shrinks much (LBS on heat weights).
    for e in m.edges() {
        let (a, b) = m.edge_vertices(e);
        let l0 = dist(bind[a.index()], bind[b.index()]);
        let l1 = dist(posed[a.index()], posed[b.index()]);
        assert!(l1 > 0.4 * l0 && l1 < 1.6 * l0, "edge {l0} -> {l1}");
    }
    // Volume within 10% (linear blend skinning loses a little at the knee).
    let v1 = volume(&s, "leg");
    assert!(v0 > 0.2, "bind volume {v0}");
    assert!((v1 / v0 - 1.0).abs() < 0.10, "volume {v0} -> {v1}");
    // Query keeps the bind box and reports the posed one under pose.
    let q = ok(
        &mut s,
        json!({"op":"query","object":"leg","include":["bbox"]}),
    );
    assert_eq!(q["query"]["bbox"], p["bind_bbox"]);
    assert_eq!(q["query"]["pose"]["bbox"], p["bbox"]);
    assert_eq!(p["closed"], true);
    assert!((p["volume"].as_f64().unwrap() - v1).abs() < 1e-6 * v1.abs());
    assert_eq!(
        q["query"]["pose"]["rotations"]["knee"],
        json!([60.0, 0.0, 0.0])
    );
    let qv = ok(
        &mut s,
        json!({"op":"query","object":"leg","include":["volume"]}),
    );
    assert!((qv["query"]["volume"].as_f64().unwrap() - v0).abs() < 1e-6 * v0.abs());
    // Preview buffers show the pose too.
    let pb = s.preview_buffers("leg", false).unwrap();
    let flat: Vec<f32> = posed.iter().flatten().copied().collect();
    assert_eq!(pb.positions, flat);
}

#[cfg(feature = "weights")]
#[test]
fn reset_restores_the_bind_mesh_byte_for_byte() {
    let mut s = leg();
    let bind = s.preview_buffers("leg", false).unwrap();
    let bind_box = ok(
        &mut s,
        json!({"op":"query","object":"leg","include":["bbox"]}),
    );
    ok(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee":[90,10,-20],"hip":[0,0,15]}}),
    );
    assert_ne!(s.preview_buffers("leg", false).unwrap(), bind);
    let r = ok(&mut s, json!({"op":"pose","object":"leg","reset":true}));
    assert_eq!(r["pose"]["rotations"], json!({}));
    assert_eq!(r["pose"]["bbox"], r["pose"]["bind_bbox"]);
    assert!(s.object("leg").unwrap().pose().is_none());
    assert_eq!(s.preview_buffers("leg", false).unwrap(), bind);
    let q = ok(
        &mut s,
        json!({"op":"query","object":"leg","include":["bbox"]}),
    );
    assert_eq!(q["query"]["bbox"], bind_box["query"]["bbox"]);
    assert!(q["query"].get("pose").is_none());
}

#[cfg(feature = "weights")]
#[test]
fn pose_undo_redo_merge_and_radians() {
    let mut s = leg();
    ok(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee":[30,0,0]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"hip":[0,0,10]},"merge":true}),
    );
    assert_eq!(
        r["pose"]["rotations"],
        json!({"hip":[0.0,0.0,10.0],"knee":[30.0,0.0,0.0]})
    );
    // Without merge the rotations replace the pose.
    let r = ok(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee":[std::f32::consts::FRAC_PI_2,0,0]},"degrees":false}),
    );
    let k = r["pose"]["rotations"]["knee"][0].as_f64().unwrap();
    assert!((k - 90.0).abs() < 1e-4, "{r}");
    assert!(r["pose"]["rotations"].get("hip").is_none());
    let u = ok(&mut s, json!({"op":"undo"}));
    assert_eq!(u["changed_objects"], json!(["leg"]));
    assert_eq!(
        s.object("leg").unwrap().pose().unwrap().rotations.len(),
        2,
        "undo brings back the merged pose"
    );
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(s.object("leg").unwrap().pose().unwrap().rotations.len(), 1);
    ok(&mut s, json!({"op":"undo","steps":3}));
    assert!(s.object("leg").unwrap().pose().is_none());
    // A pose survives an edit of the bind mesh and applies to the new one.
    ok(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee":[45,0,0]}}),
    );
    ok(
        &mut s,
        json!({"op":"transform","object":"leg","translate":[0,0,0.001]}),
    );
    assert!(s.object("leg").unwrap().pose().is_some());
    let q = ok(
        &mut s,
        json!({"op":"query","object":"leg","include":["bbox"]}),
    );
    assert!(
        q["query"]["pose"]["bbox"]["max"][2].as_f64().unwrap() > 0.5,
        "{q}"
    );
}

#[cfg(feature = "weights")]
#[test]
fn pose_errors_say_how_to_fix() {
    let mut s = leg();
    let e = err(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"kne":[60,0,0]}}),
    );
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "rotations");
    let h = e["hint"].as_str().unwrap();
    assert!(h.contains("did you mean 'knee'"), "{h}");
    assert!(h.contains("joints are: hip, knee, knee_end"), "{h}");
    // Nothing changed.
    assert!(s.object("leg").unwrap().pose().is_none());
    let e = err(&mut s, json!({"op":"pose","object":"leg"}));
    assert_eq!(e["field"], "rotations");
    assert!(e["hint"].as_str().unwrap().contains("reset"));
    let e = err(
        &mut s,
        json!({"op":"pose","object":"leg","reset":true,"rotations":{"knee":[1,0,0]}}),
    );
    assert_eq!(e["field"], "reset");
    let e = err(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee":[1,0]}}),
    );
    assert_eq!(e["code"], "parse");
    // A joint with no weight below it: a warning, not an error.
    let r = ok(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee_end":[45,0,0]}}),
    );
    let w = r["warnings"][0].as_str().unwrap();
    assert!(
        w.contains("knee_end") && w.contains("rotate their parent"),
        "{w}"
    );
    assert!(r["pose"]["max_offset"].as_f64().unwrap() < 1e-5);
    // pose_clip with nothing posed among the exported objects.
    ok(&mut s, json!({"op":"pose","object":"leg","reset":true}));
    let e = err(&mut s, json!({"op":"export_glb","pose_clip":true}));
    assert_eq!(e["field"], "pose_clip");
}

/// Any angles, huge ones included, give finite positions within reach of
/// the rig (a sweep standing in for fuzzing: pose adds no topology).
#[cfg(feature = "weights")]
#[test]
fn pose_sweep_stays_finite_and_bounded() {
    let mut s = leg();
    let mut seed = 0x9e37_79b9u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed % 3601) as f32 / 10.0 - 180.0
    };
    for k in 0..40 {
        let big = if k % 10 == 9 { 1e6 } else { 1.0 };
        let r = json!({"op":"pose","object":"leg","rotations":{
            "hip":[next() * big, next(), next()],
            "knee":[next(), next() * big, next()],
            "knee_end":[next(), next(), next()]}});
        let out = ok(&mut s, r);
        assert!(out["pose"]["max_offset"].as_f64().unwrap().is_finite());
        for p in display_positions(&s, "leg") {
            assert!(p.iter().all(|x| x.is_finite()), "{p:?}");
            // Every point stays within the leg's length (plus its radius)
            // of the hip.
            assert!(dist(p, [0.0; 3]) < 2.0 + 0.2 + 1e-3, "{p:?}");
        }
    }
}

#[test]
fn pose_needs_a_skin() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"crate"}),
    );
    let e = err(
        &mut s,
        json!({"op":"pose","object":"crate","rotations":{"knee":[60,0,0]}}),
    );
    assert_eq!(e["field"], "object");
    let h = e["hint"].as_str().unwrap();
    assert!(h.contains("auto_weights"), "{h}");
    assert!(e["reason"].as_str().unwrap().contains("not skinned"));
    // A skeleton alone does not bind the object.
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"rig","joints":leg_joints()}),
    );
    let e = err(
        &mut s,
        json!({"op":"pose","object":"crate","rotations":{"knee":[60,0,0]}}),
    );
    assert_eq!(e["field"], "object");
    // Reset on an unposed object is harmless.
    ok(&mut s, json!({"op":"pose","object":"crate","reset":true}));
    let e = err(
        &mut s,
        json!({"op":"pose","object":"nope","rotations":{"knee":[60,0,0]}}),
    );
    assert_eq!(e["code"], "unknown_object");
}

#[cfg(feature = "weights")]
#[test]
fn shared_skeleton_parts_warn_until_posed_together() {
    let mut s = leg();
    ok(
        &mut s,
        json!({"op":"duplicate","object":"leg","name":"sock","scale":[1.1,0.5,1.1]}),
    );
    ok(
        &mut s,
        json!({"op":"transfer_weights","object":"sock","from":"leg"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee":[40,0,0]}}),
    );
    let w = r["warnings"].as_array().unwrap();
    assert!(
        w.iter().any(|w| w.as_str().unwrap().contains("sock")),
        "{r}"
    );
    let r = ok(
        &mut s,
        json!({"op":"pose","object":"sock","rotations":{"knee":[40,0,0]}}),
    );
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
}

/// The GLB's JSON chunk and BIN chunk.
fn glb_parts(glb: &[u8]) -> (Value, Vec<u8>) {
    let u32le = |o: usize| u32::from_le_bytes(glb[o..o + 4].try_into().unwrap()) as usize;
    let jl = u32le(12);
    let doc: Value = serde_json::from_slice(&glb[20..20 + jl]).unwrap();
    (doc, glb[20 + jl + 8..].to_vec())
}

fn floats(doc: &Value, bin: &[u8], acc: &Value) -> Vec<f32> {
    let a = &doc["accessors"][acc.as_u64().unwrap() as usize];
    let bv = &doc["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
    let off = bv["byteOffset"].as_u64().unwrap_or(0) as usize;
    let len = bv["byteLength"].as_u64().unwrap() as usize;
    bin[off..off + len]
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

#[cfg(feature = "weights")]
#[test]
fn pose_clip_exports_and_reimports() {
    let mut s = leg();
    let plain = ok(&mut s, json!({"op":"export_glb"}));
    let (pdoc, _) = glb_parts(&base64::decode(plain["glb_base64"].as_str().unwrap()).unwrap());
    assert!(pdoc.get("animations").is_none());
    ok(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee":[60,0,0]}}),
    );
    // Without pose_clip the export is the same bind mesh and skin.
    let again = ok(&mut s, json!({"op":"export_glb"}));
    assert_eq!(again["glb_base64"], plain["glb_base64"]);
    let r = ok(&mut s, json!({"op":"export_glb","pose_clip":true}));
    let glb = base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    let (doc, bin) = glb_parts(&glb);
    let anims = doc["animations"].as_array().unwrap();
    assert_eq!(anims.len(), 1);
    assert_eq!(anims[0]["name"], "pose");
    let ch = anims[0]["channels"].as_array().unwrap();
    assert_eq!(ch.len(), 1, "{doc}");
    let node = &doc["nodes"][ch[0]["target"]["node"].as_u64().unwrap() as usize];
    assert_eq!(node["name"], "knee");
    assert_eq!(ch[0]["target"]["path"], "rotation");
    assert!(node.get("matrix").is_none());
    assert_eq!(node["translation"], json!([0.0, 1.0, 0.0]));
    let smp = &anims[0]["samplers"][0];
    assert_eq!(floats(&doc, &bin, &smp["input"]), vec![0.0]);
    let q = floats(&doc, &bin, &smp["output"]);
    let (sn, c) = 30f32.to_radians().sin_cos();
    for (a, b) in q.iter().zip([sn, 0.0, 0.0, c]) {
        assert!((a - b).abs() < 1e-6, "{q:?}");
    }
    // The mesh data is the plain export's.
    let pmesh = &pdoc["meshes"][0]["primitives"][0]["attributes"]["POSITION"];
    let (pdoc2, pbin) = glb_parts(&base64::decode(plain["glb_base64"].as_str().unwrap()).unwrap());
    assert_eq!(
        floats(&pdoc2, &pbin, pmesh),
        floats(
            &doc,
            &bin,
            &doc["meshes"][0]["primitives"][0]["attributes"]["POSITION"]
        )
    );
    // Re-import: the same skeleton and skin; posing it the same way gives
    // the same mesh.
    let mut t = Session::new();
    ok(
        &mut t,
        json!({"op":"import_gltf","name":"leg2","data":base64::encode(&glb)}),
    );
    let names: Vec<String> = t.objects().iter().map(|o| o.name.clone()).collect();
    let o = t
        .objects()
        .iter()
        .find(|o| o.skeleton.is_some())
        .unwrap_or_else(|| panic!("{names:?}"));
    let name = o.name.clone();
    let sk = t.skeleton(o.skeleton.as_deref().unwrap()).unwrap();
    let want = s.skeleton("rig").unwrap();
    assert_eq!(sk.len(), want.len());
    for (a, b) in sk.bones.iter().zip(&want.bones) {
        assert_eq!(a.name, b.name);
        for k in 0..16 {
            assert!(
                (a.bind[k] - b.bind[k]).abs() < 1e-6,
                "{}: {:?} vs {:?}",
                a.name,
                a.bind,
                b.bind
            );
        }
    }
    ok(
        &mut t,
        json!({"op":"pose","object":name,"rotations":{"knee":[60,0,0]}}),
    );
    let b1 = ok(
        &mut s,
        json!({"op":"query","object":"leg","include":["bbox"]}),
    );
    let b2 = ok(
        &mut t,
        json!({"op":"query","object":name,"include":["bbox"]}),
    );
    for k in ["min", "max"] {
        for c in 0..3 {
            let (x, y) = (
                b1["query"]["bbox"][k][c].as_f64().unwrap(),
                b2["query"]["bbox"][k][c].as_f64().unwrap(),
            );
            assert!((x - y).abs() < 1e-3, "{k}[{c}]: {x} vs {y}");
        }
    }
}

/// The batch `web/test/wasm-session.test.mjs` runs (`POSE_HASH_BATCH`): its
/// posed positions (`preview_buffers`, smooth: one entry per vertex slot)
/// must hash the same natively and in wasm (libm trigonometry, no FMA).
/// `tests/determinism.rs` and `bench-weights --det-hash` pin it too.
pub(crate) fn pose_hash_batch() -> Value {
    json!([
        {"op":"import_obj","name":"leg","data":base64::encode(LEG_OBJ.as_bytes())},
        {"op":"auto_weights","objects":["leg"],"skeleton":"rig","joints":leg_joints()},
        {"op":"pose","object":"leg","rotations":{"knee":[60,0,0],"hip":[-15,10,5]}}
    ])
}

/// FNV-1a 64 of the posed positions' f32 bits, little endian.
pub(crate) fn pose_hash(s: &Session) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in s.preview_buffers("leg", false).unwrap().positions {
        for b in x.to_bits().to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}

/// Pinned in `web/test/wasm-session.test.mjs` (wasm) and
/// `tests/determinism.rs` too.
#[cfg(feature = "weights")]
const POSE_POS_FNV: &str = "15e3a6c22cdb4eb6";

#[cfg(feature = "weights")]
#[test]
fn pose_positions_hash_is_pinned() {
    let hash = || {
        let mut s = Session::new();
        let out: Value =
            serde_json::from_str(&s.apply_json(&pose_hash_batch().to_string())).unwrap();
        assert_eq!(out["ok"], true, "{out}");
        pose_hash(&s)
    };
    let h = hash();
    assert_eq!(h, hash());
    eprintln!("POSE_POS_FNV {h:016x}");
    assert_eq!(format!("{h:016x}"), POSE_POS_FNV, "posed positions changed");
}

#[cfg(feature = "weights")]
#[test]
fn pose_by_skeleton_poses_every_bound_object_in_one_step() {
    let mut s = leg();
    ok(
        &mut s,
        json!({"op":"duplicate","object":"leg","name":"sock","scale":[1.1,0.5,1.1]}),
    );
    ok(
        &mut s,
        json!({"op":"transfer_weights","object":"sock","from":"leg"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"pose","skeleton":"rig","rotations":{"knee":[40,0,0]}}),
    );
    assert_eq!(r["pose"]["objects"], json!(["leg", "sock"]), "{r}");
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    for n in ["leg", "sock"] {
        assert!(s.object(n).unwrap().pose().is_some(), "{n}");
    }
    let u = ok(&mut s, json!({"op":"undo"}));
    assert_eq!(u["reverted"].as_array().unwrap().len(), 1, "{u}");
    assert!(s.objects().iter().all(|o| o.pose().is_none()));
    let e = err(
        &mut s,
        json!({"op":"pose","skeleton":"nope","rotations":{"knee":[1,0,0]}}),
    );
    assert_eq!(e["field"], "skeleton");
    let e = err(
        &mut s,
        json!({"op":"pose","object":"leg","skeleton":"rig","rotations":{"knee":[1,0,0]}}),
    );
    assert_eq!(e["field"], "skeleton");
    let e = err(&mut s, json!({"op":"pose","rotations":{"knee":[1,0,0]}}));
    assert_eq!(e["field"], "object");
}

#[cfg(feature = "weights")]
#[test]
fn reweighting_to_another_skeleton_clears_the_pose_undoably() {
    let mut s = leg();
    ok(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee":[50,0,0]}}),
    );
    // Same skeleton: the pose stays.
    ok(
        &mut s,
        json!({"op":"auto_weights","objects":["leg"],"skeleton":"rig"}),
    );
    assert!(s.object("leg").unwrap().pose().is_some());
    let r = ok(
        &mut s,
        json!({"op":"auto_weights","objects":["leg"],"skeleton":"rig2","joints":leg_joints()}),
    );
    let w = r["warnings"].as_array().unwrap();
    assert!(
        w.iter()
            .any(|w| w.as_str().unwrap().contains("bind pose now")),
        "{r}"
    );
    assert!(s.object("leg").unwrap().pose().is_none());
    ok(&mut s, json!({"op":"undo"}));
    let o = s.object("leg").unwrap();
    assert_eq!(o.skeleton.as_deref(), Some("rig"));
    assert!(o.pose().is_some());
}

#[cfg(feature = "weights")]
#[test]
fn join_keeps_a_shared_pose_and_warns_otherwise() {
    let mut s = leg();
    ok(
        &mut s,
        json!({"op":"duplicate","object":"leg","name":"leg2","translate":[1,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"pose","skeleton":"rig","rotations":{"knee":[30,0,0]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"join","objects":["leg","leg2"],"name":"legs","keep_sources":true}),
    );
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    assert!(s.object("legs").unwrap().pose().is_some());
    ok(
        &mut s,
        json!({"op":"pose","object":"leg2","rotations":{"knee":[10,0,0]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"join","objects":["leg","leg2"],"name":"legs_b"}),
    );
    assert!(
        r["warnings"][0].as_str().unwrap().contains("bind pose"),
        "{r}"
    );
    assert!(s.object("legs_b").unwrap().pose().is_none());
}

#[cfg(feature = "weights")]
#[test]
fn export_stl_posed_and_brief_summary_flag() {
    let mut s = leg();
    let bind = ok(&mut s, json!({"op":"export_stl"}));
    ok(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee":[60,0,0]}}),
    );
    let still = ok(&mut s, json!({"op":"export_stl"}));
    assert_eq!(still["stl_base64"], bind["stl_base64"]);
    let posed = ok(&mut s, json!({"op":"export_stl","posed":true}));
    assert_ne!(posed["stl_base64"], bind["stl_base64"]);
    assert!(posed["stats"]["bbox"]["max"][2].as_f64().unwrap() > 0.8);
    let e = err(
        &mut s,
        json!({"op":"export_stl","posed":true,"apply_modifiers":false}),
    );
    assert_eq!(e["field"], "posed");
    // Brief summaries keep the bind box and flag the pose.
    let r = run(
        &mut s,
        json!({"op":"pose","object":"leg","rotations":{"knee":[30,0,0]},"reply":"brief"}),
    );
    let o = &r["objects"][0];
    assert_eq!(o["posed"], true, "{r}");
    assert!(
        (o["bbox"][1][1].as_f64().unwrap() - 2.0).abs() < 1e-3,
        "{r}"
    );
}
