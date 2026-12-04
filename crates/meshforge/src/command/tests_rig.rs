//! Rigging through the command API: `create_skeleton`, `auto_weights`,
//! `transfer_weights`. Synthetic data only (a capped cylinder standing in
//! for a two-joint arm, and a slightly larger copy as its sleeve).
// The weights tests (and their helpers) need the `weights` feature.
#![cfg_attr(not(feature = "weights"), allow(dead_code))]

use super::*;
use crate::io::base64;
use serde_json::Value;

/// The synthetic arm (y 0..2, radius 0.2), shared with the wasm test.
const ARM_OBJ: &str = include_str!("../../../../testdata/synth/arm.obj");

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

fn joints() -> Value {
    json!([
        {"name":"upper","head":[0,0,0]},
        {"name":"lower","parent":"upper","head":[0,1,0],"tail":[0,2,0]}
    ])
}

fn arm_session() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"import_obj","name":"arm","data":base64::encode(ARM_OBJ.as_bytes())}),
    );
    s
}

/// `(joint name, weight)` per live vertex, with its position.
fn weights_of(s: &Session, object: &str) -> Vec<(Point3, Vec<(String, f32)>)> {
    let o = s.object(object).unwrap();
    let skel = s.skeleton(o.skeleton.as_deref().unwrap()).unwrap();
    let w = o.mesh.skin_weights().expect("skinned");
    o.mesh
        .vertices()
        .map(|v| {
            let inf = w
                .get(v.index())
                .iter()
                .map(|x| (skel.bones[x.bone as usize].name.clone(), x.weight))
                .collect();
            (o.mesh.positions()[v.index()], inf)
        })
        .collect()
}

fn weight_on(inf: &[(String, f32)], joint: &str) -> f32 {
    inf.iter().filter(|(j, _)| j == joint).map(|x| x.1).sum()
}

/// Weights sum to 1 on every vertex; the base follows `upper` (the base
/// joint), the far end `lower`.
fn check_arm(rows: &[(Point3, Vec<(String, f32)>)]) {
    for (p, inf) in rows {
        let sum: f32 = inf.iter().map(|x| x.1).sum();
        assert!((sum - 1.0).abs() < 1e-4, "sum {sum} at {p:?}");
        assert!(
            inf.iter().all(|(j, _)| j != "lower_end"),
            "tip took weight at {p:?}"
        );
        if p[1] <= 0.25 {
            assert!(weight_on(inf, "upper") > 0.8, "base vertex {p:?}: {inf:?}");
        }
        if p[1] >= 1.75 {
            assert!(weight_on(inf, "lower") > 0.8, "end vertex {p:?}: {inf:?}");
        }
    }
}

#[test]
fn create_skeleton_adds_tips_and_is_undoable() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"create_skeleton","name":"arm_rig","joints":joints()}),
    );
    assert_eq!(
        r["skeleton"],
        json!({"name":"arm_rig","joints":3,"tips":["lower_end"]})
    );
    assert!(r.get("warnings").is_none(), "{r}");
    let sk = s.skeleton("arm_rig").unwrap();
    assert_eq!(sk.bones[2].name, "lower_end");
    assert_eq!(sk.bones[2].parent, Some(1));
    assert_eq!(&sk.bones[2].bind[12..15], &[0.0, 2.0, 0.0]);
    let q = ok(&mut s, json!({"op":"query","include":["objects"]}));
    assert_eq!(
        q["query"]["skeletons"],
        json!([{"name":"arm_rig","bones":3}])
    );
    // A helper-named joint is accepted with a warning.
    let r = ok(
        &mut s,
        json!({"op":"create_skeleton","name":"r2","joints":[{"name":"root","head":[0,0,0]},{"name":"a","parent":"root","head":[0,1,0]}]}),
    );
    // (Helper names come from the weights' role table.)
    if cfg!(feature = "weights") {
        assert!(r["warnings"][0].as_str().unwrap().contains("root"), "{r}");
    }
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.skeleton("arm_rig").is_none());
}

