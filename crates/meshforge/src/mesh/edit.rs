//! Low-level incremental editing: the primitives edit ops are built from.
//!
//! * [`Mesh::add_vertex`], [`Mesh::add_face`] (manifold-preserving insertion),
//! * [`Mesh::delete_face`] (tombstones; never renumbers),
//! * [`Mesh::compact`] (drops tombstones, renumbers, returns a [`Remap`]).
//!
//! Every element added appends a slot to each attribute layer of its domain
//! (zero-filled) and to the skin weights (no influences), so layers stay in
//! sync automatically.

use super::{HalfEdge, Mesh, DEAD, NONE};
use crate::handles::{FaceId, HalfEdgeId, VertId};
use crate::math::Point3;
use std::fmt;

/// Why an incremental topology edit was refused. The mesh is unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TopologyError {
    /// A face needs at least 3 vertices.
    TooFewVertices,
    /// A handle refers to a deleted or out-of-range element.
    DeadElement,
    /// The same vertex appears twice in the face.
    RepeatedVertex(VertId),
    /// The vertex is surrounded by faces, so a new face cannot attach there.
    NonManifoldVertex(VertId),
    /// The directed edge already has a face on that side.
    NonManifoldEdge(VertId, VertId),
    /// Boundary half-edges around the vertex could not be reordered to make room.
    PatchRelinkFailed(VertId),
}

impl fmt::Display for TopologyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TopologyError::TooFewVertices => write!(f, "a face needs at least 3 vertices"),
            TopologyError::DeadElement => write!(f, "handle refers to a deleted element"),
            TopologyError::RepeatedVertex(v) => write!(f, "vertex {} repeated in face", v.0),
            TopologyError::NonManifoldVertex(v) => write!(f, "vertex {} is interior", v.0),
            TopologyError::NonManifoldEdge(a, b) => {
                write!(f, "edge {}->{} already has a face", a.0, b.0)
            }
            TopologyError::PatchRelinkFailed(v) => {
                write!(f, "cannot relink boundary at vertex {}", v.0)
            }
        }
    }
}
impl std::error::Error for TopologyError {}

/// Old-slot -> new-slot maps produced by [`Mesh::compact`] (`u32::MAX` = deleted).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Remap {
    /// Vertex map.
    pub vertices: Vec<u32>,
    /// Half-edge map (edge `e` -> `e'` maps `2e+s` -> `2e'+s`).
    pub halfedges: Vec<u32>,
    /// Face map.
    pub faces: Vec<u32>,
}

impl Remap {
    /// New handle of vertex `v`, `None` if it was deleted.
    pub fn vertex(&self, v: VertId) -> Option<VertId> {
        self.vertices
            .get(v.index())
            .filter(|&&x| x != NONE)
            .map(|&x| VertId(x))
    }
    /// New handle of half-edge `h`.
    pub fn halfedge(&self, h: HalfEdgeId) -> Option<HalfEdgeId> {
        self.halfedges
            .get(h.index())
            .filter(|&&x| x != NONE)
            .map(|&x| HalfEdgeId(x))
    }
    /// New handle of face `f`.
    pub fn face(&self, f: FaceId) -> Option<FaceId> {
        self.faces
            .get(f.index())
            .filter(|&&x| x != NONE)
            .map(|&x| FaceId(x))
    }
}

impl Mesh {
    /// Appends an isolated vertex.
    pub fn add_vertex(&mut self, p: Point3) -> VertId {
        let v = self.v_he.len() as u32;
        self.v_he.push(NONE);
        self.pos.push(p);
        self.vattrs.push_default();
        if let Some(w) = &mut self.weights {
            w.resize(v as usize + 1);
        }
        VertId(v)
    }

