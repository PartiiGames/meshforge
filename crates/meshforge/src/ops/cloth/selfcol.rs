//! Cloth self-collision (opt-in): every free vertex is kept at least
//! `radius` from the cloth's triangles that are not around it, on the side
//! it is on. It keeps layers apart, and where the cloth has already passed
//! through itself it lets go instead of holding the crossing. On the
//! bench's table cloth and sphere drape it leaves fewer crossing face
//! pairs than without self-collision (40 and 1,802 against 52 and 3,913,
//! each the mean over the last 24 frames), but more than Blender's
//! (bench-blender/README.md, "Self-collision after selfcol-skip").
//!
//! - **Pairs.** With the ring exclusion (the default,
//!   [`Exclusion::Rings`]) a vertex is never tested against a triangle
//!   that holds one of the vertices within [`RINGS`] stretch or shear
//!   links of it, so the cloth's own shape is never a contact. A fold
//!   tighter than about that many edges is left to the bending
//!   constraints (closer ring counts made the contacts crumple sharp
//!   creases: on the benchmark's table cloth, two rings left 191 crossing
//!   face pairs, four 11), and a crease can pass through itself there.
//!   With the rest exclusion ([`Exclusion::Rest`]) a vertex is not tested
//!   against its own triangles nor a triangle with a corner nearer than
//!   `radius` at rest along the mesh edges (`SelfCollision::rest_rings`,
//!   at most [`RING_CAP`] vertices); every other near neighbour is a
//!   contact, so a crease is held `radius` apart (the crease benchmark,
//!   bench-weights `--crease`: a T-shirt's 45 crossing pairs and a sheet's
//!   77 to none, at about 1.15 to 1.5x the time per frame: its lists are
//!   found at a smaller margin, [`REST_MARGIN_EDGES`]).
//! - **Limits.** The ring exclusion counts links, not distance; neither
//!   exclusion has an edge-edge test, and with the rest exclusion layers
//!   that have already passed through each other are released as with the
//!   rings (a crumpled tube still crosses itself in thousands of pairs).
//!   With the ring exclusion, a strap or tube less than about eight edges around
//!   does not collide with itself, and a narrow strip dropped on its end
//!   can keep crossing itself and not come to rest. Around a high-valence
//!   vertex (an n-gon's fan centre, a cone's apex, a pole) the exclusion is
//!   wider than four edges where its links reach (a vertex next to the hub
//!   excludes every triangle touching the hub: a fan does not collide with
//!   itself) and narrower further out: every direct neighbour is always
//!   excluded, but the deeper rings stop at [`RING_CAP`] more vertices, so
//!   triangles two to four links away there may be contacts.
//! - **Scale.** `radius` is `min(thickness, 0.4 x e)` and `margin` is
//!   `2 x e` (`0.5 x e` with the rest exclusion: [`REST_MARGIN_EDGES`]),
//!   with `e` the contact edge ([`contact_edge`]): the mean rest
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
//!   list. A sheet falling as a whole is never rebuilt. A pair found
//!   again at a rebuild keeps the side it had (a crossing since is not
//!   taken as its new side); a new pair takes the side it is on.
//! - **Crossings.** Every [`ANALYZE_EVERY`] substeps the cloth's edges that
//!   pass through its triangles are found, and the cloth is cut along them
//!   (the global intersection analysis of Baraff, Witkin and Kass,
//!   "Untangling Cloth", SIGGRAPH 2003): every piece but the largest of
//!   its connected piece has gone through, and pairs touching those pieces
//!   are not enforced, so the cloth's own forces can pull it back (the
//!   analysis runs before the first build, so a cloth that starts crossed
//!   does not record its crossings as sides; once a region is gone, its
//!   pairs take their sides again from where they are then).
//!   Which part went through is told only by size: where a closed curve
//!   encloses most of a piece, the rest is released instead. Holding
//!   their recorded sides held the crossings in place; pushing them back
//!   through, even by a tenth of `radius` per substep, crossed more.
//! - **Resolve.** After the constraint pass, a vertex closer than `radius`
//!   to the inside of a candidate triangle (on its recorded side) and the
//!   triangle's corners are moved apart along the triangle's normal,
//!   weighted by inverse mass and barycentric weight (a PBD contact
//!   constraint, Müller, Heidelberger, Hennix, Ratcliff, "Position Based
//!   Dynamics", 2007), with Coulomb friction on the vertex's motion
//!   relative to the triangle that substep. A push is at most
//!   `radius + 2 x e`, and a vertex already more than `radius` past the
//!   plane when the substep began is not a contact, so it is never thrown
//!   across.
//!   Outside the triangle's prism the recorded side follows the vertex,
//!   which may go round the edge.
//!
//! **Determinism.** Candidates are found cell by cell (in parallel with the
//! `rayon` feature), then sorted by vertex and triangle; contacts are
//! resolved one by one in that order. The result is the same for any
//! thread count.

// `!(x > 0.0)` also rejects NaN, on purpose.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::math::{add, cross, dot, length, scale, sub, Point3};

/// Links out from a vertex whose triangles it is never tested against.
pub(super) const RINGS: u32 = 4;
/// Most vertices beyond its direct neighbours one vertex's rings may hold (a
/// 4-ring on a quad grid holds 80 in all). Every direct neighbour is always
/// in; the deeper walk stops here, so the lists stay linear in the links
/// around high-valence vertices (an n-gon's fan centre, a cone's apex, a UV
/// sphere's poles).
pub(super) const RING_CAP: usize = 128;
/// Most candidate triangles one vertex keeps with the rest exclusion
/// ([`Exclusion::Rest`]): the nearest (by distance at the build, then
/// triangle), so memory and the work of a substep stay bounded on any mesh.
/// With the rest margin ([`REST_MARGIN_EDGES`]) a vertex of an even
/// sheet has none or a few (its own triangles are left out); where layers
/// meet the nearest are the other layer's.
pub(super) const REST_CAND_CAP: usize = 64;

/// Candidate pairs a cloth may have in all, by its free vertices. Pairs are
/// never left out to stay below it: the simulation ends with an error.
///
/// The search distance grows with the cloth's mean edge, so with edges of
/// about one length what a vertex has depends on the layers around it and not
/// on how fine the cloth is: about 50 where two layers lie on each other, and
/// with eight layers pressed flat still fewer than [`PAIRS_PER_VERTEX`]. Above
/// 262,144 free vertices the upper bound holds, which leaves the largest cloth
/// 160 a vertex: four such layers, not six (`layers_stay_below_the_limit`).
/// Where the mesh is much finer than its mean a vertex has more. Parts that
/// lie in each other have more by the square of their number.
///
/// The limit is the same on every platform, so that a cloth is refused
/// everywhere or nowhere. In the threaded browser build, whose memory ends at
/// 1 GiB, a heap can use that up before it gets here.
///
/// A pair is 8 bytes, held up to three times while a list is made (the old
/// list, what was found, the new list): at most 1.6 GB for the largest
/// cloth, beside the 1 GiB of [`super::budget::MAX_CLOTH_BYTES`].
pub(super) fn max_candidates(free: usize) -> usize {
    (free.saturating_mul(PAIRS_PER_VERTEX)).clamp(1 << 24, 1 << 26)
}

