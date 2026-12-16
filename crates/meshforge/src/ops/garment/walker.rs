//! A garment on a moving wearer: an abstract capsule body (a mannequin of
//! rounded parts, no head and no anatomy), a looping motion for it (a
//! standing sway or an in-place walk) and a loop runner that simulates a
//! garment on it with [`ClothSim::step_frame_moving`] and keeps one cycle
//! that plays back seamlessly.
//!
//! - [`CapsuleBody`]: a torso with its neck (one closed lofted surface of
//!   elliptical rings, the shape of the built-in [`dress_form`](super::dress_form)
//!   scaled to [`BodyParams`]), and per side an upper arm, a forearm (to the
//!   wrist), a thigh and a shin, each a closed tapered capsule. Every part is
//!   its own moving [`ClothCollider`], so no union is needed. Y up, facing
//!   +Z, the wearer's left on +X (as [`tshirt`]).
//! - [`Motion`]: joint angles as periodic functions of the loop phase
//!   (`libm` trigonometry, so every platform gets the same bits), so any
//!   whole number of cycles returns to the same pose exactly.
//! - [`run_loop`]: the garment ([`WornGarment`], or [`tshirt`] sized to the
//!   body by [`BodyParams::tshirt_params`]) settles in the rest pose (arms
//!   [`REST_ARM_DEG`] below horizontal, or aimed at the garment's cuffs by
//!   [`CapsuleBody::aim_arms_at_sleeves`]) while the limbs grow in from
//!   thinner, its pins are then bound to the torso, the
//!   motion ramps in, `cycles` cycles run and the last one is kept, in the
//!   garment's own vertex order, with a per-frame report and how well it
//!   closes ([`LoopClosure`]; optionally blended over its last frames).

use super::tshirt::{tshirt, Garment, TshirtParams};
use super::GarmentError;
use crate::math::{add, dot, length, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;
use crate::ops::cloth::{ClothCollider, ClothError, ClothOptions, ClothSim};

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
    /// Upper arm circumference (default 0.27; 0.18..=0.5).
    pub arm_girth: f32,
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
}

