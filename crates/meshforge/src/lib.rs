//! meshforge: a code-first, CPU-only 3D modelling kernel.
//!
//! The core type is [`Mesh`], an edge-based (half-edge) polygon mesh with stable
//! index handles, generic attribute layers and first-class skinning data.
//! [`TriMesh`] is a flat triangle-soup view for callers that only need
//! positions/normals/indices. [`Scene`] groups meshes with the [`Skeleton`]s
//! they are bound to, and is the unit of import/export.
//!
//! See `docs/mesh-core.md` in the repository for the data-structure design,
//! handle stability rules, the non-manifold import policy and the attribute model.
//!
//! Feature flags (all on by default except `face`, `hair` and `rayon`; see the README's
//! "Cargo features" table):
//! - `gltf`: glTF 2.0 import/export (`io::gltf`).
//! - `command`: the JSON agent API (`command`); needs `gltf` and `modifiers`.
//! - `weights`: automatic skin weights and weight transfer (`weights`).
//! - `uv`: UV unwrap and packing (`uv`).
//! - `boolean`: mesh booleans (`ops::boolean`).
//! - `decimate`: quadric edge-collapse simplification (`ops::decimate`).
//! - `bevel`: edge and vertex bevel (`ops::bevel_edges`, `ops::bevel_vertices`).
//! - `modifiers`: array, solidify and the modifier stack (`modifiers`); needs `bevel`.
//! - `face` (off): face refinement and corner metrics (`face`); with `gltf`,
//!   the raw primitive round trip (`io::gltf::read_primitive`).
//! - `hair` (off): hair cards from guide strands, card metrics and a
//!   verlet physics check (`hair`).
//! - `png`: PNG decoding (`io::png`) and deflate compression for
//!   `io::png_encode` (without it encoded PNGs are stored uncompressed).
//! - `rayon` (off): multithreaded kernels. Everything works without it,
//!   including on `wasm32-unknown-unknown`.
//!
//! The mesh core (`Mesh`, `Scene`, `Skeleton`, `TriMesh`, primitives, OBJ
//! import and the light edit ops in [`ops`]) is always built, and so are
//! [`hair_cards`] (cards from strands), [`shape_keys`] (morph targets) and
//! [`anim`] (keyframes and actions).
//!
//! The library never touches the filesystem: all I/O takes and returns bytes.
#![forbid(unsafe_code)]
#![warn(missing_docs)]
// Mesh kernels index several parallel arrays with one slot number; iterator
// rewrites of those loops are less clear, not faster.
#![allow(clippy::needless_range_loop)]

pub mod anim;
pub mod attr;
#[cfg(feature = "bake")]
pub mod bake;
#[cfg(feature = "command")]
pub mod command;
pub mod constraints;
pub mod curve;
#[cfg(feature = "face")]
pub mod face;
#[cfg(feature = "gpu")]
pub mod gpu;
#[cfg(feature = "hair")]
pub mod hair;
pub mod hair_cards;
mod handles;
pub(crate) mod hash;
pub mod helix;
pub mod io;
pub mod math;
pub mod mesh;
#[cfg(feature = "modifiers")]
pub mod modifiers;
pub mod ops;
mod primitives;
pub mod scene;
pub mod scene_graph;
pub mod shape_keys;
pub mod skin;
pub mod skin_edit;
#[cfg(any(feature = "weights", feature = "uv"))]
mod sparse_chol;
pub mod strands;
pub mod text;
#[cfg(feature = "texgen")]
pub mod texture;
pub mod trimesh;
#[cfg(feature = "uv")]
pub mod uv;
#[cfg(feature = "weights")]
pub mod weights;
mod wire;
/// Without `weights`, booleans, decimate's quality metrics, the cloth and
/// the fitting ops (`ops::cloth`, `ops::fit`, the command API) use the BVH,
/// and UV the sparse solver, from `src/weights/`; build just those,
/// crate-private.
#[cfg(all(
    not(feature = "weights"),
    any(
        feature = "uv",
        feature = "cloth",
        feature = "boolean",
        feature = "decimate",
        feature = "command",
        feature = "bake"
    )
))]
#[allow(dead_code, clippy::neg_cmp_op_on_partial_ord)]
pub(crate) mod weights {
    #[cfg(any(
        feature = "cloth",
        feature = "boolean",
        feature = "decimate",
        feature = "command",
        feature = "bake"
    ))]
    pub(crate) mod bvh;
    #[cfg(feature = "uv")]
    pub(crate) mod solver;
    #[cfg(feature = "uv")]
    pub(crate) mod sparse;
}

pub use attr::{AttrData, AttrDomain, AttrKind};
pub use handles::{EdgeId, FaceId, HalfEdgeId, VertId};
pub use math::{Aabb, Mat4, Point3, Scalar, Vec3};
pub use mesh::{BuildError, BuildReport, Mesh, MeshView, Remap, TopologyError, ValidationError};
pub use scene::{Object, Scene};
pub use skin::{Bone, Influence, Skeleton, SkinWeights};
pub use trimesh::TriMesh;

/// Largest coordinate (absolute value) the command layer accepts as a
/// length, offset or position, and lets an object reach. Positions are
/// `f32`: far beyond this they lose all precision, and products of two
/// such values (areas, squared distances) overflow.
pub const MAX_COORDINATE: f32 = 1e9;

/// Compiles the README example as a doctest (it uses `weights`).
#[cfg(all(doctest, feature = "weights"))]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
