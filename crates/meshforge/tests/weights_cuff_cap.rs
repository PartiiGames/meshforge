//! The sleeve-cuff cap on the transfer path (`TransferOptions::cuff_cap`,
//! `TransferOptions::for_garments`, design §15) on a synthetic arm: a
//! cylinder from the shoulder to the fingers with a forearm twist joint,
//! a hand and one finger chain, a loose sleeve ending just past the wrist
//! and a glove over the hand. Synthetic shapes only (no body, so the
//! clothing rule does not apply); nothing is rendered or exported.

mod common;
#[path = "support/xfer.rs"]
mod xfer;

use common::chain_skeleton;
use meshforge::weights::{
    transfer_weights_with, CuffCap, Influences4, JointRole, PartMode, PartRule, PartSelector,
    SkinnedMeshRef, TransferOptions, TriMeshRef, WeightsError,
};
use meshforge::Skeleton;
use xfer::*;

const R: f32 = 0.03;
const NV: u32 = 24;
// Joints: 0 Root, 1 LeftArm, 2 LeftForeArm, 3 LeftForeArmTwist, 4 LeftHand,
// 5-7 LeftHandMiddle1-3.
const ELBOW: f32 = 0.3;
const TWIST: f32 = 0.42;
const WRIST: f32 = 0.55;
const HAND: [u16; 4] = [4, 5, 6, 7];

fn skel() -> Skeleton {
    chain_skeleton(
        &[
            "LeftArm",
            "LeftForeArm",
            "LeftForeArmTwist",
            "LeftHand",
            "LeftHandMiddle1",
            "LeftHandMiddle2",
            "LeftHandMiddle3",
        ],
        &[0.0, ELBOW, TWIST, WRIST, 0.63, 0.67, 0.70],
    )
}

/// The arm (x in [0, 0.75], capped) and its weights: upper arm, forearm →
/// twist ramp, twist → hand over the wrist (0.5 to 0.6), hand → finger.
fn arm() -> (Soup, Vec<Influences4>) {
    let mut s = Soup::default();
    let nu = 75;
    let idx = surface(&mut s, nu, NV, false, false, |u, v| {
        [0.75 * u, R * v.cos(), R * v.sin()]
    });
    cap(&mut s, &idx, 0, NV, [0.0, 0.0, 0.0], false);
    cap(&mut s, &idx, nu, NV, [0.75, 0.0, 0.0], true);
    let w =
        s.p.iter()
            .map(|p| {
                let x = p[0];
                if x < 0.35 {
                    two(1, 2, smoothstep(ELBOW - 0.05, ELBOW + 0.05, x))
                } else if x < 0.5 {
                    two(2, 3, smoothstep(0.35, 0.5, x))
                } else if x < 0.62 {
                    two(3, 4, smoothstep(0.5, 0.6, x))
                } else {
                    two(4, 5, smoothstep(0.62, 0.68, x))
                }
            })
            .collect();
    (s, w)
}

/// A tube of radius `r` from `x0` to `x1`, open ends.
fn tube(x0: f32, x1: f32, r: f32, nu: u32) -> Soup {
    let mut s = Soup::default();
    let _ = surface(&mut s, nu, NV, false, false, |u, v| {
        [x0 + (x1 - x0) * u, r * v.cos(), r * v.sin()]
    });
    s
}

/// Sleeve (10 mm off the arm, ending 2 cm past the wrist) then a glove
/// (5 mm off, over the hand from 0.64): one destination, two shells.
fn clothes() -> (Soup, std::ops::Range<usize>) {
    let mut s = tube(0.2, WRIST + 0.02, R + 0.01, 40);
    let g0 = s.p.len();
    s.append(&tube(0.64, 0.74, R + 0.005, 10));
    let g = g0..s.p.len();
    (s, g)
}

