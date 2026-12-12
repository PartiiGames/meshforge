//! Cloth self-collision: every free vertex is kept at least `radius` from
//! the cloth's triangles that are not around it, on the side it is on, so
//! folds and layers cannot pass through each other.
//!
//! - **Pairs.** A vertex is never tested against a triangle that holds one
//!   of the vertices within [`RINGS`] stretch or shear links of it, so the
//!   cloth's own shape is never a contact. A fold tighter than about that
//!   many edges is left to the bending constraints (closer exclusions made
//!   the contacts crumple sharp creases: on the benchmark's table cloth,
//!   two rings left 191 crossing face pairs, four 11).
//! - **Limits.** The exclusion counts links, not distance, and there is no
//!   edge-edge test. A strap or tube less than about eight edges around
//!   does not collide with itself, and a narrow strip dropped on its end
//!   can keep crossing itself and not come to rest. Around a high-valence
//!   vertex (an n-gon's fan centre, a cone's apex, a pole) the exclusion is
//!   wider than four edges where its links reach (a vertex next to the hub
//!   excludes every triangle touching the hub: a fan does not collide with
//!   itself) and narrower further out: every direct neighbour is always
//!   excluded, but the deeper rings stop at [`RING_CAP`] more vertices, so
//!   triangles two to four links away there may be contacts.
//! - **Scale.** `radius` is `min(thickness, 0.4 x e)` and `margin` is
//!   `2 x e`, with `e` the contact edge ([`contact_edge`]): the mean rest
//!   edge on an even mesh, cut down where a few long edges or slivers
//!   would make it span many vertices.
//! - **Candidates** are found on a hashed grid of triangle centroids, cell
//!   by cell (each cell's vertices against the triangles gathered from the
//!   cells around it; triangles much larger than the cells sit on coarser
//!   levels of the grid, see [`LEVELS`]), and kept in a list (a Verlet
//!   list): every pair closer than `radius + margin`, with the side of the
//!   triangle's plane
//!   the vertex is on. The list is rebuilt only once the motions of the
//!   vertices since the last build spread by more than `margin` (the box
//!   around them has a diagonal over `margin`, and some motion is more than
//!   `margin / 2` from the box's centre): no pair can then have closed by
//!   more than `margin`, so every contact closer than `radius` is in the
//!   list. A sheet falling as a whole is never rebuilt.
//! - **Resolve.** After the constraint pass, a vertex closer than `radius`
//!   to the inside of a candidate triangle (on its recorded side) and the
//!   triangle's corners are moved apart along the triangle's normal,
//!   weighted by inverse mass and barycentric weight (a PBD contact
//!   constraint, Müller, Heidelberger, Hennix, Ratcliff, "Position Based
//!   Dynamics", 2007), with Coulomb friction on the vertex's motion
//!   relative to the triangle that substep. A push is at most
//!   `radius + margin`, and a vertex that was already further than that on
//!   the other side when the substep began is not a contact (it did not
//!   cross now), so it is never thrown across.
//!   Outside the triangle's prism the recorded side follows the vertex,
//!   which may go round the edge.
//!
//! **Determinism.** Candidates are found cell by cell (in parallel with the
//! `rayon` feature), then sorted by vertex and triangle; contacts are
//! resolved one by one in that order. The result is the same for any
//! thread count.

// `!(x > 0.0)` also rejects NaN, on purpose.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use crate::math::{add, cross, dot, length, scale, sub, Point3};

/// Links out from a vertex whose triangles it is never tested against.
pub(super) const RINGS: u32 = 4;
/// Most vertices beyond its direct neighbours one vertex's rings may hold (a
/// 4-ring on a quad grid holds 80 in all). Every direct neighbour is always
/// in; the deeper walk stops here, so the lists stay linear in the links
/// around high-valence vertices (an n-gon's fan centre, a cone's apex, a UV
/// sphere's poles).
pub(super) const RING_CAP: usize = 128;
/// Grid levels: level `L` has cells `4^L` times the base cell, and each
/// triangle is binned at the lowest level where it spans at most three
/// cells per axis, so a triangle costs at most 27 grid entries however
/// large it is.
const LEVELS: u32 = 16;
/// Cell coordinates are clamped to +-this (no overflow for far or
/// non-finite positions).
const CELL_CLAMP: f32 = (1u32 << 28) as f32;
/// Contact distance, at most this many contact edges ([`contact_edge`];
/// and at most the cloth's `thickness`).
pub(super) const RADIUS_EDGES: f32 = 0.4;
/// Extra distance candidates are found at, in contact edges (fewer
/// rebuilds, longer lists: 2 was fastest on the benchmark's cloths).
pub(super) const MARGIN_EDGES: f32 = 2.0;
/// The contact edge is the mean rest edge, but at most this many median
/// rest edges and this many vertex spacings ([`contact_edge`]).
pub(super) const MEDIAN_CAP: f32 = 1.5;

