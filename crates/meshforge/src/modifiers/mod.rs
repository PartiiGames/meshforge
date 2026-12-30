//! Non-destructive modifiers and the ops that only exist as modifiers so far.
//!
//! [`array`], [`solidify`], [`wireframe`] and the deforms ([`deform`]:
//! simple deform and wave; [`lattice`]) are plain mesh ops (also usable
//! directly), as are [`shrinkwrap_to`] (the shrinkwrap modifier's wrap),
//! [`weld()`], [`smooth()`] and [`cast()`]; the stages that rebuild their
//! input (voxel remesh, decimate, skin) call [`crate::ops`]. The modifier
//! stack lives in [`stack`].

mod array;
mod cast;
pub mod curve_deform;
pub mod deform;
pub mod lattice;
mod moved;
pub(crate) mod remesh;
mod shrinkwrap;
mod smooth;
mod solidify;
mod stack;
mod weld;
mod wireframe;

pub use array::{
    array, predict_array_faces, ArrayError, ArrayMode, ArrayOptions, ArrayResult, MAX_ARRAY_COUNT,
    NO_GRID,
};
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
pub use shrinkwrap::shrinkwrap_to;
pub use shrinkwrap::{CullFace, SnapMode, WrapMethod, WrapOptions, WrapReport};
// The cloth look (ops::cloth) passes its normals in.
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
pub(crate) use solidify::{solidify_with, SHELL_SOURCE};
pub use cast::{cast, CastOptions, CastResult, CastShape};
pub use curve_deform::{curve_deform, CurveAxis, CurveDeformParams};
pub use smooth::smooth;
pub use weld::{weld, WeldMode};
pub use deform::{
    simple_deform, wave, DeformReport, SimpleDeformMode, SimpleDeformParams, WaveParams,
};
pub use remesh::{DecimateParams, RemeshParams};
pub use lattice::{
    lattice_deform, LatticeInterpolation, LatticeParams, LatticePoint, MAX_LATTICE_RESOLUTION,
};
pub use solidify::{
    predict_solidify_faces, solidify, SolidifyError, SolidifyOptions, SolidifyResult,
};
#[cfg(all(test, feature = "command"))]
pub(crate) use stack::foreseen;
pub use stack::{
    array_options, is_limit_refusal, mesh_content_hash, predict_boolean_faces, ArrayExtra, AxisArg,
    BooleanModifierMode, Evaluation, EvaluationView, ModAxis, Modifier, ModifierEntry, ModifierKind,
    ModifierOutput, ModifierParamError, ModifierStack, Operand, StageInfo,
};
pub use wireframe::{
    predict_wireframe_faces, wireframe, WireframeError, WireframeOptions, WireframeResult,
    MAX_EVEN_INSET,
};