fn cap_opts(skel: &Skeleton, share: f32) -> TransferOptions {
    TransferOptions {
        cuff_cap: Some(CuffCap {
            skeleton: skel.clone(),
            joint_roles: None,
            max_hand_share: share,
        }),
        ..Default::default()
    }
}

fn share(r: &Influences4, js: &[u16]) -> f32 {
    (0..4)
        .filter(|&k| js.contains(&r.0[k]))
        .map(|k| r.1[k])
        .sum()
}

fn weight(r: &Influences4, j: u16) -> f32 {
    (0..4).filter(|&k| r.0[k] == j).map(|k| r.1[k]).sum()
}

fn run(a: &Soup, w: &[Influences4], d: &Soup, o: &TransferOptions) -> Vec<Influences4> {
    let src = SkinnedMeshRef {
        mesh: TriMeshRef::new(&a.p, &a.i),
        weights: w,
    };
    let out = transfer_weights_with(&src, &TriMeshRef::new(&d.p, &d.i), o)
        .unwrap()
        .weights;
    assert_rows_valid(&out, "cuff");
    out
}

/// Forearm roll of 90°: 0.7 on the twist joint, the rest on the hand.
fn twist_pose() -> Vec<Xf> {
    let x = [1.0, 0.0, 0.0];
    let mut xf = vec![Xf::ID; 8];
    xf[3] = Xf::rot(x, 63.0, [TWIST, 0.0, 0.0]);
    for f in &mut xf[4..8] {
        *f = Xf::rot(x, 90.0, [WRIST, 0.0, 0.0]);
    }
    xf
}

#[test]
fn cuff_cap_caps_the_cuff_and_spares_the_glove() {
    let (a, w) = arm();
    let (d, glove) = clothes();
    let sk = skel();
    let plain = run(&a, &w, &d, &TransferOptions::default());
    let capped = run(&a, &w, &d, &cap_opts(&sk, 0.45));
    let sleeve = 0..glove.start;
    let mx = |rows: &[Influences4]| {
        sleeve
            .clone()
            .map(|v| share(&rows[v], &HAND))
            .fold(0f32, f32::max)
    };
    let (m0, m1) = (mx(&plain), mx(&capped));
    eprintln!("cuff hand share: plain {m0:.3}, capped {m1:.3}");
    assert!(
        m0 > 0.6,
        "precondition: the plain cuff takes hand weight ({m0})"
    );
    assert!(m1 <= 0.45 + 1e-3, "capped cuff hand share {m1}");
    // The excess went to the hand's parent, the twist joint.
    for v in sleeve.clone() {
        let (p, c) = (&plain[v], &capped[v]);
        let moved = share(p, &HAND) - share(c, &HAND);
        if moved > 1e-3 {
            let gain = weight(c, 3) - weight(p, 3);
            assert!(
                (gain - moved).abs() < 0.02,
                "v{v}: moved {moved}, twist +{gain}"
            );
        }
        // Rows the cap does not reach are unchanged.
        if share(p, &HAND) <= 0.45 {
            assert_eq!(p, c, "v{v} changed below the cap");
        }
    }
    // The glove (past 1.3 forearm lengths from the elbow) follows the hand.
    for v in glove.clone() {
        if d.p[v][0] > ELBOW + 1.3 * (WRIST - ELBOW) + 1e-3 {
            assert_eq!(plain[v], capped[v], "glove vertex {v} changed");
        }
    }
    let gmin = glove
        .clone()
        .map(|v| share(&capped[v], &HAND))
        .fold(1f32, f32::min);
    assert!(gmin > 0.9, "the glove keeps the hand: {gmin}");
    // Under a forearm roll the cuff (past x = 0.5) stretches less.
    let xf = twist_pose();
    let s_idx: Vec<u32> =
        d.i.chunks_exact(3)
            .filter(|t| {
                t.iter()
                    .all(|&v| (v as usize) < glove.start && d.p[v as usize][0] > 0.5)
            })
            .flatten()
            .copied()
            .collect();
    let st = |rows: &[Influences4]| max_edge_stretch(&d.p, &lbs(&d.p, rows, &xf), &s_idx);
    let (s0, s1) = (st(&plain), st(&capped));
    eprintln!("cuff edge stretch under a 90° roll: plain {s0:.3}, capped {s1:.3}");
    assert!(s1 < s0, "capped {s1} vs plain {s0}");
}

