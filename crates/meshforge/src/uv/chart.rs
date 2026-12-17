//! Chart meshes: the faces of one chart turned into a local triangle mesh
//! whose vertices are *wedges* (groups of face corners at one mesh vertex
//! that stay joined inside the chart), plus the topology repairs that make
//! every chart a topological disk before it is flattened.

use super::geom::*;
use super::metrics::{uf_find, uf_union};
use crate::handles::{FaceId, HalfEdgeId};
use crate::mesh::Mesh;
use std::collections::{BinaryHeap, VecDeque};

/// Shared per-mesh state while unwrapping.
pub(crate) struct Ctx<'a> {
    pub mesh: &'a Mesh,
    /// Triangles (corner half-edges) of `Mesh::triangulate`.
    pub tris: Vec<[HalfEdgeId; 3]>,
    /// `tris[tri_start[f]..tri_start[f + 1]]` are face slot `f`'s triangles.
    pub tri_start: Vec<u32>,
    /// Chart id per face slot (`u32::MAX` for dead faces).
    pub label: Vec<u32>,
    /// Edges no chart may cross (mesh boundary, seams, topology cuts).
    pub cut: Vec<bool>,
    /// Scratch: corner index per half-edge slot (valid only while building one chart).
    corner_idx: Vec<u32>,
    /// Free scratch buffers for [`Ctx::build_scratch`] (one per thread at
    /// most), dropped with the `Ctx` at the end of the unwrap.
    pool: std::sync::Mutex<Vec<Vec<u32>>>,
    /// Next unused chart id.
    pub next_label: u32,
}

impl<'a> Ctx<'a> {
    pub fn new(mesh: &'a Mesh) -> Self {
        // `Mesh::triangulate` in parallel chunks of faces, concatenated in
        // face order (the same triangles in the same order).
        const CHUNK: usize = 2048;
        let nf = mesh.face_slots();
        let chunks: Vec<usize> = (0..nf.div_ceil(CHUNK)).collect();
        let parts: Vec<(Vec<[HalfEdgeId; 3]>, Vec<u32>)> = super::par_map(&chunks, |&c| {
            let (a, b) = (c * CHUNK, ((c + 1) * CHUNK).min(nf));
            let mut out = Vec::with_capacity(2 * (b - a));
            let mut counts = Vec::with_capacity(b - a);
            let mut scratch = Vec::new();
            for f in a..b {
                let before = out.len();
                let f = FaceId::new(f as u32);
                if mesh.is_face_alive(f) {
                    mesh.triangulate_face_into(f, &mut out, &mut scratch);
                }
                counts.push((out.len() - before) as u32);
            }
            (out, counts)
        });
        let mut tris = Vec::with_capacity(parts.iter().map(|p| p.0.len()).sum());
        let mut tri_start = Vec::with_capacity(nf + 1);
        tri_start.push(0u32);
        for (t, counts) in parts {
            tris.extend_from_slice(&t);
            for c in counts {
                let s = *tri_start.last().expect("non-empty");
                tri_start.push(s + c);
            }
        }
        let mut cut = vec![false; mesh.halfedge_slots() / 2];
        for e in mesh.edges() {
            cut[e.index()] = mesh.is_boundary_edge(e);
        }
        Ctx {
            mesh,
            tris,
            tri_start,
            label: vec![u32::MAX; mesh.face_slots()],
            cut,
            corner_idx: Vec::new(),
            pool: std::sync::Mutex::new(Vec::new()),
            next_label: 0,
        }
    }

    pub fn face_tris(&self, f: FaceId) -> &[[HalfEdgeId; 3]] {
        &self.tris[self.tri_start[f.index()] as usize..self.tri_start[f.index() + 1] as usize]
    }

    /// True if faces on both sides of `h` belong to the same chart and the
    /// edge is not cut.
    #[inline]
    pub fn joined(&self, h: HalfEdgeId) -> bool {
        if self.cut[h.edge().index()] {
            return false;
        }
        match (self.mesh.face(h), self.mesh.face(h.twin())) {
            (Some(f), Some(g)) => self.label[f.index()] == self.label[g.index()],
            _ => false,
        }
    }

    pub fn fresh_label(&mut self) -> u32 {
        let l = self.next_label;
        self.next_label += 1;
        l
    }

    /// Builds the local mesh of the chart made of `faces` (all one label).
    pub fn build(&mut self, faces: Vec<FaceId>) -> ChartMesh {
        let mut scratch = std::mem::take(&mut self.corner_idx);
        scratch.resize(self.mesh.halfedge_slots(), u32::MAX);
        let cm = self.build_with(&mut scratch, faces);
        self.corner_idx = scratch;
        cm
    }