#[test]
fn create_skeleton_errors_say_how_to_fix() {
    let mut s = Session::new();
    let e = err(
        &mut s,
        json!({"op":"create_skeleton","name":"r","joints":[{"name":"b","parent":"a","head":[0,1,0]},{"name":"a","head":[0,0,0]}]}),
    );
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "joints");
    assert!(
        e["reason"].as_str().unwrap().contains("listed after it"),
        "{e}"
    );
    assert!(e["hint"].as_str().unwrap().contains("parent"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"create_skeleton","name":"r","joints":[{"name":"a","parent":"zz","head":[0,0,0]}]}),
    );
    assert!(e["reason"].as_str().unwrap().contains("not a joint"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"create_skeleton","name":"r","joints":[{"name":"a","head":[0,0,0]},{"name":"a","head":[0,1,0]}]}),
    );
    assert!(e["reason"].as_str().unwrap().contains("twice"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"create_skeleton","name":"r","joints":[]}),
    );
    assert!(e["hint"].as_str().unwrap().contains("head"), "{e}");
    // Unknown joint keys are parse errors naming the field.
    let e = err(
        &mut s,
        json!({"op":"create_skeleton","name":"r","joints":[{"name":"a","pos":[0,0,0]}]}),
    );
    assert_eq!(e["code"], "parse");
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"r","joints":joints()}),
    );
    let e = err(
        &mut s,
        json!({"op":"create_skeleton","name":"r","joints":joints()}),
    );
    assert!(
        e["reason"].as_str().unwrap().contains("already exists"),
        "{e}"
    );
    assert!(s.skeleton("r").is_some());
    // Zero-length bones, a self-parent and too many joints.
    let e = err(
        &mut s,
        json!({"op":"create_skeleton","name":"z","joints":[{"name":"a","head":[0,0,0],"tail":[0,0,0]}]}),
    );
    assert!(e["reason"].as_str().unwrap().contains("zero-length"), "{e}");
    assert_eq!(e["field"], "joints");
    let e = err(
        &mut s,
        json!({"op":"create_skeleton","name":"z","joints":[{"name":"a","head":[0,0,0]},{"name":"b","parent":"a","head":[0,0,0]}]}),
    );
    assert!(e["reason"].as_str().unwrap().contains("zero-length"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"create_skeleton","name":"z","joints":[{"name":"a","parent":"a","head":[0,0,0]}]}),
    );
    assert!(
        e["reason"].as_str().unwrap().contains("its own parent"),
        "{e}"
    );
    let many: Vec<Value> = (0..=rig_cmd::MAX_JOINTS)
        .map(|i| json!({"name":format!("j{i}"),"head":[0,i,0]}))
        .collect();
    let e = err(
        &mut s,
        json!({"op":"create_skeleton","name":"z","joints":many}),
    );
    assert!(e["reason"].as_str().unwrap().contains("over 1024"), "{e}");
    assert!(s.skeleton("z").is_none());
}

#[cfg(feature = "weights")]
#[test]
fn tip_named_joints_warn() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"create_skeleton","name":"r","joints":[{"name":"hip","head":[0,1,0]},{"name":"legend","parent":"hip","head":[0,0,0]}]}),
    );
    let w = r["warnings"][0].as_str().unwrap();
    assert!(w.contains("legend") && w.contains("tip"), "{r}");
    // Our own <name>_end tips are not reported.
    let r = ok(
        &mut s,
        json!({"op":"create_skeleton","name":"q","joints":joints()}),
    );
    assert!(r.get("warnings").is_none(), "{r}");
}

#[cfg(feature = "weights")]
#[test]
fn weights_work_is_budgeted() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":300,"ny":300}),
    );
    let chain: Vec<Value> = (0..1000)
        .map(|i| {
            let mut j = json!({"name":format!("j{i}"),"head":[0,0,i]});
            if i > 0 {
                j["parent"] = json!(format!("j{}", i - 1));
            }
            j
        })
        .collect();
    let e = err(
        &mut s,
        json!({"op":"auto_weights","objects":["g"],"joints":chain}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["limit_kind"], "weights");
    assert_eq!(e["limit"], rig_cmd::MAX_WEIGHTS_WORK);
    assert!(
        e["message"]
            .as_str()
            .unwrap()
            .contains("vertices x deforming joints"),
        "{e}"
    );
    assert!(s.skeleton("skeleton").is_none());
    assert!(s.object("g").unwrap().mesh.skin_weights().is_none());
}

