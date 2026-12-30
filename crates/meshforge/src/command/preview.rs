//! Flat render buffers for previews (three.js `BufferGeometry`), built
//! straight from the half-edge mesh without JSON.

use crate::attr::{AttrDomain, UV0};
use crate::{Mesh, MeshView};

/// Triangle buffers for one object.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreviewBuffers {
    /// `x, y, z` per render vertex.
    pub positions: Vec<f32>,
    /// `x, y, z` unit normal per render vertex.
    pub normals: Vec<f32>,
    /// `u, v` per render vertex (flat mode, when the mesh has `uv0`).
    pub uvs: Option<Vec<f32>>,
    /// Three render-vertex indices per triangle, CCW = front.
    pub indices: Vec<u32>,
    /// Face id of each triangle (for selection highlighting and picking).
    pub tri_faces: Vec<u32>,
}

/// Builds render buffers.
///
/// * `flat = true`: every triangle corner is its own render vertex with the
///   face normal (faceted look, exact per-face colouring, UVs from `uv0`).
///   Indices are `0..3*triangles`.
/// * `flat = false`: one render vertex per vertex slot with angle-weighted
///   smooth normals (deleted slots stay as unused entries). No UVs.
pub fn preview_buffers(mesh: &Mesh, flat: bool) -> PreviewBuffers {
    preview_buffers_view(MeshView::of(mesh), flat)
}

/// [`preview_buffers`] of a mesh view (e.g. an evaluated modifier stack's
/// [`crate::modifiers::EvaluationView::mesh_view`]): the same buffers as
/// `preview_buffers` of the mesh the view stands for, built without it.
pub fn preview_buffers_view(view: MeshView<'_>, flat: bool) -> PreviewBuffers {
    let _rule = crate::mesh::triangles::Rule::Today.enter();
    let mesh = view.topology();
    let tris = view.triangulate();
    let tri_faces: Vec<u32> = tris
        .iter()
        .map(|t| mesh.face(t[0]).map_or(u32::MAX, |f| f.raw()))
        .collect();
    let pos = view.positions();
    if flat {
        let fnorm = view.face_normals();
        let uv = mesh.attr(AttrDomain::Corner, UV0).and_then(|a| a.as_vec2());
        let n = tris.len() * 3;
        let mut positions = Vec::with_capacity(n * 3);
        let mut normals = Vec::with_capacity(n * 3);
        let mut uvs = uv.map(|_| Vec::with_capacity(n * 2));
        for (t, &f) in tris.iter().zip(&tri_faces) {
            let fnrm = fnorm.get(f as usize).copied().unwrap_or([0.0; 3]);
            for &h in t {
                positions.extend_from_slice(&pos[mesh.from_vertex(h).index()]);
                normals.extend_from_slice(&fnrm);
                if let (Some(out), Some(l)) = (uvs.as_mut(), uv) {
                    out.extend_from_slice(&l[h.index()]);
                }
            }
        }
        PreviewBuffers {
            positions,
            normals,
            uvs,
            indices: (0..n as u32).collect(),
            tri_faces,
        }
    } else {
        let vn = view.vertex_normals();
        PreviewBuffers {
            positions: pos.iter().flatten().copied().collect(),
            normals: vn.iter().flatten().copied().collect(),
            uvs: None,
            indices: tris
                .iter()
                .flat_map(|t| t.map(|h| mesh.from_vertex(h).raw()))
                .collect(),
            tri_faces,
        }
    }
}
