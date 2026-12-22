//! Non-destructive modifiers and the ops that only exist as modifiers so far.
//!
//! [`array`], [`solidify`] and [`wireframe`] are plain mesh ops (also usable
//! directly), as is [`shrinkwrap_to`] (the shrinkwrap modifier's wrap);
//! the modifier stack lives in [`stack`].

mod array;
mod shrinkwrap;
mod solidify;
mod stack;
mod wireframe;

pub use array::{
    array, predict_array_faces, ArrayError, ArrayMode, ArrayOptions, ArrayResult, MAX_ARRAY_COUNT,
    NO_GRID,
};
// The cloth look (ops::cloth) passes its normals in.
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
pub use shrinkwrap::shrinkwrap_to;
pub use shrinkwrap::{CullFace, SnapMode, WrapMethod, WrapOptions, WrapReport};
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
pub(crate) use solidify::{solidify_with, SHELL_SOURCE};
pub use solidify::{
    predict_solidify_faces, solidify, SolidifyError, SolidifyOptions, SolidifyResult,
};
pub use stack::{
    array_options, is_limit_refusal, mesh_content_hash, predict_boolean_faces, ArrayExtra, AxisArg,
    BooleanModifierMode, Evaluation, ModAxis, Modifier, ModifierEntry, ModifierKind,
    ModifierOutput, ModifierParamError, ModifierStack, Operand, StageInfo,
};
pub use wireframe::{
    predict_wireframe_faces, wireframe, WireframeError, WireframeOptions, WireframeResult,
};
