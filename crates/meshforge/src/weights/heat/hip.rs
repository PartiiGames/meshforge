//! Hip crease pass (design §16): the upper legs' weight stops at the groin
//! crease, so the lower belly stays with the pelvis when the thigh flexes
//! (hlab's squat report, 2026-11-29).
//!
//! Why a pass and not the heat solve: the lower belly is 12–14 cm from the
//! nearest torso bone (the spine runs down the back half of the body) while
//! the thighs are 6–8 cm from theirs. Under [BP07]'s `H = 1/d²` the belly
//! is pinned about four times more weakly than the thighs, so the legs' heat
//! diffuses up to the navel: 0.65–0.75 leg weight on the lower belly of
//! every hlab body, where MakeHuman's artist weights have 0.02–0.06. An
//! attachment change does not fix it: pelvis bones from `Hips` to each hip
//! joint, with the pelvis side of the joint given to the pelvis alone, only
//! took it to 0.45–0.5. A larger `c` or a bone-relative `d` would change
//! every other joint.
//!
//! The rule, per upper leg (hip joint `J`, unit axis `u` to the knee,
//! length `L`):
//! - `s = (p − J)·u / L` is the axial position down the thigh;
//! - `m ≥ 0` is the offset from the axis towards the other hip joint
//!   (medial), in lengths `L`;
//! - `f ≥ 0` is the cosine between that offset and the front (+Z, the glTF
//!   facing used by the shoulder pass too).
//!
//! The crease coordinate is `c = s − K·m·f`. On the front the crease runs
//! down towards the pubis, as the inguinal fold does. Behind, it stays
//! level, so the buttock follows the thigh. The leg's total weight (the
//! upper leg, its twist joints and everything below them) is capped by
//! `smoothstep((c − S0) / (S1 − S0))`, and the excess goes to the hips
//! joint. Spreading it over the row's torso joints instead puts spine weight
//! on the front of the pelvis, which then pinches into the hip crease when
//! the spine flexes (hlab's `jump` clip). With `spine_spread` (design §20)
//! the excess goes to the spine chain by height instead: the pelvis below
//! the `Hips`|`Spine` blend still goes to the hips joint alone, and the
//! belly above it to the spine joint at its height, so a bow no longer
//! leaves the belly behind on `Hips` (hlab's tee report). The cap and the heat weights are
//! both continuous, so their minimum is too: no smoothing is needed. In
//! fact, smoothing pulls leg weight back up the belly and folds more
//! triangles in a squat.
//!
//! Rows with `c ≥ S1` or more than `R_MAX` lengths off the thigh axis are
//! never read, so the knee, the shin, the arms and the hands keep their
//! heat weights bit for bit.

use super::spine::SpineChain;
use super::{set_row, smoothstep};
use crate::math::{dot, length, scale, sub, Point3};
use crate::skin::{Influence, Skeleton, SkinWeights};
use crate::weights::api::JointRole;
use crate::weights::skeleton_roles::{base_name, Rig};

/// Cap ramp start (no leg weight), in upper-leg lengths along the thigh
/// from the hip joint (negative: above it).
const S0: f32 = -0.2;
/// Cap ramp end (no cap), in upper-leg lengths.
const S1: f32 = 0.3;
/// Slope of the crease on the front: a medial offset of one upper-leg
/// length, straight in front, lowers the crease by `K` lengths. Fitted on
/// hlab's game bodies against MakeHuman's weights: at 1.0 the pubic band
/// keeps 0.27 leg weight (MakeHuman's 0.19–0.20) and the lower belly 0.01–
/// 0.02 (MakeHuman's 0.04–0.05); 0.8 leaves 0.38 on the pubic band; 1.5
/// folds more triangles in the crease.
const K: f32 = 1.0;
/// Rows farther than this (upper-leg lengths) from the thigh axis are never
/// touched.
const R_MAX: f32 = 0.8;

struct Leg {
    hip: Point3,
    axis: [f32; 3],
    len: f32,
    medial: [f32; 3],
    /// Joints at or below this upper leg.
    member: Vec<bool>,
}

