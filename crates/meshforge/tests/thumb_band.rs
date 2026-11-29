//! hlab's knuckle band gate (`tools/web/hand_sweep.mjs` `measure`, m40
//! `web_hands_node`) on hlab's baseline bodies: per digit joint, both hands,
//! the bind-pose skin vertices within 6 mm of the joint along the digit
//! (axis joint -> child; the last joint uses parent -> joint) and within
//! 20 mm of it, counted when the joint and its parent each carry at least
//! 0.1. hlab needs at least 3 on every joint; the thumb metacarpal
//! (`Thumb1`, parent `Hand`) is the one the correctives preset failed
//! (hlab report 2026-11-29).
//!
//! The baseline is hlab data (all-rights-reserved, never committed). It is
//! read from `MESHFORGE_BASELINE` (default hlab's `out/modelii-baseline`).
//! Without it the test prints a note and passes; with `MESHFORGE_BASELINE`
//! set but no body in it, it fails. Run with
//! `cargo test --release --features gltf --test thumb_band -- --nocapture`.
#![cfg(feature = "gltf")]
#![allow(clippy::needless_range_loop)]

mod common;
#[path = "support/gltf_anim.rs"]
mod gltf_anim;

use common::humanoid::{find, jpos};
use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::math::{dot, length, normalize, sub};
use meshforge::weights::weld::{weld, Shells};
use meshforge::weights::{auto_weights_with, AutoWeightsOptions, Influences4, TriMeshRef};
use meshforge::{Point3, Skeleton};
use std::path::PathBuf;

const BAND_M: f32 = 0.006;
const RADIUS_M: f32 = 0.020;
const NEED: usize = 3;
const DIGITS: [&str; 5] = ["Thumb", "Index", "Middle", "Ring", "Pinky"];

fn root() -> (PathBuf, bool) {
    match std::env::var_os("MESHFORGE_BASELINE") {
        Some(p) => (PathBuf::from(p), true),
        None => (
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline"),
            false,
        ),
    }
}

struct Body {
    name: String,
    glb: Vec<u8>,
    pos: Vec<Point3>,
    tris: Vec<[u32; 3]>,
    weights: Vec<Influences4>,
    skel: Skeleton,
    /// Input vertices on the skin (largest welded shell).
    skin: Vec<bool>,
}

fn load(name: &str, bytes: &[u8]) -> Body {
    let (scene, _) = import_with(bytes, &ImportOptions::default(), None).unwrap();
    let o = scene
        .objects
        .iter()
        .find(|o| o.mesh.skin_weights().is_some())
        .unwrap();
    let skel = scene.skeletons[o.skeleton.unwrap()].clone();
    let m = &o.mesh;
    let (j, w) = m.skin_weights().unwrap().to_fixed4();
    let mut tris = Vec::new();
    for f in m.faces() {
        let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32).collect();
        for t in 1..vs.len() - 1 {
            tris.push([vs[0], vs[t], vs[t + 1]]);
        }
    }
    let pos = m.positions().to_vec();
    let idx = common::flat(&tris);
    let wd = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
    let sh = Shells::new(&wd.positions, &wd.tris);
    let big = sh.largest().unwrap() as u32;
    let mut skin = vec![false; pos.len()];
    for (t, &src) in wd.tri_src.iter().enumerate() {
        if sh.tri_shell[t] == big {
            for &v in &tris[src as usize] {
                skin[v as usize] = true;
            }
        }
    }
    Body {
        name: name.to_string(),
        glb: bytes.to_vec(),
        pos,
        tris,
        weights: j.into_iter().zip(w).collect(),
        skel,
        skin,
    }
}

fn wof(r: &Influences4, j: usize) -> f32 {
    (0..4)
        .filter(|&k| r.0[k] as usize == j && r.1[k] > 0.0)
        .map(|k| r.1[k])
        .sum()
}

/// One joint's gate: (name, count, vertices in the region).
struct Gate {
    joint: String,
    count: usize,
    region: usize,
}

