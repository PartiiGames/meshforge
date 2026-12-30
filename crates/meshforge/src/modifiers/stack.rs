//! The modifier stack: an ordered, non-destructive list of mesh operations
//! evaluated on top of a base mesh, with per-stage caching.
//!
//! [`ModifierStack::evaluate`] runs the enabled modifiers in order on a copy
//! of the base mesh. A stage that only moves vertices (simple deform,
//! lattice, smooth, cast, a wave or shrinkwrap that does not read vertex
//! normals) writes a new positions buffer over its input's mesh instead of
//! copying the whole mesh; a later stage that changes topology, or the
//! evaluation's result, builds the mesh once. Each stage's result is cached under a key chained from
//! the base mesh's content hash and the parameters of every enabled stage up
//! to it, so after an edit only the stages from the first changed one on are
//! recomputed (changing modifier 3 of 5 reuses stages 1-2; editing the base
//! mesh recomputes everything; disabling a modifier passes its input
//! through). A modifier that fails passes its input through and reports the
//! error on its stage; the rest of the stack still runs.
//!
//! New kinds plug in through the small [`Modifier`] trait: wrap an op in a
//! struct, implement `apply` (and `cache_key`), and add it with
//! [`ModifierKind::Custom`].
//!
//! [`ModifierKind::Boolean`] reads a second mesh, its operand, named by
//! `with`. The stack holds the operand's mesh for that name
//! ([`ModifierStack::set_operand`]); the owner (the command session binds
//! each name to that object's evaluated mesh after every command) sets it
//! again when the operand changes. The operand's content is part of the
//! stage's cache key, so a changed operand recomputes the boolean stage and
//! the stages after it. [`ModifierKind::Shrinkwrap`] reads its `target`
//! the same way.

use super::{array, solidify, ArrayMode, ArrayOptions, SolidifyOptions};
use super::weld::weld_from;
use super::{CastOptions, CastShape, WeldMode};
use super::{CullFace, SnapMode, WireframeOptions, WrapMethod, WrapOptions};
use crate::attr::{AttrData, AttrDomain, NORMAL};
use crate::hash::FxHasher;
use super::moved::{split, StageMesh, Topo};
use crate::math::{add, Point3, Vec3};
use crate::mesh::{Mesh, DEAD};
use crate::ops::bevel::assemble::Out;
use crate::ops::{self, BevelOptions, WidthMode};
use std::hash::Hasher;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// What a modifier reports besides the new mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModifierOutput {
    /// Non-fatal notes (e.g. "no edges sharper than 30 degrees").
    pub warnings: Vec<String>,
    /// True if element ids were renumbered (so ids of the input no longer
    /// name the same elements in the output).
    pub renumbered: bool,
}

/// One non-destructive mesh operation.
pub trait Modifier: std::fmt::Debug + Send + Sync {
    /// Short type name (`"bevel"`, `"array"`, ...).
    fn type_name(&self) -> &str;
    /// Applies the modifier to `mesh` in place. On `Err` the stack passes the
    /// stage's input through unchanged.
    fn apply(&self, mesh: &mut Mesh) -> Result<ModifierOutput, String>;
    /// A hash of every parameter that affects the result (cache key).
    fn cache_key(&self) -> u64;
    /// Estimated output face count for an input with `faces` faces, when
    /// cheap to compute (for face budgets).
    fn predict_faces(&self, _mesh: &Mesh) -> Option<usize> {
        None
    }
}

/// Mirror / axis choice for modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum ModAxis {
    /// X.
    X,
    /// Y.
    Y,
    /// Z.
    Z,
}

impl ModAxis {
    fn ops(self) -> ops::Axis {
        match self {
            ModAxis::X => ops::Axis::X,
            ModAxis::Y => ops::Axis::Y,
            ModAxis::Z => ops::Axis::Z,
        }
    }
    /// Unit vector along the axis.
    pub fn vector(self) -> Vec3 {
        match self {
            ModAxis::X => [1.0, 0.0, 0.0],
            ModAxis::Y => [0.0, 1.0, 0.0],
            ModAxis::Z => [0.0, 0.0, 1.0],
        }
    }
}

/// A rotation axis: a named axis or a direction vector.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(untagged, expecting = "\"x\", \"y\", \"z\" or an [x, y, z] direction")
)]
pub enum AxisArg {
    /// A coordinate axis.
    Named(ModAxis),
    /// A direction (any length > 0).
    Vector(Vec3),
}

impl AxisArg {
    /// The direction vector.
    pub fn vector(self) -> Vec3 {
        match self {
            AxisArg::Named(a) => a.vector(),
            AxisArg::Vector(v) => v,
        }
    }
}

#[cfg(feature = "command")]
fn default_one_u32() -> u32 {
    1
}
#[cfg(feature = "command")]
fn default_profile() -> f32 {
    0.5
}
#[cfg(feature = "command")]
fn default_true() -> bool {
    true
}
#[cfg(feature = "command")]
fn default_merge() -> f32 {
    1e-4
}
#[cfg(feature = "command")]
fn default_thickness_offset() -> f32 {
    -1.0
}
#[cfg(feature = "command")]
fn default_scale() -> [f32; 3] {
    [1.0; 3]
}
#[cfg(feature = "command")]
fn default_weld_distance() -> f32 {
    1e-3
}
#[cfg(feature = "command")]
fn default_half() -> f32 {
    0.5
}
#[cfg(feature = "command")]
fn default_wire_thickness() -> f32 {
    0.02
}

/// Which boolean a [`ModifierKind::Boolean`] computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum BooleanModifierMode {
    /// Everything in the stage's input or the operand.
    Union,
    /// The stage's input minus the operand.
    Difference,
    /// Everything in both.
    Intersection,
}

impl BooleanModifierMode {
    /// `"union"`, `"difference"` or `"intersection"`.
    pub fn as_str(self) -> &'static str {
        match self {
            BooleanModifierMode::Union => "union",
            BooleanModifierMode::Difference => "difference",
            BooleanModifierMode::Intersection => "intersection",
        }
    }
}

/// What a boolean modifier's operand name stands for, set with
/// [`ModifierStack::set_operand`].
#[derive(Clone, Debug)]
pub enum Operand {
    /// The operand's mesh, in the same space as the stack's mesh.
    Mesh(Arc<Mesh>),
    /// A curve (for a curve deform), in the same space.
    Curve(Arc<crate::curve::Curve>),
    /// No usable mesh; the text says why (e.g. "no object named 'cutter'").
    /// The boolean stage reports it as its error and passes its input
    /// through.
    Unavailable(String),
}

crate::wire::tagged_enum! {
tag = "type", remote = "ModifierKind", cfg(feature = "command");
/// The built-in modifier kinds. On the wire (feature `command`) each is a
/// JSON object tagged by `"type"`, e.g.
/// `{"type":"bevel","width":0.02,"segments":3,"angle_deg":30}`.
#[derive(Clone, Debug)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)
)]
pub enum ModifierKind {
    /// Catmull-Clark subdivision.
    Subdivide {
        /// Levels, 1..=4 (default 1).
        #[cfg_attr(feature = "command", serde(default = "default_one_u32"))]
        levels: u32,
    },
    /// Mirror across the plane through the origin normal to `axis`.
    Mirror {
        /// Mirror axis.
        axis: ModAxis,
        /// Weld distance on the mirror plane (default 1e-4).
        #[cfg_attr(feature = "command", serde(default = "default_merge"))]
        merge_distance: f32,
    },
    /// Bevel of the edges sharper than `angle_deg` (all edges when absent).
    Bevel {
        /// Width (meaning set by `width_mode`).
        width: f32,
        /// Profile segments, 1..=256 (default 1).
        #[cfg_attr(feature = "command", serde(default = "default_one_u32"))]
        segments: u32,
        /// Profile shape in (0, 1); 0.5 is circular (default).
        #[cfg_attr(feature = "command", serde(default = "default_profile"))]
        profile: f32,
        /// Bevel edges whose faces meet at more than this many degrees
        /// (default: every edge).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        angle_deg: Option<f32>,
        /// How `width` is measured (default `offset`).
        #[cfg_attr(feature = "command", serde(default))]
        width_mode: WidthMode,
        /// Limit the width so bevels do not overlap (default true).
        #[cfg_attr(feature = "command", serde(default = "default_true"))]
        clamp: bool,
        /// Write custom normals that keep flat faces flat (default false).
        #[cfg_attr(feature = "command", serde(default))]
        harden_normals: bool,
    },
    /// Weld vertices closer than `distance`: every chain of close vertices
    /// becomes one vertex at its lowest-slot member's position (merge by
    /// distance; [`ModifierKind::Weld`] is Blender's Weld modifier).
    Merge {
        /// Weld distance (> 0).
        distance: f32,
    },
    /// Scale, then rotate (Euler XYZ degrees), then translate, about the origin.
    Transform {
        /// Translation (default 0).
        #[cfg_attr(feature = "command", serde(default))]
        translate: Vec3,
        /// Rotation in degrees, applied X, then Y, then Z (default 0).
        #[cfg_attr(feature = "command", serde(default))]
        rotate_deg: Vec3,
        /// Per-axis scale (default 1).
        #[cfg_attr(feature = "command", serde(default = "default_scale"))]
        scale: Vec3,
    },
    /// Repeated copies: linear (`offset`) or radial (`axis`, `angle_deg`, `center`).
    Array {
        /// Copies including the original, 1..=10000.
        count: u32,
        /// Linear: translation between copies (default `[1, 0, 0]` when no `axis`).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        offset: Option<Vec3>,
        /// Radial: rotation axis.
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        axis: Option<AxisArg>,
        /// Radial: total angle in degrees (default 360).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        angle_deg: Option<f32>,
        /// Radial: a point on the axis (default origin).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        center: Option<Vec3>,
        /// Weld coincident vertices of neighbouring copies (default 0 = off).
        #[cfg_attr(feature = "command", serde(default))]
        merge_distance: f32,
        /// Grid: repeat the whole row this many times along `offset2`.
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        count2: Option<u32>,
        /// Grid: translation between rows.
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        offset2: Option<Vec3>,
        /// Grid: repeat the whole layer this many times along `offset3`.
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        count3: Option<u32>,
        /// Grid: translation between layers.
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        offset3: Option<Vec3>,
        /// Radial: turn each copy with its position (default true); false
        /// keeps the copies upright and only moves them around the axis.
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        rotate_copies: Option<bool>,
    },
    /// Thickness: an inner shell plus rim quads along boundaries.
    Solidify {
        /// Wall thickness (> 0).
        thickness: f32,
        /// Shell placement in [-1, 1]: -1 inwards (default), 1 outwards.
        #[cfg_attr(feature = "command", serde(default = "default_thickness_offset"))]
        offset: f32,
        /// Keep wall thickness at corners (default false).
        #[cfg_attr(feature = "command", serde(default))]
        even_thickness: bool,
        /// Close boundaries with rim quads (default true).
        #[cfg_attr(feature = "command", serde(default = "default_true"))]
        fill_rim: bool,
    },
    /// Boolean with another mesh, the operand (by name; see
    /// [`ModifierStack::set_operand`]). Both must be closed; an open or
    /// missing operand makes the stage pass its input through with an error.
    Boolean {
        /// The operand's name (in a session: another object; its evaluated
        /// mesh, modifiers included).
        with: String,
        /// `union`, `difference` (input minus operand) or `intersection`.
        mode: BooleanModifierMode,
    },
    /// Blender's Weld modifier: merges vertices closer than `distance`,
    /// greedily or along edges, each merged vertex at the mean of its
    /// group; collapsed faces are removed (see [`super::weld()`]).
    Weld {
        /// Merge distance, >= 0 (default 0.001).
        #[cfg_attr(feature = "command", serde(default = "default_weld_distance"))]
        distance: f32,
        /// `all` (default): any vertices strictly closer than `distance`;
        /// `connected`: only along edges, groups whose means are at most
        /// `distance` apart.
        #[cfg_attr(feature = "command", serde(default))]
        mode: WeldMode,
    },
    /// Blender's Smooth modifier: every vertex moves `factor` of the way to
    /// the mean of the midpoints of its edges, all at once, `repeat` times;
    /// open-border vertices too (their edges along the border and inwards).
    Smooth {
        /// Share of the way per pass, -10..=10 (default 0.5); outside 0..=1
        /// it overshoots or pushes apart.
        #[cfg_attr(feature = "command", serde(default = "default_half"))]
        factor: f32,
        /// Passes, 0..=1000 (default 1).
        #[cfg_attr(feature = "command", serde(default = "default_one_u32"))]
        repeat: u32,
        /// Axes that may change, letters from `xyz` (default all).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        axes: Option<String>,
    },
    /// Blender's Cast modifier: moves vertices towards a sphere, a cylinder
    /// or a cuboid about `center` (see [`super::cast()`]).
    Cast {
        /// `sphere` (default), `cylinder` or `cuboid`.
        #[cfg_attr(feature = "command", serde(default))]
        shape: CastShape,
        /// Share of the way to the shape, -10..=10 (default 0.5).
        #[cfg_attr(feature = "command", serde(default = "default_half"))]
        factor: f32,
        /// Only vertices within this distance of the centre move; 0 = all
        /// (default 0).
        #[cfg_attr(feature = "command", serde(default))]
        radius: f32,
        /// The shape's size; 0 = automatic (default 0).
        #[cfg_attr(feature = "command", serde(default))]
        size: f32,
        /// Use `radius` as the size when it is > 0 (default true).
        #[cfg_attr(feature = "command", serde(default = "default_true"))]
        size_from_radius: bool,
        /// Axes along which vertices may move, letters from `xyz` (default all).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        axes: Option<String>,
        /// The shape's centre (default the origin).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        center: Option<Vec3>,
        /// The cylinder's axis (default `y`).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        cylinder_axis: Option<ModAxis>,
    },
    /// Moves every vertex onto another object's surface, the target (by
    /// name, like a boolean's operand; see [`ModifierStack::set_operand`]
    /// and [`super::shrinkwrap_to`]). Topology is kept.
    Shrinkwrap {
        /// The target's name (in a session: another object; its evaluated
        /// mesh, modifiers included).
        target: String,
        /// `nearest` (default), `project` or `nearest_vertex`.
        #[cfg_attr(feature = "command", serde(default))]
        mode: WrapMethod,
        /// How the offset is applied (default `on_surface`; not for
        /// `nearest_vertex`).
        #[cfg_attr(feature = "command", serde(default))]
        snap: SnapMode,
        /// Distance kept from the target (default 0).
        #[cfg_attr(feature = "command", serde(default))]
        offset: f32,
        /// Project: ray direction (default: each vertex's normal).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        axis: Option<AxisArg>,
        /// Project: cast along the direction (default true).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        positive: Option<bool>,
        /// Project: cast against the direction (default false).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        negative: Option<bool>,
        /// Project: face sides to ignore (default `off`).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        cull: Option<CullFace>,
        /// Project: swap the culled side for the backward ray (default false).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        invert_cull: Option<bool>,
        /// Project: longest ray (default 0: no limit).
        #[cfg_attr(
            feature = "command",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        limit: Option<f32>,
    },
    /// Struts along every face edge (see [`super::wireframe`]).
    Wireframe {
        /// Strut thickness (> 0; default 0.02).
        #[cfg_attr(feature = "command", serde(default = "default_wire_thickness"))]
        thickness: f32,
        /// Placement in [-1, 1]: 0 centred (default), 1 outside, -1 inside.
        #[cfg_attr(feature = "command", serde(default))]
        offset: f32,
        /// Keep the strut width at sharp corners (default true).
        #[cfg_attr(feature = "command", serde(default = "default_true"))]
        even_thickness: bool,
        /// Thickness times the mean edge length at each vertex (default false).
        #[cfg_attr(feature = "command", serde(default))]
        relative_thickness: bool,
        /// Drop the input faces (default true) or keep them.
        #[cfg_attr(feature = "command", serde(default = "default_true"))]
        replace_original: bool,
        /// Close the struts along open borders (default false).
        #[cfg_attr(feature = "command", serde(default))]
        boundary: bool,
    },
    /// Twist, bend, taper or stretch along an axis (Blender's Simple
    /// Deform; see [`super::deform`]).
    SimpleDeform(super::SimpleDeformParams),
    /// Free-form deformation by a lattice of control points (Blender's
    /// Lattice; see [`super::lattice`]).
    Lattice(super::LatticeParams),
    /// A sine-like wave over the surface (Blender's Wave; see
    /// [`super::deform`]).
    Wave(super::WaveParams),
    /// Lays the mesh along another object, a curve (by name, like a
    /// boolean's operand; Blender's Curve modifier; see
    /// [`super::curve_deform`]). Topology is kept.
    CurveDeform(super::CurveDeformParams),
    /// Rebuilds the input as an even grid of quads (Blender's Remesh in
    /// Voxel mode; see [`crate::ops::voxel_remesh`]).
    Remesh(super::RemeshParams),
    /// Simplifies by edge collapse (Blender's Decimate in Collapse mode;
    /// see [`crate::ops::decimate`]). Needs the `decimate` feature.
    Decimate(super::DecimateParams),
    /// Adds square tubes around a skeleton of points and edges to the
    /// input (Blender's Skin; see [`crate::ops::skin_mesh`]).
    Skin(ops::SkinParams),
    /// A modifier supplied by code (not serializable).
    #[cfg_attr(feature = "command", serde(skip))]
    Custom(Arc<dyn Modifier>),
}
}

