//! Edit operations on [`Mesh`](crate::Mesh).
//!
//! Every op works on the half-edge mesh, carries **every** attribute layer
//! (vertex, corner, face) and the skin weights across the edit, and returns a
//! result struct listing the elements it created, so calls can be chained:
//!
//! | op | handles |
//! |---|---|
//! | [`bevel_edges`], [`bevel_vertices`] | rebuilds; original faces and untouched vertices keep their ids |
//! | [`extrude_faces`] | in place; existing handles stay valid |
//! | [`subdivide_catmull_clark`] | replaces the mesh (result maps faces/vertices back) |
//! | [`mirror`] | in place; mirrored elements are appended |
//! | [`merge_by_distance`] | renumbers if anything merged (result maps vertices) |
//! | [`loop_cut`] | in place; existing handles stay valid |
//! | [`recompute_normals`] | writes the vertex `normal` layer |
//! | [`inset_faces`] | in place; existing handles stay valid |
//! | [`displace`] | moves vertices only |
//! | [`join_meshes`] | builds a new mesh (part ids follow each other) |
//! | [`corner_normals`] | read-only: per-corner normals with hard edges |
//! | [`boolean`] | returns a new mesh (union / difference / intersection of two closed meshes) |
//! | [`decimate`] | rebuilds the mesh as triangles (result maps vertices/faces) |
//! | [`sweep`] | builds a new mesh (a profile swept along a path; pipes) |
//!
//! Ops never panic on any mesh that passes [`Mesh::validate`](crate::Mesh::validate),
//! including the non-manifold-repaired output of the builders, and leave a
//! mesh that validates.

#[cfg(feature = "bevel")]
pub(crate) mod bevel;
#[cfg(feature = "boolean")]
pub mod boolean;
mod corner_normals;
#[cfg(feature = "decimate")]
pub mod decimate;
mod displace;
mod extrude;
mod inset;
mod join;
mod loop_cut;
mod merge;
mod mirror;
mod normals;
mod self_intersect;
mod subdivide;
pub mod sweep;
pub(crate) mod util;

#[cfg(feature = "bevel")]
pub use bevel::{
    bevel_edges, bevel_vertices, edges_by_angle, predict_bevel_edge_faces,
    predict_bevel_vertex_faces, region_border_edges, BevelError, BevelOptions, BevelResult,
    WidthMode, MAX_BEVEL_SEGMENTS,
};
#[cfg(feature = "boolean")]
pub use boolean::{
    boolean, boolean_with_report, predict_faces, BooleanError, BooleanOp, BooleanOperand,
    BooleanOptions, BooleanOutput, BooleanStats,
};
pub use corner_normals::{corner_normals, NormalMode};
#[cfg(feature = "decimate")]
pub use decimate::{decimate, DecimateError, DecimateOptions, DecimateResult, DecimateTarget};
pub use displace::{displace, fbm3, noise3, NoiseParams};
pub use extrude::{extrude_faces, ExtrudeResult};
pub use inset::{inset_faces, InsetError, InsetResult};
pub use join::{join_meshes, JoinError};
#[cfg(feature = "command")]
pub(crate) use loop_cut::edge_ring;
pub use loop_cut::{loop_cut, LoopCutResult};
pub use merge::{merge_by_distance, merge_vertices_by_distance, MergeResult};
pub use mirror::{mirror, Axis, MirrorOptions, MirrorResult};
pub use normals::{face_normals, recompute_normals, vertex_normals, NormalTopology};
pub use self_intersect::{self_intersections, SelfIntersections};
pub use subdivide::{subdivide_catmull_clark, SubdivideResult};
pub use sweep::{sweep, SweepError, SweepOptions, SweepResult, TightTurns};
