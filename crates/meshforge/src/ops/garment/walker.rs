//! A garment on a moving wearer: an abstract capsule body (a mannequin of
//! rounded parts, no head and no anatomy), a looping motion for it (a
//! standing sway or an in-place walk) and a loop runner that simulates a
//! garment on it with [`ClothSim::step_frame_moving`] and keeps one cycle
//! that plays back seamlessly.
//!
//! - [`CapsuleBody`]: a torso with its neck (one closed lofted surface of
//!   elliptical rings, the shape of the built-in [`dress_form`](super::dress_form)
//!   scaled to [`BodyParams`]), and per side an upper arm, a forearm (to the
//!   wrist), a thigh and a shin, each a closed tapered capsule, and the
//!   trapezius bridging the neck to both shoulders (a closed shell that
//!   moves with the chest). The parts are separate closed shells that
//!   overlap where they meet (no smooth union is built); each is its own
//!   moving [`ClothCollider`], and the cloth stays outside all of them. Y up, facing
//!   +Z, the wearer's left on +X (as [`tshirt`]).
//! - [`Motion`]: joint angles as periodic functions of the loop phase
//!   (`libm` trigonometry, so every platform gets the same bits), so any
//!   whole number of cycles returns to the same pose exactly.
//! - [`run_loop`]: the garment ([`WornGarment`], or [`tshirt`] sized to the
//!   body by [`BodyParams::tshirt_params`] and sewn around its arms) settles
//!   in the rest pose (arms [`REST_ARM_DEG`] below horizontal, or aimed at a
//!   ready garment's cuffs by [`CapsuleBody::aim_arms_at_sleeves`]) while the limbs grow in from
//!   thinner, its pins are then bound to the torso, the
//!   motion ramps in, `cycles` cycles run and the last one is kept, in the
//!   garment's own vertex order, with a per-frame report and how well it
//!   closes ([`LoopClosure`]; optionally blended over its last frames).
//!
//! **Provisional.** This module is new and its API may change in a minor
//! release (the result types are `#[non_exhaustive]`; build options with
//! `..Default::default()`).

use super::tshirt::{tshirt, Garment, TshirtParams};
use super::GarmentError;
use crate::math::{add, dot, length, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;
use crate::ops::cloth::{ClothCollider, ClothError, ClothOptions, ClothRest, ClothSim, RestBend, RestPanels};
use std::ops::ControlFlow;

/// The ease [`BodyParams::tshirt_params`] adds to the body's chest (m): a
/// loose tee (1.20 m around the default 0.92 m chest). With a knit
/// ([`knit_jersey`]) the extra width falls into folds from the underarm
/// to the hem instead of standing off the body; at 0.12 the shirt hung
/// boxy and straight.
pub const SHIRT_EASE: f32 = 0.28;
/// How far [`BodyParams::tshirt_params`] moves each side seam out at the
/// hem ([`TshirtParams::hem_flare`], m): a slight A-line, so the hem
/// hangs in folds rather than a straight edge.
pub const SHIRT_HEM_FLARE: f32 = 0.03;

/// Body sizes (metres). One body covers the usual size range (XS to 3XL)
/// by these five; everything else scales from them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct BodyParams {
    /// Standing height to the top of the head (default 1.70; 1.2..=2.2).
    /// Heights of every landmark scale with it.
    pub height: f32,
    /// Chest circumference of the body (default 0.92; 0.6..=1.6).
    pub chest: f32,
    /// Waist circumference (default 0.76; 0.5..=1.6).
    pub waist: f32,
    /// Distance between the two shoulder points, as
    /// [`TshirtParams::shoulder_width`] (default 0.38; 0.28..=0.6).
    pub shoulder_width: f32,
    /// Upper arm circumference (default 0.27; 0.18..=0.7: up to a sleeved
    /// arm in a padded jacket).
    pub arm_girth: f32,
    /// How far each shoulder joint sits inside the shoulder point, in arm
    /// radii (default -0.25, just outside it; -1..=1). Less moves the arms
    /// out, opening the gap between a hanging arm and the chest that the
    /// shirt's underarm folds into: further in, a hanging arm runs within
    /// millimetres of the chest below the shoulder and jams the shirt's
    /// two underarm layers there.
    pub shoulder_inset: f32,
    /// Vertices around the torso's rings (default 40; limbs use 3/4 of it,
    /// at least 12; 16..=128).
    pub segments: u32,
}

impl Default for BodyParams {
    fn default() -> Self {
        BodyParams {
            height: 1.70,
            chest: 0.92,
            waist: 0.76,
            shoulder_width: 0.38,
            arm_girth: 0.27,
            shoulder_inset: -0.25,
            segments: 40,
        }
    }
}

/// Why a loop could not be run.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum WalkError {
    /// An option is out of range: (field, why).
    BadOption(&'static str, String),
    /// The T-shirt could not be made.
    Garment(GarmentError),
    /// The simulation failed.
    Cloth(ClothError),
    /// The progress callback asked to stop.
    Cancelled,
}

impl std::fmt::Display for WalkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WalkError::BadOption(k, why) => write!(f, "walker {k} {why}"),
            WalkError::Garment(e) => write!(f, "{e}"),
            WalkError::Cloth(e) => write!(f, "{e}"),
            WalkError::Cancelled => write!(f, "walker run cancelled"),
        }
    }
}

impl std::error::Error for WalkError {}

impl From<ClothError> for WalkError {
    fn from(e: ClothError) -> Self {
        WalkError::Cloth(e)
    }
}

impl From<GarmentError> for WalkError {
    fn from(e: GarmentError) -> Self {
        WalkError::Garment(e)
    }
}

fn check(k: &'static str, v: f32, lo: f32, hi: f32) -> Result<(), WalkError> {
    if v.is_finite() && (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(WalkError::BadOption(k, format!("must be in {lo}..={hi} (got {v})")))
    }
}

impl BodyParams {
    /// Checks the sizes.
    pub fn validate(&self) -> Result<(), WalkError> {
        check("height", self.height, 1.2, 2.2)?;
        check("chest", self.chest, 0.6, 1.6)?;
        check("waist", self.waist, 0.5, 1.6)?;
        check("shoulder_width", self.shoulder_width, 0.28, 0.6)?;
        check("arm_girth", self.arm_girth, 0.18, 0.7)?;
        check("shoulder_inset", self.shoulder_inset, -1.0, 1.0)?;
        if !(16..=128).contains(&self.segments) {
            return Err(WalkError::BadOption(
                "segments",
                format!("must be in 16..=128 (got {})", self.segments),
            ));
        }
        Ok(())
    }

    /// A [`tshirt`] sized to this body: the chest with [`SHIRT_EASE`], the
    /// hem out by [`SHIRT_HEM_FLARE`] at each side seam, the shoulders as
    /// wide as the body's, the length and armhole scaled with the height,
    /// the sleeve opening with the arm, `target_vertices` vertices.
    pub fn tshirt_params(&self, target_vertices: u32) -> TshirtParams {
        let s = self.height / 1.70;
        let d = TshirtParams::default();
        TshirtParams {
            chest: self.chest + SHIRT_EASE,
            hem_flare: SHIRT_HEM_FLARE,
            length: d.length * s,
            shoulder_width: self.shoulder_width,
            armhole_depth: d.armhole_depth * s.max(self.chest / 0.92).min(1.3),
            cuff: d.cuff.max(self.arm_girth * 1.2),
            target_vertices,
            ..d
        }
    }
}

/// A row-major rotation.
type Mat3 = [[f32; 3]; 3];

fn mat_mul(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut m = [[0.0; 3]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, c) in row.iter_mut().enumerate() {
            *c = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    m
}

fn mat_apply(m: &Mat3, v: Vec3) -> Vec3 {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}

fn rot_x(a: f32) -> Mat3 {
    let (s, c) = (libm::sinf(a), libm::cosf(a));
    [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]]
}

fn rot_y(a: f32) -> Mat3 {
    let (s, c) = (libm::sinf(a), libm::cosf(a));
    [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]
}

fn rot_z(a: f32) -> Mat3 {
    let (s, c) = (libm::sinf(a), libm::cosf(a));
    [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Circumference of an ellipse with half-axes 1 and `k` (Ramanujan).
fn ellipse_perimeter(k: f64) -> f64 {
    std::f64::consts::PI * (3.0 * (1.0 + k) - ((3.0 + k) * (1.0 + 3.0 * k)).sqrt())
}

/// Joint angles (radians) and the root's offset: one pose of the body.
/// Side index 0 is the wearer's left (+X), 1 the right (-X).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Joints {
    /// Offset of the whole body (m).
    pub root: Vec3,
    /// Pelvis turn about Y.
    pub pelvis_yaw: f32,
    /// Pelvis tilt about Z (side to side).
    pub pelvis_roll: f32,
    /// Chest turn about Y (the spine twists between pelvis and chest).
    pub chest_yaw: f32,
    /// Chest tilt about Z.
    pub chest_roll: f32,
    /// Chest lean about X (positive leans forward).
    pub chest_pitch: f32,
    /// Upper arm swing forward (positive) or back.
    pub shoulder_flex: [f32; 2],
    /// Upper arm angle out from hanging straight down.
    pub shoulder_abd: [f32; 2],
    /// Elbow bend (forward).
    pub elbow: [f32; 2],
    /// Thigh swing forward (positive) or back.
    pub hip_flex: [f32; 2],
    /// Thigh angle out to the side.
    pub hip_abd: [f32; 2],
    /// Knee bend (backward).
    pub knee: [f32; 2],
}

impl Joints {
    fn lerp(&self, o: &Joints, t: f32) -> Joints {
        let l2 = |a: [f32; 2], b: [f32; 2]| [lerp(a[0], b[0], t), lerp(a[1], b[1], t)];
        Joints {
            root: [0, 1, 2].map(|k| lerp(self.root[k], o.root[k], t)),
            pelvis_yaw: lerp(self.pelvis_yaw, o.pelvis_yaw, t),
            pelvis_roll: lerp(self.pelvis_roll, o.pelvis_roll, t),
            chest_yaw: lerp(self.chest_yaw, o.chest_yaw, t),
            chest_roll: lerp(self.chest_roll, o.chest_roll, t),
            chest_pitch: lerp(self.chest_pitch, o.chest_pitch, t),
            shoulder_flex: l2(self.shoulder_flex, o.shoulder_flex),
            shoulder_abd: l2(self.shoulder_abd, o.shoulder_abd),
            elbow: l2(self.elbow, o.elbow),
            hip_flex: l2(self.hip_flex, o.hip_flex),
            hip_abd: l2(self.hip_abd, o.hip_abd),
            knee: l2(self.knee, o.knee),
        }
    }
}

/// The rest pose's arm angle below horizontal: the angle [`tshirt`]
/// places its sleeves at.
pub const REST_ARM_DEG: f32 = 40.0;

/// A gentle standing sway: weight shifting side to side, the torso
/// swaying and turning a little, the arms hanging with a slight swing.
/// Angles in degrees, lengths in metres.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SwayParams {
    /// Side-to-side weight shift of the hips (default 0.02).
    pub shift: f32,
    /// Pelvis tilt with the shift (default 2.5); the chest tilts back by
    /// 60 % of it.
    pub roll_deg: f32,
    /// Chest turn (default 3).
    pub twist_deg: f32,
    /// Up and down, twice a cycle (default 0.004).
    pub bob: f32,
    /// Arm swing forward and back (default 5).
    pub arm_swing_deg: f32,
    /// Arms out from straight down (default 30: room under the arm for the
    /// sleeve and the side of the shirt; at 24 a shirt sewn on arms at 40
    /// below horizontal folds through itself at the underarm more).
    pub arm_hang_deg: f32,
    /// Scales every motion away from the hanging pose (default 1).
    pub amplitude: f32,
    /// One cycle (s; default 5.5, a slow standing sway). Sets the loop's
    /// length unless [`LoopParams::frames_per_loop`] is given.
    pub period_s: f32,
}

impl Default for SwayParams {
    fn default() -> Self {
        SwayParams {
            shift: 0.02,
            roll_deg: 2.5,
            twist_deg: 3.0,
            bob: 0.004,
            arm_swing_deg: 5.0,
            arm_hang_deg: 30.0,
            amplitude: 1.0,
            period_s: 5.5,
        }
    }
}

