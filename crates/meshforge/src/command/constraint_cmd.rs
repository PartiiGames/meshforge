//! Rig constraints: `constraint_add`, `constraint_set`, `constraint_remove`
//! and `constraint_bake` ([`crate::constraints`]).
//!
//! Constraints are part of an object's pose ([`super::ObjectPose`]): they
//! run on top of its keys and rotations whenever it is shown (preview,
//! `query`, posed export), follow it through `duplicate`, `separate` and
//! undo, and never touch the mesh. glTF has none, so `constraint_bake`
//! samples what they do into a plain action.

use super::constraint_types::*;
use super::pose_cmd::unknown_joint_in;
use super::types::*;
use super::{NamedTarget, ObjectPose, Saved, Session, SessionAction, SessionObject};
use crate::anim::{Curve, Interpolation, Path, Trs, MAX_ACTIONS, MAX_KEYS, MAX_TIME};
use crate::constraints::{
    AxisRanges, ConstrainedPose, ConstrainedRig, ConstraintError, ConstraintKind, RigConstraint,
    RotationMix, SignedAxis, Space, Target as RigTarget, TransformMix,
};
use crate::math::{
    mat4_from_trs, mat4_inverse, mat4_mul, mat4_transform_point, Aabb, Mat4, MAT4_IDENTITY,
};
use crate::scene_graph::Affine;
use crate::Skeleton;
use serde_json::Value;
use std::collections::BTreeMap;

/// Longest constraint name.
const MAX_NAME: usize = 128;
/// Most constraints on one object.
pub const MAX_CONSTRAINTS: usize = 1024;
/// Most solver steps of one IK constraint.
const MAX_IK_ITERATIONS: u32 = 1000;
/// Most joint samples (frames x joints) one `constraint_bake` writes.
pub const MAX_BAKE_SAMPLES: u64 = 1 << 22;
/// Most work one `constraint_bake` may cost: frames x (joints + 4 x
/// constraints + chain joints x solver steps, twice with limits). A unit
/// takes up to about 200 ns, so about 10 s (measured by the ignored test
/// `largest_bakes_take_about_ten_seconds`).
pub const MAX_BAKE_WORK: u64 = 1 << 26;
/// Default solver steps.
const IK_ITERATIONS: u32 = 100;
/// A baked channel that stays this close to no change is left out.
const BAKE_EPS: f32 = 1e-6;

/// One constraint of an object ([`ObjectPose::constraints`]).
#[derive(Clone, Debug, PartialEq)]
pub struct JointConstraint {
    /// Unique name on the object.
    pub name: String,
    /// The joint it moves (`ik`: the tip).
    pub joint: String,
    /// Its settings.
    pub settings: ConstraintArg,
    /// `child_of`: the inverse kept when it was made.
    pub(crate) inverse: Option<Mat4>,
}

/// Constraints ready to run on one skeleton.
struct Rig {
    rig: ConstrainedRig,
    /// World matrices of the points and objects they target.
    externals: Vec<Mat4>,
    /// `externals` entries that are objects, with [`place_of`] them.
    objects: Vec<(usize, String, Mat4)>,
    /// Target objects that are not in the session, or have no place.
    missing: Vec<String>,
}

/// Where object `o` is as a target, before its keyed transform: the centre
/// of its box (an empty, camera or light: its origin), turned and scaled like
/// the object. `None` for what has neither (hair, a mesh without vertices).
fn place_of(o: &SessionObject) -> Option<Mat4> {
    placed(o, None)
}

/// [`place_of`] `o` with the move `back` made first.
fn placed(o: &SessionObject, back: Option<&Affine>) -> Option<Mat4> {
    let mut f = o.frame();
    if let Some(back) = back.filter(|_| o.node().is_some()) {
        f = back.mul(&f);
    }
    let b = if o.shared().is_some() {
        o.set_bounds_at(&f)
    } else if let Some(back) = back {
        let m = &o.mesh;
        Aabb::from_points(m.vertices().map(|v| back.point(m.position(v))))
    } else {
        o.mesh.bounding_box()
    };
    let t = match b {
        Some(b) => b.center().map(f64::from),
        None if o.is_node_only() => f.t,
        None => return None,
    };
    Some(Affine { m: f.m, t }.to_mat4())
}

fn transform_of(o: Option<&SessionObject>) -> Mat4 {
    o.and_then(|o| o.pose.as_ref())
        .map_or(MAT4_IDENTITY, ObjectPose::object_matrix)
}

fn type_name(t: ConstraintType) -> &'static str {
    use ConstraintType::*;
    match t {
        CopyLocation => "copy_location",
        CopyRotation => "copy_rotation",
        CopyScale => "copy_scale",
        CopyTransforms => "copy_transforms",
        LimitLocation => "limit_location",
        LimitRotation => "limit_rotation",
        LimitScale => "limit_scale",
        DampedTrack => "damped_track",
        TrackTo => "track_to",
        StretchTo => "stretch_to",
        ChildOf => "child_of",
        Ik => "ik",
    }
}

/// The settings each type takes besides `type`, `influence` and `mute`.
fn keys_of(t: ConstraintType) -> &'static [&'static str] {
    use ConstraintType::*;
    match t {
        CopyLocation => &[
            "target",
            "target_object",
            "space",
            "target_space",
            "axes",
            "invert",
            "offset",
        ],
        CopyRotation => &[
            "target",
            "target_object",
            "target_euler",
            "space",
            "target_space",
            "axes",
            "invert",
            "mix",
        ],
        CopyScale => &[
            "target",
            "target_object",
            "space",
            "target_space",
            "axes",
            "offset",
            "power",
            "uniform",
        ],
        CopyTransforms => &[
            "target",
            "target_object",
            "target_euler",
            "space",
            "target_space",
            "mix",
        ],
        LimitLocation | LimitRotation | LimitScale => &["space", "x", "y", "z"],
        DampedTrack => &["target", "target_object", "track_axis"],
        TrackTo => &["target", "target_object", "track_axis", "up_axis", "up"],
        StretchTo => &[
            "target",
            "target_object",
            "track_axis",
            "rest_length",
            "bulge",
        ],
        ChildOf => &[
            "target",
            "target_object",
            "target_euler",
            "inverse",
            "use_location",
            "use_rotation",
            "use_scale",
        ],
        Ik => &[
            "target",
            "target_object",
            "chain_length",
            "pole",
            "pole_object",
            "pole_angle",
            "iterations",
            "tolerance",
            "limits",
            "max_stretch",
        ],
    }
}

/// [`keys_of`] by type name.
pub(super) fn keys_of_name(name: &str) -> Option<&'static [&'static str]> {
    let t = serde_json::from_value(Value::String(name.into())).ok()?;
    Some(keys_of(t))
}

fn space(s: Option<SpaceArg>, default: Space) -> Space {
    match s {
        Some(SpaceArg::World) => Space::World,
        Some(SpaceArg::Pose) => Space::Pose,
        Some(SpaceArg::Local) => Space::Local,
        None => default,
    }
}

fn axis_index(a: Axis) -> usize {
    match a {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    }
}

fn axis_set(a: &Option<Vec<Axis>>, default: bool) -> [bool; 3] {
    match a {
        None => [default; 3],
        Some(l) => {
            let mut out = [false; 3];
            for &x in l {
                out[axis_index(x)] = true;
            }
            out
        }
    }
}

fn signed(a: Option<SignedAxisArg>) -> SignedAxis {
    use SignedAxisArg::*;
    let (axis, negative) = match a.unwrap_or(Y) {
        X => (0, false),
        Y => (1, false),
        Z => (2, false),
        NegX => (0, true),
        NegY => (1, true),
        NegZ => (2, true),
    };
    SignedAxis { axis, negative }
}

fn check_ranges(field: &str, r: &AxisRanges, unit: &str) -> Result<(), CommandError> {
    for (k, r) in ["x", "y", "z"].iter().zip(r) {
        if let Some([lo, hi]) = r {
            let ok =
                lo.is_finite() && hi.is_finite() && lo <= hi && lo.abs() <= 1e9 && hi.abs() <= 1e9;
            if !ok {
                return Err(CommandError::invalid_with(
                    &format!("{field}.{k}"),
                    format!("[{lo}, {hi}] is not a range"),
                    format!("[min, max] {unit}, min <= max, within ±1e9"),
                    "equal ends hold the axis still; leave the axis out to free it",
                ));
            }
        }
    }
    Ok(())
}

/// A number in `lo..=hi`.
fn within(field: &str, v: Option<f32>, lo: f32, hi: f32) -> Result<(), CommandError> {
    match v {
        Some(v) if !(v >= lo && v <= hi) => Err(CommandError::invalid_with(
            field,
            format!("{v} is outside {lo}..={hi}"),
            format!("{lo}..={hi}"),
            "",
        )),
        _ => Ok(()),
    }
}