/// The length the contact distance and the search margin scale with: the
/// mean rest edge, but at most [`MEDIAN_CAP`] median edges and
/// [`MEDIAN_CAP`] vertex spacings `sqrt(2 x median rest triangle area)`. On
/// an even mesh it is the mean edge; a few very long edges, or long slivers
/// (a fan, a cone's sides), cannot make it span many vertices, which would
/// make most nearby triangles candidates.
pub(super) fn contact_edge(mean_edge: f32, median_edge: f32, median_area: f32) -> f32 {
    mean_edge
        .min(MEDIAN_CAP * median_edge)
        .min(MEDIAN_CAP * libm::sqrtf(2.0 * median_area.max(0.0)))
}

/// Self-collision state of one cloth.
#[derive(Clone, Debug)]
pub(super) struct SelfCollision {
    tris: Vec<[u32; 3]>,
    /// The vertices within [`RINGS`] links of each vertex slot:
    /// `ring[ring_start[i]..ring_start[i + 1]]`.
    ring_start: Vec<u32>,
    ring: Vec<u32>,
    /// Contact distance (m).
    pub(super) radius: f32,
    /// Extra distance a candidate may be found at (m).
    margin: f32,
    /// Positions at the last build (by vertex slot); empty before the first.
    built_at: Vec<Point3>,
    /// Candidates of free vertex `k` (index into `free`):
    /// `cand[cand_start[k]..cand_start[k + 1]]`, (triangle, side ±1).
    cand_start: Vec<u32>,
    cand: Vec<(u32, f32)>,
    /// Builds so far.
    pub(super) builds: u32,
    /// Contacts resolved in the last substep.
    pub(super) contacts: u32,
}

impl SelfCollision {
    /// `links`: the stretch and shear pairs; `edge`: the contact edge
    /// ([`contact_edge`]).
    pub(super) fn new(
        n: usize,
        tris: Vec<[u32; 3]>,
        links: &[(u32, u32)],
        thickness: f32,
        edge: f32,
    ) -> Option<SelfCollision> {
        let radius = thickness.min(RADIUS_EDGES * edge);
        if !(radius > 0.0 && radius.is_finite()) || tris.is_empty() {
            return None;
        }
        // The links of each vertex.
        let mut one_start = vec![0u32; n + 1];
        for &(a, b) in links {
            one_start[a as usize + 1] += 1;
            one_start[b as usize + 1] += 1;
        }
        for i in 0..n {
            one_start[i + 1] += one_start[i];
        }
        let mut one = vec![0u32; one_start[n] as usize];
        let mut fill = one_start.clone();
        for &(a, b) in links {
            one[fill[a as usize] as usize] = b;
            fill[a as usize] += 1;
            one[fill[b as usize] as usize] = a;
            fill[b as usize] += 1;
        }
        drop(fill);
        // RINGS links out from each vertex: a breadth-first walk over the
        // links (stamps mark the visited), counted first so the lists are
        // allocated once at their size.
        let mut stamp = vec![u64::MAX; n];
        let mut frontier: Vec<u32> = Vec::new();
        let mut next: Vec<u32> = Vec::new();
        // `tag` tells this walk's stamps from earlier ones.
        // Every direct neighbour is in; past them the walk stops after
        // RING_CAP more vertices (in walk order), so its cost and the lists
        // stay linear in the links at high valence.
        let mut found: Vec<u32> = Vec::with_capacity(RING_CAP);
        let mut walk = |i: usize, tag: u64, found: &mut Vec<u32>| {
            found.clear();
            stamp[i] = tag;
            frontier.clear();
            frontier.push(i as u32);
            let mut cap = usize::MAX;
            for ring in 0..RINGS {
                next.clear();
                for &v in &frontier {
                    for &u in
                        &one[one_start[v as usize] as usize..one_start[v as usize + 1] as usize]
                    {
                        if stamp[u as usize] != tag {
                            stamp[u as usize] = tag;
                            next.push(u);
                            found.push(u);
                            if found.len() >= cap {
                                return;
                            }
                        }
                    }
                }
                if ring == 0 {
                    cap = found.len() + RING_CAP;
                }
                std::mem::swap(&mut frontier, &mut next);
            }
        };
        let mut ring_start = Vec::with_capacity(n + 1);
        ring_start.push(0u32);
        for i in 0..n {
            walk(i, i as u64, &mut found);
            ring_start.push(ring_start[i] + found.len() as u32);
        }
        // Its links plus at most RING_CAP per vertex (counted before
        // allocating).
        let mut ring: Vec<u32> = Vec::with_capacity(ring_start[n] as usize);
        for i in 0..n {
            walk(i, (n + i) as u64, &mut found);
            ring.extend_from_slice(&found);
        }
        Some(SelfCollision {
            tris,
            ring_start,
            ring,
            radius,
            margin: MARGIN_EDGES * edge,
            built_at: Vec::new(),
            cand_start: Vec::new(),
            cand: Vec::new(),
            builds: 0,
            contacts: 0,
        })
    }