    /// Makes room for `nv` more vertices, `ne` more edges and `nf` more
    /// faces (positions, connectivity and attribute layers) before an op
    /// appends a known number of elements. An array that is too small grows
    /// once, by the larger of the need and 1/8 of its length: amortised
    /// (repeated small edits on the same mesh reallocate rarely), without
    /// doubling a multi-MiB array (a doubled array above the allocator's
    /// mmap threshold is a fresh mapping whose pages all fault in).
    pub(crate) fn reserve_grow(&mut self, nv: usize, ne: usize, nf: usize) {
        grow(&mut self.v_he, nv);
        grow(&mut self.pos, nv);
        self.vattrs.reserve_grow(nv);
        grow(&mut self.he, 2 * ne);
        self.cattrs.reserve_grow(2 * ne);
        grow(&mut self.f_he, nf);
        self.fattrs.reserve_grow(nf);
    }

    /// Appends a new edge `a -> b` with both halves on the boundary and
    /// unlinked (`next`/`prev` = NONE). Caller must link it. Returns `a -> b`.
    pub(crate) fn new_edge(&mut self, a: u32, b: u32) -> u32 {
        let he = self.he.make_mut();
        let h = he.len() as u32;
        he.push(HalfEdge {
            from: a,
            next: NONE,
            prev: NONE,
            face: NONE,
        });
        he.push(HalfEdge {
            from: b,
            next: NONE,
            prev: NONE,
            face: NONE,
        });
        self.cattrs.push_default();
        self.cattrs.push_default();
        h
    }

    #[inline]
    pub(crate) fn link(&mut self, h: u32, n: u32) {
        // One copy-on-write check for both writes.
        let he = self.he.make_mut();
        he[h as usize].next = n;
        he[n as usize].prev = h;
    }

    /// Makes `v_he[v]` a boundary half-edge if `v` has one.
    pub(crate) fn adjust_outgoing(&mut self, v: u32) {
        let h0 = self.v_he[v as usize];
        if h0 >= DEAD {
            return;
        }
        let mut h = h0;
        loop {
            if self.he[h as usize].face == NONE {
                self.v_he[v as usize] = h;
                return;
            }
            h = self.he[(h ^ 1) as usize].next;
            if h == h0 {
                return;
            }
        }
    }

