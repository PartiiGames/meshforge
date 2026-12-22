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
                let n = self.halfedge_slots() / 2;
                self.seams.resize(n, false);
            }
            self.seams[i] = true;
        } else {
            self.seams[i] = false;
            if !self.seams.iter().any(|&b| b) {
                self.seams = Default::default();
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
        self.seams = Default::default();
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
            let n = (self.halfedge_slots() / 2).max(e + 1);
            self.seams.resize(n, false);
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

    #[test]
    fn mirror_and_join_keep_seams() {
        use crate::ops::{join_meshes, mirror, Axis, MirrorOptions};
        // A grid in x >= 0 with one seam not on the plane: the mirror half
        // gets the mirrored seam.
        let mut m = Mesh::grid(4, 2, 2.0, 1.0);
        let shift: Vec<_> = m.vertices().collect();
        for v in shift {
            let p = m.position(v);
            m.set_position(v, [p[0] + 1.0, p[1], p[2]]);
        }
        let e = m
            .edges()
            .find(|&e| {
                let (a, b) = m.edge_vertices(e);
                (m.position(a)[0] - 1.5).abs() < 1e-6 && (m.position(b)[0] - 1.5).abs() < 1e-6
            })
            .expect("edge at x = 1.5");
        m.set_seam(e, true);
        mirror(&mut m, &MirrorOptions::new(Axis::X, 1e-4));
        assert_eq!(m.num_seams(), 2);
        let mirrored = m.seam_edges().into_iter().any(|e| {
            let (a, b) = m.edge_vertices(e);
            (m.position(a)[0] + 1.5).abs() < 1e-6 && (m.position(b)[0] + 1.5).abs() < 1e-6
        });
        assert!(mirrored);
        // Join: each part's seams land on its own edges.
        let mut c = Mesh::cube(1.0);
        let ce = c.edges().nth(3).unwrap();
        c.set_seam(ce, true);
        let j = join_meshes(&[&m, &c]).unwrap();
        assert_eq!(j.num_seams(), 3);
    }
}
