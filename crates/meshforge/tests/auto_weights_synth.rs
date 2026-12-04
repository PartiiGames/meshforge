//! auto_weights on synthetic shapes (design §6.1): T1 bend, T2 fingers,
//! T4 twist, a T-shape shoulder, T5 robustness. Metrics are printed (run
//! with `--nocapture`) and compared with a naive nearest-bone baseline.

#![allow(clippy::needless_range_loop)]
mod common;
use common::*;
use meshforge::math::Mat4;
use meshforge::weights::metrics::{
    bone_lengths, cross_section_area, dominant_flip_vertices, fk, radial_excess, radius_ratio,
    rotation, skin_lbs, volume, weight_gradient,
};
use meshforge::weights::{
    auto_weights, auto_weights_with, AutoWeightsOptions, Influences4, TriMeshRef, WeightsError,
};
use meshforge::{Point3, Skeleton};
use std::f32::consts::PI;

fn run(p: &[Point3], t: &[[u32; 3]], s: &Skeleton, o: &AutoWeightsOptions) -> Vec<Influences4> {
    let idx = flat(t);
    let out = auto_weights_with(&TriMeshRef::new(p, &idx), s, o).unwrap();
    check_rows(&out.weights, s.len());
    out.weights
}

fn pose_of(s: &Skeleton, rots: &[(&str, [f32; 3], f32)]) -> Vec<Mat4> {
    let mut local = vec![None; s.len()];
    for &(n, axis, ang) in rots {
        local[s.find(n).unwrap() as usize] = Some(rotation(axis, ang));
    }
    fk(s, &local)
}

struct Row {
    label: String,
    vals: Vec<f64>,
}

fn table(title: &str, cols: &[&str], rows: &[Row]) {
    eprintln!("\n{title}");
    eprint!("{:<34}", "");
    for c in cols {
        eprint!("{c:>12}");
    }
    eprintln!();
    for r in rows {
        eprint!("{:<34}", r.label);
        for v in &r.vals {
            eprint!("{v:>12.3}");
        }
        eprintln!();
    }
}

// ---------------------------------------------------------------- T1

/// Volume change and joint radius ratio (min over outer-half vertices
/// within 1.5 r of the joint) of a two-bone cylinder bent by `deg`.
fn bend_metrics(
    p: &[Point3],
    t: &[[u32; 3]],
    s: &Skeleton,
    w: &[Influences4],
    joint_x: f32,
    r: f32,
    deg: f32,
) -> (f64, f64) {
    let a = deg.to_radians();
    let pose = pose_of(s, &[("BoneB", [0.0, 0.0, 1.0], a)]);
    let q = skin_lbs(p, w, s, &pose);
    let v0 = volume(p, t);
    let v1 = volume(&q, t);
    let rest_chain = [
        [0.0, 0.0, 0.0],
        [joint_x, 0.0, 0.0],
        [2.0 * joint_x, 0.0, 0.0],
    ];
    let jp = |n: &str| {
        let j = s.find(n).unwrap() as usize;
        [pose[j][12], pose[j][13], pose[j][14]]
    };
    let posed_chain = [jp("BoneA"), jp("BoneB"), jp("BoneB_End")];
    // Outer half and sides only: the inner fold always compresses.
    let mask: Vec<bool> = p
        .iter()
        .map(|q| (q[0] - joint_x).abs() < 1.5 * r && q[1] < 0.3 * r)
        .collect();
    let (mn, _) = radius_ratio(p, &q, &mask, &rest_chain, &posed_chain);
    (v1 / v0 - 1.0, mn as f64)
}