    /// Adds a face over existing vertices (counter-clockwise order), creating
    /// missing edges. Refuses edits that would make the mesh non-manifold;
    /// the mesh is then unchanged.
    pub fn add_face(&mut self, verts: &[VertId]) -> Result<FaceId, TopologyError> {
        let n = verts.len();
        if n < 3 {
            return Err(TopologyError::TooFewVertices);
        }
        // The first place a vertex repeats (n if none). Short loops scan
        // directly; long ones (an n-gon of thousands, e.g. after a
        // dissolve) sort a copy, so the check stays O(n log n).
        let first_repeat = if n <= 32 {
            (0..n)
                .find(|&i| verts[..i].contains(&verts[i]))
                .unwrap_or(n)
        } else {
            let mut by_vert: Vec<(u32, u32)> = verts
                .iter()
                .enumerate()
                .map(|(i, v)| (v.0, i as u32))
                .collect();
            by_vert.sort_unstable();
            by_vert
                .windows(2)
                .filter(|w| w[0].0 == w[1].0)
                .map(|w| w[1].1 as usize)
                .min()
                .unwrap_or(n)
        };
        for (i, &v) in verts.iter().enumerate() {
            if !self.is_vertex_alive(v) {
                return Err(TopologyError::DeadElement);
            }
            if i == first_repeat {
                return Err(TopologyError::RepeatedVertex(v));
            }
        }
        let mut hs: Vec<u32> = vec![NONE; n];
        for i in 0..n {
            let (a, b) = (verts[i], verts[(i + 1) % n]);
            if !self.is_boundary_vertex(a) {
                return Err(TopologyError::NonManifoldVertex(a));
            }
            if let Some(h) = self.find_halfedge(a, b) {
                if !self.is_boundary_halfedge(h) {
                    return Err(TopologyError::NonManifoldEdge(a, b));
                }
                hs[i] = h.0;
            }
        }

        // Where two consecutive face edges already exist but are not yet
        // consecutive in their boundary loop, the boundary chain between them
        // (the "patch": fans X..Y of the vertex) must move into another gap of
        // the same vertex. Walking the rotation forward from `inner_next`, the
        // first boundary gap found is the end of inner_next's own fan. If that
        // gap is `inner_prev`, both edges bound the same fan and the face would
        // close it while other fans still touch the vertex: refuse.
        // All searches run before any mutation (each only reads pointers at
        // its own vertex), so a refusal leaves the mesh untouched.
        let mut relinks: Vec<[u32; 6]> = Vec::new();
        for i in 0..n {
            let ii = (i + 1) % n;
            let (inner_prev, inner_next) = (hs[i], hs[ii]);
            if inner_prev == NONE
                || inner_next == NONE
                || self.he[inner_prev as usize].next == inner_next
            {
                continue;
            }
            let outer_prev = inner_next ^ 1;
            let mut boundary_prev = outer_prev;
            let mut steps = 0usize;
            loop {
                boundary_prev = self.he[boundary_prev as usize].next ^ 1;
                steps += 1;
                if boundary_prev == outer_prev || steps > self.he.len() {
                    return Err(TopologyError::PatchRelinkFailed(verts[ii]));
                }
                if self.he[boundary_prev as usize].face == NONE {
                    break;
                }
            }
            if boundary_prev == inner_prev {
                return Err(TopologyError::NonManifoldVertex(verts[ii]));
            }
            let boundary_next = self.he[boundary_prev as usize].next;
            let patch_start = self.he[inner_prev as usize].next;
            let patch_end = self.he[inner_next as usize].prev;
            relinks.push([
                boundary_prev,
                patch_start,
                patch_end,
                boundary_next,
                inner_prev,
                inner_next,
            ]);
        }
        for [bp, ps, pe, bn, ip, inx] in relinks {
            self.link(bp, ps);
            self.link(pe, bn);
            self.link(ip, inx);
        }

        let mut is_new: Vec<bool> = vec![false; n];
        for i in 0..n {
            if hs[i] == NONE {
                hs[i] = self.new_edge(verts[i].0, verts[(i + 1) % n].0);
                is_new[i] = true;
            }
        }
        let f = self.f_he.len() as u32;
        self.f_he.push(hs[0]);
        self.fattrs.push_default();
        let he = self.he.make_mut();
        for &h in &hs {
            he[h as usize].face = f;
        }

        let mut links: Vec<(u32, u32)> = Vec::with_capacity(3 * n);
        for i in 0..n {
            let ii = (i + 1) % n;
            let v = verts[ii].0 as usize;
            let (inner_prev, inner_next) = (hs[i], hs[ii]);
            let outer_prev = inner_next ^ 1;
            let outer_next = inner_prev ^ 1;
            match (is_new[i], is_new[ii]) {
                (true, false) => {
                    let p = self.he[inner_next as usize].prev;
                    links.push((p, outer_next));
                    self.v_he[v] = outer_next;
                }
                (false, true) => {
                    let q = self.he[inner_prev as usize].next;
                    links.push((outer_prev, q));
                    self.v_he[v] = q;
                }
                (true, true) => {
                    if self.v_he[v] == NONE {
                        links.push((outer_prev, outer_next));
                        self.v_he[v] = outer_next;
                    } else {
                        let bn = self.v_he[v];
                        let bp = self.he[bn as usize].prev;
                        links.push((bp, outer_next));
                        links.push((outer_prev, bn));
                    }
                }
                (false, false) => {}
            }
            links.push((inner_prev, inner_next));
        }
        let he = self.he.make_mut();
        for (h, nx) in links {
            he[h as usize].next = nx;
            he[nx as usize].prev = h;
        }
        for &v in verts {
            self.adjust_outgoing(v.0);
        }
        Ok(FaceId(f))
    }