/// See [`max_candidates`].
pub(super) const PAIRS_PER_VERTEX: usize = 256;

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
/// The same with the rest exclusion ([`Exclusion::Rest`]), whose lists
/// hold a vertex's nearby triangles on its own layer too: there short
/// lists rebuilt more often are faster (on the crease benchmark's shirt
/// and sheet, 2 edges took 1.9 and 2.6x the ring exclusion's time per
/// frame, 1 edge 1.5 and 1.7x, half an edge 1.15 and 1.3x; a quarter
/// left 14 crossing pairs on the shirt). A push is still capped at
/// `radius + MARGIN_EDGES x edge`.
pub(super) const REST_MARGIN_EDGES: f32 = 0.5;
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
    /// Most a contact pushes beyond `radius` (m): `MARGIN_EDGES` contact
    /// edges with either exclusion.
    push_margin: f32,
    /// Positions at the last build (by vertex slot); empty before the first.
    built_at: Vec<Point3>,
    /// Candidates of free vertex `k` (index into `free`):
    /// `cand[cand_start[k]..cand_start[k + 1]]`, (triangle, side): the side
    /// to keep the vertex on, ±1; 0 while the pair is in a crossed region
    /// (not enforced, see [`SelfCollision::analyze`]).
    cand_start: Vec<u32>,
    cand: Vec<(u32, f32)>,
    /// Most candidates a vertex keeps (the nearest): [`REST_CAND_CAP`]
    /// with the rest exclusion, unbounded with the rings.
    cand_cap: usize,
    /// No [`max_candidates`].
    pub(super) any_number: bool,
    /// There were more candidates than this limit: nothing is held apart any
    /// more, and the frame ends with an error.
    pub(super) too_many: Option<usize>,
    /// The cloth's edges (each once, lower slot first).
    edges: Vec<[u32; 2]>,
    /// Connected piece of the cloth each vertex slot is in.
    shell: Vec<u32>,
    /// Per vertex slot: 1 inside a region that has passed through the
    /// cloth (found by [`SelfCollision::analyze`]).
    region: Vec<u8>,
    /// The contact edge (m): the crossing search's cell size scales with it.
    edge: f32,
    /// Substeps solved so far.
    substeps: u32,
    /// Per triangle, its unit normal and the length of its edge cross
    /// product (`[nx, ny, nz, |n|]`), valid while `tri_stamp[t]` is the
    /// current solve's `solve_id` and no corner has moved in it since
    /// (`moved[v] == solve_id`): many vertices test the same triangle, and
    /// most never touch it.
    tri_n: Vec<[f32; 4]>,
    tri_stamp: Vec<u32>,
    moved: Vec<u32>,
    solve_id: u32,
    /// Whether the last analysis released any pair (side 0).
    released: bool,
    /// Builds so far.
    pub(super) builds: u32,
    /// Contacts resolved in the last substep.
    pub(super) contacts: u32,
    /// Cloth edges through a cloth triangle, and vertices in crossed
    /// regions, at the last analysis.
    pub(super) pierced: u32,
    pub(super) crossed: u32,
}