#[test]
fn t1_bend() {
    let s = chain_skeleton(&["BoneA", "BoneB", "BoneB_End"], &[0.0, 5.0, 10.0]);
    let mut rows = Vec::new();
    for rings in [4, 8, 16, 64] {
        let (p, t) = cylinder(0.0, 10.0, 1.0, 32, rings);
        let ours = run(&p, &t, &s, &AutoWeightsOptions::default());
        let naive = nearest_bone_weights(&p, &s);
        for (name, w) in [("ours", &ours), ("naive", &naive)] {
            let mut vals = Vec::new();
            for deg in [90.0, 135.0] {
                let (dv, sec) = bend_metrics(&p, &t, &s, w, 5.0, 1.0, deg);
                vals.push(100.0 * dv);
                vals.push(sec);
            }
            let tt: Vec<[u32; 3]> = t.clone();
            vals.push(dominant_flip_vertices(p.len(), &tt, w) as f64);
            let (gmax, _) = weight_gradient(&p, &t, w, &bone_lengths(&s));
            vals.push(gmax as f64);
            rows.push(Row {
                label: format!("rings {rings:>2} {name}"),
                vals,
            });
        }
        // The heat blend must be smooth and keep the joint section open.
        let (_, sec90) = bend_metrics(&p, &t, &s, &ours, 5.0, 1.0, 90.0);
        assert!(sec90 > 0.6, "rings {rings}: joint radius ratio {sec90}");
        assert_eq!(dominant_flip_vertices(p.len(), &t, &ours), 0);
        // Symmetric: far ends are rigid.
        for (v, q) in p.iter().enumerate() {
            if q[0] < 1.0 {
                assert!(weight_of(&ours[v], 1) > 0.9, "rings {rings} v {v}");
            }
            if q[0] > 9.0 {
                assert!(weight_of(&ours[v], 2) > 0.9, "rings {rings} v {v}");
            }
        }
    }
    table(
        "T1 bend (cylinder r=1 L=10, 32 sides; LBS on u8 weights)",
        &[
            "dV% 90", "rad 90", "dV% 135", "rad 135", "flips", "max grad",
        ],
        &rows,
    );
}

// ---------------------------------------------------------------- T2

const FINGER: [&str; 5] = [
    "mixamorig:LeftHand",
    "mixamorig:LeftHandIndex1",
    "mixamorig:LeftHandIndex2",
    "mixamorig:LeftHandIndex3",
    "mixamorig:LeftHandIndex4",
];
const FX: [f32; 5] = [-1.5, 0.0, 1.2, 2.0, 2.65];

fn finger_mesh(rings_per: usize, r: f32) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let mut xs = vec![-1.5, -0.75];
    for i in 1..4 {
        let (a, b) = (FX[i], if i < 3 { FX[i + 1] } else { 2.8 });
        for k in 0..rings_per {
            xs.push(a + (b - a) * k as f32 / rings_per as f32);
        }
    }
    xs.push(2.8);
    cylinder_rings(&xs, r, 8)
}

/// Knuckle collapse in a fist (90° per joint): minimum radius ratio of the
/// outer-half vertices within one finger radius (along the axis) of the
/// Index2 and Index3 knuckles.
fn fist_ratio(
    p: &[Point3],
    _t: &[[u32; 3]],
    s: &Skeleton,
    w: &[Influences4],
    r: f32,
) -> (f64, f64) {
    let a = 0.5 * PI;
    let z = [0.0, 0.0, 1.0];
    let pose = pose_of(
        s,
        &[(FINGER[1], z, a), (FINGER[2], z, a), (FINGER[3], z, a)],
    );
    let q = skin_lbs(p, w, s, &pose);
    let rest_chain: Vec<Point3> = FX.iter().map(|&x| [x, 0.0, 0.0]).collect();
    let posed_chain: Vec<Point3> = FINGER
        .iter()
        .map(|n| {
            let j = s.find(n).unwrap() as usize;
            [pose[j][12], pose[j][13], pose[j][14]]
        })
        .collect();
    let mask: Vec<bool> = p
        .iter()
        .map(|v| ((v[0] - FX[2]).abs() < r || (v[0] - FX[3]).abs() < r) && v[1] < 0.3 * r)
        .collect();
    let (mn, mean) = radius_ratio(p, &q, &mask, &rest_chain, &posed_chain);
    (mn as f64, mean as f64)
}

