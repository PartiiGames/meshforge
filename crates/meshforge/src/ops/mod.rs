//! Edit operations on [`Mesh`](crate::Mesh).
//!
//! Every op works on the half-edge mesh, carries **every** attribute layer
//! (vertex, corner, face) and the skin weights across the edit, and returns a
//! result struct listing the elements it created, so calls can be chained:
//!
//! | op | handles |
//! |---|---|
//! | [`bevel_edges`], [`bevel_vertices`] | rebuilds; original faces and untouched vertices keep their ids |
//! | [`bisect`] | in place; existing handles stay valid (cleared faces become tombstones) |
//! | [`bridge_loops`], [`bridge_chains`], [`bridge_faces`] | in place; the band's faces (and cut rings) are appended; `bridge_faces` tombstones the two regions |
//! | [`knife_surface`], [`knife_project`], [`knife_project_mesh`] | in place; existing handles stay valid |
//! | [`extrude_faces`] | in place; existing handles stay valid |
//! | [`subdivide_catmull_clark`] | replaces the mesh (result maps faces/vertices back) |
//! | [`mirror`] | in place; mirrored elements are appended |
//! | [`merge_by_distance`] | renumbers if anything merged (result maps vertices) |
//! | [`loop_cut`] | in place; existing handles stay valid |
//! | [`recompute_normals`] | writes the vertex `normal` layer |
//! | [`fill_holes`], [`fill_fan`], [`grid_fill`] | in place; new faces (and fan / grid vertices) are appended |
//! | [`inset_faces`] | in place; existing handles stay valid |
//! | [`dissolve_faces`], [`dissolve_edges`], [`dissolve_verts`], [`limited_dissolve`], [`limited_dissolve_with`] | in place; merged faces are appended, removed elements tombstoned |
//! | [`displace`] | moves vertices only |
//! | [`edge_slide`], [`vertex_slide`] | move vertices along the edges beside them; UVs and other layers follow |
//! | [`proportional_transform`] | moves vertices by weight around a selection ([`proportional_weights`]) |
//! | [`paint_vertex_colors`] | writes the corner `color0` layer only |
//! | [`join_meshes`] | builds a new mesh (part ids follow each other) |
//! | [`corner_normals`] | read-only: per-corner normals with hard edges |
//! | [`shading_normals`], [`weighted_normals`] | read-only: normals from flat faces, sharp edges; weighted normals |
//! | [`set_flat`], [`set_custom_normals`] | write the `sharp_face` face layer / the corner `normal` layer |
//! | [`recalculate_normals`], [`flip_faces`] | rebuild the mesh (welds rejoined borders; result remaps) |
//! | [`boolean`] | returns a new mesh (union / difference / intersection of two closed meshes) |
//! | [`decimate`] | rebuilds the mesh as triangles (result maps vertices/faces) |
//! | [`voxel_remesh`] | returns a new mesh (even quads over the same volume, closed) |
//! | [`skin_mesh`] | builds a new mesh (tubes around a skeleton of points and edges) |
//! | [`sweep`] | builds a new mesh (a profile swept along a path; pipes) |
//! | [`revolve`] | builds a new mesh from a 2D profile (lathe), faces tagged |
//! | [`scatter::scatter`] | read-only: transforms for copies of a mesh over a surface |
//! | [`convex_hull`] | builds a new mesh: the exact convex hull of points (Quickhull) |
//! | [`loft`] | builds a new mesh skinning 2D cross-sections, faces tagged |
//! | [`fit::shrinkwrap`] | moves vertices onto another surface (topology kept) |
//! | [`fit::poke_through`] | read-only: where a garment and a body pass through each other |
//! | [`cloth::ClothSim`] | moves vertices only: cloth simulation (XPBD) against static colliders |
//! | [`garment::tshirt`], [`garment::sew_panels`] | build a new mesh: sewing-pattern panels meshed, sewn and placed on a form |
//! | [`garment::walker::run_loop`] | read-only: a garment simulated on a swaying or walking capsule body, one seamless cycle of frames |
//!
//! Ops never panic on any mesh that passes [`Mesh::validate`](crate::Mesh::validate),
//! including the non-manifold-repaired output of the builders, and leave a
//! mesh that validates.