impl std::fmt::Display for WalkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WalkError::BadOption(k, why) => write!(f, "walker {k} {why}"),
            WalkError::Garment(e) => write!(f, "{e}"),
            WalkError::Cloth(e) => write!(f, "{e}"),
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
        check("arm_girth", self.arm_girth, 0.18, 0.5)?;
        if !(16..=128).contains(&self.segments) {
            return Err(WalkError::BadOption(
                "segments",
                format!("must be in 16..=128 (got {})", self.segments),
            ));
        }
        Ok(())
    }

    /// A [`tshirt`] sized to this body: the chest with 12 cm of ease, the
    /// shoulders as wide as the body's, the length and armhole scaled with
    /// the height, the sleeve opening with the arm, `target_vertices`
    /// vertices.
    pub fn tshirt_params(&self, target_vertices: u32) -> TshirtParams {
        let s = self.height / 1.70;
        let d = TshirtParams::default();
        TshirtParams {
            chest: self.chest + 0.12,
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
    /// Arms out from straight down (default 24: room under the arm for the
    /// sleeve and the side of the shirt).
    pub arm_hang_deg: f32,
    /// Scales every motion away from the hanging pose (default 1).
    pub amplitude: f32,
}

impl Default for SwayParams {
    fn default() -> Self {
        SwayParams {
            shift: 0.02,
            roll_deg: 2.5,
            twist_deg: 3.0,
            bob: 0.004,
            arm_swing_deg: 5.0,
            arm_hang_deg: 24.0,
            amplitude: 1.0,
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
    /// Arms out from straight down (default 24: room under the arm for the
    /// sleeve and the side of the shirt).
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
}

impl Default for WalkParams {
    fn default() -> Self {
        WalkParams {
            arm_swing_deg: 25.0,
            arm_hang_deg: 24.0,
            elbow_deg: 15.0,
            leg_swing_deg: 22.0,
            knee_deg: 40.0,
            twist_deg: 6.0,
            bob: 0.015,
            sway: 0.012,
            lean_deg: 3.0,
            amplitude: 1.0,
        }
    }
}

/// A looping motion of the body. One cycle is one loop of
/// [`LoopParams`] (`frames_per_loop / fps` seconds): for the walk, two
/// steps.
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

impl Motion {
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
    /// The parameters it was built from.
    pub params: BodyParams,
    /// Torso first, then per side (left, right) upper arm, forearm, thigh,
    /// shin.
    pub parts: Vec<BodyPart>,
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
    /// Shoulder line height (the top of the shoulders).
    pub shoulder_y: f32,
    /// Rest pose of the upper arms: (out from straight down, forward), per
    /// side ([`CapsuleBody::aim_arms`]).
    rest_arms: [(f32, f32); 2],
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
    /// Builds the body at rest; see the module docs.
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
            [y(1.452), 0.08, 0.06],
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
        let r_arm = p.arm_girth / std::f32::consts::TAU;
        let joint_x = p.shoulder_width * 0.5 - 0.25 * r_arm;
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
    /// the points aimed at.
    pub fn aim_arms_at_sleeves(&mut self, positions: &[Point3], triangles: &[[u32; 3]]) -> [Option<Point3>; 2] {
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
        best
    }

    /// The torso (with the neck) at rest: a form for [`tshirt`].
    pub fn torso(&self) -> (&[Point3], &[[u32; 3]]) {
        (&self.parts[0].local, &self.parts[0].triangles)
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
        let t = &self.parts[0];
        out.push(
            t.local
                .iter()
                .map(|&p| {
                    let f = self.torso_frame(j, smoothstep(self.twist_from, self.twist_to, p[1]));
                    add(mat_apply(&f.r, p), f.o)
                })
                .collect(),
        );
        for (part, f) in self.parts[1..].iter().zip(&limbs) {
            out.push(
                part.local
                    .iter()
                    .map(|&p| add(mat_apply(&f.r, grow_limb(p, part.length, grow)), f.o))
                    .collect(),
            );
        }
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
    // Hook: the cloth-rest branch adds a rest separate from the start shape
    // (`ClothSim::with_rest`: pattern lengths, flat panels); a variant for
    // it goes here and `run_loop` builds the sim with it.
    #[default]
    Input,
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
}

/// A [`tshirt`] sized to `body` ([`BodyParams::tshirt_params`]) and placed
/// on its torso.
pub fn tshirt_for(body: &CapsuleBody, target_vertices: u32) -> Result<Garment, WalkError> {
    let (p, t) = body.torso();
    Ok(tshirt(&body.params.tshirt_params(target_vertices), Some((p, t)))?)
}

/// How the loop is run; see [`run_loop`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct LoopParams {
    /// Frames in one cycle (default 30; 4..=1000).
    pub frames_per_loop: u32,
    /// Frames per second (default 30). The cycle lasts
    /// `frames_per_loop / fps` seconds; this overrides
    /// [`ClothOptions::fps`].
    pub fps: f32,
    /// Cycles simulated; the last is kept (default 3; 1..=100).
    pub cycles: u32,
    /// Frames standing in the rest pose first (default 24; at least 2). The
    /// arms grow in over the first two thirds; then the pins are bound.
    pub settle_frames: u32,
    /// Cycles over which the motion ramps in from the rest pose before the
    /// counted ones (default 1).
    pub ramp_cycles: u32,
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
}

impl Default for LoopParams {
    fn default() -> Self {
        LoopParams {
            frames_per_loop: 30,
            fps: 30.0,
            cycles: 3,
            settle_frames: 24,
            ramp_cycles: 1,
            grow_from: 0.4,
            blend_frames: 0,
            blend_above_mm: 2.0,
            crossings: false,
        }
    }
}

impl LoopParams {
    fn validate(&self) -> Result<(), WalkError> {
        if !(4..=1000).contains(&self.frames_per_loop) {
            return Err(WalkError::BadOption("frames_per_loop", format!("must be in 4..=1000 (got {})", self.frames_per_loop)));
        }
        check("fps", self.fps, 1.0, 1000.0)?;
        if !(1..=100).contains(&self.cycles) {
            return Err(WalkError::BadOption("cycles", format!("must be in 1..=100 (got {})", self.cycles)));
        }
        if !(2..=10_000).contains(&self.settle_frames) || self.ramp_cycles > 100 {
            return Err(WalkError::BadOption("settle_frames", "must be in 2..=10000 (ramp_cycles at most 100)".into()));
        }
        check("grow_from", self.grow_from, 0.3, 1.0)?;
        if self.blend_frames >= self.frames_per_loop {
            return Err(WalkError::BadOption("blend_frames", "must be below frames_per_loop".into()));
        }
        if self.ramp_cycles + self.cycles < 2 {
            return Err(WalkError::BadOption("cycles", "cycles + ramp_cycles must be at least 2 (closure needs the cycle before)".into()));
        }
        check("blend_above_mm", self.blend_above_mm, 0.0, 1e6)
    }
}

/// One kept frame's measures.
#[derive(Clone, Debug, PartialEq)]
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
    /// Frames blended (0 if not).
    pub blend_frames: u32,
    /// Largest change the blend made to a vertex (mm; 0 if not blended).
    pub blend_max_mm: f32,
}

/// Contact sliding: for the garment vertices touching the torso below the
/// armpits at the kept cycle's first frame, how far each slides over the
/// cycle relative to the torso surface under it (its largest change of
/// offset from its nearest torso vertex). Carried cloth stays near 0.
#[derive(Clone, Debug, PartialEq)]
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
pub struct LoopResult {
    /// The kept cycle: `frames_per_loop` frames of garment positions in
    /// the input vertex order (frame 0 at phase 0).
    pub frames: Vec<Vec<Point3>>,
    /// The body's vertices per kept frame (all parts in order, see
    /// [`CapsuleBody::parts`]).
    pub body_frames: Vec<Vec<Point3>>,
    /// Per kept frame.
    pub reports: Vec<FrameReport>,
    /// Loop closure (raw, and whether a blend was used).
    pub closure: LoopClosure,
    /// Contact sliding over the kept cycle.
    pub slide: ContactSlide,
    /// The pins bound to the torso.
    pub pins: Vec<u32>,
    /// Garment vertices inside a body part at the start (arms grown in from
    /// [`LoopParams::grow_from`]; more than 0 means the garment does not
    /// fit the rest pose).
    pub start_inside: usize,
    /// Frames simulated in all.
    pub total_frames: u32,
    /// Frames of all with a part too fast for contact.
    pub fast_collider_frames: u32,
    /// Largest distance of a bound pin from its surface point at binding (m).
    pub pin_offset: f32,
}

/// Garment vertices within `reach` of the torso at rest above the
/// shoulder line minus 5 cm and inside the shoulder points minus 3 cm.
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

/// Simulates `garment` on `body` doing `motion` and keeps one seamless
/// cycle:
///
/// 1. `settle_frames` frames in the rest pose ([`CapsuleBody::rest_joints`]), the limbs
///    growing from `grow_from` of their radius to full size over the first
///    two thirds, then the pins are bound to the torso
///    ([`ClothSim::bind_pins`]);
/// 2. `ramp_cycles` cycles in which the pose blends from rest into the
///    motion (smoothstep);
/// 3. `cycles` cycles of the motion; the last one is kept, with its
///    reports, and compared with the state after it ([`LoopClosure`]). If
///    `blend_frames` > 0 and the closure's largest distance is over
///    `blend_above_mm`, the kept cycle's last `blend_frames` frames are
///    cross-faded (smoothstep) into the cycle before's, whose last frame
///    runs on into the kept cycle's first frame.
///
/// `opts` is the cloth (its `fps` is replaced by `lp.fps`). Results are in
/// the garment's vertex order. `progress(done, total)` is called after
/// every frame.
pub fn run_loop(
    body: &CapsuleBody,
    garment: &WornGarment,
    motion: &Motion,
    opts: &ClothOptions,
    lp: &LoopParams,
    progress: &mut dyn FnMut(u32, u32),
) -> Result<LoopResult, WalkError> {
    lp.validate()?;
    motion.validate()?;
    let nv = garment.positions.len();
    if garment.triangles.iter().flatten().any(|&i| i as usize >= nv) {
        return Err(WalkError::BadOption("garment", "has a triangle index past its vertices".into()));
    }
    let flat: Vec<u32> = garment.triangles.iter().flatten().copied().collect();
    let mesh = Mesh::from_triangles(&garment.positions, &flat)
        .map_err(|e| WalkError::BadOption("garment", format!("is not a valid mesh: {e}")))?;
    if mesh.vertex_slots() != nv {
        return Err(WalkError::BadOption("garment", "lost vertices when built".into()));
    }
    let mut o = opts.clone();
    o.fps = lp.fps;
    let f = lp.frames_per_loop;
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
            p
        }
        None => {
            let full = ClothCollider::from_triangles(body.parts[0].local.clone(), body.parts[0].triangles.clone())
                .ok_or_else(|| WalkError::BadOption("body", "torso has no triangles".into()))?;
            pick_pins(body, &full, &garment.positions, 0.008)
        }
    };
    let mut sim = match garment.rest {
        RestShape::Input => ClothSim::new(&mesh, &pins, &o)?,
    };
    let total = lp.settle_frames + (lp.ramp_cycles + lp.cycles) * f;
    let mut done = 0u32;
    let mut prev_body = start.clone();
    // 1. Settle; the limbs grow in.
    let grow_frames = (lp.settle_frames * 2 / 3).max(1);
    for k in 0..lp.settle_frames {
        let g = lerp(lp.grow_from, 1.0, smoothstep(0.0, grow_frames as f32, (k + 1) as f32));
        advance(&mut sim, &mut cols, body.posed(&rest, g), &mut prev_body, fdt)?;
        done += 1;
        progress(done, total);
    }
    let bound = sim.bind_pins(&cols[0], 0, &pins)?;
    debug_assert_eq!(bound, pins.len());
    let pin_offset = sim.pin_binding_report().0;
    // 2. Ramp in; 3. the cycles. Time 0 is the end of the settle; the
    // counted cycles start on a whole cycle, at phase 0.
    let ramp = lp.ramp_cycles * f;
    let joints_at = |k: u32| -> Joints {
        let phase = k as f32 / f as f32;
        let m = motion.joints(phase);
        if k < ramp {
            rest.lerp(&m, smoothstep(0.0, ramp as f32, k as f32))
        } else {
            m
        }
    };
    let keep_from = ramp + (lp.cycles - 1) * f;
    let mut prev_cycle: Vec<Vec<Point3>> = Vec::new();
    let mut frames: Vec<Vec<Point3>> = Vec::with_capacity(f as usize);
    let mut body_frames = Vec::with_capacity(f as usize);
    let mut reports = Vec::with_capacity(f as usize);
    let mut fast_before = sim.fast_collider_frames();
    let mut last_speed = 0.0f32;
    let mut last_fast = false;
    let crossings = |x: &[Point3]| -> Option<usize> {
        // Hook: `ops::cloth::crossings` (cloth-report) replaces this.
        let m = Mesh::from_triangles(x, &flat).ok()?;
        Some(crate::ops::self_intersections(&m, usize::MAX).within_shell)
    };
    let mut k = 0u32;
    loop {
        // Record the state at time k (phase k / f).
        if k + f >= keep_from && k < keep_from {
            prev_cycle.push(sim.positions().to_vec());
        }
        if k >= keep_from {
            let x = sim.positions().to_vec();
            if k == keep_from + f {
                frames.push(x);
                break;
            }
            let refs: Vec<&ClothCollider> = cols.iter().collect();
            let r = sim.report(&refs);
            reports.push(FrameReport {
                max_strain: r.max_strain,
                p95_strain: r.p95_strain,
                penetrations: r.penetrations,
                penetrations_by_part: cols.iter().map(|c| inside_count(&x, std::slice::from_ref(c))).collect(),
                max_penetration: r.max_penetration,
                fast_collider: last_fast,
                crossings: if lp.crossings { crossings(&x) } else { None },
                body_speed: last_speed,
            });
            body_frames.push(prev_body.iter().flatten().copied().collect::<Vec<Point3>>());
            frames.push(x);
        }
        last_speed = advance(&mut sim, &mut cols, body.posed(&joints_at(k + 1), 1.0), &mut prev_body, fdt)?;
        done += 1;
        progress(done, total);
        let fb = sim.fast_collider_frames();
        last_fast = fb > fast_before;
        fast_before = fb;
        k += 1;
    }
    // Closure: the state after the cycle (frames[f]) against frame 0; the
    // velocity into frame 0 (from the cycle before's last frame) against
    // the velocity out of the last frame.
    let end = frames.pop().expect("the state after the cycle");
    let fi = f as usize;
    let mut dist: Vec<f32> = end.iter().zip(&frames[0]).map(|(a, b)| 1000.0 * length(sub(*a, *b))).collect();
    let rms = |v: &[f32]| (v.iter().map(|&d| d as f64 * d as f64).sum::<f64>() / v.len().max(1) as f64).sqrt() as f32;
    let rms_mm = rms(&dist);
    let max_mm = dist.iter().copied().fold(0.0, f32::max);
    let median_mm = pct(&mut dist, 0.5);
    let before = &prev_cycle[fi - 1];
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
        blend_max_mm: 0.0,
    };
    let b = lp.blend_frames as usize;
    if b > 0 && max_mm > lp.blend_above_mm {
        let mut most = 0.0f32;
        for j in 0..b {
            let w = if b == 1 { 1.0 } else { smoothstep(0.0, (b - 1) as f32, j as f32) };
            let at = fi - b + j;
            for (p, q) in frames[at].iter_mut().zip(&prev_cycle[at]) {
                let d = scale(sub(*q, *p), w);
                most = most.max(length(d));
                *p = add(*p, d);
            }
        }
        closure.blended = true;
        closure.blend_frames = b as u32;
        closure.blend_max_mm = 1000.0 * most;
    }
    // Sliding on the torso: each garment vertex touching the torso below
    // the armpits at frame 0 is anchored to its nearest torso vertex; its
    // slide at a frame is how far its offset from that anchor changed
    // (the torso turns a few degrees at most, so the anchor's turn adds
    // well under a millimetre over the centimetre between them).
    let reach = o.thickness + 0.003;
    let nt = body.parts[0].local.len();
    let torso0 = ClothCollider::from_triangles(body_frames[0][..nt].to_vec(), body.parts[0].triangles.clone());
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
    let mut moves: Vec<f32> = touching
        .iter()
        .map(|&i| {
            let p = frames[0][i];
            let j = (0..nt)
                .min_by(|&a, &b| {
                    let (da, db) = (sub(body_frames[0][a], p), sub(body_frames[0][b], p));
                    dot(da, da).total_cmp(&dot(db, db))
                })
                .unwrap_or(0);
            let off0 = sub(p, body_frames[0][j]);
            (1..fi)
                .map(|fr| 1000.0 * length(sub(sub(frames[fr][i], body_frames[fr][j]), off0)))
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
        start_inside,
        total_frames: sim.frame(),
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

    #[test]
    fn body_parts_are_closed_and_outward() {
        let b = CapsuleBody::new(&BodyParams::default()).unwrap();
        assert_eq!(b.parts.len(), 9);
        for (part, p) in b.parts.iter().zip(b.posed(&b.rest_joints(), 1.0)) {
            let (open, nonman) = super::super::edge_report(&part.triangles);
            assert_eq!((open, nonman), (0, 0), "{}", part.name);
            assert!(volume(&p, &part.triangles) > 0.0, "{} faces inward", part.name);
        }
    }

    #[test]
    fn sizes_change_the_body() {
        for (chest, waist) in [(0.78, 0.64), (0.92, 0.76), (1.30, 1.20)] {
            let p = BodyParams { chest, waist, ..BodyParams::default() };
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
        let cuffs = b.aim_arms_at_sleeves(&g.positions, &g.triangles);
        assert!(cuffs[0].unwrap()[0] > 0.2 && cuffs[1].unwrap()[0] < -0.2, "{cuffs:?}");
        let start = b.posed(&b.rest_joints(), LoopParams::default().grow_from);
        let cols: Vec<ClothCollider> = b
            .parts
            .iter()
            .zip(start)
            .map(|(p, x)| ClothCollider::from_triangles(x, p.triangles.clone()).unwrap())
            .collect();
        assert_eq!(inside_count(&g.positions, &cols), 0);
        assert!(!g.pins.is_empty());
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
        let lp = LoopParams { frames_per_loop: 6, cycles: 2, settle_frames: 3, blend_frames: 2, blend_above_mm: 0.0, ..LoopParams::default() };
        let mut calls = 0;
        let r = run_loop(&b, &wg, &Motion::Sway(SwayParams::default()), &o, &lp, &mut |_, _| calls += 1).unwrap();
        assert_eq!(calls, 3 + 3 * 6);
        assert_eq!(r.total_frames, 21);
        assert_eq!(r.frames.len(), 6);
        assert_eq!(r.reports.len(), 6);
        assert_eq!(r.body_frames[0].len(), b.vertex_count());
        assert!(r.frames.iter().all(|f| f.len() == n as usize));
        // Pinned vertices sit on the torso (input order kept).
        let p0 = wg.pins.as_ref().unwrap()[0] as usize;
        assert!(length(sub(r.frames[0][p0], wg.positions[p0])) < 0.05);
        assert!(r.closure.blended && r.closure.blend_frames == 2);
        assert!(r.closure.max_mm.is_finite() && r.closure.vel_rms_mm_s.is_finite());
        // Deterministic.
        let r2 = run_loop(&b, &wg, &Motion::Sway(SwayParams::default()), &o, &lp, &mut |_, _| {}).unwrap();
        assert_eq!(r.frames, r2.frames);
    }

    #[test]
    fn bad_options_are_refused() {
        let b = CapsuleBody::new(&BodyParams::default()).unwrap();
        let wg = WornGarment::new(vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
        let o = ClothOptions::default();
        let bad = LoopParams { blend_frames: 30, ..LoopParams::default() };
        assert!(matches!(run_loop(&b, &wg, &Motion::Still, &o, &bad, &mut |_, _| {}), Err(WalkError::BadOption("blend_frames", _))));
        let wg = WornGarment::new(vec![[0.0; 3]; 3], vec![[0, 1, 5]]);
        assert!(matches!(run_loop(&b, &wg, &Motion::Still, &o, &LoopParams::default(), &mut |_, _| {}), Err(WalkError::BadOption("garment", _))));
    }
}
