//! [`MeshView`]: a mesh's topology with positions held elsewhere.

use super::Mesh;
use crate::handles::HalfEdgeId;
use crate::math::{Aabb, Point3, Vec3};

/// A mesh's topology (and its layers) with positions from another buffer:
/// what a mesh would be if `topology()` had `positions()` as its own, read
/// without building that mesh. Every query here gives the same bits as the
/// same query on such a mesh (see [`MeshView::to_mesh`]).
///
/// A view only borrows: it lives as long as the mesh and the positions it
/// was made from, and the borrow checker keeps both unchanged meanwhile.
/// Get one from [`MeshView::new`], [`MeshView::of`] or, with the
/// `modifiers` feature, `EvaluationView::mesh_view`.
#[derive(Clone, Copy, Debug)]
pub struct MeshView<'a> {
    mesh: &'a Mesh,
    pos: &'a [Point3],
}

impl<'a> MeshView<'a> {
    /// `mesh`'s topology with positions `pos`, one per vertex slot
    /// ([`Mesh::vertex_slots`]); `None` if the lengths differ.
    pub fn new(mesh: &'a Mesh, pos: &'a [Point3]) -> Option<Self> {
        (pos.len() == mesh.pos.len()).then_some(MeshView { mesh, pos })
    }

    /// `mesh` as it is.
    pub fn of(mesh: &'a Mesh) -> Self {
        MeshView {
            mesh,
            pos: &mesh.pos,
        }
    }

    /// The mesh whose topology, layers and weights the view has. Its own
    /// positions are not the view's: read [`positions`](Self::positions).
    pub fn topology(&self) -> &'a Mesh {
        self.mesh
    }

    /// Positions by vertex slot.
    pub fn positions(&self) -> &'a [Point3] {
        self.pos
    }

    /// Live vertices.
    pub fn num_vertices(&self) -> usize {
        self.mesh.num_vertices()
    }

    /// Live edges.
    pub fn num_edges(&self) -> usize {
        self.mesh.num_edges()
    }

    /// Live faces.
    pub fn num_faces(&self) -> usize {
        self.mesh.num_faces()
    }

    /// [`Mesh::bounding_box`] of the view.
    pub fn bounding_box(&self) -> Option<Aabb> {
        Aabb::from_points(self.mesh.vertices().map(|v| self.pos[v.index()]))
    }

    /// [`Mesh::face_normals`] of the view.
    pub fn face_normals(&self) -> Vec<Vec3> {
        self.mesh.face_normals_at(self.pos)
    }

    /// [`Mesh::vertex_normals`] of the view.
    pub fn vertex_normals(&self) -> Vec<Vec3> {
        crate::ops::vertex_normals_at(self.mesh, self.pos)
    }

    /// [`Mesh::triangulate`] of the view.
    pub fn triangulate(&self) -> Vec<[HalfEdgeId; 3]> {
        self.mesh.triangulate_at(self.pos)
    }

    /// [`Mesh::to_triangles`] of the view.
    pub fn to_triangles(&self) -> Vec<[u32; 3]> {
        self.triangulate()
            .iter()
            .map(|t| t.map(|h| self.mesh.he[h.index()].from))
            .collect()
    }

    /// The view as a mesh of its own: `topology()` with `positions()`
    /// (every layer of `topology()` kept).
    pub fn to_mesh(&self) -> Mesh {
        let mut m = self.mesh.clone();
        m.pos.copy_from_slice(self.pos);
        m
    }
}
