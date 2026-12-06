//! Marked UV seams: a flag per edge, set by the user (`mark_seam`) and
//! honoured as hard cuts by [`crate::uv::unwrap`] in every chart mode.
//!
//! Seams follow their edges through edits that keep edge ids. An edge split
//! (loop cut) passes the flag to both halves, [`Mesh::compact`] renumbers it
//! with its edge, and Catmull-Clark subdivision gives it to both child
//! edges. Edges an op creates are not seams.

use super::Mesh;
use crate::handles::EdgeId;

impl Mesh {
    /// True if edge `e` is a live, marked seam.
    pub fn is_seam(&self, e: EdgeId) -> bool {
        self.seams.get(e.index()).copied().unwrap_or(false) && self.is_edge_alive(e)
    }

    /// Marks (`true`) or clears (`false`) the seam on edge `e`. Dead or
    /// out-of-range edges are ignored. Returns true if the flag changed.
    pub fn set_seam(&mut self, e: EdgeId, seam: bool) -> bool {
        if !self.is_edge_alive(e) || self.is_seam(e) == seam {
            return false;
        }
        let i = e.index();
        if seam {
            if self.seams.len() <= i {
                self.seams.resize(self.halfedge_slots() / 2, false);
            }
            self.seams[i] = true;
        } else {
            self.seams[i] = false;
            if !self.seams.iter().any(|&b| b) {
                self.seams = Vec::new();
            }
        }
        true
    }

    /// Every live marked seam edge, in edge order.
    pub fn seam_edges(&self) -> Vec<EdgeId> {
        self.seams
            .iter()
            .enumerate()
            .filter(|&(_, &s)| s)
            .map(|(i, _)| EdgeId::new(i as u32))
            .filter(|&e| self.is_edge_alive(e))
            .collect()
    }

    /// Number of live marked seam edges.
    pub fn num_seams(&self) -> usize {
        self.seams
            .iter()
            .enumerate()
            .filter(|&(i, &s)| s && self.is_edge_alive(EdgeId::new(i as u32)))
            .count()
    }

    /// True if any live edge is a marked seam.
    pub fn has_seams(&self) -> bool {
        self.num_seams() > 0
    }

    /// Clears every seam.
    pub fn clear_seams(&mut self) {
        self.seams = Vec::new();
    }

    /// Raw flag of edge slot `e` (no liveness check), for ops.
    #[inline]
    pub(crate) fn seam_raw(&self, e: usize) -> bool {
        self.seams.get(e).copied().unwrap_or(false)
    }

    /// Sets the raw flag of edge slot `e` (grows the store when needed).
    pub(crate) fn set_seam_raw(&mut self, e: usize, seam: bool) {
        if e >= self.seams.len() {
            if !seam {
                return;
            }
            self.seams
                .resize((self.halfedge_slots() / 2).max(e + 1), false);
        }
        self.seams[e] = seam;
    }
}

#[cfg(test)]
mod tests {
    use crate::handles::{EdgeId, VertId};
    use crate::Mesh;

    fn edge(m: &Mesh, a: u32, b: u32) -> EdgeId {
        m.find_halfedge(VertId::new(a), VertId::new(b))
            .expect("edge")
            .edge()
    }

    #[test]
    fn mark_clear_and_compact() {
        let mut m = Mesh::grid(2, 2, 1.0, 1.0);
        let e = edge(&m, 1, 4);
        assert!(!m.is_seam(e));
        assert!(m.set_seam(e, true));
        assert!(!m.set_seam(e, true));
        assert!(m.is_seam(e));
        assert_eq!(m.seam_edges(), vec![e]);
        let (a, b) = m.edge_vertices(e);
        // Delete a face so compact renumbers edges; the seam follows.
        let f = m.faces().next().expect("face");
        m.delete_face(f, true).expect("delete");
        let r = m.compact();
        let (a2, b2) = (r.vertex(a).expect("a"), r.vertex(b).expect("b"));
        let e2 = m.find_halfedge(a2, b2).expect("edge").edge();
        assert!(m.is_seam(e2));
        assert_eq!(m.num_seams(), 1);
        assert!(m.set_seam(e2, false));
        assert!(m.seams.is_empty());
    }

    #[test]
    fn subdivide_keeps_seams() {
        let mut m = Mesh::cube(1.0);
        let e = m.edges().next().expect("edge");
        m.set_seam(e, true);
        crate::ops::subdivide_catmull_clark(&mut m, 1);
        assert_eq!(m.num_seams(), 2);
        // Every seam is one half of the original edge: they share a vertex.
        let s = m.seam_edges();
        let (a, b) = m.edge_vertices(s[0]);
        let (c, d) = m.edge_vertices(s[1]);
        assert!(a == c || a == d || b == c || b == d);
    }
}
