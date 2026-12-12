//! Demo of cloth on a moving, deforming collider: a primitive mannequin
//! (capsules, rigged with `create_skeleton` + `auto_weights`), dressed in a
//! base layer (a top and shorts, weighted with `transfer_weights`) and a
//! flared tube skirt. The skirt hangs for 12 frames, then the mannequin
//! walks in place for two strides while turning 90° about its hips; the
//! skirt is simulated against the skinned body and shorts every frame
//! (`ClothSim::step_frame_moving`), its waistband bound to the shorts
//! (`ClothSim::bind_pins`). Everything is self-made and synthetic.
//!
//! ```sh
//! cargo run --release -p meshforge-bench --bin cloth-demo -- <out-dir> [--every 6]
//! for f in <out-dir>/frame_*.glb; do meshforge preview "$f" -o "${f%.glb}.png" --views front,side,iso --style beauty; done
//! ```
//!
//! Writes `frame_NNN.glb` (body, top, shorts and skirt as posed at frame
//! NNN) every `--every` frames and `demo.json` (per frame: time, skirt
//! vertices inside a collider, bound-pin drift).

use meshforge::command::Session;
use meshforge::io::gltf::export_glb;
use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim};
use meshforge::{Mesh, Point3, Scene};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Instant;

const SETTLE: u32 = 12;
const WALK: u32 = 48;

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
    assert_eq!(out["ok"], true, "{cmd} failed: {out}");
    out["result"].clone()
}

/// Joint rotations (degrees) at frame `f`: still while the skirt settles,
/// then a walk cycle of 24 frames (thighs ±25°, knees, arms against the
/// legs) eased in over 6 frames, the hips turning 90° over the walk.
fn pose_at(f: u32) -> Value {
    if f <= SETTLE {
        return json!({"hips": [0.0, 0.0, 0.0]});
    }
    let t = (f - SETTLE) as f32;
    let amp = (t / 6.0).min(1.0);
    let ph = std::f32::consts::TAU * t / 24.0;
    let (s, c) = (ph.sin(), ph.cos());
    let knee = |x: f32| 25.0 * amp * (0.5 - 0.5 * x).max(0.0);
    json!({
        "hips": [0.0, 90.0 * (t / WALK as f32).min(1.0), 0.0],
        "thigh_l": [-25.0 * amp * s, 0.0, 0.0],
        "thigh_r": [25.0 * amp * s, 0.0, 0.0],
        "shin_l": [knee(c), 0.0, 0.0],
        "shin_r": [knee(-c), 0.0, 0.0],
        "upper_arm_l": [18.0 * amp * s, 0.0, 0.0],
        "upper_arm_r": [-18.0 * amp * s, 0.0, 0.0],
    })
}

