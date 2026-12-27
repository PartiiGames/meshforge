//! Taking back a refused edit exactly, without copying the whole mesh.

use crate::attr::AttrData;
use crate::handles::{FaceId, VertId};
use crate::mesh::{HalfEdge, Mesh};

/// A set of vertices, one bit per vertex slot.
pub(crate) struct Marks(Vec<u64>);

impl Marks {
    pub(crate) fn of(mesh: &Mesh, verts: impl Iterator<Item = VertId>) -> Self {
        let mut m = vec![0u64; mesh.v_he.len() / 64 + 1];
        for v in verts {
            m[v.index() / 64] |= 1 << (v.0 % 64);
        }
        Marks(m)
    }

    fn has(&self, v: u32) -> bool {
        self.0[v as usize / 64] >> (v % 64) & 1 == 1
    }

    /// The vertices, lowest first.
    pub(crate) fn list(&self) -> Vec<u32> {
        let n = self.0.iter().map(|x| x.count_ones() as usize).sum();
        let mut l = Vec::with_capacity(n);
        for (i, &x) in self.0.iter().enumerate() {
            let mut x = x;
            while x != 0 {
                l.push(64 * i as u32 + x.trailing_zeros());
                x &= x - 1;
            }
        }
        l
    }
}

/// The mesh around some vertices before an edit that only adds elements,
/// deletes faces ([`Mesh::delete_face`], keeping vertices) and adds faces
/// over those vertices.
pub(crate) struct Rewind {
    /// Slots of vertices, half-edges, faces.
    slots: [usize; 3],
    dead: [u32; 3],
    v_he: Vec<(u32, u32)>,
    f_he: Vec<(FaceId, u32)>,
    /// Half-edges at the vertices, with their corner values by layer.
    at: Vec<u32>,
    he: Vec<HalfEdge>,
    corners: Vec<AttrData>,
    weights: Option<[usize; 3]>,
}

impl Rewind {
    /// `verts`: every vertex the edit adds a face to or takes one from;
    /// `faces`: those it deletes.
    pub(crate) fn new(mesh: &Mesh, verts: &[u32], faces: &[FaceId]) -> Self {
        // Each edge once: at the lower of two given vertices.
        let given = Marks::of(mesh, verts.iter().map(|&v| VertId(v)));
        let mut at: Vec<u32> = Vec::with_capacity(5 * verts.len());
        for &v in verts {
            for h in mesh.vertex_outgoing(VertId(v)) {
                let to = mesh.to_vertex(h).0;
                if to > v || !given.has(to) {
                    at.extend([h.0, h.0 ^ 1]);
                }
            }
        }
        Rewind {
            slots: [mesh.v_he.len(), mesh.he.len(), mesh.f_he.len()],
            dead: [mesh.dead_v, mesh.dead_e, mesh.dead_f],
            v_he: verts.iter().map(|&v| (v, mesh.v_he[v as usize])).collect(),
            f_he: faces.iter().map(|&f| (f, mesh.f_he[f.index()])).collect(),
            he: at.iter().map(|&h| mesh.he[h as usize]).collect(),
            corners: mesh
                .cattrs
                .layers
                .iter()
                .map(|(_, d)| d.gather(&at))
                .collect(),
            at,
            weights: mesh.weights.as_ref().map(|w| w.mark()),
        }
    }

    /// Makes `mesh` what it was.
    pub(crate) fn undo(self, mesh: &mut Mesh) {
        #[cfg(all(test, feature = "command"))]
        UNDONE.set(UNDONE.get() + 1);
        let [nv, ne, nf] = self.slots;
        mesh.v_he.truncate(nv);
        mesh.pos.truncate(nv);
        mesh.he.truncate(ne);
        mesh.f_he.truncate(nf);
        for (layers, n) in [
            (&mut mesh.vattrs, nv),
            (&mut mesh.cattrs, ne),
            (&mut mesh.fattrs, nf),
        ] {
            for (_, d) in &mut layers.layers {
                d.resize(n);
            }
        }
        [mesh.dead_v, mesh.dead_e, mesh.dead_f] = self.dead;
        for (v, h) in self.v_he {
            mesh.v_he[v as usize] = h;
        }
        for (f, h) in self.f_he {
            mesh.f_he[f.index()] = h;
        }
        for (&h, x) in self.at.iter().zip(self.he) {
            mesh.he[h as usize] = x;
        }
        for ((_, d), x) in mesh.cattrs.layers.iter_mut().zip(&self.corners) {
            d.scatter(&self.at, x);
        }
        if let (Some(w), Some(mark)) = (&mut mesh.weights, self.weights) {
            w.rewind(mark);
        }
    }
}

#[cfg(all(test, feature = "command"))]
thread_local! {
    static UNDONE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many edits this thread has taken back.
#[cfg(all(test, feature = "command"))]
pub(crate) fn rewind_undone() -> usize {
    UNDONE.get()
}