/// Which vertex-triangle pairs self-collision leaves out (see
/// [`super::SelfExclusion`]).
#[derive(Clone, Debug)]
pub(super) enum Exclusion<'a> {
    /// Triangles touching a vertex within [`RINGS`] links.
    Rings,
    /// Triangles holding the vertex, or a vertex less than the contact
    /// distance from it at rest along these mesh edges (a, b, rest length).
    Rest(&'a [(u32, u32, f32)]),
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
        exclusion: Exclusion,
    ) -> Option<SelfCollision> {
        let radius = thickness.min(RADIUS_EDGES * edge);
        if !(radius > 0.0 && radius.is_finite()) || tris.is_empty() {
            return None;
        }
        let rest_links = match exclusion {
            Exclusion::Rings => None,
            Exclusion::Rest(l) => Some(l),
        };
        let cand_cap = if rest_links.is_some() { REST_CAND_CAP } else { usize::MAX };
        let (ring_start, ring) = match rest_links {
            None => Self::link_rings(n, links),
            Some(l) => Self::rest_rings(n, l, radius),
        };
        let mut edges: Vec<[u32; 2]> = tris
            .iter()
            .flat_map(|t| [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]])
            .map(|[a, b]| [a.min(b), a.max(b)])
            .collect();
        edges.sort_unstable();
        edges.dedup();
        let mut uf = UnionFind::new(n);
        for &[a, b] in &edges {
            uf.union(a, b);
        }
        let shell: Vec<u32> = (0..n as u32).map(|v| uf.find(v)).collect();
        Some(SelfCollision {
            tris,
            ring_start,
            ring,
            radius,
            margin: if rest_links.is_some() { REST_MARGIN_EDGES } else { MARGIN_EDGES } * edge,
            push_margin: MARGIN_EDGES * edge,
            built_at: Vec::new(),
            cand_start: Vec::new(),
            cand: Vec::new(),
            cand_cap,
            any_number: false,
            too_many: None,
            edges,
            shell,
            region: vec![0; n],
            edge,
            substeps: 0,
            tri_n: Vec::new(),
            tri_stamp: Vec::new(),
            moved: Vec::new(),
            solve_id: 0,
            released: false,
            builds: 0,
            contacts: 0,
            pierced: 0,
            crossed: 0,
        })
    }

    /// The contact edge (m) it was built with.
    #[cfg(test)]
    pub(super) fn contact_edge(&self) -> f32 {
        self.edge
    }

    /// The vertices within [`RINGS`] links of each vertex (see
    /// [`RING_CAP`]): `ring[ring_start[i]..ring_start[i + 1]]`.
    fn link_rings(n: usize, links: &[(u32, u32)]) -> (Vec<u32>, Vec<u32>) {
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
        (ring_start, ring)
    }

    /// The vertices less than `radius` from each vertex along the mesh
    /// edges at their rest lengths `lens` (a, b, length): a shortest-path
    /// search bounded by `radius` (at most [`RING_CAP`] vertices each).
    fn rest_rings(n: usize, lens: &[(u32, u32, f32)], radius: f32) -> (Vec<u32>, Vec<u32>) {
        let mut adj_start = vec![0u32; n + 1];
        for &(a, b, _) in lens {
            adj_start[a as usize + 1] += 1;
            adj_start[b as usize + 1] += 1;
        }
        for i in 0..n {
            adj_start[i + 1] += adj_start[i];
        }
        let mut adj = vec![(0u32, 0.0f32); adj_start[n] as usize];
        let mut fill = adj_start.clone();
        for &(a, b, l) in lens {
            adj[fill[a as usize] as usize] = (b, l);
            fill[a as usize] += 1;
            adj[fill[b as usize] as usize] = (a, l);
            fill[b as usize] += 1;
        }
        drop(fill);
        // Dijkstra from each vertex, bounded by `radius`: a heap of
        // (distance bits, slot), the nearest first (lowest slot on a tie;
        // distances are not negative, so their bits sort as they do).
        // `seen` marks a vertex reached from this source, `done` one
        // settled; a heap entry whose distance is no longer the vertex's is
        // stale.
        let mut seen = vec![u32::MAX; n];
        let mut done = vec![u32::MAX; n];
        let mut dist = vec![0.0f32; n];
        let mut heap: BinaryHeap<Reverse<(u32, u32)>> = BinaryHeap::new();
        let mut found: Vec<u32> = Vec::new();
        let mut ring_start = Vec::with_capacity(n + 1);
        ring_start.push(0u32);
        let mut ring: Vec<u32> = Vec::new();
        for i in 0..n {
            let tag = i as u32;
            seen[i] = tag;
            dist[i] = 0.0;
            heap.clear();
            heap.push(Reverse((0.0f32.to_bits(), tag)));
            found.clear();
            while let Some(Reverse((db, v))) = heap.pop() {
                let vu = v as usize;
                if done[vu] == tag || db != dist[vu].to_bits() {
                    continue;
                }
                done[vu] = tag;
                if vu != i {
                    found.push(v);
                    if found.len() >= RING_CAP {
                        break;
                    }
                }
                let dv = dist[vu];
                for &(u, l) in &adj[adj_start[vu] as usize..adj_start[vu + 1] as usize] {
                    // A negative or NaN length is no path.
                    if !(l >= 0.0) {
                        continue;
                    }
                    let d = dv + l;
                    let uu = u as usize;
                    if !(d < radius) || done[uu] == tag {
                        continue;
                    }
                    if seen[uu] != tag || d < dist[uu] {
                        seen[uu] = tag;
                        dist[uu] = d;
                        heap.push(Reverse((d.to_bits(), u)));
                    }
                }
            }
            ring.extend_from_slice(&found);
            ring_start.push(ring.len() as u32);
        }
        (ring_start, ring)
    }

    pub(super) fn memory_bytes(&self) -> usize {
        self.tris.capacity() * 12
            + (self.ring_start.capacity()
                + self.ring.capacity()
                + self.cand_start.capacity()
                + self.shell.capacity())
                * 4
            + self.built_at.capacity() * 12
            + self.cand.capacity() * 8
            + self.edges.capacity() * 8
            + self.region.capacity()
            + self.tri_n.capacity() * 16
            + (self.tri_stamp.capacity() + self.moved.capacity()) * 4
    }

    fn rings(&self, i: u32) -> &[u32] {
        &self.ring[self.ring_start[i as usize] as usize..self.ring_start[i as usize + 1] as usize]
    }

    /// Rebuilds the candidate list once the vertices' motions since the
    /// last build spread by more than `margin` (see the module notes).
    fn refresh(&mut self, x: &[Point3], free: &[u32]) {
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
        self.build(x, free);
    }

    fn build(&mut self, x: &[Point3], free: &[u32]) {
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
        // The old list: a pair found again keeps its side.
        let old_start = std::mem::take(&mut self.cand_start);
        let old = std::mem::take(&mut self.cand);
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
        let most = if self.any_number { usize::MAX } else { max_candidates(free.len()) };
        let find2 = find;
        // Candidates found by all groups so far.
        let all = AtomicUsize::new(0);
        let all = &all;
        // One group: its vertices against the triangles of the 27 cells
        // around theirs. Returns (free index, triangle, side).
        // One group's result: (free index, count) per vertex with any
        // candidates, and the candidates (triangle, side) in that order.
        type Found = (Vec<(u32, u32)>, Vec<(u32, f32)>);
        let run = |&(g0, g1): &(u32, u32)| -> Found {
            if all.load(Relaxed) > most {
                return Default::default();
            }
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
                // One vertex's candidates: (triangle, side, distance).
                let mut cur: Vec<(u32, f32, f32)> = Vec::new();
                let cap = this.cand_cap;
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
                    cur.clear();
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
                            if let Some((dist, side)) = point_tri(p, tv.map(|v| x[v as usize])) {
                                if dist < find2 {
                                    cur.push((t, side, dist));
                                }
                            }
                        }
                    }
                    // Clear the marks (the scratch outlives this build).
                    mark[i as usize] = 0;
                    for &v in this.rings(i) {
                        mark[v as usize] = 0;
                    }
                    // By triangle, each once (a triangle binned in several
                    // cells is found once per cell, the same each time).
                    cur.sort_unstable_by_key(|a| a.0);
                    cur.dedup_by_key(|a| a.0);
                    if cur.len() > cap {
                        // The nearest `cap` (ties by triangle: a unique
                        // order, so the same set on any thread count).
                        cur.select_nth_unstable_by(cap, |a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)));
                        cur.truncate(cap);
                        cur.sort_unstable_by_key(|a| a.0);
                    }
                    if !cur.is_empty() {
                        if all.fetch_add(cur.len(), Relaxed) + cur.len() > most {
                            return Default::default();
                        }
                        counts.push((k, cur.len() as u32));
                        out.extend(cur.iter().map(|&(t, side, _)| (t, side)));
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
        self.cand_start.resize(free.len() + 1, 0);
        if all.load(Relaxed) > most {
            self.too_many = Some(most);
            return;
        }
        // Candidates by free index: each vertex is in one group, its
        // candidates there already sorted by triangle.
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
        // Sides: a pair already in the old list keeps its side (a crossing
        // since then is not taken as the new side); a new pair takes the
        // side it is on now, but none in a crossed region (the analysis
        // runs before the first build, so a cloth that starts crossed, or
        // a resumed simulation, does not record its crossings as sides).
        let same = old_start.len() == free.len() + 1;
        for (k, &i) in free.iter().enumerate() {
            let olds = if same {
                &old[old_start[k] as usize..old_start[k + 1] as usize]
            } else {
                &[][..]
            };
            for j in self.cand_start[k] as usize..self.cand_start[k + 1] as usize {
                let t = self.cand[j].0;
                if let Ok(o) = olds.binary_search_by_key(&t, |o| o.0) {
                    if olds[o].1 != 0.0 {
                        self.cand[j].1 = olds[o].1;
                        continue;
                    }
                }
                let tv = self.tris[t as usize];
                if self.crossed > 0 && self.in_region(i, tv) {
                    self.cand[j].1 = 0.0;
                    self.released = true;
                }
            }
        }
    }

    /// Whether a pair is in a crossed region: its vertex, or a corner of
    /// its triangle.
    fn in_region(&self, i: u32, tv: [u32; 3]) -> bool {
        self.region[i as usize] != 0 || tv.iter().any(|&v| self.region[v as usize] != 0)
    }

    /// Candidates in the list now.
    #[cfg(test)]
    pub(super) fn candidates(&self) -> usize {
        self.cand.len()
    }

    /// Forgets the history (candidates, sides, crossed regions) after the
    /// cloth was put in a new shape: the next solve analyses and builds
    /// afresh.
    pub(super) fn forget(&mut self) {
        self.too_many = None;
        self.built_at.clear();
        self.cand_start.clear();
        self.cand.clear();
        self.region.iter_mut().for_each(|r| *r = 0);
        self.crossed = 0;
        self.released = false;
        self.substeps = 0;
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
        if free.is_empty() || self.too_many.is_some() {
            self.contacts = 0;
            return;
        }
        if self.substeps % ANALYZE_EVERY == 0 {
            self.analyze(x, free);
        }
        self.refresh(x, free);
        self.substeps = self.substeps.wrapping_add(1);
        let r = self.radius;
        let cap = self.radius + self.push_margin;
        let mut contacts = 0u32;
        if self.tri_n.len() != self.tris.len() || self.moved.len() != x.len() {
            self.tri_n = vec![[0.0; 4]; self.tris.len()];
            self.tri_stamp = vec![0; self.tris.len()];
            self.moved = vec![0; x.len()];
            self.solve_id = 0;
        }
        self.solve_id = self.solve_id.wrapping_add(1);
        if self.solve_id == 0 {
            // Wrapped: no stamp from long ago may look current.
            self.tri_stamp.iter_mut().for_each(|s| *s = 0);
            self.moved.iter_mut().for_each(|s| *s = 0);
            self.solve_id = 1;
        }
        let id = self.solve_id;
        let (tris, tri_n, tri_stamp, moved) = (&self.tris, &mut self.tri_n, &mut self.tri_stamp, &mut self.moved);
        for (k, &i) in free.iter().enumerate() {
            let iu = i as usize;
            for c in &mut self.cand[self.cand_start[k] as usize..self.cand_start[k + 1] as usize] {
                let (t, recorded) = *c;
                if recorded == 0.0 {
                    continue;
                }
                let side = if recorded > 0.0 { 1.0 } else { -1.0 };
                let tv = tris[t as usize];
                let q = tv.map(|v| x[v as usize]);
                // The unit normal from the positions as they are now (a
                // corner moved by a contact this solve is computed again):
                // the same bits as computing it here every time.
                let fresh = tri_stamp[t as usize] == id && tv.iter().all(|&v| moved[v as usize] != id);
                let [ux, uy, uz, nl] = if fresh {
                    tri_n[t as usize]
                } else {
                    let n = cross(sub(q[1], q[0]), sub(q[2], q[0]));
                    let nl = length(n);
                    let u = scale(n, 1.0 / nl);
                    tri_n[t as usize] = [u[0], u[1], u[2], nl];
                    tri_stamp[t as usize] = id;
                    [u[0], u[1], u[2], nl]
                };
                if !(nl > 0.0) {
                    continue;
                }
                // `n * (side / |n|)` is `(n / |n|) * side` exactly (side is
                // +-1).
                let n = scale([ux, uy, uz], side);
                let p = x[iu];
                let d = dot(sub(p, q[0]), n);
                // At least `radius` off the plane on its side: no contact,
                // and no side to follow (the vertex is not past the plane).
                if d >= r {
                    continue;
                }
                let Some(b) = bary(p, q) else {
                    continue;
                };
                if b.iter().any(|&c| c < 0.0) {
                    // Outside the triangle's prism the vertex may pass its
                    // plane (around an edge) without crossing it: follow it.
                    if d < 0.0 {
                        c.1 = -recorded;
                    }
                    continue;
                }
                let wt = tv.map(|v| w[v as usize]);
                let denom = w[iu] + b[0] * b[0] * wt[0] + b[1] * b[1] * wt[1] + b[2] * b[2] * wt[2];
                if !(denom > 0.0) {
                    continue;
                }
                // A vertex already more than `radius` on the other side at
                // the substep's start did not cross now (a stale side): not a
                // contact, so it is never thrown across.
                let mut pt = [0.0f32; 3];
                for m in 0..3 {
                    pt = add(pt, scale(prev[tv[m] as usize], b[m]));
                }
                if dot(sub(prev[iu], pt), n) < -r {
                    continue;
                }
                contacts += 1;
                moved[iu] = id;
                for &v in &tv {
                    moved[v as usize] = id;
                }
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

impl SelfCollision {
    /// Finds where the cloth has passed through itself and stops enforcing
    /// the candidate pairs there (the global intersection analysis of
    /// Baraff, Witkin and Kass, "Untangling Cloth", SIGGRAPH 2003; the
    /// regions are left to the cloth's own forces, not pushed back).
    /// The cloth's edges that pass through one of its triangles are where
    /// the two layers' intersection curves cross the mesh: cutting the
    /// cloth along them splits off the regions those curves enclose, and
    /// every piece but the largest of its connected piece is a region that
    /// went through. A pair with its vertex or a triangle corner there gets
    /// side 0 (not enforced); other pairs keep their sides. Where a closed
    /// intersection curve encloses most of a piece, the enclosed part is
    /// the largest and the rest is released instead: the analysis tells
    /// which part went through only by size.
    fn analyze(&mut self, x: &[Point3], free: &[u32]) {
        let hit = self.pierced_edges(x);
        let pierced = hit.iter().filter(|&&h| h).count() as u32;
        self.pierced = pierced;
        let n = x.len();
        if pierced == 0 {
            if self.crossed > 0 {
                self.region.iter_mut().for_each(|r| *r = 0);
                self.crossed = 0;
            }
        } else {
            let mut uf = UnionFind::new(n);
            for (e, &[a, b]) in self.edges.iter().enumerate() {
                if !hit[e] {
                    uf.union(a, b);
                }
            }
            let comp: Vec<u32> = (0..n as u32).map(|v| uf.find(v)).collect();
            let mut size = vec![0u32; n];
            for &c in &comp {
                size[c as usize] += 1;
            }
            // The largest piece of each connected piece (lowest root on a
            // tie) is not a crossed region.
            let mut best: Vec<u32> = vec![u32::MAX; n];
            for v in 0..n {
                let (sh, c) = (self.shell[v] as usize, comp[v]);
                let b = best[sh];
                if b == u32::MAX || size[c as usize] > size[b as usize] || (size[c as usize] == size[b as usize] && c < b) {
                    best[sh] = c;
                }
            }
            let mut crossed = 0;
            for v in 0..n {
                let inside = comp[v] != best[self.shell[v] as usize];
                self.region[v] = inside as u8;
                crossed += inside as u32;
            }
            self.crossed = crossed;
        }
        // A pair in a region is no longer enforced: its recorded side is
        // the one it crossed from, and holding it there would hold the
        // crossing in place. A pair released earlier whose region is gone
        // takes its side again from where it is now (just found free of
        // crossings; the positions at the last build may be crossed).
        if (self.crossed == 0 && !self.released) || self.cand_start.len() != free.len() + 1 {
            // Nothing to release or restore, or no list yet (the first
            // build reads the regions itself).
            return;
        }
        let mut released = false;
        for (k, &i) in free.iter().enumerate() {
            for j in self.cand_start[k] as usize..self.cand_start[k + 1] as usize {
                let t = self.cand[j].0;
                let tv = self.tris[t as usize];
                if self.crossed > 0 && self.in_region(i, tv) {
                    self.cand[j].1 = 0.0;
                    released = true;
                } else if self.cand[j].1 == 0.0 {
                    // None (a degenerate triangle): the pair stays off,
                    // and takes a side at the next build.
                    if let Some((_, side)) = point_tri(x[i as usize], tv.map(|v| x[v as usize])) {
                        self.cand[j].1 = side;
                    }
                }
            }
        }
        self.released = released;
    }

    /// For each edge (as in `edges`): whether it passes through a cloth
    /// triangle it does not touch. Triangles are binned by bounding box on
    /// a hashed grid of cells two contact edges wide; each edge tests the
    /// triangles in the cells its own box touches.
    fn pierced_edges(&self, x: &[Point3]) -> Vec<bool> {
        let h = 2.0 * self.edge;
        if !(h > 0.0 && h.is_finite()) {
            return vec![false; self.edges.len()];
        }
        let inv = 1.0 / h;
        let cell = |p: Point3| p.map(|c| libm::floorf(c * inv).clamp(-CELL_CLAMP, CELL_CLAMP) as i32);
        let nb = (2 * self.tris.len()).next_power_of_two();
        let mask = nb as u32 - 1;
        let bucket = |c: [i32; 3]| {
            ((c[0] as u32).wrapping_mul(73_856_093)
                ^ (c[1] as u32).wrapping_mul(19_349_663)
                ^ (c[2] as u32).wrapping_mul(83_492_791))
                & mask
        };
        let boxed = |ps: &[Point3]| -> Option<([i32; 3], [i32; 3])> {
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for p in ps {
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
            if !lo.iter().chain(&hi).all(|c| c.is_finite()) {
                return None;
            }
            let (a, b) = (cell(lo), cell(hi));
            (0..3).all(|d| (b[d] as i64 - a[d] as i64) < MAX_CROSS_SPAN).then_some((a, b))
        };
        // Each binned triangle's cell box: an edge tests a triangle only in
        // the first cell their boxes share (once, and never a triangle in
        // the bucket by a hash collision: one whose box misses the edge's
        // cannot meet it). Unbinned: an empty box.
        let mut tbox: Vec<([i32; 3], [i32; 3])> = vec![([0; 3], [-1; 3]); self.tris.len()];
        let mut entries = 0usize;
        for (t, tv) in self.tris.iter().enumerate() {
            if let Some((a, b)) = boxed(&tv.map(|v| x[v as usize])) {
                tbox[t] = (a, b);
                entries += (0..3).map(|d| (b[d] - a[d] + 1) as usize).product::<usize>();
            }
        }
        // Sized exactly: at most MAX_CROSS_SPAN^3 entries per triangle
        // however far the cloth stretches.
        let mut tb: Vec<(u32, u32)> = Vec::with_capacity(entries);
        for (t, &(a, b)) in tbox.iter().enumerate() {
            if b[0] < a[0] {
                continue;
            }
            let first = tb.len();
            for cx in a[0]..=b[0] {
                for cy in a[1]..=b[1] {
                    for cz in a[2]..=b[2] {
                        tb.push((bucket([cx, cy, cz]), t as u32));
                    }
                }
            }
            tb[first..].sort_unstable();
            let mut w = first;
            for r in first..tb.len() {
                if r == first || tb[r] != tb[w - 1] {
                    tb[w] = tb[r];
                    w += 1;
                }
            }
            tb.truncate(w);
        }
        let mut start = vec![0u32; nb + 1];
        for &(b, _) in &tb {
            start[b as usize + 1] += 1;
        }
        for k in 0..nb {
            start[k + 1] += start[k];
        }
        let mut slot = start.clone();
        let mut order = vec![0u32; tb.len()];
        for &(b, t) in &tb {
            order[slot[b as usize] as usize] = t;
            slot[b as usize] += 1;
        }
        drop((tb, slot));
        let (tris, tbox) = (&self.tris, &tbox);
        let test = |&[ea, eb]: &[u32; 2]| -> bool {
            let (pa, pb) = (x[ea as usize], x[eb as usize]);
            let Some((a, b)) = boxed(&[pa, pb]) else {
                return false;
            };
            for cx in a[0]..=b[0] {
                for cy in a[1]..=b[1] {
                    for cz in a[2]..=b[2] {
                        let k = bucket([cx, cy, cz]) as usize;
                        for &t in &order[start[k] as usize..start[k + 1] as usize] {
                            let (lo, hi) = tbox[t as usize];
                            let first = [lo[0].max(a[0]), lo[1].max(a[1]), lo[2].max(a[2])];
                            if first != [cx, cy, cz] || (0..3).any(|d| first[d] > hi[d].min(b[d])) {
                                continue;
                            }
                            let tv = tris[t as usize];
                            if !tv.contains(&ea)
                                && !tv.contains(&eb)
                                && segment_hits_triangle(pa, pb, tv.map(|v| x[v as usize]))
                            {
                                return true;
                            }
                        }
                    }
                }
            }
            false
        };
        #[cfg(feature = "rayon")]
        {
            use rayon::prelude::*;
            self.edges.par_iter().with_min_len(1024).map(test).collect()
        }
        #[cfg(not(feature = "rayon"))]
        {
            self.edges.iter().map(test).collect()
        }
    }
}

/// Substeps between crossing analyses ([`SelfCollision::analyze`]).
const ANALYZE_EVERY: u32 = 16;
/// Most grid cells an edge's or a triangle's box may span along each axis
/// in the crossing search (cells are two contact edges wide; a longer edge
/// or triangle is not tested: on an even cloth that is one stretched
/// threefold, and around a fan's hub or a cone's apex the long slivers
/// would make every hub edge test every sliver).
const MAX_CROSS_SPAN: i64 = 3;

/// Whether segment `a`-`b` passes through the inside of triangle `q`
/// (signed volumes in f64; touching does not count).
fn segment_hits_triangle(a: Point3, b: Point3, q: [Point3; 3]) -> bool {
    let d = |p: Point3| [p[0] as f64, p[1] as f64, p[2] as f64];
    let vol = |p: [f64; 3], r: [f64; 3], s: [f64; 3], t: [f64; 3]| {
        let (u, v, w) = (
            [r[0] - p[0], r[1] - p[1], r[2] - p[2]],
            [s[0] - p[0], s[1] - p[1], s[2] - p[2]],
            [t[0] - p[0], t[1] - p[1], t[2] - p[2]],
        );
        u[0] * (v[1] * w[2] - v[2] * w[1]) - u[1] * (v[0] * w[2] - v[2] * w[0]) + u[2] * (v[0] * w[1] - v[1] * w[0])
    };
    let (a, b, q) = (d(a), d(b), q.map(d));
    let (va, vb) = (vol(q[0], q[1], q[2], a), vol(q[0], q[1], q[2], b));
    if !(va * vb < 0.0) {
        return false;
    }
    let e = [vol(a, b, q[0], q[1]), vol(a, b, q[1], q[2]), vol(a, b, q[2], q[0])];
    e.iter().all(|&v| v > 0.0) || e.iter().all(|&v| v < 0.0)
}

/// Union-find over vertex slots (path halving; the lower root wins, so a
/// set's root is its lowest slot whatever the order of the unions).
struct UnionFind {
    parent: Vec<u32>,
}

impl UnionFind {
    fn new(n: usize) -> UnionFind {
        UnionFind { parent: (0..n as u32).collect() }
    }
    fn find(&mut self, mut v: u32) -> u32 {
        while self.parent[v as usize] != v {
            let g = self.parent[self.parent[v as usize] as usize];
            self.parent[v as usize] = g;
            v = g;
        }
        v
    }
    fn union(&mut self, a: u32, b: u32) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            let (lo, hi) = (ra.min(rb), ra.max(rb));
            self.parent[hi as usize] = lo;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    type Strip = (Vec<Point3>, Vec<[u32; 3]>, Vec<(u32, u32)>, Vec<u32>);

    /// A 30 x 10 strip of 2 cm quads folded in half: the first half flat at
    /// y = 0, the second half back over it at y = 0.04, with a 3 x 3 patch
    /// of the upper half pushed down through the lower one (to y = `dent`).
    /// Returns (positions, triangles, links, the pushed-through vertices).
    fn folded_strip_with_a_dent(dent_y: f32) -> Strip {
        let (nu, nv, h) = (30u32, 10u32, 0.02f32);
        let w = nu + 1;
        let mut x = Vec::new();
        let mut dent = Vec::new();
        for v in 0..=nv {
            for u in 0..=nu {
                // The upper half is shifted off the lower half's grid lines,
                // so its edges cross the lower triangles' insides.
                let (px, py, pz) = if u <= 15 {
                    (u as f32 * h, 0.0, v as f32 * h)
                } else {
                    ((30 - u) as f32 * h + 0.0033, 0.04, v as f32 * h + 0.0071)
                };
                let dented = (22..=24).contains(&u) && (4..=6).contains(&v);
                if dented {
                    dent.push(v * w + u);
                }
                x.push([px, if dented { dent_y } else { py }, pz]);
            }
        }
        let (mut tris, mut links) = (Vec::new(), Vec::new());
        for v in 0..nv {
            for u in 0..nu {
                let a = v * w + u;
                let (b, c, d) = (a + 1, a + w + 1, a + w);
                tris.push([a, b, c]);
                tris.push([a, c, d]);
                links.extend_from_slice(&[(a, b), (a, d), (a, c), (b, d)]);
            }
        }
        for v in 0..nv {
            links.push((v * w + nu, (v + 1) * w + nu));
        }
        for u in 0..nu {
            links.push((nv * w + u, nv * w + u + 1));
        }
        (x, tris, links, dent)
    }

    /// Pairs in a stack of square sheets of `side` by `side` edges of 1,
    /// `gap` apart, each half an edge aside from the one below.
    fn stacked(side: u32, layers: u32, gap: f32) -> (usize, usize) {
        let w = side + 1;
        let (mut x, mut tris, mut links) = (Vec::new(), Vec::new(), Vec::new());
        for l in 0..layers {
            let (first, aside) = (l * w * w, (l % 2) as f32 * 0.5);
            for v in 0..w {
                for u in 0..w {
                    x.push([u as f32 + aside, l as f32 * gap, v as f32 + aside]);
                    let a = first + v * w + u;
                    if u < side {
                        links.push((a, a + 1));
                    }
                    if v < side {
                        links.push((a, a + w));
                    }
                    if u < side && v < side {
                        links.extend([(a, a + w + 1), (a + 1, a + w)]);
                        tris.extend([[a, a + w, a + w + 1], [a, a + w + 1, a + 1]]);
                    }
                }
            }
        }
        // Thicker than the layers can be told apart: the contact distance is
        // 0.4 edges.
        let mut c = SelfCollision::new(x.len(), tris, &links, 1.0, 1.0, Exclusion::Rings).unwrap();
        assert_eq!(c.radius, 0.4);
        let free: Vec<u32> = (0..x.len() as u32).collect();
        c.build(&x, &free);
        assert_eq!(c.too_many, None, "{layers} layers of {side} by {side}");
        (x.len(), c.cand.len())
    }

    /// Layers pressed flat on each other, at the distance contacts keep them:
    /// up to 262,144 free vertices eight stay below the limit, and in the
    /// largest cloth that is let in (about 419,000) four do and six do not.
    #[test]
    fn layers_stay_below_the_limit() {
        for layers in [2, 3, 4, 6, 8] {
            let (n, pairs) = stacked(40, layers, 0.4);
            let each = pairs as f64 / n as f64;
            eprintln!("{layers} layers: {n} vertices, {each:.1} pairs a vertex");
            assert!(pairs < max_candidates(n), "{layers} layers: {each}");
            let fits = |n: usize| each * (n as f64) < max_candidates(n) as f64;
            assert!(fits(65_536) && fits(262_144), "{layers} layers: {each}");
            assert_eq!(fits(419_000), layers <= 4, "{layers} layers: {each}");
        }
        assert_eq!(max_candidates(65_536), 1 << 24);
        assert_eq!(max_candidates(100_000), 25_600_000);
        assert_eq!(max_candidates(usize::MAX), 1 << 26);
    }

    /// Fine cloth of about 300,000 vertices, in two layers and in three: the
    /// three have more pairs than a small cloth may have.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "slow without optimisation")]
    fn a_fine_cloth_in_layers_is_no_heap() {
        for (side, layers) in [(387, 2), (315, 3)] {
            let (n, pairs) = stacked(side, layers, 0.4);
            eprintln!("{layers} layers: {n} vertices, {pairs} pairs, limit {}", max_candidates(n));
            assert!(n > 299_000, "{n}");
            assert_eq!(pairs > max_candidates(0), layers == 3, "{pairs}");
        }
    }

    #[test]
    fn a_crossed_region_is_not_enforced() {
        let (mut x, tris, links, dent) = folded_strip_with_a_dent(-0.015);
        let n = x.len();
        let mut sc = SelfCollision::new(n, tris, &links, 0.01, 0.02, Exclusion::Rings).unwrap();
        let free: Vec<u32> = (0..n as u32).collect();
        let (prev, w) = (x.clone(), vec![1.0f32; n]);
        // The first substep builds the list and analyses the crossings.
        sc.solve(&mut x, &prev, &w, &free, 0.0);
        assert!(sc.pierced > 0 && sc.crossed > 0, "pierced {}, crossed {}", sc.pierced, sc.crossed);
        for &v in &dent {
            assert_eq!(sc.region[v as usize], 1, "dented vertex {v} not in a crossed region");
        }
        // The dent's vertices are candidates of the lower layer (not
        // vacuous), and no pair touching a region is enforced.
        let mut dent_pairs = 0;
        for (k, &i) in free.iter().enumerate() {
            for &(t, side) in &sc.cand[sc.cand_start[k] as usize..sc.cand_start[k + 1] as usize] {
                if dent.contains(&i) {
                    dent_pairs += 1;
                }
                if sc.in_region(i, sc.tris[t as usize]) {
                    assert_eq!(side, 0.0, "pair ({i}, {t}) in a crossed region keeps side {side}");
                }
            }
        }
        assert!(dent_pairs > 0);
        // So the dent is not held where it crossed: no contact moves it.
        for &v in &dent {
            assert_eq!(x[v as usize], prev[v as usize], "dented vertex {v} was pushed");
        }
    }

    #[test]
    fn released_pairs_are_enforced_again_once_the_cloth_untangles() {
        // Starts crossed (a shallow dent through the lower half), then the
        // dent is lifted back above the lower half, less than the search
        // margin, so the list is not rebuilt: the next analysis must
        // enforce the dent's pairs again, on the side they are on now.
        let (mut x, tris, links, dent) = folded_strip_with_a_dent(-0.005);
        let n = x.len();
        let mut sc = SelfCollision::new(n, tris, &links, 0.01, 0.02, Exclusion::Rings).unwrap();
        let free: Vec<u32> = (0..n as u32).collect();
        let w = vec![1.0f32; n];
        let prev = x.clone();
        sc.solve(&mut x, &prev, &w, &free, 0.0);
        assert!(sc.crossed > 0, "crossed {}", sc.crossed);
        let builds = sc.builds;
        for &v in &dent {
            x[v as usize][1] = 0.02;
        }
        for _ in 0..ANALYZE_EVERY {
            let prev = x.clone();
            sc.solve(&mut x, &prev, &w, &free, 0.0);
        }
        assert_eq!(sc.builds, builds, "the list was rebuilt");
        assert_eq!(sc.crossed, 0);
        let mut dent_pairs = 0;
        for (k, &i) in free.iter().enumerate() {
            if !dent.contains(&i) {
                continue;
            }
            for &(t, side) in &sc.cand[sc.cand_start[k] as usize..sc.cand_start[k + 1] as usize] {
                let tv = sc.tris[t as usize];
                let (_, now) = point_tri(x[i as usize], tv.map(|v| x[v as usize])).unwrap();
                assert_eq!(side, now, "dent vertex {i}, triangle {t}: side {side}, on {now}");
                dent_pairs += 1;
            }
        }
        assert!(dent_pairs > 0);
    }

    /// Two separate 10 x 10 sheets of 2 cm quads, the upper `gap` above the
    /// lower (pinned); the upper is driven down 1 mm per substep for 40
    /// substeps. Returns the height its centre ends at.
    fn pressed_layers(gap: f32) -> f32 {
        let (nq, h) = (10u32, 0.02f32);
        let w = nq + 1;
        let mut x = Vec::new();
        for layer in 0..2u32 {
            for v in 0..=nq {
                for u in 0..=nq {
                    x.push([u as f32 * h + 0.003, layer as f32 * gap, v as f32 * h + 0.007 * layer as f32]);
                }
            }
        }
        let (mut tris, mut links) = (Vec::new(), Vec::new());
        for layer in 0..2u32 {
            let o = layer * w * w;
            for v in 0..nq {
                for u in 0..nq {
                    let a = o + v * w + u;
                    let (b, c, d) = (a + 1, a + w + 1, a + w);
                    tris.push([a, b, c]);
                    tris.push([a, c, d]);
                    links.extend_from_slice(&[(a, b), (a, d), (a, c), (b, d)]);
                }
            }
        }
        let n = x.len();
        let mut sc = SelfCollision::new(n, tris, &links, 0.006, 0.02, Exclusion::Rings).unwrap();
        assert_eq!(sc.radius, 0.006);
        let free: Vec<u32> = ((w * w)..n as u32).collect();
        let wts: Vec<f32> = (0..n).map(|i| if i < (w * w) as usize { 0.0 } else { 1.0 }).collect();
        for _ in 0..40 {
            let prev = x.clone();
            for &i in &free {
                x[i as usize][1] -= 0.001;
            }
            sc.solve(&mut x, &prev, &wts, &free, 0.0);
        }
        x[(w * w + 5 * w + 5) as usize][1]
    }

    #[test]
    fn layers_closer_than_radius_at_the_first_build_hold() {
        // A cloth that starts (or resumes) with layers closer than the
        // contact distance keeps them on the sides they are on: a pair
        // found that close is enforced from the first build.
        let far = pressed_layers(0.007);
        let near = pressed_layers(0.005);
        assert!(far > 0.0, "upper layer started 7 mm above ends at {far}");
        assert!(near > 0.0, "upper layer started 5 mm above (inside the radius) ends at {near}");
    }


    /// A strip two 2 cm quads wide folded back over itself at u = 5: the
    /// lower part (u <= 5, pinned) flat at y = 0, the upper part (u >= 6)
    /// `gap` above it and off its grid lines, driven down 1 mm per substep
    /// for 20 substeps. Returns the end height of vertex (u 6, v 1), one
    /// link from the hinge, over the lower triangles at u 4..5.
    fn tight_fold(exclusion_rest: bool) -> f32 {
        let (nu, nv, e) = (10u32, 2u32, 0.02f32);
        let w = nu + 1;
        let mut x = Vec::new();
        for v in 0..=nv {
            for u in 0..=nu {
                x.push(if u <= 5 {
                    [u as f32 * e, 0.0, v as f32 * e]
                } else {
                    [(10 - u) as f32 * e + 0.0033, 0.004, v as f32 * e + 0.0021]
                });
            }
        }
        let (mut tris, mut links) = (Vec::new(), Vec::new());
        for v in 0..nv {
            for u in 0..nu {
                let a = v * w + u;
                let (b, c, d) = (a + 1, a + w + 1, a + w);
                tris.push([a, b, c]);
                tris.push([a, c, d]);
                links.extend_from_slice(&[(a, b), (a, d), (a, c), (b, d)]);
            }
        }
        for v in 0..nv {
            links.push((v * w + nu, (v + 1) * w + nu));
        }
        for u in 0..nu {
            links.push((nv * w + u, nv * w + u + 1));
        }
        let n = x.len();
        let lens: Vec<(u32, u32, f32)> = links.iter().map(|&(a, b)| (a, b, e)).collect();
        let exclusion = if exclusion_rest { Exclusion::Rest(&lens) } else { Exclusion::Rings };
        let mut sc = SelfCollision::new(n, tris, &links, 0.006, e, exclusion).unwrap();
        let free: Vec<u32> = (0..n as u32).filter(|&i| i % w >= 6).collect();
        let wts: Vec<f32> = (0..n as u32).map(|i| if i % w >= 6 { 1.0 } else { 0.0 }).collect();
        for _ in 0..20 {
            let prev = x.clone();
            for &i in &free {
                x[i as usize][1] -= 0.001;
            }
            sc.solve(&mut x, &prev, &wts, &free, 0.0);
        }
        x[(w + 6) as usize][1]
    }

    #[test]
    fn the_rest_exclusion_holds_a_fold_one_link_across() {
        let rings = tight_fold(false);
        let rest = tight_fold(true);
        assert!(rings < 0.0, "with the ring exclusion the fold passes through (ends at {rings})");
        assert!(rest > 0.0, "with the rest exclusion the fold is held above (ends at {rest})");
    }

    #[test]
    fn rest_rings_hold_only_vertices_nearer_than_the_radius() {
        // A path 0 - 1 - 2 - 3 with edges 1 cm, 2 mm, 1 cm: at a 5 mm
        // radius only 1 and 2 see each other.
        let lens = [(0u32, 1u32, 0.01f32), (1, 2, 0.002), (2, 3, 0.01)];
        let (start, ring) = SelfCollision::rest_rings(4, &lens, 0.005);
        let of = |i: usize| &ring[start[i] as usize..start[i + 1] as usize];
        assert!(of(0).is_empty() && of(3).is_empty());
        assert_eq!(of(1), &[2]);
        assert_eq!(of(2), &[1]);
    }

    #[test]
    fn rest_candidates_keep_the_nearest_by_distance_then_triangle() {
        // One free vertex at the origin under 120 small level triangles,
        // three at each of 40 heights (1 to 40 cm; triangle t at height
        // level t * 37 mod 40), all within reach. The cap keeps 64: the 21
        // nearest levels whole (63) and, of the 22nd, the lowest triangle.
        let nt = 120u32;
        let level = |t: u32| (t * 37) % 40;
        let mut x: Vec<Point3> = vec![[0.0; 3]];
        let mut tris = Vec::new();
        for t in 0..nt {
            let h = 0.01 * (level(t) + 1) as f32;
            let b = x.len() as u32;
            x.extend([[-0.1, h, -0.1], [0.2, h, -0.1], [-0.1, h, 0.2]]);
            tris.push([b, b + 1, b + 2]);
        }
        // Contact edge 1 m, thickness 0.4: radius 0.4, reach 0.9 m.
        let mut sc = SelfCollision::new(x.len(), tris, &[], 0.4, 1.0, Exclusion::Rest(&[])).unwrap();
        sc.build(&x, &[0]);
        let got: Vec<u32> = sc.cand[sc.cand_start[0] as usize..sc.cand_start[1] as usize].iter().map(|c| c.0).collect();
        let mut want: Vec<u32> = (0..nt).collect();
        want.sort_by_key(|&t| (level(t), t));
        want.truncate(REST_CAND_CAP);
        want.sort_unstable();
        assert_eq!(REST_CAND_CAP, 64);
        assert_eq!(got, want);
        // Every candidate keeps the vertex on its side: the triangles'
        // normals point down, towards it.
        assert!(sc.cand[..64].iter().all(|c| c.1 == 1.0));
        // With the rings (no cap) all 120 are candidates.
        let tris: Vec<[u32; 3]> = (0..nt).map(|t| [1 + 3 * t, 2 + 3 * t, 3 + 3 * t]).collect();
        let mut rings = SelfCollision::new(x.len(), tris, &[], 0.4, 1.0, Exclusion::Rings).unwrap();
        rings.build(&x, &[0]);
        assert_eq!(rings.cand_start[1], nt);
    }

    #[test]
    fn rest_rings_take_zero_lengths_skip_nan_and_stop_at_the_cap() {
        // A star: hub 0 with RING_CAP + 20 spokes of length 0, and one
        // spoke (to the last vertex) of NaN length.
        let spokes = RING_CAP as u32 + 20;
        let mut lens: Vec<(u32, u32, f32)> = (1..=spokes).map(|v| (0, v, 0.0)).collect();
        lens.push((0, spokes + 1, f32::NAN));
        let n = spokes as usize + 2;
        let (start, ring) = SelfCollision::rest_rings(n, &lens, 0.005);
        let of = |i: usize| &ring[start[i] as usize..start[i + 1] as usize];
        // The hub: the cap, nearest (all 0) lowest slot first.
        let hub = of(0);
        assert_eq!(hub.len(), RING_CAP);
        assert_eq!(hub, &(1..=RING_CAP as u32).collect::<Vec<_>>()[..]);
        // A spoke reaches the hub through its zero edge, then the other
        // spokes, up to the cap.
        assert_eq!(of(1).len(), RING_CAP);
        assert_eq!(of(1)[0], 0);
        // The NaN spoke is reached from nowhere and reaches nothing.
        assert!(of(n - 1).is_empty());
        assert!(!ring.contains(&(spokes + 1)));
    }
}
