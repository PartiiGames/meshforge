//! Penetration-free truncation of each substep's motion (`truncate`): the
//! planar truncation of "Divide and Truncate" (A. H. Chen, J. Hsu,
//! Y. Ayman, M. Macklin, SIGGRAPH 2026), as NeDO (J. Zhou, Y. Zhou, Z. Cao,
//! M. Macklin, A. H. Chen, 2026) applies it after every solver iteration,
//! with the per-vertex conservative bound of Vertex Block Descent (Chen et
//! al., SIGGRAPH 2024) and Offset Geometric Contact (Chen et al., SIGGRAPH
//! 2025) for the pairs that are not in the list. Written from the papers
//! and NeDO's description of DAT (its Apache-2.0 code was read for
//! understanding; see NOTICE).
//!
//! The substep starts from a state with no crossing, `prev`, and the solver
//! proposes `x`. Each vertex then moves `prev + f·(x - prev)` with the
//! largest `f` in `[0, 1]` such that:
//!
//! - **Pairs.** For every listed vertex-triangle and edge-edge pair (cloth
//!   against cloth, and cloth against each collider) separated at `prev`, a
//!   plane is found between the two primitives (the axis of their closest
//!   points, else the face normal, the edges' cross product and the
//!   in-plane edge normals: the one with the widest gap whose projections
//!   do not overlap). The gap is divided in proportion to how fast each
//!   side approaches it (at least 5 % to each side), and every vertex may
//!   cover at most `γ = 0.85` of its distance to that plane. Each primitive
//!   is the convex hull of its vertices, so with every vertex on its own
//!   side the two cannot touch: no crossing however the pair moves.
//! - **Bound.** Pairs further apart than the query radius `r` when the
//!   list was found are not listed. Each vertex stays within `ρ = γ·r/2` of
//!   where it was then, plus the motion shared by the whole cloth (the
//!   centre of its displacements' box: a falling sheet does not use the
//!   budget), so two unlisted primitives close by at most `2ρ < r`.
//!   Against static colliders the cloth alone moves: `ρ = γ·r` from where
//!   it was, without the shared motion. The list is found again (from
//!   `prev`) once some vertex is more than `ρ / 2` from its place, so a
//!   substep always has at least `ρ / 2` to move in; `r` is chosen so that
//!   is [`HEADROOM`] substeps at the fastest motion (relative to the
//!   cloth's own for self pairs), between [`BASE_EDGES`] and [`MAX_EDGES`]
//!   contact edges. A vertex faster than that is slowed to it (counted in
//!   [`TruncateStats::speed_limited`]).
//! - **Candidates** are found on a BVH of the cloth's triangles at `prev`
//!   (and each collider's own BVH): every pair of triangles whose boxes are
//!   within `r`, then each vertex against the other triangle and each edge
//!   against the other's edges, kept if closer than `r` (each pair found
//!   once, from the first triangle of its vertex or edge). Pairs that share
//!   a vertex are never listed. When the list would pass
//!   [`SELF_PAIRS_PER_VERTEX`] (or [`COLLIDER_PAIRS_PER_VERTEX`]) per
//!   vertex, `r` is halved and the list found again; at `r` below
//!   1/1024 of its base the truncation lapses until the next list
//!   ([`TruncateStats::lapsed`]).
//!
//! **Triangles.** A quad is protected along both its diagonals (its four
//! corner triangles, both diagonals as edges): a bent quad is exported,
//! measured and drawn split along whichever diagonal suits its shape then
//! (`Mesh::triangulate`), and with both splits kept apart nothing crosses
//! whichever is used. Other polygons are fanned like the solver's own
//! triangles, so an n-gon bent out of plane may still be drawn crossing.
//!
//! A pair already touching or crossing at `prev` (no plane separates it) is
//! skipped: truncation keeps a clean state clean, it does not untangle one.
//!
//! **Determinism.** Each vertex's fraction is the minimum over its pairs
//! and bounds (an exact operation in any order, kept as `f32` bits in an
//! atomic), so the result is the same for any thread count.

// `!(x > 0.0)` also rejects NaN, on purpose.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use std::borrow::Borrow;

use super::collide::ClothCollider;
use crate::math::{add, cross, dot, length, scale, sub, Point3, Vec3};
use crate::weights::bvh::Bvh;

/// Share of the distance to its plane a vertex may cover in one substep
/// (DAT's relaxation ratio).
pub(super) const GAMMA: f32 = 0.85;
/// Least share of a pair's gap each side gets.
const RATIO_MIN: f32 = 0.05;
/// Substeps of motion at the current fastest speed the query radius
/// leaves before the list must be found again.
pub(super) const HEADROOM: f32 = 4.0;
/// Least query radius, in contact edges.
pub(super) const BASE_EDGES: f32 = 0.5;
/// Largest query radius, in contact edges.
pub(super) const MAX_EDGES: f32 = 4.0;
/// Most cloth-cloth pairs per cloth vertex before the radius is halved.
pub const SELF_PAIRS_PER_VERTEX: usize = 64;
/// Most cloth-collider pairs per cloth vertex (all colliders together)
/// before the radius is halved.
pub const COLLIDER_PAIRS_PER_VERTEX: usize = 32;
/// Halvings of the radius before the truncation lapses (1/1024).
const MAX_HALVINGS: u32 = 10;

/// What the truncation did so far.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct TruncateStats {
    /// Cloth-cloth lists found.
    pub self_lists: u32,
    /// Cloth-collider lists found.
    pub collider_lists: u32,
    /// Cloth-cloth pairs (vertex-triangle, edge-edge) in the current list.
    pub self_pairs: (usize, usize),
    /// Cloth-collider pairs in the current lists (cloth vertex against
    /// collider triangle, collider vertex against cloth triangle,
    /// edge-edge).
    pub collider_pairs: (usize, usize, usize),
    /// Vertex-substeps whose motion was cut.
    pub truncated: u64,
    /// Of those, vertex-substeps cut by the bound (moving faster than the
    /// list allows) rather than by a pair.
    pub speed_limited: u64,
    /// Lists that gave up (too many pairs even at the smallest radius):
    /// those substeps were not truncated.
    pub lapsed: u32,
    /// Query radius of the current cloth-cloth list (m).
    pub self_radius: f32,
    /// Substeps truncated.
    pub substeps: u64,
    /// Wall time (s) spent finding the cloth-cloth lists (0 where the
    /// platform has no clock: wasm32-unknown-unknown; so for the others).
    pub time_self_lists: f64,
    /// Wall time (s) spent finding the cloth-collider lists.
    pub time_collider_lists: f64,
    /// Wall time (s) spent cutting by the listed pairs.
    pub time_pairs: f64,
    /// Wall time (s) spent on the motion statistics and the bound.
    pub time_bound: f64,
    /// Of `time_self_lists`, building the cloth's triangle BVH.
    pub time_self_bvh: f64,
    /// Cloth-cloth searches (a list found after `k` halvings counts
    /// `k + 1`).
    pub self_searches: u64,
    /// Triangle pairs whose boxes overlapped in those searches.
    pub self_candidates: u64,
    /// Exact distance tests (vertex-triangle and edge-edge) in them.
    pub self_tests: u64,
}

