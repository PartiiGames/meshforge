//! Rig constraint rows (`rig_eval`, `rig_bake`): `op_params.copies` copies of
//! a small mechanical rig (`module`), its controls keyed, evaluated over
//! `frames` frames. Ours is `constraint_bake` in both: every frame is
//! evaluated and keyed. The same rigs in Blender:
//! `bench-blender/rig_constraints_bench.py`, whose module tables mirror the
//! ones here.
//!
//! The dump holds one marker tetrahedron per compared joint and compared
//! frame, moved by that joint, so the shared mesh checks compare positions
//! and rotations; frames are set apart along +Z.

use crate::{timed, Runner};
use meshforge::command::Session;
use meshforge::Mesh;
use serde_json::{json, Value};

/// Joint: name, parent, head, rest pose rotation keyed for the whole range
/// (Euler degrees).
type Joint = (&'static str, &'static str, [f64; 3], [f64; 3]);

const ROOT: Joint = ("root", "", [0.0, 0.0, 0.0], [0.0; 3]);

const TYPES: &[Joint] = &[
    ROOT,
    ("ctrl", "root", [1.2, 1.5, 0.4], [0.0; 3]),
    ("a", "root", [0.0, 1.0, 0.0], [0.0; 3]),
    ("b", "root", [0.0, 1.0, 1.0], [10.0, 0.0, 0.0]),
    ("c", "root", [0.0, 1.0, 2.0], [0.0; 3]),
    ("d", "root", [1.0, 1.0, 3.0], [0.0, 0.0, 15.0]),
    ("e", "root", [1.0, 1.0, 4.0], [0.0, 25.0, 0.0]),
    ("f", "root", [1.0, 1.0, 5.0], [50.0, 0.0, 0.0]),
    ("g", "root", [0.0, 0.5, 1.0], [0.0; 3]),
    ("h", "root", [0.0, 0.5, 2.0], [0.0; 3]),
    ("i", "root", [0.0, 0.5, 3.0], [0.0; 3]),
    ("j", "root", [2.0, 0.5, 1.0], [0.0; 3]),
];

const TWO_BONE: &[Joint] = &[
    ROOT,
    ("ctrl", "root", [1.0, 2.0, 0.0], [0.0; 3]),
    ("pole", "root", [0.0, 2.0, 3.0], [0.0; 3]),
    ("upper", "root", [0.0, 1.0, 0.0], [0.0; 3]),
    ("lower", "upper", [0.0, 2.0, 0.0], [-20.0, 0.0, 0.0]),
    ("hand", "lower", [0.0, 3.0, 0.0], [0.0; 3]),
];

const CHAIN: &[Joint] = &[
    ("root", "", [0.0, -0.5, 0.0], [0.0; 3]),
    ("ctrl", "root", [1.2, 2.0, 0.3], [0.0; 3]),
    ("c0", "root", [0.0, 0.0, 0.0], [0.0; 3]),
    ("c1", "c0", [0.0, 0.5, 0.0], [4.0, 0.0, 0.0]),
    ("c2", "c1", [0.0, 1.0, 0.0], [4.0, 0.0, 0.0]),
    ("c3", "c2", [0.0, 1.5, 0.0], [4.0, 0.0, 0.0]),
    ("c4", "c3", [0.0, 2.0, 0.0], [4.0, 0.0, 0.0]),
    ("c5", "c4", [0.0, 2.5, 0.0], [4.0, 0.0, 0.0]),
    ("c6", "c5", [0.0, 3.0, 0.0], [4.0, 0.0, 0.0]),
    ("c7", "c6", [0.0, 3.5, 0.0], [4.0, 0.0, 0.0]),
    ("tip", "c7", [0.0, 4.0, 0.0], [0.0; 3]),
];

