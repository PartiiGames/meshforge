//! Face mesh refinement for hlab-style heads: local refinement that keeps
//! vertex order, morph retargeting, and mouth detection.
//!
//! - [`refine_region`]: red-green local 1:4 refinement with butterfly
//!   placement; new vertices appended, every attribute carried by a
//!   [`ParentMap`] (smooth and linear stencils over the original vertices).
//! - [`retarget_morphs`]: morph target deltas for the new vertices.
//! - [`detect_mouth`] / [`mouth_levels`]: find the lip line and corners and
//!   choose levels around them.
//! - [`corner_metrics`]: how round the open-mouth corners are in a pose
//!   (the target in `docs/face-corner-target.md`).
//! - [`round_corners`]: experimental jaw-open corner edit (off unless asked
//!   for; it folds thin corner triangles on hlab heads, see the target doc).
//!
//! Pure Rust, single-threaded and deterministic; builds for wasm32.

mod corner;
mod mouth;
mod refine;

pub use corner::{corner_metrics, CornerMetrics, CornerTarget};

pub use mouth::{
    detect_mouth, mouth_levels, refine_mouth, refine_mouth_gated, round_corners, same_component, RoundCorners, Mouth, MouthError, MouthHint, MouthOptions};
pub use refine::{
    refine_region, refine_region_protected, relax_new_deltas, rest_quality_bad, rest_quality_ok, retarget_morphs, MorphTransfer, ParentMap, RefineError, RefineOptions,
    Refined, Row, SparseDeltas, Stencil, MAX_LEVELS, RELAX_ITERATIONS,
};
