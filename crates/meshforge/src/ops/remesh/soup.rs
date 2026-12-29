//! The remesh source: the mesh's triangles on an integer lattice, closed.
//!
//! Positions are rounded to 1/65536 of a voxel, so every inside test is
//! exact integer arithmetic. The triangles are then made into a closed
//! surface: border edges that coincide with an opposite border edge (an
//! unwelded seam) cancel, and what is left of the border is traced into
//! loops, each closed by a fan to its centroid. A closed surface has a
//! whole-number winding number at every point, so "inside" is always well
//! defined, however the triangles overlap.

use super::{Dims, FRAC, MAX_DIM};
use crate::math::Point3;
use crate::{HalfEdgeId, Mesh};
use std::collections::HashMap;

pub(super) struct Soup {
    /// Node 0 of the grid.
    pub org: [f64; 3],
    /// Size of the bounding box.
    pub size: [f64; 3],
    /// Distance between nodes along each axis (see [`fit`]).
    pub h: [f64; 3],
    pub dims: Dims,
    /// Lattice position per vertex slot, then the cap centres.
    pub q: Vec<[i32; 3]>,
    /// Triangles over `q`; those from `cap0` on close border loops.
    pub tris: Vec<[u32; 3]>,
    /// The three corners of each mesh triangle (`tris[..cap0]`).
    pub corners: Vec<[HalfEdgeId; 3]>,
    pub cap0: usize,
    /// The border half-edge each cap triangle stands on.
    pub cap_edges: Vec<HalfEdgeId>,
    /// Border loops closed.
    pub loops: usize,
}

/// Air around the nodes in the bounding box, on each side.
const PAD: usize = 2;

/// How far outside the outermost node layers the bounding box's sides lie,
/// in voxels. Where the surface passes a node this closely, the vertices
/// beside a sharp edge land on it; half a voxel away they would cut it off.
const LIP: f64 = 1.0 / 64.0;

/// Thinner than this many voxels is flat.
const FLAT: f64 = 1e-3;

/// Fits the grid to an extent of `len` along one axis: the number of voxels
/// between the outermost node layers inside it, and their size, which is
/// `h` changed by at most half a voxel over the whole length (or, when the
/// mesh is thinner than that, as small as it takes). The grid
/// follows the mesh, so moving it does not change the result and a
/// symmetric mesh gets a symmetric grid.
pub(super) fn fit(len: f64, h: f64) -> (usize, f64) {
    if len < FLAT * h {
        // One layer, in the middle.
        return (0, h);
    }
    let k = (len / h).round().max(1.0);
    (k as usize, len / (k + 2.0 * LIP))
}

impl Soup {
    /// `Err`: the grid would have more than [`MAX_DIM`] nodes along an axis
    /// (the largest extent in voxels is returned).
    pub fn new(m: &Mesh, voxel: f32) -> Result<Soup, f64> {
        let h = voxel as f64;
        let corners = m.triangulate();
        let tris: Vec<[u32; 3]> = corners
            .iter()
            .map(|t| t.map(|c| m.from_vertex(c).0))
            .collect();
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for t in &tris {
            for &v in t {
                let p = m.pos[v as usize];
                for a in 0..3 {
                    let c = p[a] as f64;
                    lo[a] = lo[a].min(c);
                    hi[a] = hi[a].max(c);
                }
            }
        }
        let len: [f64; 3] = std::array::from_fn(|a| hi[a] - lo[a]);
        let extent = len.iter().fold(0.0, |x, &l| l.max(x)) / h;
        if extent > (MAX_DIM - 8) as f64 {
            return Err(extent);
        }
        let grid = len.map(|l| fit(l, h));
        let dims = grid.map(|g| g.0 + 1 + 2 * PAD);
        let h = grid.map(|g| g.1);
        let org: [f64; 3] = std::array::from_fn(|a| {
            let inside = grid[a].0 as f64 * h[a];
            lo[a] + 0.5 * (len[a] - inside) - PAD as f64 * h[a]
        });
        let mut q: Vec<[i32; 3]> = crate::ops::util::collect(m.pos.len(), |v| {
            if m.v_he[v] == crate::mesh::DEAD {
                return [0; 3];
            }
            let p = m.pos[v];
            // Vertices without faces may lie outside the grid: `as` clamps.
            std::array::from_fn(|a| ((p[a] as f64 - org[a]) / h[a] * FRAC as f64).round() as i32)
        });
        let cap0 = tris.len();
        let mut s = Soup {
            org,
            size: len,
            h,
            dims: Dims(dims),
            q: Vec::new(),
            tris,
            corners,
            cap0,
            cap_edges: Vec::new(),
            loops: 0,
        };
        s.close(m, &mut q);
        s.q = q;
        Ok(s)
    }