#[test]
fn t2_finger_low_poly() {
    let s = chain_skeleton(&FINGER, &FX);
    let r = 0.35;
    let mut rows = Vec::new();
    for rings_per in [1, 2, 3] {
        let (p, t) = finger_mesh(rings_per, r);
        let ours = run(
            &p,
            &t,
            &s,
            &AutoWeightsOptions {
                // The knuckle-profile checks below: no tip lag (it moves the
                // last knuckle's split on purpose, design §12.1) and the W6
                // smoothing (2; the default 4 of §12.2 softens the profile by
                // design, checked on hlab's bodies instead).
                finger_tip_lag: 0.0,
                finger_smoothing: 2,
                // The finger pass against plain heat: no reach cap on either.
                locality: None,
                ..Default::default()
            },
        );
        let heat_only = run(
            &p,
            &t,
            &s,
            &AutoWeightsOptions {
                finger_blend: 0.0,
                locality: None,
                ..Default::default()
            },
        );
        let naive = nearest_bone_weights(&p, &s);
        for (name, w) in [
            ("ours", &ours),
            ("heat, no finger pass", &heat_only),
            ("naive", &naive),
        ] {
            let blended = p
                .iter()
                .zip(w.iter())
                .filter(|(q, row)| q[0] > 0.0 && row.1[0] < 0.9)
                .count();
            let (gmax, _) = weight_gradient(&p, &t, w, &bone_lengths(&s));
            let (mn, mean) = fist_ratio(&p, &t, &s, w, r);
            rows.push(Row {
                label: format!("{rings_per} ring/phalanx {name}"),
                vals: vec![
                    mn,
                    mean,
                    blended as f64,
                    dominant_flip_vertices(p.len(), &t, w) as f64,
                    gmax as f64,
                ],
            });
        }
        // This rig does not show the palm side (no thumb, no rest curl), so
        // the blend is symmetric: with a ring at each knuckle, the knuckle
        // ring is a clean 50/50 and the rings either side are fully on one
        // phalanx (see t2_finger_dorsal_shift for the rig that does).
        for (v, q) in p.iter().enumerate() {
            for k in 2..4 {
                if (q[0] - FX[k]).abs() < 1e-4 && q[1].abs() > 0.0 {
                    let wl = weight_of(&ours[v], s.find(FINGER[k - 1]).unwrap());
                    let wu = weight_of(&ours[v], s.find(FINGER[k]).unwrap());
                    assert!(
                        (wl - 0.5).abs() < 0.08 && (wu - 0.5).abs() < 0.08,
                        "knuckle {k} {wl} {wu}"
                    );
                }
            }
        }
        let blended = |w: &[Influences4]| w.iter().filter(|r| r.1[0] < 0.9).count();
        assert!(
            blended(&ours) <= blended(&heat_only),
            "finger pass widened the blend"
        );
    }
    table(
        "T2 finger (8 sides, r=0.35; fist = 90° per joint; LBS on u8)",
        &["rad min", "rad mean", "blended", "flips", "max grad"],
        &rows,
    );
}