/// An in-place walk (a treadmill: no travel, so the cycle loops in place).
/// Angles in degrees, lengths in metres.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct WalkParams {
    /// Arm swing forward and back (default 25).
    pub arm_swing_deg: f32,
    /// Arms out from straight down (default 30: room under the arm for the
    /// sleeve and the side of the shirt; at 24 a shirt sewn on arms at 40
    /// below horizontal folds through itself at the underarm more).
    pub arm_hang_deg: f32,
    /// Extra elbow bend at the front of the swing (default 15; 10 always).
    pub elbow_deg: f32,
    /// Thigh swing forward and back (default 22).
    pub leg_swing_deg: f32,
    /// Knee bend in the swing (default 40).
    pub knee_deg: f32,
    /// Pelvis turn (default 6); the chest turns back by 70 % of it.
    pub twist_deg: f32,
    /// Up and down, twice a cycle (default 0.015).
    pub bob: f32,
    /// Side to side over the standing leg (default 0.012).
    pub sway: f32,
    /// Forward lean of the chest (default 3).
    pub lean_deg: f32,
    /// Scales every motion away from the hanging pose (default 1).
    pub amplitude: f32,
    /// One cycle, two steps (s; default 5.5: a slow, calm walk). Sets the
    /// loop's length unless [`LoopParams::frames_per_loop`] is given.
    pub period_s: f32,
}

impl Default for WalkParams {
    fn default() -> Self {
        WalkParams {
            arm_swing_deg: 25.0,
            arm_hang_deg: 30.0,
            elbow_deg: 15.0,
            leg_swing_deg: 22.0,
            knee_deg: 40.0,
            twist_deg: 6.0,
            bob: 0.015,
            sway: 0.012,
            lean_deg: 3.0,
            amplitude: 1.0,
            period_s: 5.5,
        }
    }
}

/// A looping motion of the body. One cycle is one loop of
/// [`LoopParams`]: the motion's `period_s` (5.5 s by default) unless
/// `frames_per_loop` is given; for the walk, two steps.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Motion {
    /// Standing still, arms hanging at the sway's angle.
    Still,
    /// A gentle standing sway.
    Sway(SwayParams),
    /// An in-place walk.
    Walk(WalkParams),
}

/// One cycle of [`Motion::Still`] (s): nothing moves, so any length loops.
pub const STILL_PERIOD_S: f32 = 2.0;

impl Motion {
    /// One cycle (s): the motion's `period_s`, [`STILL_PERIOD_S`] for
    /// [`Motion::Still`].
    pub fn period_s(&self) -> f32 {
        match self {
            Motion::Still => STILL_PERIOD_S,
            Motion::Sway(p) => p.period_s,
            Motion::Walk(p) => p.period_s,
        }
    }

    fn validate(&self) -> Result<(), WalkError> {
        match self {
            Motion::Still => Ok(()),
            Motion::Sway(p) => {
                check("sway.shift", p.shift, 0.0, 0.1)?;
                check("sway.roll_deg", p.roll_deg, 0.0, 15.0)?;
                check("sway.twist_deg", p.twist_deg, 0.0, 20.0)?;
                check("sway.bob", p.bob, 0.0, 0.05)?;
                check("sway.arm_swing_deg", p.arm_swing_deg, 0.0, 45.0)?;
                check("sway.arm_hang_deg", p.arm_hang_deg, 5.0, 60.0)?;
                check("sway.period_s", p.period_s, 0.2, 60.0)?;
                check("sway.amplitude", p.amplitude, 0.0, 2.0)
            }
            Motion::Walk(p) => {
                check("walk.arm_swing_deg", p.arm_swing_deg, 0.0, 60.0)?;
                check("walk.arm_hang_deg", p.arm_hang_deg, 5.0, 60.0)?;
                check("walk.elbow_deg", p.elbow_deg, 0.0, 60.0)?;
                check("walk.leg_swing_deg", p.leg_swing_deg, 0.0, 45.0)?;
                check("walk.knee_deg", p.knee_deg, 0.0, 80.0)?;
                check("walk.twist_deg", p.twist_deg, 0.0, 20.0)?;
                check("walk.bob", p.bob, 0.0, 0.05)?;
                check("walk.sway", p.sway, 0.0, 0.05)?;
                check("walk.lean_deg", p.lean_deg, 0.0, 15.0)?;
                check("walk.period_s", p.period_s, 0.2, 60.0)?;
                check("walk.amplitude", p.amplitude, 0.0, 2.0)
            }
        }
    }

    /// The pose at loop phase `phase` (one cycle is 0..1; any real number,
    /// the pose repeats every 1).
    pub fn joints(&self, phase: f32) -> Joints {
        let d = |x: f32| x.to_radians();
        let ph = std::f32::consts::TAU * (phase - libm::floorf(phase));
        let (s1, c1, c2) = (libm::sinf(ph), libm::cosf(ph), libm::cosf(2.0 * ph));
        match self {
            Motion::Still => {
                let h = d(SwayParams::default().arm_hang_deg);
                Joints {
                    shoulder_abd: [h, h],
                    elbow: [d(8.0); 2],
                    ..Joints::default()
                }
            }
            Motion::Sway(p) => {
                let a = p.amplitude;
                let shift = a * p.shift * s1;
                let swing = |off: f32| a * d(p.arm_swing_deg) * libm::sinf(ph + off);
                Joints {
                    root: [shift, -a * p.bob * 0.5 * (1.0 - c2), 0.0],
                    pelvis_roll: a * d(p.roll_deg) * s1,
                    chest_roll: -0.6 * a * d(p.roll_deg) * s1,
                    chest_yaw: a * d(p.twist_deg) * libm::sinf(ph + 0.5),
                    shoulder_flex: [swing(0.8), swing(1.2)],
                    shoulder_abd: [
                        d(p.arm_hang_deg) + a * d(1.5) * s1,
                        d(p.arm_hang_deg) - a * d(1.5) * s1,
                    ],
                    elbow: [d(8.0) + a * d(2.0) * libm::sinf(ph + 0.8); 2],
                    ..Joints::default()
                }
            }
            Motion::Walk(p) => {
                let a = p.amplitude;
                // Left leg forward at phase 1/4; the right half a cycle later.
                let leg = [s1, -s1];
                let knee = |off: f32| {
                    let k = 0.5 + 0.5 * libm::cosf(ph + off - 0.6);
                    a * d(p.knee_deg) * k * k
                };
                // Each arm swings against its own side's leg.
                let arm = [-s1, s1];
                Joints {
                    root: [a * p.sway * c1, -a * p.bob * 0.5 * (1.0 - c2), 0.0],
                    pelvis_yaw: a * d(p.twist_deg) * s1,
                    pelvis_roll: a * d(2.0) * c1,
                    chest_yaw: -0.7 * a * d(p.twist_deg) * s1,
                    chest_roll: -a * d(1.0) * c1,
                    chest_pitch: a * d(p.lean_deg),
                    shoulder_flex: arm.map(|s| a * d(p.arm_swing_deg) * s),
                    shoulder_abd: [d(p.arm_hang_deg); 2],
                    elbow: arm.map(|s| d(10.0) + a * d(p.elbow_deg) * 0.5 * (1.0 + s)),
                    hip_flex: leg.map(|s| a * d(p.leg_swing_deg) * s),
                    hip_abd: [0.0; 2],
                    knee: [knee(0.0), knee(std::f32::consts::PI)],
                }
            }
        }
    }
}

/// One part of a [`CapsuleBody`].
#[derive(Clone, Debug, PartialEq)]
pub struct BodyPart {
    /// `torso`, `upper_arm_l`, `forearm_l`, `thigh_l`, `shin_l`, ... (`_l`:
    /// the wearer's left, +X).
    pub name: &'static str,
    /// Rest positions (part frame for limbs: the joint at the origin, the
    /// limb along -Y; world for the torso).
    local: Vec<Point3>,
    /// Closed, outward-facing triangles.
    pub triangles: Vec<[u32; 3]>,
    /// For limbs: the length of the axis (the capsule spans y in
    /// `-length..=0` plus its end radii). 0 for the torso.
    length: f32,
}

/// The capsule body; see the module docs.
#[derive(Clone, Debug, PartialEq)]
pub struct CapsuleBody {
    params: BodyParams,
    parts: Vec<BodyPart>,
    /// Rest shoulder joints (left, right).
    shoulder: [Point3; 2],
    /// Rest hip joints.
    hip: [Point3; 2],
    upper_arm_len: f32,
    thigh_len: f32,
    /// Pivot height of the spine (the hips' height).
    pivot_y: f32,
    /// Heights between which the torso turns from the pelvis to the chest.
    twist_from: f32,
    twist_to: f32,
    shoulder_y: f32,
    /// Rest pose of the upper arms: (out from straight down, forward), per
    /// side ([`CapsuleBody::aim_arms`]).
    rest_arms: [(f32, f32); 2],
}

/// Every triangle index within the positions and every position finite.
fn check_garment(positions: &[Point3], triangles: &[[u32; 3]]) -> Result<(), WalkError> {
    let nv = positions.len();
    if let Some(t) = triangles.iter().position(|t| t.iter().any(|&i| i as usize >= nv)) {
        return Err(WalkError::BadOption("garment", format!("triangle {t} has an index past its {nv} vertices")));
    }
    if let Some(i) = positions.iter().position(|p| p.iter().any(|c| !c.is_finite())) {
        return Err(WalkError::BadOption("garment", format!("vertex {i} is not finite")));
    }
    Ok(())
}

/// Centres (vertex means) of a mesh's open border loops.
fn border_loop_centres(x: &[Point3], tris: &[[u32; 3]]) -> Vec<Point3> {
    use std::collections::HashMap;
    let mut count: HashMap<(u32, u32), u32> = HashMap::new();
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            *count.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    // Directed border edges a -> b; a loop follows next[a].
    let mut next: HashMap<u32, u32> = HashMap::new();
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if count[&(a.min(b), a.max(b))] == 1 {
                next.insert(a, b);
            }
        }
    }
    let mut starts: Vec<u32> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for s in starts {
        if seen.contains(&s) {
            continue;
        }
        let (mut sum, mut n, mut v) = ([0.0f64; 3], 0usize, s);
        while seen.insert(v) {
            for k in 0..3 {
                sum[k] += x[v as usize][k] as f64;
            }
            n += 1;
            match next.get(&v) {
                Some(&w) => v = w,
                None => break,
            }
        }
        if n >= 3 {
            out.push(sum.map(|c| (c / n as f64) as f32));
        }
    }
    out
}

/// Rings around `seg` of an elliptical (`hw`, `hd`) section at `y`.
fn ring(pos: &mut Vec<Point3>, seg: usize, y: f32, hw: f32, hd: f32) {
    for i in 0..seg {
        let th = i as f64 / seg as f64 * std::f64::consts::TAU;
        pos.push([(hw as f64 * libm::sin(th)) as f32, y, (hd as f64 * libm::cos(th)) as f32]);
    }
}

/// Triangles of `rings` rings of `seg` vertices (bottom to top) from
/// vertex 0, a bottom pole at `rings * seg` and a top pole after it, the
/// winding of [`dress_form`](super::dress_form) (outward).
fn loft_tris(rings: usize, seg: usize) -> Vec<[u32; 3]> {
    let ring = |r: usize, i: usize| (r * seg + i % seg) as u32;
    let mut tris = Vec::with_capacity(2 * rings * seg);
    for r in 0..rings - 1 {
        for i in 0..seg {
            let (a, b, c, d) = (ring(r, i), ring(r, i + 1), ring(r + 1, i + 1), ring(r + 1, i));
            tris.push([a, b, c]);
            tris.push([a, c, d]);
        }
    }
    let (bottom, top) = ((rings * seg) as u32, (rings * seg + 1) as u32);
    for i in 0..seg {
        tris.push([bottom, ring(0, i + 1), ring(0, i)]);
        tris.push([top, ring(rings - 1, i), ring(rings - 1, i + 1)]);
    }
    tris
}

/// A closed tapered capsule along -Y from the origin: radius `r0` about the
/// origin, `r1` about `(0, -len, 0)`.
fn capsule(name: &'static str, len: f32, r0: f32, r1: f32, seg: usize) -> BodyPart {
    let caps = (seg / 4).max(3);
    let mut pos = Vec::new();
    let mut rings = 0;
    // Bottom cap (from just above the bottom pole up to the equator).
    for i in 1..=caps {
        let a = std::f32::consts::FRAC_PI_2 * i as f32 / caps as f32;
        ring(&mut pos, seg, -len - r1 * libm::cosf(a), r1 * libm::sinf(a), r1 * libm::sinf(a));
        rings += 1;
    }
    // Along the axis, every ~3 cm.
    let n = ((len / 0.03).ceil() as usize).max(1);
    for k in 1..n {
        let t = k as f32 / n as f32;
        let r = lerp(r1, r0, t);
        ring(&mut pos, seg, -len + len * t, r, r);
        rings += 1;
    }
    for i in (1..=caps).rev() {
        let a = std::f32::consts::FRAC_PI_2 * i as f32 / caps as f32;
        ring(&mut pos, seg, r0 * libm::cosf(a), r0 * libm::sinf(a), r0 * libm::sinf(a));
        rings += 1;
    }
    pos.push([0.0, -len - r1, 0.0]);
    pos.push([0.0, r0, 0.0]);
    BodyPart {
        name,
        local: pos,
        triangles: loft_tris(rings, seg),
        length: len,
    }
}

