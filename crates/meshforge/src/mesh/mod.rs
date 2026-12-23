//! The half-edge polygon mesh.
//!
//! Storage is a handful of flat vectors indexed by `u32` slot numbers:
//!
//! * vertices: outgoing half-edge + position,
//! * half-edges: `{from, next, prev, face}`, stored in pairs so the twin of
//!   half-edge `h` is `h ^ 1` and its edge is `h >> 1`,
//! * faces: one half-edge of the face loop.
//!
//! Deleting an element tombstones its slot; handles of all other elements stay
//! valid. Slots are never reused until [`Mesh::compact`] renumbers everything
//! and returns a [`Remap`]. See `docs/mesh-core.md`.
//!
//! Everything but positions can be shared copy-on-write ([`Mesh::share`],
//! `crate::cow`): a clone of a shared mesh shares connectivity, attribute
//! layers, seams, sharp flags and weights, and the first write to a shared
//! array copies that array alone (or nothing, if no one else holds it).

mod build;
pub(crate) mod edit;
pub(crate) mod flatten;
mod query;
mod seam;
mod sharp;
mod validate;

pub use build::{BuildError, BuildReport};
pub use edit::{Remap, TopologyError};
pub use validate::ValidationError;

use crate::attr::{AttrData, AttrDomain, AttrKind, AttrLayers};
use crate::cow::{CowBox, CowVec};
use crate::handles::{EdgeId, FaceId, HalfEdgeId, VertId};
use crate::math::Point3;
use crate::skin::SkinWeights;

/// "No element" sentinel in topology fields.
pub(crate) const NONE: u32 = u32::MAX;
/// Tombstone sentinel for deleted slots.
pub(crate) const DEAD: u32 = u32::MAX - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HalfEdge {
    /// Origin vertex (`DEAD` if deleted).
    pub(crate) from: u32,
    pub(crate) next: u32,
    pub(crate) prev: u32,
    /// Incident face, `NONE` on boundary half-edges.
    pub(crate) face: u32,
}

/// An edge-based polygon mesh (triangles, quads and n-gons; open boundaries;
/// any number of disconnected shells) with attribute layers and optional skin
/// weights.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    /// Outgoing half-edge per vertex; boundary half-edge if the vertex is on a
    /// boundary; `NONE` if isolated; `DEAD` if deleted.
    pub(crate) v_he: CowVec<u32>,
    pub(crate) pos: Vec<Point3>,
    pub(crate) he: CowVec<HalfEdge>,
    /// One half-edge per face, `DEAD` if deleted.
    pub(crate) f_he: CowVec<u32>,
    pub(crate) dead_v: u32,
    pub(crate) dead_e: u32,
    pub(crate) dead_f: u32,
    pub(crate) vattrs: AttrLayers,
    pub(crate) cattrs: AttrLayers,
    pub(crate) fattrs: AttrLayers,
    /// Copy-on-write as a whole: one check per access, none per vertex.
    pub(crate) weights: Option<CowBox<SkinWeights>>,
    /// Marked UV seams, one flag per edge slot (`mesh/seam.rs`). Empty
    /// when the mesh has no seams; shorter than the edge slots when edges
    /// were added after the last mark (the rest are not seams).
    pub(crate) seams: CowVec<bool>,
    /// Sharp edges, one flag per edge slot (`mesh/sharp.rs`); stored like
    /// `seams`.
    pub(crate) sharp: CowVec<bool>,
}

impl Mesh {
    /// An empty mesh.
    pub fn new() -> Self {
        Mesh::default()
    }

    // ----- counts -------------------------------------------------------

