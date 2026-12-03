//! Clavicle sternum pass (design §18): the shoulder girdle's weight stays
//! off the sternum, the upper chest's midline and the pectorals, so the
//! chest follows the spine when the shoulders move (hlab's chest fold-over
//! report, 2026-11-29).
//!
//! Why a pass and not the heat solve: the clavicle joints sit at the
//! sternal notch, while the spine's top segment (the clavicles' parent,
//! `Spine2` / `UpperChest`, up to the neck) runs down the back half of the
//! body. The sternum is 8–9 cm from the clavicle heads and 12–13 cm from
//! the spine, so under [BP07]'s `H = 1/d²` the clavicles take the whole
//! upper chest: 0.8–1.0 girdle weight on the sternum and the upper chest,
//! still 0.4–0.6 on the pectorals 16–20 cm below the notch, and none on the
//! spine's top joint, on every hlab body. MakeHuman's artist weights give
//! the girdle (the clavicle, the upper arm and everything below it) about
//! 0.1–0.2 at the notch, rising to 0.9 at the shoulder along the clavicle
//! line, and nothing from about 10 cm below it.
//!
//! The rule, per shoulder (clavicle head `C` at the notch, unit axis `u` to
//! the upper arm joint, length `L`; upper arm segment to the elbow, length
//! `La`):
//! - `s = (p − C)·u / L` is the position along the clavicle (0 at the
//!   notch, 1 at the shoulder joint, negative across the midline), `sh` the
//!   same measured in the floor plane (so the limits below sit at the
//!   shoulder joint's side at every height);
//! - `r` is the offset of `p` from the clavicle's axis, `drop = max(0, −r_y)
//!   / L` how far below the clavicle `p` lies and `f` the cosine between `r`
//!   and the front (+Z, the glTF facing used by the shoulder pass too),
//!   read in the floor plane from `FH0`..`FH1` below the clavicle (§20.7);
//! - `a` is the distance from `p` to the upper arm's segment, in `La`.
//!
//! The girdle's total weight is capped at `1 − g·(1 − m(s)·d(drop))`, where
//! `m = MX·smoothstep((s − M0) / (M1 − M0))` is the ramp along the clavicle
//! (with a ceiling `MX` < 1: the gate is full only well inside the shoulder) and
//! `d = 1 − smoothstep((drop − D0) / (D1 − D0))` empties the chest below
//! it. The gate `g` confines the pass to the front of the chest: it fades in
//! with `f` (the trapezius, the top of the shoulder and the back keep the
//! heat result), out towards the shoulder joint at the clavicle's level
//! (the shoulder cap), out at the shoulder joint's side at any height, out
//! near the upper arm (`a`: the arm keeps its weights), out below the chest
//! (the waist beside the elbows) and out above the neck's base. The girdle's joints keep their
//! proportions; the excess goes to the clavicle's parent, the spine's top
//! joint (with `spine_spread`, design §20: to the spine chain by height, so
//! the lower chest goes to `Chest` and `Spine2` as MakeHuman's does), and
//! the neck keeps its weight. With `spine_spread` the girdle is also capped
//! beside the neck's base ([`neck_cap`], §20.2), and that share goes to the
//! neck. The far clavicle (across the
//! midline, `m = 0`) is removed from the whole front of the chest: in a
//! pose that moves both shoulders, rows that mix the two tear.
//!
//! The cap meets the heat weights in a kink (their minimum), steep enough
//! under linear blending to fold the skin, so the rows it changed are
//! smoothed with the cotan Laplacian: the mask grown by a fixed radius and
//! held to the pass's region, with a step count that gives every tier the
//! same smoothing radius. Last, a continuous top-`k` ([`soft_top_k`]) on
//! those rows and on the trunk band below the chest ([`trunk_band`]) keeps
//! the output's top-`k` cut from making the girdle's or a spine joint's
//! share jump between neighbouring rows.
//!
//! Rows outside the region and the band, and rows with any hand or finger
//! weight and the rings around them (see `protected_rows`), are never
//! written, so the arms, the hands, the fingers, the head and the legs keep
//! their weights bit for bit.

use super::spine::SpineChain;
use super::{set_row, smoothstep};
use crate::math::{dot, length, scale, sub, Point3};
use crate::skin::{Influence, Skeleton, SkinWeights};
use crate::weights::post::smooth;
use crate::weights::skeleton_roles::{seg_closest, Rig};
use crate::weights::sparse::SymCsc;