/// T2 with a palm the rig shows: a forearm, the meshed index finger, an
/// unmeshed pinky beside it and a thumb on the palm side (+Y, where the
/// fist curls). hlab's regenerated phone hands have exactly one ring per
/// finger joint (`1 ring/phalanx`). The dorsal knuckle shift must lift the
/// fist above the symmetric blend at every ring count, lean the back of the
/// knuckle ring to the proximal phalanx and leave the palm side centred.
#[test]
fn t2_finger_dorsal_shift() {
    let r = 0.35;
    let mut s = Skeleton::with_root("Root");
    let fore = s
        .add_bone("mixamorig:LeftForeArm", Some(0), at([-4.0, 0.0, 0.0]))
        .unwrap();
    let hand = s
        .add_bone(FINGER[0], Some(fore), at([FX[0], 0.0, 0.0]))
        .unwrap();
    for (f, off) in [("Index", [0.0, 0.0, 0.0]), ("Pinky", [0.0, 0.0, -3.0])] {
        let mut parent = hand;
        for k in 1..5 {
            let x = FX[k];
            parent = s
                .add_bone(
                    &format!("mixamorig:LeftHand{f}{k}"),
                    Some(parent),
                    at([x + off[0], off[1], off[2]]),
                )
                .unwrap();
        }
    }
    let mut parent = hand;
    for (k, p) in [[-1.5, 2.5, 0.0], [-0.5, 3.5, 0.0], [0.5, 4.0, 0.0]]
        .iter()
        .enumerate()
    {
        parent = s
            .add_bone(
                &format!("mixamorig:LeftHandThumb{}", k + 1),
                Some(parent),
                at(*p),
            )
            .unwrap();
    }
    let mut rows = Vec::new();
    for rings_per in [1, 2, 3] {
        let (p, t) = finger_mesh(rings_per, r);
        let ours = run(
            &p,
            &t,
            &s,
            &AutoWeightsOptions {
                // The knuckle-profile checks below: no tip lag (it moves the
                // last knuckle's split on purpose, design §12.1) and the W6
                // smoothing (2; the default 4 of §12.2 softens the profile by
                // design, checked on hlab's bodies instead).
                finger_tip_lag: 0.0,
                finger_smoothing: 2,
                ..Default::default()
            },
        );
        let sym = run(
            &p,
            &t,
            &s,
            &AutoWeightsOptions {
                finger_dorsal_shift: 0.0,
                finger_tip_lag: 0.0,
                finger_smoothing: 2,
                ..Default::default()
            },
        );
        for (name, w) in [("dorsal shift", &ours), ("symmetric", &sym)] {
            let (mn, mean) = fist_ratio(&p, &t, &s, w, r);
            let (gmax, _) = weight_gradient(&p, &t, w, &bone_lengths(&s));
            rows.push(Row {
                label: format!("{rings_per} ring/phalanx {name}"),
                vals: vec![
                    mn,
                    mean,
                    dominant_flip_vertices(p.len(), &t, w) as f64,
                    gmax as f64,
                ],
            });
        }
        let (mn, _) = fist_ratio(&p, &t, &s, &ours, r);
        let (mn_sym, _) = fist_ratio(&p, &t, &s, &sym, r);
        // W6 (design §12): the knuckle blends are broad (each phalanx a hat
        // over its neighbours' middles), so with one ring per phalanx the
        // rings next to a knuckle blend too and the symmetric fist drops
        // below the 0.707 of a lone 50/50 ring; the dorsal shift must still
        // lift it.
        assert!(
            mn > 0.75 && mn > mn_sym + 0.03,
            "{rings_per} rings: fist {mn} (symmetric {mn_sym})"
        );
        assert!(
            mn_sym > 0.6 && mn_sym < 0.73,
            "{rings_per} rings: symmetric fist {mn_sym}"
        );
        // The knuckle rings: back leans proximal, palm and sides 50/50.
        for (v, q) in p.iter().enumerate() {
            for k in 2..4 {
                if (q[0] - FX[k]).abs() > 1e-4 {
                    continue;
                }
                let wl = weight_of(&ours[v], s.find(FINGER[k - 1]).unwrap());
                let wu = weight_of(&ours[v], s.find(FINGER[k]).unwrap());
                // Broad blends (W6) give the neighbouring phalanges a little
                // of the knuckle ring too.
                assert!(wl + wu > 0.9, "knuckle {k}: {wl} + {wu}");
                if q[1] < -0.99 * r {
                    assert!(
                        wl > wu + 0.2,
                        "{rings_per} rings, knuckle {k} back: {wl} vs {wu}"
                    );
                } else if q[1] > 0.5 * r {
                    // Palm side centred (the sides lean a little proximal:
                    // the finger smoothing mixes in the back).
                    assert!(
                        (wl - wu).abs() < 0.16,
                        "{rings_per} rings, knuckle {k} palm: {wl} vs {wu}"
                    );
                }
            }
        }
        let (fo, fs) = (
            dominant_flip_vertices(p.len(), &t, &ours),
            dominant_flip_vertices(p.len(), &t, &sym),
        );
        // The shifted back of a one-ring knuckle changes its top joint
        // around the ring (W6: 18 vs 8 on the 8-sided ring); bounded.
        assert!(
            fo <= 2 * fs + 12,
            "{rings_per} rings: the shift added dominant-bone flips ({fo} vs {fs})"
        );
    }
    table(
        "T2 finger with palm (8 sides, r=0.35; fist = 90° per joint; LBS on u8)",
        &["rad min", "rad mean", "flips", "max grad"],
        &rows,
    );
}