pub mod asset;
#[cfg(feature = "bevel")]
pub(crate) mod bevel;
mod bisect;
#[cfg(feature = "boolean")]
pub mod boolean;
mod bridge;
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
#[cfg_attr(not(feature = "boolean"), allow(dead_code))]
mod cdt;
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
#[cfg_attr(not(feature = "boolean"), allow(dead_code))]
mod exact;
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
pub mod cloth;
mod corner_normals;
#[cfg(feature = "decimate")]
pub mod decimate;
#[cfg(all(feature = "decimate", feature = "uv", feature = "weights"))]
pub mod creature;
#[cfg(any(
    feature = "command",
    all(feature = "decimate", feature = "uv", feature = "weights")
))]
pub(crate) mod creature_ranges;
mod displace;
mod dissolve;
mod extrude;
mod fill;
mod fill_groups;
mod fill_loops;
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
pub mod fit;
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
pub mod garment;
pub mod hull;
mod inset;
mod join;
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
mod knife;
pub mod loft;
mod loop_cut;
mod merge;
mod mirror;
mod normals;
pub(crate) mod poly2;
mod proportional;
pub(crate) mod rebuild;
mod remesh;
mod separate;
mod skin_mesh;
mod smooth;
mod spin;
mod symmetrize;
pub mod revolve;
mod rewind;
#[cfg(all(test, feature = "command"))]
pub(crate) use rewind::rewind_undone;
pub mod scatter;
mod self_intersect;
mod shading;
pub mod shape_tags;
mod slide;
mod subdivide;
pub mod sweep;
pub mod triangulate;
pub mod vehicle;
pub(crate) mod util;
mod vertex_color;