/// Ramp along the clavicle (clavicle lengths from the notch): no girdle
/// weight in front at `M0`, no cap from the midline at `M1`. Fitted on
/// hlab's game bodies against MakeHuman's weights along the clavicle line
/// (girdle 0.20 / 0.47 / 0.67 / 0.93 at 2 / 6 / 10 / 18 cm from the
/// midline on the hero man, 0.60 at 6 cm on the hero woman; this ramp
/// gives 0.15 / 0.49 / 0.83 / 1 and 0.60).
const M0: f32 = -0.25;
const M1: f32 = 0.7;
/// Depth below the clavicle (clavicle lengths): the cap starts at `D0` and
/// the chest keeps no girdle weight from `D1` (MakeHuman's: 0.84 / 0.30 /
/// 0.13 / 0.05 of the clavicle line's share at 4 / 8 / 10 / 12 cm below).
const D0: f32 = 0.1;
const D1: f32 = 0.7;
/// Front gate: the cosine of the offset to the front over which the pass
/// fades in (behind and above the clavicle it is off).
const F0: f32 = -0.1;
const F1: f32 = 0.4;
/// Front read in the floor plane (design §20.7): from `FH0` to `FH1`
/// clavicle lengths below the clavicle, where the offset to the clavicle
/// points down and its cosine to the front shrinks even on the front of
/// the trunk.
const FH0: f32 = 0.7;
const FH1: f32 = 1.1;
/// The floor-plane read's reach from the midline (design §20.10), in the
/// shoulders' half span: full to `FHX`, gone at `FHX` + 0.2.
const FHX: f32 = 0.3;
/// The floor-plane read's top (design §20.10): it fades out over the last
/// `FHT` clavicle lengths below the clavicles' parent joint and is gone at
/// its height, so it acts only on the belly below the chest.
const FHT: f32 = 0.2;
/// Fade towards the shoulder cap (clavicle lengths, floor plane): full up
/// to `S0`, off from `S1`, at the clavicle's level; this fade itself fades
/// out with depth from `L0` to `L1` clavicle lengths below the clavicle,
/// where the chest wall under the armpit is no longer shoulder.
const S0: f32 = 0.6;
const S1: f32 = 1.1;
const L0: f32 = 0.3;
const L1: f32 = 0.9;
/// Side limit (clavicle lengths, floor plane) at every height: the pass
/// fades out from `X0` and never reads a row from `X1`, the shoulder joint's
/// side (the deltoid, the arm and the hand lie beyond).
const X0: f32 = 0.8;
const X1: f32 = 1.0;
/// Across the midline (clavicle lengths, floor plane): the far clavicle is
/// removed from the whole front, but the smoothing stops at `-N1` (the
/// other shoulder).
const N1: f32 = 0.9;
/// Depth fade (clavicle lengths below the clavicle): full down to `B0`, off
/// from `B1` (the waist beside the elbows).
const B0: f32 = 1.5;
const B1: f32 = 2.0;
/// Height limit (clavicle lengths above the clavicle): the cap fades out
/// from `U0` and is off from `U1`, well above the base of the neck (a limit
/// lower down makes an edge that folds when the head bends: 169° on hlab's
/// report body); the smoothing region ends at `U0`. Only a coarse tier has
/// girdle weight up there (hlab's crowd: on the chin).
const U0: f32 = 0.8;
const U1: f32 = 1.2;
/// Fade near the upper arm (upper-arm lengths from its segment): off within
/// `A0`, full from `A1` (the arm's skin lies within about 0.2).
const A0: f32 = 0.2;
const A1: f32 = 0.35;
/// Ceiling of the ramp `m` (design §18.4): where the gate is full, the
/// girdle keeps at most `MX` of a row even at the ramp's top. The hero
/// woman's upper chest 6 cm from the midline at the clavicle's level held
/// 0.74 without it (MakeHuman: 0.60), and her top's collar, which copies
/// that row, folded 65° in the reach pose.
const MX: f32 = 0.7;
/// The trunk band's edges (clavicle lengths over the clavicles, and a
/// share of the shoulders' half span): see [`trunk_band`].
const TT: f32 = 0.3;
const TX1: f32 = 0.9;
/// Smoothing radii in clavicle lengths: the mask grows by `RING_R` (held to
/// the pass's region) and `n = 2·(SMOOTH_R·L/ē)²` Jacobi steps of λ = 0.5
/// spread over about `SMOOTH_R` for a mean edge `ē`, so every tier gets the
/// same physical smoothing (hlab's game tier: 2 rings and 5–9 steps; the
/// full tier: 3–4 rings and 14–24 steps).
const RING_R: f32 = 0.24;
/// Neck base cap (design §20.2), in clavicle lengths: the girdle keeps
/// nothing within `NR0` of the neck joint (horizontally) and is not capped
/// from `NR1`; the cap fades in from `NQ0` to `NQ1` over the clavicle head.
const NR0: f32 = 0.35;
const NR1: f32 = 0.8;
const NQ0: f32 = 0.1;
const NQ1: f32 = 0.35;
/// The neck base cap fades out from `NT0` to `NT1` clavicle lengths over
/// the neck joint (the crew collar sits at +0.25 on hlab's man).
const NT0: f32 = 0.3;
const NT1: f32 = 0.5;
/// Neck base cap floor (design §20.4): the cap never takes a row's girdle
/// share under this (MakeHuman keeps 0.24 at 2 cm under the neck joint).
const NK: f32 = 0.15;
/// Back cap (design §20.5), see [`back_cap`]. The side fade `BX0..BX1`
/// ends at the shoulder joint: wider fades reach the arm's root and crease
/// the back in shoulders-back poses (§20.7).
const BZ: f32 = 0.3;
const BX0: f32 = 0.6;
const BX1: f32 = 1.0;
const BD0: f32 = 1.0;
const BD1: f32 = 1.5;
const BU0: f32 = 0.0;
const BU1: f32 = 0.2;
/// Arm-root boundary on the back (design §20.9): on rows near the trunk's
/// back surface (within `AD0`..`AD1` clavicle lengths in front of it, the
/// back at the same height near the midline), from `AU` clavicle lengths
/// over the arm joint down to the back cap's `BD0`..`BD1` under the
/// clavicle head, the upper arm's own share is held to `AC` up to `AX0` of
/// the shoulders' half span, rising to no cap at `AX1` (MakeHuman's arm
/// stops at 0.8–0.9 and ramps to 0.7–0.9 by 1.1). What it takes goes to
/// the clavicles' parent (`UpperChest`), as MakeHuman's does.
const AD0: f32 = 0.2;
const AD1: f32 = 0.4;
const AU: f32 = 0.2;
const AC: f32 = 0.1;
const AX0: f32 = 0.8;
const AX1: f32 = 1.1;
const SMOOTH_R: f32 = 0.27;