    pub(super) fn memory_bytes(&self) -> usize {
        self.tris.capacity() * 12
            + (self.ring_start.capacity() + self.ring.capacity() + self.cand_start.capacity()) * 4
            + self.built_at.capacity() * 12
            + self.cand.capacity() * 8
    }

    fn rings(&self, i: u32) -> &[u32] {
        &self.ring[self.ring_start[i as usize] as usize..self.ring_start[i as usize + 1] as usize]
    }

    /// Rebuilds the candidate list once the vertices' motions since the
    /// last build spread by more than `margin` (see the module notes).
    fn refresh(&mut self, x: &[Point3], prev: &[Point3], free: &[u32]) {
        if !self.built_at.is_empty() {
            // Every vertex (pinned corners too) since the last build: a
            // pair can have closed by at most the spread of these motions.
            let disp = |i: usize| sub(x[i], self.built_at[i]);
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for i in 0..x.len() {
                let d = disp(i);
                for c in 0..3 {
                    lo[c] = lo[c].min(d[c]);
                    hi[c] = hi[c].max(d[c]);
                }
            }
            let ext = sub(hi, lo);
            let m2 = self.margin * self.margin;
            if dot(ext, ext) <= m2 {
                return;
            }
            // Tighter: every motion within margin / 2 of the box's centre.
            let c = scale(add(lo, hi), 0.5);
            let lim = 0.25 * m2;
            if !(0..x.len()).any(|i| {
                let d = sub(disp(i), c);
                dot(d, d) > lim
            }) {
                return;
            }
        }
        self.build(x, prev, free);
    }