    /// [`Ctx::build_with`] with a scratch buffer from this `Ctx`'s pool,
    /// so charts can be built in parallel without a mesh-sized allocation
    /// per task. A buffer goes back to the pool only after a build that
    /// returned (so all its entries are `u32::MAX` again); if a build
    /// panics, its buffer is dropped. The pool is freed with the `Ctx`.
    pub fn build_scratch(&self, faces: Vec<FaceId>) -> ChartMesh {
        let n = self.mesh.halfedge_slots();
        let taken = self.pool.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let mut s = taken.unwrap_or_else(|| vec![u32::MAX; n]);
        let cm = self.build_with(&mut s, faces);
        self.pool.lock().unwrap_or_else(|e| e.into_inner()).push(s);
        cm
    }

    /// Frees the scratch buffers of [`Ctx::build_scratch`] (call once the
    /// charts of a round are built, so they are not resident while the
    /// charts are flattened and packed).
    pub fn free_scratch(&self) {
        let mut p = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        p.clear();
        p.shrink_to_fit();
    }

    /// [`Ctx::build`] with caller-owned scratch (one per thread; every
    /// entry `u32::MAX` on entry and on return), so charts can be built in
    /// parallel.
    pub fn build_with(&self, corner_idx: &mut [u32], faces: Vec<FaceId>) -> ChartMesh {
        self.build_joined(corner_idx, faces, |h| self.joined(h))
    }

    /// [`Ctx::build_scratch`] for a piece of a chart that is not labelled
    /// yet: two faces are joined across an uncut edge when both are in
    /// `faces` (the same chart as labelling the piece would make it).
    pub fn build_piece(&self, faces: Vec<FaceId>) -> ChartMesh {
        let n = self.mesh.halfedge_slots();
        let taken = self.pool.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let mut s = taken.unwrap_or_else(|| vec![u32::MAX; n]);
        let set: std::collections::HashSet<u32> = faces.iter().map(|f| f.raw()).collect();
        let m = self.mesh;
        let cm = self.build_joined(&mut s, faces, |h| {
            !self.cut[h.edge().index()]
                && m.face(h).is_some_and(|f| set.contains(&f.raw()))
                && m.face(h.twin()).is_some_and(|g| set.contains(&g.raw()))
        });
        self.pool.lock().unwrap_or_else(|e| e.into_inner()).push(s);
        cm
    }

    /// [`Ctx::build_with`] with the given "corners joined across `h`" test.
    fn build_joined(
        &self,
        corner_idx: &mut [u32],
        faces: Vec<FaceId>,
        joined: impl Fn(HalfEdgeId) -> bool,
    ) -> ChartMesh {
        let m = self.mesh;
        let mut corners = Vec::with_capacity(4 * faces.len());
        for &f in &faces {
            for h in m.face_halfedges(f) {
                corner_idx[h.index()] = corners.len() as u32;
                corners.push((h.raw(), 0));
            }
        }
        let mut parent: Vec<u32> = (0..corners.len() as u32).collect();
        // Corners are already in face traversal order. Record the boundary
        // here so we need only one join test per corner.
        let mut border = Vec::new();
        for &(raw, _) in &corners {
            let h = HalfEdgeId::new(raw);
            let t = h.twin();
            if !joined(h) {
                border.push(h);
            } else if t.raw() >= raw {
                let ci = |x: HalfEdgeId| corner_idx[x.index()];
                uf_union(&mut parent, ci(h), ci(m.next(t)));
                uf_union(&mut parent, ci(m.next(h)), ci(t));
            }
        }
        let mut wedge_of_root = vec![u32::MAX; corners.len()];
        let mut pos: Vec<V3> = Vec::with_capacity(faces.len());
        for i in 0..corners.len() {
            let r = uf_find(&mut parent, i as u32) as usize;
            if wedge_of_root[r] == u32::MAX {
                wedge_of_root[r] = pos.len() as u32;
                let h = HalfEdgeId::new(corners[i].0);
                pos.push(v3(m.position(m.from_vertex(h))));
            }
            corners[i].1 = wedge_of_root[r];
        }
        let wedge = |ci: &[u32], h: HalfEdgeId| corners[ci[h.index()] as usize].1;
        let capacity = corners.len().saturating_sub(2 * faces.len());
        let mut tris = Vec::with_capacity(capacity);
        let mut tri_edges = Vec::with_capacity(capacity);
        for &f in &faces {
            for t in self.face_tris(f) {
                tris.push(t.map(|h| wedge(corner_idx, h)));
                // A triangle side is a mesh edge iff its corners are consecutive in the face.
                tri_edges.push(std::array::from_fn(|k| {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    if m.next(a) == b {
                        a.edge().raw()
                    } else {
                        u32::MAX
                    }
                }));
            }
        }
        // Boundary: outgoing boundary half-edge per wedge.
        let nv = pos.len();
        let mut out_b = vec![u32::MAX; nv];
        let mut b_edges = Vec::with_capacity(border.len());
        let mut nonmanifold = false;
        for h in border {
            let (a, b) = (wedge(corner_idx, h), wedge(corner_idx, m.next(h)));
            if out_b[a as usize] != u32::MAX {
                nonmanifold = true;
            }
            out_b[a as usize] = b_edges.len() as u32;
            b_edges.push((a, b, h.raw()));
        }
        let mut loops: Vec<Vec<u32>> = Vec::new();
        let mut seen = vec![false; b_edges.len()];
        if !nonmanifold {
            for s in 0..b_edges.len() {
                if seen[s] {
                    continue;
                }
                let mut lp = Vec::new();
                let mut e = s;
                while !seen[e] {
                    seen[e] = true;
                    lp.push(b_edges[e].0);
                    let nb = out_b[b_edges[e].1 as usize];
                    if nb == u32::MAX {
                        nonmanifold = true;
                        break;
                    }
                    e = nb as usize;
                }
                if e != s {
                    nonmanifold = true;
                }
                loops.push(lp);
            }
        }
        for &(h, _) in &corners {
            corner_idx[h as usize] = u32::MAX;
        }
        ChartMesh {
            faces,
            corners,
            pos,
            tris,
            tri_edges,
            boundary: b_edges.iter().map(|&(a, b, _)| [a, b]).collect(),
            loops,
            nonmanifold,
        }
    }