struct Girdle {
    spine: u16,
    /// The height of the clavicles' parent joint (`spine`).
    spine_y: f32,
    c: Point3,
    u: [f32; 3],
    l: f32,
    /// The clavicle's direction and length in the floor plane (x, z).
    uh: [f32; 2],
    lh: f32,
    arm: (Point3, Point3),
    la: f32,
    /// The clavicle and every joint below it.
    member: Vec<bool>,
    /// The upper arm: the arm joint and the joints below it that are not
    /// the elbow or below it (its twist joints).
    upper: Vec<bool>,
    /// The neck joint (the clavicles' parent's child towards the head) and
    /// its bind position.
    neck: Option<(u16, Point3)>,
}

/// Neck base cap (design §20.2): girdle cap at `p` by the horizontal
/// distance from the neck joint (`NR0`..`NR1` clavicle lengths: nothing
/// kept to no cap), fading in with the height over the clavicle head
/// (`NQ0`..`NQ1`), or `None` where there is none.
fn neck_cap(p: Point3, gd: &Girdle) -> Option<f32> {
    let (_, np) = gd.neck?;
    let (r0, r1, q0, q1) = (NR0, NR1, NQ0, NQ1);
    let q = (p[1] - gd.c[1]) / gd.l;
    let up = smoothstep((q - q0) / (q1 - q0));
    if up <= 0.0 {
        return None;
    }
    // and fades out over the neck (`NT0`..`NT1` over the neck joint), so
    // the head's rows are never read
    let top = 1.0 - smoothstep(((p[1] - np[1]) / gd.l - NT0) / (NT1 - NT0));
    if top <= 0.0 {
        return None;
    }
    let rho = ((p[0] - np[0]).powi(2) + (p[2] - np[2]).powi(2)).sqrt() / gd.l;
    let side = smoothstep((rho - r0) / (r1 - r0));
    if side >= 1.0 {
        return None;
    }
    Some(1.0 - up * top * (1.0 - side) * (1.0 - NK))
}

/// Back cap (design §20.5): girdle cap at `p` on the back beside the spine,
/// or `None` where there is none. Behind the neck joint (fading in over
/// `BZ` clavicle lengths), within `BX0`..`BX1` of the shoulders' half span
/// from the midline (nothing kept to no cap), from the clavicle head's
/// height down to `BD0`..`BD1` clavicle lengths under it, and fading out
/// over the neck base (`BU0`..`BU1` over the clavicle head), where the neck
/// base cap takes over.
fn back_cap(p: Point3, gd: &Girdle) -> Option<f32> {
    let (_, np) = gd.neck?;
    let hx = (gd.arm.0[0] - np[0]).abs();
    if hx <= 0.0 {
        return None;
    }
    let back = smoothstep((np[2] - p[2]) / gd.l / BZ);
    if back <= 0.0 {
        return None;
    }
    let side = smoothstep(((p[0] - np[0]).abs() / hx - BX0) / (BX1 - BX0));
    if side >= 1.0 {
        return None;
    }
    let below = (gd.c[1] - p[1]) / gd.l;
    let low = 1.0 - smoothstep((below - BD0) / (BD1 - BD0));
    let top = 1.0 - smoothstep((-below - BU0) / (BU1 - BU0));
    let g = back * (1.0 - side) * low * top;
    if g <= 0.0 {
        return None;
    }
    Some(1.0 - g)
}