impl PartialEq for ModifierKind {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ModifierKind::Custom(a), ModifierKind::Custom(b)) => {
                Arc::ptr_eq(a, b)
                    || (a.type_name() == b.type_name() && a.cache_key() == b.cache_key())
            }
            (ModifierKind::Custom(_), _) | (_, ModifierKind::Custom(_)) => false,
            _ => format!("{self:?}") == format!("{other:?}"),
        }
    }
}

/// A rejected modifier parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModifierParamError {
    /// Field name, e.g. `"width"`.
    pub field: &'static str,
    /// What is wrong.
    pub reason: String,
}

fn bad(field: &'static str, reason: impl Into<String>) -> ModifierParamError {
    ModifierParamError {
        field,
        reason: reason.into(),
    }
}

/// The `axes` mask of a smooth or cast modifier: letters from `xyz`
/// (default all).
fn axes_mask(axes: Option<&str>) -> Result<[bool; 3], ModifierParamError> {
    let Some(s) = axes else {
        return Ok([true; 3]);
    };
    let mut out = [false; 3];
    for c in s.chars() {
        match c.to_ascii_lowercase() {
            'x' => out[0] = true,
            'y' => out[1] = true,
            'z' => out[2] = true,
            _ => {
                return Err(bad(
                    "axes",
                    format!("must be letters from \"xyz\" (e.g. \"xz\"), got {s:?}"),
                ))
            }
        }
    }
    if out == [false; 3] {
        return Err(bad("axes", "must name at least one axis, e.g. \"xyz\""));
    }
    Ok(out)
}

/// The largest factor magnitude of smooth and cast modifiers.
const MAX_MOD_FACTOR: f32 = 10.0;

fn factor_ok(factor: f32) -> Result<(), ModifierParamError> {
    if factor.is_finite() && factor.abs() <= MAX_MOD_FACTOR {
        Ok(())
    } else {
        Err(bad("factor", "must be a number in -10..=10"))
    }
}

/// Checks a stage's output. The deform kinds (simple_deform, lattice,
/// wave), shrinkwrap, smooth and cast only move vertices of their input (a
/// validated stage or the session's mesh) and drop whole attribute layers,
/// so the one invariant they can break is a finite position (a smooth
/// factor outside 0..2 over many passes, a cast with a huge size): they
/// skip the full topology walk, which costs more than the move itself.
/// Every other kind is validated in full.
fn check_stage(kind: &ModifierKind, m: &Mesh) -> Result<(), Vec<crate::mesh::ValidationError>> {
    match kind {
        ModifierKind::SimpleDeform(_)
        | ModifierKind::Lattice(_)
        | ModifierKind::Wave(_)
        | ModifierKind::Shrinkwrap { .. }
        | ModifierKind::CurveDeform(_)
        | ModifierKind::Smooth { .. }
        | ModifierKind::Cast { .. } => finite_positions(&m.v_he, &m.pos),
        _ => m.validate(),
    }
}

/// [`check_stage`] for the move-only kinds: every live position finite.
fn finite_positions(
    v_he: &[u32],
    pos: &[Point3],
) -> Result<(), Vec<crate::mesh::ValidationError>> {
    // The usual case first, in one branch-free pass: no coordinate of any
    // slot (live or dead) has the all-ones exponent of an infinity or NaN.
    const EXP: u32 = 0x7f80_0000;
    if !pos
        .iter()
        .flatten()
        .fold(false, |any, c| any | (c.to_bits() & EXP == EXP))
    {
        return Ok(());
    }
    let bad: Vec<_> = v_he
        .iter()
        .zip(pos)
        .enumerate()
        .filter(|(_, (&h, p))| h != DEAD && !p.iter().all(|c| c.is_finite()))
        .take(64)
        .map(|(v, _)| crate::mesh::ValidationError::NonFinitePosition(v as u32))
        .collect();
    if bad.is_empty() {
        Ok(())
    } else {
        Err(bad)
    }
}

/// A stage error for an output that failed [`check_stage`].
fn invalid_stage(errs: &[crate::mesh::ValidationError]) -> String {
    format!("left an invalid mesh: {:?}", &errs[..errs.len().min(4)])
}

/// The static field name of a lattice parameter error (`points[3].index`
/// reports as `points`, with the full path in the reason).
fn lattice_field(f: &str) -> &'static str {
    const FIELDS: [&str; 6] = [
        "resolution",
        "interpolation",
        "bounds_min",
        "bounds_max",
        "points",
        "strength",
    ];
    FIELDS
        .iter()
        .find(|&&x| f == x || f.starts_with(&format!("{x}[")))
        .copied()
        .unwrap_or("points")
}

fn finite3(field: &'static str, v: Vec3) -> Result<(), ModifierParamError> {
    if v.iter().all(|c| c.is_finite()) {
        Ok(())
    } else {
        Err(bad(field, "must be finite numbers"))
    }
}

impl ModifierKind {
    /// Checks the parameters (ranges, finiteness), naming the bad field.
    pub fn validate(&self) -> Result<(), ModifierParamError> {
        match self {
            ModifierKind::Subdivide { levels } => {
                if !(1..=4).contains(levels) {
                    return Err(bad("levels", format!("{levels} is outside 1..=4")));
                }
            }
            ModifierKind::Mirror { merge_distance, .. } => {
                if !(merge_distance.is_finite() && *merge_distance >= 0.0) {
                    return Err(bad("merge_distance", "must be >= 0"));
                }
            }
            ModifierKind::Bevel {
                width,
                segments,
                profile,
                angle_deg,
                ..
            } => {
                if !(0.0..=ops::MAX_BEVEL_WIDTH).contains(width) {
                    return Err(bad("width", "must be a finite number in 0..=1000000"));
                }
                if !(1..=ops::MAX_BEVEL_SEGMENTS).contains(segments) {
                    return Err(bad(
                        "segments",
                        format!("{segments} is outside 1..={}", ops::MAX_BEVEL_SEGMENTS),
                    ));
                }
                if !(profile.is_finite() && *profile > 0.0 && *profile < 1.0) {
                    return Err(bad("profile", "must be in (0, 1); 0.5 is circular"));
                }
                if let Some(a) = angle_deg {
                    if !(a.is_finite() && (0.0..=180.0).contains(a)) {
                        return Err(bad("angle_deg", "must be in 0..=180"));
                    }
                }
            }
            ModifierKind::Merge { distance } => {
                if !(distance.is_finite() && *distance > 0.0) {
                    return Err(bad("distance", "must be > 0"));
                }
            }
            ModifierKind::Transform {
                translate,
                rotate_deg,
                scale,
            } => {
                finite3("translate", *translate)?;
                finite3("rotate_deg", *rotate_deg)?;
                finite3("scale", *scale)?;
            }
            ModifierKind::Array { .. } => {
                self.array_options()?;
            }
            ModifierKind::Solidify {
                thickness, offset, ..
            } => {
                if !(thickness.is_finite() && *thickness >= 0.0) {
                    return Err(bad("thickness", "must be a finite number >= 0"));
                }
                if !(offset.is_finite() && (-1.0..=1.0).contains(offset)) {
                    return Err(bad("offset", "must be in [-1, 1]"));
                }
            }
            ModifierKind::Boolean { with, .. } => {
                if with.trim().is_empty() {
                    return Err(bad("with", "must name the operand object"));
                }
            }
            ModifierKind::Weld { distance, .. } => {
                if !(distance.is_finite() && *distance >= 0.0) {
                    return Err(bad("distance", "must be a finite number >= 0"));
                }
            }
            ModifierKind::Smooth {
                factor,
                repeat,
                axes,
            } => {
                factor_ok(*factor)?;
                if *repeat > ops::MAX_SMOOTH_REPEAT {
                    return Err(bad(
                        "repeat",
                        format!("{repeat} is outside 0..={}", ops::MAX_SMOOTH_REPEAT),
                    ));
                }
                axes_mask(axes.as_deref())?;
            }
            ModifierKind::Cast { .. } => {
                self.cast_options()?;
            }
            ModifierKind::Shrinkwrap { target, .. } => {
                if target.trim().is_empty() {
                    return Err(bad("target", "must name the target object"));
                }
                self.wrap_options()?;
            }
            ModifierKind::CurveDeform(p) => {
                if p.curve.trim().is_empty() {
                    return Err(bad("curve", "must name the curve object"));
                }
            }
            ModifierKind::Wireframe { .. } => {
                self.wireframe_options()?;
            }
            ModifierKind::SimpleDeform(p) => p.validate().map_err(|(f, r)| bad(f, r))?,
            ModifierKind::Wave(p) => p.validate().map_err(|(f, r)| bad(f, r))?,
            ModifierKind::Lattice(p) => p.validate().map_err(|(f, r)| ModifierParamError {
                field: lattice_field(&f),
                reason: if lattice_field(&f) == f { r } else { format!("{f}: {r}") },
            })?,
            ModifierKind::Remesh(p) => p.validate().map_err(|(f, r)| bad(f, r))?,
            ModifierKind::Decimate(p) => p.validate().map_err(|(f, r)| bad(f, r))?,
            ModifierKind::Skin(p) => p.validate().map_err(|e| bad(e.field, e.reason))?,
            ModifierKind::Custom(_) => {}
        }
        Ok(())
    }

    /// The cast options of a `Cast` modifier (checked).
    pub fn cast_options(&self) -> Result<CastOptions, ModifierParamError> {
        let ModifierKind::Cast {
            shape,
            factor,
            radius,
            size,
            size_from_radius,
            axes,
            center,
            cylinder_axis,
        } = self
        else {
            return Err(bad("type", "not a cast modifier"));
        };
        factor_ok(*factor)?;
        if !(radius.is_finite() && *radius >= 0.0) {
            return Err(bad("radius", "must be a finite number >= 0 (0: every vertex)"));
        }
        if !(size.is_finite() && *size >= 0.0) {
            return Err(bad("size", "must be a finite number >= 0 (0: automatic)"));
        }
        let center = center.unwrap_or([0.0; 3]);
        finite3("center", center)?;
        Ok(CastOptions {
            shape: *shape,
            factor: *factor,
            radius: *radius,
            size: *size,
            size_from_radius: *size_from_radius,
            axes: axes_mask(axes.as_deref())?,
            center,
            cylinder_axis: match cylinder_axis.unwrap_or(ModAxis::Y) {
                ModAxis::X => 0,
                ModAxis::Y => 1,
                ModAxis::Z => 2,
            },
        })
    }