/// The joints, the constraints ((joint, settings) with joint names in
/// `target` / `pole`), the compared joints and whether their rotation is
/// compared too.
#[allow(clippy::type_complexity)]
fn module(
    name: &str,
) -> Result<
    (
        &'static [Joint],
        Vec<(&'static str, Value)>,
        Vec<&'static str>,
        bool,
    ),
    String,
> {
    Ok(match name {
        "types" => (
            TYPES,
            vec![
                (
                    "a",
                    json!({"type":"copy_location","target":"ctrl","influence":0.5}),
                ),
                ("b", json!({"type":"copy_rotation","target":"ctrl"})),
                ("c", json!({"type":"copy_transforms","target":"ctrl"})),
                (
                    "c",
                    json!({"type":"limit_scale","x":[0.9,1.1],"y":[0.9,1.1],"z":[0.9,1.1]}),
                ),
                (
                    "d",
                    json!({"type":"limit_location","x":[-1e6,1e6],"y":[0.2,0.9]}),
                ),
                ("e", json!({"type":"copy_scale","target":"ctrl"})),
                (
                    "f",
                    json!({"type":"limit_rotation","x":[-20,20],"y":[0,0],"z":[0,0]}),
                ),
                ("g", json!({"type":"damped_track","target":"ctrl"})),
                ("h", json!({"type":"track_to","target":"ctrl","up":[0,0,1]})),
                (
                    "i",
                    json!({"type":"stretch_to","target":"ctrl","rest_length":1.5}),
                ),
                (
                    "j",
                    json!({"type":"child_of","target":"ctrl","inverse":"none"}),
                ),
            ],
            vec!["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"],
            true,
        ),
        "two_bone" => (
            TWO_BONE,
            vec![("hand", json!({"type":"ik","target":"ctrl","pole":"pole"}))],
            vec!["upper", "lower", "hand"],
            false,
        ),
        "chain" => (
            CHAIN,
            vec![("tip", json!({"type":"ik","target":"ctrl","chain_length":8}))],
            vec!["tip"],
            false,
        ),
        m => return Err(format!("bad rig module {m}")),
    })
}

/// How far apart the copies stand (X) and the compared frames (Z).
const PITCH: f64 = 6.0;
const FRAME_PITCH: f64 = 10.0;

fn apply(s: &mut Session, batch: Vec<Value>) -> Result<Value, String> {
    let out: Value = serde_json::from_str(&s.apply_json(&Value::Array(batch).to_string()))
        .map_err(|e| e.to_string())?;
    if out["ok"] != true {
        return Err(format!("{}", out["error"]));
    }
    Ok(out)
}

fn setup(p: &Value) -> Result<(Session, Vec<usize>, bool), String> {
    let copies = p["copies"].as_u64().ok_or("copies missing")? as usize;
    let last = p["frames"].as_u64().ok_or("frames missing")? - 1;
    let (joints, constraints, shown, oriented) = module(p["module"].as_str().unwrap_or(""))?;
    let (mut js, mut keys0, mut keys1) = (Vec::new(), json!({}), json!({}));
    let (mut cs, mut obj, mut groups) = (Vec::new(), String::new(), Vec::new());
    let mut nv = 0usize;
    for k in 0..copies {
        let n = |s: &str| format!("{s}_{k}");
        for (name, parent, head, rot) in joints {
            let x = head[0] + PITCH * k as f64;
            let mut j = json!({"name": n(name), "head": [x, head[1], head[2]]});
            if !parent.is_empty() {
                j["parent"] = json!(n(parent));
            }
            js.push(j);
            if *rot != [0.0; 3] {
                keys0[n(name)] = json!({"euler": rot});
            }
            for (a, b, c) in [
                (0.0, 0.0, 0.0),
                (0.1, 0.0, 0.0),
                (0.0, 0.2, 0.0),
                (0.0, 0.0, 0.3),
            ] {
                obj += &format!("v {} {} {}\n", x + a, head[1] + b, head[2] + c);
            }
            for f in [[1, 3, 2], [1, 2, 4], [2, 3, 4], [3, 1, 4]] {
                obj += &format!("f {} {} {}\n", nv + f[0], nv + f[1], nv + f[2]);
            }
            groups.push((n(name), (nv..nv + 4).collect::<Vec<_>>()));
            nv += 4;
        }
        // The controls move; every copy a little differently.
        let w = 1.0 + 0.5 * k as f64 / copies as f64;
        keys0[n("root")] = json!({"euler": [0, 0, 0]});
        keys1[n("root")] = json!({"euler": [0, 40.0 * w, 0]});
        keys0[n("ctrl")] = json!({"translation":[0,0,0],"euler":[0,0,0],"scale":[1,1,1]});
        keys1[n("ctrl")] = json!({"translation":[-0.8 * w, 0.4 * w, 0.5 * w],"euler":[0,0,60.0 * w],"scale":[1.3,1.3,1.3]});
        for (joint, c) in &constraints {
            let mut c = c.clone();
            for t in ["target", "pole"] {
                if let Some(v) = c[t].as_str().map(&n) {
                    c[t] = json!(v);
                }
            }
            cs.push(json!({"op":"constraint_add","object":"m","joint":n(joint),"constraint":c}));
        }
    }
    let mut s = Session::new();
    let data = meshforge_bench::anim_quality::b64(obj.as_bytes());
    let mut batch = vec![
        json!({"op":"create_skeleton","name":"rig","joints":js}),
        json!({"op":"import_obj","name":"m","data":data}),
    ];
    batch.extend(groups.iter().map(|(g, v)| {
        json!({"op":"vertex_group_assign","object":"m","skeleton":"rig","group":g,"select":{"vertices":v}})
    }));
    batch.push(json!({"op":"keyframe","action":"go","skeleton":"rig","frame":0,"joints":keys0}));
    batch.push(json!({"op":"keyframe","action":"go","skeleton":"rig","frame":last,"joints":keys1}));
    batch.extend(cs);
    apply(&mut s, batch)?;
    // Compared joints, by index.
    let ids = (0..copies)
        .flat_map(|k| {
            shown.iter().filter_map(move |s| {
                Some(k * joints.len() + joints.iter().position(|j| j.0 == *s)?)
            })
        })
        .collect();
    Ok((s, ids, oriented))
}

/// The compared frames.
fn compared(p: &Value) -> [u64; 4] {
    let last = p["frames"].as_u64().unwrap_or(1) - 1;
    [0, last / 3, 2 * last / 3, last]
}

/// Ops of this module (`None`: not ours).
pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    if op != "rig_eval" && op != "rig_bake" {
        return None;
    }
    let p = p.clone();
    Some((|| {
        let ready = std::cell::RefCell::new(setup(&p)?);
        let copies = p["copies"].as_u64().unwrap_or(1);
        Ok((
            "command constraint_bake (JSON): every frame sampled, solved and keyed (linear joint channels)".to_string(),
            Box::new(move |_m: Mesh| {
                let (s, ids, oriented) = &mut *ready.borrow_mut();
                let cmd = json!({"op":"constraint_bake","object":"m","action":"baked","from":"go"}).to_string();
                let (t, out) = timed(|| s.apply_json(&cmd));
                let out: Value = serde_json::from_str(&out).map_err(|e| e.to_string())?;
                if out["ok"] != true {
                    return Err(format!("constraint_bake: {}", out["error"]));
                }
                // Untimed: the baked action shown without the constraints.
                apply(s, vec![json!({"op":"constraint_remove","object":"m","all":true})])?;
                let (mut pos, mut faces) = (Vec::new(), Vec::new());
                let (mut worst, last) = (0f64, p["frames"].as_u64().unwrap_or(1) - 1);
                let ik = p["module"] != "types";
                let per = ids.len() / copies as usize;
                let stride = s.skeleton("rig").map_or(0, |k| k.len()) / copies as usize;
                for f in 0..=last {
                    apply(s, vec![json!({"op":"sample_action","action":"baked","frame":f})])?;
                    let shown = s.display_mesh("m").ok_or("no mesh")?;
                    let q = shown.positions();
                    if ik {
                        // The tip against the control, every frame.
                        for (k, &tip) in ids.iter().skip(per - 1).step_by(per).enumerate() {
                            let (a, b) = (q[tip * 4], q[(k * stride + 1) * 4]);
                            let d = (0..3).map(|i| (a[i] as f64 - b[i] as f64).powi(2)).sum::<f64>();
                            worst = worst.max(d.sqrt());
                        }
                    }
                    let Some(slot) = compared(&p).iter().position(|&c| c == f) else { continue };
                    for &j in ids.iter() {
                        let base = pos.len() as u32;
                        for i in 0..4 {
                            let mut v = if *oriented { q[j * 4 + i] } else { q[j * 4] };
                            if !*oriented && i > 0 {
                                v[i - 1] += 0.1 * i as f32;
                            }
                            v[2] += (FRAME_PITCH * slot as f64) as f32;
                            pos.push(v);
                        }
                        for t in [[0u32, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]] {
                            faces.push(t.map(|i| base + i));
                        }
                    }
                }
                let m = Mesh::from_polygons(&pos, &faces).map_err(|e| e.to_string())?;
                // Back to the state before the bake.
                let undo = 2 + last + 1;
                apply(s, vec![json!({"op":"undo","steps":undo})])?;
                let mut extra = json!({
                    "joints": s.skeleton("rig").map_or(0, |k| k.len()),
                    "constraints": s.object("m").and_then(|o| o.pose()).map_or(0, |p| p.constraints.len()),
                    "frames": last + 1,
                    "keys": out["result"]["action"]["keys"],
                    "warnings": out["result"]["warnings"],
                });
                if ik {
                    extra["tip_error_max"] = json!(worst);
                }
                Ok((t, m, extra))
            }) as Runner,
        ))
    })())
}