#[cfg(all(feature = "command", feature = "texgen"))]
pub(crate) use asset::LEAVES as ASSET_LEAVES;
pub use asset::{
    asset, predict_asset_faces, AssetKind, AssetMaterial, AssetOutput, AssetParams, AssetShape,
    RoofStyle,
};
pub use vehicle::{
    lowest_vehicle_ride, predict_vehicle_faces, vehicle, vehicle_atlas, vehicle_metal, VehicleMat, VehicleObject,
    VehicleParams, VehicleStyle, VEHICLE_ATLAS, VEHICLE_METAL,
};
#[cfg(feature = "bevel")]
pub use bevel::{
    bevel_edges, bevel_vertices, edges_by_angle, predict_bevel_edge_faces,
    predict_bevel_vertex_faces, region_border_edges, BevelError, BevelOptions, BevelResult,
    WidthMode, MAX_BEVEL_SEGMENTS, MAX_BEVEL_WIDTH,
};
#[cfg(all(feature = "command", feature = "modifiers"))]
pub(crate) use bevel::{edges_by_angle_at, foresee_bevel_edge_faces};
pub use bisect::{
    bisect, predict_bisect_faces, BisectError, BisectOptions, BisectResult,
    DEFAULT_BISECT_THRESHOLD,
};
#[cfg(feature = "boolean")]
pub use boolean::{
    boolean, boolean_with_report, predict_faces, BooleanError, BooleanOp, BooleanOperand,
    BooleanOptions, BooleanOutput, BooleanStats,
};
pub use bridge::{
    bridge_chains, bridge_faces, bridge_loops, predict_bridge_faces, predict_bridge_faces_regions,
    BridgeCurve, BridgeError, BridgeOptions, BridgeResult, MAX_BRIDGE_CUTS,
};
pub use corner_normals::{corner_normals, corner_normals_with, NormalMode};
#[cfg(feature = "decimate")]
pub use decimate::{decimate, DecimateError, DecimateOptions, DecimateResult, DecimateTarget};
pub use displace::{displace, fbm3, noise3, NoiseParams};
#[cfg(feature = "command")]
pub(crate) use dissolve::{
    dissolve_edges_as, dissolve_faces_as, dissolve_verts_as, limited_dissolve_as,
};
pub use dissolve::{
    dissolve_edges, dissolve_faces, dissolve_verts, limited_dissolve, limited_dissolve_with,
    Delimit, DissolveResult,
};
pub use extrude::{extrude_faces, ExtrudeResult};
pub use fill::{fill_fan, fill_holes, grid_fill, FillError, FillResult, MAX_TRIANGULATED_LOOP};
pub use hull::{convex_hull, convex_hull_mesh_vertices, HullError, HullResult};
pub use inset::{inset_faces, InsetError, InsetResult};
pub use join::{join_meshes, JoinError};
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
pub use knife::{
    knife_project, knife_project_mesh, knife_surface, predict_knife_faces,
    predict_knife_surface_faces, KnifeEnds, KnifeError, KnifeOptions, KnifeProjectOptions,
    KnifeResult, MAX_KNIFE_CROSSINGS, MAX_KNIFE_PIECES, MAX_KNIFE_POINTS,
};
#[cfg(feature = "command")]
pub(crate) use knife::knife_is_coarse;
pub use loft::{loft, predict_loft_faces, LoftOptions, LoftSection, MAX_LOFT_POINTS};
#[cfg(feature = "command")]
pub(crate) use loop_cut::edge_ring;
pub use loop_cut::{loop_cut, LoopCutResult};
#[cfg(feature = "modifiers")]
pub(crate) use merge::{
    clusters as merge_clusters, identity_merge, rebuild_welded, Cells as MergeCells,
};
#[cfg(all(feature = "modifiers", test))]
pub(crate) use merge::close_pairs as merge_close_pairs;
pub use merge::{merge_by_distance, merge_vertices_by_distance, MergeResult};
pub use mirror::{mirror, Axis, MirrorOptions, MirrorResult};
pub use normals::{face_normals, recompute_normals, vertex_normals, NormalTopology};
pub use proportional::{
    proportional_transform, proportional_weights, Falloff, WeightedTransform,
};
pub(crate) use normals::vertex_normals_at;
pub use remesh::{
    predict_voxel_faces, voxel_remesh, VoxelRemeshError, VoxelRemeshOptions, VoxelRemeshReport,
};
pub use skin_mesh::{
    predict_skin_faces, skin_mesh, SkinMeshError, SkinMeshOutput, SkinParams, MAX_SKIN_POINTS,
};
pub use revolve::{
    predict_revolve_faces, revolve, RevolveAxis, RevolveOptions, ShapeError, ShapeOutput,
    MAX_PROFILE_POINTS,
};
pub use self_intersect::{self_intersections, SelfIntersections};
#[cfg(feature = "command")]
pub use shading::nearest_surface_normals;
#[cfg(feature = "command")]
pub(crate) use shading::{flip_faces_as, recalculate_normals_as};
pub use shading::{
    add_shading_layer, auto_hard_edges, clear_shading, edges_sharper_than, effective_normals,
    ensure_shading, flip_faces, hard_edges, has_shading, is_flat, recalculate_normals,
    set_custom_normals, set_flat, shade_auto_smooth, shade_auto_smooth_normals,
    shaded_corner_normals, shading_normals, weighted_normals, winding_conflicts, OrientResult,
    WeightMode, WeightedNormalOptions, DEFAULT_AUTO_SMOOTH_DEG,
};
pub use separate::{split_by_material, split_loose, split_parts};
pub use slide::{
    edge_slide, vertex_slide, EdgeSlideOptions, SlideError, SlideResult, VertexSlideOptions,
};
pub use spin::{predict_spin_faces, spin, SpinError, SpinOptions, SpinResult, MAX_SPIN_STEPS};
pub use symmetrize::{symmetrize, SymmetrizeOptions, SymmetrizeResult};
pub use smooth::{signed_volume, smooth_vertices, taubin_mu, SmoothOptions, SmoothResult, MAX_SMOOTH_REPEAT};
pub use shape_tags::{shape_tag_bits, TagRange, TAG_BITS};
pub use subdivide::{subdivide_catmull_clark, SubdivideResult};
pub use sweep::{sweep, SweepError, SweepOptions, SweepResult, TightTurns};
pub use triangulate::{
    triangulate_faces, triangulate_work, tris_to_quads, NgonMethod, MAX_FLIP_CORNERS, QuadMethod, TriangulateResult, TrisToQuadsOptions,
    TrisToQuadsResult,
};
pub use vertex_color::{clear_vertex_colors, paint_vertex_colors, ColorFill, PaintRegion};
