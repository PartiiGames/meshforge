//! Collider feature contact (opt-in, [`ClothOptions::edge_contact`]): the
//! vertex contact keeps every cloth *vertex* `thickness` off the colliders,
//! but a collider's sharp edge (a table's rim, a box's corner, the ridge
//! between two bars) or the open border of a thin collider (a base layer's
//! neckline or hem) can still pass between the cloth's vertices, through
//! its triangles. Here those features are sampled into points, and each
//! point is kept `thickness` off the cloth's triangles on the side it is
//! on: the triangle's corners are moved away along its normal, weighted by
//! inverse mass and barycentric weight (the point-triangle contact of
//! Müller, Heidelberger, Hennix, Ratcliff, "Position Based Dynamics", 2007,
//! with the point immovable; the point-triangle half of Bridson, Fedkiw,
//! Anderson, "Robust Treatment of Collisions, Contact and Friction for
//! Cloth Animation", SIGGRAPH 2002, edge-edge contact approximated by the
//! samples along the edge).
//!
//! - **Features.** Every collider edge with one triangle (an open border),
//!   more than two (non-manifold), or two whose faces meet at more than
//!   [`SHARP_DEG`] (a sharp edge, convex or concave), sampled at most
//!   `spacing` apart (half the cloth's mean rest edge) with both ends, at
//!   most [`MAX_EDGE_SAMPLES`] samples an edge, and the colliders'
//!   points capped at [`MAX_POINTS_PER_TRI`] per collider triangle
//!   (sampling coarsens evenly to fit). Static colliders only: a moving
//!   collider's features are not contacts.
//! - **Candidates.** Pairs (point, cloth triangle) whose distance is under
//!   `thickness + margin` (`margin` the cloth's mean rest edge), found on a
//!   grid of the points; the list is rebuilt once a cloth vertex has moved
//!   more than `margin / 2` since the last build, so no contact closer
//!   than `thickness` is missing. A pair keeps the side of the triangle its
//!   point was on when first found; a new pair takes the side it was on at
//!   the substep's start (the positions before this substep's prediction,
//!   so a point the prediction carried past is not recorded on the wrong
//!   side), and none while it is within [`AMBIGUOUS_FRACTION`] of
//!   `thickness` of the plane (decided at a later substep). At most
//!   [`MAX_CANDIDATES_PER_POINT`] triangles a point (the nearest).
//! - **Resolve.** Before self-collision and the vertex contact pass (so
//!   both have the last word: a push cannot leave a vertex inside a
//!   collider or a layer crossed), a point closer than `thickness` to the
//!   inside of a candidate triangle on its side moves the triangle away by
//!   at most [`PUSH_FRACTION`] of `thickness` a substep; a point already
//!   more than `thickness` past the plane when the substep began is not a
//!   contact (it crossed earlier; it is never thrown across). Outside the
//!   triangle's prism the recorded side follows the point. No friction
//!   (the vertex contact's friction still acts).
//!
//! **Determinism.** Points, candidates and contacts are in a fixed order
//! (by point, then triangle) and resolved one by one: the same bits for
//! any thread count, native and wasm32.

// `!(x > 0.0)` also rejects NaN, on purpose.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use std::collections::BTreeMap;

use crate::math::{add, cross, dot, length, scale, sub, Point3};

use super::ClothCollider;

/// Edges whose faces meet at more than this (degrees from flat) are
/// features.
pub(super) const SHARP_DEG: f32 = 30.0;
/// Most samples along one feature edge (both ends included).
pub(super) const MAX_EDGE_SAMPLES: usize = 33;
/// Most feature points per collider triangle, over all colliders.
pub(super) const MAX_POINTS_PER_TRI: usize = 4;
/// Most candidate triangles one point keeps (the nearest).
pub(super) const MAX_CANDIDATES_PER_POINT: usize = 8;
/// Most one contact moves its triangle in one substep, as a fraction of
/// `thickness`: a deeper overlap is resolved over several substeps, so
/// contacts that disagree (two ridges pushing one triangle from both
/// sides) cannot throw the cloth (a push of `thickness + margin` a substep
/// did: about 11 m/s on the pinch row).
pub(super) const PUSH_FRACTION: f32 = 0.25;
/// A pair whose point is nearer than this fraction of `thickness` to the
/// triangle's plane at the substep's start has no side yet: it is not a
/// contact until the point is clearly on one side.
pub(super) const AMBIGUOUS_FRACTION: f32 = 0.25;