/// Girdle weight cap at `p` and whether `p` is in the smoothing region, or
/// `None` where the pass is off. Without `floor`, the floor-plane read
/// (§20.7) is left out.
fn cap(p: Point3, gd: &Girdle, floor: bool) -> Option<(f32, bool)> {
    let d = sub(p, gd.c);
    let a = dot(d, gd.u);
    let s = a / gd.l;
    let sh = (d[0] * gd.uh[0] + d[2] * gd.uh[1]) / gd.lh;
    if sh >= X1 {
        return None;
    }
    let r = sub(d, scale(gd.u, a));
    let rl = length(r);
    if rl <= 0.0 {
        return None;
    }
    // The floor-plane read (§20.7, §20.10): only in front (`fh` > 0, so
    // rows behind the clavicle keep their 3D cosine), below the chest
    // (`FH0`..`FH1`) and near the midline (fading out from `FHX` to
    // `FHX` + 0.2 of the shoulders' half span, away from the arm's root),
    // gone at the height of the clavicles' parent joint (`FHT`).
    let mut deep = smoothstep(((-r[1]).max(0.0) / gd.l - FH0) / (FH1 - FH0));
    if let Some((_, np)) = gd.neck {
        let hx = (gd.arm.0[0] - np[0]).abs();
        if hx > 0.0 {
            deep *= 1.0 - smoothstep(((p[0] - np[0]).abs() / hx - FHX) / 0.2);
        }
    }
    // (ends `FLOOR_FADE` below it, so the blend's fade stays under it too)
    deep *= smoothstep((gd.spine_y - FLOOR_FADE * gd.l - p[1]) / (FHT * gd.l));
    let fl = (r[0] * r[0] + r[2] * r[2]).sqrt();
    let fh = if fl > 0.0 { r[2] / fl } else { 0.0 };
    let f = if fh > 0.0 && floor {
        (r[2] / rl).max(fh * deep)
    } else {
        r[2] / rl
    };
    if f <= F0 {
        return None;
    }
    let da = seg_closest(gd.arm.0, gd.arm.1, p).1.sqrt() / gd.la;
    if da <= A0 {
        return None;
    }
    let drop = (-r[1]).max(0.0) / gd.l;
    let rise = r[1].max(0.0) / gd.l;
    if drop >= B1 || rise >= U1 {
        return None;
    }
    let shoulder = smoothstep((sh - S0) / (S1 - S0)) * (1.0 - smoothstep((drop - L0) / (L1 - L0)));
    let g = smoothstep((f - F0) / (F1 - F0))
        * (1.0 - shoulder)
        * smoothstep((da - A0) / (A1 - A0))
        * (1.0 - smoothstep((drop - B0) / (B1 - B0)))
        * (1.0 - smoothstep((sh - X0) / (X1 - X0)))
        * (1.0 - smoothstep((rise - U0) / (U1 - U0)));
    if g <= 0.0 {
        return None;
    }
    let m = MX * smoothstep((s - M0) / (M1 - M0));
    let dd = 1.0 - smoothstep((drop - D0) / (D1 - D0));
    Some((1.0 - g * (1.0 - m * dd), sh > -N1 && rise < U0))
}

fn girdles(rig: &Rig, skel: &Skeleton) -> Vec<Girdle> {
    let n = skel.len();
    rig.shoulders
        .iter()
        .take(2)
        .filter_map(|sh| {
            let c = rig.pos[sh.clavicle as usize];
            let d = sub(rig.pos[sh.arm as usize], c);
            let l = length(d);
            let lh = (d[0] * d[0] + d[2] * d[2]).sqrt();
            let arm = (rig.pos[sh.arm as usize], rig.pos[sh.elbow as usize]);
            let la = length(sub(arm.1, arm.0));
            if l <= 0.0 || lh <= 0.0 || la <= 0.0 {
                return None;
            }
            let under = |j: usize, r: usize| {
                let mut x = Some(j);
                while let Some(y) = x {
                    if y == r {
                        return true;
                    }
                    x = skel.bones[y].parent.map(|p| p as usize).filter(|&p| p < n);
                }
                false
            };
            let upper = (0..n)
                .map(|j| under(j, sh.arm as usize) && !under(j, sh.elbow as usize))
                .collect();
            let member = (0..n)
                .map(|j| {
                    let mut x = Some(j);
                    while let Some(y) = x {
                        if y == sh.clavicle as usize {
                            return true;
                        }
                        x = skel.bones[y].parent.map(|p| p as usize).filter(|&p| p < n);
                    }
                    false
                })
                .collect();
            Some(Girdle {
                neck: sh.neck.map(|j| (j, rig.pos[j as usize])),
                spine: sh.spine,
                spine_y: rig.pos[sh.spine as usize][1],
                c,
                u: scale(d, 1.0 / l),
                l,
                uh: [d[0] / lh, d[2] / lh],
                lh,
                arm,
                la,
                member,
                upper,
            })
        })
        .collect()
}

/// The hands and fingers: every finger chain's joints and base, and the
/// joints below the bases.
pub(super) fn hand_joints(rig: &Rig, skel: &Skeleton) -> Vec<bool> {
    let n = skel.len();
    let roots: Vec<usize> = rig
        .fingers
        .iter()
        .flat_map(|c| c.base.into_iter().chain(c.joints.iter().copied()))
        .map(|j| j as usize)
        .collect();
    (0..n)
        .map(|j| {
            let mut x = Some(j);
            while let Some(y) = x {
                if roots.contains(&y) {
                    return true;
                }
                x = skel.bones[y].parent.map(|p| p as usize).filter(|&p| p < n);
            }
            false
        })
        .collect()
}