/// hlab's gate on every digit joint of both hands.
fn gates(b: &Body, w: &[Influences4]) -> Vec<Gate> {
    let s = &b.skel;
    let mut out = Vec::new();
    for side in ["Left", "Right"] {
        let Some(hand) = find(s, &format!("{side}Hand")) else {
            continue;
        };
        for d in DIGITS {
            let ids: Vec<usize> = (1..=3)
                .filter_map(|k| find(s, &format!("{side}Hand{d}{k}")))
                .collect();
            if ids.len() < 3 {
                continue;
            }
            for k in 0..3 {
                let j = ids[k];
                let parent = if k == 0 { hand } else { ids[k - 1] };
                let at = jpos(s, j);
                let axis = if k < 2 {
                    normalize(sub(jpos(s, ids[k + 1]), at))
                } else {
                    normalize(sub(at, jpos(s, parent)))
                };
                let (mut n, mut region) = (0, 0);
                for v in 0..b.pos.len() {
                    if !b.skin[v] {
                        continue;
                    }
                    let d = sub(b.pos[v], at);
                    if dot(d, axis).abs() > BAND_M || length(d) > RADIUS_M {
                        continue;
                    }
                    region += 1;
                    if wof(&w[v], j) >= 0.1 && wof(&w[v], parent) >= 0.1 {
                        n += 1;
                    }
                }
                out.push(Gate {
                    joint: format!("{side}{d}{}", k + 1),
                    count: n,
                    region,
                });
            }
        }
    }
    out
}

fn bodies() -> Vec<Body> {
    let (r, set) = root();
    let mut out = Vec::new();
    for hero in ["hero-man", "hero-woman"] {
        for (tier, f) in [("game", "game/body.glb"), ("full", "body_full.glb")] {
            if let Ok(bytes) = std::fs::read(r.join(hero).join(f)) {
                out.push(load(&format!("{hero}/{tier}"), &bytes));
            }
        }
    }
    // (hlab's older `testdata/hlab` samples have no skin vertex in the
    // thumb's region at all, so the gate says nothing there.)
    eprintln!("thumb_band: {} hlab bodies from {}", out.len(), r.display());
    assert!(
        !set || !out.is_empty(),
        "MESHFORGE_BASELINE={} has no hero-*/game/body.glb or body_full.glb",
        r.display()
    );
    out
}

/// The left thumb metacarpal's region, vertex by vertex (THUMB_DIAG=1).
fn diag(b: &Body, w: &[Influences4], label: &str) {
    let s = &b.skel;
    let (Some(h), Some(t1), Some(t2)) = (
        find(s, "LeftHand"),
        find(s, "LeftHandThumb1"),
        find(s, "LeftHandThumb2"),
    ) else {
        return;
    };
    let at = jpos(s, t1);
    let l0 = length(sub(jpos(s, t2), at));
    let axis = normalize(sub(jpos(s, t2), at));
    eprintln!("{} {label}: LeftThumb1 length {:.1} mm", b.name, l0 * 1e3);
    for v in 0..b.pos.len() {
        let d = sub(b.pos[v], at);
        if !b.skin[v] || dot(d, axis).abs() > BAND_M || length(d) > RADIUS_M {
            continue;
        }
        let r = &w[v];
        let infl: Vec<String> = (0..4)
            .filter(|&k| r.1[k] > 0.0)
            .map(|k| {
                let n = &s.bones[r.0[k] as usize].name;
                format!("{} {:.3}", n.rsplit(':').next().unwrap_or(n), r.1[k])
            })
            .collect();
        eprintln!(
            "  v{v} axial {:+.1} mm dist {:.1} mm  T1 {:.3} H {:.3}  [{}]",
            dot(d, axis) * 1e3,
            length(d) * 1e3,
            wof(r, t1),
            wof(r, h),
            infl.join(", ")
        );
    }
}

fn fmt(g: &[Gate], only_thumb: bool) -> String {
    g.iter()
        .filter(|x| !only_thumb || x.joint.ends_with("Thumb1"))
        .map(|x| format!("{} {}/{}", x.joint, x.count, x.region))
        .collect::<Vec<_>>()
        .join("  ")
}