    /// The object this modifier reads (a boolean's `with`, a shrinkwrap's
    /// `target`), `None` for the others.
    pub fn operand_name(&self) -> Option<&str> {
        match self {
            ModifierKind::Boolean { with, .. } => Some(with),
            ModifierKind::Shrinkwrap { target, .. } => Some(target),
            ModifierKind::CurveDeform(p) => Some(&p.curve),
            _ => None,
        }
    }

    /// The operand name's field (`"with"`, `"target"` or `"curve"`).
    pub fn operand_field(&self) -> Option<&'static str> {
        match self {
            ModifierKind::Boolean { .. } => Some("with"),
            ModifierKind::Shrinkwrap { .. } => Some("target"),
            ModifierKind::CurveDeform(_) => Some("curve"),
            _ => None,
        }
    }

    /// Mutable [`operand_name`](Self::operand_name) (renames).
    pub fn operand_name_mut(&mut self) -> Option<&mut String> {
        match self {
            ModifierKind::Boolean { with, .. } => Some(with),
            ModifierKind::Shrinkwrap { target, .. } => Some(target),
            ModifierKind::CurveDeform(p) => Some(&mut p.curve),
            _ => None,
        }
    }

    /// The wrap options of a `Shrinkwrap` modifier (checked; the target is
    /// not).
    pub fn wrap_options(&self) -> Result<WrapOptions, ModifierParamError> {
        let ModifierKind::Shrinkwrap {
            mode,
            snap,
            offset,
            axis,
            positive,
            negative,
            cull,
            invert_cull,
            limit,
            ..
        } = *self
        else {
            return Err(bad("type", "not a shrinkwrap modifier"));
        };
        if !(offset.is_finite() && offset.abs() <= crate::MAX_COORDINATE) {
            return Err(bad("offset", "must be a finite number in -1e9..=1e9"));
        }
        if mode != WrapMethod::Project {
            for (field, given) in [
                ("axis", axis.is_some()),
                ("positive", positive.is_some()),
                ("negative", negative.is_some()),
                ("cull", cull.is_some()),
                ("invert_cull", invert_cull.is_some()),
                ("limit", limit.is_some()),
            ] {
                if given {
                    return Err(bad(field, "only applies to \"mode\":\"project\""));
                }
            }
        }
        if mode == WrapMethod::NearestVertex && snap != SnapMode::OnSurface {
            return Err(bad(
                "snap",
                "nearest_vertex has no snap modes (its offset is always towards the original position)",
            ));
        }
        let axis = match axis {
            Some(a) => {
                let v = a.vector();
                finite3("axis", v)?;
                if v.iter().all(|&c| c == 0.0) {
                    return Err(bad("axis", "must not be the zero vector"));
                }
                Some(v)
            }
            None => None,
        };
        let (positive, negative) = (positive.unwrap_or(true), negative.unwrap_or(false));
        if !positive && !negative {
            return Err(bad(
                "positive",
                "positive and negative are both false, so no ray is cast; set one true",
            ));
        }
        let limit = limit.unwrap_or(0.0);
        if !(limit.is_finite() && limit >= 0.0) {
            return Err(bad("limit", "must be a finite number >= 0 (0: no limit)"));
        }
        Ok(WrapOptions {
            method: mode,
            snap,
            offset,
            axis,
            positive,
            negative,
            cull: cull.unwrap_or_default(),
            invert_cull: invert_cull.unwrap_or(false),
            limit,
        })
    }

    /// The options of a `Wireframe` modifier (checked).
    pub fn wireframe_options(&self) -> Result<WireframeOptions, ModifierParamError> {
        let ModifierKind::Wireframe {
            thickness,
            offset,
            even_thickness,
            relative_thickness,
            replace_original,
            boundary,
        } = *self
        else {
            return Err(bad("type", "not a wireframe modifier"));
        };
        if !(thickness.is_finite() && thickness > 0.0 && thickness <= crate::MAX_COORDINATE) {
            return Err(bad("thickness", "must be a finite number > 0"));
        }
        if !(offset.is_finite() && (-1.0..=1.0).contains(&offset)) {
            return Err(bad("offset", "must be in [-1, 1]"));
        }
        Ok(WireframeOptions {
            thickness,
            offset,
            even_thickness,
            relative_thickness,
            replace_original,
            boundary,
        })
    }

    /// The array options of an `Array` modifier (checked).
    pub fn array_options(&self) -> Result<ArrayOptions, ModifierParamError> {
        let ModifierKind::Array {
            count,
            offset,
            axis,
            angle_deg,
            center,
            merge_distance,
            count2,
            offset2,
            count3,
            offset3,
            rotate_copies,
        } = *self
        else {
            return Err(bad("type", "not an array modifier"));
        };
        array_options(
            count,
            offset,
            axis,
            angle_deg,
            center,
            merge_distance,
            ArrayExtra {
                count2,
                offset2,
                count3,
                offset3,
                rotate_copies,
            },
        )
    }
}

/// The optional array arguments beyond the row: grid repetition and the
/// radial `rotate_copies` switch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ArrayExtra {
    /// Rows (repeats of the whole row along `offset2`).
    pub count2: Option<u32>,
    /// Translation between rows.
    pub offset2: Option<Vec3>,
    /// Layers (repeats of all rows along `offset3`).
    pub count3: Option<u32>,
    /// Translation between layers.
    pub offset3: Option<Vec3>,
    /// Radial only: turn copies with their position (default true).
    pub rotate_copies: Option<bool>,
}

/// Builds and checks array options from wire arguments: `axis` selects a
/// radial array (with `angle_deg`, default 360, and `center`, default
/// origin), otherwise `offset` (default `[1, 0, 0]`) a linear one. `extra`
/// adds grid rows/layers and the radial `rotate_copies`.
pub fn array_options(
    count: u32,
    offset: Option<Vec3>,
    axis: Option<AxisArg>,
    angle_deg: Option<f32>,
    center: Option<Vec3>,
    merge_distance: f32,
    extra: ArrayExtra,
) -> Result<ArrayOptions, ModifierParamError> {
    if !(1..=super::MAX_ARRAY_COUNT).contains(&count) {
        return Err(bad(
            "count",
            format!("{count} is outside 1..={}", super::MAX_ARRAY_COUNT),
        ));
    }
    if !(merge_distance.is_finite() && merge_distance >= 0.0) {
        return Err(bad("merge_distance", "must be >= 0"));
    }
    let mode = match axis {
        Some(ax) => {
            if offset.is_some() {
                return Err(bad(
                    "offset",
                    "give offset (linear array) or axis (radial array), not both",
                ));
            }
            let v = ax.vector();
            finite3("axis", v)?;
            if v.iter().all(|&c| c == 0.0) {
                return Err(bad("axis", "must not be the zero vector"));
            }
            let angle = angle_deg.unwrap_or(360.0);
            if !angle.is_finite() {
                return Err(bad("angle_deg", "must be finite"));
            }
            let c = center.unwrap_or([0.0; 3]);
            finite3("center", c)?;
            ArrayMode::Radial {
                axis: v,
                angle_deg: angle,
                centre: c,
                rotate_copies: extra.rotate_copies.unwrap_or(true),
            }
        }
        None => {
            if angle_deg.is_some() {
                return Err(bad(
                    "angle_deg",
                    "only applies to a radial array (give axis)",
                ));
            }
            if center.is_some() {
                return Err(bad("center", "only applies to a radial array (give axis)"));
            }
            if extra.rotate_copies.is_some() {
                return Err(bad(
                    "rotate_copies",
                    "only applies to a radial array (give axis)",
                ));
            }
            let o = offset.unwrap_or([1.0, 0.0, 0.0]);
            finite3("offset", o)?;
            ArrayMode::Linear { offset: o }
        }
    };
    let mut grid = super::array::NO_GRID;
    for (k, (cf, of, c, o)) in [
        ("count2", "offset2", extra.count2, extra.offset2),
        ("count3", "offset3", extra.count3, extra.offset3),
    ]
    .into_iter()
    .enumerate()
    {
        match (c, o) {
            (None, None) => {}
            (Some(_), None) => {
                return Err(bad(
                    of,
                    format!("{cf} needs {of}, the translation between repeats, e.g. [0,0,1]"),
                ))
            }
            (None, Some(_)) => {
                return Err(bad(
                    cf,
                    format!("{of} needs {cf}, the number of repeats (>= 1)"),
                ))
            }
            (Some(n), Some(v)) => {
                if n == 0 {
                    return Err(bad(cf, "must be >= 1"));
                }
                finite3(of, v)?;
                grid[k] = (n, v);
            }
        }
    }
    let opts = ArrayOptions {
        count,
        mode,
        merge_distance,
        grid,
    };
    let total = opts.total_copies();
    if total > super::MAX_ARRAY_COUNT as u64 {
        return Err(bad(
            if extra.count2.is_some() || extra.count3.is_some() {
                "count2"
            } else {
                "count"
            },
            format!(
                "count * count2 * count3 = {total} copies is over {}; lower the counts",
                super::MAX_ARRAY_COUNT
            ),
        ));
    }
    Ok(opts)
}

/// Reverses every face (vertex and face ids kept; corner layers follow
/// their vertices).
fn flip_all(mesh: &mut Mesh) -> Result<(), String> {
    if mesh.has_garbage() {
        mesh.compact();
    }
    let m: &Mesh = mesh;
    let mut out = Out::new(m);
    let mut verts = Vec::new();
    let mut src = Vec::new();
    for f in m.faces() {
        verts.clear();
        src.clear();
        let hs: Vec<_> = m.face_halfedges(f).collect();
        for h in hs.iter().rev() {
            verts.push(m.from_vertex(*h).0);
            src.push(h.0);
        }
        out.push_face_copy(&verts, &src, f.0);
    }
    let (nm, _) = out.finish(false, m.face_slots())?;
    *mesh = nm;
    Ok(())
}

/// Removes stored normals and the tangents that belong to them.
fn strip_normals(m: &mut Mesh) {
    m.remove_attr(AttrDomain::Corner, NORMAL);
    m.remove_attr(AttrDomain::Vertex, NORMAL);
    m.remove_attr(AttrDomain::Corner, crate::attr::TANGENT);
    m.remove_attr(AttrDomain::Vertex, crate::attr::TANGENT);
}

fn euler_xyz_deg(r: Vec3) -> [Vec3; 3] {
    let (sx, cx) = r[0].to_radians().sin_cos();
    let (sy, cy) = r[1].to_radians().sin_cos();
    let (sz, cz) = r[2].to_radians().sin_cos();
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    mat3_mul(&rz, &mat3_mul(&ry, &rx))
}