fn build() -> Session {
    let mut s = Session::new();
    let parts = [
        json!({"op":"create_primitive","kind":"capsule","name":"torso","radius":0.13,"height":0.66,"segments":32,"rings":8,"center":[0,1.25,0]}),
        json!({"op":"create_primitive","kind":"uv_sphere","name":"head","radius":0.11,"segments":32,"rings":16,"center":[0,1.68,0]}),
        json!({"op":"create_primitive","kind":"capsule","name":"leg_l","radius":0.075,"height":0.95,"segments":24,"rings":6,"center":[0.09,0.5,0]}),
        json!({"op":"create_primitive","kind":"capsule","name":"leg_r","radius":0.075,"height":0.95,"segments":24,"rings":6,"center":[-0.09,0.5,0]}),
        json!({"op":"create_primitive","kind":"capsule","name":"arm_l","radius":0.05,"height":0.62,"segments":16,"rings":6,"center":[0.2,1.21,0]}),
        json!({"op":"create_primitive","kind":"capsule","name":"arm_r","radius":0.05,"height":0.62,"segments":16,"rings":6,"center":[-0.2,1.21,0]}),
    ];
    for p in parts {
        ok(&mut s, p);
    }
    // Arms out 25° from the shoulders (an A pose), clear of the skirt.
    ok(&mut s, json!({"op":"transform","object":"arm_l","target":"object","rotate_deg":[0,0,25],"pivot":[0.2,1.52,0]}));
    ok(&mut s, json!({"op":"transform","object":"arm_r","target":"object","rotate_deg":[0,0,-25],"pivot":[-0.2,1.52,0]}));
    // Long parts get edge loops so they bend smoothly at the joints.
    for n in ["torso", "leg_l", "leg_r", "arm_l", "arm_r"] {
        ok(&mut s, json!({"op":"loop_cut","object":n,"select":{"edges":"vertical"},"cuts":8}));
    }
    ok(&mut s, json!({"op":"join","objects":["torso","head","leg_l","leg_r","arm_l","arm_r"],"name":"body"}));
    ok(&mut s, json!({"op":"set_material","object":"body","name":"mannequin","color":[0.72,0.66,0.58],"roughness":0.7}));
    ok(&mut s, json!({"op":"create_skeleton","name":"rig","joints":[
        {"name":"hips","head":[0,0.95,0]},
        {"name":"spine","parent":"hips","head":[0,1.25,0]},
        {"name":"neck","parent":"spine","head":[0,1.55,0],"tail":[0,1.8,0]},
        {"name":"thigh_l","parent":"hips","head":[0.09,0.92,0]},
        {"name":"shin_l","parent":"thigh_l","head":[0.09,0.5,0],"tail":[0.09,0.03,0]},
        {"name":"thigh_r","parent":"hips","head":[-0.09,0.92,0]},
        {"name":"shin_r","parent":"thigh_r","head":[-0.09,0.5,0],"tail":[-0.09,0.03,0]},
        {"name":"upper_arm_l","parent":"spine","head":[0.2,1.52,0]},
        {"name":"fore_l","parent":"upper_arm_l","head":[0.331,1.239,0],"tail":[0.462,0.958,0]},
        {"name":"upper_arm_r","parent":"spine","head":[-0.2,1.52,0]},
        {"name":"fore_r","parent":"upper_arm_r","head":[-0.331,1.239,0],"tail":[-0.462,0.958,0]}
    ]}));
    ok(&mut s, json!({"op":"auto_weights","objects":["body"],"skeleton":"rig"}));
    // Base layer: a top over the chest and shorts over the hips.
    ok(&mut s, json!({"op":"create_primitive","kind":"cylinder","name":"top","radius":0.137,"height":0.43,"segments":32,"capped":false,"center":[0,1.265,0]}));
    ok(&mut s, json!({"op":"loop_cut","object":"top","select":{"edges":"vertical"},"cuts":8}));
    ok(&mut s, json!({"op":"create_primitive","kind":"cylinder","name":"shorts","radius":0.17,"height":0.22,"segments":40,"capped":false,"center":[0,0.91,0]}));
    ok(&mut s, json!({"op":"loop_cut","object":"shorts","select":{"edges":"vertical"},"cuts":5}));
    ok(&mut s, json!({"op":"set_material","object":"top","name":"top","color":[0.12,0.2,0.45],"roughness":0.8,"double_sided":true}));
    ok(&mut s, json!({"op":"set_material","object":"shorts","name":"shorts","color":[0.16,0.16,0.2],"roughness":0.8,"double_sided":true}));
    ok(&mut s, json!({"op":"transfer_weights","object":"top","from":"body"}));
    ok(&mut s, json!({"op":"transfer_weights","object":"shorts","from":"body"}));
    // The skirt: a tube (flared in code below) around the hips.
    ok(&mut s, json!({"op":"create_primitive","kind":"cylinder","name":"skirt","radius":0.15,"height":0.42,"segments":48,"capped":false,"center":[0,0.79,0]}));
    ok(&mut s, json!({"op":"loop_cut","object":"skirt","select":{"edges":"vertical"},"cuts":15}));
    ok(&mut s, json!({"op":"set_material","object":"skirt","name":"skirt","color":[0.7,0.14,0.16],"roughness":0.9,"double_sided":true}));
    s
}