    fn build(&mut self, x: &[Point3], prev: &[Point3], free: &[u32]) {
        self.builds += 1;
        self.built_at.clear();
        self.built_at.extend_from_slice(x);
        let tris = &self.tris;
        // Per triangle: centroid and distance to its farthest corner.
        let mut cen = vec![[0.0f32; 3]; tris.len()];
        let mut rad = vec![0.0f32; tris.len()];
        for (t, &v) in tris.iter().enumerate() {
            let (a, b, c) = (x[v[0] as usize], x[v[1] as usize], x[v[2] as usize]);
            let m = scale(add(add(a, b), c), 1.0 / 3.0);
            cen[t] = m;
            rad[t] = length(sub(a, m))
                .max(length(sub(b, m)))
                .max(length(sub(c, m)));
        }
        // Cells fit the 95th-percentile triangle; a larger (stretched)
        // triangle goes into every cell its extra radius reaches.
        let mut rs = rad.clone();
        let q = (rs.len() * 95 / 100).min(rs.len() - 1);
        let reach = *rs.select_nth_unstable_by(q, f32::total_cmp).1;
        drop(rs);
        let find = self.radius + self.margin;
        let cell = find + reach;
        self.cand_start.clear();
        // The old list goes before the new one is found (lower peak).
        self.cand = Vec::new();
        if !(cell > 0.0 && cell.is_finite()) {
            self.cand_start.resize(free.len() + 1, 0);
            return;
        }
        // Level L has cells of size `cell * 4^L`. A vertex within `find` of
        // a triangle is within `find + rad` of its centroid, so binning the
        // triangle in every level-L cell its centroid's ball of radius
        // `extra = rad + find - size` touches (only the centroid's cell when
        // that is not positive) puts it within one cell of the vertex's.
        // Each triangle goes to the lowest level where `extra <= size`
        // (at most 3 cells per axis); at level 0 that is every triangle up
        // to `find + 2 * reach`.
        let size_of = |l: u32| cell * (1u64 << (2 * l)) as f32;
        let cell_of = |p: Point3, l: u32| {
            let inv = 1.0 / size_of(l);
            p.map(|c| libm::floorf(c * inv).clamp(-CELL_CLAMP, CELL_CLAMP) as i32)
        };
        // Triangles by hashed (level, cell) (counting sort into buckets; a
        // bucket may hold several cells, told apart by the distance test).
        let nb = tris.len().next_power_of_two();
        let mask = nb as u32 - 1;
        let bucket = |c: [i32; 3], l: u32| {
            ((c[0] as u32).wrapping_mul(73_856_093)
                ^ (c[1] as u32).wrapping_mul(19_349_663)
                ^ (c[2] as u32).wrapping_mul(83_492_791)
                ^ l.wrapping_mul(2_654_435_761))
                & mask
        };
        let mut tb: Vec<(u32, u32)> = Vec::with_capacity(tris.len());
        let mut bs: Vec<u32> = Vec::new();
        // Levels holding any triangle (bit L).
        let mut used = 0u32;
        for t in 0..tris.len() {
            let r = rad[t];
            if !r.is_finite() || !cen[t].iter().all(|c| c.is_finite()) {
                // A non-finite triangle has no contacts.
                continue;
            }
            let mut l = 0;
            while l + 1 < LEVELS && r + find > 2.0 * size_of(l) {
                l += 1;
            }
            used |= 1 << l;
            let extra = r + find - size_of(l);
            if !(extra > 0.0) {
                tb.push((bucket(cell_of(cen[t], l), l), t as u32));
                continue;
            }
            let lo = cell_of(sub(cen[t], [extra; 3]), l);
            let hi = cell_of(add(cen[t], [extra; 3]), l);
            bs.clear();
            // At most 3 cells per axis below the top level; the top level
            // (beyond any f32 scene) is cut to 3 as well.
            for cx in lo[0]..=hi[0].min(lo[0].saturating_add(2)) {
                for cy in lo[1]..=hi[1].min(lo[1].saturating_add(2)) {
                    for cz in lo[2]..=hi[2].min(lo[2].saturating_add(2)) {
                        bs.push(bucket([cx, cy, cz], l));
                    }
                }
            }
            bs.sort_unstable();
            bs.dedup();
            tb.extend(bs.iter().map(|&b| (b, t as u32)));
        }
        let mut start = vec![0u32; nb + 1];
        for &(b, _) in &tb {
            start[b as usize + 1] += 1;
        }
        for k in 0..nb {
            start[k + 1] += start[k];
        }
        // Bucketed entries, structure of arrays for the distance test.
        let ne = tb.len();
        let mut slot = start.clone();
        let mut order = vec![0u32; ne];
        for &(b, t) in &tb {
            order[slot[b as usize] as usize] = t;
            slot[b as usize] += 1;
        }
        drop(tb);
        drop(slot);
        let ex: Vec<f32> = order.iter().map(|&t| cen[t as usize][0]).collect();
        let ey: Vec<f32> = order.iter().map(|&t| cen[t as usize][1]).collect();
        let ez: Vec<f32> = order.iter().map(|&t| cen[t as usize][2]).collect();
        let er: Vec<f32> = order.iter().map(|&t| rad[t as usize]).collect();
        drop((cen, rad));
        // Free vertices grouped by cell (sorted by bucket, then cell, then
        // index: deterministic).
        let mut vs: Vec<(u32, [i32; 3], u32)> = free
            .iter()
            .enumerate()
            .map(|(k, &i)| {
                let c = cell_of(x[i as usize], 0);
                (bucket(c, 0), c, k as u32)
            })
            .collect();
        vs.sort_unstable();
        let mut groups: Vec<(u32, u32)> = Vec::new();
        let mut g0 = 0;
        for k in 1..=vs.len() {
            if k == vs.len() || vs[k].1 != vs[g0].1 {
                groups.push((g0 as u32, k as u32));
                g0 = k;
            }
        }
        let this = &*self;
        let n = x.len();
        let find2 = find;
        // One group: its vertices against the triangles of the 27 cells
        // around theirs. Returns (free index, triangle, side).
        // One group's result: (free index, count) per vertex with any
        // candidates, and the candidates (triangle, side) in that order.
        type Found = (Vec<(u32, u32)>, Vec<(u32, f32)>);
        let run = |&(g0, g1): &(u32, u32)| -> Found {
            let c0 = vs[g0 as usize].1;
            let group = &vs[g0 as usize..g1 as usize];
            let lo = [
                c0[0] as f32 * cell,
                c0[1] as f32 * cell,
                c0[2] as f32 * cell,
            ];
            STAMP.with(|st| {
                let mut st = st.borrow_mut();
                let Scratch {
                    mark,
                    ids,
                    bx,
                    by,
                    bz,
                    br,
                    hit,
                    seen,
                } = &mut *st;
                if mark.len() < n {
                    mark.resize(n, 0);
                }
                ids.clear();
                bx.clear();
                by.clear();
                bz.clear();
                br.clear();
                // The buckets of the cells around the group's, on every
                // level in use (each bucket once). On level 0 the group is
                // one cell; above it, the cells its vertices fall in.
                seen.clear();
                for l in 0..LEVELS {
                    if used & (1 << l) == 0 {
                        continue;
                    }
                    let (mut a, mut z) = (c0, c0);
                    if l > 0 {
                        a = [i32::MAX; 3];
                        z = [i32::MIN; 3];
                        for &(_, _, k) in group {
                            let c = cell_of(x[free[k as usize] as usize], l);
                            for d in 0..3 {
                                a[d] = a[d].min(c[d]);
                                z[d] = z[d].max(c[d]);
                            }
                        }
                    }
                    // Clamped coordinates: +-1 cannot overflow.
                    for cx in a[0] - 1..=z[0] + 1 {
                        for cy in a[1] - 1..=z[1] + 1 {
                            for cz in a[2] - 1..=z[2] + 1 {
                                seen.push(bucket([cx, cy, cz], l));
                            }
                        }
                    }
                }
                seen.sort_unstable();
                seen.dedup();
                for &b in seen.iter() {
                    for j in start[b as usize] as usize..start[b as usize + 1] as usize {
                        // Keep entries that can reach the group's cell at
                        // all.
                        let lim = find2 + er[j];
                        let p = [ex[j], ey[j], ez[j]];
                        let mut d2 = 0.0;
                        for a in 0..3 {
                            let o = (lo[a] - p[a]).max(p[a] - lo[a] - cell).max(0.0);
                            d2 += o * o;
                        }
                        if d2 > lim * lim {
                            continue;
                        }
                        ids.push(order[j]);
                        bx.push(p[0]);
                        by.push(p[1]);
                        bz.push(p[2]);
                        br.push(lim * lim);
                    }
                }
                let mut out: Vec<(u32, f32)> = Vec::new();
                let mut counts: Vec<(u32, u32)> = Vec::new();
                let m = bx.len();
                // Padded to whole 8-byte words for the scan below.
                hit.clear();
                hit.resize(m.div_ceil(8) * 8, 0);
                let (bx, by, bz, br, ids) = (&bx[..m], &by[..m], &bz[..m], &br[..m], &ids[..m]);
                for &(_, _, k) in &vs[g0 as usize..g1 as usize] {
                    let i = free[k as usize];
                    let p = x[i as usize];
                    // Sphere test over the gathered entries (vectorizes).
                    for ((((h, &x0), &y0), &z0), &r2) in
                        hit[..m].iter_mut().zip(bx).zip(by).zip(bz).zip(br)
                    {
                        let (dx, dy, dz) = (p[0] - x0, p[1] - y0, p[2] - z0);
                        *h = (dx * dx + dy * dy + dz * dz <= r2) as u8;
                    }
                    if hit
                        .chunks_exact(8)
                        .all(|w| u64::from_le_bytes(w.try_into().unwrap()) == 0)
                    {
                        continue;
                    }
                    // Marks: v is in i's rings (or is i) when mark[v] == i + 1.
                    let tag = i + 1;
                    mark[i as usize] = tag;
                    for &v in this.rings(i) {
                        mark[v as usize] = tag;
                    }
                    let first = out.len();
                    for (w, word) in hit.chunks_exact(8).enumerate() {
                        let mut bits = u64::from_le_bytes(word.try_into().unwrap());
                        while bits != 0 {
                            let j = w * 8 + (bits.trailing_zeros() / 8) as usize;
                            bits &= bits - 1;
                            let t = ids[j];
                            let tv = this.tris[t as usize];
                            if tv.iter().any(|&v| mark[v as usize] == tag) {
                                continue;
                            }
                            if let Some((dist, side_x)) = point_tri(p, tv.map(|v| x[v as usize])) {
                                if dist < find2 {
                                    let side = if side_prev() {
                                        let q = tv.map(|v| prev[v as usize]);
                                        let nn = cross(sub(q[1], q[0]), sub(q[2], q[0]));
                                        if dot(sub(prev[i as usize], q[0]), nn) >= 0.0 { 1.0 } else { -1.0 }
                                    } else {
                                        side_x
                                    };
                                    out.push((t, side));
                                }
                            }
                        }
                    }
                    // Clear the marks (the scratch outlives this build).
                    mark[i as usize] = 0;
                    for &v in this.rings(i) {
                        mark[v as usize] = 0;
                    }
                    out[first..].sort_unstable_by_key(|a| a.0);
                    let mut w = first;
                    for r in first..out.len() {
                        if r == first || out[r].0 != out[w - 1].0 {
                            out[w] = out[r];
                            w += 1;
                        }
                    }
                    out.truncate(w);
                    if w > first {
                        counts.push((k, (w - first) as u32));
                    }
                }
                out.shrink_to_fit();
                (counts, out)
            })
        };
        #[cfg(feature = "rayon")]
        let per: Vec<Found> = {
            use rayon::prelude::*;
            groups.par_iter().with_min_len(64).map(run).collect()
        };
        #[cfg(not(feature = "rayon"))]
        let per: Vec<Found> = groups.iter().map(run).collect();
        // Candidates by free index: each vertex is in one group, its
        // candidates there already sorted by triangle.
        self.cand_start.resize(free.len() + 1, 0);
        for (counts, _) in &per {
            for &(k, c) in counts {
                self.cand_start[k as usize + 1] = c;
            }
        }
        for k in 0..free.len() {
            self.cand_start[k + 1] += self.cand_start[k];
        }
        let total = self.cand_start[free.len()] as usize;
        self.cand = vec![(0, 0.0); total];
        for (counts, found) in per {
            let mut r = 0;
            for (k, c) in counts {
                let (at, c) = (self.cand_start[k as usize] as usize, c as usize);
                self.cand[at..at + c].copy_from_slice(&found[r..r + c]);
                r += c;
            }
        }
    }

