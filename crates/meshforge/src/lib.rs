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
//! Feature flags:
//! - `gltf` (default): glTF 2.0 import/export (`io::gltf`).
//! - `rayon` (off): multithreaded kernels. Everything works without it,
//!   including on `wasm32-unknown-unknown`.
//!
//! The library never touches the filesystem: all I/O takes and returns bytes.
#![forbid(unsafe_code)]
#![warn(missing_docs)]
// Mesh kernels index several parallel arrays with one slot number; iterator
// rewrites of those loops are less clear, not faster.
#![allow(clippy::needless_range_loop)]

pub mod attr;
#[cfg(feature = "command")]
pub mod command;
mod handles;
pub(crate) mod hash;
pub mod io;
pub mod math;
pub mod mesh;
pub mod modifiers;
pub mod ops;
mod primitives;
pub mod scene;
pub mod skin;
pub mod trimesh;
pub mod uv;
pub mod weights;

pub use attr::{AttrData, AttrDomain, AttrKind};
pub use handles::{EdgeId, FaceId, HalfEdgeId, VertId};
pub use math::{Aabb, Mat4, Point3, Scalar, Vec3};
pub use mesh::{BuildError, BuildReport, Mesh, Remap, TopologyError, ValidationError};
pub use scene::{Object, Scene};
pub use skin::{Bone, Influence, Skeleton, SkinWeights};
pub use trimesh::TriMesh;

/// Compiles the README example as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