/// The feature contact's state (see the module docs).
#[derive(Clone, Debug)]
pub(super) struct FeatureContact {
    /// Identity of the colliders the points were taken from (address and
    /// triangle count of each, in order).
    key: Vec<(usize, usize)>,
    pts: Vec<Point3>,
    /// Point grid: cell -> first index and count in `cell_pts`.
    cells: BTreeMap<[i32; 3], (u32, u32)>,
    cell_pts: Vec<u32>,
    cell: f32,
    radius: f32,
    margin: f32,
    spacing: f32,
    tris: Vec<[u32; 3]>,
    /// (point, triangle, recorded side), sorted by point then triangle.
    cand: Vec<(u32, u32, f32)>,
    /// Cloth positions at the last build (empty: build at the next solve).
    built: Vec<Point3>,
    /// Contacts resolved in the last solve.
    pub contacts: u32,
}

impl FeatureContact {
    /// For a cloth of triangles `tris` with mean rest edge `edge`, contacts
    /// at `radius` (the cloth's thickness).
    pub(super) fn new(tris: &[[u32; 3]], edge: f32, radius: f32) -> FeatureContact {
        let edge = if edge > 0.0 && edge.is_finite() { edge } else { radius.max(1e-3) };
        FeatureContact {
            key: Vec::new(),
            pts: Vec::new(),
            cells: BTreeMap::new(),
            cell_pts: Vec::new(),
            cell: (radius + edge).max(1e-6),
            radius,
            margin: edge,
            spacing: 0.5 * edge,
            tris: tris.to_vec(),
            cand: Vec::new(),
            built: Vec::new(),
            contacts: 0,
        }
    }

    pub(super) fn memory_bytes(&self) -> usize {
        self.key.capacity() * 16
            + self.pts.capacity() * 12
            + self.cells.len() * 32
            + self.cell_pts.capacity() * 4
            + self.tris.capacity() * 12
            + self.cand.capacity() * 12
            + self.built.capacity() * 12
    }

    /// Drops the candidates and their recorded sides (a teleport).
    pub(super) fn forget(&mut self) {
        self.cand.clear();
        self.built.clear();
    }

    /// Takes the features of `colliders` again if they are not the ones
    /// the points came from.
    fn sync(&mut self, colliders: &[&ClothCollider]) {
        let key: Vec<(usize, usize)> =
            colliders.iter().map(|c| (*c as *const ClothCollider as usize, c.num_triangles())).collect();
        if key == self.key {
            return;
        }
        self.key = key;
        let budget: usize = colliders.iter().map(|c| c.num_triangles()).sum::<usize>() * MAX_POINTS_PER_TRI;
        let mut spacing = self.spacing;
        let mut pts = Vec::new();
        // Coarsen evenly until the points fit the cap.
        for _ in 0..16 {
            pts.clear();
            for c in colliders {
                c.feature_points(spacing, MAX_EDGE_SAMPLES, SHARP_DEG, &mut pts);
            }
            if pts.len() <= budget {
                break;
            }
            spacing *= 2.0;
        }
        pts.truncate(budget);
        self.pts = pts;
        let inv = 1.0 / self.cell;
        let mut keyed: Vec<([i32; 3], u32)> =
            self.pts.iter().enumerate().map(|(i, p)| (cell_of(*p, inv), i as u32)).collect();
        keyed.sort_unstable();
        self.cells.clear();
        self.cell_pts = keyed.iter().map(|k| k.1).collect();
        let mut i = 0;
        while i < keyed.len() {
            let mut j = i;
            while j < keyed.len() && keyed[j].0 == keyed[i].0 {
                j += 1;
            }
            self.cells.insert(keyed[i].0, (i as u32, (j - i) as u32));
            i = j;
        }
        self.forget();
    }