    /// Keeps every free vertex `radius` from its candidate triangles (see
    /// the module notes). `prev`: start-of-substep positions, for friction.
    pub(super) fn solve(
        &mut self,
        x: &mut [Point3],
        prev: &[Point3],
        w: &[f32],
        free: &[u32],
        friction: f32,
    ) {
        if free.is_empty() {
            self.contacts = 0;
            return;
        }
        self.refresh(x, prev, free);
        let r = self.radius;
        let cap = self.radius + self.margin;
        let mut contacts = 0u32;
        for (k, &i) in free.iter().enumerate() {
            let iu = i as usize;
            for c in &mut self.cand[self.cand_start[k] as usize..self.cand_start[k + 1] as usize] {
                let (t, side) = *c;
                let tv = self.tris[t as usize];
                let q = tv.map(|v| x[v as usize]);
                let n = cross(sub(q[1], q[0]), sub(q[2], q[0]));
                let nl = length(n);
                if !(nl > 0.0) {
                    continue;
                }
                let n = scale(n, side / nl);
                let p = x[iu];
                let d = dot(sub(p, q[0]), n);
                let Some(b) = bary(p, q) else {
                    continue;
                };
                if b.iter().any(|&c| c < 0.0) {
                    // Outside the triangle's prism the vertex may pass its
                    // plane (around an edge) without crossing it: follow it.
                    if d < 0.0 {
                        c.1 = -side;
                    }
                    continue;
                }
                if d >= r {
                    continue;
                }
                let wt = tv.map(|v| w[v as usize]);
                let denom = w[iu] + b[0] * b[0] * wt[0] + b[1] * b[1] * wt[1] + b[2] * b[2] * wt[2];
                if !(denom > 0.0) {
                    continue;
                }
                // A vertex already more than `radius + margin` on the other
                // side at the substep's start did not cross now (a stale
                // side): not a contact, so it is never thrown across.
                let mut pt = [0.0f32; 3];
                for m in 0..3 {
                    pt = add(pt, scale(prev[tv[m] as usize], b[m]));
                }
                if dot(sub(prev[iu], pt), n) < -cap {
                    continue;
                }
                contacts += 1;
                let push = (r - d).min(cap);
                let dl = push / denom;
                x[iu] = add(x[iu], scale(n, w[iu] * dl));
                for m in 0..3 {
                    let v = tv[m] as usize;
                    x[v] = sub(x[v], scale(n, b[m] * wt[m] * dl));
                }
                // Coulomb friction on the motion of the vertex relative to
                // the triangle this substep: tangential slip shrinks by up
                // to `friction` times the normal correction.
                if friction > 0.0 {
                    let mv = sub(x[iu], prev[iu]);
                    let mut mt = [0.0f32; 3];
                    for m in 0..3 {
                        let v = tv[m] as usize;
                        mt = add(mt, scale(sub(x[v], prev[v]), b[m]));
                    }
                    let rel = sub(mv, mt);
                    let tang = sub(rel, scale(n, dot(rel, n)));
                    let lt = length(tang);
                    if lt > 0.0 {
                        let f = (friction * push / lt).min(1.0) / denom;
                        x[iu] = sub(x[iu], scale(tang, f * w[iu]));
                        for m in 0..3 {
                            let v = tv[m] as usize;
                            x[v] = add(x[v], scale(tang, f * b[m] * wt[m]));
                        }
                    }
                }
            }
        }
        self.contacts = contacts;
    }
}