/// Two parallel fingers 0.2 apart on a palm: no weight leaks across.
#[test]
fn t2_two_fingers_no_leak() {
    // Palm block plus two finger cylinders, as one voxel surface.
    let h = 0.1f32;
    let filled = |x: i32, y: i32, z: i32| -> bool {
        let palm = (-15..0).contains(&x) && (-6..6).contains(&y) && (-2..2).contains(&z);
        let f1 = (0..28).contains(&x) && (1..5).contains(&y) && (-2..2).contains(&z);
        let f2 = (0..28).contains(&x) && (-5..-1).contains(&y) && (-2..2).contains(&z);
        palm || f1 || f2
    };
    let (p, t) = voxel_surface(&filled, [-16, -7, -3], [29, 7, 3], h, 3);
    let mut s = Skeleton::with_root("Root");
    let hand = s
        .add_bone("mixamorig:LeftHand", Some(0), at([-1.5, 0.0, 0.0]))
        .unwrap();
    let mut chains = Vec::new();
    for (f, y) in [("Index", 0.3f32), ("Middle", -0.3f32)] {
        let mut parent = hand;
        let mut ids = Vec::new();
        for (k, x) in [0.0f32, 1.0, 1.8, 2.7].iter().enumerate() {
            parent = s
                .add_bone(
                    &format!("mixamorig:LeftHand{f}{}", k + 1),
                    Some(parent),
                    at([*x, y, 0.0]),
                )
                .unwrap();
            ids.push(parent);
        }
        chains.push((y, ids));
    }
    let w = run(&p, &t, &s, &AutoWeightsOptions::default());
    let mut leak = 0f32;
    for (v, q) in p.iter().enumerate() {
        if q[0] < 0.3 {
            continue;
        }
        let mine = if q[1] > 0.0 {
            &chains[1].1
        } else {
            &chains[0].1
        };
        // Weight of the other finger's joints on this finger's vertices.
        leak += mine.iter().map(|&j| weight_of(&w[v], j)).sum::<f32>();
    }
    eprintln!("two fingers: cross-finger weight total {leak}");
    assert!(leak < 1e-3, "weight leaked between fingers: {leak}");
}

// ---------------------------------------------------------------- T4