#[cfg(feature = "weights")]
#[test]
fn two_joint_arm_weights_follow_the_joints() {
    let mut s = arm_session();
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"arm_rig","joints":joints()}),
    );
    let r = ok(
        &mut s,
        json!({"op":"auto_weights","objects":["arm"],"skeleton":"arm_rig"}),
    );
    let n = s.object("arm").unwrap().mesh.num_vertices();
    let skin = &r["skin"];
    assert_eq!(skin["skeleton"], "arm_rig");
    assert_eq!(skin["vertices"], n);
    assert_eq!(skin["weighted"], n);
    assert_eq!(skin["unweighted"], 0);
    assert_eq!(skin["joints"], 3);
    assert_eq!(skin["joints_used"], 2);
    assert!(skin["max_influences"].as_u64().unwrap() >= 2);
    let dom = skin["detail"]["dominant"].as_array().unwrap();
    assert_eq!(dom.len(), 2, "{skin}");
    assert_eq!(r["object"], "arm");
    assert_eq!(r["changed_objects"], json!(["arm"]));
    assert!(r.get("warnings").is_none(), "{r}");
    assert_eq!(
        s.object("arm").unwrap().skeleton.as_deref(),
        Some("arm_rig")
    );
    check_arm(&weights_of(&s, "arm"));
    // Undo unbinds it again.
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.object("arm").unwrap().mesh.skin_weights().is_none());
    assert!(s.object("arm").unwrap().skeleton.is_none());
}

#[cfg(feature = "weights")]
#[test]
fn inline_joints_make_a_skeleton_and_brief_replies_are_short() {
    let mut s = arm_session();
    let out = run(
        &mut s,
        json!({"op":"auto_weights","objects":["arm"],"joints":joints(),"reply":"brief"}),
    );
    assert_eq!(out["ok"], true, "{out}");
    let line = &out["result"];
    assert_eq!(line["skeleton"]["name"], "skeleton");
    assert!(line["skin"].get("detail").is_none(), "{line}");
    assert_eq!(line["skin"]["unweighted"], 0);
    assert!(
        out.to_string().len() < 600,
        "{} bytes: {out}",
        out.to_string().len()
    );
    check_arm(&weights_of(&s, "arm"));
    // The one skeleton is used when none is named; re-running replaces.
    let r = ok(&mut s, json!({"op":"auto_weights","objects":["arm"]}));
    assert_eq!(r["skin"]["skeleton"], "skeleton");
    assert!(r.get("skeleton").is_none());
    // Undo of the inline call removes its skeleton.
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.skeleton("skeleton").is_none());
}

#[cfg(feature = "weights")]
#[test]
fn auto_weights_errors_say_how_to_fix() {
    let mut s = arm_session();
    let e = err(&mut s, json!({"op":"auto_weights","objects":["arm"]}));
    assert_eq!(e["field"], "skeleton");
    assert!(
        e["reason"].as_str().unwrap().contains("no skeletons"),
        "{e}"
    );
    let e = err(
        &mut s,
        json!({"op":"auto_weights","objects":["arm"],"skeleton":"rig"}),
    );
    assert!(
        e["hint"].as_str().unwrap().contains("create_skeleton"),
        "{e}"
    );
    let e = err(
        &mut s,
        json!({"op":"auto_weights","objects":["arm","arm"],"joints":joints()}),
    );
    assert_eq!(e["field"], "objects");
    let e = err(
        &mut s,
        json!({"op":"auto_weights","objects":["leg"],"joints":joints()}),
    );
    assert_eq!(e["code"], "unknown_object");
    // Only helper joints: nothing can take weight.
    let e = err(
        &mut s,
        json!({"op":"auto_weights","objects":["arm"],"joints":[{"name":"root","head":[0,0,0]}]}),
    );
    assert_eq!(e["field"], "skeleton", "{e}");
    assert!(e["hint"].as_str().unwrap().contains("joints"), "{e}");
    // Nothing changed after the failures.
    assert!(s.skeleton("skeleton").is_none());
    assert!(s.object("arm").unwrap().mesh.skin_weights().is_none());
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"rig","joints":joints()}),
    );
    let e = err(
        &mut s,
        json!({"op":"auto_weights","objects":["arm"],"skeleton":"rig","joints":joints()}),
    );
    assert!(
        e["reason"].as_str().unwrap().contains("already exists"),
        "{e}"
    );
}