/// Thumb metacarpal band: the correctives preset meets hlab's gate
/// (at least 3 counted per thumb) on game and full hands, and no digit
/// joint that met it with the default drops below it under the preset.
#[test]
fn thumb_metacarpal_band_gate() {
    let bs = bodies();
    if bs.is_empty() {
        eprintln!("thumb_band: no hlab baseline; skipped");
        return;
    }
    let mut fails = Vec::new();
    for b in &bs {
        let idx = common::flat(&b.tris);
        let mesh = TriMeshRef::new(&b.pos, &idx);
        let def = auto_weights_with(&mesh, &b.skel, &AutoWeightsOptions::default())
            .unwrap()
            .weights;
        let pre = auto_weights_with(&mesh, &b.skel, &AutoWeightsOptions::for_correctives_runtime())
            .unwrap()
            .weights;
        if std::env::var_os("THUMB_DIAG").is_some() {
            diag(b, &b.weights, "hlab");
            diag(b, &def, "default");
            diag(b, &pre, "preset");
        }
        // Exploration: THUMB_OPTS="finger_thumb_base=0,..." on top of the preset.
        if let Ok(list) = std::env::var("THUMB_OPTS") {
            for cand in list.split(';').filter(|c| !c.is_empty()) {
                let mut o = AutoWeightsOptions::for_correctives_runtime();
                for kv in cand.split(',').filter(|c| !c.is_empty()) {
                    let (k, v) = kv.split_once('=').expect("THUMB_OPTS: key=value");
                    let x: f32 = v.parse().expect("THUMB_OPTS: number");
                    match k {
                        "finger_thumb_base" => o.finger_thumb_base = x,
                        "finger_axial_widen" => o.finger_axial_widen = x,
                        "finger_root_smoothing" => o.finger_root_smoothing = x as u32,
                        _ => panic!("THUMB_OPTS: unknown option {k}"),
                    }
                }
                let w = auto_weights_with(&mesh, &b.skel, &o).unwrap().weights;
                if std::env::var_os("THUMB_DIAG").is_some() {
                    diag(b, &w, cand);
                }
                eprintln!("{} thumb1 [{cand}] {}", b.name, fmt(&gates(b, &w), true));
            }
        }
        let (gh, gd, gp) = (gates(b, &b.weights), gates(b, &def), gates(b, &pre));
        eprintln!("{} thumb1 hlab    {}", b.name, fmt(&gh, true));
        eprintln!("{} thumb1 default {}", b.name, fmt(&gd, true));
        eprintln!("{} thumb1 preset  {}", b.name, fmt(&gp, true));
        eprintln!("{} all default {}", b.name, fmt(&gd, false));
        eprintln!("{} all preset  {}", b.name, fmt(&gp, false));
        for (d, p) in gd.iter().zip(&gp) {
            if p.joint.ends_with("Thumb1") && p.count < NEED {
                fails.push(format!("{} {} preset {} < {NEED}", b.name, p.joint, p.count));
            }
            if d.count >= NEED && p.count < NEED {
                fails.push(format!(
                    "{} {} preset {} < {NEED} (default {})",
                    b.name, p.joint, p.count, d.count
                ));
            }
        }
    }
    assert!(fails.is_empty(), "band gate: {fails:#?}");
}

// ------------------------------------------------------------ grip check

/// Final frame of the body's `grip_fist` clip, world matrices per joint.
fn grip_pose(b: &Body) -> Option<Vec<meshforge::math::Mat4>> {
    let g = gltf_anim::Glb::parse(&b.glb)?;
    let ai = g.animation_names().iter().position(|n| n == "grip_fist")?;
    let world = g.world_at(Some(ai), g.duration(ai)?)?;
    let nodes = g.node_names();
    Some(
        b.skel
            .bones
            .iter()
            .map(|bone| nodes.iter().position(|n| *n == bone.name).map(|i| world[i]).unwrap_or(bone.bind))
            .collect(),
    )
}

/// Skin vertices of one hand by bind-pose nearest hand segment: `Some(0)`
/// palm (Hand → Middle1), `Some(1 + 3·digit + k)` phalanx k of a digit
/// (Thumb, Index, Middle, Ring, Pinky), `None` elsewhere (beyond 25 mm).
fn hand_owner(b: &Body, side: &str) -> Vec<Option<usize>> {
    let s = &b.skel;
    let mut segs: Vec<(usize, Point3, Point3)> = Vec::new();
    let (Some(h), Some(m1)) = (find(s, &format!("{side}Hand")), find(s, &format!("{side}HandMiddle1"))) else {
        return vec![None; b.pos.len()];
    };
    segs.push((0, jpos(s, h), jpos(s, m1)));
    for (d, name) in DIGITS.iter().enumerate() {
        let ids: Vec<usize> = (1..=4).filter_map(|k| find(s, &format!("{side}Hand{name}{k}"))).collect();
        for k in 0..3.min(ids.len()) {
            let a = jpos(s, ids[k]);
            let e = if k + 1 < ids.len() {
                jpos(s, ids[k + 1])
            } else {
                let pa = jpos(s, ids[k - 1]);
                meshforge::math::add(a, meshforge::math::scale(sub(a, pa), 0.8))
            };
            segs.push((1 + 3 * d + k, a, e));
        }
    }
    b.pos
        .iter()
        .enumerate()
        .map(|(v, &p)| {
            if !b.skin[v] {
                return None;
            }
            let (o, d2) = segs
                .iter()
                .map(|&(o, a, e)| (o, meshforge::weights::skeleton_roles::seg_closest(a, e, p).1))
                .min_by(|x, y| x.1.total_cmp(&y.1))?;
            (d2 < 0.025 * 0.025).then_some(o)
        })
        .collect()
}