/// A wall-clock start (none on wasm32-unknown-unknown, where
/// `Instant::now` panics).
#[derive(Clone, Copy)]
struct Tick(#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))] std::time::Instant);

impl Tick {
    #[inline]
    fn now() -> Tick {
        Tick(
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            std::time::Instant::now(),
        )
    }
    /// Seconds since `self`; restarts it.
    #[inline]
    fn lap(&mut self) -> f64 {
        let n = Tick::now();
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        let s = n.0.duration_since(self.0).as_secs_f64();
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        let s = 0.0;
        *self = n;
        s
    }
}

/// Per-vertex fractions (`f32` bits; atomics so pairs may cut them in
/// parallel).
#[derive(Debug)]
struct Fracs(Vec<AtomicU32>);

impl Clone for Fracs {
    fn clone(&self) -> Self {
        Fracs(self.0.iter().map(|a| AtomicU32::new(a.load(Ordering::Relaxed))).collect())
    }
}

/// Collider pairs of one collider. Each keeps a collider triangle its
/// collider primitive lies in (the first found), whose plane is the pair's
/// first axis.
#[derive(Clone, Debug, Default)]
struct ColPairs {
    /// Cloth vertex, collider triangle.
    vt: Vec<(u32, u32)>,
    /// Collider vertex, cloth triangle, collider triangle.
    tv: Vec<(u32, u32, u32)>,
    /// Cloth edge, collider edge (its two vertices, ascending), collider
    /// triangle.
    ee: Vec<(u32, u32, u32, u32)>,
}

/// Truncation state of one cloth.
#[derive(Clone, Debug)]
pub(super) struct Truncate {
    tris: Vec<[u32; 3]>,
    /// The mesh face each triangle comes from, and each face's vertices:
    /// `face_verts[face_start[f]..face_start[f + 1]]`.
    tri_face: Vec<u32>,
    face_start: Vec<u32>,
    face_verts: Vec<u32>,
    edges: Vec<[u32; 2]>,
    /// The faces of each edge (at most two kept; `u32::MAX`: none).
    edge_faces: Vec<[u32; 2]>,
    tri_edges: Vec<[u32; 3]>,
    /// First triangle of each vertex slot (`u32::MAX`: in none).
    vert_first: Vec<u32>,
    /// First triangle of each edge.
    edge_first: Vec<u32>,
    /// Vertex slots in some triangle.
    live: Vec<u32>,
    /// Contact edge (m).
    edge: f32,
    /// Least collider query radius (m).
    col_base: f32,
    /// Cloth-cloth list: where the vertices were when it was found
    /// (empty: none yet), radius, pairs.
    anchor: Vec<Point3>,
    r_self: f32,
    /// Largest radius the next cloth-cloth list starts at (0: any): the
    /// last list's radius, doubled if that list used under a quarter of
    /// the cap. A radius the cap halved is not searched again every list;
    /// it grows back, list by list, while the lists stay small.
    r_self_fit: f32,
    /// BVH of the cloth's triangles, refit for each list.
    self_bvh: Option<Bvh>,
    vt: Vec<(u32, u32)>,
    ee: Vec<(u32, u32)>,
    self_lapsed: bool,
    /// Cloth-collider lists: as above, one per collider.
    c_anchor: Vec<Point3>,
    r_col: f32,
    /// As `r_self_fit`, for the cloth-collider lists.
    r_col_fit: f32,
    cols: Vec<ColPairs>,
    col_lapsed: bool,
    /// Set when the colliders may have changed (each frame).
    col_stale: bool,
    /// Fingerprint of the colliders the lists were found against.
    col_print: u64,
    /// Per vertex slot: the fraction of its motion kept, as `f32` bits.
    frac: Fracs,
    pub(super) stats: TruncateStats,
}

impl Truncate {
    /// `edge`: the contact edge (as self-collision's); `thickness`: the
    /// collider distance.
    /// `tri_face`: each triangle's face; face `f`'s vertex loop is
    /// `face_verts[face_start[f]..face_start[f + 1]]`.
    pub(super) fn new(
        n: usize,
        tris: Vec<[u32; 3]>,
        tri_face: Vec<u32>,
        face_start: Vec<u32>,
        face_verts: Vec<u32>,
        edge: f32,
        thickness: f32,
    ) -> Truncate {
        let mut vert_first = vec![u32::MAX; n];
        for (t, tv) in tris.iter().enumerate() {
            for &v in tv {
                if vert_first[v as usize] == u32::MAX {
                    vert_first[v as usize] = t as u32;
                }
            }
        }
        // Unique triangle edges, by sorting (edge, triangle, corner).
        let mut all: Vec<(u32, u32, u32, u8)> = Vec::with_capacity(tris.len() * 3);
        for (t, tv) in tris.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (tv[k], tv[(k + 1) % 3]);
                all.push((a.min(b), a.max(b), t as u32, k as u8));
            }
        }
        all.sort_unstable();
        let mut edges: Vec<[u32; 2]> = Vec::new();
        let mut edge_first: Vec<u32> = Vec::new();
        let mut edge_faces: Vec<[u32; 2]> = Vec::new();
        let mut tri_edges = vec![[0u32; 3]; tris.len()];
        for (j, &(a, b, t, k)) in all.iter().enumerate() {
            if j == 0 || (all[j - 1].0, all[j - 1].1) != (a, b) {
                edges.push([a, b]);
                edge_first.push(t);
                edge_faces.push([u32::MAX; 2]);
            }
            let e = edges.len() - 1;
            tri_edges[t as usize][k as usize] = e as u32;
            let f = tri_face[t as usize];
            let ef = &mut edge_faces[e];
            if ef[0] == u32::MAX {
                ef[0] = f;
            } else if ef[0] != f && ef[1] == u32::MAX {
                ef[1] = f;
            }
        }
        drop(all);
        let live: Vec<u32> = (0..n as u32).filter(|&i| vert_first[i as usize] != u32::MAX).collect();
        let edge = if edge > 0.0 && edge.is_finite() { edge } else { 1e-3 };
        Truncate {
            tris,
            tri_face,
            face_start,
            face_verts,
            edges,
            edge_faces,
            tri_edges,
            vert_first,
            edge_first,
            live,
            edge,
            col_base: (2.0 * thickness).max(BASE_EDGES * edge),
            anchor: Vec::new(),
            r_self: 0.0,
            r_self_fit: 0.0,
            self_bvh: None,
            vt: Vec::new(),
            ee: Vec::new(),
            self_lapsed: false,
            c_anchor: Vec::new(),
            r_col: 0.0,
            r_col_fit: 0.0,
            cols: Vec::new(),
            col_lapsed: false,
            col_stale: true,
            col_print: 0,
            frac: Fracs((0..n).map(|_| AtomicU32::new(1.0f32.to_bits())).collect()),
            stats: TruncateStats::default(),
        }
    }

    pub(super) fn memory_bytes(&self) -> usize {
        self.tris.capacity() * 12
            + (self.tri_face.capacity() + self.face_start.capacity() + self.face_verts.capacity()) * 4
            + self.edges.capacity() * 8
            + self.edge_faces.capacity() * 8
            + self.tri_edges.capacity() * 12
            + (self.vert_first.capacity() + self.edge_first.capacity() + self.live.capacity()) * 4
            + (self.anchor.capacity() + self.c_anchor.capacity()) * 12
            + (self.vt.capacity() + self.ee.capacity()) * 8
            + self
                .cols
                .iter()
                .map(|c| c.vt.capacity() * 8 + c.tv.capacity() * 12 + c.ee.capacity() * 16)
                .sum::<usize>()
            + self.frac.0.capacity() * 4
            + self.self_bvh.as_ref().map_or(0, |b| b.memory_bytes())
    }

    /// The colliders may differ from here on (a new frame).
    pub(super) fn colliders_changed(&mut self) {
        self.col_stale = true;
    }

    /// Cuts each vertex's motion `prev -> x` so nothing crosses (see the
    /// module notes). `free`: the vertices that move.
    ///
    /// Only colliders still this frame are guarded (static ones, and moving
    /// ones holding still): a collider moving within the frame is left to
    /// the solver's own collision.
    pub(super) fn apply<C: Borrow<ClothCollider>>(
        &mut self,
        x: &mut [Point3],
        prev: &[Point3],
        free: &[u32],
        colliders: &[C],
    ) {
        if free.is_empty() || self.tris.is_empty() {
            return;
        }
        let colliders: Vec<&ClothCollider> =
            colliders.iter().map(|c| c.borrow()).filter(|c| c.is_still()).collect();
        let colliders = &colliders[..];
        let mut tick = Tick::now();
        self.stats.substeps += 1;
        // Motion this substep: the box of the displacements, its centre
        // (shared motion) and the largest motion away from it and overall.
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        let mut dmax2 = 0.0f32;
        for &i in free {
            let d = sub(x[i as usize], prev[i as usize]);
            for k in 0..3 {
                lo[k] = lo[k].min(d[k]);
                hi[k] = hi[k].max(d[k]);
            }
            dmax2 = dmax2.max(dot(d, d));
        }
        if !(dmax2 > 0.0) {
            return;
        }
        let dc = scale(add(lo, hi), 0.5);
        let mut drel2 = 0.0f32;
        for &i in free {
            let d = sub(sub(x[i as usize], prev[i as usize]), dc);
            drel2 = drel2.max(dot(d, d));
        }
        // Cloth-cloth list: still good while every vertex at `prev` is
        // within rho / 2 of its anchor plus the shared drift.
        let shift = self.drift(prev);
        let rho_s = GAMMA * self.r_self * 0.5;
        self.stats.time_bound += tick.lap();
        if self.anchor.is_empty() || shift.1 > 0.25 * rho_s * rho_s || self.self_lapsed && shift.1 > 0.0 {
            let mut r = (4.0 * HEADROOM * drel2.sqrt() / GAMMA).clamp(BASE_EDGES * self.edge, MAX_EDGES * self.edge);
            if self.r_self_fit > 0.0 {
                r = r.min(self.r_self_fit);
            }
            self.find_self(prev, r);
        }
        self.stats.time_self_lists += tick.lap();
        let shift = self.drift(prev).0;
        let rho_s = GAMMA * self.r_self * 0.5;
        // Cloth-collider lists: still good while every vertex is within
        // rho / 2 of its anchor.
        let rho_c = GAMMA * self.r_col;
        let col_far = !self.c_anchor.is_empty() && {
            let lim = 0.25 * rho_c * rho_c;
            self.live.iter().any(|&i| {
                let d = sub(prev[i as usize], self.c_anchor[i as usize]);
                dot(d, d) > lim
            })
        };
        if self.col_stale && !colliders.is_empty() {
            // A new frame: the lists stand if no collider moved.
            let print = fingerprint(colliders);
            if print == self.col_print && self.cols.len() == colliders.len() {
                self.col_stale = false;
            }
            self.col_print = print;
        }
        if colliders.is_empty() {
            self.cols.clear();
            self.c_anchor = Vec::new();
            self.col_stale = false;
        } else if self.col_stale || self.c_anchor.is_empty() || col_far || self.cols.len() != colliders.len() {
            let mut r = (2.0 * HEADROOM * dmax2.sqrt() / GAMMA)
                .clamp(self.col_base, MAX_EDGES * self.edge.max(self.col_base));
            if self.r_col_fit > 0.0 {
                r = r.min(self.r_col_fit);
            }
            self.find_colliders(prev, colliders, r);
            self.col_stale = false;
        }
        self.stats.time_collider_lists += tick.lap();
        let rho_c = GAMMA * self.r_col;
        let one = 1.0f32.to_bits();
        for &i in free {
            self.frac.0[i as usize].store(one, Ordering::Relaxed);
        }
        let frac = &self.frac.0;
        let tris = &self.tris;
        let edges = &self.edges;
        let (xr, pr) = (&*x, prev);
        let cut = |v: u32, t: f32| {
            if t < 1.0 {
                frac[v as usize].fetch_min(t.max(0.0).to_bits(), Ordering::Relaxed);
            }
        };
        let pt = |v: u32| Pt {
            p: pr[v as usize],
            d: sub(xr[v as usize], pr[v as usize]),
            id: v,
        };
        if !self.self_lapsed {
            par_each(&self.vt, |&(v, t)| {
                let tv = tris[t as usize];
                let q = [pt(tv[0]), pt(tv[1]), pt(tv[2])];
                pair(&[pt(v)], &q, Kind::Vt, tri_normal(q[0].p, q[1].p, q[2].p), &cut);
            });
            par_each(&self.ee, |&(a, b)| {
                let (ea, eb) = (edges[a as usize], edges[b as usize]);
                let (a, b) = ([pt(ea[0]), pt(ea[1])], [pt(eb[0]), pt(eb[1])]);
                let hint = cross(sub(a[1].p, a[0].p), sub(b[1].p, b[0].p));
                pair(&a, &b, Kind::Ee, hint, &cut);
            });
        }
        if !self.col_lapsed {
            for (c, cp) in colliders.iter().zip(&self.cols) {
                let (cpos, ctri) = (c.points(), c.triangles());
                let st = |q: u32| Pt {
                    p: cpos[q as usize],
                    d: [0.0; 3],
                    id: u32::MAX,
                };
                // A static collider's primitives lie in the plane of the
                // collider triangle that listed them: the first axis.
                let plane = |u: u32| {
                    let q = ctri[u as usize];
                    tri_normal(cpos[q[0] as usize], cpos[q[1] as usize], cpos[q[2] as usize])
                };
                par_each(&cp.vt, |&(v, u)| {
                    let q = ctri[u as usize];
                    pair(&[pt(v)], &[st(q[0]), st(q[1]), st(q[2])], Kind::Vt, plane(u), &cut);
                });
                par_each(&cp.tv, |&(q, t, u)| {
                    let tv = tris[t as usize];
                    pair(&[st(q)], &[pt(tv[0]), pt(tv[1]), pt(tv[2])], Kind::Vt, plane(u), &cut);
                });
                par_each(&cp.ee, |&(a, q0, q1, u)| {
                    let ea = edges[a as usize];
                    pair(&[pt(ea[0]), pt(ea[1])], &[st(q0), st(q1)], Kind::Ee, plane(u), &cut);
                });
            }
        }
        self.stats.time_pairs += tick.lap();
        // The bounds, then the cut.
        let (anchor, c_anchor) = (&self.anchor, &self.c_anchor);
        let (self_on, col_on) = (!self.self_lapsed, !self.col_lapsed && !c_anchor.is_empty());
        let (mut truncated, mut limited) = (0u64, 0u64);
        for &i in free {
            let iu = i as usize;
            let d = sub(x[iu], prev[iu]);
            let mut f = f32::from_bits(frac[iu].load(Ordering::Relaxed));
            let mut fb = 1.0f32;
            if self_on {
                fb = fb.min(ball(sub(sub(prev[iu], anchor[iu]), shift), d, rho_s));
            }
            if col_on {
                fb = fb.min(ball(sub(prev[iu], c_anchor[iu]), d, rho_c));
            }
            if fb < f {
                f = fb;
                limited += 1;
            }
            if f < 1.0 {
                truncated += 1;
                x[iu] = add(prev[iu], scale(d, f));
            }
        }
        self.stats.truncated += truncated;
        self.stats.speed_limited += limited;
        self.stats.time_bound += tick.lap();
    }

    /// The motion every live vertex shares since the cloth-cloth list was
    /// found (centre of the box of `prev - anchor`) and the largest squared
    /// distance of a vertex from its anchor plus that.
    fn drift(&self, prev: &[Point3]) -> (Vec3, f32) {
        if self.anchor.is_empty() {
            return ([0.0; 3], f32::INFINITY);
        }
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for &i in &self.live {
            let d = sub(prev[i as usize], self.anchor[i as usize]);
            for k in 0..3 {
                lo[k] = lo[k].min(d[k]);
                hi[k] = hi[k].max(d[k]);
            }
        }
        let c = scale(add(lo, hi), 0.5);
        let mut m = 0.0f32;
        for &i in &self.live {
            let d = sub(sub(prev[i as usize], self.anchor[i as usize]), c);
            m = m.max(dot(d, d));
        }
        (c, m)
    }

    /// Finds the cloth-cloth pairs closer than `r` at `prev`, halving `r`
    /// while there are too many.
    fn find_self(&mut self, prev: &[Point3], mut r: f32) {
        self.stats.self_lists += 1;
        self.anchor.clear();
        self.anchor.extend_from_slice(prev);
        self.vt = Vec::new();
        self.ee = Vec::new();
        let cap = SELF_PAIRS_PER_VERTEX * self.live.len().max(1);
        let floor = BASE_EDGES * self.edge / (1u32 << MAX_HALVINGS) as f32;
        let mut tick = Tick::now();
        let bvh = match self.self_bvh.take() {
            Some(mut b) => {
                b.refit(prev, &self.tris);
                b
            }
            None => Bvh::new(prev, &self.tris),
        };
        self.stats.time_self_bvh += tick.lap();
        loop {
            self.stats.self_searches += 1;
            let counts = (AtomicU64::new(0), AtomicU64::new(0));
            let found = self.self_pairs(prev, &bvh, r, cap, &counts);
            self.stats.self_candidates += counts.0.into_inner();
            self.stats.self_tests += counts.1.into_inner();
            match found {
                Some((vt, ee)) => {
                    self.vt = vt;
                    self.ee = ee;
                    self.self_lapsed = false;
                    break;
                }
                None if r * 0.5 >= floor => r *= 0.5,
                None => {
                    self.self_lapsed = true;
                    self.stats.lapsed += 1;
                    break;
                }
            }
        }
        self.r_self = r;
        let roomy = 4 * (self.vt.len() + self.ee.len()) < cap;
        self.r_self_fit = if self.self_lapsed { 0.0 } else if roomy { 2.0 * r } else { r };
        self.self_bvh = Some(bvh);
        self.stats.self_radius = r;
        self.stats.self_pairs = (self.vt.len(), self.ee.len());
    }

    /// True if every vertex of `vs` is a corner of face `f`: a pair within
    /// one face is the face's own bending (a quad's two diagonals, a corner
    /// against the triangle of the other three), never a contact.
    fn in_face(&self, f: u32, vs: &[u32]) -> bool {
        let fv = &self.face_verts[self.face_start[f as usize] as usize..self.face_start[f as usize + 1] as usize];
        vs.iter().all(|v| fv.contains(v))
    }

    /// The pairs closer than `r`, or `None` past `cap`.
    #[allow(clippy::type_complexity)]
    fn self_pairs(
        &self,
        x: &[Point3],
        bvh: &Bvh,
        r: f32,
        cap: usize,
        counts: &(AtomicU64, AtomicU64),
    ) -> Option<(Vec<(u32, u32)>, Vec<(u32, u32)>)> {
        let count = AtomicUsize::new(0);
        let over = AtomicBool::new(false);
        let (tris, edges, te) = (&self.tris, &self.edges, &self.tri_edges);
        let (vf, ef) = (&self.vert_first, &self.edge_first);
        let per = collect_chunks(tris.len(), |t0, t1| {
            let mut vt: Vec<(u32, u32)> = Vec::new();
            let mut ee: Vec<(u32, u32)> = Vec::new();
            let (mut cand, mut tests) = (0u64, 0u64);
            for t in t0..t1 {
                if over.load(Ordering::Relaxed) {
                    break;
                }
                let tv = tris[t];
                let q = tv.map(|v| x[v as usize]);
                let (bl, bh) = tri_box(q, r);
                if !bl.iter().chain(&bh).all(|c| c.is_finite()) {
                    continue;
                }
                let t32 = t as u32;
                let before = vt.len() + ee.len();
                // Each unordered triangle pair once, from its lower index
                // (box overlap is symmetric): the vertices and edges each
                // triangle owns against the other's.
                bvh.for_each_box_overlap(bl, bh, |u| {
                    if u <= t32 {
                        return;
                    }
                    cand += 1;
                    let uv = tris[u as usize];
                    let qu = uv.map(|v| x[v as usize]);
                    for (own, me, other, q_other, o) in [(t32, tv, uv, qu, u), (u, uv, tv, q, t32)] {
                        for &v in &me {
                            if vf[v as usize] == own
                                && !other.contains(&v)
                                && !self.in_face(self.tri_face[o as usize], &[v])
                                && {
                                    tests += 1;
                                    dist2_point_tri(x[v as usize], q_other) < r * r
                                }
                            {
                                vt.push((v, o));
                            }
                        }
                    }
                    for &a in &te[t] {
                        if ef[a as usize] != t32 {
                            continue;
                        }
                        let ea = edges[a as usize];
                        for &b in &te[u as usize] {
                            if ef[b as usize] != u {
                                continue;
                            }
                            let eb = edges[b as usize];
                            if eb.contains(&ea[0]) || eb.contains(&ea[1]) {
                                continue;
                            }
                            if self.edge_faces[a as usize]
                                .iter()
                                .any(|&f| f != u32::MAX && self.in_face(f, &eb))
                            {
                                continue;
                            }
                            let pa = ea.map(|v| x[v as usize]);
                            let pb = eb.map(|v| x[v as usize]);
                            tests += 1;
                            if dist2_seg_seg(pa[0], pa[1], pb[0], pb[1]) < r * r {
                                ee.push((a.min(b), a.max(b)));
                            }
                        }
                    }
                });
                let added = vt.len() + ee.len() - before;
                if added > 0 && count.fetch_add(added, Ordering::Relaxed) + added > cap {
                    over.store(true, Ordering::Relaxed);
                }
            }
            counts.0.fetch_add(cand, Ordering::Relaxed);
            counts.1.fetch_add(tests, Ordering::Relaxed);
            (vt, ee)
        });
        if over.load(Ordering::Relaxed) {
            return None;
        }
        let nv = per.iter().map(|p| p.0.len()).sum();
        let ne = per.iter().map(|p| p.1.len()).sum();
        let mut vt = Vec::with_capacity(nv);
        let mut ee = Vec::with_capacity(ne);
        for (a, b) in per {
            vt.extend_from_slice(&a);
            ee.extend_from_slice(&b);
        }
        Some((vt, ee))
    }

    /// Finds the cloth-collider pairs closer than `r` at `prev`, halving
    /// `r` while there are too many.
    fn find_colliders(&mut self, prev: &[Point3], colliders: &[&ClothCollider], mut r: f32) {
        self.stats.collider_lists += 1;
        self.c_anchor.clear();
        self.c_anchor.extend_from_slice(prev);
        self.cols = Vec::new();
        let cap = COLLIDER_PAIRS_PER_VERTEX * self.live.len().max(1);
        let floor = self.col_base / (1u32 << MAX_HALVINGS) as f32;
        loop {
            let count = AtomicUsize::new(0);
            let over = AtomicBool::new(false);
            let mut cols = Vec::with_capacity(colliders.len());
            for c in colliders {
                cols.push(self.collider_pairs(prev, c, r, cap, &count, &over));
                if over.load(Ordering::Relaxed) {
                    break;
                }
            }
            if !over.load(Ordering::Relaxed) {
                self.cols = cols;
                self.col_lapsed = false;
                break;
            }
            drop(cols);
            if r * 0.5 >= floor {
                r *= 0.5;
            } else {
                self.col_lapsed = true;
                self.stats.lapsed += 1;
                break;
            }
        }
        self.r_col = r;
        let listed: usize = self.cols.iter().map(|c| c.vt.len() + c.tv.len() + c.ee.len()).sum();
        let roomy = 4 * listed < cap;
        self.r_col_fit = if self.col_lapsed { 0.0 } else if roomy { 2.0 * r } else { r };
        let mut s = (0, 0, 0);
        for c in &self.cols {
            s.0 += c.vt.len();
            s.1 += c.tv.len();
            s.2 += c.ee.len();
        }
        self.stats.collider_pairs = s;
    }

    fn collider_pairs(
        &self,
        x: &[Point3],
        c: &ClothCollider,
        r: f32,
        cap: usize,
        count: &AtomicUsize,
        over: &AtomicBool,
    ) -> ColPairs {
        let (tris, edges, te) = (&self.tris, &self.edges, &self.tri_edges);
        let (vf, ef) = (&self.vert_first, &self.edge_first);
        let (cpos, ctri) = (c.points(), c.triangles());
        let per = collect_chunks(tris.len(), |t0, t1| {
            let mut out = ColPairs::default();
            for t in t0..t1 {
                if over.load(Ordering::Relaxed) {
                    break;
                }
                let tv = tris[t];
                let q = tv.map(|v| x[v as usize]);
                let (bl, bh) = tri_box(q, r);
                if !bl.iter().chain(&bh).all(|c| c.is_finite()) {
                    continue;
                }
                let t32 = t as u32;
                let before = out.vt.len() + out.tv.len() + out.ee.len();
                c.bvh().for_each_box_overlap(bl, bh, |u| {
                    let uv = ctri[u as usize];
                    let qu = uv.map(|v| cpos[v as usize]);
                    for &v in &tv {
                        if vf[v as usize] == t32 && dist2_point_tri(x[v as usize], qu) < r * r {
                            out.vt.push((v, u));
                        }
                    }
                    for &w in &uv {
                        if dist2_point_tri(cpos[w as usize], q) < r * r {
                            out.tv.push((w, t32, u));
                        }
                    }
                    for &a in &te[t] {
                        if ef[a as usize] != t32 {
                            continue;
                        }
                        let ea = edges[a as usize];
                        for k in 0..3 {
                            let (w0, w1) = (uv[k], uv[(k + 1) % 3]);
                            let (w0, w1) = (w0.min(w1), w0.max(w1));
                            if dist2_seg_seg(x[ea[0] as usize], x[ea[1] as usize], cpos[w0 as usize], cpos[w1 as usize])
                                < r * r
                            {
                                out.ee.push((a, w0, w1, u));
                            }
                        }
                    }
                });
                let added = out.vt.len() + out.tv.len() + out.ee.len() - before;
                if added > 0 && count.fetch_add(added, Ordering::Relaxed) + added > cap {
                    over.store(true, Ordering::Relaxed);
                }
            }
            // Collider vertices and edges are shared by several triangles:
            // one pair each, with the lowest collider triangle.
            dedup_col(&mut out);
            out
        });
        let mut all = ColPairs::default();
        for p in per {
            all.vt.extend_from_slice(&p.vt);
            all.tv.extend_from_slice(&p.tv);
            all.ee.extend_from_slice(&p.ee);
        }
        // Across chunks too.
        dedup_col(&mut all);
        all.vt.shrink_to_fit();
        all.tv.shrink_to_fit();
        all.ee.shrink_to_fit();
        all
    }
}