#[test]
fn cuff_cap_off_is_the_plain_transfer() {
    let (a, w) = arm();
    let (d, _) = clothes();
    let plain = run(&a, &w, &d, &TransferOptions::default());
    // A cap of 1 is off.
    assert_eq!(plain, run(&a, &w, &d, &cap_opts(&skel(), 1.0)));
    // A skeleton without finger chains has no hand to cap.
    let no_fingers = chain_skeleton(
        &["LeftArm", "LeftForeArm", "LeftForeArmTwist", "LeftHand"],
        &[0.0, ELBOW, TWIST, WRIST],
    );
    assert_eq!(plain, run(&a, &w, &d, &cap_opts(&no_fingers, 0.45)));
    assert_eq!(TransferOptions::default().cuff_cap, None);
}

#[test]
fn cuff_cap_leaves_rigid_parts_alone() {
    let (a, w) = arm();
    let (d, glove) = clothes();
    let sk = skel();
    // A bracer-like rule: the last sleeve rings bound to the hand.
    let ring = (glove.start - 3 * NV as usize) as u32..glove.start as u32;
    let mut o = cap_opts(&sk, 0.45);
    o.parts = vec![PartRule {
        select: PartSelector::VertexRange(ring.clone()),
        mode: PartMode::RigidTo(4),
    }];
    let out = run(&a, &w, &d, &o);
    for v in ring {
        assert_eq!(out[v as usize].0[0], 4);
        assert!((out[v as usize].1[0] - 1.0).abs() < 1e-6);
    }
}

#[test]
fn cuff_cap_checks_its_roles() {
    let (a, w) = arm();
    let (d, _) = clothes();
    let mut o = cap_opts(&skel(), 0.45);
    o.cuff_cap.as_mut().unwrap().joint_roles = Some(vec![JointRole::Deform; 3]);
    let src = SkinnedMeshRef {
        mesh: TriMeshRef::new(&a.p, &a.i),
        weights: &w,
    };
    let e = transfer_weights_with(&src, &TriMeshRef::new(&d.p, &d.i), &o).unwrap_err();
    assert!(
        matches!(
            e,
            WeightsError::JointRoleCount {
                roles: 3,
                joints: 8
            }
        ),
        "{e:?}"
    );
}

#[test]
fn for_garments_preset() {
    let mut sk = skel();
    let hair = sk
        .add_bone("hair_01", Some(0), common::at([0.0, 0.2, 0.0]))
        .unwrap();
    let o = TransferOptions::for_garments(&sk);
    assert_eq!(o.loose_blend, 1.0);
    assert_eq!(o.exclude_joints, vec![hair]);
    let c = o.cuff_cap.as_ref().unwrap();
    assert_eq!((c.max_hand_share, c.joint_roles.is_none()), (0.45, true));
    assert_eq!(c.skeleton, sk);
    // Everything else is the default.
    let d = TransferOptions::default();
    assert_eq!(
        TransferOptions {
            loose_blend: 1.0,
            exclude_joints: vec![hair],
            cuff_cap: o.cuff_cap.clone(),
            ..d
        },
        o
    );
    // And it caps the cuff.
    let (a, w) = arm();
    let (dst, glove) = clothes();
    let out = run(&a, &w, &dst, &TransferOptions::for_garments(&skel()));
    let m = (0..glove.start)
        .map(|v| share(&out[v], &HAND))
        .fold(0f32, f32::max);
    assert!(m <= 0.45 + 1e-3, "{m}");
}
