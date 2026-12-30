//! Operand preparation: snapping to the integer grid, triangulation, edge
//! table and supporting planes.

use super::exact::{Plane, COORD_BITS, P3};
use crate::hash::FxBuild;
use crate::mesh::Mesh;
use std::collections::HashMap;

/// One operand as a snapped triangle mesh.
pub(crate) struct Operand<'m> {
    pub mesh: &'m Mesh,
    /// Snapped position per vertex slot (dead slots hold zeros).
    pub pos: Vec<P3>,
    /// Triangles as vertex slots.
    pub tris: Vec<[u32; 3]>,
    /// Corner half-edges of each triangle (for corner attributes).
    pub tri_he: Vec<[u32; 3]>,
    /// First triangle of each face slot (`face_tris[f]..face_tris[f+1]`).
    pub face_tris: Vec<u32>,
    /// Edge ids of each triangle: edge `i` joins corners `i` and `i+1`.
    pub tri_edges: Vec<[u32; 3]>,
    /// The (at most two) triangles of each edge; `u32::MAX` if missing.
    pub edge_tris: Vec<[u32; 2]>,
    pub planes: Vec<Plane>,
}

impl<'m> Operand<'m> {
    pub(crate) fn new(mesh: &'m Mesh, scale: f64, no_thin: bool) -> Operand<'m> {
        let pos: Vec<P3> = mesh
            .positions()
            .iter()
            .enumerate()
            .map(|(v, p)| {
                if mesh.is_vertex_alive(crate::VertId(v as u32)) {
                    p.map(|x| (x as f64 * scale).round() as i64)
                } else {
                    [0; 3]
                }
            })
            .collect();
        let mut tri_he = mesh.triangulate();
        if no_thin {
            mesh.split_thin(&mut tri_he);
        }
        let tri_he: Vec<[u32; 3]> = tri_he.iter().map(|t| t.map(|h| h.0)).collect();
        let tris: Vec<[u32; 3]> = tri_he
            .iter()
            .map(|t| t.map(|h| mesh.from_vertex(crate::HalfEdgeId(h)).0))
            .collect();
        let mut face_tris = vec![0u32; mesh.face_slots() + 1];
        for t in &tri_he {
            let f = mesh.face(crate::HalfEdgeId(t[0])).map_or(u32::MAX, |f| f.0);
            face_tris[f as usize + 1] += 1;
        }
        for f in 0..mesh.face_slots() {
            face_tris[f + 1] += face_tris[f];
        }
        // Edge table over the triangles (mesh edges plus triangulation diagonals).
        let mut emap: HashMap<u64, u32, FxBuild> =
            HashMap::with_capacity_and_hasher(tris.len() * 3 / 2 + 8, Default::default());
        let mut edge_tris: Vec<[u32; 2]> = Vec::with_capacity(tris.len() * 3 / 2 + 8);
        let mut tri_edges = Vec::with_capacity(tris.len());
        for (t, tv) in tris.iter().enumerate() {
            let mut es = [0u32; 3];
            for i in 0..3 {
                let (a, b) = (tv[i], tv[(i + 1) % 3]);
                let key = ((a.min(b) as u64) << 32) | a.max(b) as u64;
                let e = *emap.entry(key).or_insert_with(|| {
                    edge_tris.push([u32::MAX; 2]);
                    (edge_tris.len() - 1) as u32
                });
                let slot = &mut edge_tris[e as usize];
                if slot[0] == u32::MAX {
                    slot[0] = t as u32;
                } else if slot[1] == u32::MAX {
                    slot[1] = t as u32;
                }
                es[i] = e;
            }
            tri_edges.push(es);
        }
        let planes = tris
            .iter()
            .map(|t| {
                Plane::new(
                    &pos[t[0] as usize],
                    &pos[t[1] as usize],
                    &pos[t[2] as usize],
                )
            })
            .collect();
        Operand {
            mesh,
            pos,
            tris,
            tri_he,
            face_tris,
            tri_edges,
            edge_tris,
            planes,
        }
    }

    /// Snapped corners of triangle `t`.
    #[inline]
    pub(crate) fn tri_pts(&self, t: u32) -> [P3; 3] {
        self.tris[t as usize].map(|v| self.pos[v as usize])
    }

    /// The two end vertices of edge `e` as seen from triangle `t`'s edge slot.
    #[inline]
    pub(crate) fn edge_verts(&self, t: u32, i: usize) -> (u32, u32) {
        let tv = self.tris[t as usize];
        (tv[i], tv[(i + 1) % 3])
    }
}

/// The power-of-two scale that maps the largest coordinate magnitude of both
/// meshes into `[-2^COORD_BITS, 2^COORD_BITS]`. A power of two keeps every
/// float32 coordinate with magnitude above `max / 32` exact on the grid.
pub(crate) fn grid_scale(a: &Mesh, b: &Mesh) -> f64 {
    let mut m = 0f32;
    for mesh in [a, b] {
        for v in mesh.vertices() {
            for x in mesh.position(v) {
                m = m.max(x.abs());
            }
        }
    }
    if m <= 0.0 || !m.is_finite() {
        return 1.0;
    }
    // Smallest e with 2^e >= m.
    let mut e = (m as f64).log2().ceil() as i32;
    while 2f64.powi(e) < m as f64 {
        e += 1;
    }
    while e > -1000 && 2f64.powi(e - 1) >= m as f64 {
        e -= 1;
    }
    2f64.powi(COORD_BITS - e)
}

/// Number of triangles [`Operand::new`] makes of `m` (`degree - 2` per
/// face), counted without building anything.
pub(crate) fn tri_count(m: &Mesh) -> usize {
    m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum()
}

/// Number of boundary half-edges (0 for a closed mesh).
pub(crate) fn boundary_halfedges(m: &Mesh) -> usize {
    m.halfedges().filter(|&h| m.is_boundary_halfedge(h)).count()
}