    /// Deletes face `f`. Edges left without any face are deleted too, and if
    /// `delete_isolated_vertices` is set, so are vertices left without edges.
    /// Deleted slots become tombstones; no other handle changes.
    pub fn delete_face(
        &mut self,
        f: FaceId,
        delete_isolated_vertices: bool,
    ) -> Result<(), TopologyError> {
        if !self.is_face_alive(f) {
            return Err(TopologyError::DeadElement);
        }
        let hs: Vec<u32> = self.face_halfedges(f).map(|h| h.0).collect();
        let vs: Vec<u32> = hs.iter().map(|&h| self.he[h as usize].from).collect();
        for &h in &hs {
            self.he[h as usize].face = NONE;
        }
        for &h in &hs {
            let t = h ^ 1;
            if self.he[t as usize].face != NONE {
                continue;
            }
            let (a, b) = (self.he[h as usize].from, self.he[t as usize].from);
            let (hn, hp) = (self.he[h as usize].next, self.he[h as usize].prev);
            let (tn, tp) = (self.he[t as usize].next, self.he[t as usize].prev);
            // At a: ... hp -> h ... t -> tn ...  becomes hp -> tn.
            if tn == h {
                self.v_he[a as usize] = NONE;
            } else {
                self.link(hp, tn);
                if self.v_he[a as usize] == h {
                    self.v_he[a as usize] = tn;
                }
            }
            // At b: ... tp -> t ... h -> hn ...  becomes tp -> hn.
            if hn == t {
                self.v_he[b as usize] = NONE;
            } else {
                self.link(tp, hn);
                if self.v_he[b as usize] == t {
                    self.v_he[b as usize] = hn;
                }
            }
            for x in [h, t] {
                let e = &mut self.he[x as usize];
                e.from = DEAD;
                e.next = NONE;
                e.prev = NONE;
            }
            self.dead_e += 1;
        }
        self.f_he[f.index()] = DEAD;
        self.dead_f += 1;
        for &v in &vs {
            if self.v_he[v as usize] == NONE {
                if delete_isolated_vertices {
                    self.v_he[v as usize] = DEAD;
                    self.dead_v += 1;
                }
            } else {
                self.adjust_outgoing(v);
            }
        }
        Ok(())
    }

    /// Deletes an isolated vertex.
    pub fn delete_isolated_vertex(&mut self, v: VertId) -> Result<(), TopologyError> {
        if !self.is_vertex_alive(v) || self.v_he[v.index()] != NONE {
            return Err(TopologyError::DeadElement);
        }
        self.v_he[v.index()] = DEAD;
        self.dead_v += 1;
        Ok(())
    }