fn plain(m: &Mesh) -> Mesh {
    let mut m = m.clone();
    m.clear_skin_weights();
    m
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = PathBuf::from(args.get(1).expect("usage: cloth-demo <out-dir> [--every N]"));
    let every: u32 = args.iter().position(|a| a == "--every").map_or(6, |i| args[i + 1].parse().unwrap());
    std::fs::create_dir_all(&out).unwrap();
    let mut s = build();
    // The flared skirt: radius 0.19 at the waist (y 1.0) to 0.29 at the hem.
    let mut skirt = (*s.display_mesh("skirt").unwrap()).clone();
    for p in skirt.positions_mut() {
        let r = (p[0] * p[0] + p[2] * p[2]).sqrt();
        let want = 0.19 + 0.10 * (1.0 - p[1]) / 0.42;
        *p = [p[0] * want / r, p[1], p[2] * want / r];
    }
    let pins: Vec<u32> = skirt.vertices().filter(|&v| skirt.position(v)[1] > 0.999).map(|v| v.raw()).collect();
    let mut opts = ClothOptions::default();
    opts.thickness = 0.004;
    let names = ["body", "shorts"];
    let mut cols: Vec<ClothCollider> = names
        .iter()
        .map(|n| ClothCollider::new_moving(&s.display_mesh(n).unwrap()).unwrap())
        .collect();
    let mut sim = ClothSim::new(&skirt, &pins, &opts).unwrap();
    // The waistband sits on the shorts and follows them.
    let bound = sim.bind_pins(&cols[1], 1, &pins).unwrap();
    let mut log = Vec::new();
    let mut total = 0.0;
    for f in 0..=SETTLE + WALK {
        if f > 0 {
            ok(&mut s, json!({"op":"pose","skeleton":"rig","rotations":pose_at(f)}));
            let poses: Vec<Vec<Point3>> = names
                .iter()
                .zip(&cols)
                .map(|(n, c)| {
                    let m = s.display_mesh(n).unwrap();
                    c.mesh_slots().unwrap().iter().map(|&i| m.positions()[i as usize]).collect()
                })
                .collect();
            let t = Instant::now();
            let refs: Vec<Option<&[Point3]>> = poses.iter().map(|p| Some(p.as_slice())).collect();
            sim.step_frame_moving(&mut cols, &refs).unwrap();
            let ms = t.elapsed().as_secs_f64() * 1e3;
            total += ms;
            let crefs: Vec<&ClothCollider> = cols.iter().collect();
            let r = sim.report(&crefs);
            log.push(json!({"frame": f, "ms": ms, "inside": r.penetrations, "max_depth": r.max_penetration,
                "pin_drift": sim.pin_drift(&crefs), "max_strain": r.max_strain}));
        }
        if f % every == 0 || f == SETTLE + WALK {
            let mut scene = Scene::new();
            for n in ["body", "top", "shorts"] {
                scene.add_object(n, plain(&s.display_mesh(n).unwrap()), None);
            }
            let mut sk = skirt.clone();
            sk.positions_mut().copy_from_slice(sim.positions());
            scene.add_object("skirt", sk, None);
            std::fs::write(out.join(format!("frame_{f:03}.glb")), export_glb(&scene).unwrap()).unwrap();
        }
    }
    let worst_inside = log.iter().map(|l| l["inside"].as_u64().unwrap()).max().unwrap_or(0);
    let worst_drift = log.iter().map(|l| l["pin_drift"].as_f64().unwrap()).fold(0.0, f64::max);
    let summary = json!({
        "frames": SETTLE + WALK, "skirt_vertices": skirt.num_vertices(), "pins_bound": bound,
        "body_triangles": cols[0].num_triangles(), "shorts_triangles": cols[1].num_triangles(),
        "sim_ms_total": total, "sim_ms_per_frame": total / (SETTLE + WALK) as f64,
        "worst_inside": worst_inside, "worst_pin_drift_m": worst_drift, "per_frame": log,
    });
    std::fs::write(out.join("demo.json"), serde_json::to_vec_pretty(&summary).unwrap()).unwrap();
    println!(
        "cloth-demo: {} frames, {:.1} ms/frame, worst inside {worst_inside}, worst pin drift {worst_drift:.2e} m, {bound} pins bound",
        SETTLE + WALK,
        total / (SETTLE + WALK) as f64
    );
}
