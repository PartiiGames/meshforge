//! Face and vertex normals.

use crate::attr::{AttrData, AttrDomain, NORMAL};
use crate::math::Vec3;
use crate::mesh::Mesh;

/// Angle-weighted vertex normals by vertex slot (zero for isolated/deleted).
pub fn vertex_normals(mesh: &Mesh) -> Vec<Vec3> {
    mesh.vertex_normals()
}

/// Recomputes angle-weighted vertex normals into the vertex layer `normal`
/// (created if missing).
pub fn recompute_normals(mesh: &mut Mesh) {
    let n = vertex_normals(mesh);
    let _ = mesh.remove_attr(AttrDomain::Vertex, NORMAL);
    mesh.set_attr(AttrDomain::Vertex, NORMAL, AttrData::Vec3(n))
        .expect("one normal per vertex slot");
}
