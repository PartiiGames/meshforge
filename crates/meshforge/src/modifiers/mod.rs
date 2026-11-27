//! Non-destructive modifiers and the ops that only exist as modifiers so far.
//!
//! [`array`] and [`solidify`] are plain mesh ops (also usable directly);
//! the modifier stack lives in [`stack`].

mod array;
mod solidify;

pub use array::{
    array, predict_array_faces, ArrayError, ArrayMode, ArrayOptions, ArrayResult, MAX_ARRAY_COUNT,
};
pub use solidify::{
    predict_solidify_faces, solidify, SolidifyError, SolidifyOptions, SolidifyResult,
};