    /// Removes all tombstones, renumbering live elements in slot order
    /// (relative order is preserved). Attribute layers and skin weights are
    /// compacted alongside. Invalidates all handles: translate them with the
    /// returned [`Remap`].
    pub fn compact(&mut self) -> Remap {
        let mut vmap = vec![NONE; self.v_he.len()];
        let mut vsrc = Vec::with_capacity(self.num_vertices());
        for (i, &h) in self.v_he.iter().enumerate() {
            if h != DEAD {
                vmap[i] = vsrc.len() as u32;
                vsrc.push(i as u32);
            }
        }
        let mut hmap = vec![NONE; self.he.len()];
        let mut hsrc = Vec::with_capacity(self.num_halfedges());
        for e in 0..self.he.len() / 2 {
            if self.he[2 * e].from != DEAD {
                let ne = hsrc.len() as u32;
                hmap[2 * e] = ne;
                hmap[2 * e + 1] = ne + 1;
                hsrc.push(2 * e as u32);
                hsrc.push(2 * e as u32 + 1);
            }
        }
        let mut fmap = vec![NONE; self.f_he.len()];
        let mut fsrc = Vec::with_capacity(self.num_faces());
        for (i, &h) in self.f_he.iter().enumerate() {
            if h != DEAD {
                fmap[i] = fsrc.len() as u32;
                fsrc.push(i as u32);
            }
        }
        let he: Vec<HalfEdge> = hsrc
            .iter()
            .map(|&h| {
                let x = self.he[h as usize];
                HalfEdge {
                    from: vmap[x.from as usize],
                    next: hmap[x.next as usize],
                    prev: hmap[x.prev as usize],
                    face: if x.face == NONE {
                        NONE
                    } else {
                        fmap[x.face as usize]
                    },
                }
            })
            .collect();
        let v_he: Vec<u32> = vsrc
            .iter()
            .map(|&v| {
                let h = self.v_he[v as usize];
                if h == NONE {
                    NONE
                } else {
                    hmap[h as usize]
                }
            })
            .collect();
        let pos: Vec<Point3> = vsrc.iter().map(|&v| self.pos[v as usize]).collect();
        let f_he: Vec<u32> = fsrc
            .iter()
            .map(|&f| hmap[self.f_he[f as usize] as usize])
            .collect();
        self.vattrs.gather(&vsrc);
        self.cattrs.gather(&hsrc);
        self.fattrs.gather(&fsrc);
        if let Some(w) = &mut self.weights {
            *w = w.gather(&vsrc).into();
        }
        if !self.seams.is_empty() {
            let seams: Vec<bool> = hsrc
                .iter()
                .step_by(2)
                .map(|&h| self.seam_raw(h as usize / 2))
                .collect();
            self.seams = if seams.iter().any(|&b| b) {
                seams.into()
            } else {
                Default::default()
            };
        }
        if !self.sharp.is_empty() {
            let sharp: Vec<bool> = hsrc
                .iter()
                .step_by(2)
                .map(|&h| self.sharp_raw(h as usize / 2))
                .collect();
            self.sharp = if sharp.iter().any(|&b| b) {
                sharp.into()
            } else {
                Default::default()
            };
        }
        self.he = he.into();
        self.v_he = v_he.into();
        self.pos = pos;
        self.f_he = f_he.into();
        self.dead_v = 0;
        self.dead_e = 0;
        self.dead_f = 0;
        Remap {
            vertices: vmap,
            halfedges: hmap,
            faces: fmap,
        }
    }
}