/// One vertex of a pair: start position, proposed motion, slot
/// (`u32::MAX`: a static collider vertex).
#[derive(Clone, Copy)]
struct Pt {
    p: Point3,
    d: Vec3,
    id: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// One vertex (`pos`) against a triangle (`neg`).
    Vt,
    /// An edge against an edge.
    Ee,
}

/// Cuts the motions of one pair so neither crosses the plane dividing them
/// (see the module notes). `pos` goes to the plane's positive side.
///
/// `hint` (zero: none) is a cheap first axis (a face normal, the edges'
/// cross product, a static collider's face plane): when the plane it gives
/// needs no cut, the pair is done. That plane is as good a certificate as
/// any (every vertex stays on its side, so the two hulls never meet); only
/// when it would cut is the widest-gap plane looked for.
#[inline]
fn pair(pos: &[Pt], neg: &[Pt], kind: Kind, hint: Vec3, cut: &impl Fn(u32, f32)) {
    // Swept boxes apart (with a little room): no contact this substep.
    let (al, ah) = swept_box(pos);
    let (bl, bh) = swept_box(neg);
    let scale_ = al
        .iter()
        .chain(&ah)
        .chain(&bl)
        .chain(&bh)
        .fold(1.0f32, |m, c| m.max(c.abs()));
    let eps = (4.0 * f32::EPSILON * scale_).max(1e-6);
    if (0..3).any(|k| al[k] > bh[k] + 2.0 * eps || bl[k] > ah[k] + 2.0 * eps) {
        return;
    }
    if pos.iter().chain(neg).all(|q| q.d == [0.0; 3]) {
        return;
    }
    let pp: [Point3; 3] = std::array::from_fn(|k| pos[k.min(pos.len() - 1)].p);
    let np: [Point3; 3] = std::array::from_fn(|k| neg[k.min(neg.len() - 1)].p);
    if let Some(sep) = certify(hint, &pp[..pos.len()], &np[..neg.len()]) {
        if sep.3 >= 2.0 * eps && !cuts(pos, neg, sep, eps, &|_, _| {}) {
            return;
        }
    }
    let sep = match kind {
        Kind::Vt => vt_separator(pp[0], [np[0], np[1], np[2]], eps),
        Kind::Ee => ee_separator([pp[0], pp[1]], [np[0], np[1]], eps),
    };
    let Some(sep) = sep else {
        return;
    };
    cuts(pos, neg, sep, eps, cut);
}