#[cfg(feature = "weights")]
#[test]
fn weights_round_trip_through_glb() {
    let mut s = arm_session();
    ok(
        &mut s,
        json!({"op":"auto_weights","objects":["arm"],"skeleton":"arm_rig","joints":joints()}),
    );
    let before = weights_of(&s, "arm");
    let ex = ok(&mut s, json!({"op":"export_glb"}));
    let glb = base64::decode(ex["glb_base64"].as_str().unwrap()).unwrap();
    let scene = crate::io::gltf::import(&glb).unwrap();
    assert_eq!(scene.skeletons.len(), 1);
    let names: Vec<&str> = scene.skeletons[0]
        .bones
        .iter()
        .map(|b| b.name.as_str())
        .collect();
    assert_eq!(names, ["upper", "lower", "lower_end"]);
    // Back into a session: the skeleton keeps a name and the object its weights.
    let mut t = Session::new();
    let r = ok(
        &mut t,
        json!({"op":"import_gltf","name":"arm","data":ex["glb_base64"]}),
    );
    assert_eq!(r["created_objects"], json!(["arm"]));
    let o = t.object("arm").unwrap();
    assert_eq!(o.skeleton.as_deref(), Some("arm"));
    let after = weights_of(&t, "arm");
    for (p, _) in &before {
        assert!(
            after.iter().any(|(q, _)| q == p),
            "lost the vertex at {p:?}"
        );
    }
    for (p, inf) in &after {
        let (_, orig) = before
            .iter()
            .find(|(q, _)| q == p)
            .unwrap_or_else(|| panic!("no vertex at {p:?}"));
        for j in ["upper", "lower"] {
            let (a, b) = (weight_on(inf, j), weight_on(orig, j));
            assert!((a - b).abs() < 0.01, "{j} at {p:?}: {a} vs {b}");
        }
    }
    check_arm(&after);
    // The imported skeleton re-weights an edited arm by name.
    ok(
        &mut t,
        json!({"op":"select","object":"arm","select":{"faces_facing":[0,1,0]}}),
    );
    ok(
        &mut t,
        json!({"op":"extrude","object":"arm","distance":0.2}),
    );
    let r = ok(
        &mut t,
        json!({"op":"auto_weights","objects":["arm"],"skeleton":"arm"}),
    );
    assert_eq!(r["skin"]["unweighted"], 0, "{r}");
}

#[cfg(feature = "weights")]
#[test]
fn transfer_between_two_cylinders() {
    let mut s = arm_session();
    ok(
        &mut s,
        json!({"op":"duplicate","object":"arm","name":"sleeve","scale":[1.1,1,1.1],"pivot":[0,1,0]}),
    );
    let e = err(
        &mut s,
        json!({"op":"transfer_weights","object":"sleeve","from":"arm"}),
    );
    assert_eq!(e["field"], "from");
    assert!(e["hint"].as_str().unwrap().contains("auto_weights"), "{e}");
    ok(
        &mut s,
        json!({"op":"auto_weights","objects":["arm"],"joints":joints()}),
    );
    let r = ok(
        &mut s,
        json!({"op":"transfer_weights","object":"sleeve","from":"arm"}),
    );
    let n = s.object("sleeve").unwrap().mesh.num_vertices();
    assert_eq!(r["skin"]["vertices"], n);
    assert_eq!(r["skin"]["unweighted"], 0);
    assert_eq!(r["skin"]["skeleton"], "skeleton");
    let d = &r["skin"]["detail"]["objects"][0];
    let (m, ip) = (
        d["matched"].as_u64().unwrap(),
        d["inpainted"].as_u64().unwrap(),
    );
    assert!(m + ip <= n as u64 && m * 2 > n as u64, "{r}");
    assert_eq!(
        s.object("sleeve").unwrap().skeleton.as_deref(),
        Some("skeleton")
    );
    check_arm(&weights_of(&s, "sleeve"));
    // Excluding a joint keeps it off the result.
    let r = ok(
        &mut s,
        json!({"op":"transfer_weights","object":"sleeve","from":"arm","exclude_joints":["low"]}),
    );
    assert_eq!(r["skin"]["joints_used"], 1, "{r}");
    let e = err(
        &mut s,
        json!({"op":"transfer_weights","object":"sleeve","from":"arm","exclude_joints":["hair_"]}),
    );
    assert!(e["hint"].as_str().unwrap().contains("upper"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"transfer_weights","object":"arm","from":"arm"}),
    );
    assert_eq!(e["field"], "from");
    // Both export together under one skin.
    let ex = ok(&mut s, json!({"op":"export_glb"}));
    let glb = base64::decode(ex["glb_base64"].as_str().unwrap()).unwrap();
    let scene = crate::io::gltf::import(&glb).unwrap();
    assert_eq!(scene.objects.len(), 2);
    assert!(scene.objects.iter().all(|o| o.skeleton == Some(0)));
}