/// Room for `extra` more values in `v`: if short, grow by the larger of
/// `extra` and 1/8 of the length (see [`Mesh::reserve_grow`]).
pub(crate) fn grow<T>(v: &mut Vec<T>, extra: usize) {
    if v.capacity() - v.len() < extra {
        v.reserve_exact(extra.max(v.len() / 8));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid_verts(m: &mut Mesh, n: usize) -> Vec<VertId> {
        let mut v = Vec::new();
        for j in 0..=n {
            for i in 0..=n {
                v.push(m.add_vertex([i as f32, j as f32, 0.0]));
            }
        }
        v
    }

    #[test]
    fn incremental_grid_any_order() {
        let n = 4;
        // Add quads in a scattered order to exercise patch relinking.
        let mut order: Vec<usize> = (0..n * n).collect();
        order.sort_by_key(|&k| (k * 7) % (n * n));
        let mut m = Mesh::new();
        let v = grid_verts(&mut m, n);
        for &k in &order {
            let (i, j) = (k % n, k / n);
            let a = v[j * (n + 1) + i];
            let b = v[j * (n + 1) + i + 1];
            let c = v[(j + 1) * (n + 1) + i + 1];
            let d = v[(j + 1) * (n + 1) + i];
            m.add_face(&[a, b, c, d]).unwrap();
            m.validate().unwrap();
        }
        assert_eq!(m.num_faces(), n * n);
        assert_eq!(m.euler_characteristic(), 1);
    }

    #[test]
    fn refuses_nonmanifold() {
        let mut m = Mesh::new();
        let v: Vec<VertId> = (0..5)
            .map(|i| m.add_vertex([i as f32, (i * i) as f32, 0.0]))
            .collect();
        m.add_face(&[v[0], v[1], v[2]]).unwrap();
        assert_eq!(
            m.add_face(&[v[0], v[1], v[3]]),
            Err(TopologyError::NonManifoldEdge(v[0], v[1]))
        );
        assert_eq!(
            m.add_face(&[v[0], v[0], v[3]]),
            Err(TopologyError::RepeatedVertex(v[0]))
        );
        assert_eq!(
            m.add_face(&[v[0], v[1]]),
            Err(TopologyError::TooFewVertices)
        );
        m.validate().unwrap();
    }

    #[test]
    fn long_loops_report_the_first_repeat_and_dead_vertices_in_order() {
        // Loops over 32 corners take the sorted check: the same error as
        // the direct scan (the first corner whose vertex came earlier, a
        // dead vertex before it wins), and the mesh is unchanged.
        let mut m = Mesh::new();
        let v: Vec<VertId> = (0..100)
            .map(|i| {
                let t = i as f32 * 0.0628;
                m.add_vertex([t.cos(), t.sin(), 0.0])
            })
            .collect();
        let mut l: Vec<VertId> = v[..60].to_vec();
        l[50] = v[7];
        l[40] = v[9];
        assert_eq!(m.add_face(&l), Err(TopologyError::RepeatedVertex(v[9])));
        m.delete_isolated_vertex(v[30]).unwrap();
        l[20] = v[30];
        assert_eq!(m.add_face(&l), Err(TopologyError::DeadElement));
        assert_eq!(m.num_faces(), 0);
        let ok: Vec<VertId> = v[31..100].to_vec();
        m.add_face(&ok).unwrap();
        m.validate().unwrap();
    }

    #[test]
    fn refuses_closing_fan_at_shared_vertex() {
        // Found by proptest: the last quad would close a disk around vertex 13
        // while another fan still touches it.
        let mut m = Mesh::new();
        let v: Vec<VertId> = (0..16)
            .map(|i| m.add_vertex([(i % 4) as f32, (i / 4) as f32, 0.0]))
            .collect();
        for f in [
            &[4, 13, 5][..],
            &[4, 6, 7, 13],
            &[8, 0, 1],
            &[2, 0, 3],
            &[8, 1, 2],
            &[2, 10, 4],
            &[9, 5, 0],
            &[3, 9, 13, 1],
        ] {
            let vs: Vec<VertId> = f.iter().map(|&i| v[i]).collect();
            m.add_face(&vs).unwrap();
            m.validate().unwrap();
        }
        let before = m.clone();
        let r = m.add_face(&[v[13], v[9], v[10], v[1]]);
        assert_eq!(r, Err(TopologyError::NonManifoldVertex(v[13])));
        assert_eq!(m, before, "refusal leaves the mesh untouched");
    }

    #[test]
    fn delete_and_compact() {
        let mut m = Mesh::grid(3, 3, 1.0, 1.0);
        let f = FaceId(4); // centre
        m.delete_face(f, true).unwrap();
        m.validate().unwrap();
        assert_eq!(m.num_faces(), 8);
        assert_eq!(m.boundary_loops().len(), 2);
        m.delete_face(FaceId(0), true).unwrap();
        m.validate().unwrap();
        assert_eq!(m.num_vertices(), 15);
        let remap = m.compact();
        m.validate().unwrap();
        assert!(!m.has_garbage());
        assert_eq!(remap.face(FaceId(0)), None);
        assert_eq!(remap.face(FaceId(1)), Some(FaceId(0)));
        assert_eq!(m.num_faces(), 7);
        // Delete everything.
        let fs: Vec<FaceId> = m.faces().collect();
        for f in fs {
            m.delete_face(f, true).unwrap();
            m.validate().unwrap();
        }
        assert_eq!((m.num_vertices(), m.num_edges()), (0, 0));
        m.compact();
        m.validate().unwrap();
    }
}