    /// Cuts a shortest edge path (over mesh edges inside the chart) from
    /// boundary loop 0 to another boundary loop. Returns false if none exists.
    pub fn cut_between_loops(&mut self, cm: &ChartMesh) -> bool {
        let nv = cm.pos.len();
        let mut loop_of = vec![u32::MAX; nv];
        for (i, lp) in cm.loops.iter().enumerate() {
            for &w in lp {
                loop_of[w as usize] = i as u32;
            }
        }
        let adj = cm.edge_adjacency();
        let mut dist = vec![f64::INFINITY; nv];
        let mut via: Vec<(u32, u32)> = vec![(u32::MAX, u32::MAX); nv]; // (prev wedge, edge)
        let mut heap = BinaryHeap::new();
        for &w in &cm.loops[0] {
            dist[w as usize] = 0.0;
            heap.push(HeapItem(0.0, w));
        }
        let mut target = u32::MAX;
        while let Some(HeapItem(d, w)) = heap.pop() {
            if d > dist[w as usize] {
                continue;
            }
            let lw = loop_of[w as usize];
            if lw != u32::MAX && lw != 0 {
                target = w;
                break;
            }
            for &(o, e) in &adj[w as usize] {
                if self.cut[e as usize] {
                    continue;
                }
                let nd = d + len3(sub3(cm.pos[w as usize], cm.pos[o as usize]));
                if nd < dist[o as usize] {
                    dist[o as usize] = nd;
                    via[o as usize] = (w, e);
                    heap.push(HeapItem(nd, o));
                }
            }
        }
        if target == u32::MAX {
            return false;
        }
        let mut w = target;
        while via[w as usize].0 != u32::MAX {
            let (p, e) = via[w as usize];
            self.cut[e as usize] = true;
            w = p;
        }
        true
    }

    /// Splits a chart in two by growing regions from two far-apart faces.
    /// Returns the connected pieces (each with a fresh label), or `None` if
    /// the chart has a single face.
    pub fn bisect(&mut self, faces: &[FaceId]) -> Option<Vec<Vec<FaceId>>> {
        let pieces = self.bisect_pieces(faces)?;
        self.label_pieces(&pieces);
        Some(pieces)
    }

    /// Gives each piece a fresh label.
    pub fn label_pieces(&mut self, pieces: &[Vec<FaceId>]) {
        for p in pieces {
            let l = self.fresh_label();
            for f in p {
                self.label[f.index()] = l;
            }
        }
    }