fn mat3_mul(a: &[Vec3; 3], b: &[Vec3; 3]) -> [Vec3; 3] {
    let mut o = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            o[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    o
}

fn mat3_apply(m: &[Vec3; 3], v: Vec3) -> Vec3 {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

impl Modifier for ModifierKind {
    fn type_name(&self) -> &str {
        match self {
            ModifierKind::Subdivide { .. } => "subdivide",
            ModifierKind::Mirror { .. } => "mirror",
            ModifierKind::Bevel { .. } => "bevel",
            ModifierKind::Merge { .. } => "merge",
            ModifierKind::Transform { .. } => "transform",
            ModifierKind::Array { .. } => "array",
            ModifierKind::Solidify { .. } => "solidify",
            ModifierKind::Boolean { .. } => "boolean",
            ModifierKind::Weld { .. } => "weld",
            ModifierKind::Smooth { .. } => "smooth",
            ModifierKind::Cast { .. } => "cast",
            ModifierKind::Shrinkwrap { .. } => "shrinkwrap",
            ModifierKind::Wireframe { .. } => "wireframe",
            ModifierKind::SimpleDeform(_) => "simple_deform",
            ModifierKind::CurveDeform(_) => "curve_deform",
            ModifierKind::Lattice(_) => "lattice",
            ModifierKind::Wave(_) => "wave",
            ModifierKind::Remesh(_) => "remesh",
            ModifierKind::Decimate(_) => "decimate",
            ModifierKind::Skin(_) => "skin",
            ModifierKind::Custom(c) => c.type_name(),
        }
    }

    fn cache_key(&self) -> u64 {
        let mut h = FxHasher::default();
        match self {
            ModifierKind::Custom(c) => {
                h.write(c.type_name().as_bytes());
                h.write_u64(c.cache_key());
            }
            // A lattice can carry up to 64³ points: hash them directly
            // instead of formatting them (bit patterns, so equal keys mean
            // equal parameters, as with the Debug strings below).
            ModifierKind::Lattice(p) => {
                h.write(b"lattice\xff");
                p.resolution.iter().for_each(|&x| h.write_u32(x));
                h.write(format!("{:?}", p.interpolation).as_bytes());
                h.write_u32(p.strength.to_bits());
                for b in [p.bounds_min, p.bounds_max] {
                    match b {
                        Some(v) => v.iter().for_each(|c| h.write_u32(c.to_bits())),
                        None => h.write_u8(0xfe),
                    }
                }
                h.write_usize(p.points.len());
                for q in &p.points {
                    q.index.iter().for_each(|&x| h.write_u32(x));
                    for v in [q.offset, q.position] {
                        match v {
                            Some(v) => {
                                h.write_u8(1);
                                v.iter().for_each(|c| h.write_u32(c.to_bits()));
                            }
                            None => h.write_u8(0),
                        }
                    }
                }
            }
            // The resolved options, so an omitted field and its default
            // (positive None and Some(true), say) share a key.
            ModifierKind::Shrinkwrap { target, .. } => match self.wrap_options() {
                Ok(o) => {
                    h.write(b"shrinkwrap\xff");
                    h.write(target.as_bytes());
                    h.write(format!("{o:?}").as_bytes());
                }
                Err(_) => h.write(format!("{self:?}").as_bytes()),
            },
            // Debug output of f32 is the shortest exact round trip, so equal
            // strings mean equal parameters.
            _ => h.write(format!("{self:?}").as_bytes()),
        }
        h.finish()
    }

    fn predict_faces(&self, mesh: &Mesh) -> Option<usize> {
        let f = mesh.num_faces();
        match self {
            ModifierKind::Subdivide { levels } => Some(
                (mesh.num_edges() * 2)
                    .saturating_mul(4usize.saturating_pow(levels.saturating_sub(1))),
            ),
            ModifierKind::Mirror { .. } => Some(f * 2),
            ModifierKind::Merge { .. }
            | ModifierKind::Transform { .. }
            | ModifierKind::Weld { .. }
            | ModifierKind::Smooth { .. }
            | ModifierKind::Cast { .. } => Some(f),
            | ModifierKind::SimpleDeform(_)
            | ModifierKind::Lattice(_)
            | ModifierKind::Wave(_) => Some(f),
            ModifierKind::Bevel {
                segments,
                angle_deg,
                ..
            } => {
                let e = match angle_deg {
                    Some(a) => ops::edges_by_angle(mesh, *a).len(),
                    None => mesh.num_edges(),
                };
                Some(ops::predict_bevel_edge_faces(f, e, *segments))
            }
            ModifierKind::Array { .. } => {
                let n = self.array_options().map_or(1, |o| o.total_copies());
                Some(f.saturating_mul(n.min(u32::MAX as u64) as usize))
            }
            ModifierKind::Solidify { fill_rim, .. } => {
                let b: usize = mesh.boundary_loops().iter().map(|l| l.len()).sum();
                Some(super::predict_solidify_faces(f, b, *fill_rim))
            }
            // Depends on the operand: see `predict_boolean_faces`.
            ModifierKind::Boolean { .. } => None,
            // Moves vertices only.
            ModifierKind::Shrinkwrap { .. } | ModifierKind::CurveDeform(_) => Some(f),
            ModifierKind::Wireframe {
                boundary,
                replace_original,
                ..
            } => Some(super::predict_wireframe_faces(
                mesh,
                *boundary,
                *replace_original,
            )),
            // An estimate: the stage checks its real count itself.
            ModifierKind::Remesh(p) => {
                Some(ops::predict_voxel_faces(mesh, p.voxel_size).min(usize::MAX as u64) as usize)
            }
            ModifierKind::Decimate(p) => Some(p.predict_faces(mesh)),
            ModifierKind::Skin(p) => Some(f.saturating_add(super::remesh::skin_faces(p))),
            ModifierKind::Custom(c) => c.predict_faces(mesh),
        }
    }

    fn apply(&self, mesh: &mut Mesh) -> Result<ModifierOutput, String> {
        self.validate()
            .map_err(|e| format!("{}: {}", e.field, e.reason))?;
        let mut out = ModifierOutput::default();
        match self {
            ModifierKind::Subdivide { levels } => {
                ops::subdivide_catmull_clark(mesh, *levels);
                strip_normals(mesh);
                out.renumbered = true;
            }
            ModifierKind::Mirror {
                axis,
                merge_distance,
            } => {
                ops::mirror(mesh, &ops::MirrorOptions::new(axis.ops(), *merge_distance));
                strip_normals(mesh);
            }
            ModifierKind::Bevel {
                width,
                segments,
                profile,
                angle_deg,
                width_mode,
                clamp,
                harden_normals,
            } => {
                let edges = match angle_deg {
                    Some(a) => ops::edges_by_angle(mesh, *a),
                    None => mesh.edges().collect(),
                };
                if edges.is_empty() {
                    out.warnings.push(match angle_deg {
                        Some(a) => {
                            format!("no edges are sharper than {a} degrees; nothing to bevel")
                        }
                        None => "the mesh has no edges; nothing to bevel".into(),
                    });
                    return Ok(out);
                }
                if *width == 0.0 {
                    out.warnings.push("width is 0; nothing to bevel".into());
                    return Ok(out);
                }
                let o = BevelOptions {
                    width_mode: *width_mode,
                    clamp_overlap: *clamp,
                    harden_normals: *harden_normals,
                };
                let r = ops::bevel_edges(mesh, &edges, *width, *segments, *profile, &o)
                    .map_err(|e| e.to_string())?;
                if !harden_normals {
                    strip_normals(mesh);
                }
                out.renumbered = r.remap.is_some();
                if r.skipped_edges > 0 {
                    out.warnings.push(format!(
                        "{} boundary edges cannot be bevelled",
                        r.skipped_edges
                    ));
                }
                out.warnings.extend(crate::ops::bevel::clamp_warning(&r));
            }
            ModifierKind::Merge { distance } => {
                let r = ops::merge_by_distance(mesh, *distance);
                out.renumbered = r.merged_vertices > 0;
                if r.merged_vertices > 0 {
                    // Welded vertices no longer match the per-corner
                    // tangent frames baked for the old topology.
                    mesh.remove_attr(AttrDomain::Corner, crate::attr::TANGENT);
                    mesh.remove_attr(AttrDomain::Vertex, crate::attr::TANGENT);
                }
            }
            ModifierKind::Transform {
                translate,
                rotate_deg,
                scale,
            } => {
                let r = euler_xyz_deg(*rotate_deg);
                for p in mesh.positions_mut() {
                    let s = [p[0] * scale[0], p[1] * scale[1], p[2] * scale[2]];
                    *p = add(mat3_apply(&r, s), *translate);
                }
                // Normals: inverse-transpose of R*S is R*S^-1.
                let inv = [1.0 / scale[0], 1.0 / scale[1], 1.0 / scale[2]];
                let mirrored = scale[0] * scale[1] * scale[2] < 0.0;
                for d in [AttrDomain::Vertex, AttrDomain::Corner] {
                    if let Some(AttrData::Vec3(ns)) = mesh.attr_mut(d, NORMAL) {
                        for n in ns.iter_mut() {
                            let v = mat3_apply(&r, [n[0] * inv[0], n[1] * inv[1], n[2] * inv[2]]);
                            *n = crate::math::normalize(v);
                        }
                    }
                }
                // Tangents (along +u) move with the surface: R*S, and a
                // mirror flips the bitangent sign w.
                for d in [AttrDomain::Vertex, AttrDomain::Corner] {
                    if let Some(AttrData::Vec4(ts)) = mesh.attr_mut(d, crate::attr::TANGENT) {
                        for t in ts.iter_mut() {
                            let v = mat3_apply(&r, [t[0] * scale[0], t[1] * scale[1], t[2] * scale[2]]);
                            let v = crate::math::normalize(v);
                            let w = if mirrored { -t[3] } else { t[3] };
                            *t = [v[0], v[1], v[2], w];
                        }
                    }
                }
                if mirrored {
                    // A negative determinant turns faces inside out.
                    flip_all(mesh)?;
                }
                if !inv.iter().all(|c| c.is_finite()) {
                    strip_normals(mesh);
                }
            }
            ModifierKind::Array { .. } => {
                let o = self.array_options().map_err(|e| e.reason)?;
                let r = array(mesh, &o).map_err(|e| e.to_string())?;
                out.renumbered = r.remap.is_some() || r.merged > 0;
                if o.total_copies() == 1 {
                    out.warnings.push("count is 1; nothing to copy".into());
                }
            }
            ModifierKind::Solidify {
                thickness,
                offset,
                even_thickness,
                fill_rim,
            } => {
                let o = SolidifyOptions {
                    thickness: *thickness,
                    offset: *offset,
                    even_thickness: *even_thickness,
                    fill_rim: *fill_rim,
                };
                if *thickness == 0.0 {
                    out.warnings.push("thickness is 0; nothing to do".into());
                }
                let r = solidify(mesh, &o).map_err(|e| e.to_string())?;
                strip_normals(mesh);
                out.renumbered = r.remap.is_some();
            }
            ModifierKind::Boolean { with, .. } => {
                return Err(format!(
                    "with: a boolean modifier reads its operand '{with}' from its stack; evaluate it in a ModifierStack after set_operand"
                ))
            }
            ModifierKind::Weld { distance, mode } => {
                match weld_from(mesh, *distance, *mode).map_err(non_finite_input)? {
                    (Some(m), _) => {
                        *mesh = m;
                        out.renumbered = true;
                        // As for merge: the tangent frames were baked for
                        // the old topology.
                        mesh.remove_attr(AttrDomain::Corner, crate::attr::TANGENT);
                        mesh.remove_attr(AttrDomain::Vertex, crate::attr::TANGENT);
                    }
                    (None, _) => out.warnings.push(weld_none_warning(*distance, *mode)),
                }
            }
            ModifierKind::Smooth { .. } | ModifierKind::Cast { .. } => {
                let (t, pos) = split(mesh);
                let (o, strip) = self.move_body(t, pos)?;
                if strip {
                    strip_normals(mesh);
                }
                return Ok(o);
            }
            ModifierKind::Shrinkwrap { target, .. } => {
                return Err(format!(
                    "target: a shrinkwrap modifier reads its target '{target}' from its stack; evaluate it in a ModifierStack after set_operand"
                ))
            }
            ModifierKind::CurveDeform(p) => {
                return Err(format!(
                    "curve: a curve_deform modifier reads its curve '{}' from its stack; evaluate it in a ModifierStack after set_operand (or call modifiers::curve_deform)",
                    p.curve
                ))
            }
            ModifierKind::Wireframe { .. } => {
                let o = self.wireframe_options().map_err(|e| e.reason)?;
                if mesh.num_faces() == 0 {
                    out.warnings
                        .push("the mesh has no faces; nothing to turn into struts".into());
                    return Ok(out);
                }
                super::wireframe(mesh, &o).map_err(|e| e.to_string())?;
                strip_normals(mesh);
                out.renumbered = true;
            }
            ModifierKind::SimpleDeform(p) => {
                out.warnings = super::simple_deform(mesh, p)?.warnings;
            }
            ModifierKind::Lattice(p) => {
                out.warnings = super::lattice_deform(mesh, p)?.warnings;
            }
            ModifierKind::Wave(p) => {
                out.warnings = super::wave(mesh, p)?.warnings;
            }
            ModifierKind::Remesh(p) => {
                let (m, o) = super::remesh::remesh_stage(p, mesh, None)?;
                if let Some(m) = m {
                    *mesh = m;
                }
                return Ok(o);
            }
            ModifierKind::Decimate(p) => return super::remesh::decimate_stage(p, mesh),
            ModifierKind::Skin(p) => return super::remesh::skin_stage(p, mesh),
            ModifierKind::Custom(c) => return c.apply(mesh),
        }
        Ok(out)
    }
}

impl ModifierKind {
    /// True if this stage only moves vertices and runs on positions alone
    /// ([`StageMesh`]): simple_deform, lattice, wave, curve_deform, smooth, cast and a
    /// shrinkwrap with valid options. A wave along normals and a shrinkwrap
    /// projecting along them read the input's vertex normals, computed from
    /// its topology and positions (`ops::vertex_normals_at`, the same bits
    /// as the input mesh's `vertex_normals`).
    fn moves_positions_only(&self) -> bool {
        match self {
            ModifierKind::SimpleDeform(_)
            | ModifierKind::Lattice(_)
            | ModifierKind::Wave(_)
            | ModifierKind::CurveDeform(_)
            | ModifierKind::Smooth { .. }
            | ModifierKind::Cast { .. } => true,
            ModifierKind::Shrinkwrap { .. } => wrap_on_positions(self),
            _ => false,
        }
    }

    /// The body of a move-only kind other than shrinkwrap
    /// ([`moves_positions_only`](Self::moves_positions_only)), after
    /// [`validate`](Self::validate): positions `pos` over topology `t`
    /// move; returns the report and whether stored normals and tangents go
    /// (the caller strips them). [`Modifier::apply`] runs smooth and cast
    /// through this too.
    fn move_body(&self, t: Topo<'_>, pos: &mut Vec<Point3>) -> Result<(ModifierOutput, bool), String> {
        let mut out = ModifierOutput::default();
        let strip = match self {
            ModifierKind::SimpleDeform(p) => {
                let r = super::deform::simple_deform_pos(t, pos, p)?;
                out.warnings = r.warnings;
                r.moved
            }
            ModifierKind::Lattice(p) => {
                let r = super::lattice::lattice_pos(t, pos, p, 32)?;
                out.warnings = r.warnings;
                r.moved
            }
            ModifierKind::Wave(p) if !p.along_normals => {
                let r = super::deform::wave_pos(t, pos, p, None)?;
                out.warnings = r.warnings;
                r.moved
            }
            ModifierKind::Smooth {
                factor,
                repeat,
                axes,
            } => {
                let axes = axes_mask(axes.as_deref()).map_err(|e| e.reason)?;
                let movable = super::smooth::smooth_pos(t, pos, *factor, *repeat, axes);
                if movable == 0 || *repeat == 0 || *factor == 0.0 {
                    out.warnings.push(
                        if *repeat == 0 || *factor == 0.0 {
                            "repeat or factor is 0; nothing to smooth"
                        } else {
                            "no vertex has an edge; nothing to smooth"
                        }
                        .into(),
                    );
                    false
                } else {
                    true
                }
            }
            ModifierKind::Cast { .. } => {
                let o = self.cast_options().map_err(|e| e.reason)?;
                let r = super::cast::cast_points(pos, |v| t.v_he[v] != DEAD, &o);
                if o.factor == 0.0 {
                    out.warnings.push("factor is 0; nothing to cast".into());
                    false
                } else if r.moved == 0 {
                    out.warnings.push(
                        "no vertex is inside the radius and off the centre; nothing to cast"
                            .into(),
                    );
                    false
                } else {
                    true
                }
            }
            _ => return Err(format!("{}: not a move-only modifier", self.type_name())),
        };
        Ok((out, strip))
    }
}

/// Estimated faces of a boolean of `mesh` with `operand`
/// ([`crate::ops::predict_faces`]; without the `boolean` feature the input's
/// count).
pub fn predict_boolean_faces(mesh: &Mesh, operand: &Mesh) -> usize {
    #[cfg(feature = "boolean")]
    {
        ops::predict_faces(mesh, operand)
    }
    #[cfg(not(feature = "boolean"))]
    {
        let _ = operand;
        mesh.num_faces()
    }
}

/// A stage limit's multiple that bounds a boolean stage's work. The
/// boolean's own bound counts the triangles of both whole operands plus
/// 12 per intersection point, several times a typical result (a host of
/// quads counts twice), so it only caps work; the limit itself is checked
/// on the stage's real output. The cap also bounds the boolean's
/// intersection pass, which stops as soon as its points push the bound over
/// the cap.
pub(crate) const BOOLEAN_WORK_FACTOR: usize = 16;

/// The least work cap: a small boolean (a 256-segment bore through a cube
/// has a bound of about 13k triangles, 17 times its result) is cheap
/// whatever the limit.
pub(crate) const BOOLEAN_WORK_FLOOR: usize = 1 << 16;

/// How a stage error the face limit caused starts (see
/// [`is_limit_refusal`]).
const LIMIT_PREFIX: &str = "the stage would make about";
const WORK_PREFIX: &str = "the boolean's work bound";

/// True if a stage error is a refusal by the stack's face limit
/// ([`ModifierStack::set_face_limit`]).
pub fn is_limit_refusal(error: &str) -> bool {
    error.starts_with(LIMIT_PREFIX) || error.starts_with(WORK_PREFIX)
}

fn boolean_work_cap(limit: usize) -> usize {
    limit
        .saturating_mul(BOOLEAN_WORK_FACTOR)
        .max(BOOLEAN_WORK_FLOOR)
}

/// Runs a boolean stage: `mesh <mode> operand`.
fn apply_boolean(
    mesh: &mut Mesh,
    with: &str,
    mode: BooleanModifierMode,
    operand: &Operand,
    limit: Option<usize>,
) -> Result<ModifierOutput, String> {
    let b = match operand {
        Operand::Mesh(b) => b,
        Operand::Curve(_) => return Err(format!("with: '{with}' is a curve, not a mesh")),
        Operand::Unavailable(why) => return Err(format!("with: {why}")),
    };
    let mut out = ModifierOutput::default();
    if b.num_faces() == 0 {
        out.warnings.push(format!(
            "operand '{with}' has no faces; {}",
            match mode {
                BooleanModifierMode::Intersection => "the intersection is empty",
                _ => "nothing changed",
            }
        ));
        if mode == BooleanModifierMode::Intersection {
            *mesh = Mesh::new();
            out.renumbered = true;
        }
        return Ok(out);
    }
    if mesh.num_faces() == 0 {
        out.warnings.push(format!(
            "the stage's input has no faces; {}",
            match mode {
                BooleanModifierMode::Union => "the result is the operand",
                _ => "the result is empty",
            }
        ));
        if mode == BooleanModifierMode::Union {
            *mesh = (**b).clone();
            strip_normals(mesh);
            out.renumbered = true;
        }
        return Ok(out);
    }
    apply_boolean_meshes(mesh, with, mode, b, limit, &mut out)?;
    Ok(out)
}

#[cfg(feature = "boolean")]
fn apply_boolean_meshes(
    mesh: &mut Mesh,
    with: &str,
    mode: BooleanModifierMode,
    b: &Mesh,
    limit: Option<usize>,
    out: &mut ModifierOutput,
) -> Result<(), String> {
    use crate::ops::{BooleanError, BooleanOp, BooleanOperand};
    let op = match mode {
        BooleanModifierMode::Union => BooleanOp::Union,
        BooleanModifierMode::Difference => BooleanOp::Difference,
        BooleanModifierMode::Intersection => BooleanOp::Intersection,
    };
    // Unmaterialled cutter faces take the input's main material (as the
    // `boolean` command does), on a copy only when there is one to give.
    let has_material = mesh.attr(AttrDomain::Face, crate::attr::MATERIAL).is_some();
    let copy;
    let other = if has_material {
        let mut c = b.clone();
        crate::ops::boolean::cutter_takes_target_material(mesh, &mut c);
        copy = c;
        &copy
    } else {
        b
    };
    let opts = ops::BooleanOptions {
        max_faces: limit,
        ..Default::default()
    };
    let r = ops::boolean_with_report(mesh, other, op, &opts).map_err(
        |e| match e {
            BooleanError::BudgetExceeded {
                estimated_faces,
                limit,
            } => format!(
                "{WORK_PREFIX} ({estimated_faces} triangles) is over its cap {limit} ({BOOLEAN_WORK_FACTOR} x max_faces, at least {BOOLEAN_WORK_FLOOR}); it passed its input through (lower the operand's detail, or raise max_faces with set_limits)"
            ),
            BooleanError::NotClosed {
                operand: BooleanOperand::A,
                boundary_edges,
            } => format!(
                "the stage's input is open ({boundary_edges} boundary edges); booleans need closed meshes: close the cage or put a modifier that closes it (solidify) before this one"
            ),
            BooleanError::NotClosed {
                operand: BooleanOperand::B,
                boundary_edges,
            } => format!(
                "with: operand '{with}' is open ({boundary_edges} boundary edges); booleans need closed (watertight) meshes"
            ),
            BooleanError::NonFinite {
                operand: BooleanOperand::B,
            } => format!("with: operand '{with}' has a non-finite vertex position"),
            e => e.to_string(),
        },
    )?;
    *mesh = r.mesh;
    strip_normals(mesh);
    out.renumbered = true;
    out.warnings.extend(r.warnings);
    Ok(())
}

#[cfg(not(feature = "boolean"))]
fn apply_boolean_meshes(
    _mesh: &mut Mesh,
    _with: &str,
    _mode: BooleanModifierMode,
    _b: &Mesh,
    _limit: Option<usize>,
    _out: &mut ModifierOutput,
) -> Result<(), String> {
    Err("boolean modifiers need meshforge's `boolean` feature".into())
}

/// The refusal of a stage over the face limit.
pub(super) fn over_limit(faces: usize, limit: usize) -> String {
    format!(
        "{LIMIT_PREFIX} {faces} faces, over max_faces {limit}; it passed its input through (lower this modifier's count/levels/segments or its operand's detail, or raise max_faces with set_limits)"
    )
}

fn weld_none_warning(distance: f32, mode: WeldMode) -> String {
    match mode {
        WeldMode::All => format!("no two vertices are closer than {distance}; nothing welded"),
        WeldMode::Connected => {
            format!("no edge is {distance} long or shorter; nothing welded")
        }
    }
}

fn non_finite_input(v: usize) -> String {
    format!("vertex {v} of the input has a non-finite position; nothing welded")
}

/// Runs a curve deform on positions `pos` over topology `t`; the bool:
/// stored normals go.
fn curve_deform_stage(
    p: &super::CurveDeformParams,
    t: Topo<'_>,
    pos: &mut [Point3],
    operand: &Operand,
) -> Result<(ModifierOutput, bool), String> {
    let c = match operand {
        Operand::Curve(c) => c,
        Operand::Mesh(_) => return Err(format!("curve: '{}' is a mesh, not a curve", p.curve)),
        Operand::Unavailable(why) => return Err(format!("curve: {why}")),
    };
    let r = super::curve_deform::curve_deform_pos(t, pos, c, p)?;
    let out = ModifierOutput {
        warnings: r.warnings,
        ..ModifierOutput::default()
    };
    Ok((out, r.moved))
}

/// Runs a shrinkwrap stage onto `operand`, its target.
fn apply_shrinkwrap(
    mesh: &mut Mesh,
    kind: &ModifierKind,
    operand: &Operand,
) -> Result<ModifierOutput, String> {
    shrinkwrap_stage(kind, operand, |t, o, name, out| wrap_meshes(mesh, t, o, name, out))
}

/// A shrinkwrap stage's checks around `wrap(target, options, name, out)`,
/// which moves the vertices.
fn shrinkwrap_stage(
    kind: &ModifierKind,
    operand: &Operand,
    wrap: impl FnOnce(&Mesh, &WrapOptions, &str, &mut ModifierOutput) -> Result<(), String>,
) -> Result<ModifierOutput, String> {
    let o = kind
        .wrap_options()
        .map_err(|e| format!("{}: {}", e.field, e.reason))?;
    let t = match operand {
        Operand::Mesh(t) => t,
        Operand::Curve(_) => return Err("target: a curve has no surface".into()),
        Operand::Unavailable(why) => return Err(format!("target: {why}")),
    };
    let name = kind.operand_name().unwrap_or("");
    let mut out = ModifierOutput::default();
    let empty = if o.method == WrapMethod::NearestVertex {
        t.num_vertices() == 0
    } else {
        t.num_faces() == 0
    };
    if empty {
        out.warnings.push(format!(
            "target '{name}' has no {}; nothing moved",
            if o.method == WrapMethod::NearestVertex {
                "vertices"
            } else {
                "faces"
            }
        ));
        return Ok(out);
    }
    wrap(t, &o, name, &mut out)?;
    Ok(out)
}

/// The shrinkwrap stage on positions `pos` over topology `t` (see
/// [`ModifierKind::moves_positions_only`]); the bool: stored normals go.
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
fn shrinkwrap_on_positions(
    kind: &ModifierKind,
    t: Topo<'_>,
    pos: &mut [Point3],
    operand: &Operand,
    normals: impl FnOnce(&[Point3]) -> Vec<Vec3> + Send,
) -> Result<(ModifierOutput, bool), String> {
    let mut strip = false;
    let out = shrinkwrap_stage(kind, operand, |target, o, name, out| {
        let r = super::shrinkwrap::shrinkwrap_pos(t, pos, target, o, normals);
        strip = wrap_report(&r, t.live, name, out);
        Ok(())
    })?;
    Ok((out, strip))
}

#[cfg(not(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
)))]
fn shrinkwrap_on_positions(
    _kind: &ModifierKind,
    _t: Topo<'_>,
    _pos: &mut [Point3],
    _operand: &Operand,
    _normals: impl FnOnce(&[Point3]) -> Vec<Vec3> + Send,
) -> Result<(ModifierOutput, bool), String> {
    Err("shrinkwrap modifiers need one of meshforge's `cloth`, `command`, `weights`, `boolean` or `decimate` features (for the closest-point queries)".into())
}

