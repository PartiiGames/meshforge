//! Non-destructive modifiers and the ops that only exist as modifiers so far.
//!
//! [`array`], [`solidify`], [`weld()`], [`smooth()`] and [`cast()`] are plain mesh ops (also usable directly);
//! the modifier stack lives in [`stack`].

mod array;
mod cast;
mod smooth;
mod solidify;
mod stack;
mod weld;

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
pub(crate) use solidify::{solidify_with, SHELL_SOURCE};
pub use cast::{cast, CastOptions, CastResult, CastShape};
pub use smooth::smooth;
pub use weld::{weld, WeldMode};
pub use solidify::{
    predict_solidify_faces, solidify, SolidifyError, SolidifyOptions, SolidifyResult,
};
pub use stack::{
    array_options, is_limit_refusal, mesh_content_hash, predict_boolean_faces, ArrayExtra, AxisArg,
    BooleanModifierMode, Evaluation, ModAxis, Modifier, ModifierEntry, ModifierKind,
    ModifierOutput, ModifierParamError, ModifierStack, Operand, StageInfo,
};
