//! Conversion to GPU-style indexed triangle lists, splitting vertices where
//! corner attributes (UV seams, hard normals) differ.

use super::{Mesh, DEAD, NONE};
use crate::attr::AttrData;
use crate::handles::HalfEdgeId;

/// Indexed triangle list with per-output-vertex provenance.
pub(crate) struct Flat {
    /// Mesh vertex slot of each output vertex.
    pub vert_src: Vec<u32>,
    /// A representative corner (half-edge) of each output vertex, `NONE` for isolated vertices.
    pub corner_src: Vec<u32>,
    /// Triangles over output vertices.
    pub tris: Vec<[u32; 3]>,
    /// Face slot of each triangle.
    #[allow(dead_code)] // read by the glTF exporter
    pub tri_face: Vec<u32>,
    /// Output vertex of each half-edge slot (`NONE` on borders).
    pub corner_out: Vec<u32>,
}

/// Output vertices are emitted in vertex-slot order, so for a mesh without
/// seams in `corner_layers` and without tombstones, output vertex `i` is mesh
/// vertex `i`.
pub(crate) fn flatten(mesh: &Mesh, corner_layers: &[&AttrData]) -> Flat {
    flatten_with(mesh, corner_layers, mesh.triangulate())
}

/// [`flatten`] with the given triangulation (corners of `mesh`).
pub(crate) fn flatten_with(
    mesh: &Mesh,
    corner_layers: &[&AttrData],
    tri: Vec<[HalfEdgeId; 3]>,
) -> Flat {
    let nv = mesh.v_he.len();
    let mut vert_src = Vec::with_capacity(nv);
    let mut corner_src = Vec::with_capacity(nv);
    let mut corner_out = vec![NONE; mesh.he.len()];
    for v in 0..nv {
        let h0 = mesh.v_he[v];
        if h0 == DEAD {
            continue;
        }
        let first = vert_src.len();
        if h0 == NONE {
            vert_src.push(v as u32);
            corner_src.push(NONE);
            continue;
        }
        let mut h = h0;
        loop {
            if mesh.he[h as usize].face != NONE {
                let mut found = NONE;
                for o in first..vert_src.len() {
                    let c = corner_src[o] as usize;
                    if corner_layers.iter().all(|l| l.values_equal(c, h as usize)) {
                        found = o as u32;
                        break;
                    }
                }
                if found == NONE {
                    found = vert_src.len() as u32;
                    vert_src.push(v as u32);
                    corner_src.push(h);
                }
                corner_out[h as usize] = found;
            }
            h = mesh.he[(h ^ 1) as usize].next;
            if h == h0 {
                break;
            }
        }
    }
    let tris = tri
        .iter()
        .map(|t| t.map(|h| corner_out[h.index()]))
        .collect();
    let tri_face = tri.iter().map(|t| mesh.he[t[0].index()].face).collect();
    Flat {
        vert_src,
        corner_src,
        tris,
        tri_face,
        corner_out,
    }
}