/// Cuts each vertex of the pair at the plane through the gap of `sep`
/// (divided by how fast each side comes at it). True if any vertex is cut.
#[inline]
fn cuts(pos: &[Pt], neg: &[Pt], sep: (Vec3, Point3, f32, f32), eps: f32, cut: &impl Fn(u32, f32)) -> bool {
    let (n, o, neg_max, gap) = sep;
    // Divide the gap by how fast each side comes at it.
    let pos_app = pos.iter().map(|q| -dot(n, q.d)).fold(0.0f32, f32::max);
    let neg_app = neg.iter().map(|q| dot(n, q.d)).fold(0.0f32, f32::max);
    let mut ratio = 0.5;
    if gap >= 2.0 * eps {
        let total = pos_app + neg_app;
        if total > 0.0 {
            ratio = neg_app / total;
        }
        let lo = RATIO_MIN.max(eps / gap);
        ratio = ratio.clamp(lo, 1.0 - lo);
    }
    let plane = neg_max + ratio * gap;
    let mut any = false;
    for q in pos {
        if q.id != u32::MAX {
            let s0 = dot(n, sub(q.p, o)) - plane - eps;
            let t = plane_t(s0, s0 + dot(n, q.d));
            any |= t < 1.0;
            cut(q.id, t);
        }
    }
    for q in neg {
        if q.id != u32::MAX {
            let s0 = plane - dot(n, sub(q.p, o)) - eps;
            let t = plane_t(s0, s0 - dot(n, q.d));
            any |= t < 1.0;
            cut(q.id, t);
        }
    }
    any
}