/// `base` with the keys `set` gives.
fn merged(base: &ConstraintArg, set: &ConstraintArg) -> ConstraintArg {
    let mut b = base.clone();
    // A new target of one kind replaces the other kind.
    if set.target.is_some() || set.target_object.is_some() {
        (b.target, b.target_object) = (None, None);
    }
    if set.pole.is_some() || set.pole_object.is_some() {
        (b.pole, b.pole_object) = (None, None);
    }
    macro_rules! take {
        ($($k:ident)*) => {{
            // Names every key, so a new one cannot be forgotten.
            let ConstraintArg { $($k),* } = set.clone();
            $(if $k.is_some() { b.$k = $k; })*
        }};
    }
    take!(kind target target_object target_euler influence mute space target_space axes invert offset mix power uniform x y z track_axis up_axis up rest_length bulge inverse use_location use_rotation use_scale chain_length pole pole_object pole_angle iterations tolerance limits max_stretch);
    b
}

/// Checks `a`'s values (names are checked by [`Session::constraint_rig`]).
fn check_settings(prefix: &str, a: &ConstraintArg) -> Result<ConstraintType, CommandError> {
    let at = |k: &str| format!("{prefix}.{k}");
    let Some(kind) = a.kind else {
        return Err(CommandError::invalid_with(
            &at("type"),
            "names no constraint type",
            "one of copy_location, copy_rotation, copy_scale, copy_transforms, limit_location, limit_rotation, limit_scale, damped_track, track_to, stretch_to, child_of, ik",
            "e.g. {\"type\":\"ik\",\"target\":\"hand_ctrl\",\"chain_length\":2}",
        ));
    };
    let keys = keys_of(kind);
    if let Ok(Value::Object(m)) = serde_json::to_value(a) {
        for k in m.keys() {
            if !matches!(k.as_str(), "type" | "influence" | "mute") && !keys.contains(&k.as_str()) {
                return Err(CommandError::invalid_with(
                    &at(k),
                    format!("{} takes no {k}", type_name(kind)),
                    format!("type, influence, mute, {}", keys.join(", ")),
                    "",
                ));
            }
        }
    }
    within(&at("influence"), a.influence, 0.0, 1.0)?;
    let need_target = keys.contains(&"target");
    match (&a.target, &a.target_object) {
        (Some(_), Some(_)) => {
            return Err(CommandError::invalid_with(
                &at("target_object"),
                "give target or target_object, not both",
                "target: a joint or a point, or target_object: an object",
                "",
            ))
        }
        (None, None) if need_target => {
            return Err(CommandError::invalid_with(
                &at("target"),
                format!("{} needs a target", type_name(kind)),
                "target: a joint name or an [x, y, z] point, or target_object: an object name",
                "e.g. \"target\":\"hand_ctrl\"",
            ))
        }
        _ => {}
    }
    if a.pole.is_some() && a.pole_object.is_some() {
        return Err(CommandError::invalid_with(
            &at("pole_object"),
            "give pole or pole_object, not both",
            "pole: a joint or a point, or pole_object: an object",
            "",
        ));
    }
    for (k, t) in [("target", &a.target), ("pole", &a.pole)] {
        if let Some(TargetArg::Point(p)) = t {
            super::finite3(&at(k), *p)?;
        }
    }
    let point = matches!(a.target, Some(TargetArg::Point(_)));
    if let Some(e) = a.target_euler {
        super::angles3(&at("target_euler"), e)?;
        if !point {
            return Err(CommandError::invalid_with(
                &at("target_euler"),
                "only a point target takes a rotation",
                "target: [x, y, z] with target_euler",
                "a joint or an object has its own rotation",
            ));
        }
    }
    if point && kind == ConstraintType::CopyRotation && a.target_euler.is_none() {
        return Err(CommandError::invalid_with(
            &at("target_euler"),
            "a point has no rotation to copy",
            "target_euler: [rx, ry, rz] degrees, or a joint or object target",
            "",
        ));
    }
    if point && kind == ConstraintType::CopyScale {
        return Err(CommandError::invalid_with(
            &at("target"),
            "a point has no scale to copy",
            "a joint, or target_object",
            "",
        ));
    }
    if a.mix == Some(MixArg::Add) && kind != ConstraintType::CopyRotation {
        return Err(CommandError::invalid_with(
            &at("mix"),
            "only copy_rotation adds",
            "replace, before or after",
            "",
        ));
    }
    if a.power
        .is_some_and(|p| !(p.is_finite() && p.abs() <= 100.0))
    {
        return Err(CommandError::invalid_with(
            &at("power"),
            "must be a number within ±100",
            "-100..=100",
            "1 copies the scale, 0.5 its square root",
        ));
    }
    let limits: AxisRanges = [a.x, a.y, a.z];
    match kind {
        ConstraintType::LimitLocation
        | ConstraintType::LimitRotation
        | ConstraintType::LimitScale => {
            if limits == [None; 3] {
                return Err(CommandError::invalid_with(
                    &at("x"),
                    "limits no axis",
                    "x, y or z: [min, max]",
                    "e.g. \"x\":[0,150]",
                ));
            }
            let unit = if kind == ConstraintType::LimitRotation {
                "degrees"
            } else {
                ""
            };
            check_ranges(prefix, &limits, unit)?;
            if kind == ConstraintType::LimitScale && limits.iter().flatten().any(|r| r[0] < 0.0) {
                return Err(CommandError::invalid(prefix, "scale limits must be >= 0"));
            }
        }
        ConstraintType::TrackTo => {
            let up = axis_index(a.up_axis.unwrap_or(Axis::Z));
            if signed(a.track_axis).axis == up {
                return Err(CommandError::invalid_with(
                    &at("up_axis"),
                    "is the axis that points at the target",
                    "another axis than track_axis",
                    "track_axis defaults to y, up_axis to z",
                ));
            }
            if let Some(u) = a.up {
                super::finite3(&at("up"), u)?;
                if u == [0.0; 3] {
                    return Err(CommandError::invalid(&at("up"), "has no length"));
                }
            }
        }
        ConstraintType::StretchTo => {
            if a.rest_length.is_some_and(|l| !(l > 0.0 && l <= 1e9)) {
                return Err(CommandError::invalid_with(
                    &at("rest_length"),
                    "must be > 0 and <= 1e9",
                    "a length in scene units",
                    "leave it out for the distance to the target in bind pose",
                ));
            }
            within(&at("bulge"), a.bulge, 0.0, 100.0)?;
        }
        ConstraintType::Ik => {
            within(&at("pole_angle"), a.pole_angle, -1e6, 1e6)?;
            within(&at("max_stretch"), a.max_stretch, 1.0, 1e6)?;
            if a.tolerance.is_some_and(|t| !(t > 0.0 && t <= 1e9)) {
                return Err(CommandError::invalid(
                    &at("tolerance"),
                    "must be > 0 and <= 1e9",
                ));
            }
            if a.iterations
                .is_some_and(|i| !(1..=MAX_IK_ITERATIONS).contains(&i))
            {
                return Err(CommandError::invalid_with(
                    &at("iterations"),
                    format!("must be 1..={MAX_IK_ITERATIONS}"),
                    format!("1..={MAX_IK_ITERATIONS}"),
                    "the default 100 is enough for most chains",
                ));
            }
            if a.pole_angle.is_some() && a.pole.is_none() && a.pole_object.is_none() {
                return Err(CommandError::invalid_with(
                    &at("pole_angle"),
                    "needs a pole",
                    "pole or pole_object",
                    "",
                ));
            }
            let limited = a.limits.as_ref().is_some_and(|l| !l.is_empty());
            for (j, r) in a.limits.iter().flatten() {
                check_ranges(&at(&format!("limits.{j}")), &[r.x, r.y, r.z], "degrees")?;
            }
            if limited && a.max_stretch.is_some_and(|s| s > 1.0) {
                return Err(CommandError::invalid_with(
                    &at("max_stretch"),
                    "a chain with limits does not stretch",
                    "limits or max_stretch",
                    "",
                ));
            }
        }
        _ => {}
    }
    Ok(kind)
}

impl Session {
    /// The objects a constraint command acts on: `object`, or every
    /// skinned object bound to `skeleton`; with the skeleton's name.
    fn constraint_objects(
        &self,
        object: Option<&str>,
        skeleton: Option<&str>,
    ) -> Result<(Vec<usize>, String), CommandError> {
        let idx = self.pose_targets(object.map(Into::into), skeleton.map(Into::into))?;
        for &i in &idx {
            let o = &self.objects[i];
            let bound = o
                .skeleton
                .as_deref()
                .is_some_and(|s| self.skeleton(s).is_some());
            if !bound || o.mesh.skin_weights().is_none() {
                return Err(CommandError::invalid_with(
                    "object",
                    format!("'{}' is not skinned, so it has no joints to constrain", o.name),
                    "a skinned object (auto_weights, vertex_group_assign with skeleton, or an imported rigged .glb)",
                    "weight it to a skeleton first",
                ));
            }
        }
        let skel = self.objects[idx[0]].skeleton.clone().unwrap_or_default();
        Ok((idx, skel))
    }