    /// Rebuilds the candidate list from `x`, keeping recorded sides; a new
    /// pair's side comes from `prev` (0: not yet decided).
    fn build(&mut self, x: &[Point3], prev: &[Point3]) {
        let reach = self.radius + self.margin;
        let inv = 1.0 / self.cell;
        let mut found: Vec<(u32, u32, f32)> = Vec::new();
        for (t, tv) in self.tris.iter().enumerate() {
            let q = tv.map(|v| x[v as usize]);
            let lo: Point3 = std::array::from_fn(|k| q[0][k].min(q[1][k]).min(q[2][k]) - reach);
            let hi: Point3 = std::array::from_fn(|k| q[0][k].max(q[1][k]).max(q[2][k]) + reach);
            let (cl, ch) = (cell_of(lo, inv), cell_of(hi, inv));
            // A triangle spanning very many cells (a degenerate or exploded
            // one) is skipped rather than walked.
            let span: i64 = (0..3).map(|k| (ch[k] - cl[k] + 1) as i64).product();
            if span > 4096 {
                continue;
            }
            for cx in cl[0]..=ch[0] {
                for cy in cl[1]..=ch[1] {
                    for cz in cl[2]..=ch[2] {
                        let Some(&(s, n)) = self.cells.get(&[cx, cy, cz]) else {
                            continue;
                        };
                        for &p in &self.cell_pts[s as usize..(s + n) as usize] {
                            let pp = self.pts[p as usize];
                            if (0..3).any(|k| pp[k] < lo[k] || pp[k] > hi[k]) {
                                continue;
                            }
                            let Some(d) = dist_tri(pp, q) else { continue };
                            if d < reach {
                                found.push((p, t as u32, d));
                            }
                        }
                    }
                }
            }
        }
        // Per point the nearest MAX_CANDIDATES_PER_POINT, then by triangle.
        found.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.2.total_cmp(&b.2)).then(a.1.cmp(&b.1)));
        let mut cand: Vec<(u32, u32, f32)> = Vec::with_capacity(found.len());
        let mut i = 0;
        while i < found.len() {
            let mut j = i;
            while j < found.len() && found[j].0 == found[i].0 {
                j += 1;
            }
            let start = cand.len();
            for f in &found[i..j.min(i + MAX_CANDIDATES_PER_POINT)] {
                cand.push((f.0, f.1, 0.0));
            }
            cand[start..].sort_unstable_by_key(|c| c.1);
            i = j;
        }
        // Sides: kept from the old list, else the side the point was on at
        // the substep's start, when clearly on one.
        for c in &mut cand {
            if let Ok(k) = self.cand.binary_search_by(|o| (o.0, o.1).cmp(&(c.0, c.1))) {
                c.2 = self.cand[k].2;
            }
            if c.2 == 0.0 {
                c.2 = self.side_at(c.0, c.1, prev);
            }
        }
        self.cand = cand;
        self.built.clear();
        self.built.extend_from_slice(x);
    }

    /// The side of triangle `t` point `p` is on at positions `x`: 1 or -1,
    /// or 0 within [`AMBIGUOUS_FRACTION`] of the radius of its plane.
    fn side_at(&self, p: u32, t: u32, x: &[Point3]) -> f32 {
        let q = self.tris[t as usize].map(|v| x[v as usize]);
        let n = cross(sub(q[1], q[0]), sub(q[2], q[0]));
        let nl = length(n);
        if !(nl > 0.0) {
            return 0.0;
        }
        let d = dot(sub(self.pts[p as usize], q[0]), n) / nl;
        if d >= AMBIGUOUS_FRACTION * self.radius {
            1.0
        } else if d <= -AMBIGUOUS_FRACTION * self.radius {
            -1.0
        } else {
            0.0
        }
    }

    /// Whether some cloth vertex moved more than `margin / 2` since the
    /// last build.
    fn stale(&self, x: &[Point3], free: &[u32]) -> bool {
        if self.built.len() != x.len() {
            return true;
        }
        let lim = 0.25 * self.margin * self.margin;
        free.iter().any(|&i| {
            let d = sub(x[i as usize], self.built[i as usize]);
            !(dot(d, d) <= lim)
        })
    }

    /// Resolves the contacts (before self-collision and the vertex contact
    /// pass).
    pub(super) fn solve(
        &mut self,
        x: &mut [Point3],
        prev: &[Point3],
        w: &[f32],
        free: &[u32],
        colliders: &[&ClothCollider],
    ) {
        self.sync(colliders);
        self.contacts = 0;
        if self.pts.is_empty() || free.is_empty() {
            return;
        }
        if self.stale(x, free) {
            self.build(x, prev);
        }
        let r = self.radius;
        let cap = PUSH_FRACTION * r;
        let mut contacts = 0u32;
        for i in 0..self.cand.len() {
            if self.cand[i].2 == 0.0 {
                self.cand[i].2 = self.side_at(self.cand[i].0, self.cand[i].1, prev);
                if self.cand[i].2 == 0.0 {
                    continue;
                }
            }
            let (p, t, recorded) = self.cand[i];
            let side = if recorded > 0.0 { 1.0 } else { -1.0 };
            let tv = self.tris[t as usize];
            let q = tv.map(|v| x[v as usize]);
            let n = cross(sub(q[1], q[0]), sub(q[2], q[0]));
            let nl = length(n);
            if !(nl > 0.0) {
                continue;
            }
            let n = scale(n, side / nl);
            let pp = self.pts[p as usize];
            // The point's height above the triangle's plane on its side.
            let d = dot(sub(pp, q[0]), n);
            if d >= r {
                continue;
            }
            let Some(b) = bary(pp, q) else { continue };
            if b.iter().any(|&v| v < 0.0) {
                // Outside the prism the point may pass the plane round an
                // edge without crossing the triangle: follow it.
                if d < 0.0 {
                    self.cand[i].2 = -recorded;
                }
                continue;
            }
            // Already more than `r` past the plane at the substep's start:
            // it crossed earlier, so not a contact.
            let q0 = tv.map(|v| prev[v as usize]);
            let n0 = cross(sub(q0[1], q0[0]), sub(q0[2], q0[0]));
            let n0l = length(n0);
            if n0l > 0.0 && dot(sub(pp, q0[0]), scale(n0, side / n0l)) < -r {
                continue;
            }
            let wt = tv.map(|v| w[v as usize]);
            let denom = b[0] * b[0] * wt[0] + b[1] * b[1] * wt[1] + b[2] * b[2] * wt[2];
            if !(denom > 0.0) {
                continue;
            }
            let lam = (r - d).min(cap) / denom;
            for k in 0..3 {
                let v = tv[k] as usize;
                x[v] = sub(x[v], scale(n, lam * b[k] * wt[k]));
            }
            contacts += 1;
        }
        self.contacts = contacts;
    }
}