    /// [`Ctx::bisect`] without labelling the pieces.
    pub fn bisect_pieces(&self, faces: &[FaceId]) -> Option<Vec<Vec<FaceId>>> {
        if faces.len() < 2 {
            return None;
        }
        let m = self.mesh;
        let local: std::collections::HashMap<u32, u32> = faces
            .iter()
            .enumerate()
            .map(|(i, f)| (f.raw(), i as u32))
            .collect();
        let nbrs = |i: usize| -> Vec<usize> {
            m.face_halfedges(faces[i])
                .filter(|&h| !self.cut[h.edge().index()])
                .filter_map(|h| m.face(h.twin()))
                .filter_map(|g| local.get(&g.raw()).map(|&j| j as usize))
                .collect()
        };
        let bfs_far = |s: usize| -> usize {
            let mut d = vec![u32::MAX; faces.len()];
            let mut q = VecDeque::from([s]);
            d[s] = 0;
            let mut last = s;
            while let Some(i) = q.pop_front() {
                last = i;
                for j in nbrs(i) {
                    if d[j] == u32::MAX {
                        d[j] = d[i] + 1;
                        q.push_back(j);
                    }
                }
            }
            last
        };
        let a = bfs_far(0);
        let b = bfs_far(a);
        let b = if a == b { (a + 1) % faces.len() } else { b };
        let mut side = vec![u8::MAX; faces.len()];
        side[a] = 0;
        side[b] = 1;
        let mut q = VecDeque::from([a, b]);
        while let Some(i) = q.pop_front() {
            for j in nbrs(i) {
                if side[j] == u8::MAX {
                    side[j] = side[i];
                    q.push_back(j);
                }
            }
        }
        // Faces unreachable from both seeds (a disconnected chart) join side 0.
        for s in &mut side {
            if *s == u8::MAX {
                *s = 0;
            }
        }
        // Connected components per side.
        let mut comp = vec![u32::MAX; faces.len()];
        let mut pieces: Vec<Vec<FaceId>> = Vec::new();
        for s in 0..faces.len() {
            if comp[s] != u32::MAX {
                continue;
            }
            let c = pieces.len() as u32;
            let mut piece = Vec::new();
            let mut q = VecDeque::from([s]);
            comp[s] = c;
            while let Some(i) = q.pop_front() {
                piece.push(faces[i]);
                for j in nbrs(i) {
                    if comp[j] == u32::MAX && side[j] == side[i] {
                        comp[j] = c;
                        q.push_back(j);
                    }
                }
            }
            pieces.push(piece);
        }
        Some(pieces)
    }
}

/// Max-heap item ordered by smallest distance first.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct HeapItem(pub f64, pub u32);
impl Eq for HeapItem {}
impl PartialOrd for HeapItem {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for HeapItem {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        o.0.total_cmp(&self.0).then_with(|| o.1.cmp(&self.1))
    }
}

/// The local triangle mesh of one chart.
pub(crate) struct ChartMesh {
    pub faces: Vec<FaceId>,
    /// `(half-edge, wedge)` for every face corner of the chart.
    pub corners: Vec<(u32, u32)>,
    /// 3D position per wedge.
    pub pos: Vec<V3>,
    /// Triangles over wedges.
    pub tris: Vec<[u32; 3]>,
    /// Per triangle side `k` (corner k to k+1): the mesh edge, or `u32::MAX` for a diagonal.
    pub tri_edges: Vec<[u32; 3]>,
    /// Boundary edges `[from, to]` (chart on the left).
    pub boundary: Vec<[u32; 2]>,
    /// Boundary loops as wedge sequences.
    pub loops: Vec<Vec<u32>>,
    /// A wedge with two outgoing boundary edges (should not happen).
    pub nonmanifold: bool,
}

impl ChartMesh {
    /// Euler characteristic of the triangulated chart.
    pub fn euler(&self) -> i64 {
        let t = self.tris.len() as i64;
        let b = self.boundary.len() as i64;
        let e = (3 * t + b) / 2;
        self.pos.len() as i64 - e + t
    }

    /// True if the chart is a topological disk.
    pub fn is_disk(&self) -> bool {
        !self.nonmanifold && self.loops.len() == 1 && self.euler() == 1
    }

    /// Wedge adjacency over mesh edges: `(other wedge, edge id)`.
    pub fn edge_adjacency(&self) -> Vec<Vec<(u32, u32)>> {
        let mut adj = vec![Vec::new(); self.pos.len()];
        for (t, te) in self.tris.iter().zip(&self.tri_edges) {
            for k in 0..3 {
                if te[k] != u32::MAX {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    adj[a as usize].push((b, te[k]));
                    adj[b as usize].push((a, te[k]));
                }
            }
        }
        adj
    }

    /// The chart without what only the topology repairs read
    /// (`tri_edges`), for charts that are ready to flatten.
    pub fn without_topology(mut self) -> ChartMesh {
        self.tri_edges = Vec::new();
        self
    }

    /// Total 3D area.
    pub fn area3d(&self) -> f64 {
        self.tris
            .iter()
            .map(|t| {
                0.5 * len3(cross3(
                    sub3(self.pos[t[1] as usize], self.pos[t[0] as usize]),
                    sub3(self.pos[t[2] as usize], self.pos[t[0] as usize]),
                ))
            })
            .sum()
    }
}