/// Half-width of the torso's neck ring where the trapezius starts (m;
/// fixed, as the dress form's neck).
const NECK_HALF_WIDTH: f32 = 0.08;

/// The trapezius and the top of the shoulder: one closed shell along X
/// across both shoulders. Its top runs from the neck side down to the
/// shoulder top (concave: steep at the neck, flat at the top, half an arm
/// radius inboard of the joint and just above the shoulder ball), onto the
/// ball's top at the joint, then rounds down over the ball's outside like
/// a deltoid cap. From 2 cm past the neck it is 1.5 arm radii (at least
/// 6.2 cm) deep to the front and back, deeper than the ball, so there is no crevice between
/// trapezius and shoulder at any depth. Without it the torso rounds off
/// before the ball and leaves a divot that a shirt drapes into. A separate
/// shell, so a form's torso (and the chest a garment measures on it) stays
/// the torso's alone.
fn yoke(jx: f32, jy: f32, r: f32, neck: [f32; 2], seg: usize) -> BodyPart {
    let (nx, ny) = (neck[0], neck[1]);
    // The shoulder top: half an arm radius inboard of the joint, but kept
    // out past the neck (big arms on narrow shoulders), so the slope down
    // from the neck never runs backwards.
    let tx = (jx - 0.5 * r).max(0.5 * (nx + jx)).max(nx + 0.005);
    let ty = jy + 1.05 * r;
    let far = (1.5 * r).max(0.062);
    let (hy, cap) = (0.035f32, 0.8 * r);
    // (top, half-height, half-depth) of the ring at x.
    let ring_at = |x: f32| -> (f32, f32, f32) {
        let x = x.abs();
        let deep = 0.045 + (far - 0.045) * smoothstep(nx - 0.02, nx + 0.02, x);
        if x <= nx {
            (ny - 0.01, hy, deep)
        } else if x <= tx {
            let u = (tx - x) / (tx - nx);
            (ty + (ny - ty) * u * u, hy, deep)
        } else if x <= jx {
            (ty + (jy + r - ty) * (x - tx) / (jx - tx).max(1e-4), hy, deep)
        } else {
            // Over the ball's outside: on its top, the ring shrinking to
            // the cap's end.
            let d = x - jx;
            let k = (1.0 - (d / cap).powi(2)).max(0.0).sqrt();
            (jy + (r * r - d * d).max(0.0).sqrt(), (hy * k).max(0.004), (deep * k).max(0.004))
        }
    };
    let end = jx + 0.75 * r;
    let n = ((2.0 * end / 0.01).ceil() as usize).max(4);
    let mut pos = Vec::with_capacity((n + 1) * seg + 2);
    for i in 0..=n {
        let x = -end + 2.0 * end * i as f32 / n as f32;
        let (top, h, d) = ring_at(x);
        let yc = top - h;
        // A ring about the X axis: the loft's rings (about Y) turned a
        // quarter about Z, so the winding stays outward.
        for k in 0..seg {
            let th = k as f64 / seg as f64 * std::f64::consts::TAU;
            pos.push([x, yc - h * libm::sin(th) as f32, d * libm::cos(th) as f32]);
        }
    }
    let (top, h, _) = ring_at(end);
    let pole = jx + cap;
    pos.push([-pole, top - h, 0.0]);
    pos.push([pole, top - h, 0.0]);
    BodyPart {
        name: "yoke",
        local: pos,
        triangles: loft_tris(n + 1, seg),
        length: 0.0,
    }
}

impl BodyPart {
    /// Its vertex count.
    pub fn vertex_count(&self) -> usize {
        self.local.len()
    }
}

/// Grows a limb's local point `p` about its axis by `g`.
fn grow_limb(p: Point3, len: f32, g: f32) -> Point3 {
    let c = [0.0, p[1].clamp(-len, 0.0), 0.0];
    add(c, scale(sub(p, c), g))
}

/// A posed part's frame: rotation and origin.
#[derive(Clone, Copy, Debug)]
struct Frame {
    r: Mat3,
    o: Point3,
}

impl CapsuleBody {
    /// The parameters it was built from.
    pub fn params(&self) -> &BodyParams {
        &self.params
    }

    /// Its parts: the torso first, then per side (left, right) upper arm,
    /// forearm, thigh, shin, then the trapezius (`yoke`).
    pub fn parts(&self) -> &[BodyPart] {
        &self.parts
    }

    /// Shoulder line height (m; the top of the shoulders).
    pub fn shoulder_y(&self) -> f32 {
        self.shoulder_y
    }

    /// The shoulder joints at rest (left, right): where the upper arms
    /// turn, e.g. to line the body up with another wearer's skeleton.
    pub fn shoulder_joints(&self) -> [Point3; 2] {
        self.shoulder
    }

    /// Builds the body at rest; see the module docs. Refused if the
    /// shoulders are too narrow for the chest (the shoulder joints must sit
    /// outside the chest's half-width, or the arms start inside the torso).
    pub fn new(p: &BodyParams) -> Result<CapsuleBody, WalkError> {
        p.validate()?;
        let s = p.height / 1.70;
        let y = |v: f32| v * s;
        // Elliptical sections: chest, waist and hip from their
        // circumferences at the dress form's depth ratios.
        let section = |circ: f32, k: f64| {
            let hw = (circ as f64 / ellipse_perimeter(k)) as f32;
            (hw, hw * k as f32)
        };
        // The chest a little rounder than the dress form's (which includes
        // the shoulders): room beside it for the arms, the armpit high above
        // the shirt's underarm seam.
        let (cw, cd) = section(p.chest, 0.78);
        let r_arm = p.arm_girth / std::f32::consts::TAU;
        let joint_x = p.shoulder_width * 0.5 - p.shoulder_inset * r_arm;
        if joint_x <= cw {
            let need = 2.0 * (cw + p.shoulder_inset * r_arm);
            return Err(WalkError::BadOption(
                "shoulder_width",
                format!(
                    "{} is too narrow for chest {}: the shoulder joints would sit inside the chest (needs more than {need:.3})",
                    p.shoulder_width, p.chest
                ),
            ));
        }
        let sd = section(p.chest, 0.68).1;
        let (ww, wd) = section(p.waist, 0.68);
        let (hw, hd) = section(p.chest.max(p.waist * 1.08), 0.70);
        let sw = p.shoulder_width / 0.38;
        // (height, half-width, half-depth), bottom to top: the dress form's
        // profile, its shoulders scaled with the shoulder width.
        let profile: [[f32; 3]; 15] = [
            [y(0.80), 0.70 * hw, 0.70 * hd],
            [y(0.84), 0.95 * hw, 0.95 * hd],
            [y(0.90), hw, hd],
            [y(0.97), 0.5 * (hw + ww), 0.5 * (hd + wd)],
            [y(1.06), ww, wd],
            [y(1.18), 0.5 * (ww + cw), 0.5 * (wd + cd)],
            [y(1.28), 0.98 * cw, 0.98 * cd],
            [y(1.34), cw, cd],
            [y(1.385), 0.97 * cw.max(0.168 * sw), 0.93 * sd],
            [y(1.405), 0.168 * sw, 0.84 * sd],
            [y(1.425), 0.148 * sw, 0.73 * sd],
            [y(1.44), 0.115 * sw.min(1.1), 0.64 * sd],
            [y(1.452), NECK_HALF_WIDTH, 0.06],
            [y(1.465), 0.062, 0.054],
            [y(1.52), 0.058, 0.05],
        ];
        let seg = p.segments as usize;
        let pr = |k: isize| profile[k.clamp(0, profile.len() as isize - 1) as usize];
        let cr = |p0: f32, p1: f32, p2: f32, p3: f32, t: f32| {
            0.5 * (2.0 * p1
                + (p2 - p0) * t
                + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
                + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t * t * t)
        };
        let mut pos = Vec::new();
        let mut rings = 0;
        for k in 0..profile.len() - 1 {
            let (y0, y1) = (profile[k][0], profile[k + 1][0]);
            let n = ((y1 - y0) / 0.01).round().max(1.0) as usize;
            let last = k == profile.len() - 2;
            for i in 0..n + last as usize {
                let t = i as f32 / n as f32;
                let k = k as isize;
                let v = |c: usize| cr(pr(k - 1)[c], pr(k)[c], pr(k + 1)[c], pr(k + 2)[c], t);
                ring(&mut pos, seg, v(0), v(1), v(2));
                rings += 1;
            }
        }
        pos.push([0.0, profile[0][0] - 0.25 * hd, 0.0]);
        pos.push([0.0, profile[14][0] + 0.01 * s, 0.0]);
        let torso = BodyPart {
            name: "torso",
            local: pos,
            triangles: loft_tris(rings, seg),
            length: 0.0,
        };
        let shoulder_y = y(1.405);
        let shoulder = [[joint_x, shoulder_y - 0.9 * r_arm, 0.0], [-joint_x, shoulder_y - 0.9 * r_arm, 0.0]];
        let hip_x = 0.55 * hw;
        let hip = [[hip_x, y(0.85), 0.0], [-hip_x, y(0.85), 0.0]];
        let lseg = (seg * 3 / 4).max(12);
        let (ua, fa) = (0.186 * p.height, 0.15 * p.height);
        let (th, sh) = (0.215 * p.height, 0.245 * p.height);
        let r_th = 0.46 * hw;
        let r_elbow = 0.8 * r_arm;
        let mut parts = vec![torso];
        for names in [
            ["upper_arm_l", "forearm_l", "thigh_l", "shin_l"],
            ["upper_arm_r", "forearm_r", "thigh_r", "shin_r"],
        ] {
            parts.push(capsule(names[0], ua, r_arm, r_elbow, lseg));
            parts.push(capsule(names[1], fa, r_elbow, 0.62 * r_arm, lseg));
            parts.push(capsule(names[2], th, r_th, 0.66 * r_th, lseg));
            parts.push(capsule(names[3], sh, 0.66 * r_th, 0.42 * r_th, lseg));
        }
        parts.push(yoke(joint_x, shoulder[0][1], r_arm, [NECK_HALF_WIDTH, y(1.452)], lseg));
        Ok(CapsuleBody {
            params: p.clone(),
            parts,
            shoulder,
            hip,
            upper_arm_len: ua,
            thigh_len: th,
            pivot_y: y(0.90),
            twist_from: y(0.92),
            twist_to: y(1.30),
            shoulder_y,
            rest_arms: [((90.0 - REST_ARM_DEG).to_radians(), 0.0); 2],
        })
    }

    /// The rest pose: the upper arms as aimed ([`REST_ARM_DEG`] below
    /// horizontal unless [`CapsuleBody::aim_arms`] or
    /// [`CapsuleBody::aim_arms_at_sleeves`] changed them), all else zero.
    pub fn rest_joints(&self) -> Joints {
        Joints {
            shoulder_abd: [self.rest_arms[0].0, self.rest_arms[1].0],
            shoulder_flex: [self.rest_arms[0].1, self.rest_arms[1].1],
            ..Joints::default()
        }
    }

    /// Sets both upper arms' rest pose to `below_horizontal_deg` below
    /// horizontal, straight out to the sides (as [`CapsuleBody::form_with_arms`]).
    pub fn set_rest_arms(&mut self, below_horizontal_deg: f32) {
        self.rest_arms = [((90.0 - below_horizontal_deg).to_radians(), 0.0); 2];
    }

    /// Aims each upper arm's rest pose at a point (left, right; `None`
    /// keeps it): the arm runs from its shoulder joint towards the point.
    pub fn aim_arms(&mut self, at: [Option<Point3>; 2]) {
        for (k, s) in [1.0f32, -1.0].into_iter().enumerate() {
            let Some(p) = at[k] else { continue };
            let d = sub(p, self.shoulder[k]);
            let l = length(d);
            if !l.is_finite() || l <= 1e-6 {
                continue;
            }
            let d = scale(d, 1.0 / l);
            // Down is rotated about X by -flex (forward to +Z), then about
            // Z by s·abd (out to s·X): d = (s·sin(abd)·cos(flex),
            // -cos(abd)·cos(flex), sin(flex)).
            let flex = libm::asinf(d[2].clamp(-1.0, 1.0));
            let abd = libm::atan2f(s * d[0], -d[1]);
            self.rest_arms[k] = (abd, flex);
        }
    }

    /// Aims the upper arms at the sleeves of a garment placed on the body at
    /// rest: at the centre of its open border loop furthest out on each side
    /// (the cuff), if that is further out than the shoulder joint. Returns
    /// the points aimed at. Refused (nothing changes) if a triangle index
    /// is past the positions or a position is not finite.
    pub fn aim_arms_at_sleeves(
        &mut self,
        positions: &[Point3],
        triangles: &[[u32; 3]],
    ) -> Result<[Option<Point3>; 2], WalkError> {
        check_garment(positions, triangles)?;
        let mut best: [Option<Point3>; 2] = [None, None];
        for c in border_loop_centres(positions, triangles) {
            for (k, s) in [1.0f32, -1.0].into_iter().enumerate() {
                if s * c[0] > s * self.shoulder[k][0] + 0.02
                    && best[k].is_none_or(|b| s * c[0] > s * b[0])
                {
                    best[k] = Some(c);
                }
            }
        }
        self.aim_arms(best);
        Ok(best)
    }