#[test]
fn t4_twist_ramp() {
    let names = [
        "mixamorig:LeftForeArm",
        "mixamorig:LeftForeArmTwist",
        "mixamorig:LeftHand",
    ];
    let s = chain_skeleton(&names, &[0.0, 5.0, 10.0]);
    let (p, t) = cylinder(-1.0, 12.0, 0.6, 16, 27);
    let x = [1.0, 0.0, 0.0];
    let mut rows = Vec::new();
    let ours = run(&p, &t, &s, &AutoWeightsOptions::default());
    let no_ramp = run(
        &p,
        &t,
        &s,
        &AutoWeightsOptions {
            twist_ramp: (1.0, 1.0001),
            ..Default::default()
        },
    );
    let naive = nearest_bone_weights(&p, &s);
    let rest = cross_section_area(&p, &t, [5.0, 0.0, 0.0], x, 1.5);
    for deg in [90.0f32, 180.0] {
        let a = deg.to_radians();
        // hlab's clip: half the roll on the twist joint.
        let pose = pose_of(&s, &[(names[1], x, 0.5 * a), (names[2], x, 0.5 * a)]);
        for (name, w) in [("ramp", &ours), ("no ramp", &no_ramp), ("naive", &naive)] {
            let q = skin_lbs(&p, w, &s, &pose);
            let mut worst = f64::INFINITY;
            let mut xx = 0.5;
            while xx < 11.5 {
                worst = worst.min(cross_section_area(&q, &t, [xx, 0.0, 0.0], x, 1.5) / rest);
                xx += 0.25;
            }
            rows.push(Row {
                label: format!("roll {deg:>3} {name}"),
                vals: vec![worst],
            });
            if name == "ramp" && deg == 90.0 {
                assert!(worst > 0.8, "candy-wrapper with ramp: {worst}");
            }
        }
    }
    // The twist joint carries weight only through the ramp.
    let tw = s.find(names[1]).unwrap();
    for (v, q) in p.iter().enumerate() {
        if q[0] < 0.5 {
            assert!(weight_of(&ours[v], tw) < 1e-3);
        }
    }
    table(
        "T4 twist (forearm cylinder, half the roll on ForeArmTwist; min section ratio)",
        &["min sec"],
        &rows,
    );
}

// ---------------------------------------------------------------- T-shape shoulder

