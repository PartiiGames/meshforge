//! Sharp edges: a flag per edge, set by the user (`mark_sharp`, Blender's
//! Mark Sharp) and honoured as hard shading edges by
//! [`crate::ops::shading_normals`], [`crate::ops::corner_normals_with`],
//! weighted normals (with `keep_sharp`) and glTF export.
//!
//! Stored like UV seams ([`Mesh::is_seam`]): the flags follow their edges
//! through edits that keep edge ids, an edge split (loop cut) passes the
//! flag to both halves, [`Mesh::compact`] renumbers it with its edge, and
//! Catmull-Clark subdivision, mirror, array and join carry it. Edges an op
//! creates are not sharp.

use super::Mesh;
use crate::handles::EdgeId;

impl Mesh {
    /// True if edge `e` is a live edge marked sharp.
    pub fn is_sharp(&self, e: EdgeId) -> bool {
        self.sharp.get(e.index()).copied().unwrap_or(false) && self.is_edge_alive(e)
    }

    /// Marks (`true`) or clears (`false`) edge `e` as sharp. Dead or
    /// out-of-range edges are ignored. Returns true if the flag changed.
    pub fn set_sharp(&mut self, e: EdgeId, sharp: bool) -> bool {
        if !self.is_edge_alive(e) || self.is_sharp(e) == sharp {
            return false;
        }
        let i = e.index();
        if sharp {
            if self.sharp.len() <= i {
                let n = self.halfedge_slots() / 2;
                self.sharp.resize(n, false);
            }
            self.sharp[i] = true;
        } else {
            self.sharp[i] = false;
            if !self.sharp.iter().any(|&b| b) {
                self.sharp = Default::default();
            }
        }
        true
    }

    /// Every live sharp edge, in edge order.
    pub fn sharp_edges(&self) -> Vec<EdgeId> {
        self.sharp
            .iter()
            .enumerate()
            .filter(|&(_, &s)| s)
            .map(|(i, _)| EdgeId::new(i as u32))
            .filter(|&e| self.is_edge_alive(e))
            .collect()
    }

    /// Number of live sharp edges.
    pub fn num_sharp(&self) -> usize {
        self.sharp
            .iter()
            .enumerate()
            .filter(|&(i, &s)| s && self.is_edge_alive(EdgeId::new(i as u32)))
            .count()
    }

    /// True if any live edge is marked sharp.
    pub fn has_sharp(&self) -> bool {
        self.num_sharp() > 0
    }

    /// Clears every sharp flag.
    pub fn clear_sharp(&mut self) {
        self.sharp = Default::default();
    }

    /// Raw flag of edge slot `e` (no liveness check), for ops.
    #[inline]
    pub(crate) fn sharp_raw(&self, e: usize) -> bool {
        self.sharp.get(e).copied().unwrap_or(false)
    }

    /// Sets the raw flag of edge slot `e` (grows the store when needed).
    pub(crate) fn set_sharp_raw(&mut self, e: usize, sharp: bool) {
        if e >= self.sharp.len() {
            if !sharp {
                return;
            }
            let n = (self.halfedge_slots() / 2).max(e + 1);
            self.sharp.resize(n, false);
        }
        self.sharp[e] = sharp;
    }

    /// Copies the seam and sharp flags of edge slot `src` onto edge slot
    /// `dst` (only sets; a clear flag leaves `dst` as it is).
    #[inline]
    pub(crate) fn copy_edge_flags(&mut self, src: usize, dst: usize) {
        if self.seam_raw(src) {
            self.set_seam_raw(dst, true);
        }
        if self.sharp_raw(src) {
            self.set_sharp_raw(dst, true);
        }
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
        let mut m = Mesh::cube(1.0);
        let e = edge(&m, 0, 1);
        assert!(m.set_sharp(e, true));
        assert!(!m.set_sharp(e, true));
        assert!(m.is_sharp(e));
        assert!(!m.is_seam(e));
        assert_eq!(m.sharp_edges(), vec![e]);
        assert!(m.set_sharp(e, false));
        assert!(m.sharp.is_empty());
        // Compact renumbers the flag with its edge.
        let e = edge(&m, 2, 3);
        m.set_sharp(e, true);
        m.delete_face(crate::FaceId::new(0), true).unwrap();
        m.compact();
        let s = m.sharp_edges();
        assert_eq!(s.len(), 1);
        let (a, b) = m.edge_vertices(s[0]);
        let p = (m.position(a), m.position(b));
        let c = Mesh::cube(1.0);
        let want = (c.position(VertId::new(2)), c.position(VertId::new(3)));
        assert!(p == want || (p.1, p.0) == want);
    }

    #[test]
    fn subdivide_and_mirror_carry_sharp() {
        let mut m = Mesh::cube(1.0);
        m.set_sharp(edge(&m, 0, 1), true);
        let mut s = m.clone();
        crate::ops::subdivide_catmull_clark(&mut s, 1);
        assert_eq!(s.num_sharp(), 2);
        crate::ops::mirror(
            &mut m,
            &crate::ops::MirrorOptions::new(crate::ops::Axis::X, 0.0),
        );
        assert_eq!(m.num_sharp(), 2);
    }
}
