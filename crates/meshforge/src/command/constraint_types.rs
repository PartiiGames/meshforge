//! Arguments and replies of the constraint commands (`constraint_add`,
//! `constraint_set`, `constraint_remove`, `constraint_bake`).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a constraint does ([`crate::constraints::ConstraintKind`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintType {
    /// Position of the target.
    CopyLocation,
    /// Rotation of the target.
    CopyRotation,
    /// Scale of the target.
    CopyScale,
    /// Position, rotation and scale of the target.
    CopyTransforms,
    /// Position kept in ranges.
    LimitLocation,
    /// Euler angles kept in ranges.
    LimitRotation,
    /// Scale kept in ranges.
    LimitScale,
    /// Points an axis at the target by the smallest turn.
    DampedTrack,
    /// Points an axis at the target, another kept upright.
    TrackTo,
    /// Points an axis at the target and scales to reach it.
    StretchTo,
    /// Follows the target like a child.
    ChildOf,
    /// Turns the joints above so this one reaches the target.
    Ik,
}

/// A constraint's space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceArg {
    /// The scene.
    World,
    /// The skeleton's own space (before the object's transform).
    Pose,
    /// The joint's bind frame under its posed parent.
    Local,
}

/// How a copied rotation or transform joins the joint's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MixArg {
    /// Instead of it.
    Replace,
    /// Euler angles added (rotation only).
    Add,
    /// Applied after it, like a parent's.
    Before,
    /// Applied in its own frame, like a child's.
    After,
}

/// An axis of a joint, either way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignedAxisArg {
    /// +X.
    #[serde(rename = "x")]
    X,
    /// +Y.
    #[serde(rename = "y")]
    Y,
    /// +Z.
    #[serde(rename = "z")]
    Z,
    /// -X.
    #[serde(rename = "-x")]
    NegX,
    /// -Y.
    #[serde(rename = "-y")]
    NegY,
    /// -Z.
    #[serde(rename = "-z")]
    NegZ,
}

/// `child_of`: the inverse kept with the constraint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InverseArg {
    /// Of the target as it is now, so the joint does not jump.
    Keep,
    /// None: the target's whole transform applies.
    None,
}

/// A constraint target: a joint of the same skeleton, or a fixed point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged, expecting = "a joint name or an [x, y, z] point")]
pub enum TargetArg {
    /// Joint name.
    Joint(String),
    /// World point.
    Point([f32; 3]),
}

/// Ranges per axis: `[min, max]`, axes left out are free.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AxisRangesArg {
    /// X.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<[f32; 2]>,
    /// Y.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<[f32; 2]>,
    /// Z.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z: Option<[f32; 2]>,
}

/// A constraint's settings. Which keys apply depends on `type`; one that
/// does not is an error. Keys left out take their default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConstraintArg {
    /// What it does (required by `constraint_add`).
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ConstraintType>,
    /// Joint of the same skeleton, or a world point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetArg>,
    /// Instead of `target`: another object (the centre of its bounding
    /// box, an empty's origin; with its rotation, scale and keyed
    /// transform).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_object: Option<String>,
    /// Rotation of a point target, Euler degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_euler: Option<[f32; 3]>,
    /// 0..=1 (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub influence: Option<f32>,
    /// Switched off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mute: Option<bool>,
    /// Space the joint is written (or limited) in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<SpaceArg>,
    /// Space the target is read in (default: `space`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_space: Option<SpaceArg>,
    /// Axes copied (default all).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axes: Option<Vec<super::types::Axis>>,
    /// Axes negated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invert: Option<Vec<super::types::Axis>>,
    /// Add to (scale: multiply) the joint's own value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<bool>,
    /// How the copy joins the joint's own transform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mix: Option<MixArg>,
    /// `copy_scale`: exponent of the target's scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power: Option<f32>,
    /// `copy_scale`: one factor of the same volume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uniform: Option<bool>,
    /// Limit on X.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<[f32; 2]>,
    /// Limit on Y.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<[f32; 2]>,
    /// Limit on Z.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z: Option<[f32; 2]>,
    /// The joint's axis that points at the target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_axis: Option<SignedAxisArg>,
    /// `track_to`: the joint's axis kept upright.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up_axis: Option<super::types::Axis>,
    /// `track_to`: world direction of up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up: Option<[f32; 3]>,
    /// `stretch_to`: distance at which nothing is stretched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_length: Option<f32>,
    /// `stretch_to`: thinning, 1 keeps the volume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bulge: Option<f32>,
    /// `child_of`: what makes the joint not jump.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse: Option<InverseArg>,
    /// `child_of`: follow the position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_location: Option<bool>,
    /// `child_of`: follow the rotation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_rotation: Option<bool>,
    /// `child_of`: follow the scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_scale: Option<bool>,
    /// `ik`: joints above this one that turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_length: Option<u32>,
    /// `ik`: joint or point the chain bends towards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pole: Option<TargetArg>,
    /// `ik`: instead of `pole`, an object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pole_object: Option<String>,
    /// `ik`: extra turn about the root-tip line, degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pole_angle: Option<f32>,
    /// `ik`: most solver steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iterations: Option<u32>,
    /// `ik`: distance accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<f32>,
    /// `ik`: angle limits of chain joints, degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<BTreeMap<String, AxisRangesArg>>,
    /// `ik`: largest stretch when out of reach.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_stretch: Option<f32>,
}

/// One constraint in a reply.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConstraintInfo {
    /// Unique name on the object.
    pub name: String,
    /// The joint it moves.
    pub joint: String,
    /// Its settings, as given.
    pub constraint: ConstraintArg,
    /// `ik`: distance left between the joint and the target.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance: Option<f32>,
    /// `ik`: solver steps taken (absent for a closed-form solve).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iterations: Option<u32>,
}

/// The constraints of an object, as they act on its pose now.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ConstraintsInfo {
    /// Skeleton.
    pub skeleton: String,
    /// The constraints, in list order.
    pub list: Vec<ConstraintInfo>,
    /// Names in the order they run (muted ones left out).
    pub order: Vec<String>,
    /// World position now of every constrained joint and chain joint.
    pub joints: BTreeMap<String, [f32; 3]>,
    /// Objects changed (`skeleton` given).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<String>,
}