/// Share of a motion that keeps a signed distance `s0 -> s1` (to the
/// plane, positive on the vertex's side) from crossing zero: at most
/// [`GAMMA`] of the way there.
#[inline]
fn plane_t(s0: f32, s1: f32) -> f32 {
    if !(s0 >= 0.0) {
        // Already inside the margin: it may only move away.
        return if s1 >= s0 { 1.0 } else { 0.0 };
    }
    if s1 >= 0.0 {
        return 1.0;
    }
    (s0 / (s0 - s1) * GAMMA).clamp(0.0, 1.0)
}

/// Largest `f` in `[0, 1]` with `|o + f·d| <= rho` (`|o| < rho`).
#[inline]
fn ball(o: Vec3, d: Vec3, rho: f32) -> f32 {
    let e = add(o, d);
    if dot(e, e) <= rho * rho {
        return 1.0;
    }
    let a = dot(d, d);
    if !(a > 0.0) {
        return 1.0;
    }
    let b = 2.0 * dot(o, d);
    let c = dot(o, o) - rho * rho;
    if !(c < 0.0) {
        return 0.0;
    }
    let disc = (b * b - 4.0 * a * c).max(0.0).sqrt();
    // The positive root, without cancellation.
    let root = if b >= 0.0 { -2.0 * c / (b + disc) } else { (-b + disc) / (2.0 * a) };
    root.clamp(0.0, 1.0)
}

