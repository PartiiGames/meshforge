//! Automatic skin weights and weight transfer: shared machinery (milestone W1).
//!
//! The design is `docs/auto-weights-design.md` (§3). This module holds the
//! building blocks that `auto_weights` (heat diffusion, W2) and
//! `transfer_weights` (inpainting, W3) are built from:
//!
//! - [`TriMeshRef`]: a borrowed triangle-list view, the input type of every
//!   weights entry point (no copy, no half-edge build).
//! - [`weld`]: weld coincident vertices (with a map back to the input) and
//!   split the welded mesh into connected shells.
//! - [`laplacian`]: the robust intrinsic Laplacian of Sharp & Crane 2020
//!   (mollification, tufted cover, intrinsic Delaunay flips, cotan stiffness,
//!   lumped mass). Works on open, non-manifold, sliver-ridden input.
//! - [`bvh`]: a binned-SAH BVH over triangles with ray (any-hit, closest) and
//!   closest-point queries.
//! - [`sparse`] and [`solver`]: a symmetric sparse matrix and the
//!   [`solver::SpdSolver`] trait, with a faer sparse Cholesky backend and a
//!   preconditioned CG fallback for when the factor would be too big.
//! - [`transfer`]: `transfer_weights`, robust transfer by weight inpainting
//!   (Abdrashitov et al. 2023), milestone W3.
//! - [`post`]: top-k accumulation, smoothing, pruning, normalisation and the
//!   `u8` export helpers.
//!
//! Everything here is pure Rust, single-threaded unless the `rayon` feature is
//! on, deterministic, and builds for `wasm32-unknown-unknown`.
//!
//! These submodules are public so that the later milestones, benches and the
//! wasm harness can reach them; their API may still change before 1.0.

// `!(x > 0.0)` is deliberate throughout: it is true for NaN as well.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod api;
pub mod bvh;
pub mod heat;
pub mod laplacian;
pub mod metrics;
pub mod post;
pub mod skeleton_roles;
pub mod solver;
pub mod sparse;
pub mod transfer;
pub mod weld;

use crate::math::{Point3, Vec3};
use crate::skin::SkeletonError;
use crate::trimesh::TriMesh;
use std::fmt;

pub use api::{
    AutoWeightsOptions, CuffCap, InpaintEnergy, JointRole, Method, ShellMethod, ShellReport,
    ShellRole, ShellSelector, SkinnedMeshRef, Smoothing, TransferOptions, WeightsOutput,
    WeightsReport,
};
pub use api::{Locality, PartMode, PartRule, PartSelector, ShoulderStyle};
pub use heat::{auto_weights, auto_weights_with};
pub use post::{joints_to_u8, quantize_u8_255, Influences4, Influences8};
pub use transfer::{
    transfer_weights, transfer_weights_detailed, transfer_weights_prepared, transfer_weights_with,
    TransferSource,
};

/// A borrowed indexed triangle list: the input of every weights entry point.
///
/// Why not [`TriMesh`]: `TriMesh` owns its vectors. Callers of the weights API
/// (character generators, the wasm bindings) already hold positions and indices in their own
/// buffers, often as sub-ranges of a merged mesh, and a
/// 110k-triangle mesh should not be copied just to be read. A borrowed view
/// costs nothing and `TriMeshRef::from(&tri_mesh)` covers the owned case.
#[derive(Clone, Copy, Debug)]
pub struct TriMeshRef<'a> {
    /// Vertex positions.
    pub positions: &'a [Point3],
    /// Optional per-vertex normals, same length as `positions`. When absent,
    /// stages that need normals compute area-weighted ones on the welded mesh.
    pub normals: Option<&'a [Vec3]>,
    /// Triangle vertex indices, 3 per triangle.
    pub indices: &'a [u32],
}

impl<'a> TriMeshRef<'a> {
    /// View of `positions` and a triangle list, without normals.
    pub fn new(positions: &'a [Point3], indices: &'a [u32]) -> Self {
        TriMeshRef {
            positions,
            normals: None,
            indices,
        }
    }

    /// The same view with normals attached.
    pub fn with_normals(self, normals: &'a [Vec3]) -> Self {
        TriMeshRef {
            normals: Some(normals),
            ..self
        }
    }

    /// Number of triangles.
    pub fn num_triangles(&self) -> usize {
        self.indices.len() / 3
    }

