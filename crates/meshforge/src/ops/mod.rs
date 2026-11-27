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
//!
//! Ops never panic on any mesh that passes [`Mesh::validate`](crate::Mesh::validate),
//! including the non-manifold-repaired output of the builders, and leave a
//! mesh that validates.

pub(crate) mod bevel;
mod extrude;
mod loop_cut;
mod merge;
mod mirror;
mod normals;
mod subdivide;
pub(crate) mod util;

pub use bevel::{
    bevel_edges, bevel_vertices, edges_by_angle, predict_bevel_edge_faces,
    predict_bevel_vertex_faces, region_border_edges, BevelError, BevelOptions, BevelResult,
    WidthMode, MAX_BEVEL_SEGMENTS,
};
pub use extrude::{extrude_faces, ExtrudeResult};
pub use loop_cut::{loop_cut, LoopCutResult};
pub use merge::{merge_by_distance, merge_vertices_by_distance, MergeResult};
pub use mirror::{mirror, Axis, MirrorOptions, MirrorResult};
pub use normals::{face_normals, recompute_normals, vertex_normals, NormalTopology};
pub use subdivide::{subdivide_catmull_clark, SubdivideResult};