    /// `list` compiled for skeleton `skel`. Errors name `field` (the
    /// constraint being added or changed is `list[at]`).
    fn constraint_rig<'a>(
        &'a self,
        list: &'a [JointConstraint],
        skel_name: &str,
        skel: &Skeleton,
        field: &str,
    ) -> Result<Rig, CommandError> {
        let mut externals = Vec::new();
        let mut objects = Vec::new();
        let mut missing = Vec::new();
        let mut out = Vec::with_capacity(list.len());
        // Many constraints may aim at one object.
        let mut places: BTreeMap<&str, Option<(Mat4, Mat4)>> = BTreeMap::new();
        let index: crate::hash::FxHashMap<&str, usize> = skel
            .bones
            .iter()
            .enumerate()
            .rev()
            .map(|(i, b)| (b.name.as_str(), i))
            .collect();
        let joint = |field: String, name: &str| {
            index
                .get(name)
                .copied()
                .ok_or_else(|| unknown_joint_in(&field, name, skel_name, skel))
        };
        for c in list {
            let a = &c.settings;
            let Some(kind) = a.kind else { continue };
            let j = joint("joint".into(), &c.joint)?;
            let mut mute = a.mute.unwrap_or(false);
            let mut target = |key: &str,
                              t: &Option<TargetArg>,
                              o: &'a Option<String>,
                              euler: Option<[f32; 3]>| {
                Ok::<_, CommandError>(match (t, o) {
                    (Some(TargetArg::Joint(n)), _) => {
                        Some(RigTarget::Joint(joint(format!("{field}.{key}"), n)?))
                    }
                    (Some(TargetArg::Point(p)), _) => {
                        let q = crate::anim::quat_from_euler_xyz_degrees(euler.unwrap_or([0.0; 3]));
                        externals.push(mat4_from_trs(*p, q, [1.0; 3]));
                        Some(RigTarget::External(externals.len() - 1))
                    }
                    (None, Some(n)) => {
                        let at = *places.entry(n).or_insert_with(|| {
                            let o = self.object(n)?;
                            let place = place_of(o)?;
                            Some((mat4_mul(&transform_of(Some(o)), &place), place))
                        });
                        match at {
                            Some((now, place)) => {
                                externals.push(now);
                                objects.push((externals.len() - 1, n.clone(), place));
                                Some(RigTarget::External(externals.len() - 1))
                            }
                            None => {
                                missing.push(n.clone());
                                None
                            }
                        }
                    }
                    (None, None) => None,
                })
            };
            let main = target("target", &a.target, &a.target_object, a.target_euler)?;
            if main.is_none() && keys_of(kind).contains(&"target") {
                // Its target object is gone: it does nothing.
                mute = true;
            }
            let t = main.unwrap_or(RigTarget::External(usize::MAX));
            let limits = [a.x, a.y, a.z];
            let world = space(a.space, Space::World);
            let local = space(a.space, Space::Local);
            let from = space(a.target_space, world);
            let kind = match kind {
                ConstraintType::CopyLocation => ConstraintKind::CopyLocation {
                    target: t,
                    axes: axis_set(&a.axes, true),
                    invert: axis_set(&a.invert, false),
                    offset: a.offset.unwrap_or(false),
                    space: world,
                    target_space: from,
                },
                ConstraintType::CopyRotation => ConstraintKind::CopyRotation {
                    target: t,
                    axes: axis_set(&a.axes, true),
                    invert: axis_set(&a.invert, false),
                    mix: match a.mix {
                        None | Some(MixArg::Replace) => RotationMix::Replace,
                        Some(MixArg::Add) => RotationMix::Add,
                        Some(MixArg::Before) => RotationMix::Before,
                        Some(MixArg::After) => RotationMix::After,
                    },
                    space: world,
                    target_space: from,
                },
                ConstraintType::CopyScale => ConstraintKind::CopyScale {
                    target: t,
                    axes: axis_set(&a.axes, true),
                    power: a.power.unwrap_or(1.0),
                    uniform: a.uniform.unwrap_or(false),
                    offset: a.offset.unwrap_or(false),
                    space: world,
                    target_space: from,
                },
                ConstraintType::CopyTransforms => ConstraintKind::CopyTransforms {
                    target: t,
                    mix: match a.mix {
                        Some(MixArg::Before) => TransformMix::Before,
                        Some(MixArg::After) => TransformMix::After,
                        _ => TransformMix::Replace,
                    },
                    space: world,
                    target_space: from,
                },
                ConstraintType::LimitLocation => ConstraintKind::LimitLocation {
                    limits,
                    space: world,
                },
                ConstraintType::LimitRotation => ConstraintKind::LimitRotation {
                    limits,
                    space: local,
                },
                ConstraintType::LimitScale => ConstraintKind::LimitScale {
                    limits,
                    space: local,
                },
                ConstraintType::DampedTrack => ConstraintKind::DampedTrack {
                    target: t,
                    axis: signed(a.track_axis),
                },
                ConstraintType::TrackTo => ConstraintKind::TrackTo {
                    target: t,
                    axis: signed(a.track_axis),
                    up_axis: axis_index(a.up_axis.unwrap_or(Axis::Z)),
                    up: a.up.unwrap_or([0.0, 1.0, 0.0]),
                },
                ConstraintType::StretchTo => ConstraintKind::StretchTo {
                    target: t,
                    axis: signed(a.track_axis),
                    rest_length: a.rest_length.unwrap_or(1.0),
                    bulge: a.bulge.unwrap_or(1.0),
                },
                ConstraintType::ChildOf => ConstraintKind::ChildOf {
                    target: t,
                    inverse: c.inverse.unwrap_or(MAT4_IDENTITY),
                    location: a.use_location.unwrap_or(true),
                    rotation: a.use_rotation.unwrap_or(true),
                    scale: a.use_scale.unwrap_or(true),
                },
                ConstraintType::Ik => ConstraintKind::Ik {
                    target: t,
                    chain_length: a.chain_length.unwrap_or(2) as usize,
                    pole: target("pole", &a.pole, &a.pole_object, None)?,
                    pole_angle: a.pole_angle.unwrap_or(0.0),
                    iterations: a.iterations.unwrap_or(IK_ITERATIONS),
                    tolerance: a.tolerance,
                    limits: a
                        .limits
                        .iter()
                        .flatten()
                        .map(|(n, r)| Ok((joint(format!("{field}.limits"), n)?, [r.x, r.y, r.z])))
                        .collect::<Result<_, CommandError>>()?,
                    max_stretch: a.max_stretch.unwrap_or(1.0),
                },
            };
            out.push(RigConstraint {
                joint: j,
                influence: a.influence.unwrap_or(1.0),
                mute,
                kind,
            });
        }
        let bone = |j: usize| skel.bones[j].name.as_str();
        let rig = ConstrainedRig::new(skel, out).map_err(|e| match e {
            ConstraintError::ChainTooLong { constraint, available } => CommandError::invalid_with(
                &format!("{field}.chain_length"),
                format!(
                    "'{}' has {available} joint(s) above it",
                    list[constraint].joint
                ),
                if available == 0 {
                    "a joint with a parent".to_string()
                } else {
                    format!("1..={available}, or 0 for all")
                },
                "ik goes on the joint that should reach the target (the hand, not the forearm); chain_length counts the joints above it that turn",
            ),
            ConstraintError::LimitOutsideChain { constraint, joint } => CommandError::invalid_with(
                &format!("{field}.limits"),
                format!(
                    "'{}' is not turned by the chain of '{}'",
                    bone(joint),
                    list[constraint].name
                ),
                "joints the chain turns (chain_length joints above the constrained one)",
                "raise chain_length, or leave the joint out",
            ),
            ConstraintError::SharedChain { first, second, joint } => CommandError::invalid_with(
                &format!("{field}.chain_length"),
                format!(
                    "'{}' and '{}' would both turn '{}'",
                    list[first].name,
                    list[second].name,
                    bone(joint)
                ),
                "ik chains that share no joint",
                "shorten one chain, or mute or remove the other constraint",
            ),
            ConstraintError::Cycle { joints } => {
                let names: Vec<&str> = joints.iter().chain(joints.first()).map(|&j| bone(j)).collect();
                CommandError::invalid_with(
                    &format!("{field}.target"),
                    format!("makes a loop: {} (each needs the next one first)", names.join(" -> ")),
                    "a target that does not depend on the joint: not itself, its descendants, or joints of its ik chain",
                    "use a control joint outside the chain (a child of the root), a point or an object",
                )
            }
            ConstraintError::NoJoint { .. } => CommandError::Internal {
                reason: e.to_string(),
            },
        })?;
        missing.sort();
        missing.dedup();
        Ok(Rig {
            rig,
            externals,
            objects,
            missing,
        })
    }

    /// `pose`'s joints with its constraints applied (`None` without
    /// constraints; checked ones always compile).
    pub(super) fn constrained_pose(
        &self,
        pose: &ObjectPose,
        skel: &Skeleton,
    ) -> Option<(ConstrainedRig, ConstrainedPose)> {
        if pose.constraints.is_empty() {
            return None;
        }
        let r = self
            .constraint_rig(&pose.constraints, "", skel, "constraint")
            .ok()?;
        let object = pose.object_matrix();
        let p = r
            .rig
            .evaluate(&pose.local_rotations(skel), &object, &r.externals);
        Some((r.rig, p))
    }

    /// Per bone, the skinning matrix of `pose` (constraints applied).
    pub(super) fn pose_skin(&self, pose: &ObjectPose, skel: &Skeleton) -> Vec<Mat4> {
        match self.constrained_pose(pose, skel) {
            Some((_, p)) => p
                .matrices()
                .iter()
                .enumerate()
                .map(|(j, m)| mat4_mul(m, &skel.inverse_bind(j).unwrap_or(MAT4_IDENTITY)))
                .collect(),
            None => skel.skin_matrices(&pose.local_rotations(skel)),
        }
    }

    /// Per bone, `pose`'s local transform (constraints applied).
    pub(super) fn pose_locals(&self, pose: &ObjectPose, skel: &Skeleton) -> Vec<Option<Mat4>> {
        match self.constrained_pose(pose, skel) {
            Some((r, p)) => r.locals(&p).0.iter().map(|t| Some(t.to_mat4())).collect(),
            None => pose.local_rotations(skel),
        }
    }

    /// Per joint of its skeleton, the local transform (on top of the bind,
    /// `None` at rest) object `name` is shown with: its pose, constraints
    /// applied. `None` if it is not bound to a skeleton.
    pub fn shown_joints(&self, name: &str) -> Option<Vec<Option<Mat4>>> {
        let o = self.object(name)?;
        let skel = self.skeleton(o.skeleton.as_deref()?)?;
        Some(match o.pose.as_ref() {
            Some(pose) => self.pose_locals(pose, skel),
            None => vec![None; skel.len()],
        })
    }

    /// `o`'s constraints as a reply (`None` when it has none).
    pub(super) fn constraints_info(&self, o: &SessionObject) -> Option<ConstraintsInfo> {
        let pose = o.pose.as_ref().filter(|p| !p.constraints.is_empty())?;
        let skel_name = o.skeleton.as_deref()?;
        let skel = self.skeleton(skel_name)?;
        let (rig, posed) = self.constrained_pose(pose, skel)?;
        let list = &pose.constraints;
        let object = pose.object_matrix();
        let ik = |i: usize| posed.ik.iter().find(|r| r.constraint == i);
        let mut joints = BTreeMap::new();
        let mut show = |j: usize| {
            joints.insert(
                skel.bones[j].name.clone(),
                mat4_transform_point(&object, posed.position(j)),
            );
        };
        for (i, c) in list.iter().enumerate() {
            if let Some(j) = skel.find(&c.joint) {
                show(j as usize);
            }
            rig.ik_chain(i).iter().for_each(|&j| show(j));
        }
        Some(ConstraintsInfo {
            skeleton: skel_name.into(),
            list: list
                .iter()
                .enumerate()
                .map(|(i, c)| ConstraintInfo {
                    name: c.name.clone(),
                    joint: c.joint.clone(),
                    constraint: c.settings.clone(),
                    distance: ik(i).map(|r| r.distance),
                    iterations: ik(i).map(|r| r.iterations).filter(|&n| n > 0),
                })
                .collect(),
            order: rig.order().iter().map(|&i| list[i].name.clone()).collect(),
            joints,
            objects: Vec::new(),
        })
    }

    /// Checks `list` on object `i` and stores it (one undo item).
    fn store_constraints(
        &mut self,
        tx: &mut Vec<Saved>,
        i: usize,
        list: Vec<JointConstraint>,
    ) -> String {
        let name = self.objects[i].name.clone();
        let old = self.objects[i].pose.clone();
        let mut pose = old.clone().unwrap_or_default();
        pose.constraints = list;
        tx.push(Saved::Pose {
            name: name.clone(),
            pose: old,
        });
        self.obj_mut(i).pose = (!pose.is_empty()).then_some(pose);
        name
    }

    /// The reply. `bends`: the constraint whose chain is new, which gets a
    /// warning if nothing says to which side it bends.
    fn constraint_result(
        &self,
        op: &str,
        object: Option<String>,
        idx: &[usize],
        changed: Vec<String>,
        bends: Option<&str>,
    ) -> CommandResult {
        let o = &self.objects[idx[0]];
        let mut info = self.constraints_info(o).unwrap_or_else(|| ConstraintsInfo {
            skeleton: o.skeleton.clone().unwrap_or_default(),
            ..Default::default()
        });
        let mut res = CommandResult {
            op: op.into(),
            ..Default::default()
        };
        if object.is_none() {
            info.objects = changed.clone();
        } else {
            let own = |o: &SessionObject| o.pose.as_ref().map_or(0, |p| p.constraints.len());
            let others: Vec<&str> = self
                .objects
                .iter()
                .filter(|x| x.name != o.name && x.skeleton == o.skeleton && own(x) != own(o))
                .filter(|x| x.mesh.skin_weights().is_some())
                .map(|x| x.name.as_str())
                .collect();
            if !others.is_empty() {
                res.warnings.push(format!(
                    "{} also bound to skeleton '{}' without the same constraints; use \"skeleton\":\"{}\" instead of object so the parts move together",
                    others.join(", "),
                    info.skeleton,
                    info.skeleton
                ));
            }
        }
        for ((name, size), c) in self.chain_sizes(o).iter().zip(&info.list) {
            let reach = c.distance.unwrap_or(0.0);
            let full = c.constraint.influence.unwrap_or(1.0) == 1.0;
            if full && reach > 1e-3 * size {
                res.warnings.push(format!(
                    "ik '{name}' stops {reach} short of its target (out of reach, or held by its limits)"
                ));
            }
        }
        if let Some(name) = bends.filter(|n| self.bends_freely(o, n)) {
            res.warnings.push(format!(
                "ik '{name}' has no pole and its limb is straight, so the side it bends to follows from the joints' axes and can differ from limb to limb (left and right too): set \"pole\" to a joint or point on the side the middle joint should go to"
            ));
        }
        let mut gone: BTreeMap<&str, Option<bool>> = BTreeMap::new();
        for c in o.pose.iter().flat_map(|p| &p.constraints) {
            for n in [&c.settings.target_object, &c.settings.pole_object]
                .into_iter()
                .flatten()
            {
                let gone = *gone
                    .entry(n)
                    .or_insert_with(|| self.object(n).map(|o| place_of(o).is_none()));
                if gone != Some(false) {
                    res.warnings.push(format!(
                        "constraint '{}' aims at '{n}', which {}: {}",
                        c.name,
                        if gone.is_none() {
                            "is not in the session"
                        } else {
                            "has no vertices"
                        },
                        if c.settings.pole_object.as_ref() == Some(n) {
                            "its pole does nothing"
                        } else {
                            "it does nothing"
                        }
                    ));
                }
            }
        }
        res.object = object;
        res.constraints = Some(info);
        res.changed_objects = changed;
        res
    }

    /// Whether the `ik` constraint `name` of `o` was given a straight limb
    /// and nothing that says to which side it bends.
    fn bends_freely(&self, o: &SessionObject, name: &str) -> bool {
        let found = || {
            let pose = o.pose.as_ref()?;
            let at = pose.constraints.iter().position(|c| c.name == name)?;
            let s = &pose.constraints[at].settings;
            // A pole object without a place has a warning of its own.
            if s.kind != Some(ConstraintType::Ik) || s.pole_object.is_some() {
                return None;
            }
            let (_, posed) = self.constrained_pose(pose, self.skeleton(o.skeleton.as_deref()?)?)?;
            posed
                .ik
                .iter()
                .find(|r| r.constraint == at)
                .map(|r| r.free_side)
        };
        found().unwrap_or(false)
    }

    /// The name and the bind length of the chain of each of `o`'s
    /// constraints (0 for all but `ik`).
    fn chain_sizes(&self, o: &SessionObject) -> Vec<(String, f32)> {
        let list = o.pose.as_ref().map_or(&[][..], |p| &p.constraints);
        let skel = o.skeleton.as_deref().and_then(|s| self.skeleton(s));
        let rig =
            skel.and_then(|s| Some((s, self.constraint_rig(list, "", s, "constraint").ok()?)));
        let at = |s: &Skeleton, j: usize| {
            let m = &s.bones[j].bind;
            [m[12], m[13], m[14]]
        };
        list.iter()
            .enumerate()
            .map(|(i, c)| {
                let size = rig.as_ref().and_then(|(s, r)| {
                    let tip = s.find(&c.joint)? as usize;
                    let chain = r.rig.ik_chain(i);
                    let next = chain.iter().skip(1).chain([&tip]);
                    let bone = |(&a, &b): (&usize, &usize)| {
                        crate::math::length(crate::math::sub(at(s, b), at(s, a)))
                    };
                    Some(chain.iter().zip(next).map(bone).sum::<f32>())
                });
                (c.name.clone(), size.unwrap_or(0.0))
            })
            .collect()
    }

    /// What depends on the pose or the bind when a constraint is made: the
    /// `child_of` inverse, the `stretch_to` rest length.
    #[allow(clippy::too_many_arguments)]
    fn settle(
        &self,
        o: &SessionObject,
        skel_name: &str,
        skel: &Skeleton,
        list: &mut [JointConstraint],
        at: usize,
        field: &str,
        new_inverse: bool,
    ) -> Result<(), CommandError> {
        let mut pose = o.pose.clone().unwrap_or_default();
        let c = &list[at];
        match c.settings.kind {
            Some(ConstraintType::ChildOf) if new_inverse => {
                if c.settings.inverse == Some(InverseArg::None) {
                    list[at].inverse = None;
                    return Ok(());
                }
                // The target as the other constraints leave it.
                let mut others = list.to_vec();
                others[at].settings.mute = Some(true);
                let r = self.constraint_rig(&others, skel_name, skel, field)?;
                pose.constraints = others;
                let object = pose.object_matrix();
                let posed = r
                    .rig
                    .evaluate(&pose.local_rotations(skel), &object, &r.externals);
                let c = &list[at];
                let mut t = match (&c.settings.target, &c.settings.target_object) {
                    (Some(TargetArg::Joint(n)), _) => {
                        skel.find(n).map(|j| posed.matrices()[j as usize])
                    }
                    (Some(TargetArg::Point(p)), _) => Some(mat4_from_trs(
                        *p,
                        crate::anim::quat_from_euler_xyz_degrees(
                            c.settings.target_euler.unwrap_or([0.0; 3]),
                        ),
                        [1.0; 3],
                    )),
                    (None, Some(n)) => self
                        .object(n)
                        .and_then(|o| Some(mat4_mul(&transform_of(Some(o)), &place_of(o)?))),
                    _ => None,
                }
                .unwrap_or(MAT4_IDENTITY);
                // Only the parts it follows.
                let s = &c.settings;
                t = crate::constraints::followed(
                    &t,
                    s.use_location.unwrap_or(true),
                    s.use_rotation.unwrap_or(true),
                    s.use_scale.unwrap_or(true),
                );
                list[at].inverse = Some(mat4_inverse(&t).ok_or_else(|| {
                    CommandError::invalid_with(
                        &format!("{field}.inverse"),
                        "the target is scaled to nothing, so it has no inverse",
                        "a target with some size, or \"inverse\":\"none\"",
                        "",
                    )
                })?);
            }
            Some(ConstraintType::StretchTo) if c.settings.rest_length.is_none() => {
                let head = |n: &str| {
                    skel.find(n).map(|j| {
                        let m = &skel.bones[j as usize].bind;
                        [m[12], m[13], m[14]]
                    })
                };
                let to = match (&c.settings.target, &c.settings.target_object) {
                    (Some(TargetArg::Joint(n)), _) => head(n),
                    (Some(TargetArg::Point(p)), _) => Some(*p),
                    (None, Some(n)) => self
                        .object(n)
                        .and_then(place_of)
                        .map(|m| [m[12], m[13], m[14]]),
                    _ => None,
                };
                let d = match (head(&c.joint), to) {
                    (Some(a), Some(b)) => crate::math::length(crate::math::sub(b, a)),
                    _ => 0.0,
                };
                if d <= 1e-9 {
                    return Err(CommandError::invalid_with(
                        &format!("{field}.rest_length"),
                        "the target sits on the joint in bind pose",
                        "rest_length: the distance at which nothing is stretched",
                        "",
                    ));
                }
                list[at].settings.rest_length = Some(d);
            }
            _ => {}
        }
        Ok(())
    }

    /// The objects `s` aims at exist, are not object `i` itself and have a
    /// place to aim at.
    fn check_target_objects(
        &self,
        i: usize,
        s: &ConstraintArg,
        field: &str,
    ) -> Result<(), CommandError> {
        for (k, n) in [
            ("target_object", &s.target_object),
            ("pole_object", &s.pole_object),
        ] {
            let Some(n) = n else { continue };
            self.require(n)?;
            let (problem, expected, hint) = if *n == self.objects[i].name {
                (
                    "is the constrained object itself".to_string(),
                    "another object, or a joint",
                    "",
                )
            } else if self.object(n).and_then(place_of).is_none() {
                let what = match self.object(n).and_then(SessionObject::placeless) {
                    Some(what) => format!("is a {what}"),
                    None => "has no vertices".into(),
                };
                (
                    format!("'{n}' {what}, so there is no place on it to aim at"),
                    "an object with a mesh, an empty, a camera or a light",
                    "add_empty puts a target anywhere, and parent makes it follow an object",
                )
            } else {
                continue;
            };
            return Err(CommandError::invalid_with(
                &format!("{field}.{k}"),
                problem,
                expected,
                hint,
            ));
        }
        Ok(())
    }

    /// Checks names, chains and loops of `list`, of which `list[at]` is new.
    fn check_constraints(
        &self,
        skel_name: &str,
        skel: &Skeleton,
        list: &[JointConstraint],
        at: usize,
        field: &str,
    ) -> Result<(), CommandError> {
        let s = &list[at].settings;
        self.constraint_rig(list, skel_name, skel, field)?;
        // The pole turns the chain at its first joint.
        if let Some(l) = s
            .limits
            .as_ref()
            .filter(|_| s.pole.is_some() || s.pole_object.is_some())
        {
            let mut up = skel.find(&list[at].joint).map(|j| j as usize);
            let mut left = s.chain_length.unwrap_or(2);
            let all = left == 0;
            while let Some(p) = up.and_then(|j| skel.bones[j].parent) {
                if !all && left == 0 {
                    break;
                }
                left = left.saturating_sub(1);
                up = Some(p as usize);
            }
            let root = up.map(|j| skel.bones[j].name.as_str()).unwrap_or("");
            if l.contains_key(root) {
                return Err(CommandError::invalid_with(
                    &format!("{field}.pole"),
                    format!("the pole turns '{root}', which has limits"),
                    "a chain whose first joint has no limits, or no pole",
                    "the limits already say which way the chain bends",
                ));
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn constraint_add(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: Option<String>,
        skeleton: Option<String>,
        joint: String,
        settings: ConstraintArg,
        name: Option<String>,
        index: Option<u32>,
    ) -> Result<CommandResult, CommandError> {
        let (idx, skel_name) = self.constraint_objects(object.as_deref(), skeleton.as_deref())?;
        let kind = check_settings("constraint", &settings)?;
        if let Some(n) = &name {
            check_name("name", n)?;
        }
        let skel = self.skeleton(&skel_name).expect("checked above").clone();
        if skel.find(&joint).is_none() {
            return Err(unknown_joint_in("joint", &joint, &skel_name, &skel));
        }
        let mut lists = Vec::with_capacity(idx.len());
        // One name on every object it is added to.
        let current: Vec<Vec<JointConstraint>> = idx
            .iter()
            .map(|&i| {
                self.objects[i]
                    .pose
                    .as_ref()
                    .map_or(Vec::new(), |p| p.constraints.clone())
            })
            .collect();
        let taken = |n: &str| current.iter().flatten().any(|c| c.name == n);
        let name = match name {
            Some(n) if taken(&n) => {
                return Err(CommandError::invalid_with(
                    "name",
                    format!("there is a constraint '{n}' already"),
                    "a new name",
                    "constraint_set changes it, constraint_remove removes it",
                ))
            }
            Some(n) => n,
            None => {
                let base = type_name(kind);
                let mut n = format!("{base}_{joint}");
                if n.len() > MAX_NAME {
                    n = base.into();
                }
                let stem = n.clone();
                let mut k = 2;
                while taken(&n) {
                    n = format!("{stem}_{k}");
                    k += 1;
                }
                n
            }
        };
        for (&i, mut list) in idx.iter().zip(current) {
            if list.len() >= MAX_CONSTRAINTS {
                return Err(CommandError::invalid(
                    "constraint",
                    format!(
                        "'{}' has {MAX_CONSTRAINTS} constraints, the most allowed",
                        self.objects[i].name
                    ),
                ));
            }
            let at = place("index", index, list.len() + 1)?.unwrap_or(list.len());
            list.insert(
                at,
                JointConstraint {
                    name: name.clone(),
                    joint: joint.clone(),
                    settings: settings.clone(),
                    inverse: None,
                },
            );
            self.check_target_objects(i, &settings, "constraint")?;
            self.settle(
                &self.objects[i],
                &skel_name,
                &skel,
                &mut list,
                at,
                "constraint",
                true,
            )?;
            self.check_constraints(&skel_name, &skel, &list, at, "constraint")?;
            lists.push(list);
        }
        let mut changed = Vec::new();
        for (&i, list) in idx.iter().zip(lists) {
            changed.push(self.store_constraints(tx, i, list));
        }
        Ok(self.constraint_result(op, object, &idx, changed, Some(&name)))
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn constraint_set(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: Option<String>,
        skeleton: Option<String>,
        name: String,
        set: Option<ConstraintArg>,
        rename: Option<String>,
        index: Option<u32>,
    ) -> Result<CommandResult, CommandError> {
        let (idx, skel_name) = self.constraint_objects(object.as_deref(), skeleton.as_deref())?;
        if set.is_none() && rename.is_none() && index.is_none() {
            return Err(CommandError::invalid_with(
                "set",
                "changes nothing",
                "set, rename or index",
                "e.g. \"set\":{\"influence\":0.5}",
            ));
        }
        if let Some(n) = &rename {
            check_name("rename", n)?;
        }
        let skel = self.skeleton(&skel_name).expect("checked above").clone();
        let mut lists = Vec::new();
        for &i in &idx {
            let mut list = match &self.objects[i].pose {
                Some(p) => p.constraints.clone(),
                None => Vec::new(),
            };
            let Some(mut at) = list.iter().position(|c| c.name == name) else {
                // With "skeleton", objects without it are passed over.
                if skeleton.is_some() {
                    continue;
                }
                return Err(self.no_constraint(i, &name));
            };
            if let Some(n) = rename.as_ref().filter(|n| **n != name) {
                if list.iter().any(|c| c.name == *n) {
                    return Err(CommandError::invalid_with(
                        "rename",
                        format!("there is a constraint '{n}' already"),
                        "a new name",
                        "",
                    ));
                }
                list[at].name = n.clone();
            }
            if let Some(to) = place("index", index, list.len())? {
                let c = list.remove(at);
                list.insert(to, c);
                at = to;
            }
            if let Some(s) = &set {
                let was = &list[at].settings;
                if s.kind.is_some() && s.kind != was.kind {
                    return Err(CommandError::invalid_with(
                        "set.type",
                        "a constraint keeps its type",
                        was.kind.map_or("", type_name),
                        "remove it and add another one",
                    ));
                }
                let mut new = merged(was, s);
                if (s.target.is_some() || s.target_object.is_some())
                    && s.target_euler.is_none()
                    && !matches!(s.target, Some(TargetArg::Point(_)))
                {
                    new.target_euler = None;
                }
                check_settings("set", &new)?;
                // What the kept inverse depends on changed.
                let again = s.inverse.is_some()
                    || s.target.is_some()
                    || s.target_object.is_some()
                    || s.target_euler.is_some()
                    || s.use_location.is_some()
                    || s.use_rotation.is_some()
                    || s.use_scale.is_some();
                list[at].settings = new;
                // One that lost its target can still be muted or changed.
                if s.target_object.is_some() || s.pole_object.is_some() {
                    self.check_target_objects(i, &list[at].settings, "set")?;
                }
                self.settle(
                    &self.objects[i],
                    &skel_name,
                    &skel,
                    &mut list,
                    at,
                    "set",
                    again,
                )?;
            }
            self.check_constraints(&skel_name, &skel, &list, at, "set")?;
            lists.push((i, list));
        }
        if lists.is_empty() {
            return Err(self.no_constraint(idx[0], &name));
        }
        let mut changed = Vec::new();
        let mut done = Vec::new();
        for (i, list) in lists {
            changed.push(self.store_constraints(tx, i, list));
            done.push(i);
        }
        // Only if the change is one of the chain itself.
        let chain = set.is_some_and(|s| s.chain_length.is_some() || s.limits.is_some());
        let now = rename.as_ref().unwrap_or(&name);
        Ok(self.constraint_result(op, object, &done, changed, chain.then_some(now)))
    }

    fn no_constraint(&self, i: usize, name: &str) -> CommandError {
        let o = &self.objects[i];
        let names: Vec<&str> = o
            .pose
            .iter()
            .flat_map(|p| &p.constraints)
            .map(|c| c.name.as_str())
            .collect();
        CommandError::invalid_with(
            "name",
            format!("'{}' has no constraint '{name}'", o.name),
            if names.is_empty() {
                "a constraint of the object (it has none)".to_string()
            } else {
                format!("one of: {}", names.join(", "))
            },
            "constraint_add makes one; its reply gives the name",
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn constraint_remove(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: Option<String>,
        skeleton: Option<String>,
        name: Option<String>,
        all: bool,
    ) -> Result<CommandResult, CommandError> {
        let (idx, _) = self.constraint_objects(object.as_deref(), skeleton.as_deref())?;
        if name.is_some() == all {
            return Err(CommandError::invalid_with(
                "name",
                if all {
                    "give name or all, not both"
                } else {
                    "names no constraint"
                },
                "name, or all: true",
                "",
            ));
        }
        let mut changed = Vec::new();
        let mut done = Vec::new();
        for &i in &idx {
            let Some(p) = &self.objects[i].pose else {
                continue;
            };
            let left: Vec<JointConstraint> = p
                .constraints
                .iter()
                .filter(|c| !all && name.as_ref() != Some(&c.name))
                .cloned()
                .collect();
            if left.len() < p.constraints.len() {
                changed.push(self.store_constraints(tx, i, left));
                done.push(i);
            }
        }
        if changed.is_empty() {
            if let Some(n) = &name {
                return Err(self.no_constraint(idx[0], n));
            }
            let mut res = self.constraint_result(op, object, &idx, changed, None);
            res.warnings
                .push("constraint_remove: there are no constraints; nothing changed".into());
            return Ok(res);
        }
        Ok(self.constraint_result(op, object, &done, changed, None))
    }

    /// Constraints that aim at object `from` aim at `to` (`rename_object`).
    pub(super) fn rename_constraint_targets(&mut self, tx: &mut Vec<Saved>, from: &str, to: &str) {
        for i in 0..self.objects.len() {
            let Some(p) = &self.objects[i].pose else {
                continue;
            };
            let hit = |n: &Option<String>| n.as_deref() == Some(from);
            if !p
                .constraints
                .iter()
                .any(|c| hit(&c.settings.target_object) || hit(&c.settings.pole_object))
            {
                continue;
            }
            let mut list = p.constraints.clone();
            for c in &mut list {
                for n in [&mut c.settings.target_object, &mut c.settings.pole_object] {
                    if n.as_deref() == Some(from) {
                        *n = Some(to.into());
                    }
                }
            }
            self.store_constraints(tx, i, list);
        }
    }

    /// Warnings for `delete_object`: each constraint that aimed at `name`.
    pub(super) fn constraint_users(&self, name: &str) -> Vec<String> {
        let mut out = Vec::new();
        for o in &self.objects {
            for c in o.pose.iter().flat_map(|p| &p.constraints) {
                let aims = |n: &Option<String>| n.as_deref() == Some(name);
                let what = if aims(&c.settings.target_object) {
                    "it now does nothing"
                } else if aims(&c.settings.pole_object) {
                    "it now has no pole"
                } else {
                    continue;
                };
                out.push(format!(
                    "'{}' constraint '{}' aimed at '{name}'; {what} (constraint_set gives another target, constraint_remove takes it off)",
                    o.name, c.name
                ));
            }
        }
        out
    }

    /// The skeleton `rig` moved by `a` with its objects: what constraints
    /// keep in its space moves too, so the pose they give does. `along`:
    /// whether an object (by index) made the same move, already.
    pub(super) fn move_constraints(
        &mut self,
        tx: &mut Vec<Saved>,
        rig: &str,
        a: &Affine,
        along: impl Fn(usize) -> bool,
    ) {
        let size = libm::cbrt(a.det());
        let back = a.inverse();
        for i in 0..self.objects.len() {
            let o = &self.objects[i];
            if o.skeleton.as_deref() != Some(rig) {
                continue;
            }
            let Some(p) = o.pose.as_ref().filter(|p| !p.constraints.is_empty()) else {
                continue;
            };
            let mut list = p.constraints.clone();
            for c in &mut list {
                let s = &mut c.settings;
                match (s.kind, &s.target) {
                    (Some(ConstraintType::StretchTo), _) => {
                        s.rest_length = s.rest_length.map(|l| (f64::from(l) * size) as f32);
                    }
                    (Some(ConstraintType::ChildOf), Some(TargetArg::Joint(_))) => {
                        // The target as it was when the inverse was kept,
                        // moved, and inverted again.
                        let was = Affine::from_mat4(&c.inverse.unwrap_or(MAT4_IDENTITY)).inverse();
                        let now = was.and_then(|was| {
                            let t = crate::constraints::followed(
                                &a.mul(&was).to_mat4(),
                                s.use_location.unwrap_or(true),
                                s.use_rotation.unwrap_or(true),
                                s.use_scale.unwrap_or(true),
                            );
                            Affine::from_mat4(&t).inverse()
                        });
                        if let Some(now) = now {
                            c.inverse = Some(now.to_mat4());
                        }
                    }
                    (Some(ConstraintType::ChildOf), None) => {
                        // The target object moved along: that move is in it
                        // and in the joint, so the inverse takes one out.
                        let k = s.target_object.as_ref().and_then(|n| self.find(n));
                        let now = k.filter(|&k| along(k)).and_then(|k| {
                            let o = &self.objects[k];
                            let back = back.as_ref()?;
                            // Its keyed transform follows later (`move_keys`).
                            let x = Affine::from_mat4(&transform_of(Some(o)));
                            let parts = |x: &Affine, place: &Mat4| {
                                let t = x.mul(&Affine::from_mat4(place)).to_mat4();
                                Affine::from_mat4(&crate::constraints::followed(
                                    &t,
                                    s.use_location.unwrap_or(true),
                                    s.use_rotation.unwrap_or(true),
                                    s.use_scale.unwrap_or(true),
                                ))
                            };
                            let was = parts(&x, &placed(o, Some(back))?);
                            let now = parts(&a.mul(&x).mul(back), &place_of(o)?);
                            let kept = Affine::from_mat4(&c.inverse.unwrap_or(MAT4_IDENTITY));
                            Some(now.inverse()?.mul(a).mul(&was).mul(&kept).mul(back))
                        });
                        if let Some(now) = now {
                            c.inverse = Some(now.to_mat4());
                        }
                    }
                    _ => {}
                }
            }
            if list != p.constraints {
                self.store_constraints(tx, i, list);
            }
        }
    }

    /// Warnings of an export for objects whose constraints glTF cannot
    /// hold.
    pub(super) fn live_constraints_warning(&self, idxs: &[usize]) -> Option<String> {
        let names: Vec<&str> = idxs
            .iter()
            .map(|&i| &self.objects[i])
            .filter(|o| {
                o.pose
                    .as_ref()
                    .is_some_and(|p| p.constraints.iter().any(|c| c.settings.mute != Some(true)))
            })
            .map(|o| o.name.as_str())
            .collect();
        (!names.is_empty()).then(|| {
            format!(
                "{} {} rig constraints, which glTF cannot hold: the file has the skin and the actions without them; constraint_bake writes what they do into an action",
                names.join(", "),
                if names.len() == 1 { "has" } else { "have" }
            )
        })
    }

    /// `(start, end, step, fps)` of a bake in frames.
    fn bake_range(
        &self,
        source: Option<&SessionAction>,
        start: Option<f32>,
        end: Option<f32>,
        step: Option<f32>,
        fps: Option<f32>,
    ) -> Result<(f64, f64, f64, f64), CommandError> {
        if let Some(f) = fps {
            if !(f > 0.0 && f <= 1000.0) {
                return Err(CommandError::invalid_with(
                    "fps",
                    format!("must be > 0 and <= 1000, got {f}"),
                    "0 < fps <= 1000",
                    "",
                ));
            }
        }
        let rate = fps.or(source.map(|a| a.fps)).unwrap_or(24.0) as f64;
        let start = start.unwrap_or(0.0) as f64;
        let last = source.map_or(0.0, |a| {
            a.channels
                .iter()
                .filter_map(|c| c.curve.range())
                .fold(0.0f32, |m, r| m.max(r.1))
        });
        // The last key's frame, not one more for a rounding error.
        let end = end.map_or_else(
            || libm::ceil(last as f64 * rate - 1e-3).max(start),
            |e| e as f64,
        );
        let step = step.unwrap_or(1.0) as f64;
        let most = MAX_TIME as f64 * rate;
        if !(start >= 0.0 && start <= most) {
            return Err(CommandError::invalid_with(
                "start",
                format!("frame {start} is outside 0..={most}"),
                "a frame >= 0",
                "glTF animations start at time 0 or later",
            ));
        }
        if !(end >= start && end <= most) {
            return Err(CommandError::invalid_with(
                "end",
                format!("frame {end} is not in {start}..={most}"),
                "a frame >= start",
                "",
            ));
        }
        if !(step >= 1e-3 && step.is_finite()) {
            return Err(CommandError::invalid_with(
                "step",
                format!("must be >= 0.001, got {step}"),
                "frames between keys",
                "1 keys every frame",
            ));
        }
        Ok((start, end, step, rate))
    }

    /// The work cap of `constraint_bake` (checked with the budget, before
    /// dispatch). What dispatch refuses is left to it.
    pub(super) fn check_bake_work(&self, cmd: &Command) -> Result<(), CommandError> {
        let Command::ConstraintBake {
            object,
            skeleton,
            from,
            start,
            end,
            step,
            fps,
            ..
        } = cmd
        else {
            return Ok(());
        };
        let Ok((idx, skel)) = self.constraint_objects(object.as_deref(), skeleton.as_deref())
        else {
            return Ok(());
        };
        let source = from
            .as_ref()
            .and_then(|f| self.actions.iter().find(|a| a.name == *f));
        let Ok((start, end, step, _)) = self.bake_range(source, *start, *end, *step, *fps) else {
            return Ok(());
        };
        let frames = frame_count(start, end, step);
        let joints = self.skeleton(&skel).map_or(0, |s| s.len()) as u64;
        let steps: u64 = idx
            .iter()
            .filter_map(|&i| self.objects[i].pose.as_ref())
            .find(|p| !p.constraints.is_empty())
            .into_iter()
            .flat_map(|p| &p.constraints)
            .map(|c| {
                if c.settings.kind != Some(ConstraintType::Ik) {
                    return 4;
                }
                let limits = c.settings.limits.is_some();
                let chain = match c.settings.chain_length.unwrap_or(2) as u64 {
                    0 => joints,
                    n => n.min(joints),
                };
                // Two free joints are solved in closed form.
                if chain <= 2 && !limits {
                    4 * chain
                } else {
                    let steps = c.settings.iterations.unwrap_or(IK_ITERATIONS) as u64;
                    chain * steps * if limits { 2 } else { 1 }
                }
            })
            .sum();
        let samples = frames.saturating_mul(joints);
        let work = frames.saturating_mul(joints + steps);
        let (over, limit, what) = if frames > MAX_KEYS as u64 {
            (frames, MAX_KEYS as u64, "frames")
        } else if samples > MAX_BAKE_SAMPLES {
            (samples, MAX_BAKE_SAMPLES, "frames x joints")
        } else if work > MAX_BAKE_WORK {
            (
                work,
                MAX_BAKE_WORK,
                "frames x (joints + steps of constraints and solvers)",
            )
        } else {
            return Ok(());
        };
        Err(CommandError::BudgetExceeded {
            op: cmd.op_name().into(),
            estimated_faces: over,
            limit,
            limit_kind: Some("bake".into()),
            field: Some("end".into()),
            hint: format!(
                "counted: {what}, here {frames} frames, {joints} joints and up to {steps} steps; bake a shorter range, raise step or lower iterations"
            ),
        })
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn constraint_bake(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: Option<String>,
        skeleton: Option<String>,
        action: String,
        from: Option<String>,
        start: Option<f32>,
        end: Option<f32>,
        step: Option<f32>,
        fps: Option<f32>,
        remove: bool,
    ) -> Result<CommandResult, CommandError> {
        let (idx, skel_name) = self.constraint_objects(object.as_deref(), skeleton.as_deref())?;
        check_name("action", &action)?;
        let source = match &from {
            Some(f) => Some(self.actions[self.action_index_in("from", f)?].clone()),
            None => None,
        };
        let existing = self.actions.iter().position(|a| a.name == action);
        if existing.is_some() && from.as_ref() != Some(&action) {
            return Err(CommandError::invalid_with(
                "action",
                format!("there is an action '{action}' already"),
                "a new name, or the name in from to replace that action",
                format!("or delete it first: {{\"op\":\"delete_action\",\"action\":\"{action}\"}}"),
            ));
        }
        if existing.is_none() && self.actions.len() >= MAX_ACTIONS {
            return Err(CommandError::invalid(
                "action",
                format!("the session has {MAX_ACTIONS} actions, the most allowed"),
            ));
        }
        let (start, end, step, rate) = self.bake_range(source.as_ref(), start, end, step, fps)?;
        // The object whose constraints are baked: the first that has some.
        let has = |i: usize| {
            self.objects[i]
                .pose
                .as_ref()
                .is_some_and(|p| !p.constraints.is_empty())
        };
        let i = idx.iter().copied().find(|&i| has(i)).unwrap_or(idx[0]);
        let mut warnings = Vec::new();
        if !has(i) {
            warnings.push(format!(
                "constraint_bake: '{}' has no constraints; the pose is baked as it is",
                self.objects[i].name
            ));
        }
        let o = &self.objects[i];
        let pose = o.pose.clone().unwrap_or_default();
        let differ: Vec<&str> = idx
            .iter()
            .map(|&k| &self.objects[k])
            .filter(|x| x.pose.as_ref().map_or(&[][..], |p| &p.constraints) != pose.constraints)
            .map(|x| x.name.as_str())
            .collect();
        if !differ.is_empty() {
            warnings.push(format!(
                "constraint_bake: {} on this skeleton have other constraints; '{}''s are baked",
                differ.join(", "),
                o.name
            ));
        }
        let skel = self.skeleton(&skel_name).expect("checked above");
        let mut rig = self.constraint_rig(&pose.constraints, &skel_name, skel, "constraint")?;
        if !rig.missing.is_empty() {
            warnings.push(format!(
                "constraint_bake: target object(s) not in the session or without a mesh, their constraints do nothing: {}",
                rig.missing.join(", ")
            ));
        }

        // The source's channels by what they move.
        let mut joint_ch: Vec<(usize, Path, &Curve)> = Vec::new();
        type Moves<'a> = (&'a str, Affine, Vec<(Path, &'a Curve)>);
        let mut object_ch: Vec<Moves> = Vec::new();
        for c in source.iter().flat_map(|a| &a.channels) {
            match &c.target {
                NamedTarget::Joint { skeleton, joint } if *skeleton == skel_name => {
                    if let Some(j) = skel.find(joint) {
                        joint_ch.push((j as usize, c.path, &c.curve));
                    }
                }
                NamedTarget::Object(n) => {
                    let same = object_ch.iter_mut().rev().find(|e| e.0 == n);
                    match same {
                        Some(e) => {
                            e.1 = c.frame;
                            e.2.push((c.path, &c.curve));
                        }
                        None => object_ch.push((n, c.frame, vec![(c.path, &c.curve)])),
                    }
                }
                _ => {}
            }
        }
        let still = pose.local_rotations(skel);
        let transform_at = |ch: Option<usize>, still: &Mat4, t: f32| -> Mat4 {
            let Some(ch) = ch else { return *still };
            let (_, frame, l) = &object_ch[ch];
            let mut trs = Trs::IDENTITY;
            l.iter().for_each(|(p, c)| sample_into(&mut trs, *p, c, t));
            super::pose_cmd::in_frame(&trs, frame)
        };

        // The object targets: their place and what moves them.
        let aims: Vec<(usize, Option<usize>, Mat4, Mat4)> = rig
            .objects
            .iter()
            .map(|(i, name, place)| {
                let ch = object_ch.iter().position(|e| e.0 == name);
                (*i, ch, transform_of(self.object(name)), *place)
            })
            .collect();
        let own_ch = object_ch.iter().position(|e| e.0 == o.name);
        let own_at = transform_of(Some(o));

        let n = skel.len();
        let frames = frame_count(start, end, step) as usize;
        let mut times: Vec<f32> = Vec::with_capacity(frames);
        let mut samples: Vec<Trs> = Vec::with_capacity(frames * n);
        let mut keyed: Vec<Option<Trs>> = vec![None; n];
        let mut lost = 0.0f32;
        for k in 0..frames {
            let frame = (start + k as f64 * step).min(end);
            let t = (frame / rate) as f32;
            if times.last().is_some_and(|&l| t <= l) {
                continue;
            }
            // Without joint keys: the pose the object has now, as
            // `sample_action` leaves it.
            let local = if !joint_ch.is_empty() {
                keyed.fill(None);
                for (j, p, c) in &joint_ch {
                    sample_into(keyed[*j].get_or_insert(Trs::IDENTITY), *p, c, t);
                }
                keyed.iter().map(|x| x.map(|x| x.to_mat4())).collect()
            } else {
                still.clone()
            };
            for (i, ch, still, place) in &aims {
                rig.externals[*i] = mat4_mul(&transform_at(*ch, still, t), place);
            }
            let object = transform_at(own_ch, &own_at, t);
            let posed = rig.rig.evaluate(&local, &object, &rig.externals);
            let (trs, l) = rig.rig.locals(&posed);
            lost = lost.max(l);
            times.push(t);
            samples.extend(trs);
        }
        let mut channels: Vec<super::NamedChannel> = source
            .iter()
            .flat_map(|a| &a.channels)
            .filter(|c| !matches!(&c.target, NamedTarget::Joint { skeleton, .. } if *skeleton == skel_name))
            .cloned()
            .collect();
        for j in 0..n {
            for path in [Path::Translation, Path::Rotation, Path::Scale] {
                let w = path.width();
                let mut c = Curve::new(Interpolation::Linear, w);
                c.times = times.clone();
                c.values.reserve_exact(times.len() * w);
                for s in samples[j..].iter().step_by(n) {
                    match path {
                        Path::Translation => c.values.extend(s.translation),
                        Path::Rotation => c.values.extend(s.rotation),
                        _ => c.values.extend(s.scale),
                    }
                }
                let rest: &[f32] = match path {
                    Path::Translation => &[0.0; 3],
                    Path::Rotation => &[0.0, 0.0, 0.0, 1.0],
                    _ => &[1.0; 3],
                };
                let all_near = |to: &[f32]| {
                    c.values
                        .chunks_exact(w)
                        .all(|v| v.iter().zip(to).all(|(a, b)| (a - b).abs() <= BAKE_EPS))
                };
                if all_near(rest) {
                    continue;
                }
                // A value that never changes needs one key.
                let first = c.values[..w].to_vec();
                if c.values.chunks_exact(w).all(|v| v == first) {
                    c.times.truncate(1);
                    c.values.truncate(w);
                }
                c.times.shrink_to_fit();
                c.values.shrink_to_fit();
                c.make_quat_continuous();
                channels.push(super::NamedChannel {
                    target: NamedTarget::Joint {
                        skeleton: skel_name.clone(),
                        joint: skel.bones[j].name.clone(),
                    },
                    path,
                    curve: c,
                    frame: Affine::IDENTITY,
                });
            }
        }
        if lost > 1e-4 {
            warnings.push(format!(
                "constraint_bake: some joints are sheared (a joint under a parent scaled unevenly), which an action cannot store; they are off by up to {lost}"
            ));
        }
        if channels.is_empty() {
            warnings.push(
                "constraint_bake: nothing moves off the bind pose; the action has no channels"
                    .into(),
            );
        }
        let baked = SessionAction {
            name: action.clone(),
            fps: rate as f32,
            channels,
        };
        let mut actions = self.actions.clone();
        match existing {
            Some(i) => actions[i] = baked,
            None => actions.push(baked),
        }
        tx.push(Saved::Actions(std::mem::replace(
            &mut self.actions,
            actions,
        )));
        let mut changed = Vec::new();
        if remove {
            for &i in &idx {
                if self.objects[i]
                    .pose
                    .as_ref()
                    .is_some_and(|p| !p.constraints.is_empty())
                {
                    changed.push(self.store_constraints(tx, i, Vec::new()));
                }
            }
        }
        let ai = self.action_index_in("action", &action)?;
        Ok(CommandResult {
            op: op.into(),
            object,
            action: Some(self.actions[ai].info(self.action_names())),
            changed_objects: changed,
            warnings,
            ..Default::default()
        })
    }
}

/// Frames `start`, `start + step`, ... up to `end`, which is always one.
fn frame_count(start: f64, end: f64, step: f64) -> u64 {
    // A hair less, so 10 steps of 0.1 are not 11.
    let n = libm::ceil((end - start) / step - 1e-6).max(0.0);
    n as u64 + 1
}

fn sample_into(trs: &mut Trs, path: Path, c: &Curve, t: f32) {
    let mut b = [0.0f32; 4];
    c.sample(t, path == Path::Rotation, &mut b);
    match path {
        Path::Translation => trs.translation = [b[0], b[1], b[2]],
        Path::Rotation => trs.rotation = crate::anim::quat_normalize(b),
        Path::Scale => trs.scale = [b[0], b[1], b[2]],
        Path::Weight => {}
    }
}

fn check_name(field: &str, name: &str) -> Result<(), CommandError> {
    if name.trim().is_empty() || name.len() > MAX_NAME {
        return Err(CommandError::invalid_with(
            field,
            format!("must be 1..={MAX_NAME} characters, got {}", name.len()),
            format!("a non-empty name of at most {MAX_NAME} characters"),
            "",
        ));
    }
    Ok(())
}

/// A list position below `len`.
fn place(field: &str, index: Option<u32>, len: usize) -> Result<Option<usize>, CommandError> {
    match index {
        Some(i) if i as usize >= len => Err(CommandError::invalid_with(
            field,
            format!("{i} is past the end"),
            format!("0..={}", len.saturating_sub(1)),
            "constraints of a joint run in list order",
        )),
        i => Ok(i.map(|i| i as usize)),
    }
}