    /// The torso (with the neck) at rest: a form for [`tshirt`].
    pub fn torso(&self) -> (&[Point3], &[[u32; 3]]) {
        (&self.parts[0].local, &self.parts[0].triangles)
    }

    /// The torso with both upper arms, `arm_deg` below horizontal (straight
    /// out to the sides, full size), and the trapezius, as one triangle
    /// list of four closed shells: a form for [`tshirt`] that sews the
    /// sleeves around the arms (it takes arms up to 45 degrees below
    /// horizontal). The trapezius is centred, so [`tshirt`] takes it for
    /// neither arm, and smaller than the torso, so the chest it measures is
    /// the torso's.
    pub fn form_with_arms(&self, arm_deg: f32) -> (Vec<Point3>, Vec<[u32; 3]>) {
        let abd = (90.0 - arm_deg).to_radians();
        let j = Joints { shoulder_abd: [abd, abd], ..Joints::default() };
        let posed = self.posed(&j, 1.0);
        let (mut pos, mut tris) = (Vec::new(), Vec::new());
        for k in [0, 1, 5, 9] {
            let off = pos.len() as u32;
            pos.extend_from_slice(&posed[k]);
            tris.extend(self.parts[k].triangles.iter().map(|t| t.map(|v| v + off)));
        }
        (pos, tris)
    }

    fn torso_frame(&self, j: &Joints, w: f32) -> Frame {
        let yaw = lerp(j.pelvis_yaw, j.chest_yaw, w);
        let roll = lerp(j.pelvis_roll, j.chest_roll, w);
        let r = mat_mul(&mat_mul(&rot_y(yaw), &rot_z(roll)), &rot_x(w * j.chest_pitch));
        let pivot = [0.0, self.pivot_y, 0.0];
        // p' = root + pivot + R (p - pivot) = R p + (root + pivot - R pivot)
        let o = add(j.root, sub(pivot, mat_apply(&r, pivot)));
        Frame { r, o }
    }

    /// The chest's frame in pose `j`: a rest point `p` on the upper torso
    /// is at `r p + o`. Returns (rotation rows, origin).
    pub fn chest_frame(&self, j: &Joints) -> ([[f32; 3]; 3], Point3) {
        let f = self.torso_frame(j, 1.0);
        (f.r, f.o)
    }

    fn limb_frames(&self, j: &Joints) -> [Frame; 8] {
        let chest = self.torso_frame(j, 1.0);
        let pelvis = self.torso_frame(j, 0.0);
        let mut out = [Frame { r: rot_x(0.0), o: [0.0; 3] }; 8];
        for (k, s) in [1.0f32, -1.0].into_iter().enumerate() {
            let sj = add(mat_apply(&chest.r, self.shoulder[k]), chest.o);
            let ua = mat_mul(
                &mat_mul(&chest.r, &rot_z(s * j.shoulder_abd[k])),
                &rot_x(-j.shoulder_flex[k]),
            );
            let elbow = add(sj, mat_apply(&ua, [0.0, -self.upper_arm_len, 0.0]));
            let fa = mat_mul(&ua, &rot_x(-j.elbow[k]));
            let hj = add(mat_apply(&pelvis.r, self.hip[k]), pelvis.o);
            let th = mat_mul(
                &mat_mul(&pelvis.r, &rot_z(s * j.hip_abd[k])),
                &rot_x(-j.hip_flex[k]),
            );
            let knee = add(hj, mat_apply(&th, [0.0, -self.thigh_len, 0.0]));
            let sh = mat_mul(&th, &rot_x(j.knee[k]));
            out[4 * k] = Frame { r: ua, o: sj };
            out[4 * k + 1] = Frame { r: fa, o: elbow };
            out[4 * k + 2] = Frame { r: th, o: hj };
            out[4 * k + 3] = Frame { r: sh, o: knee };
        }
        out
    }

    /// Every part's vertices in pose `j`, the limbs grown about their axes
    /// by `grow` (1: full size; the rest shapes' radii times `grow`).
    pub fn posed(&self, j: &Joints, grow: f32) -> Vec<Vec<Point3>> {
        let limbs = self.limb_frames(j);
        let mut out = Vec::with_capacity(self.parts.len());
        let trunk = |t: &BodyPart| -> Vec<Point3> {
            t.local
                .iter()
                .map(|&p| {
                    let f = self.torso_frame(j, smoothstep(self.twist_from, self.twist_to, p[1]));
                    add(mat_apply(&f.r, p), f.o)
                })
                .collect()
        };
        out.push(trunk(&self.parts[0]));
        for (part, f) in self.parts[1..9].iter().zip(&limbs) {
            out.push(
                part.local
                    .iter()
                    .map(|&p| add(mat_apply(&f.r, grow_limb(p, part.length, grow)), f.o))
                    .collect(),
            );
        }
        // The trapezius moves with the chest (it is above the twist).
        out.push(trunk(&self.parts[9]));
        out
    }

    /// The wrists (left, right) in pose `j`.
    pub fn wrists(&self, j: &Joints) -> [Point3; 2] {
        let f = self.limb_frames(j);
        let fa = |k: usize| add(mat_apply(&f[k].r, [0.0, -self.parts[2].length, 0.0]), f[k].o);
        [fa(1), fa(5)]
    }

    /// Vertices of all parts together.
    pub fn vertex_count(&self) -> usize {
        self.parts.iter().map(|p| p.local.len()).sum()
    }
}

/// The rest shape the garment's stiffness is measured from.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum RestShape {
    /// The given positions (edge lengths and angles as the garment comes).
    #[default]
    Input,
    /// A rest apart from the start shape ([`ClothSim::with_rest`]), e.g.
    /// the pattern's lengths ([`RestShape::pattern`]).
    Rest(Box<ClothRest>),
}

impl RestShape {
    /// A [`tshirt`]'s cut pattern: its panels' lengths, flat inside the
    /// panels and across the seams ([`ClothRest::from_panels`]); `bend_from_start`:
    /// keep the placed shape's rest angles instead of flat.
    pub fn pattern(g: &Garment, bend_from_start: bool) -> RestShape {
        let r = ClothRest::from_panels(RestPanels::from_sewn(&g.sewn));
        RestShape::Rest(Box::new(if bend_from_start { r.with_bend(RestBend::Start) } else { r }))
    }
}

/// A ready garment to put on the body: positions (metres, already placed
/// on the body at rest, its sleeves around the arms: aim the arms with
/// [`CapsuleBody::aim_arms_at_sleeves`] first), triangles,
/// and the vertices pinned to the torso (`None`: the vertices within 8 mm
/// of the torso's shoulders, see [`run_loop`]).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct WornGarment {
    /// Vertex positions; results come back in this order.
    pub positions: Vec<Point3>,
    /// Triangles over them.
    pub triangles: Vec<[u32; 3]>,
    /// Pins (bound to the torso once the arms have grown in).
    pub pins: Option<Vec<u32>>,
    /// Where the rest lengths come from.
    pub rest: RestShape,
}

impl WornGarment {
    /// A garment from its positions and triangles (pins picked, rest from
    /// the input).
    pub fn new(positions: Vec<Point3>, triangles: Vec<[u32; 3]>) -> WornGarment {
        WornGarment {
            positions,
            triangles,
            pins: None,
            rest: RestShape::Input,
        }
    }

    /// The same with these pins.
    pub fn with_pins(mut self, pins: Vec<u32>) -> WornGarment {
        self.pins = Some(pins);
        self
    }

    /// A [`tshirt`]'s mesh and pins.
    pub fn from_tshirt(g: &Garment) -> WornGarment {
        WornGarment::new(g.positions.clone(), g.triangles.clone()).with_pins(g.pins.clone())
    }

    /// The same with the rest `rest`.
    pub fn with_rest(mut self, rest: RestShape) -> WornGarment {
        self.rest = rest;
        self
    }
}

/// Cloth settings for a light knit jersey T-shirt on the walker: the cotton
/// preset with 146 g/m², bending 3e-7, damping 5, 2 mm thickness, 64
/// substeps of 16 stretch iterations and self-collision (the jersey sweep's
/// settings), and a knit's give: stretch 200 N/m, shear 10 N/m (a woven
/// cotton's 20000 N/m holds a sleeve sewn out from the body at its sewn
/// angle, the arm pushing into the armhole as it hangs).
pub fn knit_jersey() -> ClothOptions {
    let mut o = ClothOptions::default();
    crate::ops::cloth::fabric_preset("cotton").expect("cotton preset").apply(&mut o);
    o.density = 0.146;
    o.stretch = 200.0;
    o.shear = 10.0;
    o.bend = 3e-7;
    o.damping = 5.0;
    o.thickness = 0.002;
    o.substeps = 64;
    o.stretch_iterations = 16;
    o.self_collision = true;
    o
}

/// A [`tshirt`] sized to `body` ([`BodyParams::tshirt_params`]) and sewn
/// around its torso and upper arms held [`REST_ARM_DEG`] below horizontal
/// ([`CapsuleBody::form_with_arms`]), the body's default rest pose: the
/// sleeves start around the arms, the panels clear of each other (on the
/// torso alone the placer's sleeves cross the body panels at the
/// underarms, and the crossed layers then hold a pucker there).
pub fn tshirt_for(body: &CapsuleBody, target_vertices: u32) -> Result<Garment, WalkError> {
    tshirt_on(body, &body.params.tshirt_params(target_vertices), REST_ARM_DEG)
}

/// A [`tshirt`] of sizes `p` sewn on `body` (its form with the arms
/// `arm_deg` below horizontal, [`CapsuleBody::form_with_arms`]; the
/// walker's rest is [`REST_ARM_DEG`]), with any point left inside the
/// body lifted out: [`tshirt`] holds its pins while it relaxes, and across
/// the rounded trapezius a pin can sit a fraction of a millimetre inside.
/// Every point inside any part of the body in that pose (limbs full size)
/// moves to the nearest place [`LIFT_CLEARANCE`] outside the nearest
/// surface of a part it is in, searched along that surface's normal until
/// it is outside every part (the parts overlap, so the nearest surface can
/// lead into another part). A shirt with no point inside comes back
/// unchanged, bit for bit. A point that finds no way out within
/// [`MAX_LIFT`] refuses the shirt ([`WalkError::BadOption`] `"lift"`):
/// nothing is left inside silently.
///
/// The [`Garment`]'s strains (`placed_strain`, `max_strain`,
/// `p95_strain`) and [`Garment::fit_warning`] are measured on the shirt as
/// placed, before the lift. On a shirt that fits, the lift moves a few
/// points by about a millimetre; a lifted point ends at least
/// [`LIFT_CLEARANCE`] off the part it was in and outside every part, but
/// may sit closer than that to another part.
pub fn tshirt_on(body: &CapsuleBody, p: &TshirtParams, arm_deg: f32) -> Result<Garment, WalkError> {
    let (fp, ft) = body.form_with_arms(arm_deg);
    let mut g = tshirt(p, Some((&fp, &ft)))?;
    let abd = (90.0 - arm_deg).to_radians();
    let posed = body.posed(&Joints { shoulder_abd: [abd, abd], ..Joints::default() }, 1.0);
    let cols: Vec<ClothCollider> = body
        .parts
        .iter()
        .zip(posed)
        .filter_map(|(part, x)| ClothCollider::from_triangles(x, part.triangles.clone()))
        .collect();
    let (_, stuck) = lift_out(&mut g.positions, &cols);
    if stuck > 0 {
        return Err(WalkError::BadOption(
            "lift",
            format!("{stuck} shirt points are inside the body and found no way out within {MAX_LIFT} m"),
        ));
    }
    Ok(g)
}

/// How far [`tshirt_on`] searches for a way out of the body along a
/// surface's normal (m).
pub const MAX_LIFT: f32 = 0.1;

/// Lifts every point of `x` inside any of `cols` (overlapping closed
/// shells) out of all of them, as [`tshirt_on`] describes; points outside
/// stay bit for bit. Returns (points lifted, points that found no way out
/// and were left where they were).
fn lift_out(x: &mut [Point3], cols: &[ClothCollider]) -> (usize, usize) {
    let inside = |p: Point3| cols.iter().any(|c| c.query(p, f32::INFINITY).is_some_and(|h| h.signed_distance < 0.0));
    let (mut lifted, mut stuck) = (0, 0);
    for q in x.iter_mut() {
        if !inside(*q) {
            continue;
        }
        // Per part the point is in: out along its nearest surface's normal
        // to the first place clear of every part. The shortest move wins
        // (ties: the first part).
        let mut best: Option<(f32, Point3)> = None;
        for c in cols {
            let Some(h) = c.query(*q, f32::INFINITY).filter(|h| h.signed_distance < 0.0) else {
                continue;
            };
            let mut t = LIFT_CLEARANCE;
            while t <= MAX_LIFT {
                let p = add(h.point, scale(h.normal, t));
                if !inside(p) {
                    let d = length(sub(p, *q));
                    if best.is_none_or(|(b, _)| d < b) {
                        best = Some((d, p));
                    }
                    break;
                }
                t += LIFT_CLEARANCE;
            }
        }
        match best {
            Some((_, p)) => {
                *q = p;
                lifted += 1;
            }
            None => stuck += 1,
        }
    }
    (lifted, stuck)
}