fn cell_of(p: Point3, inv: f32) -> [i32; 3] {
    const CLAMP: f32 = (1u32 << 28) as f32;
    std::array::from_fn(|k| {
        let c = (p[k] * inv).floor();
        if c.is_nan() {
            0
        } else {
            c.clamp(-CLAMP, CLAMP) as i32
        }
    })
}

/// Barycentric coordinates of `p`'s projection onto triangle `q`'s plane.
fn bary(p: Point3, q: [Point3; 3]) -> Option<[f32; 3]> {
    let (e0, e1, ep) = (sub(q[1], q[0]), sub(q[2], q[0]), sub(p, q[0]));
    let (d00, d01, d11) = (dot(e0, e0), dot(e0, e1), dot(e1, e1));
    let (d20, d21) = (dot(ep, e0), dot(ep, e1));
    let den = d00 * d11 - d01 * d01;
    if !(den > 0.0) {
        return None;
    }
    let v = (d11 * d20 - d01 * d21) / den;
    let w = (d00 * d21 - d01 * d20) / den;
    Some([1.0 - v - w, v, w])
}

/// Distance from `p` to triangle `q` (to its closest point).
fn dist_tri(p: Point3, q: [Point3; 3]) -> Option<f32> {
    let b = bary(p, q)?;
    let c = if b.iter().all(|&c| c >= 0.0) {
        add(add(scale(q[0], b[0]), scale(q[1], b[1])), scale(q[2], b[2]))
    } else {
        let mut best = q[0];
        let mut bd = f32::INFINITY;
        for (a, z) in [(q[0], q[1]), (q[1], q[2]), (q[2], q[0])] {
            let e = sub(z, a);
            let t = (dot(sub(p, a), e) / dot(e, e).max(1e-30)).clamp(0.0, 1.0);
            let c = add(a, scale(e, t));
            let d = dot(sub(p, c), sub(p, c));
            if d < bd {
                bd = d;
                best = c;
            }
        }
        best
    };
    Some(length(sub(p, c)))
}