/// FNV-1a over the colliders' vertex positions and triangles.
fn fingerprint(colliders: &[&ClothCollider]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |w: u32| {
        for b in w.to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for c in colliders {
        eat(c.points().len() as u32);
        for p in c.points() {
            p.iter().for_each(|v| eat(v.to_bits()));
        }
        eat(c.triangles().len() as u32);
        for t in c.triangles() {
            t.iter().for_each(|&v| eat(v));
        }
    }
    h
}

/// One pair per collider vertex or edge and cloth primitive, the one with
/// the lowest collider triangle (the same for any chunking).
fn dedup_col(c: &mut ColPairs) {
    c.tv.sort_unstable();
    c.tv.dedup_by_key(|p| (p.0, p.1));
    c.ee.sort_unstable();
    c.ee.dedup_by_key(|p| (p.0, p.1, p.2));
}

/// The (unnormalised) normal of a triangle.
#[inline]
fn tri_normal(a: Point3, b: Point3, c: Point3) -> Vec3 {
    cross(sub(b, a), sub(c, a))
}

fn swept_box(q: &[Pt]) -> ([f32; 3], [f32; 3]) {
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for v in q {
        let e = add(v.p, v.d);
        for k in 0..3 {
            lo[k] = lo[k].min(v.p[k]).min(e[k]);
            hi[k] = hi[k].max(v.p[k]).max(e[k]);
        }
    }
    (lo, hi)
}

fn tri_box(q: [Point3; 3], r: f32) -> ([f32; 3], [f32; 3]) {
    let mut lo = [0.0f32; 3];
    let mut hi = [0.0f32; 3];
    for k in 0..3 {
        lo[k] = q[0][k].min(q[1][k]).min(q[2][k]) - r;
        hi[k] = q[0][k].max(q[1][k]).max(q[2][k]) + r;
    }
    (lo, hi)
}

/// `axis` (either way round) as a separating direction: unit `n` with
/// every `pos` point past every `neg` point along it. Returns `n`, the
/// origin `o` projections are taken from, the furthest `neg` projection
/// and the gap.
#[inline]
fn certify(axis: Vec3, pos: &[Point3], neg: &[Point3]) -> Option<(Vec3, Point3, f32, f32)> {
    let l = length(axis);
    if !(l > 1e-12) {
        return None;
    }
    let o = neg[0];
    for s in [1.0f32, -1.0] {
        let n = scale(axis, s / l);
        let pmin = pos.iter().map(|&p| dot(n, sub(p, o))).fold(f32::INFINITY, f32::min);
        let nmax = neg.iter().map(|&p| dot(n, sub(p, o))).fold(f32::NEG_INFINITY, f32::max);
        let gap = pmin - nmax;
        if gap > 0.0 {
            return Some((n, o, nmax, gap));
        }
    }
    None
}

/// Keeps the candidate with the widest gap.
#[inline]
fn widest(
    best: Option<(Vec3, Point3, f32, f32)>,
    c: Option<(Vec3, Point3, f32, f32)>,
) -> Option<(Vec3, Point3, f32, f32)> {
    match (best, c) {
        (Some(b), Some(c)) if c.3 > b.3 => Some(c),
        (None, c) => c,
        (b, _) => b,
    }
}

/// A plane between point `v` (positive side) and triangle `t`.
fn vt_separator(v: Point3, t: [Point3; 3], eps: f32) -> Option<(Vec3, Point3, f32, f32)> {
    let c = closest_on_tri(v, t);
    let first = certify(sub(v, c), &[v], &t);
    if first.is_some_and(|f| f.3 >= 2.0 * eps) {
        return first;
    }
    let fnrm = cross(sub(t[1], t[0]), sub(t[2], t[0]));
    let mut best = first;
    for axis in [
        fnrm,
        cross(fnrm, sub(t[1], t[0])),
        cross(fnrm, sub(t[2], t[0])),
        cross(fnrm, sub(t[2], t[1])),
    ] {
        best = widest(best, certify(axis, &[v], &t));
    }
    best
}

/// A plane between edge `a` (positive side) and edge `b`.
fn ee_separator(a: [Point3; 2], b: [Point3; 2], eps: f32) -> Option<(Vec3, Point3, f32, f32)> {
    let (pa, pb) = closest_seg_seg(a[0], a[1], b[0], b[1]);
    let axis0 = sub(pa, pb);
    let first = certify(axis0, &a, &b);
    if first.is_some_and(|f| f.3 >= 2.0 * eps) {
        return first;
    }
    let (da, db) = (sub(a[1], a[0]), sub(b[1], b[0]));
    let mut best = first;
    let mut try_axis = |axis: Vec3| best = widest(best, certify(axis, &a, &b));
    let cr = cross(da, db);
    if dot(cr, cr) > 1e-8 * dot(da, da) * dot(db, db) {
        try_axis(cr);
    }
    try_axis(sub(a[0], closest_on_seg(a[0], b[0], b[1])));
    try_axis(sub(a[1], closest_on_seg(a[1], b[0], b[1])));
    try_axis(sub(closest_on_seg(b[0], a[0], a[1]), b[0]));
    try_axis(sub(closest_on_seg(b[1], a[0], a[1]), b[1]));
    let (la, lb) = (dot(da, da), dot(db, db));
    if la > 0.0 {
        try_axis(sub(axis0, scale(da, dot(axis0, da) / la)));
    }
    if lb > 0.0 {
        try_axis(sub(axis0, scale(db, dot(axis0, db) / lb)));
    }
    best
}

fn closest_on_seg(p: Point3, a: Point3, b: Point3) -> Point3 {
    let d = sub(b, a);
    let l = dot(d, d);
    if !(l > 0.0) {
        return a;
    }
    add(a, scale(d, (dot(sub(p, a), d) / l).clamp(0.0, 1.0)))
}

/// Closest point of triangle `t` to `p` (by the Voronoi regions of its
/// corners and edges; Ericson, "Real-Time Collision Detection", 5.1.5).
fn closest_on_tri(p: Point3, t: [Point3; 3]) -> Point3 {
    let [a, b, c] = t;
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let den = d1 - d3;
        return if den > 0.0 { add(a, scale(ab, d1 / den)) } else { a };
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let den = d2 - d6;
        return if den > 0.0 { add(a, scale(ac, d2 / den)) } else { a };
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let den = (d4 - d3) + (d5 - d6);
        return if den > 0.0 { add(b, scale(sub(c, b), (d4 - d3) / den)) } else { b };
    }
    let den = va + vb + vc;
    if !(den != 0.0) || !den.is_finite() {
        // Degenerate: the closest of its edges.
        let cands = [closest_on_seg(p, a, b), closest_on_seg(p, b, c), closest_on_seg(p, c, a)];
        let mut best = cands[0];
        for q in &cands[1..] {
            if dot(sub(p, *q), sub(p, *q)) < dot(sub(p, best), sub(p, best)) {
                best = *q;
            }
        }
        return best;
    }
    let (v, w) = (vb / den, vc / den);
    add(a, add(scale(ab, v), scale(ac, w)))
}