/// How far outside the body [`tshirt_on`] lifts a point it finds inside
/// (m): just clear of it, so a lifted pin makes no bump of its own.
pub const LIFT_CLEARANCE: f32 = 0.001;

/// How the loop is run; see [`run_loop`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct LoopParams {
    /// Frames in one cycle (default 0: the motion's period at `fps`,
    /// [`Motion::period_s`], 165 frames for the default walk and sway at
    /// 30 fps; else 4..=10000).
    pub frames_per_loop: u32,
    /// Frames per second (default 30). The cycle lasts
    /// `frames_per_loop / fps` seconds; this overrides
    /// [`ClothOptions::fps`].
    pub fps: f32,
    /// Cycles of the motion simulated; the last is kept and compared with
    /// the full cycle before it (default 3; 2..=100).
    pub cycles: u32,
    /// Frames standing in the rest pose first (default 24; at least 2). The
    /// arms grow in over the first two thirds; then the pins are bound.
    pub settle_frames: u32,
    /// Cycles over which the motion ramps in from the rest pose before the
    /// counted ones (default 1; 1..=100).
    pub ramp_cycles: u32,
    /// Frames after the settle in which only the arms lower from the rest
    /// pose to the motion's first pose (smoothstep), before the ramp
    /// (default 0: the arms lower with the ramp; at most 10000).
    pub lower_frames: u32,
    /// The limbs start at this fraction of their radius and grow to full
    /// size while settling (default 0.4; 0.3..=1).
    pub grow_from: f32,
    /// Blend this many last frames of the kept cycle towards the cycle
    /// before it when the loop does not close (default 0: never; at most
    /// `frames_per_loop - 1`).
    pub blend_frames: u32,
    /// Blend only when the raw closure's largest distance is over this
    /// (mm, default 2; 0: always when `blend_frames` > 0).
    pub blend_above_mm: f32,
    /// Count the garment's crossings (faces passing through each other)
    /// every kept frame (default false; costs a check per frame).
    pub crossings: bool,
    /// Return the body's vertices per kept frame in
    /// [`LoopResult::body_frames`] (default true; false leaves it empty,
    /// the body can be posed again from [`Motion::joints`]).
    pub keep_body: bool,
}

/// Most frames [`run_loop`] simulates in all (settle, ramp and cycles).
pub const MAX_TOTAL_FRAMES: u32 = 20_000;

/// Most points [`run_loop`] keeps per kept cycle: `frames_per_loop` times
/// (garment vertices + body vertices) (about 100 MB of positions).
pub const MAX_KEPT_POINTS: u64 = 8_000_000;

impl Default for LoopParams {
    fn default() -> Self {
        LoopParams {
            frames_per_loop: 0,
            fps: 30.0,
            cycles: 3,
            settle_frames: 24,
            ramp_cycles: 1,
            lower_frames: 0,
            grow_from: 0.4,
            blend_frames: 0,
            blend_above_mm: 2.0,
            crossings: false,
            keep_body: true,
        }
    }
}

impl LoopParams {
    /// Frames in one cycle of `motion`: `frames_per_loop`, or the motion's
    /// period at `fps` when it is 0 (at least 4).
    pub fn frames_for(&self, motion: &Motion) -> u32 {
        if self.frames_per_loop > 0 {
            self.frames_per_loop
        } else {
            let f = libm::roundf(motion.period_s() * self.fps);
            if f.is_finite() { (f as u32).max(4) } else { 4 }
        }
    }

    /// Checks the options with `frames_per_loop` resolved to `f`.
    fn validate(&self, f: u32) -> Result<(), WalkError> {
        check("fps", self.fps, 1.0, 1000.0)?;
        if !(4..=10_000).contains(&f) {
            return Err(WalkError::BadOption("frames_per_loop", format!("must be in 4..=10000 (got {f})")));
        }
        // Two cycles at least: the kept one is compared with (and blended
        // into) a full cycle of the motion, never the ramp.
        if !(2..=100).contains(&self.cycles) {
            return Err(WalkError::BadOption("cycles", format!("must be in 2..=100 (got {})", self.cycles)));
        }
        if !(1..=100).contains(&self.ramp_cycles) {
            return Err(WalkError::BadOption("ramp_cycles", format!("must be in 1..=100 (got {})", self.ramp_cycles)));
        }
        if !(2..=10_000).contains(&self.settle_frames) {
            return Err(WalkError::BadOption("settle_frames", format!("must be in 2..=10000 (got {})", self.settle_frames)));
        }
        if self.lower_frames > 10_000 {
            return Err(WalkError::BadOption("lower_frames", format!("must be at most 10000 (got {})", self.lower_frames)));
        }
        let total = self.settle_frames as u64 + self.lower_frames as u64 + (self.ramp_cycles + self.cycles) as u64 * f as u64;
        if total > MAX_TOTAL_FRAMES as u64 {
            return Err(WalkError::BadOption(
                "frames_per_loop",
                format!("settle_frames + lower_frames + (ramp_cycles + cycles) * frames_per_loop is {total}, over {MAX_TOTAL_FRAMES}"),
            ));
        }
        check("grow_from", self.grow_from, 0.3, 1.0)?;
        if self.blend_frames >= f {
            return Err(WalkError::BadOption("blend_frames", "must be below frames_per_loop".into()));
        }
        check("blend_above_mm", self.blend_above_mm, 0.0, 1e6)
    }
}

/// One kept frame's measures.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct FrameReport {
    /// Largest |edge length / rest - 1|.
    pub max_strain: f32,
    /// Its 95th percentile.
    pub p95_strain: f32,
    /// Garment vertices inside a body part.
    pub penetrations: usize,
    /// Garment vertices inside each body part (in [`CapsuleBody::parts`]
    /// order; a vertex inside two parts counts in both).
    pub penetrations_by_part: Vec<usize>,
    /// Deepest of them (m).
    pub max_penetration: f32,
    /// True if a part moved too fast for contact in the step to this frame
    /// ([`ClothSim::fast_collider_frames`]).
    pub fast_collider: bool,
    /// The garment's crossing face pairs (with [`LoopParams::crossings`]).
    pub crossings: Option<usize>,
    /// Fastest body vertex in the step to this frame (m/s).
    pub body_speed: f32,
}

/// How well the kept cycle closes: the state one step past its last frame
/// against its first frame.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct LoopClosure {
    /// Largest position difference (mm).
    pub max_mm: f32,
    /// Root mean square (mm).
    pub rms_mm: f32,
    /// Median (mm).
    pub median_mm: f32,
    /// Largest velocity difference (mm/s; velocities by finite difference
    /// over the step into the first frame and the step past the last).
    pub vel_max_mm_s: f32,
    /// Root mean square of it (mm/s).
    pub vel_rms_mm_s: f32,
    /// True if the last frames were blended.
    pub blended: bool,
    /// Frames the blend changed (0 if not blended; the first of the
    /// `blend_frames` has weight 0 and is unchanged).
    pub blend_frames: u32,
    /// Those frames (kept-cycle indices); their [`FrameReport`]s are of
    /// the blended shapes.
    pub changed_frames: Vec<u32>,
    /// Largest change the blend made to a vertex (mm; 0 if not blended).
    pub blend_max_mm: f32,
}

/// Contact sliding: for the garment vertices touching the torso below the
/// armpits at the kept cycle's first frame, how far each slides over the
/// cycle relative to the torso surface under it (its largest change of
/// offset from its nearest torso vertex). Carried cloth stays near 0.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ContactSlide {
    /// Vertices touching the torso below the armpits (within the thickness
    /// plus 3 mm).
    pub vertices: usize,
    /// Median of their largest moves (mm).
    pub median_mm: f32,
    /// 95th percentile (mm).
    pub p95_mm: f32,
}

/// What [`run_loop`] returns.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct LoopResult {
    /// The kept cycle: `frames_per_loop` frames of garment positions in
    /// the input vertex order (frame 0 at phase 0).
    pub frames: Vec<Vec<Point3>>,
    /// The body's vertices per kept frame (all parts in order, see
    /// [`CapsuleBody::parts`]); empty without [`LoopParams::keep_body`].
    pub body_frames: Vec<Vec<Point3>>,
    /// Per kept frame.
    pub reports: Vec<FrameReport>,
    /// Loop closure (raw, and whether a blend was used).
    pub closure: LoopClosure,
    /// Contact sliding over the kept cycle.
    pub slide: ContactSlide,
    /// The pins asked for (given, or picked).
    pub pins: Vec<u32>,
    /// Of them, bound to the torso. Fewer than `pins.len()`, or 0 (no pins:
    /// nothing holds the garment up), is worth a warning.
    pub pins_bound: usize,
    /// Garment vertices inside a body part at the start (arms grown in from
    /// [`LoopParams::grow_from`]; more than 0 means the garment does not
    /// fit the rest pose).
    pub start_inside: usize,
    /// Frames simulated in all.
    pub total_frames: u32,
    /// Frames in one cycle ([`LoopParams::frames_for`]).
    pub frames_per_loop: u32,
    /// Frames of all with a part too fast for contact.
    pub fast_collider_frames: u32,
    /// Largest distance of a bound pin from its surface point at binding (m).
    pub pin_offset: f32,
}

/// Garment vertices within `reach` of the torso at rest above the
/// shoulder line minus 5 cm and inside the shoulder points minus 3 cm.
/// The torso alone, not the trapezius: the pins are bound to the torso
/// (the trapezius is a separate shell over it), and a pin held on the
/// trapezius's top would hold the shirt off the neck slope instead of
/// letting it settle there.
fn pick_pins(body: &CapsuleBody, torso: &ClothCollider, x: &[Point3], reach: f32) -> Vec<u32> {
    let half = 0.5 * body.params.shoulder_width - 0.03;
    (0..x.len() as u32)
        .filter(|&i| {
            let p = x[i as usize];
            p[1] > body.shoulder_y - 0.05
                && p[0].abs() < half
                && torso.query(p, reach).is_some_and(|h| h.signed_distance < reach)
        })
        .collect()
}

fn inside_count(x: &[Point3], cols: &[ClothCollider]) -> usize {
    x.iter()
        .filter(|&&p| cols.iter().any(|c| c.query(p, f32::INFINITY).is_some_and(|h| h.signed_distance < 0.0)))
        .count()
}

/// Steps one frame with the body moving to `pose`; returns the fastest
/// body vertex (m/s) and keeps `pose` in `prev`.
fn advance(
    sim: &mut ClothSim,
    cols: &mut [ClothCollider],
    pose: Vec<Vec<Point3>>,
    prev: &mut Vec<Vec<Point3>>,
    fdt: f32,
) -> Result<f32, WalkError> {
    let mut speed = 0.0f32;
    for (a, b) in pose.iter().zip(prev.iter()) {
        for (p, q) in a.iter().zip(b) {
            speed = speed.max(length(sub(*p, *q)) / fdt);
        }
    }
    let refs: Vec<Option<&[Point3]>> = pose.iter().map(|p| Some(&p[..])).collect();
    sim.step_frame_moving(cols, &refs)?;
    *prev = pose;
    Ok(speed)
}

fn pct(v: &mut [f32], q: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_unstable_by(f32::total_cmp);
    v[((v.len() - 1) as f32 * q).round() as usize]
}

/// Crossing face pairs of the garment in shape `x`.
fn crossing_count(x: &[Point3], tris: &[[u32; 3]]) -> usize {
    crate::ops::cloth::crossings_triangles(x, tris).len()
}