#[test]
fn t3_shoulder_overhead() {
    // Torso box with a horizontal arm, as one smoothed voxel surface.
    let h = 0.05f32;
    let filled = |x: i32, y: i32, z: i32| -> bool {
        let torso = (-4..4).contains(&x) && (0..16).contains(&y) && (-2..2).contains(&z);
        let arm = (4..20).contains(&x) && (11..14).contains(&y) && (-1..2).contains(&z);
        torso || arm
    };
    let (p, t) = voxel_surface(&filled, [-5, -1, -3], [21, 17, 3], h, 4);
    let mut s = Skeleton::with_root("Root");
    let hips = s
        .add_bone("mixamorig:Hips", Some(0), at([0.0, 0.15, 0.0]))
        .unwrap();
    let sp = s
        .add_bone("mixamorig:Spine", Some(hips), at([0.0, 0.35, 0.0]))
        .unwrap();
    let sp2 = s
        .add_bone("mixamorig:Spine2", Some(sp), at([0.0, 0.55, 0.0]))
        .unwrap();
    let neck = s
        .add_bone("mixamorig:Neck", Some(sp2), at([0.0, 0.78, 0.0]))
        .unwrap();
    s.add_bone("mixamorig:Head", Some(neck), at([0.0, 0.85, 0.0]))
        .unwrap();
    let sh = s
        .add_bone("mixamorig:LeftShoulder", Some(sp2), at([0.05, 0.62, 0.0]))
        .unwrap();
    let arm = s
        .add_bone("mixamorig:LeftArm", Some(sh), at([0.16, 0.62, 0.0]))
        .unwrap();
    let tw = s
        .add_bone("mixamorig:LeftArmTwist", Some(arm), at([0.42, 0.62, 0.0]))
        .unwrap();
    let fa = s
        .add_bone("mixamorig:LeftForeArm", Some(tw), at([0.65, 0.62, 0.0]))
        .unwrap();
    s.add_bone("mixamorig:LeftHand", Some(fa), at([0.95, 0.62, 0.0]))
        .unwrap();
    let ours = run(&p, &t, &s, &AutoWeightsOptions::default());
    let naive = nearest_bone_weights(&p, &s);
    let a0 = [0.16f32, 0.62, 0.0];
    let a1 = [0.65f32, 0.62, 0.0];
    // Shoulder region: rest points within 0.12 of the upper-arm root half.
    let mask: Vec<bool> = p
        .iter()
        .map(|q| {
            let (tt, d2) = meshforge::weights::skeleton_roles::seg_closest(a0, a1, *q);
            tt < 0.5 && d2.sqrt() < 0.12 && q[0] > 0.12
        })
        .collect();
    let mut rows = Vec::new();
    for deg in [90.0f32, 135.0] {
        let pose = pose_of(
            &s,
            &[("mixamorig:LeftArm", [0.0, 0.0, 1.0], deg.to_radians())],
        );
        let posed_axis = {
            let j = arm as usize;
            let k = fa as usize;
            (
                [pose[j][12], pose[j][13], pose[j][14]],
                [pose[k][12], pose[k][13], pose[k][14]],
            )
        };
        for (name, w) in [("ours", &ours), ("naive", &naive)] {
            let q = skin_lbs(&p, w, &s, &pose);
            let (mx, p95) = radial_excess(&p, &q, &mask, (a0, a1), posed_axis);
            let dv = volume(&q, &t) / volume(&p, &t) - 1.0;
            rows.push(Row {
                label: format!("arm up {deg:>3} {name}"),
                vals: vec![1000.0 * mx as f64, 1000.0 * p95 as f64, 100.0 * dv],
            });
        }
    }
    table(
        "T3 T-shape shoulder (torso box + arm, units m; balloon = outward excess around the upper arm)",
        &["max mm", "p95 mm", "dV%"],
        &rows,
    );
    // No torso bone on the forearm, no arm bone low on the torso.
    for (v, q) in p.iter().enumerate() {
        if q[0] > 0.5 {
            assert!(weight_of(&ours[v], sp2) + weight_of(&ours[v], sp) < 1e-3);
        }
        // The torso side wall under the armpit is nearer the shoulder joint
        // than the spine, so it attaches there (as in [BP07]) and heat decays
        // e-fold over ~the vertex-bone distance (0.1 m): some arm weight
        // 30 cm down is expected, none at the hips.
        if q[1] < 0.2 {
            assert!(
                weight_of(&ours[v], arm) < 1e-3,
                "v {v} at {q:?}: {:?}",
                ours[v]
            );
        }
        if q[1] < 0.3 {
            assert!(
                weight_of(&ours[v], arm) < 0.15,
                "v {v} at {q:?}: {:?}",
                ours[v]
            );
        }
    }
}

// ---------------------------------------------------------------- T5