    /// Number of live vertices.
    pub fn num_vertices(&self) -> usize {
        self.v_he.len() - self.dead_v as usize
    }
    /// Number of live edges.
    pub fn num_edges(&self) -> usize {
        self.he.len() / 2 - self.dead_e as usize
    }
    /// Number of live half-edges (twice the edge count).
    pub fn num_halfedges(&self) -> usize {
        2 * self.num_edges()
    }
    /// Number of live faces.
    pub fn num_faces(&self) -> usize {
        self.f_he.len() - self.dead_f as usize
    }
    /// Number of vertex slots (live + deleted); vertex attribute layer length.
    pub fn vertex_slots(&self) -> usize {
        self.v_he.len()
    }
    /// Number of half-edge slots; corner attribute layer length.
    pub fn halfedge_slots(&self) -> usize {
        self.he.len()
    }
    /// Number of face slots; face attribute layer length.
    pub fn face_slots(&self) -> usize {
        self.f_he.len()
    }
    /// Makes clones of this mesh share its connectivity, attribute layers,
    /// seams, sharp flags and skin weights (copy-on-write; positions are
    /// always copied). The first write to a shared array, on either side,
    /// takes it back: without a copy when no one else still holds it, else
    /// by copying that array alone. Cheap (no copy); results never depend
    /// on it. The modifier stack shares every stage's output, and a command
    /// session shares its objects' meshes after each command, so a stage
    /// that only moves positions copies positions alone.
    pub fn share(&mut self) {
        self.v_he.share();
        self.he.share();
        self.f_he.share();
        self.seams.share();
        self.sharp.share();
        for l in [&mut self.vattrs, &mut self.cattrs, &mut self.fattrs] {
            for (_, d) in &mut l.layers {
                d.share();
            }
        }
        if let Some(w) = &mut self.weights {
            w.share();
        }
    }
    /// The reverse of [`Mesh::share`]: gives this mesh its own copy of
    /// every array it still shares, so later edits never copy. Results never
    /// depend on it; it only moves the copying to now, e.g. before timing
    /// an edit.
    pub fn unshare(&mut self) {
        self.v_he.make_mut();
        self.he.make_mut();
        self.f_he.make_mut();
        self.seams.make_mut();
        self.sharp.make_mut();
        for l in [&mut self.vattrs, &mut self.cattrs, &mut self.fattrs] {
            for (_, d) in &mut l.layers {
                d.make_mut();
            }
        }
        if let Some(w) = &mut self.weights {
            w.make_mut();
        }
    }
    /// True if any slot is a tombstone (i.e. [`Mesh::compact`] would renumber).
    pub fn has_garbage(&self) -> bool {
        self.dead_v + self.dead_e + self.dead_f > 0
    }

    // ----- liveness -----------------------------------------------------

    /// True if `v` refers to a live vertex.
    #[inline]
    pub fn is_vertex_alive(&self, v: VertId) -> bool {
        self.v_he.get(v.index()).is_some_and(|&h| h != DEAD)
    }
    /// True if `h` refers to a live half-edge.
    #[inline]
    pub fn is_halfedge_alive(&self, h: HalfEdgeId) -> bool {
        self.he.get(h.index()).is_some_and(|x| x.from != DEAD)
    }
    /// True if `e` refers to a live edge.
    #[inline]
    pub fn is_edge_alive(&self, e: EdgeId) -> bool {
        self.is_halfedge_alive(e.halfedge(0))
    }
    /// True if `f` refers to a live face.
    #[inline]
    pub fn is_face_alive(&self, f: FaceId) -> bool {
        self.f_he.get(f.index()).is_some_and(|&h| h != DEAD)
    }

    // ----- element iteration -------------------------------------------

