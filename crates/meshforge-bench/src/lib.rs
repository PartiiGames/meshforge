//! Shared code of the bench-blender tools: the result-mesh file both sides
//! write (`meshfile`), the result-curves file of hair cases (`curvefile`),
//! read by `bench-quality`, and the cases.json hash.

pub mod face_quality;
pub mod meshfile;
pub mod tailfile;
pub mod sha256;
pub mod curvefile;
pub mod pbr;
pub mod anim_quality;
pub mod fur;