/// Rows the pass must not write: every row with hand or finger weight
/// and three rings around them, over the mesh's triangles and the
/// stiffness matrix's edges (the intrinsic Delaunay edges of the robust
/// Laplacian are not all triangle edges). The finger pass that runs next
/// picks its vertices from rows with finger weight and smooths them, their
/// triangle ring and the ring's stiffness neighbours, so any change there
/// would move the hand; on a coarse tier (hlab's crowd: 1.7k vertices) heat
/// leaves finger weight on the arm skin, whose neighbours reach the chest.
pub(super) fn protected_rows(
    w: &SkinWeights,
    tris: &[[u32; 3]],
    stiffness: &SymCsc,
    hand: &[bool],
) -> Vec<bool> {
    let n = w.len();
    let mut p: Vec<bool> = (0..n)
        .map(|v| w.get(v).iter().any(|x| hand[x.bone as usize]))
        .collect();
    for _ in 0..3 {
        let seed = p.clone();
        for t in tris {
            if t.iter().any(|&v| seed[v as usize]) {
                for &v in t {
                    p[v as usize] = true;
                }
            }
        }
        if stiffness.n() == n {
            for v in 0..n {
                if seed[v] {
                    for (j, _) in stiffness.col(v) {
                        p[j] = true;
                    }
                }
            }
        }
    }
    p
}

/// Caps the girdles' weight (see the module docs), never on `keep_out`
/// rows. The excess goes to the clavicles' parent, or with `spread` to the
/// spine chain by height; with `neck_base`, the neck base cap (design
/// §20.2) then takes what it caps to the neck. Returns which rows it
/// changed, which of those seed the smoothing (§20.10) and which rows lie
/// in the smoothing region.
fn cap_rows(
    w: &mut SkinWeights,
    pos: &[Point3],
    gs: &[Girdle],
    keep_out: &[bool],
    spread: Option<&SpineChain>,
    neck_base: bool,
    floor: bool,
) -> (Vec<bool>, Vec<bool>, Vec<bool>) {
    let mut changed = vec![false; w.len()];
    let mut seeds = vec![false; w.len()];
    let mut region = vec![false; w.len()];
    let mut buf: Vec<Influence> = Vec::with_capacity(12);
    for v in 0..w.len().min(pos.len()) {
        if keep_out[v] {
            continue;
        }
        let row = w.get(v);
        let mut keep = [1.0f32; 2];
        let mut moved = [0.0f32; 2];
        let mut to_neck = [0.0f32; 2];
        // Whether the caps change the row without the floor-plane read:
        // rows only the floor read changes do not seed the smoothing
        // (§20.10), so it cannot spread them past the belly.
        let mut seed = false;
        for (i, gd) in gs.iter().enumerate() {
            let c = cap(pos[v], gd, floor);
            let nc = if neck_base { neck_cap(pos[v], gd) } else { None };
            let bc = if neck_base { back_cap(pos[v], gd) } else { None };
            if c.is_none() && nc.is_none() && bc.is_none() {
                continue;
            }
            region[v] |= c.is_some_and(|c| c.1) || nc.is_some() || bc.is_some();
            let g: f32 = row
                .iter()
                .filter(|x| gd.member[x.bone as usize])
                .map(|x| x.weight)
                .sum();
            let k = c.map_or(1.0, |c| c.0).min(bc.unwrap_or(1.0));
            let g1 = g.min(k);
            let g2 = nc.map_or(g1, |n| g1.min(n));
            let c0 = if c.is_some() {
                cap(pos[v], gd, false).map_or(1.0, |c| c.0)
            } else {
                1.0
            };
            seed |= g > c0.min(bc.unwrap_or(1.0)).min(nc.unwrap_or(1.0));
            if g2 < g && g > 0.0 {
                keep[i] = g2 / g;
                moved[i] = g - g1;
                to_neck[i] = g1 - g2;
            }
        }
        if moved.iter().chain(&to_neck).all(|&m| m <= 0.0) {
            continue;
        }
        buf.clear();
        for x in row {
            let mut y = *x;
            if let Some(i) = gs.iter().position(|g| g.member[y.bone as usize]) {
                y.weight *= keep[i];
            }
            buf.push(y);
        }
        for (i, gd) in gs.iter().enumerate() {
            if moved[i] > 0.0 {
                match spread {
                    Some(c) => c.push(pos[v], moved[i], &mut buf),
                    None => buf.push(Influence {
                        bone: gd.spine,
                        weight: moved[i],
                    }),
                }
            }
            if to_neck[i] > 0.0 {
                let bone = gd.neck.map_or(gd.spine, |n| n.0);
                buf.push(Influence { bone, weight: to_neck[i] });
            }
        }
        set_row(w, v, &buf);
        changed[v] = true;
        seeds[v] = seed;
    }
    (changed, seeds, region)
}