/// True if a shrinkwrap stage can run on positions alone: the wrap is
/// built in and the options are valid.
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
fn wrap_on_positions(kind: &ModifierKind) -> bool {
    kind.wrap_options().is_ok()
}

#[cfg(not(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
)))]
fn wrap_on_positions(_kind: &ModifierKind) -> bool {
    false
}

#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
fn wrap_meshes(
    mesh: &mut Mesh,
    t: &Mesh,
    o: &WrapOptions,
    name: &str,
    out: &mut ModifierOutput,
) -> Result<(), String> {
    let r = super::shrinkwrap_to(mesh, t, o);
    if wrap_report(&r, mesh.num_vertices(), name, out) {
        strip_normals(mesh);
    }
    Ok(())
}

/// A wrap's warnings (`live`: the input's live vertices); true if any
/// vertex moved (stored normals go).
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
fn wrap_report(r: &super::WrapReport, live: usize, name: &str, out: &mut ModifierOutput) -> bool {
    if r.missed > 0 && r.missed == live {
        out.warnings.push(format!(
            "no vertex's ray hits target '{name}', so nothing moved (check axis, positive/negative, cull and limit)"
        ));
    } else if r.missed > 0 {
        out.warnings.push(format!(
            "{} of {live} vertices' rays miss target '{name}' and stayed where they were",
            r.missed
        ));
    }
    r.moved > 0
}

#[cfg(not(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
)))]
fn wrap_meshes(
    _mesh: &mut Mesh,
    _t: &Mesh,
    _o: &WrapOptions,
    _name: &str,
    _out: &mut ModifierOutput,
) -> Result<(), String> {
    Err("shrinkwrap modifiers need one of meshforge's `cloth`, `command`, `weights`, `boolean` or `decimate` features (for the closest-point queries)".into())
}

/// One entry of a stack.
#[derive(Clone, Debug, PartialEq)]
pub struct ModifierEntry {
    /// The operation.
    pub kind: ModifierKind,
    /// Disabled entries pass their input through.
    pub enabled: bool,
}

impl ModifierEntry {
    /// An enabled entry.
    pub fn new(kind: ModifierKind) -> Self {
        ModifierEntry {
            kind,
            enabled: true,
        }
    }
}

#[cfg(feature = "command")]
impl serde::Serialize for ModifierEntry {
    /// The kind's object with an extra `"enabled"` key.
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error;
        let mut v = serde_json::to_value(&self.kind).map_err(S::Error::custom)?;
        if let Some(o) = v.as_object_mut() {
            o.insert("enabled".into(), serde_json::Value::Bool(self.enabled));
        }
        v.serialize(s)
    }
}

#[cfg(feature = "command")]
impl<'de> serde::Deserialize<'de> for ModifierEntry {
    /// A kind object, optionally with `"enabled"` (default true).
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut v = serde_json::Value::deserialize(d)?;
        let enabled = match v.as_object_mut().and_then(|o| o.remove("enabled")) {
            None => true,
            Some(serde_json::Value::Bool(b)) => b,
            Some(_) => return Err(D::Error::custom("enabled must be true or false")),
        };
        let kind = crate::wire::from_json::<ModifierKind>(&v).map_err(D::Error::custom)?;
        Ok(ModifierEntry { kind, enabled })
    }
}

/// Per-stage report of an evaluation.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "command", derive(serde::Serialize))]
pub struct StageInfo {
    /// Modifier type name.
    #[cfg_attr(feature = "command", serde(rename = "type"))]
    pub type_name: String,
    /// Whether the stage ran (false = disabled, passed through).
    pub enabled: bool,
    /// Faces after this stage.
    pub faces: usize,
    /// Vertices after this stage.
    pub vertices: usize,
    /// True if the result came from the cache.
    #[cfg_attr(feature = "command", serde(skip))]
    pub cached: bool,
    /// The modifier's error (the stage passed its input through).
    #[cfg_attr(feature = "command", serde(skip_serializing_if = "Option::is_none"))]
    pub error: Option<String>,
    /// Non-fatal notes.
    #[cfg_attr(feature = "command", serde(skip_serializing_if = "Vec::is_empty"))]
    pub warnings: Vec<String>,
}