    /// Checks the index count and range, normal count and that positions are finite.
    pub fn validate(&self) -> Result<(), WeightsError> {
        if self.indices.len() % 3 != 0 {
            return Err(WeightsError::BadIndexCount(self.indices.len()));
        }
        let n = self.positions.len();
        if let Some(i) = self.indices.iter().position(|&i| i as usize >= n) {
            return Err(WeightsError::IndexOutOfRange {
                triangle: i / 3,
                index: self.indices[i],
            });
        }
        if let Some(v) = self
            .positions
            .iter()
            .position(|p| !p.iter().all(|c| c.is_finite()))
        {
            return Err(WeightsError::NonFinitePosition(v));
        }
        if let Some(nr) = self.normals {
            if nr.len() != n {
                return Err(WeightsError::NormalCount {
                    normals: nr.len(),
                    positions: n,
                });
            }
        }
        Ok(())
    }
}

impl<'a> From<&'a TriMesh> for TriMeshRef<'a> {
    fn from(t: &'a TriMesh) -> Self {
        TriMeshRef {
            positions: &t.positions,
            normals: t.normals.as_deref(),
            indices: &t.indices,
        }
    }
}

/// Largest coordinate (absolute value) of a mesh vertex or joint that
/// [`auto_weights_with`] accepts: the crate-wide
/// [`crate::MAX_COORDINATE`]. Weights are computed in `f32`: beyond about
/// `1.8e19` squared distances overflow and no vertex can be bound, and
/// long before that positions lose their precision.
pub use crate::MAX_COORDINATE;

/// Errors from the weights entry points.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum WeightsError {
    /// The index count is not a multiple of 3.
    BadIndexCount(usize),
    /// A triangle refers to a vertex that does not exist.
    IndexOutOfRange {
        /// Triangle number.
        triangle: usize,
        /// The offending index.
        index: u32,
    },
    /// A position is NaN or infinite.
    NonFinitePosition(usize),
    /// `normals` and `positions` have different lengths.
    NormalCount {
        /// Number of normals.
        normals: usize,
        /// Number of positions.
        positions: usize,
    },
    /// The linear solver failed.
    Solver(solver::SolverError),
    /// The skeleton is invalid (parent order, singular or non-finite bind).
    Skeleton(SkeletonError),
    /// The skeleton has no joint that may receive weight.
    NoDeformingJoints,
    /// `joint_roles` has a different length than the skeleton.
    JointRoleCount {
        /// Roles given.
        roles: usize,
        /// Joints in the skeleton.
        joints: usize,
    },
    /// Source weights have a different length than the source positions.
    WeightCount {
        /// Weight rows given.
        weights: usize,
        /// Source vertices.
        vertices: usize,
    },
    /// A mesh vertex has a coordinate beyond ±[`MAX_COORDINATE`].
    PositionTooLarge(usize),
    /// A joint has a coordinate beyond ±[`MAX_COORDINATE`].
    JointTooLarge(usize),
    /// A weight row refers to a joint the skeleton does not have.
    JointOutOfRange {
        /// Vertex whose row is bad.
        vertex: usize,
        /// The joint index.
        joint: u16,
    },
}

impl fmt::Display for WeightsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WeightsError::BadIndexCount(n) => write!(f, "index count {n} is not a multiple of 3"),
            WeightsError::IndexOutOfRange { triangle, index } => {
                write!(f, "triangle {triangle} uses missing vertex {index}")
            }
            WeightsError::NonFinitePosition(v) => write!(f, "vertex {v} has a non-finite position"),
            WeightsError::NormalCount { normals, positions } => {
                write!(f, "{normals} normals for {positions} positions")
            }
            WeightsError::Solver(e) => write!(f, "solver: {e}"),
            WeightsError::Skeleton(e) => write!(f, "skeleton: {e}"),
            WeightsError::NoDeformingJoints => write!(f, "the skeleton has no deforming joint"),
            WeightsError::JointRoleCount { roles, joints } => {
                write!(f, "{roles} joint roles for {joints} joints")
            }
            WeightsError::WeightCount { weights, vertices } => {
                write!(f, "{weights} weight rows for {vertices} vertices")
            }
            WeightsError::PositionTooLarge(v) => write!(
                f,
                "vertex {v} is more than {MAX_COORDINATE:e} from the origin"
            ),
            WeightsError::JointTooLarge(j) => write!(
                f,
                "joint {j} is more than {MAX_COORDINATE:e} from the origin"
            ),
            WeightsError::JointOutOfRange { vertex, joint } => {
                write!(f, "vertex {vertex} uses missing joint {joint}")
            }
        }
    }
}

impl std::error::Error for WeightsError {}

impl From<SkeletonError> for WeightsError {
    fn from(e: SkeletonError) -> Self {
        WeightsError::Skeleton(e)
    }
}

impl From<solver::SolverError> for WeightsError {
    fn from(e: solver::SolverError) -> Self {
        WeightsError::Solver(e)
    }
}

#[cfg(test)]
pub(crate) mod testmesh;