/// Continuous top-`k` on `rows`: where a row has more than `k` influences,
/// the `(k+1)`-th largest weight is taken off each of the `k` largest and
/// the rest dropped. Two joints that swap ranks between neighbouring rows
/// have equal weights there, so the result is continuous across the mesh,
/// where the plain top-`k` cut at the output is not: on hlab's full tier it
/// made the girdle share jump 0.06 → 0.18 between rows 6 mm apart on the
/// pectoral and folded the skin 100° when the shoulders moved.
pub(super) fn soft_top_k(w: &mut SkinWeights, rows: &[bool], k: usize) {
    let mut buf: Vec<Influence> = Vec::with_capacity(8);
    for v in 0..w.len().min(rows.len()) {
        if !rows[v] || w.get(v).len() <= k {
            continue;
        }
        buf.clear();
        buf.extend_from_slice(w.get(v));
        buf.sort_unstable_by(|a, b| b.weight.total_cmp(&a.weight).then(a.bone.cmp(&b.bone)));
        let cut = buf[k].weight;
        buf.truncate(k);
        for x in buf.iter_mut() {
            x.weight -= cut;
        }
        let total: f32 = buf.iter().map(|x| x.weight).sum();
        if total <= 0.0 {
            continue;
        }
        for x in buf.iter_mut() {
            x.weight /= total;
        }
        let b = buf.clone();
        set_row(w, v, &b);
    }
}

/// The trunk band (design §18.4): rows above the waist (the second joint
/// above the hips on the clavicles' parent chain), below `TT` clavicle
/// lengths over the clavicles and inside `TX1` of the shoulders' half span,
/// never `keep_out` rows. Below the chest the heat rows of a long spine
/// chain hold 5–6 spine joints with small, near-equal weights, so the
/// output's top-4 cut swaps two of them between neighbouring rows (hlab's
/// full tier hero man: `Spine` 0.11 against `hl_spine02` 0.10 on the
/// abdomen, a 3.9 mm step over a 7 mm edge and a 52° fold in the hunch);
/// [`soft_top_k`] on the band keeps those rows continuous.
fn trunk_band(pos: &[Point3], gs: &[Girdle], skel: &Skeleton, rig: &Rig, keep_out: &[bool]) -> Vec<bool> {
    let n = skel.len();
    let mut chain = vec![gs[0].spine as usize];
    while let Some(p) = chain.last().and_then(|&j| skel.bones[j].parent).map(|p| p as usize).filter(|&p| p < n) {
        if chain.contains(&p) {
            break;
        }
        chain.push(p);
        let nm = skel.bones[p].name.rsplit(':').next().unwrap_or("").to_ascii_lowercase();
        if nm == "hips" || nm == "pelvis" {
            break;
        }
    }
    // chain: spine top .. hips; the waist is the second joint above the hips.
    if chain.len() < 3 {
        return vec![false; pos.len()];
    }
    let waist = rig.pos[chain[chain.len() - 3]][1];
    let k = gs.len() as f32;
    let lc = gs.iter().map(|g| g.l).sum::<f32>() / k;
    let cy = gs.iter().map(|g| g.c[1]).sum::<f32>() / k;
    let cx = gs.iter().map(|g| g.c[0]).sum::<f32>() / k;
    let hx = gs.iter().map(|g| (g.arm.0[0] - cx).abs()).sum::<f32>() / k;
    (0..pos.len())
        .map(|v| {
            let p = pos[v];
            !keep_out[v] && p[1] > waist && p[1] < cy + TT * lc && (p[0] - cx).abs() < TX1 * hx
        })
        .collect()
}

/// Fade from the rows the floor-plane read lifts (design §20.10), in
/// clavicle lengths: a row this far from every such row keeps the pass's
/// result without the read.
const FLOOR_FADE: f32 = 0.1;

/// The trunk's back surface by height (design §20.9): the smallest z of
/// the rows within 0.3 of the half span of the midline, in bins of 0.05
/// clavicle lengths.
struct BackZ {
    y0: f32,
    h: f32,
    z: Vec<f32>,
}

impl BackZ {
    fn new(pos: &[Point3], gs: &[Girdle]) -> Option<BackZ> {
        let gd = gs.iter().find(|g| g.neck.is_some())?;
        let np = gd.neck?.1;
        let hx = (gd.arm.0[0] - np[0]).abs();
        let h = 0.05 * gd.l;
        if hx <= 0.0 || h <= 0.0 || pos.is_empty() {
            return None;
        }
        let y0 = pos.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
        let y1 = pos.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
        let nb = (((y1 - y0) / h) as usize + 1).min(1 << 16);
        let mut z = vec![f32::INFINITY; nb];
        for p in pos {
            if (p[0] - np[0]).abs() < 0.3 * hx {
                let b = (((p[1] - y0) / h) as usize).min(nb - 1);
                z[b] = z[b].min(p[2]);
            }
        }
        Some(BackZ { y0, h, z })
    }
    fn at(&self, y: f32) -> Option<f32> {
        let b = ((y - self.y0) / self.h).floor();
        if b < 0.0 || b as usize >= self.z.len() {
            return None;
        }
        Some(self.z[b as usize]).filter(|z| z.is_finite())
    }
}

