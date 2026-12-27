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
    /// Node 0 of the grid along each axis, in voxels (nodes sit at
    /// `first + i + 0.5` voxels).
    pub first: [i64; 3],
    pub dims: Dims,
    /// Voxel size.
    pub h: f64,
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

impl Soup {
    /// `None`: the grid would have more than [`MAX_DIM`] nodes along an axis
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
                    let c = p[a] as f64 / h;
                    lo[a] = lo[a].min(c);
                    hi[a] = hi[a].max(c);
                }
            }
        }
        let extent = (0..3).map(|a| hi[a] - lo[a]).fold(0.0, f64::max);
        if extent > (MAX_DIM - 8) as f64 {
            return Err(extent);
        }
        let mut first = [0i64; 3];
        let mut dims = [0usize; 3];
        for a in 0..3 {
            // One full voxel of air on each side.
            first[a] = (lo[a] - 0.5).floor() as i64 - 1;
            dims[a] = ((hi[a] - 0.5).floor() as i64 + 2 - first[a] + 1) as usize;
        }
        let org: [f64; 3] = std::array::from_fn(|a| first[a] as f64 + 0.5);
        let mut q: Vec<[i32; 3]> = crate::ops::util::collect(m.pos.len(), |v| {
            if m.v_he[v] == crate::mesh::DEAD {
                return [0; 3];
            }
            let p = m.pos[v];
            // Vertices without faces may lie outside the grid: `as` clamps.
            std::array::from_fn(|a| ((p[a] as f64 / h - org[a]) * FRAC as f64).round() as i32)
        });
        let cap0 = tris.len();
        let mut s = Soup {
            first,
            dims: Dims(dims),
            h,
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
        let mut order: Vec<u32> = (0..edges.len() as u32).collect();
        let key = |i: u32| {
            let (a, b) = edges[i as usize];
            (a.min(b), a.max(b))
        };
        order.sort_unstable_by_key(|&i| (key(i), i));
        let mut open = vec![false; edges.len()];
        let mut i = 0;
        while i < order.len() {
            let k = key(order[i]);
            let mut j = i;
            while j < order.len() && key(order[j]) == k {
                j += 1;
            }
            if k.0 != k.1 {
                let fwd = order[i..j].iter().filter(|&&e| edges[e as usize].0 == k.0).count();
                let bwd = j - i - fwd;
                let mut left = fwd.abs_diff(bwd);
                for &e in &order[i..j] {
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

    /// Grid crossings along each axis: the projected areas in voxels. The
    /// remeshed surface has at most about their sum in faces.
    pub fn crossings(&self) -> [f64; 3] {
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
        s.map(|x| x * 0.5 / (FRAC as f64 * FRAC as f64))
    }

    /// Lattice position (possibly fractional) to model space.
    pub fn point(&self, p: [f64; 3]) -> Point3 {
        std::array::from_fn(|a| ((p[a] / FRAC as f64 + self.first[a] as f64 + 0.5) * self.h) as f32)
    }
}

type Point3f = [f64; 3];