/// The hips joint and its two upper legs, or `None` for a rig without them.
fn legs(rig: &Rig, skel: &Skeleton) -> Option<(u16, [Leg; 2])> {
    let n = skel.len();
    let hips = (0..n).find(|&j| {
        rig.roles[j] == JointRole::Deform
            && matches!(
                base_name(&skel.bones[j].name).to_ascii_lowercase().as_str(),
                "hips" | "pelvis"
            )
    })?;
    let hips_end = rig.bones.iter().find(|b| b.joint as usize == hips)?.b;
    // Deforming children of the hips other than the one its segment runs
    // to (the spine). Each must own a segment that runs downwards.
    let kids: Vec<usize> = (0..n)
        .filter(|&c| {
            skel.bones[c].parent == Some(hips as u16)
                && rig.roles[c] == JointRole::Deform
                && rig.pos[c] != hips_end
        })
        .collect();
    if kids.len() != 2 {
        return None;
    }
    let mk = |c: usize, other: usize| -> Option<Leg> {
        let b = rig.bones.iter().find(|b| b.joint as usize == c)?;
        let len = b.len();
        if len <= 0.0 {
            return None;
        }
        let axis = scale(sub(b.b, b.a), 1.0 / len);
        if axis[1] > -0.5 {
            return None;
        }
        let across = sub(rig.pos[other], b.a);
        let la = length(across);
        if la <= 0.0 {
            return None;
        }
        let member = (0..n)
            .map(|j| {
                let mut x = Some(j);
                while let Some(y) = x {
                    if y == c {
                        return true;
                    }
                    x = skel.bones[y].parent.map(|p| p as usize).filter(|&p| p < n);
                }
                false
            })
            .collect();
        Some(Leg {
            hip: b.a,
            axis,
            len,
            medial: scale(across, 1.0 / la),
            member,
        })
    };
    Some((hips as u16, [mk(kids[0], kids[1])?, mk(kids[1], kids[0])?]))
}

/// Leg weight cap of `p` for `leg`, or `None` where there is none.
fn cap(p: Point3, leg: &Leg) -> Option<f32> {
    let d = sub(p, leg.hip);
    let a = dot(d, leg.axis);
    let r = sub(d, scale(leg.axis, a));
    let rl = length(r);
    if rl > R_MAX * leg.len {
        return None;
    }
    let m = dot(r, leg.medial).max(0.0) / leg.len;
    let f = if rl > 0.0 { (r[2] / rl).max(0.0) } else { 0.0 };
    let c = a / leg.len - K * m * f;
    (c < S1).then(|| smoothstep((c - S0) / (S1 - S0)))
}

/// Caps the legs' weight above the groin crease (see the module docs).
/// The excess goes to the hips joint, or with `spread` to the spine chain
/// by height (design §20). Returns the rows changed.
pub(super) fn hip_crease_pass(
    w: &mut SkinWeights,
    pos: &[Point3],
    rig: &Rig,
    skel: &Skeleton,
    spread: Option<&SpineChain>,
) -> Vec<bool> {
    let mut changed = vec![false; w.len()];
    let Some((hips, legs)) = legs(rig, skel) else {
        return changed;
    };
    // the spread only on a chain that starts at this hips joint
    let spread = spread.filter(|c| c.contains(hips));
    let mut buf: Vec<Influence> = Vec::with_capacity(9);
    for v in 0..w.len().min(pos.len()) {
        let row = w.get(v);
        let mut keep = [1.0f32; 2];
        let mut excess = 0.0f32;
        for (i, leg) in legs.iter().enumerate() {
            let g: f32 = row
                .iter()
                .filter(|x| leg.member[x.bone as usize])
                .map(|x| x.weight)
                .sum();
            if g <= 0.0 {
                continue;
            }
            let Some(c) = cap(pos[v], leg) else { continue };
            if g > c {
                keep[i] = c / g;
                excess += g - c;
            }
        }
        if excess <= 0.0 {
            continue;
        }
        buf.clear();
        for x in row {
            let mut y = *x;
            if let Some(i) = legs.iter().position(|l| l.member[y.bone as usize]) {
                y.weight *= keep[i];
            }
            buf.push(y);
        }
        match spread {
            Some(c) => c.push(pos[v], excess, &mut buf),
            None => buf.push(Influence {
                bone: hips,
                weight: excess,
            }),
        }
        set_row(w, v, &buf);
        changed[v] = true;
    }
    changed
}