/// Upper-arm share cap at `p` (design §20.9), or `None` where there is none.
fn arm_root_cap(p: Point3, gd: &Girdle, back: &BackZ) -> Option<f32> {
    let (_, np) = gd.neck?;
    let a = gd.arm.0;
    let hx = (a[0] - np[0]).abs();
    if hx <= 0.0 || (p[0] - np[0]) * (a[0] - np[0]) <= 0.0 {
        return None;
    }
    let ramp = AC + (1.0 - AC) * smoothstep(((p[0] - np[0]).abs() / hx - AX0) / (AX1 - AX0));
    if ramp >= 1.0 {
        return None;
    }
    let zb = back.at(p[1])?;
    let near = 1.0 - smoothstep(((p[2] - zb) / gd.l - AD0) / (AD1 - AD0));
    let below = (gd.c[1] - p[1]) / gd.l;
    let low = 1.0 - smoothstep((below - BD0) / (BD1 - BD0));
    let top = 1.0 - smoothstep((p[1] - a[1]) / (AU * gd.l));
    let g = near * low * top;
    if g <= 0.0 {
        return None;
    }
    Some(1.0 - g * (1.0 - ramp))
}

/// Applies [`arm_root_cap`] on every row but `keep_out`, the excess to the
/// clavicles' parent. Only the rows it changes join the smoothing (marked
/// in `changed`, `seeds` and `region`); returns them.
fn arm_root_rows(
    w: &mut SkinWeights,
    pos: &[Point3],
    gs: &[Girdle],
    keep_out: &[bool],
    back: &BackZ,
    marks: [&mut Vec<bool>; 3],
) -> Vec<bool> {
    let [changed, seeds, region] = marks;
    let mut mine = vec![false; w.len()];
    let mut buf: Vec<Influence> = Vec::with_capacity(12);
    for v in 0..w.len().min(pos.len()) {
        if keep_out[v] {
            continue;
        }
        buf.clear();
        buf.extend_from_slice(w.get(v));
        let mut any = false;
        for gd in gs {
            let Some(k) = arm_root_cap(pos[v], gd, back) else { continue };
            let ua: f32 = buf
                .iter()
                .filter(|x| gd.upper[x.bone as usize])
                .map(|x| x.weight)
                .sum();
            if ua <= k {
                continue;
            }
            for x in buf.iter_mut() {
                if gd.upper[x.bone as usize] {
                    x.weight *= k / ua;
                }
            }
            buf.push(Influence { bone: gd.spine, weight: ua - k });
            any = true;
        }
        if any {
            set_row(w, v, &buf);
            changed[v] = true;
            seeds[v] = true;
            region[v] = true;
            mine[v] = true;
        }
    }
    mine
}

/// The distance-to-`rows` blend weight: 1 on them, fading to 0 at
/// `FLOOR_FADE` clavicle lengths.
fn fade_to(pos: &[Point3], rows: &[bool], fade: f32) -> Vec<f32> {
    let pts: Vec<Point3> = (0..pos.len()).filter(|&v| rows[v]).map(|v| pos[v]).collect();
    (0..pos.len())
        .map(|v| {
            if rows[v] {
                return 1.0;
            }
            let d2 = pts
                .iter()
                .map(|q| {
                    let d = sub(pos[v], *q);
                    dot(d, d)
                })
                .fold(f32::INFINITY, f32::min);
            1.0 - smoothstep(d2.sqrt() / fade)
        })
        .collect()
}