/// Strain and penetrations of the garment in shape `x` on the body in
/// pose `pose`, measured as [`ClothSim::report`] does (penetrations of the
/// free vertices `free`, any depth inside a closed part), with colliders
/// built for that pose: for frames changed after simulating (the blend).
fn shape_report(
    body: &CapsuleBody,
    mesh: &Mesh,
    tris: &[[u32; 3]],
    free: &[bool],
    x: &[Point3],
    pose: &[Vec<Point3>],
    old: &FrameReport,
) -> Result<FrameReport, WalkError> {
    let strain = crate::ops::cloth::strain_report(mesh, x, 0)?;
    let cols: Vec<ClothCollider> = body
        .parts
        .iter()
        .zip(pose)
        .filter_map(|(part, p)| ClothCollider::from_triangles(p.clone(), part.triangles.clone()))
        .collect();
    let (mut penetrations, mut max_pen) = (0usize, 0.0f32);
    for (p, _) in x.iter().zip(free).filter(|(_, &f)| f) {
        let mut inside = 0.0f32;
        for c in &cols {
            if let Some(h) = c.query(*p, f32::INFINITY) {
                if h.signed_distance < 0.0 {
                    inside = inside.max(-h.signed_distance);
                }
            }
        }
        if inside > 0.0 {
            penetrations += 1;
            max_pen = max_pen.max(inside);
        }
    }
    Ok(FrameReport {
        max_strain: strain.max_strain,
        p95_strain: strain.p95_strain,
        penetrations,
        penetrations_by_part: cols.iter().map(|c| inside_count(x, std::slice::from_ref(c))).collect(),
        max_penetration: max_pen,
        fast_collider: old.fast_collider,
        // Counted again where `old` counted them.
        crossings: old.crossings.map(|_| crossing_count(x, tris)),
        body_speed: old.body_speed,
    })
}

/// Nearest point of a set, by a uniform grid (cell `cell`), searched in
/// growing shells of cells until a shell cannot hold anything nearer.
struct NearestGrid<'a> {
    pts: &'a [Point3],
    cell: f32,
    map: std::collections::HashMap<[i32; 3], Vec<u32>>,
}

impl<'a> NearestGrid<'a> {
    fn new(pts: &'a [Point3], cell: f32) -> Self {
        let mut map: std::collections::HashMap<[i32; 3], Vec<u32>> = std::collections::HashMap::new();
        for (i, p) in pts.iter().enumerate() {
            map.entry(Self::key(p, cell)).or_default().push(i as u32);
        }
        NearestGrid { pts, cell, map }
    }

    fn key(p: &Point3, cell: f32) -> [i32; 3] {
        p.map(|c| libm::floorf(c / cell) as i32)
    }

    /// Index of the nearest point (ties: the lower index); `None` if empty.
    fn nearest(&self, p: Point3) -> Option<usize> {
        if self.pts.is_empty() {
            return None;
        }
        let k = Self::key(&p, self.cell);
        let mut best: Option<(f32, u32)> = None;
        for r in 0i32..64 {
            // Everything within r cells of p's cell; a point further out is
            // at least r * cell away.
            if let Some((d2, _)) = best {
                if (r as f32 - 1.0) * self.cell > d2.sqrt() {
                    break;
                }
            }
            for dx in -r..=r {
                for dy in -r..=r {
                    for dz in -r..=r {
                        if dx.abs().max(dy.abs()).max(dz.abs()) != r {
                            continue;
                        }
                        let Some(v) = self.map.get(&[k[0] + dx, k[1] + dy, k[2] + dz]) else { continue };
                        for &i in v {
                            let d = sub(self.pts[i as usize], p);
                            let d2 = dot(d, d);
                            if best.is_none_or(|(b, j)| d2 < b || (d2 == b && i < j)) {
                                best = Some((d2, i));
                            }
                        }
                    }
                }
            }
        }
        best.map(|(_, i)| i as usize).or_else(|| {
            // Far from every cell searched: the plain search.
            (0..self.pts.len()).min_by(|&a, &b| {
                let (da, db) = (sub(self.pts[a], p), sub(self.pts[b], p));
                dot(da, da).total_cmp(&dot(db, db))
            })
        })
    }
}