fn dist2_point_tri(p: Point3, t: [Point3; 3]) -> f32 {
    let d = sub(p, closest_on_tri(p, t));
    dot(d, d)
}

/// Closest points of segments `p0 p1` and `q0 q1` (Ericson 5.1.9).
fn closest_seg_seg(p0: Point3, p1: Point3, q0: Point3, q1: Point3) -> (Point3, Point3) {
    let (d1, d2, r) = (sub(p1, p0), sub(q1, q0), sub(p0, q0));
    let (a, e, f) = (dot(d1, d1), dot(d2, d2), dot(d2, r));
    let tiny = 1e-20f32;
    let (s, t);
    if a <= tiny && e <= tiny {
        return (p0, q0);
    }
    if a <= tiny {
        s = 0.0;
        t = (f / e).clamp(0.0, 1.0);
    } else {
        let c = dot(d1, r);
        if e <= tiny {
            t = 0.0;
            s = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = dot(d1, d2);
            let den = a * e - b * b;
            let mut s0 = if den > 0.0 { ((b * f - c * e) / den).clamp(0.0, 1.0) } else { 0.0 };
            let mut t0 = (b * s0 + f) / e;
            if t0 < 0.0 {
                t0 = 0.0;
                s0 = (-c / a).clamp(0.0, 1.0);
            } else if t0 > 1.0 {
                t0 = 1.0;
                s0 = ((b - c) / a).clamp(0.0, 1.0);
            }
            s = s0;
            t = t0;
        }
    }
    (add(p0, scale(d1, s)), add(q0, scale(d2, t)))
}