/// Result of [`ModifierStack::evaluate`].
#[derive(Clone, Debug)]
pub struct Evaluation {
    /// The evaluated mesh (shared with the cache).
    pub mesh: Arc<Mesh>,
    /// One report per entry, in stack order.
    pub stages: Vec<StageInfo>,
}

/// Result of [`ModifierStack::evaluate_view`]: the stage reports and the
/// evaluated result, read without building it as a mesh of its own.
///
/// # How long it lives
/// The view borrows the stack and the base mesh it was evaluated from
/// (lifetime `'a`), so neither can be edited while it lives: the borrow
/// checker refuses `entries_mut`, `push`, `apply_all` or any `&mut` use of
/// the base until the view is dropped. It holds its own share of the
/// result's buffers, so clearing or refilling the stack's cache does not
/// change it. References it hands out (`topology()`, `positions()`,
/// [`mesh_view`](Self::mesh_view)) borrow the view: drop them with it, and
/// call [`to_mesh`](Self::to_mesh) / [`into_mesh`](Self::into_mesh) for a
/// mesh that outlives it.
#[derive(Clone, Debug)]
pub struct EvaluationView<'a> {
    base: &'a Mesh,
    result: StageMesh,
    /// One report per entry, in stack order (as [`Evaluation::stages`]).
    pub stages: Vec<StageInfo>,
    _stack: core::marker::PhantomData<&'a ModifierStack>,
}

impl<'a> EvaluationView<'a> {
    /// The result's topology, positions and counts, read in place.
    ///
    /// When [`shading_dropped`](Self::shading_dropped) is true, the topology
    /// still carries the base's `NORMAL`/`TANGENT` layers, so
    /// [`MeshView::to_mesh`](crate::mesh::MeshView::to_mesh) keeps them;
    /// use [`EvaluationView::to_mesh`] for the mesh `evaluate` returns.
    pub fn mesh_view(&self) -> crate::mesh::MeshView<'_> {
        crate::mesh::MeshView::new(self.topology(), self.positions())
            .expect("a stage's positions have one entry per vertex slot")
    }

    /// The mesh whose topology, layers and skin weights the result has
    /// (the last stage that changed topology, or the base). Its positions
    /// are the result's only when [`as_mesh`](Self::as_mesh) is `Some`; and
    /// when [`shading_dropped`](Self::shading_dropped), its stored normals
    /// and tangents are not the result's.
    pub fn topology(&self) -> &Mesh {
        self.result.topo(self.base)
    }

    /// The result's positions, by vertex slot.
    pub fn positions(&self) -> &[Point3] {
        self.result.positions(self.base)
    }

    /// True if the result has no stored normals and tangents where
    /// [`topology`](Self::topology) has them: a stage moved the vertices
    /// and dropped the first `NORMAL` and `TANGENT` layer of the vertex and
    /// corner domains (as the modifiers do on a mesh).
    pub fn shading_dropped(&self) -> bool {
        self.result.strip
    }

    /// The result itself when it is a whole mesh already (no stage moved
    /// vertices after the last one that changed topology).
    pub fn as_mesh(&self) -> Option<&Mesh> {
        self.result.is_whole().then(|| self.topology())
    }

    /// Live vertices of the result.
    pub fn num_vertices(&self) -> usize {
        self.topology().num_vertices()
    }

    /// Live faces of the result.
    pub fn num_faces(&self) -> usize {
        self.topology().num_faces()
    }

    /// The result's bounding box ([`Mesh::bounding_box`]).
    pub fn bounding_box(&self) -> Option<crate::math::Aabb> {
        self.mesh_view().bounding_box()
    }

    /// The result as a mesh of its own: the same mesh
    /// [`ModifierStack::evaluate`] returns (equal, with the same content
    /// hash). Does not touch the stack's cache.
    pub fn to_mesh(&self) -> Mesh {
        self.result.to_mesh(self.base)
    }

    /// [`to_mesh`](Self::to_mesh), taking the view's buffers when no one
    /// else holds them.
    pub fn into_mesh(self) -> Mesh {
        let m = self.result.into_arc(self.base);
        Arc::try_unwrap(m).unwrap_or_else(|m| (*m).clone())
    }
}

#[derive(Clone, Debug)]
struct Cached {
    key: u64,
    mesh: StageMesh,
    out: Result<ModifierOutput, String>,
    /// How many faces it was taken for beforehand ([`foreseen`]), once asked.
    foreseen: Option<u64>,
}

/// What a stage can make at most of its real input (`None` for a custom one
/// that cannot tell): what [`Modifier::predict_faces`] says of the input with
/// the positions it has now (`topo` alone still has those from before the
/// last stages that only moved vertices), and a bevel closer than that.
#[cfg(feature = "command")]
fn foreseen(kind: &ModifierKind, input: &StageMesh, base: &Mesh) -> Option<u64> {
    let m = input.topo(base);
    let f = match kind {
        ModifierKind::Bevel {
            segments,
            angle_deg,
            ..
        } => Some(match angle_deg {
            Some(a) => {
                let e = ops::edges_by_angle_at(m, input.positions(base), *a);
                ops::foresee_bevel_edge_faces(m, e.into_iter(), *segments)
            }
            None => ops::foresee_bevel_edge_faces(m, m.edges(), *segments),
        }),
        // These measure the surface, or may read anything.
        ModifierKind::Remesh(_) | ModifierKind::Custom(_) if !input.is_whole() => {
            kind.predict_faces(&input.to_mesh(base))
        }
        k => k.predict_faces(m),
    };
    f.map(|f| f as u64)
}

/// An ordered list of modifiers with a per-stage cache.
#[derive(Default)]
pub struct ModifierStack {
    entries: Vec<ModifierEntry>,
    cache: Mutex<Vec<Cached>>,
    /// Boolean operands by name (derived state, like the cache).
    operands: Mutex<Vec<Bound>>,
    /// Largest face count a stage may produce (0: no limit); see
    /// [`ModifierStack::set_face_limit`]. Derived state, set by the owner.
    face_limit: AtomicU64,
    /// The owner's stamp of the state the bindings were made from (0:
    /// none); see [`ModifierStack::bind_stamp`].
    bind_stamp: AtomicU64,
    /// The owner's stamp of a state and the faces it evaluates to; see
    /// [`ModifierStack::faces_at`].
    #[cfg(feature = "command")]
    faces: Mutex<(u64, u64)>,
    /// The same with the cap it was asked with, and the answer; see
    /// [`ModifierStack::faces_within`].
    #[cfg(feature = "command")]
    within: Mutex<Option<Within>>,
    /// How often the cache was given something new; see
    /// [`ModifierStack::times_built`].
    #[cfg(feature = "command")]
    times_built: AtomicU64,
}

/// Stamp, cap and result of [`ModifierStack::faces_within`].
#[cfg(feature = "command")]
type Within = (u64, u64, Result<u64, u64>);

/// An operand binding: the name, what it stands for, and its key (the
/// mesh's content hash, or a hash of the reason it is unavailable).
#[derive(Clone, Debug)]
struct Bound {
    name: String,
    operand: Operand,
    key: u64,
    /// The owner's stamp of the state the operand was read from (0: none);
    /// see [`ModifierStack::set_operand_from`].
    source: u64,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}

impl Clone for ModifierStack {
    fn clone(&self) -> Self {
        ModifierStack {
            entries: self.entries.clone(),
            cache: Mutex::new(self.cache.lock().map(|c| c.clone()).unwrap_or_default()),
            operands: Mutex::new(lock(&self.operands).clone()),
            face_limit: AtomicU64::new(self.face_limit.load(Ordering::Relaxed)),
            bind_stamp: AtomicU64::new(self.bind_stamp.load(Ordering::Relaxed)),
            #[cfg(feature = "command")]
            faces: Mutex::new(*lock(&self.faces)),
            #[cfg(feature = "command")]
            within: Mutex::new(*lock(&self.within)),
            #[cfg(feature = "command")]
            times_built: AtomicU64::new(self.times_built()),
        }
    }
}

impl PartialEq for ModifierStack {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl std::fmt::Debug for ModifierStack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModifierStack")
            .field("entries", &self.entries)
            .finish()
    }
}

/// Content hash of a mesh: topology, positions, layers and skin weights.
///
/// The bulk arrays go through [`hash_items`] (four interleaved lanes per
/// fixed-size piece, pieces hashed in parallel with `rayon` and combined in
/// order), so the value is the same with and without `rayon` and on wasm.
/// Only equality matters (it keys the stage cache and operand changes);
/// the value itself is never stored or shown.
pub fn mesh_content_hash(m: &Mesh) -> u64 {
    let mut h = FxHasher::default();
    hash_items(&mut h, &m.v_he, |&x| [x as u64]);
    hash_items(&mut h, &m.pos, |p| {
        [
            p[0].to_bits() as u64 | (p[1].to_bits() as u64) << 32,
            p[2].to_bits() as u64,
        ]
    });
    hash_items(&mut h, &m.he, |e| {
        [e.from as u64 | (e.next as u64) << 32, e.face as u64]
    });
    hash_items(&mut h, &m.f_he, |&x| [x as u64]);
    for layers in [&m.vattrs, &m.cattrs, &m.fattrs] {
        for (name, d) in &layers.layers {
            h.write(name.as_bytes());
            h.write_u8(0xff);
            let b = |x: &f32| x.to_bits() as u64;
            match d {
                AttrData::F32(v) => hash_items(&mut h, v, |x| [b(x)]),
                AttrData::I32(v) => hash_items(&mut h, v, |&x| [x as u32 as u64]),
                AttrData::Vec2(v) => hash_items(&mut h, v, |x| [b(&x[0]) | b(&x[1]) << 32]),
                AttrData::Vec3(v) => hash_items(&mut h, v, |x| [b(&x[0]) | b(&x[1]) << 32, b(&x[2])]),
                AttrData::Vec4(v) => hash_items(&mut h, v, |x| {
                    [b(&x[0]) | b(&x[1]) << 32, b(&x[2]) | b(&x[3]) << 32]
                }),
            }
        }
        h.write_u8(0xfe);
    }
    if let Some(w) = m.skin_weights() {
        for v in 0..w.len() {
            for i in w.get(v) {
                h.write_u16(i.bone);
                h.write_u32(i.weight.to_bits());
            }
            h.write_u8(0xfd);
        }
    }
    // Sharp edges and seams: the stages carry them, so a change to either
    // is a new input (else mark_sharp would read a stale evaluation).
    for flags in [&m.sharp, &m.seams] {
        h.write_u8(0xfc);
        for (e, _) in flags.iter().enumerate().filter(|x| *x.1) {
            h.write_usize(e);
        }
    }
    h.finish()
}

/// Items per piece of [`hash_items`] (fixed, so the value does not depend
/// on the thread count).
const HASH_PIECE: usize = 1 << 14;

/// Feeds `items` into `h`: their count, then one hash per piece of
/// [`HASH_PIECE`] items. Within a piece, four FxHash lanes take every
/// fourth item's words, so the multiplies overlap instead of forming one
/// serial chain.
fn hash_items<T: Sync, const M: usize>(
    h: &mut FxHasher,
    items: &[T],
    words: impl Fn(&T) -> [u64; M] + Sync,
) {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let piece = |c: &[T]| -> u64 {
        let mut l: [u64; 4] = [1, 2, 3, 4];
        let mut quads = c.chunks_exact(4);
        for q in &mut quads {
            for w in 0..M {
                for k in 0..4 {
                    l[k] = (l[k].rotate_left(5) ^ words(&q[k])[w]).wrapping_mul(K);
                }
            }
        }
        for t in quads.remainder() {
            for x in words(t) {
                l[0] = (l[0].rotate_left(5) ^ x).wrapping_mul(K);
            }
        }
        let mut f = FxHasher::default();
        l.iter().for_each(|&x| f.write_u64(x));
        f.finish()
    };
    h.write_usize(items.len());
    #[cfg(feature = "rayon")]
    let pieces: Vec<u64> = {
        use rayon::prelude::*;
        if items.len() > HASH_PIECE {
            items.par_chunks(HASH_PIECE).map(piece).collect()
        } else {
            items.chunks(HASH_PIECE).map(piece).collect()
        }
    };
    #[cfg(not(feature = "rayon"))]
    let pieces: Vec<u64> = items.chunks(HASH_PIECE).map(piece).collect();
    for p in pieces {
        h.write_u64(p);
    }
}

fn operand_key(o: &Operand) -> u64 {
    match o {
        Operand::Mesh(m) => mesh_content_hash(m),
        Operand::Curve(c) => {
            let mut h = FxHasher::default();
            h.write_u8(0xfa);
            c.hash_into(&mut h);
            h.finish()
        }
        Operand::Unavailable(why) => {
            let mut h = FxHasher::default();
            h.write_u8(0xfb);
            h.write(why.as_bytes());
            h.finish()
        }
    }
}

fn chain(prev: u64, key: u64) -> u64 {
    let mut h = FxHasher::default();
    h.write_u64(prev);
    h.write_u64(key);
    h.finish()
}

impl ModifierStack {
    /// An empty stack.
    pub fn new() -> Self {
        ModifierStack::default()
    }

    /// A stack with these entries.
    pub fn from_entries(entries: Vec<ModifierEntry>) -> Self {
        ModifierStack {
            entries,
            ..ModifierStack::default()
        }
    }

    /// The operand names of the boolean and shrinkwrap entries (enabled or
    /// not), each once, in stack order.
    pub fn operand_names(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for e in &self.entries {
            if let Some(with) = e.kind.operand_name() {
                if !out.contains(&with) {
                    out.push(with);
                }
            }
        }
        out
    }