    /// Closes the border (see the module docs).
    fn close(&mut self, m: &Mesh, q: &mut Vec<[i32; 3]>) {
        let border: Vec<HalfEdgeId> = m
            .halfedges()
            .filter(|&h| m.is_boundary_halfedge(h) && !m.is_boundary_halfedge(m.twin(h)))
            .collect();
        if border.is_empty() {
            return;
        }
        // Points by lattice position.
        let mut ids: HashMap<[i32; 3], u32, crate::hash::FxBuild> = HashMap::default();
        let mut id = |p: [i32; 3]| {
            let n = ids.len() as u32;
            *ids.entry(p).or_insert(n)
        };
        let mut edges: Vec<(u32, u32)> = Vec::with_capacity(border.len());
        for &h in &border {
            let a = id(q[m.from_vertex(h).index()]);
            let b = id(q[m.to_vertex(h).index()]);
            edges.push((a, b));
        }
        let points = ids.len();
        // Cancel opposite pairs.
        // (Whole tuples: a sort the program has anyway.)
        let mut order: Vec<(u32, u32, u32)> = Vec::with_capacity(edges.len());
        for (i, &(a, b)) in edges.iter().enumerate() {
            order.push((a.min(b), a.max(b), i as u32));
        }
        order.sort_unstable();
        let mut open = vec![false; edges.len()];
        let mut i = 0;
        while i < order.len() {
            let k = (order[i].0, order[i].1);
            let mut j = i;
            while j < order.len() && (order[j].0, order[j].1) == k {
                j += 1;
            }
            if k.0 != k.1 {
                let fwd = order[i..j]
                    .iter()
                    .filter(|e| edges[e.2 as usize].0 == k.0)
                    .count();
                let bwd = j - i - fwd;
                let mut left = fwd.abs_diff(bwd);
                for &(_, _, e) in &order[i..j] {
                    if left > 0 && (edges[e as usize].0 == k.0) == (fwd > bwd) {
                        open[e as usize] = true;
                        left -= 1;
                    }
                }
            }
            i = j;
        }
        // Every point has as many open edges in as out: trace simple loops.
        let mut off = vec![0u32; points + 1];
        for (e, &(a, _)) in edges.iter().enumerate() {
            if open[e] {
                off[a as usize + 1] += 1;
            }
        }
        for p in 0..points {
            off[p + 1] += off[p];
        }
        let mut next = off.clone();
        let mut out = vec![0u32; off[points] as usize];
        for (e, &(a, _)) in edges.iter().enumerate() {
            if open[e] {
                out[next[a as usize] as usize] = e as u32;
                next[a as usize] += 1;
            }
        }
        let mut cur = off.clone();
        let mut on_path = vec![u32::MAX; points];
        let mut path: Vec<u32> = Vec::new();
        for e0 in 0..edges.len() {
            if !open[e0] {
                continue;
            }
            let start = edges[e0].0 as usize;
            let mut p = start;
            loop {
                if on_path[p] != u32::MAX {
                    // The path came back to `p`: the edges since are a loop.
                    let k = on_path[p] as usize;
                    let ring: Vec<u32> = path.drain(k..).collect();
                    for &e in &ring {
                        on_path[edges[e as usize].0 as usize] = u32::MAX;
                    }
                    self.cap(m, q, &ring, &border);
                }
                if cur[p] == off[p + 1] {
                    break;
                }
                let e = out[cur[p] as usize];
                cur[p] += 1;
                open[e as usize] = false;
                on_path[p] = path.len() as u32;
                path.push(e);
                p = edges[e as usize].1 as usize;
            }
            debug_assert!(path.is_empty());
            path.clear();
        }
    }

    /// Closes one border loop with a fan around its centre.
    fn cap(&mut self, m: &Mesh, q: &mut Vec<[i32; 3]>, ring: &[u32], border: &[HalfEdgeId]) {
        self.loops += 1;
        let ends = |e: u32| {
            let h = border[e as usize];
            (m.from_vertex(h).0, m.to_vertex(h).0)
        };
        let mut s = [0i64; 3];
        for &e in ring {
            let p = q[ends(e).0 as usize];
            for a in 0..3 {
                s[a] += p[a] as i64;
            }
        }
        let n = ring.len() as i64;
        let c = q.len() as u32;
        q.push(s.map(|x| (x / n) as i32));
        for &e in ring {
            let (a, b) = ends(e);
            self.tris.push([a, b, c]);
            self.cap_edges.push(border[e as usize]);
        }
    }

    /// The surface's projected areas along each axis, in model units.
    pub fn areas(&self) -> [f64; 3] {
        let mut s = [0f64; 3];
        for t in &self.tris {
            let [a, b, c] = t.map(|v| self.q[v as usize].map(|x| x as f64));
            let u: Point3f = std::array::from_fn(|k| b[k] - a[k]);
            let v: Point3f = std::array::from_fn(|k| c[k] - a[k]);
            for k in 0..3 {
                let (i, j) = ((k + 1) % 3, (k + 2) % 3);
                s[k] += (u[i] * v[j] - u[j] * v[i]).abs();
            }
        }
        let h = self.h.map(|h| h / FRAC as f64);
        std::array::from_fn(|k| 0.5 * s[k] * h[(k + 1) % 3] * h[(k + 2) % 3])
    }

    /// Lattice position (possibly fractional) to model space.
    pub fn point(&self, p: [f64; 3]) -> Point3 {
        std::array::from_fn(|a| (self.org[a] + p[a] / FRAC as f64 * self.h[a]) as f32)
    }
}

type Point3f = [f64; 3];