    /// Live vertices in slot order.
    pub fn vertices(&self) -> impl Iterator<Item = VertId> + '_ {
        self.v_he
            .iter()
            .enumerate()
            .filter(|(_, &h)| h != DEAD)
            .map(|(i, _)| VertId(i as u32))
    }
    /// Live edges in slot order.
    pub fn edges(&self) -> impl Iterator<Item = EdgeId> + '_ {
        (0..self.he.len() as u32 / 2)
            .filter(|&e| self.he[2 * e as usize].from != DEAD)
            .map(EdgeId)
    }
    /// Live half-edges in slot order.
    pub fn halfedges(&self) -> impl Iterator<Item = HalfEdgeId> + '_ {
        self.he
            .iter()
            .enumerate()
            .filter(|(_, h)| h.from != DEAD)
            .map(|(i, _)| HalfEdgeId(i as u32))
    }
    /// Live faces in slot order.
    pub fn faces(&self) -> impl Iterator<Item = FaceId> + '_ {
        self.f_he
            .iter()
            .enumerate()
            .filter(|(_, &h)| h != DEAD)
            .map(|(i, _)| FaceId(i as u32))
    }

    // ----- geometry -----------------------------------------------------

    /// Position of `v`.
    #[inline]
    pub fn position(&self, v: VertId) -> Point3 {
        self.pos[v.index()]
    }
    /// Sets the position of `v`.
    #[inline]
    pub fn set_position(&mut self, v: VertId, p: Point3) {
        self.pos[v.index()] = p;
    }
    /// All positions by vertex slot (deleted slots hold stale values).
    pub fn positions(&self) -> &[Point3] {
        &self.pos
    }
    /// Mutable positions by vertex slot.
    pub fn positions_mut(&mut self) -> &mut [Point3] {
        &mut self.pos
    }

    // ----- topology navigation -----------------------------------------

    /// An outgoing half-edge of `v` (a boundary one if `v` is on a boundary),
    /// `None` for isolated vertices.
    #[inline]
    pub fn vertex_halfedge(&self, v: VertId) -> Option<HalfEdgeId> {
        let h = self.v_he[v.index()];
        (h < DEAD).then_some(HalfEdgeId(h))
    }
    /// One half-edge of face `f`'s loop.
    #[inline]
    pub fn face_halfedge(&self, f: FaceId) -> HalfEdgeId {
        HalfEdgeId(self.f_he[f.index()])
    }
    /// Next half-edge around the same face (or boundary loop).
    #[inline]
    pub fn next(&self, h: HalfEdgeId) -> HalfEdgeId {
        HalfEdgeId(self.he[h.index()].next)
    }
    /// Previous half-edge around the same face (or boundary loop).
    #[inline]
    pub fn prev(&self, h: HalfEdgeId) -> HalfEdgeId {
        HalfEdgeId(self.he[h.index()].prev)
    }
    /// Opposite half-edge (same as [`HalfEdgeId::twin`]).
    #[inline]
    pub fn twin(&self, h: HalfEdgeId) -> HalfEdgeId {
        h.twin()
    }
    /// Origin vertex of `h`.
    #[inline]
    pub fn from_vertex(&self, h: HalfEdgeId) -> VertId {
        VertId(self.he[h.index()].from)
    }
    /// Target vertex of `h`.
    #[inline]
    pub fn to_vertex(&self, h: HalfEdgeId) -> VertId {
        VertId(self.he[h.index() ^ 1].from)
    }
    /// Face of `h`, `None` for boundary half-edges.
    #[inline]
    pub fn face(&self, h: HalfEdgeId) -> Option<FaceId> {
        let f = self.he[h.index()].face;
        (f != NONE).then_some(FaceId(f))
    }
    /// True if `h` has no face.
    #[inline]
    pub fn is_boundary_halfedge(&self, h: HalfEdgeId) -> bool {
        self.he[h.index()].face == NONE
    }
    /// True if either side of `e` has no face.
    #[inline]
    pub fn is_boundary_edge(&self, e: EdgeId) -> bool {
        self.is_boundary_halfedge(e.halfedge(0)) || self.is_boundary_halfedge(e.halfedge(1))
    }
    /// True if `v` is isolated or lies on a boundary.
    #[inline]
    pub fn is_boundary_vertex(&self, v: VertId) -> bool {
        match self.vertex_halfedge(v) {
            None => true,
            Some(h) => self.is_boundary_halfedge(h),
        }
    }
    /// End points `(from, to)` of edge `e` (its half-edge 0).
    pub fn edge_vertices(&self, e: EdgeId) -> (VertId, VertId) {
        let h = e.halfedge(0);
        (self.from_vertex(h), self.to_vertex(h))
    }

    /// Half-edges of face `f`'s loop, starting at [`Mesh::face_halfedge`].
    pub fn face_halfedges(&self, f: FaceId) -> LoopIter<'_> {
        let h = self.f_he[f.index()];
        LoopIter {
            he: &self.he,
            start: h,
            cur: h,
            done: false,
        }
    }
    /// Half-edges of the loop through `h` (a face or a boundary loop).
    pub fn loop_halfedges(&self, h: HalfEdgeId) -> LoopIter<'_> {
        LoopIter {
            he: &self.he,
            start: h.0,
            cur: h.0,
            done: false,
        }
    }
    /// Vertices of face `f` in loop order.
    pub fn face_vertices(&self, f: FaceId) -> impl Iterator<Item = VertId> + '_ {
        let he: &[HalfEdge] = &self.he;
        self.face_halfedges(f).map(move |h| VertId(he[h.index()].from))
    }
    /// Number of vertices (= edges) of face `f`.
    pub fn face_degree(&self, f: FaceId) -> usize {
        self.face_halfedges(f).count()
    }

    /// Outgoing half-edges of `v` (its one-ring), rotating through
    /// `next(twin(h))`. Empty for isolated vertices.
    pub fn vertex_outgoing(&self, v: VertId) -> RingIter<'_> {
        let h = self.v_he[v.index()];
        RingIter {
            he: &self.he,
            start: h,
            cur: h,
            done: h >= DEAD,
        }
    }
    /// One-ring neighbour vertices of `v`.
    pub fn vertex_neighbors(&self, v: VertId) -> impl Iterator<Item = VertId> + '_ {
        let he: &[HalfEdge] = &self.he;
        self.vertex_outgoing(v).map(move |h| VertId(he[h.index() ^ 1].from))
    }
    /// Faces around `v` (each incident face corner once).
    pub fn vertex_faces(&self, v: VertId) -> impl Iterator<Item = FaceId> + '_ {
        let he: &[HalfEdge] = &self.he;
        self.vertex_outgoing(v).filter_map(move |h| {
            let f = he[h.index()].face;
            (f != NONE).then_some(FaceId(f))
        })
    }
    /// Number of edges incident to `v`.
    pub fn valence(&self, v: VertId) -> usize {
        self.vertex_outgoing(v).count()
    }
    /// The half-edge from `a` to `b`, if such an edge exists.
    pub fn find_halfedge(&self, a: VertId, b: VertId) -> Option<HalfEdgeId> {
        let he: &[HalfEdge] = &self.he;
        self.vertex_outgoing(a).find(|&h| he[h.index() ^ 1].from == b.0)
    }

    // ----- attributes ---------------------------------------------------

    fn layers(&self, d: AttrDomain) -> &AttrLayers {
        match d {
            AttrDomain::Vertex => &self.vattrs,
            AttrDomain::Corner => &self.cattrs,
            AttrDomain::Face => &self.fattrs,
        }
    }
    fn layers_mut(&mut self, d: AttrDomain) -> &mut AttrLayers {
        match d {
            AttrDomain::Vertex => &mut self.vattrs,
            AttrDomain::Corner => &mut self.cattrs,
            AttrDomain::Face => &mut self.fattrs,
        }
    }
    /// Slot count of a domain (the required layer length).
    pub fn domain_len(&self, d: AttrDomain) -> usize {
        match d {
            AttrDomain::Vertex => self.v_he.len(),
            AttrDomain::Corner => self.he.len(),
            AttrDomain::Face => self.f_he.len(),
        }
    }
    /// The layer `name` of domain `d`.
    pub fn attr(&self, d: AttrDomain, name: &str) -> Option<&AttrData> {
        self.layers(d).get(name)
    }
    /// Mutable access to layer `name` of domain `d`.
    pub fn attr_mut(&mut self, d: AttrDomain, name: &str) -> Option<&mut AttrData> {
        self.layers_mut(d).get_mut(name)
    }
    /// Returns layer `name`, creating it zero-filled with `kind` if missing.
    /// If it exists with a different kind it is replaced.
    pub fn add_attr(&mut self, d: AttrDomain, name: &str, kind: AttrKind) -> &mut AttrData {
        let len = self.domain_len(d);
        let l = self.layers_mut(d);
        if l.get(name).map(|x| x.kind()) != Some(kind) {
            l.insert(name, AttrData::new(kind, len));
        }
        l.get_mut(name).expect("inserted above")
    }
    /// Inserts (or replaces) layer `name`. Fails if `data.len()` differs from
    /// the domain's slot count; returns the rejected data in that case.
    pub fn set_attr(&mut self, d: AttrDomain, name: &str, data: AttrData) -> Result<(), AttrData> {
        if data.len() != self.domain_len(d) {
            return Err(data);
        }
        self.layers_mut(d).insert(name, data);
        Ok(())
    }
    /// Removes layer `name` and drops it, without copying a layer that is
    /// still shared with a clone. True if it was there. Use this where the
    /// removed data is not needed; [`Mesh::remove_attr`] must copy a shared
    /// layer to return it.
    pub(crate) fn discard_attr(&mut self, d: AttrDomain, name: &str) -> bool {
        self.layers_mut(d).discard(name)
    }
    /// Removes layer `name`.
    pub fn remove_attr(&mut self, d: AttrDomain, name: &str) -> Option<AttrData> {
        self.layers_mut(d).remove(name)
    }
    /// Names of the layers of domain `d`, in insertion order.
    pub fn attr_names(&self, d: AttrDomain) -> impl Iterator<Item = &str> + '_ {
        self.layers(d).layers.iter().map(|(n, _)| n.as_str())
    }

    // ----- skin ---------------------------------------------------------

    /// Skin weights (one entry per vertex slot), if the mesh is skinned.
    pub fn skin_weights(&self) -> Option<&SkinWeights> {
        self.weights.as_deref()
    }
    /// Mutable skin weights.
    pub fn skin_weights_mut(&mut self) -> Option<&mut SkinWeights> {
        self.weights.as_deref_mut()
    }
    /// Sets skin weights; fails (returning them) if `w.len() != vertex_slots()`.
    pub fn set_skin_weights(&mut self, w: SkinWeights) -> Result<(), SkinWeights> {
        if w.len() != self.v_he.len() {
            return Err(w);
        }
        self.weights = Some(CowBox::new(w));
        Ok(())
    }
    /// Removes skin weights.
    pub fn clear_skin_weights(&mut self) -> Option<SkinWeights> {
        self.weights.take().map(CowBox::into_inner)
    }
}