/// Simulates `garment` on `body` doing `motion` and keeps one seamless
/// cycle:
///
/// 1. `settle_frames` frames in the rest pose ([`CapsuleBody::rest_joints`]), the limbs
///    growing from `grow_from` of their radius to full size over the first
///    two thirds, then the pins are bound to the torso
///    ([`ClothSim::bind_pins`]);
/// 2. `lower_frames` frames (if any) in which only the arms lower from rest
///    to the motion's first pose, then `ramp_cycles` cycles in which the
///    pose blends from there into the motion (smoothstep);
/// 3. `cycles` cycles of the motion; the last one is kept, with its
///    reports, and compared with the state after it ([`LoopClosure`]). If
///    `blend_frames` > 0 and the closure's largest distance is over
///    `blend_above_mm`, the kept cycle's last `blend_frames` frames are
///    cross-faded (smoothstep) into the cycle before's, whose last frame
///    runs on into the kept cycle's first frame; the changed frames'
///    reports are measured again.
///
/// `opts` is the cloth (its `fps` is replaced by `lp.fps`). Results are in
/// the garment's vertex order. `progress(done, total)` is called after
/// every frame; returning [`ControlFlow::Break`] stops the run with
/// [`WalkError::Cancelled`]. The run is bounded by [`MAX_TOTAL_FRAMES`]
/// and [`MAX_KEPT_POINTS`].
pub fn run_loop(
    body: &CapsuleBody,
    garment: &WornGarment,
    motion: &Motion,
    opts: &ClothOptions,
    lp: &LoopParams,
    progress: &mut dyn FnMut(u32, u32) -> ControlFlow<()>,
) -> Result<LoopResult, WalkError> {
    motion.validate()?;
    let f = lp.frames_for(motion);
    lp.validate(f)?;
    check_garment(&garment.positions, &garment.triangles)?;
    let nv = garment.positions.len();
    let kept_points = f as u64 * (nv + body.vertex_count()) as u64;
    if kept_points > MAX_KEPT_POINTS {
        return Err(WalkError::BadOption(
            "frames_per_loop",
            format!("times the garment and body vertices is {kept_points}, over {MAX_KEPT_POINTS}"),
        ));
    }
    let flat: Vec<u32> = garment.triangles.iter().flatten().copied().collect();
    let mesh = Mesh::from_triangles(&garment.positions, &flat)
        .map_err(|e| WalkError::BadOption("garment", format!("is not a valid mesh: {e}")))?;
    if mesh.vertex_slots() != nv {
        return Err(WalkError::BadOption("garment", "lost vertices when built".into()));
    }
    let mut o = opts.clone();
    o.fps = lp.fps;
    let fdt = 1.0 / lp.fps;
    let rest = body.rest_joints();
    // Body at rest, limbs thin.
    let start = body.posed(&rest, lp.grow_from);
    let mut cols: Vec<ClothCollider> = Vec::with_capacity(body.parts.len());
    for (part, p) in body.parts.iter().zip(&start) {
        cols.push(
            ClothCollider::from_triangles_moving(p.clone(), part.triangles.clone())
                .ok_or_else(|| WalkError::BadOption("body", format!("part {} has no triangles", part.name)))?,
        );
    }
    let start_inside = inside_count(&garment.positions, &cols);
    let pins = match &garment.pins {
        Some(p) => {
            let mut p = p.clone();
            p.sort_unstable();
            p.dedup();
            if let Some(&bad) = p.iter().find(|&&i| i as usize >= nv) {
                return Err(WalkError::BadOption("pins", format!("pin {bad} is past the {nv} vertices")));
            }
            p
        }
        None => {
            let full = ClothCollider::from_triangles(body.parts[0].local.clone(), body.parts[0].triangles.clone())
                .ok_or_else(|| WalkError::BadOption("body", "torso has no triangles".into()))?;
            pick_pins(body, &full, &garment.positions, 0.008)
        }
    };
    let mut sim = match &garment.rest {
        RestShape::Input => ClothSim::new(&mesh, &pins, &o)?,
        RestShape::Rest(r) => ClothSim::with_rest(&mesh, r, &pins, &o)?,
    };
    let total = lp.settle_frames + lp.lower_frames + (lp.ramp_cycles + lp.cycles) * f;
    let mut done = 0u32;
    let mut tick = |done: u32| -> Result<(), WalkError> {
        match progress(done, total) {
            ControlFlow::Continue(()) => Ok(()),
            ControlFlow::Break(()) => Err(WalkError::Cancelled),
        }
    };
    let mut prev_body = start.clone();
    // 1. Settle; the limbs grow in.
    let grow_frames = (lp.settle_frames * 2 / 3).max(1);
    for k in 0..lp.settle_frames {
        let g = lerp(lp.grow_from, 1.0, smoothstep(0.0, grow_frames as f32, (k + 1) as f32));
        advance(&mut sim, &mut cols, body.posed(&rest, g), &mut prev_body, fdt)?;
        done += 1;
        tick(done)?;
    }
    let pins_bound = if pins.is_empty() { 0 } else { sim.bind_pins(&cols[0], 0, &pins)? };
    let pin_offset = sim.pin_binding_report().0;
    // 1b. Lower the arms alone (optional); the ramp then starts there.
    let mut lowered = rest;
    lowered.shoulder_abd = motion.joints(0.0).shoulder_abd;
    let from = if lp.lower_frames > 0 {
        for k in 0..lp.lower_frames {
            let j = rest.lerp(&lowered, smoothstep(0.0, lp.lower_frames as f32, (k + 1) as f32));
            advance(&mut sim, &mut cols, body.posed(&j, 1.0), &mut prev_body, fdt)?;
            done += 1;
            tick(done)?;
        }
        lowered
    } else {
        rest
    };
    // 2. Ramp in; 3. the cycles. Time 0 is the end of the settle; the
    // counted cycles start on a whole cycle, at phase 0. The phase is taken
    // from `k % f`, so every cycle's poses are the same bits.
    let ramp = lp.ramp_cycles * f;
    let joints_at = |k: u32| -> Joints {
        let m = motion.joints((k % f) as f32 / f as f32);
        if k < ramp {
            from.lerp(&m, smoothstep(0.0, ramp as f32, k as f32))
        } else {
            m
        }
    };
    let keep_from = ramp + (lp.cycles - 1) * f;
    // The cycle before the kept one (a full motion cycle, as cycles >= 2):
    // only its last frames, for the velocity into frame 0 and the blend.
    let b = lp.blend_frames as usize;
    let fi = f as usize;
    let before_from = keep_from - (b.max(1) as u32);
    let mut prev_cycle: Vec<Vec<Point3>> = Vec::with_capacity(b.max(1));
    let mut frames: Vec<Vec<Point3>> = Vec::with_capacity(fi + 1);
    let mut body_frames = Vec::with_capacity(if lp.keep_body { fi } else { 0 });
    let mut torso_frames: Vec<Vec<Point3>> = Vec::with_capacity(fi);
    let mut reports = Vec::with_capacity(fi);
    let mut fast_before = sim.fast_collider_frames();
    let mut last_speed = 0.0f32;
    let mut last_fast = false;
    let mut k = 0u32;
    loop {
        // Record the state at time k (phase k / f).
        if k >= before_from && k < keep_from {
            prev_cycle.push(sim.positions().to_vec());
        }
        if k >= keep_from {
            let x = sim.positions().to_vec();
            if k == keep_from + f {
                frames.push(x);
                break;
            }
            let refs: Vec<&ClothCollider> = cols.iter().collect();
            let r = sim.report_worst(&refs, 0);
            reports.push(FrameReport {
                max_strain: r.max_strain,
                p95_strain: r.p95_strain,
                penetrations: r.penetrations,
                penetrations_by_part: cols.iter().map(|c| inside_count(&x, std::slice::from_ref(c))).collect(),
                max_penetration: r.max_penetration,
                fast_collider: last_fast,
                crossings: lp.crossings.then(|| crossing_count(&x, &garment.triangles)),
                body_speed: last_speed,
            });
            if lp.keep_body {
                body_frames.push(prev_body.iter().flatten().copied().collect::<Vec<Point3>>());
            }
            torso_frames.push(prev_body[0].clone());
            frames.push(x);
        }
        last_speed = advance(&mut sim, &mut cols, body.posed(&joints_at(k + 1), 1.0), &mut prev_body, fdt)?;
        done += 1;
        tick(done)?;
        let fb = sim.fast_collider_frames();
        last_fast = fb > fast_before;
        fast_before = fb;
        k += 1;
    }
    // Closure: the state after the cycle (frames[f]) against frame 0; the
    // velocity into frame 0 (from the cycle before's last frame) against
    // the velocity out of the last frame.
    let end = frames.pop().expect("the state after the cycle");
    let mut dist: Vec<f32> = end.iter().zip(&frames[0]).map(|(a, b)| 1000.0 * length(sub(*a, *b))).collect();
    let rms = |v: &[f32]| (v.iter().map(|&d| d as f64 * d as f64).sum::<f64>() / v.len().max(1) as f64).sqrt() as f32;
    let rms_mm = rms(&dist);
    let max_mm = dist.iter().copied().fold(0.0, f32::max);
    let median_mm = pct(&mut dist, 0.5);
    let before = prev_cycle.last().expect("the frame before the kept cycle");
    let vel: Vec<f32> = (0..nv)
        .map(|i| {
            let v0 = scale(sub(frames[0][i], before[i]), lp.fps);
            let v1 = scale(sub(end[i], frames[fi - 1][i]), lp.fps);
            1000.0 * length(sub(v1, v0))
        })
        .collect();
    let mut closure = LoopClosure {
        max_mm,
        rms_mm,
        median_mm,
        vel_max_mm_s: vel.iter().copied().fold(0.0, f32::max),
        vel_rms_mm_s: rms(&vel),
        blended: false,
        blend_frames: 0,
        changed_frames: Vec::new(),
        blend_max_mm: 0.0,
    };
    if b > 0 && max_mm > lp.blend_above_mm {
        // prev_cycle holds the cycle before's last b frames: frame at of
        // the kept cycle pairs with prev_cycle[at - (fi - b)].
        let free: Vec<bool> = (0..nv as u32).map(|i| !sim.is_pinned(i)).collect();
        let mut most = 0.0f32;
        for j in 0..b {
            let w = if b == 1 { 1.0 } else { smoothstep(0.0, (b - 1) as f32, j as f32) };
            let at = fi - b + j;
            let mut moved = 0.0f32;
            for (p, q) in frames[at].iter_mut().zip(&prev_cycle[j]) {
                let d = scale(sub(*q, *p), w);
                moved = moved.max(length(d));
                *p = add(*p, d);
            }
            if moved > 0.0 {
                most = most.max(moved);
                closure.changed_frames.push(at as u32);
                let pose = body.posed(&joints_at(keep_from + at as u32), 1.0);
                reports[at] =
                    shape_report(body, &mesh, &garment.triangles, &free, &frames[at], &pose, &reports[at])?;
            }
        }
        closure.blended = true;
        closure.blend_frames = closure.changed_frames.len() as u32;
        closure.blend_max_mm = 1000.0 * most;
    }
    // Sliding on the torso: each garment vertex touching the torso below
    // the armpits at frame 0 is anchored to its nearest torso vertex; its
    // slide at a frame is how far its offset from that anchor changed
    // (the torso turns a few degrees at most, so the anchor's turn adds
    // well under a millimetre over the centimetre between them).
    let reach = o.thickness + 0.003;
    let torso0 = ClothCollider::from_triangles(torso_frames[0].clone(), body.parts[0].triangles.clone());
    let below = body.shoulder_y - 0.15;
    let touching: Vec<usize> = match &torso0 {
        Some(t) => (0..nv)
            .filter(|&i| {
                !sim.is_pinned(i as u32)
                    && frames[0][i][1] < below
                    && t.query(frames[0][i], reach).is_some_and(|h| h.signed_distance < reach)
            })
            .collect(),
        None => Vec::new(),
    };
    let grid = NearestGrid::new(&torso_frames[0], 0.02);
    let mut moves: Vec<f32> = touching
        .iter()
        .map(|&i| {
            let p = frames[0][i];
            let j = grid.nearest(p).unwrap_or(0);
            let off0 = sub(p, torso_frames[0][j]);
            (1..fi)
                .map(|fr| 1000.0 * length(sub(sub(frames[fr][i], torso_frames[fr][j]), off0)))
                .fold(0.0, f32::max)
        })
        .collect();
    let slide = ContactSlide {
        vertices: touching.len(),
        median_mm: pct(&mut moves, 0.5),
        p95_mm: pct(&mut moves, 0.95),
    };
    Ok(LoopResult {
        frames,
        body_frames,
        reports,
        closure,
        slide,
        pins,
        pins_bound,
        start_inside,
        total_frames: sim.frame(),
        frames_per_loop: f,
        fast_collider_frames: sim.fast_collider_frames(),
        pin_offset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(p: &[Point3], t: &[[u32; 3]]) -> f32 {
        t.iter()
            .map(|tr| {
                let [a, b, c] = tr.map(|i| p[i as usize]);
                dot(a, crate::math::cross(b, c)) / 6.0
            })
            .sum()
    }

    /// An A-pose wearer (arms 48 degrees down, past the old 45 degree
    /// limit) gets sleeves aimed down its arms, not the 40 degree default.
    #[test]
    fn jacket_thick_arms_are_accepted() {
        // A padded sleeve's upper arm (0.62 m round) builds and dresses.
        let p = BodyParams { arm_girth: 0.62, shoulder_width: 0.5, ..BodyParams::default() };
        let b = CapsuleBody::new(&p).unwrap();
        assert!(tshirt_on(&b, &p.tshirt_params(1500), REST_ARM_DEG).is_ok());
        assert!(BodyParams { arm_girth: 0.71, ..BodyParams::default() }.validate().is_err());
    }

    #[test]
    fn sleeves_follow_arms_48_degrees_down() {
        let p = BodyParams::default();
        let sleeve_deg = |deg: f32| {
            let mut b = CapsuleBody::new(&p).unwrap();
            b.set_rest_arms(deg);
            let g = tshirt_on(&b, &p.tshirt_params(2000), deg).unwrap();
            let j = b.shoulder_joints()[0];
            // The +X sleeve's points, by panel.
            let pts: Vec<Point3> = (0..g.positions.len())
                .filter(|&v| g.sewn.home[v].0 >= 2 && g.positions[v][0] > j[0])
                .map(|v| g.positions[v])
                .collect();
            let n = pts.len() as f32;
            let c = pts.iter().fold([0.0f32; 3], |m, q| add(m, *q));
            let d = sub(scale(c, 1.0 / n), j);
            libm::atan2f(-d[1], d[0]).to_degrees()
        };
        let (a40, a48) = (sleeve_deg(40.0), sleeve_deg(48.0));
        assert!(a48 - a40 > 5.0, "sleeves at 40: {a40} deg, at 48: {a48} deg");
    }

    #[test]
    fn body_parts_are_closed_and_outward() {
        let b = CapsuleBody::new(&BodyParams::default()).unwrap();
        assert_eq!(b.parts.len(), 10);
        for (part, p) in b.parts.iter().zip(b.posed(&b.rest_joints(), 1.0)) {
            let (open, nonman) = super::super::edge_report(&part.triangles);
            assert_eq!((open, nonman), (0, 0), "{}", part.name);
            assert!(volume(&p, &part.triangles) > 0.0, "{} faces inward", part.name);
        }
    }

    #[test]
    fn sizes_change_the_body() {
        for (chest, waist, shoulder_width) in [(0.78, 0.64, 0.36), (0.92, 0.76, 0.38), (1.30, 1.20, 0.50)] {
            let p = BodyParams { chest, waist, shoulder_width, ..BodyParams::default() };
            let b = CapsuleBody::new(&p).unwrap();
            let (pos, _) = b.torso();
            // The widest ring at chest height measures about the chest.
            let ring: Vec<&Point3> = pos.iter().filter(|q| (q[1] - 1.34).abs() < 0.004).collect();
            let seg = p.segments as usize;
            assert!(ring.len() >= seg);
            let r = &ring[..seg];
            let c: f32 = (0..seg).map(|i| length(sub(*r[(i + 1) % seg], *r[i]))).sum();
            assert!((c - chest).abs() < 0.02 * chest, "chest {chest}: ring {c}");
        }
        assert!(CapsuleBody::new(&BodyParams { chest: 3.0, ..BodyParams::default() }).is_err());
        // Shoulders too narrow for the chest: the arms would start inside.
        let narrow = BodyParams { chest: 1.30, waist: 1.20, ..BodyParams::default() };
        assert!(matches!(CapsuleBody::new(&narrow), Err(WalkError::BadOption("shoulder_width", _))));
    }

    /// Going outward from the neck at depth `z0` (x from 0.09 to the
    /// shoulder joint), how far the top of the torso, trapezius and
    /// shoulder ball dips and rises again (m): the divot between trapezius
    /// and shoulder. Vertical rays at (x, z0), the highest surface hit; a
    /// ray that finds nothing above the joint's height has fallen into a
    /// crevice, and counts as infinitely deep.
    fn shoulder_dip(b: &CapsuleBody, z0: f32) -> f32 {
        let (jx, jy) = (b.shoulder[0][0], b.shoulder[0][1]);
        let r = b.params.arm_girth / std::f32::consts::TAU;
        let tris: Vec<[Point3; 3]> = [&b.parts[0], &b.parts[9]]
            .iter()
            .flat_map(|p| p.triangles.iter().map(|t| t.map(|v| p.local[v as usize])))
            .filter(|t| {
                let (lo, hi) = t.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), q| (lo.min(q[2]), hi.max(q[2])));
                lo <= z0 && z0 <= hi
            })
            .collect();
        let (mut lowest, mut dip) = (f32::INFINITY, 0.0f32);
        let mut x = 0.09;
        while x <= jx {
            let mut top = f32::NEG_INFINITY;
            for [a, p, c] in &tris {
                let det = (p[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (p[2] - a[2]);
                if det.abs() < 1e-12 {
                    continue;
                }
                let u = ((x - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (z0 - a[2])) / det;
                let v = ((p[0] - a[0]) * (z0 - a[2]) - (x - a[0]) * (p[2] - a[2])) / det;
                if u >= -1e-6 && v >= -1e-6 && u + v <= 1.0 + 1e-6 {
                    top = top.max(a[1] + u * (p[1] - a[1]) + v * (c[1] - a[1]));
                }
            }
            let rz = r * r - z0 * z0 - (x - jx) * (x - jx);
            if rz > 0.0 {
                top = top.max(jy + rz.sqrt());
            }
            if top < jy {
                return f32::INFINITY;
            }
            lowest = lowest.min(top);
            dip = dip.max(top - lowest);
            x += 0.001;
        }
        dip
    }

    /// Body sizes the shoulder tests run on: (chest, waist, shoulder width,
    /// height, arm girth, shoulder inset).
    const SHOULDER_BODIES: [(f32, f32, f32, f32, f32, f32); 7] = [
        (0.78, 0.64, 0.36, 1.5, 0.27, -0.25),
        (0.92, 0.76, 0.38, 1.7, 0.27, -0.25),
        (1.10, 0.95, 0.46, 1.9, 0.27, -0.25),
        // Thin arms (the smallest girth): the trapezius keeps its depth.
        (0.92, 0.76, 0.38, 1.7, 0.18, -0.25),
        (0.78, 0.64, 0.36, 1.5, 0.18, -0.25),
        // The shoulder inset's range ends (inside needs wider shoulders,
        // or the joint would sit in the chest).
        (0.92, 0.76, 0.38, 1.7, 0.27, -1.0),
        (0.92, 0.76, 0.46, 1.7, 0.27, 1.0),
    ];

    fn shoulder_body(k: usize) -> CapsuleBody {
        let (chest, waist, shoulder_width, height, arm_girth, shoulder_inset) = SHOULDER_BODIES[k];
        let p = BodyParams { chest, waist, shoulder_width, height, arm_girth, shoulder_inset, ..BodyParams::default() };
        CapsuleBody::new(&p).unwrap()
    }

    #[test]
    fn shoulder_has_no_divot() {
        for k in 0..SHOULDER_BODIES.len() {
            let b = shoulder_body(k);
            for z0 in [0.0, 0.02, -0.02, 0.04, -0.04, 0.06, -0.06] {
                let d = shoulder_dip(&b, z0);
                assert!(d < 0.003, "body {:?} z {z0}: dips {:.1} mm", SHOULDER_BODIES[k], d * 1000.0);
            }
        }
    }

    fn full_size(b: &CapsuleBody) -> Vec<ClothCollider> {
        b.parts
            .iter()
            .zip(b.posed(&b.rest_joints(), 1.0))
            .map(|(p, x)| ClothCollider::from_triangles(x, p.triangles.clone()).unwrap())
            .collect()
    }

    #[test]
    fn tshirt_starts_outside_full_size_limbs() {
        // The shirt as sewn, against every part at full size (the loop
        // starts with thinner limbs; this is the stricter check).
        for k in 0..3 {
            let b = shoulder_body(k);
            let g = tshirt_for(&b, 1500).unwrap();
            assert_eq!(inside_count(&g.positions, &full_size(&b)), 0, "body {:?}", SHOULDER_BODIES[k]);
        }
    }

    #[test]
    fn a_point_inside_is_lifted_out() {
        let b = CapsuleBody::new(&BodyParams::default()).unwrap();
        let cols = full_size(&b);
        let g = tshirt_for(&b, 1500).unwrap();
        let mut x = g.positions.clone();
        // One point 5 mm inside the front of the chest, one deep in the
        // chest, one in the trapezius where it overlaps the torso.
        let near = (0..x.len())
            .filter(|&i| x[i][0].abs() < 0.05 && x[i][2] > 0.0)
            .min_by(|&i, &j| (x[i][1] - (b.shoulder_y - 0.2)).abs().total_cmp(&(x[j][1] - (b.shoulder_y - 0.2)).abs()))
            .unwrap();
        let h = cols[0].query(x[near], 0.1).unwrap();
        x[near] = sub(h.point, scale(h.normal, 0.005));
        let (deep, yoke) = ((near + 1) % x.len(), (near + 2) % x.len());
        x[deep] = [0.0, b.shoulder_y - 0.15, 0.0];
        x[yoke] = [0.12, b.shoulder_y + 0.01, 0.0];
        assert_eq!(inside_count(&x, &cols), 3);
        let before = x.clone();
        let (lifted, stuck) = lift_out(&mut x, &cols);
        assert_eq!((lifted, stuck), (3, 0));
        assert_eq!(inside_count(&x, &cols), 0);
        for (i, (p, q)) in x.iter().zip(&before).enumerate() {
            if ![near, deep, yoke].contains(&i) {
                assert_eq!(p.map(f32::to_bits), q.map(f32::to_bits), "point {i} moved");
            }
        }
        // The near one comes out about where it went in.
        assert!(length(sub(x[near], h.point)) < 0.01, "{:?} vs {:?}", x[near], h.point);
    }

    #[test]
    fn a_shirt_with_nothing_inside_comes_back_bit_identical() {
        let b = CapsuleBody::new(&BodyParams::default()).unwrap();
        let cols = full_size(&b);
        let g = tshirt_for(&b, 1500).unwrap();
        assert_eq!(inside_count(&g.positions, &cols), 0);
        let mut x = g.positions.clone();
        assert_eq!(lift_out(&mut x, &cols), (0, 0));
        let bits = |p: &[Point3]| p.iter().map(|q| q.map(f32::to_bits)).collect::<Vec<_>>();
        assert_eq!(bits(&x), bits(&g.positions));
        // And as placed: only the points that were inside moved.
        let (fp, ft) = b.form_with_arms(REST_ARM_DEG);
        let raw = tshirt(&b.params.tshirt_params(1500), Some((&fp, &ft))).unwrap();
        for (i, (p, q)) in g.positions.iter().zip(&raw.positions).enumerate() {
            if inside_count(&[*q], &cols) == 0 {
                assert_eq!(p.map(f32::to_bits), q.map(f32::to_bits), "point {i} moved");
            }
        }
    }

    #[test]
    fn trapezius_leaves_the_chest_measure_alone() {
        // The form the shirt is sewn on measures the torso's chest, with or
        // without the trapezius, so a tight shirt the torso took still
        // places (ease 0.12, the walker's old default).
        let b = CapsuleBody::new(&BodyParams::default()).unwrap();
        let (fp, ft) = b.form_with_arms(REST_ARM_DEG);
        let torso = super::super::form::FormFit::measure(b.torso().0).unwrap();
        let mut tp = b.params.tshirt_params(1500);
        tp.chest = b.params.chest + 0.12;
        let g = tshirt(&tp, Some((&fp, &ft))).unwrap();
        assert!(g.fit_warning().is_none(), "{:?}", g.fit_warning());
        assert_eq!(crate::ops::cloth::crossings_triangles(&g.positions, &g.triangles), Vec::<[u32; 2]>::new());
        let fit = super::super::form::FormFit::measure(&fp[..b.parts[0].local.len()]).unwrap();
        assert_eq!((fit.half_width, fit.half_depth), (torso.half_width, torso.half_depth));
    }

    #[test]
    fn motions_loop_exactly() {
        let b = CapsuleBody::new(&BodyParams::default()).unwrap();
        for m in [Motion::Still, Motion::Sway(SwayParams::default()), Motion::Walk(WalkParams::default())] {
            let a = b.posed(&m.joints(0.0), 1.0);
            let c = b.posed(&m.joints(3.0), 1.0);
            let most = a.iter().flatten().zip(c.iter().flatten()).map(|(p, q)| length(sub(*p, *q))).fold(0.0, f32::max);
            assert!(most < 1e-5, "{m:?}: {most}");
        }
        // The walk swings the arms about ±25°: the wrists move forward and back.
        let w = Motion::Walk(WalkParams::default());
        let z: Vec<f32> = (0..4).map(|k| b.wrists(&w.joints(k as f32 / 4.0))[0][2]).collect();
        assert!(z[3] - z[1] > 0.3, "{z:?}");
    }

    #[test]
    fn tshirt_fits_the_body() {
        let mut b = CapsuleBody::new(&BodyParams::default()).unwrap();
        let g = tshirt_for(&b, 1500).unwrap();
        assert!(g.fit_warning().is_none(), "{:?}", g.fit_warning());
        // Sewn around the arms: no panel passes through another.
        assert_eq!(crate::ops::cloth::crossings_triangles(&g.positions, &g.triangles), Vec::<[u32; 2]>::new());
        // The sleeves' cuffs lie out along the rest arms.
        let cuffs = border_loop_centres(&g.positions, &g.triangles);
        assert!(cuffs.iter().any(|c| c[0] > 0.25) && cuffs.iter().any(|c| c[0] < -0.25), "{cuffs:?}");
        let start = b.posed(&b.rest_joints(), LoopParams::default().grow_from);
        let cols: Vec<ClothCollider> = b
            .parts
            .iter()
            .zip(start)
            .map(|(p, x)| ClothCollider::from_triangles(x, p.triangles.clone()).unwrap())
            .collect();
        assert_eq!(inside_count(&g.positions, &cols), 0);
        assert!(!g.pins.is_empty());
        let aimed = b.aim_arms_at_sleeves(&g.positions, &g.triangles).unwrap();
        assert!(aimed[0].unwrap()[0] > 0.2 && aimed[1].unwrap()[0] < -0.2, "{aimed:?}");
        // A bad index or position is refused, not a panic, and changes nothing.
        let before = b.rest_joints();
        assert!(b.aim_arms_at_sleeves(&g.positions, &[[0, 1, g.positions.len() as u32]]).is_err());
        let mut nan = g.positions.clone();
        nan[0][0] = f32::NAN;
        assert!(b.aim_arms_at_sleeves(&nan, &g.triangles).is_err());
        assert_eq!(b.rest_joints(), before);
    }

    #[test]
    fn knit_jersey_is_valid() {
        let o = knit_jersey();
        assert!(o.validate().is_ok());
        assert_eq!((o.stretch, o.shear, o.bend, o.substeps, o.self_collision), (200.0, 10.0, 3e-7, 64, true));
        assert_eq!(BodyParams::default().shoulder_inset, -0.25);
        let tp = BodyParams::default().tshirt_params(6000);
        assert_eq!((tp.chest, tp.hem_flare), (0.92 + SHIRT_EASE, SHIRT_HEM_FLARE));
        assert!(tp.validate().is_ok());
    }

    #[test]
    fn pattern_rest_runs_and_differs() {
        let b = CapsuleBody::new(&BodyParams::default()).unwrap();
        let g = tshirt_for(&b, 600).unwrap();
        let o = ClothOptions { substeps: 8, ..ClothOptions::default() };
        let lp = LoopParams { frames_per_loop: 6, cycles: 2, settle_frames: 3, lower_frames: 2, ..LoopParams::default() };
        let go = |wg: &WornGarment| {
            run_loop(&b, wg, &Motion::Sway(SwayParams::default()), &o, &lp, &mut |_, _| ControlFlow::Continue(())).unwrap()
        };
        let input = go(&WornGarment::from_tshirt(&g));
        for bend in [false, true] {
            let r = go(&WornGarment::from_tshirt(&g).with_rest(RestShape::pattern(&g, bend)));
            assert_eq!(r.total_frames, 3 + 2 + 3 * 6);
            assert!(r.frames.iter().flatten().all(|p| p.iter().all(|c| c.is_finite())));
            assert_ne!(r.frames, input.frames, "bend {bend}");
        }
    }

    #[test]
    fn loop_keeps_input_order_and_reports() {
        let b = CapsuleBody::new(&BodyParams::default()).unwrap();
        let g = tshirt_for(&b, 600).unwrap();
        let mut wg = WornGarment::from_tshirt(&g);
        // Reverse the vertex order: results come back in the given order.
        let n = wg.positions.len() as u32;
        wg.positions.reverse();
        for t in &mut wg.triangles {
            *t = t.map(|i| n - 1 - i);
        }
        wg.pins = wg.pins.map(|p| p.iter().map(|&i| n - 1 - i).collect());
        let o = ClothOptions { substeps: 8, ..ClothOptions::default() };
        let lp = LoopParams {
            frames_per_loop: 6,
            cycles: 2,
            settle_frames: 3,
            blend_frames: 3,
            blend_above_mm: 0.0,
            crossings: true,
            ..LoopParams::default()
        };
        let mut calls = 0;
        let r = run_loop(&b, &wg, &Motion::Sway(SwayParams::default()), &o, &lp, &mut |_, _| {
            calls += 1;
            ControlFlow::Continue(())
        })
        .unwrap();
        assert_eq!(calls, 3 + 3 * 6);
        assert_eq!(r.total_frames, 21);
        assert_eq!(r.frames.len(), 6);
        assert_eq!(r.reports.len(), 6);
        assert_eq!(r.body_frames[0].len(), b.vertex_count());
        assert!(r.frames.iter().all(|f| f.len() == n as usize));
        // Pinned vertices sit on the torso (input order kept).
        let p0 = wg.pins.as_ref().unwrap()[0] as usize;
        assert!(length(sub(r.frames[0][p0], wg.positions[p0])) < 0.05);
        // A 3-frame blend: its first frame has weight 0, so 2 change.
        assert!(r.closure.blended);
        assert_eq!((r.closure.blend_frames, &r.closure.changed_frames[..]), (2, &[4u32, 5][..]));
        assert!(r.closure.max_mm.is_finite() && r.closure.vel_rms_mm_s.is_finite());
        assert_eq!(r.pins_bound, r.pins.len());
        // Crossings every frame, the blended frames measured again.
        assert!(r.reports.iter().all(|x| x.crossings.is_some()));
        let mut free: Vec<bool> = vec![true; n as usize];
        r.pins.iter().for_each(|&p| free[p as usize] = false);
        let flat: Vec<u32> = wg.triangles.iter().flatten().copied().collect();
        let mesh = Mesh::from_triangles(&wg.positions, &flat).unwrap();
        let sway = Motion::Sway(SwayParams::default());
        let at5 = b.posed(&sway.joints(5.0 / 6.0), 1.0);
        let again = shape_report(&b, &mesh, &wg.triangles, &free, &r.frames[5], &at5, &r.reports[5]).unwrap();
        assert_eq!(again, r.reports[5]);
        assert_eq!(
            r.reports[5].max_strain,
            crate::ops::cloth::strain_report(&mesh, &r.frames[5], 0).unwrap().max_strain
        );
        // Deterministic; the body can be left out.
        let lean = LoopParams { keep_body: false, ..lp.clone() };
        let r2 = run_loop(&b, &wg, &sway, &o, &lean, &mut |_, _| ControlFlow::Continue(())).unwrap();
        assert_eq!(r.frames, r2.frames);
        assert_eq!(r.reports, r2.reports);
        assert!(r2.body_frames.is_empty());
        // Cancelled from the progress callback.
        let stop = run_loop(&b, &wg, &sway, &o, &lp, &mut |done, _| {
            if done >= 5 {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        assert_eq!(stop, Err(WalkError::Cancelled));
    }

    #[test]
    fn bad_options_are_refused() {
        let b = CapsuleBody::new(&BodyParams::default()).unwrap();
        let wg = WornGarment::new(vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
        let o = ClothOptions::default();
        let go = &mut |_: u32, _: u32| ControlFlow::Continue(());
        let refused = |lp: LoopParams, wg: &WornGarment, go: &mut dyn FnMut(u32, u32) -> ControlFlow<()>| match run_loop(&b, wg, &Motion::Still, &o, &lp, go) {
            Err(WalkError::BadOption(k, _)) => k,
            other => panic!("{other:?}"),
        };
        let d = LoopParams::default;
        assert_eq!(refused(LoopParams { frames_per_loop: 30, blend_frames: 30, ..d() }, &wg, go), "blend_frames");
        // Still's own period, 2 s at 30 fps: 60 frames.
        assert_eq!(refused(LoopParams { blend_frames: 60, ..d() }, &wg, go), "blend_frames");
        // One cycle would compare (and blend) the kept cycle with the ramp.
        assert_eq!(refused(LoopParams { cycles: 1, ..d() }, &wg, go), "cycles");
        assert_eq!(refused(LoopParams { ramp_cycles: 0, ..d() }, &wg, go), "ramp_cycles");
        assert_eq!(refused(LoopParams { lower_frames: 10_001, ..d() }, &wg, go), "lower_frames");
        // Bounded: total frames and kept points.
        assert_eq!(refused(LoopParams { frames_per_loop: 1000, cycles: 30, ..d() }, &wg, go), "frames_per_loop");
        let big = WornGarment::new(vec![[0.0; 3]; 400_000], vec![[0, 1, 2]]);
        assert_eq!(refused(LoopParams { frames_per_loop: 30, ..d() }, &big, go), "frames_per_loop");
        let wg5 = WornGarment::new(vec![[0.0; 3]; 3], vec![[0, 1, 5]]);
        assert_eq!(refused(d(), &wg5, go), "garment");
        let pin_past = WornGarment::new(vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], vec![[0, 1, 2]]).with_pins(vec![7]);
        assert_eq!(refused(d(), &pin_past, go), "pins");
    }
}