#[test]
fn t5_robustness() {
    let s = chain_skeleton(&["BoneA", "BoneB", "BoneB_End"], &[0.0, 5.0, 10.0]);
    let (mut p, mut t) = cylinder(0.0, 10.0, 1.0, 16, 12);
    // Split seam: duplicate ring 3's vertices and use the copies in half the quads.
    let seg = 16u32;
    let base = p.len() as u32;
    for k in 0..seg {
        p.push(p[(3 * seg + k) as usize]);
    }
    for tri in t
        .iter_mut()
        .take((3 * seg * 2) as usize)
        .skip((2 * seg * 2) as usize)
    {
        for v in tri.iter_mut() {
            if *v >= 3 * seg && *v < 4 * seg {
                *v = base + (*v - 3 * seg);
            }
        }
    }
    // A hole: drop two quads.
    t.drain(100..104);
    // Zero-area and sliver triangles, a 3-face (fin) edge.
    t.push([0, 1, 1]);
    t.push([0, 1, 2]);
    let fin = p.len() as u32;
    p.push([2.0, 0.0, 3.0]);
    t.push([16, 17, fin]);
    // A floating eyeball-like shell, a garment tube, a far shell with no bone.
    for (x0, x1, r, off) in [
        (2.0f32, 2.5f32, 0.2f32, [0.0, 3.0, 0.0]),
        (3.0, 7.0, 1.1, [0.0; 3]),
        (50.0, 51.0, 0.5, [0.0; 3]),
    ] {
        let (q, u) = cylinder(x0, x1, r, 8, 4);
        let o = p.len() as u32;
        p.extend(
            q.iter()
                .map(|v| [v[0] + off[0], v[1] + off[1], v[2] + off[2]]),
        );
        t.extend(u.iter().map(|tri| tri.map(|i| i + o)));
    }
    // An unreferenced vertex.
    p.push([1.0, 1.0, 1.0]);
    let idx = flat(&t);
    let mesh = TriMeshRef::new(&p, &idx);
    let a = auto_weights_with(&mesh, &s, &AutoWeightsOptions::default()).unwrap();
    let b = auto_weights_with(&mesh, &s, &AutoWeightsOptions::default()).unwrap();
    check_rows(&a.weights, s.len());
    assert_eq!(a.weights, b.weights, "not deterministic");
    for k in 0..seg as usize {
        assert_eq!(
            a.weights[3 * seg as usize + k],
            a.weights[base as usize + k],
            "seam split"
        );
    }
    assert!(a.report.shells.len() >= 4);
    // 8 influences.
    let o8 = auto_weights_with(
        &mesh,
        &s,
        &AutoWeightsOptions {
            max_influences: 8,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(o8.weights8.as_ref().unwrap().len(), p.len());

    // Errors and the never-panic wrapper.
    let mut bad = p.clone();
    bad[5][1] = f32::NAN;
    let m = TriMeshRef::new(&bad, &idx);
    assert!(matches!(
        auto_weights_with(&m, &s, &AutoWeightsOptions::default()),
        Err(WeightsError::NonFinitePosition(5))
    ));
    let w = auto_weights(&m, &s);
    assert_eq!(w.len(), bad.len());
    let oob = [0u32, 1, 9999];
    assert_eq!(auto_weights(&TriMeshRef::new(&p, &oob), &s).len(), p.len());
    assert_eq!(auto_weights(&TriMeshRef::new(&p, &[]), &s).len(), p.len());
    assert!(auto_weights(&TriMeshRef::new(&[], &[]), &s).is_empty());
    let root_only = Skeleton::with_root("Root");
    assert!(matches!(
        auto_weights_with(&mesh, &root_only, &AutoWeightsOptions::default()),
        Err(WeightsError::NoDeformingJoints)
    ));
    let w = auto_weights(&mesh, &root_only);
    assert!(w.iter().all(|r| r.1[0] == 1.0));
    assert!(matches!(
        auto_weights_with(
            &mesh,
            &s,
            &AutoWeightsOptions {
                joint_roles: Some(vec![]),
                ..Default::default()
            }
        ),
        Err(WeightsError::JointRoleCount { .. })
    ));
}

/// More than 256 joints: u16 indices pass through.
#[test]
fn many_joints() {
    let n = 300;
    let names: Vec<String> = (0..n).map(|i| format!("Bone{i}")).collect();
    let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    let xs: Vec<f32> = (0..n).map(|i| i as f32 * 0.1).collect();
    let s = chain_skeleton(&refs, &xs);
    let (p, t) = cylinder(0.0, 30.0, 0.3, 8, 301);
    let w = run(&p, &t, &s, &AutoWeightsOptions::default());
    assert!(w.iter().any(|r| r.0[0] > 256));
}

#[cfg(feature = "rayon")]
#[test]
fn rayon_matches_single_thread() {
    let b = cc0_body("phone");
    let idx = flat(&b.tris);
    let mesh = TriMeshRef::new(&b.positions, &idx);
    let par = auto_weights(&mesh, &b.skel);
    let one = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap()
        .install(|| auto_weights(&mesh, &b.skel));
    assert_eq!(par, one);
}