/// Iterator over a half-edge loop (`next` pointers).
pub struct LoopIter<'a> {
    // The half-edge slice, taken once per walk (no copy-on-write check per
    // step).
    he: &'a [HalfEdge],
    start: u32,
    cur: u32,
    done: bool,
}

impl Iterator for LoopIter<'_> {
    type Item = HalfEdgeId;
    #[inline]
    fn next(&mut self) -> Option<HalfEdgeId> {
        if self.done {
            return None;
        }
        let h = self.cur;
        self.cur = self.he[h as usize].next;
        if self.cur == self.start {
            self.done = true;
        }
        Some(HalfEdgeId(h))
    }
}

/// Iterator over the outgoing half-edges of a vertex.
pub struct RingIter<'a> {
    // The half-edge slice, taken once per walk (no copy-on-write check per
    // step).
    he: &'a [HalfEdge],
    start: u32,
    cur: u32,
    done: bool,
}

impl Iterator for RingIter<'_> {
    type Item = HalfEdgeId;
    #[inline]
    fn next(&mut self) -> Option<HalfEdgeId> {
        if self.done {
            return None;
        }
        let h = self.cur;
        self.cur = self.he[(h ^ 1) as usize].next;
        if self.cur == self.start {
            self.done = true;
        }
        Some(HalfEdgeId(h))
    }
}