/// The batch the wasm test runs too (web/test/wasm-session.test.mjs).
#[cfg(feature = "weights")]
pub(crate) fn rig_hash_batch() -> Value {
    json!([
        {"op":"import_obj","name":"arm","data":base64::encode(ARM_OBJ.as_bytes())},
        {"op":"duplicate","object":"arm","name":"sleeve","scale":[1.1,1,1.1],"pivot":[0,1,0]},
        {"op":"auto_weights","objects":["arm"],"skeleton":"arm_rig","joints":joints()},
        {"op":"transfer_weights","object":"sleeve","from":"arm"},
        {"op":"export_glb"}
    ])
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// The glb's skin data in a fixed order: each skin's inverse bind
/// matrices, then per mesh primitive POSITION, JOINTS_0, WEIGHTS_0 and the
/// indices. Normals are left out: `export_glb`'s normals may differ in the
/// last bit between native and wasm (an export matter, not the weights).
fn skin_bytes(glb: &[u8]) -> Vec<u8> {
    let u32le = |o: usize| u32::from_le_bytes(glb[o..o + 4].try_into().unwrap()) as usize;
    let jl = u32le(12);
    let doc: Value = serde_json::from_slice(&glb[20..20 + jl]).unwrap();
    let bin = &glb[20 + jl + 8..];
    let view = |acc: &Value| -> &[u8] {
        let a = &doc["accessors"][acc.as_u64().expect("accessor index") as usize];
        let bv = &doc["bufferViews"][a["bufferView"].as_u64().expect("buffer view") as usize];
        let off = bv["byteOffset"].as_u64().unwrap_or(0) as usize;
        &bin[off..off + bv["byteLength"].as_u64().unwrap() as usize]
    };
    let mut out = Vec::new();
    for sk in doc["skins"].as_array().into_iter().flatten() {
        out.extend_from_slice(view(&sk["inverseBindMatrices"]));
    }
    for m in doc["meshes"].as_array().into_iter().flatten() {
        for p in m["primitives"].as_array().into_iter().flatten() {
            for k in ["POSITION", "JOINTS_0", "WEIGHTS_0"] {
                out.extend_from_slice(view(&p["attributes"][k]));
            }
            out.extend_from_slice(view(&p["indices"]));
        }
    }
    out
}

/// FNV-1a 64 of [`skin_bytes`] for [`rig_hash_batch`].
#[cfg(feature = "weights")]
const RIG_SKIN_FNV: &str = "86adef3cbb73bcd0";

/// The skinned glb's skin data is the same on every run; the gate compares
/// the printed hash with the wasm build's (`RIG_SKIN_FNV`).
#[cfg(feature = "weights")]
#[test]
fn rig_skin_hash_is_stable() {
    let hash = || {
        let mut s = Session::new();
        let out: Value =
            serde_json::from_str(&s.apply_json(&rig_hash_batch().to_string())).unwrap();
        assert_eq!(out["ok"], true, "{out}");
        let b64 = out["results"][4]["glb_base64"]
            .as_str()
            .unwrap()
            .to_string();
        let glb = base64::decode(&b64).unwrap();
        if let Ok(p) = std::env::var("RIG_GLB_OUT") {
            std::fs::write(p, &glb).unwrap();
        }
        let b = skin_bytes(&glb);
        assert!(b.len() > 20_000, "{} bytes", b.len());
        fnv(&b)
    };
    let h = hash();
    assert_eq!(h, hash());
    eprintln!("RIG_SKIN_FNV {h:016x}");
    // Measured equal on x86_64 native and the wasm build (boat gate at
    // db80a9a); web/test/wasm-session.test.mjs pins the same value.
    assert_eq!(format!("{h:016x}"), RIG_SKIN_FNV, "skin data changed");
    if let Ok(want) = std::env::var("RIG_SKIN_FNV") {
        assert_eq!(format!("{h:016x}"), want.trim());
    }
}

#[cfg(not(feature = "weights"))]
#[test]
fn weights_ops_answer_unsupported() {
    let mut s = Session::new();
    let e = err(&mut s, json!({"op":"auto_weights","objects":["a"]}));
    assert_eq!(e["code"], "unsupported_op");
    let e = err(
        &mut s,
        json!({"op":"transfer_weights","object":"a","from":"b"}),
    );
    assert_eq!(e["code"], "unsupported_op");
    // create_skeleton needs no weights.
    ok(
        &mut s,
        json!({"op":"create_skeleton","name":"r","joints":joints()}),
    );
}