/// Per-thread scratch for the candidate search.
#[derive(Default)]
struct Scratch {
    /// Ring marks by vertex slot: `i + 1` on vertex `i` and its rings while
    /// `i`'s candidates are found, zero otherwise (cleared after each
    /// vertex, so no mark outlives it into another cloth on this thread).
    mark: Vec<u32>,
    /// Gathered entries of one cell group: triangle, centroid, squared reach.
    ids: Vec<u32>,
    bx: Vec<f32>,
    by: Vec<f32>,
    bz: Vec<f32>,
    br: Vec<f32>,
    hit: Vec<u8>,
    /// Buckets gathered for one cell group.
    seen: Vec<u32>,
}

std::thread_local! {
    static STAMP: std::cell::RefCell<Scratch> = std::cell::RefCell::new(Scratch::default());
}

/// Barycentric coordinates of `p`'s projection onto triangle `q`'s plane.
#[inline]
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

/// Distance from `p` to triangle `q` (exact, to its closest point) and the
/// side of the triangle's plane `p` is on (+1 along `(q1-q0)×(q2-q0)`).
fn point_tri(p: Point3, q: [Point3; 3]) -> Option<(f32, f32)> {
    let n = cross(sub(q[1], q[0]), sub(q[2], q[0]));
    if !(dot(n, n) > 0.0) {
        return None;
    }
    let side = if dot(sub(p, q[0]), n) >= 0.0 {
        1.0
    } else {
        -1.0
    };
    let b = bary(p, q)?;
    let c = if b.iter().all(|&c| c >= 0.0) {
        add(add(scale(q[0], b[0]), scale(q[1], b[1])), scale(q[2], b[2]))
    } else {
        // Outside: the closest point is on an edge.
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
    Some((length(sub(p, c)), side))
}

fn side_prev() -> bool {
    static F: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *F.get_or_init(|| std::env::var_os("MF_SIDE_PREV").is_some())
}