/// The pass (see the module docs) on the body's rows: cap, masked
/// smoothing with `stiffness`, continuous top-`k_out`. Returns the number
/// of rows it wrote.
#[allow(clippy::too_many_arguments)]
pub(super) fn clavicle_sternum_pass(
    w: &mut SkinWeights,
    pos: &[Point3],
    tris: &[[u32; 3]],
    rig: &Rig,
    skel: &Skeleton,
    stiffness: &SymCsc,
    k_out: usize,
    spread: Option<&SpineChain>,
) -> usize {
    let gs = girdles(rig, skel);
    if gs.is_empty() {
        return 0;
    }
    let keep_out = protected_rows(w, tris, stiffness, &hand_joints(rig, skel));
    // Never in the region, so the smoothing and the top-k leave them too.
    let spread = spread.filter(|c| gs.iter().all(|g| c.contains(g.spine)));
    let n = w.len().min(pos.len());
    let back = BackZ::new(&pos[..n], &gs);
    // The rows the floor-plane read lifts (§20.7): where the clavicle cap
    // differs with and without it.
    let lifted: Vec<bool> = (0..w.len())
        .map(|v| {
            v < n && !keep_out[v] && gs.iter().any(|gd| cap(pos[v], gd, true) != cap(pos[v], gd, false))
        })
        .collect();
    let run = |w: &mut SkinWeights, floor: bool, arm: bool| {
        pass_core(w, pos, tris, &gs, skel, rig, stiffness, k_out, spread, &keep_out, floor, back.as_ref().filter(|_| arm))
    };
    // Locality by construction (§20.10, §20.9): the pass without the floor
    // read and the arm-root boundary, plus each one's change blended in by
    // the distance to the rows it acts on (full on them, none past
    // `FLOOR_FADE` clavicle lengths), so neither changes a row farther
    // away, whatever the smoothing spreads.
    let pre = w.clone();
    let (k0, _) = run(w, false, false);
    let mut parts: Vec<(SkinWeights, Vec<f32>)> = Vec::new();
    let lc = gs.iter().map(|g| g.l).sum::<f32>() / gs.len() as f32;
    let fade = FLOOR_FADE * lc;
    if lifted.contains(&true) {
        let mut f = pre.clone();
        run(&mut f, true, false);
        parts.push((f, fade_to(&pos[..n], &lifted[..n], fade)));
    }
    if back.is_some() {
        let mut a = pre.clone();
        let (_, mine) = run(&mut a, false, true);
        if mine.contains(&true) {
            parts.push((a, fade_to(&pos[..n], &mine[..n], fade)));
        }
    }
    if parts.is_empty() {
        return k0;
    }
    let mut blended = vec![false; w.len()];
    let mut buf: Vec<Influence> = Vec::with_capacity(16);
    for v in 0..n {
        let base = w.get(v).to_vec();
        if parts.iter().all(|(p, t)| t[v] <= 0.0 || p.get(v) == &base[..]) {
            continue;
        }
        buf.clear();
        buf.extend_from_slice(&base);
        for (p, t) in &parts {
            if t[v] <= 0.0 {
                continue;
            }
            buf.extend(p.get(v).iter().map(|x| Influence { bone: x.bone, weight: x.weight * t[v] }));
            buf.extend(base.iter().map(|x| Influence { bone: x.bone, weight: -x.weight * t[v] }));
        }
        // per joint: base + t·(part − base), clamped at 0 and renormalized
        let mut acc: Vec<Influence> = Vec::with_capacity(buf.len());
        for x in &buf {
            match acc.iter_mut().find(|e| e.bone == x.bone) {
                Some(e) => e.weight += x.weight,
                None => acc.push(*x),
            }
        }
        acc.retain(|x| x.weight > 0.0);
        let sum: f32 = acc.iter().map(|x| x.weight).sum();
        if sum > 0.0 {
            for x in acc.iter_mut() {
                x.weight /= sum;
            }
        }
        set_row(w, v, &acc);
        blended[v] = true;
    }
    soft_top_k(w, &blended, k_out);
    k0
}

/// The pass's caps, masked smoothing and continuous top-k, with or without
/// the floor-plane read and the arm-root boundary (with `back`). Returns
/// the number of rows it wrote and the rows the arm-root boundary changed.
#[allow(clippy::too_many_arguments)]
fn pass_core(
    w: &mut SkinWeights,
    pos: &[Point3],
    tris: &[[u32; 3]],
    gs: &[Girdle],
    skel: &Skeleton,
    rig: &Rig,
    stiffness: &SymCsc,
    k_out: usize,
    spread: Option<&SpineChain>,
    keep_out: &[bool],
    floor: bool,
    back: Option<&BackZ>,
) -> (usize, Vec<bool>) {
    let (mut changed, mut mask, mut region) =
        cap_rows(w, pos, gs, keep_out, spread, spread.is_some(), floor);
    // The smoothing region's geometry, before the arm-root rows join it.
    let geo = region.clone();
    let mine = match back {
        Some(b) => arm_root_rows(w, pos, gs, keep_out, b, [&mut changed, &mut mask, &mut region]),
        None => vec![false; w.len()],
    };
    if !changed.contains(&true) || stiffness.n() != mask.len() {
        return (changed.iter().filter(|&&m| m).count(), mine);
    }
    // Mean edge over the triangles of the smoothing region, in clavicle
    // lengths: the region is geometry only, so the ring and step counts do
    // not depend on which rows the caps changed (with the changed rows, the
    // two shoulder styles got 3 and 2 rings on the CC0 body, §20.11).
    let (mut el, mut ne) = (0f64, 0usize);
    for t in tris {
        if t.iter().any(|&v| geo[v as usize]) {
            for k in 0..3 {
                let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
                el += length(sub(pos[a], pos[b])) as f64;
                ne += 1;
            }
        }
    }
    let lc = gs.iter().map(|g| g.l).sum::<f32>() / gs.len() as f32;
    let e = if ne > 0 { (el / ne as f64) as f32 } else { lc };
    let rel = if e > 0.0 { lc / e } else { 1.0 };
    let rings = (RING_R * rel).ceil().clamp(1.0, 32.0) as usize;
    let iters = (2.0 * (SMOOTH_R * rel).powi(2)).ceil().clamp(1.0, 256.0) as usize;
    for _ in 0..rings {
        let seed = mask.clone();
        for t in tris {
            if t.iter().any(|&v| seed[v as usize]) {
                for &v in t {
                    mask[v as usize] |= region[v as usize];
                }
            }
        }
    }
    if mask.contains(&true) {
        smooth(w, stiffness, iters, 0.5, Some(&mask));
    }
    let band = trunk_band(pos, gs, skel, rig, keep_out);
    let rows: Vec<bool> = (0..mask.len())
        .map(|v| mask[v] || changed[v] || band[v])
        .collect();
    soft_top_k(w, &rows, k_out);
    ((0..mask.len()).filter(|&v| mask[v] || changed[v]).count(), mine)
}