    /// Whether a stage's face count follows something else than the base's
    /// faces (remesh: the surface before it; decimate: its triangles; skin:
    /// the skeleton). No estimate made from the base holds for such a stack:
    /// its owner sets a [`set_face_limit`](Self::set_face_limit) and counts
    /// its real faces.
    #[cfg(feature = "command")]
    pub(crate) fn needs_face_limit(&self) -> bool {
        self.entries().iter().any(|e| {
            matches!(
                e.kind,
                ModifierKind::Remesh(_) | ModifierKind::Decimate(_) | ModifierKind::Skin(_)
            )
        })
    }

    /// True if any entry reads an operand (a boolean, a shrinkwrap or a
    /// curve deform).
    pub fn has_operands(&self) -> bool {
        self.entries.iter().any(|e| e.kind.operand_name().is_some())
    }

    /// Sets what operand `name` stands for. Takes `&self`: bindings are
    /// derived state, like the stage cache, and the next
    /// [`evaluate`](Self::evaluate) picks them up (a changed operand
    /// recomputes its boolean stage and every stage after it). Returns true
    /// if the binding changed (a new mesh content or a new reason). A name
    /// never set is unavailable ("no operand 'name' is set").
    pub fn set_operand(&self, name: &str, operand: Operand) -> bool {
        self.set_operand_from(name, operand, 0)
    }

    /// [`set_operand`](Self::set_operand), recording `source`, the
    /// owner's stamp of the state `operand` was read from (any value that
    /// changes whenever that state may have; 0 = none). An owner that finds
    /// the same stamp in [`operand_source`](Self::operand_source) can skip
    /// reading and hashing the operand again.
    pub fn set_operand_from(&self, name: &str, operand: Operand, source: u64) -> bool {
        let mut b = lock(&self.operands);
        let old = b.iter().position(|x| x.name == name);
        if let (Some(i), Operand::Mesh(m)) = (old, &operand) {
            if let Operand::Mesh(prev) = &b[i].operand {
                if Arc::ptr_eq(prev, m) {
                    b[i].source = source;
                    return false;
                }
            }
        }
        let key = operand_key(&operand);
        let new = Bound {
            name: name.to_string(),
            operand,
            key,
            source,
        };
        match old {
            Some(i) => {
                let changed = b[i].key != key;
                b[i] = new;
                changed
            }
            None => {
                b.push(new);
                true
            }
        }
    }

    /// The stamp given with operand `name`'s binding
    /// ([`set_operand_from`](Self::set_operand_from)); `None` if it is not
    /// set or was set without one.
    pub fn operand_source(&self, name: &str) -> Option<u64> {
        lock(&self.operands)
            .iter()
            .find(|x| x.name == name && x.source != 0)
            .map(|x| x.source)
    }

    /// The content key of operand `name`'s binding (see
    /// [`set_operand`](Self::set_operand)), `None` if it is not set. Lets
    /// an owner skip rebinding an unchanged mesh.
    pub fn operand_key(&self, name: &str) -> Option<u64> {
        lock(&self.operands)
            .iter()
            .find(|x| x.name == name)
            .map(|x| x.key)
    }

    /// What operand `name` is bound to now (`None`: never set).
    pub fn bound_operand(&self, name: &str) -> Option<Operand> {
        lock(&self.operands)
            .iter()
            .find(|x| x.name == name)
            .map(|x| x.operand.clone())
    }

    /// Drops every operand binding not named by an entry.
    pub fn retain_operands(&self) {
        let names: Vec<String> = self
            .operand_names()
            .into_iter()
            .map(str::to_string)
            .collect();
        lock(&self.operands).retain(|b| names.contains(&b.name));
    }

    /// How many names are bound, with an entry or without.
    #[cfg(all(test, feature = "command"))]
    pub(crate) fn num_bound(&self) -> usize {
        lock(&self.operands).len()
    }

    /// The binding of `name` and its key.
    fn operand(&self, name: &str) -> (Operand, u64) {
        lock(&self.operands)
            .iter()
            .find(|x| x.name == name)
            .map(|x| (x.operand.clone(), x.key))
            .unwrap_or_else(|| {
                let o = Operand::Unavailable(format!("no operand '{name}' is set"));
                let k = operand_key(&o);
                (o, k)
            })
    }

    /// A weld or remesh stage builds its result from its input without
    /// copying it first (the copy would be a third of a weld's memory
    /// peak): `None` for other kinds; `Ok((None, _))` when nothing changes
    /// (the input stands).
    #[allow(clippy::type_complexity)]
    fn weld_stage(
        &self,
        kind: &ModifierKind,
        input: &Mesh,
    ) -> Option<Result<(Option<Mesh>, ModifierOutput), String>> {
        if let ModifierKind::Remesh(p) = kind {
            return Some(super::remesh::remesh_stage(p, input, self.face_limit()));
        }
        let ModifierKind::Weld { distance, mode } = kind else {
            return None;
        };
        if let Err(e) = kind.validate() {
            return Some(Err(format!("{}: {}", e.field, e.reason)));
        }
        if let Some(limit) = self.face_limit() {
            // A weld never adds faces; as for every stage, an input over
            // the limit is refused.
            if input.num_faces() > limit {
                return Some(Err(over_limit(input.num_faces(), limit)));
            }
        }
        let (m, r) = match weld_from(input, *distance, *mode) {
            Ok(x) => x,
            Err(v) => return Some(Err(non_finite_input(v))),
        };
        let mut out = ModifierOutput::default();
        let m = m.map(|mut m| {
            m.remove_attr(AttrDomain::Corner, crate::attr::TANGENT);
            m.remove_attr(AttrDomain::Vertex, crate::attr::TANGENT);
            m
        });
        out.renumbered = r.merged_vertices > 0;
        if m.is_none() {
            out.warnings.push(weld_none_warning(*distance, *mode));
        }
        Some(Ok((m, out)))
    }

    /// A move-only stage ([`ModifierKind::moves_positions_only`]) on its
    /// input's positions alone, checked as [`apply_kind`](Self::apply_kind)
    /// checks it (these kinds keep the face count, so the predicted count
    /// is the input's): a new positions buffer over the input's mesh.
    /// `None` for other kinds.
    fn move_stage(
        &self,
        kind: &ModifierKind,
        input: &StageMesh,
        base: &Mesh,
    ) -> Option<Result<(StageMesh, ModifierOutput), String>> {
        if !kind.moves_positions_only() {
            return None;
        }
        let topo = input.topo(base);
        if let Some(limit) = self.face_limit() {
            let f = topo.num_faces();
            if f > limit {
                return Some(Err(over_limit(f, limit)));
            }
        }
        let t = Topo::of(topo);
        let mut pos = super::moved::copy(input.positions(base));
        // The input's vertex normals, for the kinds that read them: the
        // input's topology with the positions they are handed (the input's).
        let normals = |p: &[Point3]| crate::ops::vertex_normals_at(topo, p);
        let r = match kind {
            ModifierKind::Shrinkwrap { target, .. } => {
                shrinkwrap_on_positions(kind, t, &mut pos, &self.operand(target).0, normals)
            }
            ModifierKind::CurveDeform(p) => kind
                .validate()
                .map_err(|e| format!("{}: {}", e.field, e.reason))
                .and_then(|()| curve_deform_stage(p, t, &mut pos, &self.operand(&p.curve).0)),
            k => k
                .validate()
                .map_err(|e| format!("{}: {}", e.field, e.reason))
                .and_then(|()| match k {
                    ModifierKind::Wave(p) if p.along_normals => {
                        let r = super::deform::wave_pos_with(t, &mut pos, p, normals)?;
                        let out = ModifierOutput {
                            warnings: r.warnings,
                            ..ModifierOutput::default()
                        };
                        Ok((out, r.moved))
                    }
                    k => k.move_body(t, &mut pos),
                }),
        };
        Some(r.map(|(out, strip)| {
            let s = StageMesh {
                over: input.over.clone(),
                pos: Some(Arc::new(pos)),
                strip: input.strip || strip,
            };
            (s, out)
        }))
    }

    /// Applies `kind` to `m`, reading its operand when it has one.
    fn apply_kind(&self, kind: &ModifierKind, m: &mut Mesh) -> Result<ModifierOutput, String> {
        let limit = self.face_limit();
        if let ModifierKind::Remesh(p) = kind {
            // Its face estimate counts walls that vanish, so it checks the
            // limit itself.
            let (r, o) = super::remesh::remesh_stage(p, m, limit)?;
            if let Some(r) = r {
                *m = r;
            }
            return Ok(o);
        }
        let over = over_limit;
        if let Some(limit) = limit {
            // The stage's real input, so the prediction is exact for
            // array, mirror and subdivide.
            if let Some(p) = kind.predict_faces(m) {
                if p > limit {
                    return Err(over(p, limit));
                }
            }
        }
        let out = match kind {
            ModifierKind::Boolean { with, mode } => {
                kind.validate()
                    .map_err(|e| format!("{}: {}", e.field, e.reason))?;
                apply_boolean(m, with, *mode, &self.operand(with).0, limit.map(boolean_work_cap))?
            }
            ModifierKind::Shrinkwrap { target, .. } => {
                apply_shrinkwrap(m, kind, &self.operand(target).0)?
            }
            ModifierKind::CurveDeform(p) => {
                kind.validate()
                    .map_err(|e| format!("{}: {}", e.field, e.reason))?;
                let (t, pos) = split(m);
                let (out, strip) = curve_deform_stage(p, t, pos, &self.operand(&p.curve).0)?;
                if strip {
                    strip_normals(m);
                }
                out
            }
            k => k.apply(m)?,
        };
        match limit {
            Some(limit) if m.num_faces() > limit => Err(over(m.num_faces(), limit)),
            _ => Ok(out),
        }
    }

    /// Sets the largest face count any stage may produce (`None`: no
    /// limit). A stage that would pass it (predicted from its real input
    /// where the modifier can predict, and checked on its output) fails
    /// and passes its input through, like any failing stage. A boolean
    /// stage is checked on its output; its work is capped at
    /// [`BOOLEAN_WORK_FACTOR`] times the limit, at least
    /// [`BOOLEAN_WORK_FLOOR`] ([`ops::BooleanOptions::max_faces`]). Takes `&self`:
    /// derived state, like the operands; the limit is part of the stage
    /// cache keys. Returns true if it changed.
    pub fn set_face_limit(&self, limit: Option<usize>) -> bool {
        let v = limit.map_or(0, |l| (l as u64).max(1));
        self.face_limit.swap(v, Ordering::Relaxed) != v
    }

    /// The limit set by [`set_face_limit`](Self::set_face_limit).
    pub fn face_limit(&self) -> Option<usize> {
        match self.face_limit.load(Ordering::Relaxed) {
            0 => None,
            v => Some(v as usize),
        }
    }

    /// The owner's stamp of the state its bindings were last made from (0:
    /// none), so it can skip rebinding when nothing they depend on
    /// changed. Cloned with the stack.
    pub fn bind_stamp(&self) -> u64 {
        self.bind_stamp.load(Ordering::Relaxed)
    }

    /// Faces of the stack evaluated on `base`, remembered for `stamp` (not
    /// 0; it must change with the base, the entries and the bindings).
    #[cfg(feature = "command")]
    pub(crate) fn faces_at(&self, stamp: u64, base: &Mesh) -> u64 {
        let known = *lock(&self.faces);
        if known.0 == stamp {
            return known.1;
        }
        let f = self.evaluate_view(base).num_faces() as u64;
        *lock(&self.faces) = (stamp, f);
        f
    }

    /// Faces of the stack evaluated on `base`, which it builds stage by stage
    /// as any evaluation does (`stamp` as in [`faces_at`](Self::faces_at)).
    /// `Err`: a stage would make more than `cap`, foreseen from its real
    /// input, or did; then nothing of this evaluation is kept. The answer
    /// does not depend on what the cache holds.
    #[cfg(feature = "command")]
    pub(crate) fn faces_within(&self, stamp: u64, base: &Mesh, cap: u64) -> Result<u64, u64> {
        if let Some((s, c, r)) = *lock(&self.within) {
            if (s, c) == (stamp, cap) {
                return r;
            }
        }
        let n = self.entries.len();
        let r = self
            .run_within(base, n, false, Some(cap))
            .map(|(m, _)| m.map_or(base.num_faces(), |m| m.topo(base).num_faces()) as u64);
        *lock(&self.within) = Some((stamp, cap, r));
        r
    }

    /// Sets [`bind_stamp`](Self::bind_stamp).
    pub fn set_bind_stamp(&self, stamp: u64) {
        self.bind_stamp.store(stamp, Ordering::Relaxed);
    }

    /// The entries in order.
    pub fn entries(&self) -> &[ModifierEntry] {
        &self.entries
    }