fn dist2_seg_seg(p0: Point3, p1: Point3, q0: Point3, q1: Point3) -> f32 {
    let (a, b) = closest_seg_seg(p0, p1, q0, q1);
    let d = sub(a, b);
    dot(d, d)
}

/// `f` over every item, in parallel with the `rayon` feature.
fn par_each<T: Sync>(items: &[T], f: impl Fn(&T) + Sync + Send) {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        items.par_iter().with_min_len(1024).for_each(f);
    }
    #[cfg(not(feature = "rayon"))]
    items.iter().for_each(f);
}

/// `f(start, end)` over `0..n` in chunks, results in chunk order (in
/// parallel with the `rayon` feature).
fn collect_chunks<T: Send>(n: usize, f: impl Fn(usize, usize) -> T + Sync + Send) -> Vec<T> {
    const CHUNK: usize = 512;
    let chunks = n.div_ceil(CHUNK);
    let run = |c: usize| f(c * CHUNK, ((c + 1) * CHUNK).min(n));
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        (0..chunks).into_par_iter().map(run).collect()
    }
    #[cfg(not(feature = "rayon"))]
    (0..chunks).map(run).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_t_never_crosses() {
        assert_eq!(plane_t(1.0, 2.0), 1.0);
        assert!((plane_t(1.0, -1.0) - 0.5 * GAMMA).abs() < 1e-6);
        assert_eq!(plane_t(-0.1, -0.2), 0.0);
        assert_eq!(plane_t(-0.1, 0.0), 1.0);
    }

    #[test]
    fn ball_keeps_inside() {
        let f = ball([0.0; 3], [2.0, 0.0, 0.0], 1.0);
        assert!((f - 0.5).abs() < 1e-6);
        assert_eq!(ball([0.1, 0.0, 0.0], [0.1, 0.0, 0.0], 1.0), 1.0);
        let f = ball([0.5, 0.0, 0.0], [0.0, 2.0, 0.0], 1.0);
        let e = add([0.5, 0.0, 0.0], scale([0.0, 2.0, 0.0], f));
        assert!((length(e) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn separators_find_a_gap() {
        let t = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let (n, o, m, g) = vt_separator([0.2, 0.2, 0.3], t, 1e-6).unwrap();
        assert!((g - 0.3).abs() < 1e-5 && n[2] > 0.99);
        assert!(dot(n, sub([0.2, 0.2, 0.3], o)) - m >= g - 1e-5);
        // Crossing edges have no plane.
        assert!(ee_separator(
            [[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            [[0.0, -1.0, 0.0], [0.0, 1.0, 0.0]],
            1e-6
        )
        .is_none());
        let (_, _, _, g) = ee_separator(
            [[-1.0, 0.0, 0.1], [1.0, 0.0, 0.1]],
            [[0.0, -1.0, 0.0], [0.0, 1.0, 0.0]],
            1e-6,
        )
        .unwrap();
        assert!((g - 0.1).abs() < 1e-5);
    }

    #[test]
    fn a_vertex_falling_through_a_triangle_stops_short() {
        let t = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let f = AtomicU32::new(1.0f32.to_bits());
        let cut = |_: u32, t: f32| {
            f.fetch_min(t.max(0.0).to_bits(), Ordering::Relaxed);
        };
        let v = Pt { p: [0.2, 0.2, 0.1], d: [0.0, 0.0, -0.3], id: 0 };
        let st = |p: Point3| Pt { p, d: [0.0; 3], id: u32::MAX };
        pair(&[v], &[st(t[0]), st(t[1]), st(t[2])], Kind::Vt, [0.0; 3], &cut);
        let f = f32::from_bits(f.load(Ordering::Relaxed));
        let z = 0.1 - 0.3 * f;
        assert!(z > 0.0 && f < 1.0, "f {f} z {z}");
    }
}