/// Grip numbers of one hand at the fist's last frame (mm):
/// palm gap = mean over the four fingers of the closest fingertip-phalanx
/// vertex to the palm skin; thumb across = closest thumb-tip vertex to the
/// index and middle fingers' skin; thenar stretch = largest and smallest
/// posed / rest edge length over the thumb metacarpal and the palm within
/// 30 mm of the thumb's root joint.
fn grip_numbers(b: &Body, w: &[Influences4], pose: &[meshforge::math::Mat4], side: &str) -> [f32; 4] {
    let q = meshforge::weights::metrics::skin_lbs(&b.pos, w, &b.skel, pose);
    let own = hand_owner(b, side);
    let tris_of = |f: &dyn Fn(usize) -> bool| -> Vec<u32> {
        b.tris
            .iter()
            .filter(|t| t.iter().all(|&v| own[v as usize].is_some_and(|o| f(o))))
            .flatten()
            .copied()
            .collect()
    };
    let near = |pts: &[usize], tris: &[u32]| -> f32 {
        if tris.is_empty() || pts.is_empty() {
            return f32::NAN;
        }
        let bvh = meshforge::weights::bvh::Bvh::from_indices(&q, tris);
        pts.iter()
            .filter_map(|&v| bvh.closest_point(q[v], f32::INFINITY))
            .map(|h| h.dist2.sqrt())
            .fold(f32::INFINITY, f32::min)
    };
    let palm = tris_of(&|o| o == 0);
    let mut gaps = Vec::new();
    for d in 1..5 {
        let tip: Vec<usize> = (0..b.pos.len()).filter(|&v| own[v] == Some(1 + 3 * d + 2)).collect();
        gaps.push(near(&tip, &palm));
    }
    let palm_gap = gaps.iter().sum::<f32>() / gaps.len() as f32;
    let thumb_tip: Vec<usize> = (0..b.pos.len()).filter(|&v| own[v] == Some(3)).collect();
    let fingers = tris_of(&|o| (4..10).contains(&o));
    let across = near(&thumb_tip, &fingers);
    let s = &b.skel;
    let root = jpos(s, find(s, &format!("{side}HandThumb1")).unwrap());
    let (mut hi, mut lo) = (0f32, f32::INFINITY);
    for t in &b.tris {
        for e in 0..3 {
            let (u, v) = (t[e] as usize, t[(e + 1) % 3] as usize);
            let ok = |x: usize| {
                matches!(own[x], Some(0) | Some(1)) && length(sub(b.pos[x], root)) < 0.03
            };
            if !ok(u) || !ok(v) {
                continue;
            }
            let r = length(sub(q[u], q[v])) / length(sub(b.pos[u], b.pos[v])).max(1e-9);
            hi = hi.max(r);
            lo = lo.min(r);
        }
    }
    [palm_gap * 1e3, across * 1e3, hi, lo]
}

/// Grip fist with the thumb-base change: hlab's grip_fist (last frame) on
/// the baseline bodies, hlab's weights, the preset before the change
/// (`finger_thumb_base` 0.5) and the preset. Numbers only.
#[test]
#[ignore]
fn thumb_base_grip_numbers() {
    let bs = bodies();
    for b in &bs {
        let Some(pose) = grip_pose(b) else {
            eprintln!("{}: no grip_fist clip", b.name);
            continue;
        };
        let idx = common::flat(&b.tris);
        let mesh = TriMeshRef::new(&b.pos, &idx);
        let old = AutoWeightsOptions {
            finger_thumb_base: 0.5,
            ..AutoWeightsOptions::for_correctives_runtime()
        };
        let w_old = auto_weights_with(&mesh, &b.skel, &old).unwrap().weights;
        let w_new = auto_weights_with(&mesh, &b.skel, &AutoWeightsOptions::for_correctives_runtime())
            .unwrap()
            .weights;
        for side in ["Left", "Right"] {
            for (label, w) in [("hlab", &b.weights), ("preset old", &w_old), ("preset new", &w_new)] {
                let [g, a, hi, lo] = grip_numbers(b, w, &pose, side);
                eprintln!(
                    "{} {side} {label:<10} palm gap {g:.2} mm  thumb across {a:.2} mm  thenar stretch max {hi:.3} min {lo:.3}",
                    b.name
                );
            }
        }
    }
}