    /// Mutable access to the entries (the cache keys on content, so edits
    /// here are picked up by the next [`evaluate`](Self::evaluate)).
    pub fn entries_mut(&mut self) -> &mut Vec<ModifierEntry> {
        &mut self.entries
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True if there are no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// True if any entry is enabled.
    pub fn has_enabled(&self) -> bool {
        self.entries.iter().any(|e| e.enabled)
    }

    /// Appends an enabled modifier.
    pub fn push(&mut self, kind: ModifierKind) {
        self.entries.push(ModifierEntry::new(kind));
    }

    /// Moves entry `from` to position `to` (both `< len`).
    pub fn move_entry(&mut self, from: usize, to: usize) {
        let e = self.entries.remove(from);
        self.entries.insert(to, e);
    }

    /// The whole meshes the cache holds now, one per cached stage that has
    /// a mesh of its own (for memory accounting). A move-only stage keeps
    /// only its positions over another stage's mesh (or the base):
    /// [`cached_extra_bytes`](Self::cached_extra_bytes) counts those.
    pub fn cached_meshes(&self) -> Vec<Arc<Mesh>> {
        self.cache
            .lock()
            .map(|c| {
                c.iter()
                    .filter(|x| x.mesh.is_whole())
                    .filter_map(|x| x.mesh.over.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Bytes of the positions buffers the cache's move-only stages hold
    /// (the session's memory accounting).
    #[cfg(feature = "command")]
    pub(crate) fn cached_extra_bytes(&self) -> usize {
        self.cache
            .lock()
            .map(|c| c.iter().map(|x| x.mesh.extra_bytes()).sum())
            .unwrap_or_default()
    }

    /// A number that changes when the cache is given a mesh it did not hold:
    /// for telling whether a refused command left one
    /// ([`clear_if_built_since`](Self::clear_if_built_since) drops it).
    #[cfg(feature = "command")]
    pub(crate) fn times_built(&self) -> u64 {
        self.times_built.load(Ordering::Relaxed)
    }

    /// Drops every cached stage if one is newer than when
    /// [`times_built`](Self::times_built) was `before`.
    #[cfg(feature = "command")]
    pub(crate) fn clear_if_built_since(&self, before: u64) {
        if self.times_built() != before {
            self.clear_cache();
        }
    }

    /// Drops every cached stage.
    pub fn clear_cache(&self) {
        if let Ok(mut c) = self.cache.lock() {
            c.clear();
        }
    }

    /// Evaluates the stack on `base`. Stages whose chained key matches a
    /// cached stage are reused; the cache then holds exactly the stages of
    /// this evaluation.
    pub fn evaluate(&self, base: &Mesh) -> Evaluation {
        self.evaluate_until(base, self.entries.len())
    }

    /// Evaluates the first `n` entries only.
    pub fn evaluate_until(&self, base: &Mesh, n: usize) -> Evaluation {
        let (result, stages) = self.run(base, n, true);
        let mesh = match result {
            Some(StageMesh {
                over: Some(m),
                pos: None,
                strip: false,
            }) => m,
            _ => Arc::new(base.clone()),
        };
        Evaluation { mesh, stages }
    }

    /// Evaluates the stack on `base` like [`evaluate`](Self::evaluate) (same
    /// stages, same cache), without building the result as a mesh of its
    /// own: when the last stages only move vertices, the result is their
    /// positions over the mesh of the last stage that changed topology (or
    /// `base`), read through [`EvaluationView`]. For callers that only read
    /// the result (export, preview buffers, bounds, counts);
    /// [`EvaluationView::to_mesh`] builds the same mesh `evaluate` returns.
    ///
    /// The view borrows `self` and `base`: neither can change while it
    /// lives (no edit of the stack's entries, no edit of `base`), so the
    /// view always shows the evaluation it came from. A later `evaluate` of
    /// this stack may put the built result in the cache; a view taken
    /// before stays valid and equal.
    pub fn evaluate_view<'a>(&'a self, base: &'a Mesh) -> EvaluationView<'a> {
        self.evaluate_view_until(base, self.entries.len())
    }

    /// [`evaluate_view`](Self::evaluate_view) of the first `n` entries only.
    pub fn evaluate_view_until<'a>(&'a self, base: &'a Mesh, n: usize) -> EvaluationView<'a> {
        let (result, stages) = self.run(base, n, false);
        EvaluationView {
            base,
            result: result.unwrap_or_default(),
            stages,
            _stack: core::marker::PhantomData,
        }
    }

    /// The evaluation of the first `n` entries: the result (`None`: no
    /// enabled stage, the result is `base`) and the stage reports. With
    /// `build`, a result that is not a whole mesh is built once and kept
    /// as the last stage's cache entry (what [`evaluate`](Self::evaluate)
    /// returns); without, it stays as the stage left it.
    fn run(&self, base: &Mesh, n: usize, build: bool) -> (Option<StageMesh>, Vec<StageInfo>) {
        self.run_within(base, n, build, None).expect("there is no cap")
    }

    /// The same, given up with `Err` at a stage that is foreseen to make more
    /// than `cap` faces, or makes them (see
    /// [`faces_within`](Self::faces_within)).
    #[allow(clippy::type_complexity)]
    fn run_within(
        &self,
        base: &Mesh,
        n: usize,
        build: bool,
        cap: Option<u64>,
    ) -> Result<(Option<StageMesh>, Vec<StageInfo>), u64> {
        let n = n.min(self.entries.len());
        let mut cache = match self.cache.lock() {
            Ok(c) => c,
            Err(p) => p.into_inner(),
        };
        // The chained keys start from the base's content hash; with no
        // enabled stage no key is needed (the result is the base).
        let mut key = if self.entries[..n].iter().any(|e| e.enabled) {
            mesh_content_hash(base)
        } else {
            0
        };
        if let Some(l) = self.face_limit() {
            key = chain(key, 0x6c69_6d69_7400_0000 ^ l as u64);
        }
        // What the stages made by the old rule is not found by today's.
        if crate::mesh::triangles::Rule::here().is_old() {
            key = chain(key, 0x6f6c_6400);
        }
        let mut cur: Option<StageMesh> = None;
        let mut stages = Vec::with_capacity(n);
        let mut keep: Vec<Cached> = Vec::new();
        for e in &self.entries[..n] {
            let type_name = e.kind.type_name().to_string();
            if !e.enabled {
                let m = cur.as_ref().map_or(base, |c| c.topo(base));
                stages.push(StageInfo {
                    type_name,
                    enabled: false,
                    faces: m.num_faces(),
                    vertices: m.num_vertices(),
                    cached: false,
                    error: None,
                    warnings: Vec::new(),
                });
                continue;
            }
            key = chain(key, e.kind.cache_key());
            if let Some(with) = e.kind.operand_name() {
                key = chain(key, self.operand(with).1);
            }
            let hit = cache.iter().find(|c| c.key == key).cloned();
            #[allow(unused_mut)]
            let mut most = hit.as_ref().and_then(|c| c.foreseen);
            #[cfg(feature = "command")]
            if let Some(cap) = cap {
                let whole = StageMesh::default();
                most = most.or_else(|| foreseen(&e.kind, cur.as_ref().unwrap_or(&whole), base));
                if let Some(f) = most.filter(|&f| f > cap) {
                    return Err(f);
                }
            }
            let (mut c, cached) = match hit {
                Some(c) => (c, true),
                None => {
                    // The stage's input; a failing stage passes it through.
                    let input = cur.clone().unwrap_or_default();
                    let (mesh, out) = match self.move_stage(&e.kind, &input, base) {
                        // Positions only, over the input's mesh.
                        Some(Ok((s, o))) => {
                            match finite_positions(&s.topo(base).v_he, s.positions(base)) {
                                Ok(()) => (s, Ok(o)),
                                Err(errs) => (input, Err(invalid_stage(&errs))),
                            }
                        }
                        Some(Err(s)) => (input, Err(s)),
                        None => {
                            // The stage's result: a new mesh, or None when
                            // its input stands.
                            let welds = matches!(e.kind, ModifierKind::Weld { .. } | ModifierKind::Remesh(_));
                            let welded = if welds && !input.is_whole() {
                                self.weld_stage(&e.kind, &input.to_mesh(base))
                            } else {
                                self.weld_stage(&e.kind, input.topo(base))
                            };
                            let r = match welded {
                                Some(r) => r,
                                None => {
                                    let mut m = input.to_mesh(base);
                                    self.apply_kind(&e.kind, &mut m).map(|o| (Some(m), o))
                                }
                            };
                            match r {
                                Ok((Some(m), o)) => match check_stage(&e.kind, &m) {
                                    Ok(()) => (StageMesh::full(Arc::new(m)), Ok(o)),
                                    Err(errs) => (input, Err(invalid_stage(&errs))),
                                },
                                Ok((None, o)) => (input, Ok(o)),
                                Err(s) => (input, Err(s)),
                            }
                        }
                    };
                    let foreseen = None;
                    (Cached { key, mesh, out, foreseen }, false)
                }
            };
            c.foreseen = most;
            let made = c.mesh.topo(base).num_faces() as u64;
            if cap.is_some_and(|cap| made > cap) {
                return Err(made);
            }
            let (error, warnings) = match &c.out {
                Ok(o) => (None, o.warnings.clone()),
                Err(s) => (Some(s.clone()), Vec::new()),
            };
            let m = c.mesh.topo(base);
            stages.push(StageInfo {
                type_name,
                enabled: true,
                faces: m.num_faces(),
                vertices: m.num_vertices(),
                cached,
                error,
                warnings,
            });
            cur = Some(c.mesh.clone());
            keep.push(c);
        }
        #[cfg(feature = "command")]
        if stages.iter().any(|s| s.enabled && !s.cached)
            || build && cur.as_ref().is_some_and(|s| !(s.over.is_some() && s.is_whole()))
        {
            self.times_built.fetch_add(1, Ordering::Relaxed);
        }
        let result = match cur {
            Some(s) if build && !(s.over.is_some() && s.is_whole()) => {
                // The result needs a mesh of its own: build it once and keep
                // it as the last stage's entry (`cur` is that entry's), so
                // the next evaluation returns it as is.
                drop(s);
                let last = keep.last_mut().expect("the last stage is kept");
                let m = std::mem::take(&mut last.mesh).into_arc(base);
                last.mesh = StageMesh::full(m.clone());
                Some(StageMesh::full(m))
            }
            r => r,
        };
        // Keep this evaluation's stages, plus older ones up to a small cap
        // (so toggling back and forth stays cheap).
        for old in cache.drain(..) {
            if keep.len() >= 2 * n.max(4) {
                break;
            }
            if !keep.iter().any(|k| k.key == old.key) {
                keep.push(old);
            }
        }
        *cache = keep;
        Ok((result, stages))
    }

    /// Applies entry `index` alone to `base` (like applying a modifier in
    /// Blender: the modifiers before it are not baked in) and removes it
    /// from the stack.
    pub fn apply_entry(&mut self, base: &mut Mesh, index: usize) -> Result<ModifierOutput, String> {
        let (m, out) = self.entry_on(base, index)?;
        *base = m;
        self.entries.remove(index);
        Ok(out)
    }

    /// What entry `index` alone makes of `base`.
    fn entry_on(&self, base: &Mesh, index: usize) -> Result<(Mesh, ModifierOutput), String> {
        let e = self.entries.get(index).ok_or("no such modifier")?;
        let mut m = base.clone();
        let out = self.apply_kind(&e.kind, &mut m)?;
        check_stage(&e.kind, &m).map_err(|errs| invalid_stage(&errs))?;
        Ok((m, out))
    }

    /// The same without the stage limit of this stack; `Ok(Err(_))`: it is
    /// foreseen to make more than `cap` faces, this many.
    #[cfg(feature = "command")]
    #[allow(clippy::type_complexity)]
    pub(crate) fn entry_within(
        &self,
        base: &Mesh,
        index: usize,
        cap: u64,
    ) -> Result<Result<(Mesh, ModifierOutput), u64>, String> {
        let e = self.entries.get(index).ok_or("no such modifier")?;
        if let Some(f) = foreseen(&e.kind, &StageMesh::default(), base).filter(|&f| f > cap) {
            return Ok(Err(f));
        }
        Self::from_entries(vec![e.clone()]).entry_on(base, 0).map(Ok)
    }

    /// Of the last evaluation, each enabled stage's faces: foreseen (where
    /// [`faces_within`](Self::faces_within) asked) and made.
    #[cfg(all(test, feature = "command"))]
    pub(crate) fn foreseen_and_made(&self, base: &Mesh) -> Vec<(Option<u64>, u64)> {
        let n = self.entries.iter().filter(|e| e.enabled).count();
        let cache = self.cache.lock().unwrap();
        let made = |c: &Cached| c.mesh.topo(base).num_faces() as u64;
        cache.iter().take(n).map(|c| (c.foreseen, made(c))).collect()
    }

    /// Bakes the whole stack into `base` and empties it. Returns the stage
    /// reports.
    pub fn apply_all(&mut self, base: &mut Mesh) -> Vec<StageInfo> {
        let ev = self.evaluate(base);
        *base = (*ev.mesh).clone();
        self.entries.clear();
        self.clear_cache();
        ev.stages
    }
}

#[cfg(test)]
mod tests;
#[cfg(all(test, feature = "boolean"))]
mod tests_boolean;
#[cfg(test)]
mod blender_probe;
#[cfg(test)]
mod tests_weld;
#[cfg(test)]
mod tests_moved;

#[cfg(test)]
mod deform_check_tests {
    use super::*;

    #[test]
    fn deform_stages_still_refuse_non_finite_positions() {
        let mut m = crate::Mesh::cube(1.0);
        let kind = ModifierKind::Wave(super::super::WaveParams::default());
        assert!(check_stage(&kind, &m).is_ok());
        m.pos[3][1] = f32::NAN;
        let errs = check_stage(&kind, &m).unwrap_err();
        assert!(matches!(errs[..], [crate::mesh::ValidationError::NonFinitePosition(3)]));
        // The full check finds the same.
        assert!(m.validate().is_err());
    }

    #[test]
    fn content_hash_sees_every_change_across_pieces() {
        // Over 16k vertices and half-edges, so the arrays span pieces.
        let m = Mesh::grid(140, 140, 1.0, 1.0);
        assert!(m.v_he.len() > HASH_PIECE && m.he.len() > 4 * HASH_PIECE);
        let h0 = mesh_content_hash(&m);
        assert_eq!(h0, mesh_content_hash(&m.clone()));
        let last = m.pos.len() - 1;
        for (v, c) in [(0, 0), (HASH_PIECE, 1), (last, 2), (last - 1, 2)] {
            let mut n = m.clone();
            n.pos[v][c] = f32::from_bits(n.pos[v][c].to_bits() ^ 1);
            assert_ne!(mesh_content_hash(&n), h0, "vertex {v} axis {c}");
        }
        let mut n = m.clone();
        n.pos.swap(5, HASH_PIECE + 5);
        assert_ne!(mesh_content_hash(&n), h0, "swapped positions");
        let mut n = m.clone();
        let e = n.he.len() - 3;
        n.he[e].face ^= 1;
        assert_ne!(mesh_content_hash(&n), h0, "half-edge face");
        #[cfg(feature = "rayon")]
        {
            let one = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
            assert_eq!(one.install(|| mesh_content_hash(&m)), h0, "same with one thread");
        }
    }
}
