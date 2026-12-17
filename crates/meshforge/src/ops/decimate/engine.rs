//! The edge-collapse engine: an indexed triangle mesh over *wedges*, per-vertex
//! and per-wedge quadrics, vertex classes, and a binary heap with lazy
//! invalidation (version stamps).
//!
//! Vertices are "position vertices" (one per input mesh vertex); triangles
//! reference both their position vertices (`tv`) and their wedges (`tw`, one
//! per distinct corner-attribute value of a vertex). A UV seam is a vertex with
//! two wedges.
//!
//! Vertex classes, from the *constraint edges* around a vertex (open boundary,
//! UV/normal seam, feature edge, non-manifold edge):
//!
//! * `Free`: no constraint edge, not locked. Can move anywhere.
//! * `Chain`: exactly two constraint edges (it lies on a boundary/seam/feature
//!   line). Moves only along that line.
//! * `Fixed`: one or three-plus constraint edges (line ends and corners, e.g.
//!   where three UV charts meet), more than two wedges, or locked. Never moves,
//!   but may absorb neighbours.
//!
//! Collapse rules for an edge `(a, b)`:
//!
//! | edge | a, b | collapse |
//! |---|---|---|
//! | interior | Free, Free | full: optimal position (fallback: best point on the edge, endpoints) |
//! | interior | Free, Chain/Fixed | half: the Free one moves onto the other |
//! | interior | both constrained | refused (would pinch a boundary/seam) |
//! | constraint | Chain, Chain | along the line: best point on the segment |
//! | constraint | Chain, Fixed | half: onto the Fixed one |
//! | constraint | Fixed, Fixed | refused |
//!
//! Every candidate collapse is checked before it is applied: the link
//! condition (the two one-rings share exactly the vertices opposite the edge),
//! no vertex left with a degenerate fan, no face normal turned by more than
//! 90 degrees (or left degenerate), and no UV triangle flipped.

use super::heap::{key_of, Entry, RadixHeap};
use super::quadric::{cross, dot, lerp, sub, Gradient, Quadric};
use crate::hash::FxBuild;
use crate::skin::{Influence, SkinWeights, MAX_INFLUENCES};
use std::collections::{BinaryHeap, HashSet};

/// Which parts of a guard cost to measure.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stage {
    /// The tracked points only (a lower bound of the full cost).
    Points,
    /// The probes only, from this squared distance of the points.
    Probes(f64),
}

/// A queue entry with a measured cost, ordered cheapest first (ties by end
/// points, so the order is deterministic). Only measured entries need
/// the geometry version, keeping the radix heap at 16 bytes per edge.
#[derive(Clone, Copy, Debug)]
struct Measured(Entry, u32);

impl PartialEq for Measured {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == std::cmp::Ordering::Equal
    }
}
impl Eq for Measured {}
impl PartialOrd for Measured {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Measured {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (o.0.key, o.0.a, o.0.b).cmp(&(self.0.key, self.0.a, self.0.b))
    }
}

/// Dead triangle marker in `tv[t][0]` and dead vertex stamp.
pub(super) const NONE: u32 = u32::MAX;

/// Most wedges a vertex may have and still be handled (more: Fixed).
const MAX_WEDGES: usize = 8;
/// Most neighbours tracked when classifying a vertex (more: Fixed).
const MAX_RING: usize = 96;
/// Open shells with at least this many triangles count as anchors (see
/// `Work::anchor`).
const ANCHOR_TRIS: usize = 64;
/// Entry tag bit: the cost was measured (see `Work::run`).
const EXACT: u32 = 1 << 31;
/// Entry flag: the collapse leaves a triangle facing away from the input
/// and was deferred at a penalty; when taken, it is allowed.
const FLIPOK: u32 = 1 << 28;
/// Tag bits that are not the end points' version.
const META: u32 = EXACT | (3 << 29) | FLIPOK;
/// Cost factor (squared distance: twice the distance) of a collapse that
/// leaves a triangle facing away from the input triangle nearest it.
const FLIP_PENALTY: f64 = 4.0;
/// Most steps of a surface walk (see `Work::walk_dist2`).
const WALK_STEPS: usize = 24;
/// Smallest batch of guard measurements worth running in parallel (a
/// fork-join costs more than a few measurements, and much more on a loaded
/// machine where idle workers must be woken).
const PAR_BATCH: usize = 8;
/// Largest radius (unit diagonal) searched for other shells near a
/// vanishing one.
const VANISH_RADIUS: f64 = 0.03;
/// Farthest layer (unit diagonal) the face-direction check looks for.
const CLEAR_RADIUS: f32 = 0.05;
/// Heap rebuilds when collapses that were refused may have become legal.
const MAX_ROUNDS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Free,
    Chain,
    Fixed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Full,
    Line,
    Half,
}

/// Tunables derived from `DecimateOptions`.
pub(super) struct Params {
    /// Minimum cosine between a face normal before and after a collapse.
    pub cos_flip: f64,
    /// Minimum cosine between a face normal and its input normal.
    pub cos_orig: f64,
    /// Refuse collapses leaving a triangle that faces away from the input
    /// triangle nearest its centroid (guard mode only).
    pub face_check: bool,
    /// Weight of the boundary/seam/feature constraint planes.
    pub boundary_weight: f64,
    /// Cosine of the feature angle (dihedral above it: feature edge).
    pub feature_cos: Option<f64>,
    /// Offset of the UV set checked for flips, in the wedge attributes.
    pub uv: Option<usize>,
    /// Influences kept per vertex when merging skin weights.
    pub max_influences: usize,
    /// Let collapses remove the last triangles of small open shells.
    pub erode: bool,
    /// Attribute seams are constraint edges (`DecimateOptions::preserve_seams`).
    pub seams: bool,
    /// Track removed and moved input vertices and charge each collapse the
    /// distance from them to the new fan (one-sided Hausdorff guard).
    pub track: bool,
    /// Tracked points kept per triangle (its farthest ones).
    pub max_points: usize,
    /// Edges measured together in parallel (1: one at a time).
    pub batch: usize,
    /// Weight of the quadric cost next to the squared Hausdorff estimate.
    pub quadric_weight: f64,
}

/// Everything the engine needs, in compact indices and normalised positions.
pub(super) struct Input {
    pub pos: Vec<[f64; 3]>,
    pub tv: Vec<[u32; 3]>,
    pub tw: Vec<[u32; 3]>,
    pub wvert: Vec<u32>,
    /// Attribute floats per wedge.
    pub na: usize,
    pub wattr: Vec<f64>,
    /// Attribute dims that enter the quadric: `(dim, weight)`.
    pub qdims: Vec<(usize, f64)>,
    pub locked: Vec<bool>,
    pub skin: Option<SkinWeights>,
    /// Vertex-domain float attribute floats per vertex.
    pub nva: usize,
    pub vattr: Vec<f64>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cand {
    /// Normalised error (squared distance-like, relative to the unit diagonal).
    pub cost: f64,
    pub p: [f64; 3],
    /// Position along the edge from `gone` (0) to `keep` (1), clamped.
    pub t: f64,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Plan {
    mode: Mode,
    keep: u32,
    gone: u32,
    /// Wedge map `gone wedge -> keep wedge` from the triangles on the edge.
    pairs: [(u32, u32); 2],
    npairs: usize,
    adj: [u32; 2],
    nadj: usize,
    cands: [Cand; 4],
    ncand: usize,
    /// Wedges of either end not on the collapsed edge (only with seams off;
    /// they keep their id and are re-evaluated at the new position).
    solo: [u32; 2 * MAX_WEDGES],
    nsolo: usize,
    /// The collapse removes every triangle of both ends (a shell vanishes
    /// or shrinks); with an anchor the guard charges it.
    vanish: bool,
    /// Queue cost: the full cost of the cheapest candidate by quadric
    /// (validity is only checked when the entry is popped).
    /// Only meaningful for plans built with `estimate` (queue insertion);
    /// other guarded plans hold just the cheapest candidate's quadric cost.
    pub est: f64,
    /// The squared distance charged when the collapse removes a shell (see
    /// `vanish_cost`); it does not depend on the candidate.
    pub vh: f64,
    /// `vh` is the exact current value (else a lower bound from an earlier
    /// measurement, or unknown: measured when the plan is evaluated).
    pub vh_exact: bool,
}

/// What [`Work::flip_alternative`] did.
enum Alt {
    Collapse,
    Requeued,
    Defer,
}

/// What a run did.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RunStats {
    pub collapses: usize,
    pub max_cost: f64,
    pub rounds: usize,
    pub refused: usize,
    pub error_limited: bool,
    pub pops: usize,
    pub requeued: usize,
    pub evals: usize,
    pub flip_refused: usize,
    pub batches: usize,
}

pub(super) struct Work {
    pub pos: Vec<[f64; 3]>,
    /// True once a vertex was moved by a collapse.
    pub moved: Vec<bool>,
    vq: Vec<Quadric>,
    pub kind: Vec<Kind>,
    border: Vec<bool>,
    locked: Vec<bool>,
    pub stamp: Vec<u32>,
    adj: Vec<u32>,
    adj_start: Vec<u32>,
    adj_len: Vec<u32>,
    adj_cap: Vec<u32>,
    adj_initial: usize,
    pub tv: Vec<[u32; 3]>,
    pub tw: Vec<[u32; 3]>,
    /// Unit normal of each triangle in the input (triangles keep their slot
    /// through collapses), so drift over many collapses cannot flip a face.
    n0: Vec<[f32; 3]>,
    split_wedges: bool,
    pub live_tris: usize,
    /// Some input edge is shared by more than two triangles (the
    /// triangulation of a polygon reused an existing edge).
    pub overused_edge: bool,
    pub na: usize,
    pub wattr: Vec<f64>,
    /// Per attribute dim: `(quadric index, weight)` if it is in the quadric.
    qmap: Vec<Option<(usize, f64)>>,
    m: usize,
    wq: Vec<f64>,
    features: Option<HashSet<u64, FxBuild>>,
    mark: Vec<u32>,
    gen: u32,
    tmp: Vec<u32>,
    pub skin: Option<SkinWeights>,
    pub nva: usize,
    pub vattr: Vec<f64>,
    /// Tracked input points (positions of removed or moved input vertices),
    /// each carried by the live triangle nearest to it (Klein, Liebich &
    /// Straßer 1996): `thead[t]` starts triangle `t`'s list, `pnext` links it.
    ppos: Vec<[f64; 3]>,
    pnext: Vec<u32>,
    thead: Vec<u32>,
    /// Scratch: the fan being evaluated (`(triangle, corners)`) and points.
    pbuf: Vec<u32>,
    ptmp: Vec<(u32, f64, u32)>,
    /// The input surface (normalised positions), for the distance from the
    /// simplified surface back to it.
    rbvh: Option<crate::weights::bvh::Bvh>,
    /// The input shells that cannot vanish (closed, or at least
    /// [`ANCHOR_TRIS`] triangles): a vanishing shell is charged the distance
    /// from its points to them.
    anchor: Option<crate::weights::bvh::Bvh>,
    /// Per input vertex: distance to the nearest other surface along its
    /// normal, either way (up to `CLEAR_RADIUS`; see `Work::clearance`).
    clear: Vec<f32>,
    /// The input triangles of erodible shells (BVH, input triangle ids).
    small: Option<(crate::weights::bvh::Bvh, Vec<u32>)>,
    /// Input positions (f32, normalised), the shell of each input triangle
    /// and the live triangles left in each shell (track mode only).
    pos0: Vec<[f32; 3]>,
    tv_orig: Vec<[u32; 3]>,
    /// Input vertex -> input triangles (CSR), for surface walks.
    oadj: Vec<u32>,
    oadj_start: Vec<u32>,
    oadj_len: Vec<u32>,
    /// Input vertex -> distinct neighbours in first encounter order.
    /// Share pos0 instead of duplicating each position once per neighbour.
    onb: Vec<u32>,
    onb_start: Vec<u32>,
    /// Per live triangle: the largest squared distance of its points; per
    /// vertex: the largest squared probe distance of the collapse that made
    /// it. Queue estimates read them (track mode only).
    terr: Vec<f32>,
    verr: Vec<f32>,
    /// Running ratio of measured squared distance to quadric cost.
    ratio: f64,
    /// Per vertex: bumped whenever a triangle around it changes (guard
    /// costs measured at an older version are stale).
    gver: Vec<u32>,
    batch: Vec<Entry>,
    mheap: BinaryHeap<Measured>,
    batch_out: Vec<(u32, f64)>,
    tshell: Vec<u32>,
    shell_live: Vec<u32>,
    /// Bumped whenever a shell loses its last triangle.
    shell_epoch: u32,
    /// Vanish costs by edge: (version, shell epoch, cost). A vanish cost
    /// changes only with the edge's version (its shell's geometry and
    /// points) or when another shell disappears.
    vcache: std::sync::Mutex<std::collections::HashMap<u64, (u32, u32, f64)>>,
    /// Bumped by every collapse: plans made at the same epoch are equal.
    epoch: u64,
    /// Recent plans by directed edge and epoch (direct-mapped, see
    /// `Work::plan_cached`).
    pcache: Vec<(u64, u64, Plan)>,
    params: Params,
}

#[inline]
fn edge_key(a: u32, b: u32) -> u64 {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    ((a as u64) << 32) | b as u64
}

/// The next mark generation (clearing `mark` when the counter would wrap).
#[inline]
fn bump_gen(mark: &mut [u32], gen: &mut u32) -> u32 {
    if *gen >= u32::MAX - 4 {
        mark.fill(0);
        *gen = 0;
    }
    *gen += 1;
    *gen
}

fn par_fill<T: Send>(out: &mut [T], f: impl Fn(usize, &mut T) + Sync + Send) {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        out.par_iter_mut().enumerate().for_each(|(i, x)| f(i, x));
    }
    #[cfg(not(feature = "rayon"))]
    for (i, x) in out.iter_mut().enumerate() {
        f(i, x);
    }
}

fn par_chunks_fill<T: Send>(
    out: &mut [T],
    chunk: usize,
    f: impl Fn(usize, &mut [T]) + Sync + Send,
) {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        out.par_chunks_mut(chunk)
            .enumerate()
            .for_each(|(i, x)| f(i, x));
    }
    #[cfg(not(feature = "rayon"))]
    for (i, x) in out.chunks_mut(chunk).enumerate() {
        f(i, x);
    }
}

/// Squared distance from `p` to triangle `t` (closest-point by Voronoi
/// region of the triangle's vertices, edges and face).
#[inline]
fn point_tri_dist2(p: [f64; 3], t: &[[f64; 3]; 3]) -> f64 {
    let [a, b, c] = *t;
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return dot(ap, ap);
    }
    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return dot(bp, bp);
    }
    let vc = d1 * d4 - d3 * d2;
    // `d1 > d3`: edge ab has non-zero length (`d1 - d3` is its squared
    // length); a collapsed edge falls through to the other regions.
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 && d1 > d3 {
        let v = d1 / (d1 - d3);
        let q = sub(ap, [ab[0] * v, ab[1] * v, ab[2] * v]);
        return dot(q, q);
    }
    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return dot(cp, cp);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 && d2 > d6 {
        let w = d2 / (d2 - d6);
        let q = sub(ap, [ac[0] * w, ac[1] * w, ac[2] * w]);
        return dot(q, q);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 && (d4 - d3) + (d5 - d6) > 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        let bc = sub(c, b);
        let q = sub(bp, [bc[0] * w, bc[1] * w, bc[2] * w]);
        return dot(q, q);
    }
    let denom = 1.0 / (va + vb + vc);
    if !denom.is_finite() {
        // Degenerate (zero-area) triangle: the nearest of its edges.
        return seg_dist2(p, a, b)
            .min(seg_dist2(p, a, c))
            .min(seg_dist2(p, b, c));
    }
    let v = vb * denom;
    let w = vc * denom;
    let q = [
        a[0] + ab[0] * v + ac[0] * w,
        a[1] + ab[1] * v + ac[1] * w,
        a[2] + ab[2] * v + ac[2] * w,
    ];
    let d = sub(p, q);
    dot(d, d)
}

/// Squared distance from `p` to segment `ab` (a point if `a == b`).
#[cold]
fn seg_dist2(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let ab = sub(b, a);
    let ap = sub(p, a);
    let l2 = dot(ab, ab);
    let t = if l2 > 0.0 {
        (dot(ap, ab) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let q = sub(ap, [ab[0] * t, ab[1] * t, ab[2] * t]);
    dot(q, q)
}

/// A triangle of a fan being evaluated: `(triangle, corner positions)`.
type FanTri = (u32, [[f64; 3]; 3]);

/// Topology and point lists are shared by all placements of an edge.
/// Keep the original corner order for bit-identical distance tests.
#[derive(Default)]
struct GuardFan {
    tris: Vec<FanTri>,
    corners: Vec<usize>,
    lists: Vec<PointList>,
}

impl GuardFan {
    fn place(&mut self, p: [f64; 3]) {
        for ((_, tri), &i) in self.tris.iter_mut().zip(&self.corners) {
            tri[i] = p;
        }
    }
}

struct PointList {
    head: u32,
    own: Option<usize>,
    keep: bool,
    radius: f64,
}

thread_local! {
    /// Per-worker fan and tracked point lists reused across candidate placements.
    static GUARD: std::cell::RefCell<GuardFan> = std::cell::RefCell::default();
    /// Separate scratch for redistributing points after a collapse.
    static FAN: std::cell::RefCell<Vec<FanTri>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Neighbour record used by the classifier: `(vertex, triangle count, t1, t2)`.
type Ring = ([(u32, u32, u32, u32); MAX_RING], usize);

impl Work {
    pub fn new(inp: Input, params: Params) -> Work {
        let nv = inp.pos.len();
        let nt = inp.tv.len();
        let nw = inp.wvert.len();
        // Vertex -> triangle lists (CSR, then per-vertex spans that can grow).
        let mut adj_len = vec![0u32; nv];
        for t in &inp.tv {
            for &v in t {
                adj_len[v as usize] += 1;
            }
        }
        let mut adj_start = vec![0u32; nv];
        let mut acc = 0u32;
        for v in 0..nv {
            adj_start[v] = acc;
            acc += adj_len[v];
        }
        let mut adj = vec![0u32; acc as usize];
        let mut fill = adj_start.clone();
        for (t, tri) in inp.tv.iter().enumerate() {
            for &v in tri {
                adj[fill[v as usize] as usize] = t as u32;
                fill[v as usize] += 1;
            }
        }
        drop(fill);

        let mut qmap = vec![None; inp.na];
        for (j, &(d, w)) in inp.qdims.iter().enumerate() {
            qmap[d] = Some((j, w));
        }
        let m = inp.qdims.len();
        let ws = 4 * m + 1;

        // Per-triangle quadrics (plane + attribute terms) and wedge parts.
        let mut tq = vec![Quadric::default(); nt];
        let mut ta = vec![0f64; nt * ws];
        {
            let (pos, tv, tw, wattr, qdims, na) =
                (&inp.pos, &inp.tv, &inp.tw, &inp.wattr, &inp.qdims, inp.na);
            let tri_quadric = |t: usize, q: &mut Quadric, a: &mut [f64]| {
                let [i0, i1, i2] = tv[t].map(|v| v as usize);
                let (p0, p1, p2) = (pos[i0], pos[i1], pos[i2]);
                let n = cross(sub(p1, p0), sub(p2, p0));
                let len = dot(n, n).sqrt();
                if len <= 1e-300 {
                    return;
                }
                let area = 0.5 * len;
                let n = [n[0] / len, n[1] / len, n[2] / len];
                q.add_plane(n, -dot(n, p0), area);
                q.w = area;
                if m == 0 {
                    a[0] = area;
                    return;
                }
                let Some(g) = Gradient::new(p0, p1, p2, n) else {
                    return;
                };
                let w = tw[t].map(|w| w as usize * na);
                for (j, &(d, wt)) in qdims.iter().enumerate() {
                    let s = |k: usize| wattr[w[k] + d] * wt;
                    let (gr, dd) = g.field(s(0), s(1), s(2));
                    q.add_outer(gr, dd, area);
                    a[3 * j] = area * gr[0];
                    a[3 * j + 1] = area * gr[1];
                    a[3 * j + 2] = area * gr[2];
                    a[3 * m + j] = area * dd;
                }
                a[4 * m] = area;
            };
            #[cfg(feature = "rayon")]
            {
                use rayon::prelude::*;
                tq.par_iter_mut()
                    .zip(ta.par_chunks_mut(ws))
                    .enumerate()
                    .for_each(|(t, (q, a))| tri_quadric(t, q, a));
            }
            #[cfg(not(feature = "rayon"))]
            for (t, (q, a)) in tq.iter_mut().zip(ta.chunks_mut(ws)).enumerate() {
                tri_quadric(t, q, a);
            }
        }
        let mut vq = vec![Quadric::default(); nv];
        par_fill(&mut vq, |v, q| {
            let s = adj_start[v] as usize;
            for &t in &adj[s..s + adj_len[v] as usize] {
                q.add(&tq[t as usize]);
            }
        });
        drop(tq);
        let mut wq = vec![0f64; nw * ws];
        for t in 0..nt {
            for &w in &inp.tw[t] {
                let dst = &mut wq[w as usize * ws..(w as usize + 1) * ws];
                for (d, s) in dst.iter_mut().zip(&ta[t * ws..(t + 1) * ws]) {
                    *d += s;
                }
            }
        }
        drop(ta);

        let mut work = Work {
            pos: inp.pos,
            moved: vec![false; nv],
            vq,
            kind: vec![Kind::Free; nv],
            border: vec![false; nv],
            stamp: vec![0; nv],
            adj,
            adj_start,
            adj_len: adj_len.clone(),
            adj_cap: adj_len,
            adj_initial: 0,
            tv: inp.tv,
            tw: inp.tw,
            n0: Vec::new(),
            // Every compact vertex has a wedge. With exactly one each,
            // collapsing simply maps the gone wedge to the kept one.
            split_wedges: nw != nv,
            live_tris: nt,
            overused_edge: false,
            na: inp.na,
            wattr: inp.wattr,
            qmap,
            m,
            wq,
            features: params.feature_cos.map(|_| HashSet::default()),
            locked: Vec::new(),
            mark: vec![0; nv],
            gen: 0,
            tmp: Vec::new(),
            skin: inp.skin,
            nva: inp.nva,
            vattr: inp.vattr,
            ppos: Vec::new(),
            pnext: Vec::new(),
            thead: if params.track {
                vec![NONE; nt]
            } else {
                Vec::new()
            },
            pbuf: Vec::new(),
            ptmp: Vec::new(),
            rbvh: None,
            anchor: None,
            small: None,
            clear: Vec::new(),
            pos0: Vec::new(),
            tv_orig: Vec::new(),
            oadj: Vec::new(),
            oadj_start: Vec::new(),
            oadj_len: Vec::new(),
            onb: Vec::new(),
            onb_start: Vec::new(),
            terr: Vec::new(),
            verr: Vec::new(),
            ratio: 1.0,
            gver: vec![0; nv],
            batch: Vec::new(),
            mheap: BinaryHeap::new(),
            batch_out: Vec::new(),
            tshell: Vec::new(),
            shell_live: Vec::new(),
            shell_epoch: 0,
            vcache: Default::default(),
            epoch: 0,
            pcache: Vec::new(),
            params,
        };
        if work.params.track {
            work.pos0 = work
                .pos
                .iter()
                .map(|p| [p[0] as f32, p[1] as f32, p[2] as f32])
                .collect();
            work.tv_orig = work.tv.clone();
            work.rbvh = Some(crate::weights::bvh::Bvh::new(&work.pos0, &work.tv));
            work.oadj = work.adj.clone();
            work.oadj_start = work.adj_start.clone();
            work.oadj_len = work.adj_len.clone();
            (work.onb, work.onb_start) = work.neighbour_csr();
            work.terr = vec![0.0; nt];
            work.verr = vec![0.0; nv];
        }
        work.adj_initial = work.adj.len();
        work.locked = inp.locked.clone();
        let mut n0 = vec![[0f32; 3]; nt];
        {
            let w = &work;
            par_fill(&mut n0, |t, out| {
                let n = w.tri_normal(t as u32);
                let l = dot(n, n).sqrt();
                if l > 0.0 {
                    *out = [(n[0] / l) as f32, (n[1] / l) as f32, (n[2] / l) as f32];
                }
            });
        }
        work.n0 = n0;
        if work.params.track && work.params.face_check {
            work.clear = work.clearance();
        }
        for v in 0..nv {
            if work.adj_len[v] == 0 {
                work.stamp[v] = NONE;
            }
        }

        // Classification (parallel), then constraint planes (sequential, few).
        let mut cls = vec![(Kind::Free, false, false); nv];
        {
            let w = &work;
            par_fill(&mut cls, |v, out| {
                if w.stamp[v] == NONE {
                    *out = (Kind::Fixed, false, false);
                    return;
                }
                *out = w.classify(v as u32, inp.locked[v]);
            });
        }
        for v in 0..nv {
            work.kind[v] = cls[v].0;
            work.border[v] = cls[v].1;
            work.overused_edge |= cls[v].2;
        }
        drop(cls);
        for v in 0..nv as u32 {
            if work.kind[v as usize] != Kind::Free && work.stamp[v as usize] != NONE {
                work.add_constraint_planes(v);
            }
        }
        if work.params.track && work.params.erode {
            work.anchor = work.anchor_bvh();
        }
        work
    }

    /// Distinct neighbours of every input vertex, in the order a scan of
    /// its input triangles (`oadj`, corners in order) first meets them.
    fn neighbour_csr(&self) -> (Vec<u32>, Vec<u32>) {
        let nv = self.oadj_start.len();
        const CHUNK: usize = 4096;
        type Part = (Vec<u32>, Vec<u32>);
        let mut parts: Vec<Part> = vec![Default::default(); nv.div_ceil(CHUNK)];
        par_fill(&mut parts, |ci, (data, lens)| {
            for v in ci * CHUNK..((ci + 1) * CHUNK).min(nv) {
                let (s, n) = (self.oadj_start[v] as usize, self.oadj_len[v] as usize);
                let from = data.len();
                for &t in &self.oadj[s..s + n] {
                    for x in self.tv_orig[t as usize] {
                        if x != v as u32 && !data[from..].contains(&x) {
                            data.push(x);
                        }
                    }
                }
                lens.push((data.len() - from) as u32);
            }
        });
        let mut start = Vec::with_capacity(nv + 1);
        let mut acc = 0u32;
        start.push(0);
        for (_, lens) in &parts {
            for &l in lens {
                acc += l;
                start.push(acc);
            }
        }
        let mut nb = Vec::with_capacity(acc as usize);
        for (data, _) in parts {
            nb.extend_from_slice(&data);
        }
        (nb, start)
    }

    /// Steepest descent over input vertices from `start` towards `q`: the
    /// vertex reached and its squared distance, stopping early (third
    /// value `true`) once that is at most `floor`.
    #[inline]
    fn descend(&self, start: u32, q: [f64; 3], floor: f64) -> (f64, u32, bool) {
        let d2 = |p: [f32; 3]| {
            let d = [p[0] as f64 - q[0], p[1] as f64 - q[1], p[2] as f64 - q[2]];
            dot(d, d)
        };
        let mut u = start;
        let mut du = d2(self.pos0[u as usize]);
        if du <= floor {
            return (du, u, true);
        }
        for _ in 0..WALK_STEPS {
            let mut best = (du, u);
            let (s, e) = (
                self.onb_start[u as usize] as usize,
                self.onb_start[u as usize + 1] as usize,
            );
            let neighbours = &self.onb[s..e];
            let mut visit = |x: u32| {
                let d = d2(self.pos0[x as usize]);
                if d < best.0 {
                    best = (d, x);
                }
            };
            // Give the compiler a fixed trip count for regular triangular
            // meshes. Both paths keep the first neighbour on distance ties.
            if let &[a, b, c, d, e, f] = neighbours {
                [a, b, c, d, e, f].into_iter().for_each(visit);
            } else {
                for &x in neighbours {
                    visit(x);
                }
            }
            if best.1 == u {
                break;
            }
            (du, u) = best;
            if du <= floor {
                return (du, u, true);
            }
        }
        (du, u, false)
    }

    /// BVH over the triangles of shells that cannot erode away (closed, or
    /// large); `None` if every shell is small and open, or none is.
    fn anchor_bvh(&mut self) -> Option<crate::weights::bvh::Bvh> {
        let nv = self.pos.len();
        let mut parent: Vec<u32> = (0..nv as u32).collect();
        fn find(p: &mut [u32], mut x: u32) -> u32 {
            while p[x as usize] != x {
                p[x as usize] = p[p[x as usize] as usize];
                x = p[x as usize];
            }
            x
        }
        for t in &self.tv {
            let a = find(&mut parent, t[0]);
            for &v in &t[1..] {
                let b = find(&mut parent, v);
                if a != b {
                    parent[b as usize] = a;
                }
            }
        }
        let mut tris = vec![0u32; nv];
        let mut open = vec![false; nv];
        for t in &self.tv {
            tris[find(&mut parent, t[0]) as usize] += 1;
        }
        for v in 0..nv {
            if self.border[v] && self.stamp[v] != NONE {
                let r = find(&mut parent, v as u32);
                open[r as usize] = true;
            }
        }
        let mut sid = vec![NONE; nv];
        let mut nshell = 0u32;
        let tshell: Vec<u32> = self
            .tv
            .iter()
            .map(|t| {
                let r = find(&mut parent, t[0]) as usize;
                if sid[r] == NONE {
                    sid[r] = nshell;
                    nshell += 1;
                }
                sid[r]
            })
            .collect();
        let mut live = vec![0u32; nshell as usize];
        for &s in &tshell {
            live[s as usize] += 1;
        }
        self.tshell = tshell;
        self.shell_live = live;
        let mut keep = Vec::new();
        let (mut small, mut small_ids) = (Vec::new(), Vec::new());
        for (i, t) in self.tv.iter().enumerate() {
            let r = find(&mut parent, t[0]) as usize;
            if !open[r] || tris[r] as usize >= ANCHOR_TRIS {
                keep.push(*t);
            } else {
                small.push(*t);
                small_ids.push(i as u32);
            }
        }
        if keep.is_empty() || small.is_empty() {
            return None;
        }
        // The erodible shells on their own: a vanishing shell looks for
        // other shells near it among these (the anchors are one query).
        self.small = Some((crate::weights::bvh::Bvh::new(&self.pos0, &small), small_ids));
        Some(crate::weights::bvh::Bvh::new(&self.pos0, &keep))
    }

    // ----- adjacency helpers -------------------------------------------------

    #[inline]
    fn tris_of(&self, v: u32) -> &[u32] {
        let s = self.adj_start[v as usize] as usize;
        &self.adj[s..s + self.adj_len[v as usize] as usize]
    }

    #[inline]
    fn alive_tri(&self, t: u32) -> bool {
        self.tv[t as usize][0] != NONE
    }

    #[inline]
    fn wedge_at(&self, t: u32, v: u32) -> u32 {
        let tv = &self.tv[t as usize];
        let k = if tv[0] == v {
            0
        } else if tv[1] == v {
            1
        } else {
            2
        };
        self.tw[t as usize][k]
    }

    fn ring(&self, v: u32) -> Option<Ring> {
        let mut r: Ring = ([(0, 0, 0, 0); MAX_RING], 0);
        for &t in self.tris_of(v) {
            if !self.alive_tri(t) {
                continue;
            }
            for &x in &self.tv[t as usize] {
                if x == v {
                    continue;
                }
                match r.0[..r.1].iter_mut().find(|e| e.0 == x) {
                    Some(e) => {
                        if e.1 == 1 {
                            e.3 = t;
                        }
                        e.1 += 1;
                    }
                    None => {
                        if r.1 == MAX_RING {
                            return None;
                        }
                        r.0[r.1] = (x, 1, t, NONE);
                        r.1 += 1;
                    }
                }
            }
        }
        Some(r)
    }

    fn tri_normal(&self, t: u32) -> [f64; 3] {
        let [a, b, c] = self.tv[t as usize].map(|v| self.pos[v as usize]);
        cross(sub(b, a), sub(c, a))
    }

    /// A seam edge: the attribute is cut along the whole edge, i.e. *both*
    /// end points have different wedges in the two triangles. If only one end
    /// differs, the discontinuity is a point (e.g. the pole of a UV sphere,
    /// where every triangle has its own UV); that vertex then has many wedges
    /// and is Fixed, and the wedge map refuses collapses into it.
    fn is_seam(&self, t1: u32, t2: u32, a: u32, b: u32) -> bool {
        self.split_wedges
            && self.params.seams
            && self.wedge_at(t1, a) != self.wedge_at(t2, a)
            && self.wedge_at(t1, b) != self.wedge_at(t2, b)
    }

    fn is_feature_dihedral(&self, t1: u32, t2: u32) -> bool {
        let Some(c) = self.params.feature_cos else {
            return false;
        };
        let (n1, n2) = (self.tri_normal(t1), self.tri_normal(t2));
        let l = (dot(n1, n1) * dot(n2, n2)).sqrt();
        l > 0.0 && dot(n1, n2) < c * l
    }

    /// Kind of a live vertex `v`, whether it is on a border, and whether an
    /// edge at it has more than two triangles.
    fn classify(&self, v: u32, locked: bool) -> (Kind, bool, bool) {
        let Some((ring, n)) = self.ring(v) else {
            // More than MAX_RING (96) neighbours: no edge counts here. An
            // overused edge is still flagged from its other end, so it is
            // missed only when both its ends have over 96 neighbours.
            return (Kind::Fixed, true, false);
        };
        let mut deg = 0usize;
        let mut border = false;
        let mut overused = false;
        for &(x, cnt, t1, t2) in &ring[..n] {
            match cnt {
                1 => {
                    border = true;
                    deg += 1;
                }
                2 => {
                    if self.is_seam(t1, t2, v, x) || self.is_feature_dihedral(t1, t2) {
                        deg += 1;
                    }
                }
                _ => {
                    deg += 3;
                    overused = true;
                }
            }
        }
        let mut wedges = [0u32; MAX_WEDGES];
        let nw = self.wedges_of(v, &mut wedges);
        let kind = if locked || nw.is_none() {
            Kind::Fixed
        } else if deg == 0 && (nw == Some(1) || !self.params.seams) {
            Kind::Free
        } else if deg == 2 && nw.is_some_and(|n| n <= 2 || !self.params.seams) {
            Kind::Chain
        } else {
            Kind::Fixed
        };
        (kind, border, overused)
    }

    /// Adds G&H boundary planes (perpendicular to the face, through the edge)
    /// for every constraint edge `(v, x)` with `x > v`, and records feature edges.
    fn add_constraint_planes(&mut self, v: u32) {
        let Some((ring, n)) = self.ring(v) else {
            return;
        };
        for &(x, cnt, t1, t2) in &ring[..n] {
            if x < v {
                continue;
            }
            let feature =
                cnt == 2 && !self.is_seam(t1, t2, v, x) && self.is_feature_dihedral(t1, t2);
            let constraint = cnt != 2 || feature || self.is_seam(t1, t2, v, x);
            if !constraint {
                continue;
            }
            if feature {
                if let Some(f) = &mut self.features {
                    f.insert(edge_key(v, x));
                }
            }
            let (pv, px) = (self.pos[v as usize], self.pos[x as usize]);
            let e = sub(px, pv);
            let len2 = dot(e, e);
            for t in [t1, t2] {
                if t == NONE {
                    continue;
                }
                let fnrm = self.tri_normal(t);
                let m = cross(e, fnrm);
                let ml = dot(m, m).sqrt();
                if ml <= 1e-300 {
                    continue;
                }
                let m = [m[0] / ml, m[1] / ml, m[2] / ml];
                let w = self.params.boundary_weight * len2;
                let d = -dot(m, pv);
                self.vq[v as usize].add_plane(m, d, w);
                self.vq[x as usize].add_plane(m, d, w);
            }
        }
    }

    /// Distinct wedges of `v`; `None` if more than [`MAX_WEDGES`].
    fn wedges_of(&self, v: u32, out: &mut [u32; MAX_WEDGES]) -> Option<usize> {
        let mut n = 0;
        for &t in self.tris_of(v) {
            if !self.alive_tri(t) {
                continue;
            }
            let w = self.wedge_at(t, v);
            if !out[..n].contains(&w) {
                if n == MAX_WEDGES {
                    return None;
                }
                out[n] = w;
                n += 1;
            }
        }
        Some(n)
    }

    #[inline]
    fn wq_of(&self, w: u32) -> &[f64] {
        let ws = 4 * self.m + 1;
        &self.wq[w as usize * ws..(w as usize + 1) * ws]
    }

    // ----- planning ----------------------------------------------------------

    /// The collapse plan for edge `(a, b)`: direction, mode, wedge map and
    /// candidate positions sorted by cost. `None` if the edge may not collapse.
    /// Only queue insertion needs the local error estimate.
    fn plan(&self, a: u32, b: u32, estimate: bool) -> Option<Plan> {
        if self.stamp[a as usize] == NONE || self.stamp[b as usize] == NONE || a == b {
            return None;
        }
        // One pass over each end's triangles: live counts, the triangles on
        // the edge, and each end's wedges.
        let mut adj = [NONE; 2];
        let mut nadj = 0;
        let mut wa = [0u32; MAX_WEDGES];
        let mut na = 0;
        let mut la = 0;
        // The largest point error of the live triangles of both ends (for
        // the queue estimate; see `Work::estimate`).
        let track = estimate && self.params.track;
        let mut terr = 0f32;
        for &t in self.tris_of(a) {
            if !self.alive_tri(t) {
                continue;
            }
            la += 1;
            if track {
                terr = terr.max(self.terr[t as usize]);
            }
            let tv = self.tv[t as usize];
            if tv.contains(&b) {
                if nadj == 2 {
                    return None;
                }
                adj[nadj] = t;
                nadj += 1;
            }
            // With no splits the pair on the edge covers both ends;
            // neither end can have solo wedges.
            if !self.split_wedges {
                continue;
            }
            let k = if tv[0] == a {
                0
            } else if tv[1] == a {
                1
            } else {
                2
            };
            let w = self.tw[t as usize][k];
            if !wa[..na].contains(&w) {
                if na == MAX_WEDGES {
                    return None;
                }
                wa[na] = w;
                na += 1;
            }
        }
        if nadj == 0 {
            return None;
        }
        let mut wb = [0u32; MAX_WEDGES];
        let mut nb = 0;
        let mut lb = 0;
        // Without splits or a queue estimate, only the vanish test needs
        // b's ring. Any surviving triangle at a already rules that out.
        if self.split_wedges || track || la <= nadj {
            for &t in self.tris_of(b) {
                if !self.alive_tri(t) {
                    continue;
                }
                lb += 1;
                if track {
                    terr = terr.max(self.terr[t as usize]);
                }
                if !self.split_wedges {
                    continue;
                }
                let w = self.wedge_at(t, b);
                if !wb[..nb].contains(&w) {
                    if nb == MAX_WEDGES {
                        return None;
                    }
                    wb[nb] = w;
                    nb += 1;
                }
            }
        }
        let constraint = nadj == 1
            || self.is_seam(adj[0], adj[1], a, b)
            || self
                .features
                .as_ref()
                .is_some_and(|f| f.contains(&edge_key(a, b)));
        let (ka, kb) = (self.kind[a as usize], self.kind[b as usize]);
        use Kind::*;
        let (mode, keep, gone) = if constraint {
            match (ka, kb) {
                (Chain, Chain) => {
                    let (k, g) = if self.adj_len[b as usize] >= self.adj_len[a as usize] {
                        (b, a)
                    } else {
                        (a, b)
                    };
                    (Mode::Line, k, g)
                }
                (Chain, Fixed) => (Mode::Half, b, a),
                (Fixed, Chain) => (Mode::Half, a, b),
                _ => return None,
            }
        } else {
            match (ka, kb) {
                (Free, Free) => {
                    let (k, g) = if self.adj_len[b as usize] >= self.adj_len[a as usize] {
                        (b, a)
                    } else {
                        (a, b)
                    };
                    (Mode::Full, k, g)
                }
                (Free, _) => (Mode::Half, b, a),
                (_, Free) => (Mode::Half, a, b),
                _ => return None,
            }
        };

        // Wedge map from the triangles on the edge.
        let mut pairs = [(NONE, NONE); 2];
        let mut npairs = 0;
        // A second face must give the same pair when neither end splits.
        let pair_faces = if self.split_wedges { nadj } else { 1 };
        for &t in &adj[..pair_faces] {
            let p = (self.wedge_at(t, gone), self.wedge_at(t, keep));
            if let Some(q) = pairs[..npairs].iter().find(|q| q.0 == p.0) {
                if q.1 != p.1 {
                    return None;
                }
                continue;
            }
            if pairs[..npairs].iter().any(|q| q.1 == p.1) {
                return None;
            }
            pairs[npairs] = p;
            npairs += 1;
        }
        let ((wg, ng), (wk, nk)) = if gone == a {
            ((wa, na), (wb, nb))
        } else {
            ((wb, nb), (wa, na))
        };
        let mut solo = [NONE; 2 * MAX_WEDGES];
        let mut nsolo = 0;
        for &w in &wg[..ng] {
            if !pairs[..npairs].iter().any(|p| p.0 == w) {
                if self.params.seams {
                    return None;
                }
                solo[nsolo] = w;
                nsolo += 1;
            }
        }
        if nk + nsolo > MAX_WEDGES {
            return None;
        }
        for &w in &wk[..nk] {
            if !pairs[..npairs].iter().any(|p| p.1 == w) {
                if self.params.seams && mode != Mode::Half {
                    return None;
                }
                if mode != Mode::Half {
                    solo[nsolo] = w;
                    nsolo += 1;
                }
            }
        }

        // Merged, attribute-reduced quadric.
        let mut q = self.vq[a as usize];
        q.add(&self.vq[b as usize]);
        let wsum = q.w.max(1e-300);
        if self.m > 0 {
            for &(g, k) in &pairs[..npairs] {
                q.reduce_by_sum(self.wq_of(g), self.wq_of(k), self.m);
            }
            for &w in &wk[..nk] {
                if !pairs[..npairs].iter().any(|p| p.1 == w) {
                    q.reduce_by(self.wq_of(w), self.m);
                }
            }
            for &w in &wg[..ng] {
                if !pairs[..npairs].iter().any(|p| p.0 == w) {
                    q.reduce_by(self.wq_of(w), self.m);
                }
            }
        }

        let (pg, pk) = (self.pos[gone as usize], self.pos[keep as usize]);
        let e = sub(pk, pg);
        let len2 = dot(e, e);
        let param = |p: [f64; 3]| {
            if len2 > 0.0 {
                (dot(sub(p, pg), e) / len2).clamp(0.0, 1.0)
            } else {
                1.0
            }
        };
        // Erosion: border vertices opposite the edge whose only triangles are
        // on the edge vanish with them (a small shell shrinks or disappears);
        // charge the squared distance from what vanishes to the new point.
        let mut erode = [[0f64; 3]; 4];
        let mut nerode = 0;
        for &t in &adj[..nadj] {
            let o = self.tv[t as usize]
                .into_iter()
                .find(|&x| x != a && x != b)
                .unwrap_or(NONE);
            if o == NONE || !self.border[o as usize] {
                // Interior vertices keep at least three triangles (checked
                // when the collapse is validated); only border ones erode.
                continue;
            }
            let removed = adj[..nadj]
                .iter()
                .filter(|&&x| self.tv[x as usize].contains(&o))
                .count();
            if self.live_count(o) == removed {
                if !self.can_erode(o) {
                    return None;
                }
                erode[nerode] = self.pos[o as usize];
                nerode += 1;
            }
        }
        let vanish = la <= nadj && la + lb <= 2 * nadj;
        if vanish {
            if !self.can_erode(keep) || !self.can_erode(gone) {
                return None;
            }
            if self.anchor.is_none() {
                erode[nerode] = pg;
                erode[nerode + 1] = pk;
                nerode += 2;
            }
        }
        let mut cands = [Cand::default(); 4];
        let mut ncand = 0;
        let mut push = |p: [f64; 3], t: f64, cands: &mut [Cand; 4]| {
            let lost = erode[..nerode]
                .iter()
                .map(|x| dot(sub(*x, p), sub(*x, p)))
                .fold(0.0, f64::max);
            let cost = q.eval(p) / wsum + lost;
            cands[ncand] = Cand { cost, p, t };
            ncand += 1;
        };
        match mode {
            Mode::Half => push(pk, 1.0, &mut cands),
            Mode::Line => {
                let t = q.line_optimum(pg, pk);
                if t > 1e-6 && t < 1.0 - 1e-6 {
                    push(lerp(pg, pk, t), t, &mut cands);
                }
                push(pg, 0.0, &mut cands);
                push(pk, 1.0, &mut cands);
            }
            Mode::Full => {
                if let Some(p) = q.optimum() {
                    let mid = lerp(pg, pk, 0.5);
                    let d = sub(p, mid);
                    if dot(d, d) <= 4.0 * len2 {
                        push(p, param(p), &mut cands);
                    }
                }
                let t = q.line_optimum(pg, pk);
                if t > 1e-6 && t < 1.0 - 1e-6 {
                    push(lerp(pg, pk, t), t, &mut cands);
                }
                push(pg, 0.0, &mut cands);
                push(pk, 1.0, &mut cands);
            }
        }
        cands[..ncand].sort_by(|x, y| x.cost.total_cmp(&y.cost));
        let mut plan = Plan {
            mode,
            keep,
            gone,
            pairs,
            npairs,
            adj,
            nadj,
            cands,
            ncand,
            solo,
            nsolo,
            vanish,
            est: cands[0].cost,
            vh: 0.0,
            vh_exact: false,
        };
        if track || (self.params.track && vanish) {
            plan.est = if vanish {
                // Queue key only: the exact value is measured when the
                // plan is evaluated (a stale one is a lower bound).
                let (h, exact) = self.vanish_lookup(&plan);
                plan.vh = h;
                plan.vh_exact = exact;
                self.combine(plan.cands[0].cost, h)
            } else {
                self.estimate(&plan, terr)
            };
        }
        Some(plan)
    }

    /// New attribute value of dim `d` for a wedge not on the collapsed edge,
    /// moved to candidate `c`: its own quadric-optimal value (Hoppe 1999),
    /// i.e. its chart's linear field extrapolated to the new position.
    fn solo_attr(&self, w: u32, d: usize, c: &Cand) -> f64 {
        let cur = self.wattr[w as usize * self.na + d];
        if let Some((j, wt)) = self.qmap[d] {
            let m = self.m;
            let a = self.wq_of(w);
            if a[4 * m] > 1e-300 && wt > 0.0 {
                let s = (dot([a[3 * j], a[3 * j + 1], a[3 * j + 2]], c.p) + a[3 * m + j])
                    / a[4 * m]
                    / wt;
                if s.is_finite() {
                    return s;
                }
            }
        }
        cur
    }

    /// New attribute value of dim `d` for wedge pair `(g, k)` at candidate `c`.
    fn new_attr(&self, mode: Mode, g: u32, k: u32, d: usize, c: &Cand) -> f64 {
        let (na, gi, ki) = (self.na, g as usize, k as usize);
        let (sg, sk) = (self.wattr[gi * na + d], self.wattr[ki * na + d]);
        if mode == Mode::Half {
            return sk;
        }
        if let Some((j, wt)) = self.qmap[d] {
            let m = self.m;
            let (a, b) = (self.wq_of(g), self.wq_of(k));
            let w = a[4 * m] + b[4 * m];
            if w > 1e-300 && wt > 0.0 {
                let gr = [
                    a[3 * j] + b[3 * j],
                    a[3 * j + 1] + b[3 * j + 1],
                    a[3 * j + 2] + b[3 * j + 2],
                ];
                let dd = a[3 * m + j] + b[3 * m + j];
                let s = (dot(gr, c.p) + dd) / w / wt;
                if s.is_finite() {
                    return s;
                }
            }
        }
        sg + (sk - sg) * c.t
    }

    // ----- validity ----------------------------------------------------------

    fn next_gen(&mut self) -> u32 {
        bump_gen(&mut self.mark, &mut self.gen)
    }

    /// May `v` lose all its triangles (shell erosion)?
    fn can_erode(&self, v: u32) -> bool {
        self.params.erode && self.border[v as usize] && !self.locked[v as usize]
    }

    fn live_count(&self, v: u32) -> usize {
        self.tris_of(v)
            .iter()
            .filter(|&&t| self.alive_tri(t))
            .count()
    }

    fn valid(&mut self, pl: &Plan, c: &Cand) -> bool {
        let mut mark = std::mem::take(&mut self.mark);
        let mut gen = self.gen;
        let ok = self.valid_with(pl, c, &mut mark, &mut gen);
        self.mark = mark;
        self.gen = gen;
        ok
    }

    /// [`Work::valid`] with the vertex marks passed in (so it can run
    /// while `self` is borrowed).
    fn valid_with(&self, pl: &Plan, c: &Cand, mark: &mut [u32], gen: &mut u32) -> bool {
        let (g, k) = (pl.gone, pl.keep);
        // Link condition: the rings of g and k share exactly the vertices
        // opposite the edge.
        let mark_n = bump_gen(mark, gen);
        let seen = bump_gen(mark, gen);
        for &t in self.tris_of(g) {
            if self.alive_tri(t) {
                for x in self.tv[t as usize] {
                    if x != g {
                        mark[x as usize] = mark_n;
                    }
                }
            }
        }
        let mut common = 0;
        for &t in self.tris_of(k) {
            if self.alive_tri(t) {
                for x in self.tv[t as usize] {
                    if x != k && x != g && mark[x as usize] == mark_n {
                        mark[x as usize] = seen;
                        common += 1;
                    }
                }
            }
        }
        let mut opp = [NONE; 2];
        let mut nopp = 0;
        for &t in &pl.adj[..pl.nadj] {
            let o = self.tv[t as usize]
                .into_iter()
                .find(|&x| x != g && x != k)
                .unwrap_or(NONE);
            if o != NONE && !opp[..nopp].contains(&o) {
                opp[nopp] = o;
                nopp += 1;
            }
        }
        if common != nopp {
            return false;
        }
        // No degenerate fans left behind.
        for &o in &opp[..nopp] {
            let removed = pl.adj[..pl.nadj]
                .iter()
                .filter(|&&t| self.tv[t as usize].contains(&o))
                .count();
            let after = self.live_count(o) - removed;
            if after == 0 && self.can_erode(o) {
                continue;
            }
            if after < if self.border[o as usize] { 1 } else { 3 } {
                return false;
            }
        }
        // plan already rejected vanishing fans unless both ends can erode.
        // Normal flips and degenerate triangles.
        let moves_keep = c.p != self.pos[k as usize];
        for (v, other) in [(g, k), (k, g)] {
            if v == k && !moves_keep {
                continue;
            }
            for &t in self.tris_of(v) {
                if !self.alive_tri(t) {
                    continue;
                }
                let tv = self.tv[t as usize];
                if tv.contains(&other) {
                    continue;
                }
                let old = tv.map(|x| self.pos[x as usize]);
                let new = tv.map(|x| if x == v { c.p } else { self.pos[x as usize] });
                let n0 = cross(sub(old[1], old[0]), sub(old[2], old[0]));
                let n1 = cross(sub(new[1], new[0]), sub(new[2], new[0]));
                let (l0, l1) = (dot(n0, n0).sqrt(), dot(n1, n1).sqrt());
                if l1 <= 1e-12 * l0.max(1e-300) || l1 == 0.0 {
                    return false;
                }
                if l0 > 0.0 && dot(n0, n1) <= self.params.cos_flip * l0 * l1 {
                    return false;
                }
                let o = self.n0[t as usize].map(f64::from);
                if dot(o, n1) <= self.params.cos_orig * l1 {
                    return false;
                }
            }
        }
        // UV flips (first UV set).
        if let Some(off) = self.params.uv {
            let mut nuv = [[0f64; 2]; 2];
            for (i, &(wg, wk)) in pl.pairs[..pl.npairs].iter().enumerate() {
                nuv[i] = [
                    self.new_attr(pl.mode, wg, wk, off, c),
                    self.new_attr(pl.mode, wg, wk, off + 1, c),
                ];
            }
            let na = self.na;
            let mut suv = [[0f64; 2]; 2 * MAX_WEDGES];
            for (i, &w) in pl.solo[..pl.nsolo].iter().enumerate() {
                suv[i] = [self.solo_attr(w, off, c), self.solo_attr(w, off + 1, c)];
            }
            let uv_of = |w: u32, me: &Work| -> [f64; 2] {
                for (i, &(wg, wk)) in pl.pairs[..pl.npairs].iter().enumerate() {
                    if w == wg || w == wk {
                        return nuv[i];
                    }
                }
                if let Some(i) = pl.solo[..pl.nsolo].iter().position(|&x| x == w) {
                    return suv[i];
                }
                let b = w as usize * na + off;
                [me.wattr[b], me.wattr[b + 1]]
            };
            for v in [g, k] {
                for &t in self.tris_of(v) {
                    if !self.alive_tri(t) {
                        continue;
                    }
                    let tv = self.tv[t as usize];
                    if tv.contains(&g) && tv.contains(&k) {
                        continue;
                    }
                    let tw = self.tw[t as usize];
                    let old = tw.map(|w| {
                        let b = w as usize * na + off;
                        [self.wattr[b], self.wattr[b + 1]]
                    });
                    let new = tw.map(|w| uv_of(w, self));
                    let area = |u: [[f64; 2]; 3]| {
                        (u[1][0] - u[0][0]) * (u[2][1] - u[0][1])
                            - (u[1][1] - u[0][1]) * (u[2][0] - u[0][0])
                    };
                    let (a0, a1) = (area(old), area(new));
                    if a0.abs() > 1e-14 && a0 * a1 <= 0.0 {
                        return false;
                    }
                }
            }
        }
        true
    }

    // ----- Hausdorff guard ---------------------------------------------------

    /// Queue estimate of a plan's full cost, without measuring anything:
    /// the error already present around the edge (the points of its
    /// triangles, the end points' own collapses) or the error this collapse
    /// is predicted to add (its quadric cost times the running ratio of
    /// measured to quadric error), whichever is larger. The exact cost is
    /// measured when the entry is popped; an underestimate is requeued.
    /// `terr`: the largest `Work::terr` of the live triangles of both ends.
    fn estimate(&self, pl: &Plan, terr: f32) -> f64 {
        let (a, b) = (pl.gone, pl.keep);
        let h = self.verr[a as usize].max(self.verr[b as usize]).max(terr) as f64;
        let q = pl.cands[0].cost;
        self.combine(q, h.max(self.ratio * q))
    }

    /// Combines the quadric cost with the squared tracked-point distance.
    #[inline]
    fn combine(&self, q: f64, h2: f64) -> f64 {
        h2 + self.params.quadric_weight * q
    }

    fn build_fan(&self, pl: &Plan, fan: &mut GuardFan) {
        let (g, k) = (pl.gone, pl.keep);
        fan.tris.clear();
        fan.corners.clear();
        fan.lists.clear();
        for v in [g, k] {
            for &t in self.tris_of(v) {
                if !self.alive_tri(t) {
                    continue;
                }
                let tv = self.tv[t as usize];
                if v == k && tv.contains(&g) {
                    continue;
                }
                // Removed triangles still contribute their tracked points.
                let own = if v == g && tv.contains(&k) {
                    None
                } else {
                    let i = fan.tris.len();
                    fan.corners.push(tv.iter().position(|&x| x == v).unwrap());
                    fan.tris.push((t, tv.map(|x| self.pos[x as usize])));
                    Some(i)
                };
                let head = self.thead[t as usize];
                if head != NONE {
                    fan.lists.push(PointList {
                        head,
                        own,
                        keep: v == k,
                        radius: (self.terr[t as usize] as f64).sqrt() * (1.0 + 1e-6),
                    });
                }
            }
        }
    }

    /// The cheapest of the candidates `idx` of `pl` by full cost (index into
    /// `pl.cands`, cost), or `None` if `idx` is empty. Exact: the tracked
    /// points' part of each cost is measured first, and as it is a lower
    /// bound of the full cost, the probes run only for candidates that can
    /// still win.
    fn cheapest(&self, pl: &Plan, idx: &[usize]) -> Option<(usize, f64)> {
        self.cheapest_by(pl, idx, |_| true)
    }

    /// [`Work::cheapest`] over the candidates of `idx` that `ok` accepts;
    /// `ok` is only asked about a candidate that could still win (its
    /// tracked points' part is below the best so far), so a costly test
    /// such as validity runs for few of them. Same result as filtering
    /// `idx` by `ok` first.
    fn cheapest_by(
        &self,
        pl: &Plan,
        idx: &[usize],
        mut ok: impl FnMut(usize) -> bool,
    ) -> Option<(usize, f64)> {
        // Candidates come by quadric cost (usually also the order of the
        // full cost); each later one is measured against the best so far
        // and stops as soon as it cannot beat it.
        if self.params.track && pl.vanish {
            // The vanish cost does not depend on the candidate: once.
            let v = self.vanish_exact(pl);
            return idx
                .iter()
                .filter(|&&i| ok(i))
                .map(|&i| (i, self.combine(pl.cands[i].cost, v)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
        }
        let mut best: Option<(usize, f64)> = None;
        if !self.params.track {
            for &i in idx {
                // As the guarded path: only a cost below the best so far
                // (infinity at first) wins, so +inf and NaN never do.
                let cost = pl.cands[i].cost;
                if cost < best.map_or(f64::INFINITY, |b| b.1) && ok(i) {
                    best = Some((i, cost));
                }
            }
            return best;
        }
        GUARD.with(|f| {
            let fan = &mut *f.borrow_mut();
            self.build_fan(pl, fan);
            for &i in idx {
                let bound = best.map_or(f64::INFINITY, |b| b.1);
                let c = &pl.cands[i];
                if !fan.tris.is_empty() && self.params.quadric_weight * c.cost >= bound {
                    continue;
                }
                fan.place(c.p);
                let lb = self.effective_fan(pl, c, bound, fan, Stage::Points);
                if lb >= bound || !ok(i) {
                    continue;
                }
                let w = (lb - self.params.quadric_weight * c.cost).max(0.0);
                let cost = self.effective_fan(pl, c, bound, fan, Stage::Probes(w));
                if cost < bound {
                    best = Some((i, cost));
                }
            }
        });
        best
    }

    /// The cost of candidate `c` with the tracked-point guard: the largest
    /// squared distance from the points carried by the affected triangles
    /// (and the input positions of `gone` and of a moving `keep`) to the new
    /// fan, and from the new vertex and the midpoints of its edges to the
    /// input surface, combined with the quadric cost. Stops early once the
    /// result reaches `bound`. In two stages (see [`Stage`]); `fan` is the
    /// fan of `c` (see [`Work::build_fan`]), and the plan does not vanish.
    fn effective_fan(&self, pl: &Plan, c: &Cand, bound: f64, scratch: &GuardFan, stage: Stage) -> f64 {
        let fan = &scratch.tris;
        if fan.is_empty() {
            return c.cost;
        }
        let (g, k) = (pl.gone, pl.keep);
        // The distance from `q` to the fan, or any value at most `floor` once
        // it is known to be at most `floor` (only distances above the current
        // worst matter).
        // `skip`: a fan triangle already measured (its distance is `start`,
        // so it cannot lower `m`).
        let fan_min = |q: [f64; 3], start: f64, floor: f64, skip: usize| {
            let mut m = start;
            for (j, (_, t)) in fan.iter().enumerate() {
                if j == skip {
                    continue;
                }
                let d = point_tri_dist2(q, t);
                if d < m {
                    m = d;
                    if m <= floor {
                        break;
                    }
                }
            }
            m
        };
        let mut worst = 0f64;
        if let Stage::Probes(w) = stage {
            worst = w;
        } else {
            // Input positions that stop being vertices of the surface.
            for v in [g, k] {
                if !self.moved[v as usize] && (v == g || c.p != self.pos[k as usize]) {
                    worst = worst.max(fan_min(self.pos[v as usize], f64::INFINITY, worst, usize::MAX));
                    if self.combine(c.cost, worst) >= bound {
                        return self.combine(c.cost, worst);
                    }
                }
            }
            // How far each kept triangle's moving corner goes: a point of
            // triangle `t` is within `sqrt(terr[t])` of `t`, so within that plus
            // the corner's move of its fan triangle (the fan triangle is `t` with
            // one corner moved; its closest point moves at most that far).
            let len = |a: [f64; 3], b: [f64; 3]| {
                let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
                dot(d, d).sqrt()
            };
            let mv = [len(c.p, self.pos[g as usize]), len(c.p, self.pos[k as usize])];
            // Two passes: every triangle's farthest point first (it usually
            // decides the maximum), then the rest of each list.
            for pass in 0..2 {
                for list in &scratch.lists {
                    let own = list.own;
                    let mut pt = list.head;
                    if pass == 1 {
                        pt = self.pnext[pt as usize];
                        if pt == NONE {
                            continue;
                        }
                    }
                    if own.is_some() {
                        let r = list.radius + mv[list.keep as usize];
                        if r * r <= worst {
                            continue;
                        }
                    }
                    while pt != NONE {
                        let q = self.ppos[pt as usize];
                        let d0 = own.map_or(f64::INFINITY, |i| point_tri_dist2(q, &fan[i].1));
                        if d0 > worst {
                            let d = fan_min(q, d0, worst, own.unwrap_or(usize::MAX));
                            if d > worst {
                                worst = d;
                                if self.combine(c.cost, worst) >= bound {
                                    return self.combine(c.cost, worst);
                                }
                            }
                        }
                        if pass == 0 {
                            break;
                        }
                        pt = self.pnext[pt as usize];
                    }
                }
            }
        }
        if stage == Stage::Points {
            return self.combine(c.cost, worst);
        }
        // Simplified -> input: the new vertex and the midpoints of its edges
        // (each neighbour once: fan triangles list their corners in order,
        // so the corner after the new vertex is enough).
        {
            let p = c.p;
            worst = worst.max(self.probe(k, p, worst));
            for ((t, _), &i) in fan.iter().zip(&scratch.corners) {
                let tv = self.tv[*t as usize];
                let x = tv[(i + 1) % 3];
                worst = worst.max(self.probe(x, lerp(p, self.pos[x as usize], 0.5), worst));
                // Open fans: the last corner of a border triangle has no
                // following triangle to cover it.
                let y = tv[(i + 2) % 3];
                if self.border[y as usize] || self.border[x as usize] {
                    worst = worst.max(self.probe(y, lerp(p, self.pos[y as usize], 0.5), worst));
                }
                if self.combine(c.cost, worst) >= bound {
                    return self.combine(c.cost, worst);
                }
            }
        }
        self.combine(c.cost, worst)
    }

    /// Squared distance from `q` to the input surface, or a value at most
    /// `floor` if it is at most `floor`: a surface walk from `start` first;
    /// only if that would raise `floor` (a walk can overestimate, e.g. across
    /// layers or shells), the exact distance from the input BVH.
    #[inline]
    fn probe(&self, start: u32, q: [f64; 3], floor: f64) -> f64 {
        let d = self.walk_dist2(start, q, floor);
        if d <= floor {
            return d;
        }
        if let Some(bvh) = &self.rbvh {
            let q32 = [q[0] as f32, q[1] as f32, q[2] as f32];
            if let Some(h) = bvh.closest_point(q32, d as f32) {
                return d.min(h.dist2 as f64);
            }
        }
        d
    }

    /// Squared distance from `q` to the input surface, found by walking the
    /// input mesh from input vertex `start` towards `q` (steepest descent over
    /// vertex neighbours), then the closest point on the triangles around
    /// the vertex reached. An upper bound of the true distance (a walk can
    /// stop in a local minimum); `floor`: stop early once the distance is
    /// known to be at most this.
    fn walk_dist2(&self, start: u32, q: [f64; 3], floor: f64) -> f64 {
        let (du, u, done) = self.descend(start, q, floor);
        if done {
            return du;
        }
        let (s, n) = (
            self.oadj_start[u as usize] as usize,
            self.oadj_len[u as usize] as usize,
        );
        let mut m = du;
        for &t in &self.oadj[s..s + n] {
            m = m.min(point_tri_dist2(q, &self.tv0(t)));
            if m <= floor {
                break;
            }
        }
        m
    }

    /// Whether every triangle around the merged vertex, if `pl` is applied
    /// with `c`, faces the same way as the input triangle nearest its
    /// centroid (the test of [`super::quality`]'s flipped faces). Layered
    /// parts (garments over a body, cards) can otherwise end up with
    /// triangles whose nearest input is the back of another layer.
    fn faces_input(&self, pl: &Plan, c: &Cand) -> bool {
        let Some(bvh) = &self.rbvh else {
            return true;
        };
        GUARD.with(|f| {
            let fan = &mut *f.borrow_mut();
            self.build_fan(pl, fan);
            fan.place(c.p);
            for (t, p) in &fan.tris {
                let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                let q = [
                    (p[0][0] + p[1][0] + p[2][0]) / 3.0,
                    (p[0][1] + p[1][1] + p[2][1]) / 3.0,
                    (p[0][2] + p[1][2] + p[2][2]) / 3.0,
                ];
                let tv = self.tv[*t as usize];
                let start = tv
                    .into_iter()
                    .find(|&x| x != pl.gone && x != pl.keep)
                    .unwrap_or(pl.keep);
                let (d, mut near) = self.walk_tri(start, q);
                let q32 = [q[0] as f32, q[1] as f32, q[2] as f32];
                if let Some(h) = bvh.closest_point(q32, d as f32) {
                    near = h.tri;
                }
                if near == NONE {
                    continue;
                }
                let o = self.n0[near as usize].map(f64::from);
                if dot(o, n) < 0.0 {
                    return false;
                }
            }
            true
        })
    }

    /// Per input vertex, the distance to the nearest other surface along
    /// its normal, either way: two rays, up to `CLEAR_RADIUS`. A collapse
    /// whose error stays well below this cannot bring a triangle nearer to
    /// another layer (or the back of a thin part) than to its own, so the
    /// face-direction check runs only where it can matter.
    fn clearance(&self) -> Vec<f32> {
        let Some(bvh) = &self.rbvh else {
            return Vec::new();
        };
        let mut out = vec![f32::INFINITY; self.pos0.len()];
        par_fill(&mut out, |v, o| {
            let (s, n) = (self.oadj_start[v] as usize, self.oadj_len[v] as usize);
            let mut nv = [0f32; 3];
            for &t in &self.oadj[s..s + n] {
                let m = self.n0[t as usize];
                nv = [nv[0] + m[0], nv[1] + m[1], nv[2] + m[2]];
            }
            let l = (nv[0] * nv[0] + nv[1] * nv[1] + nv[2] * nv[2]).sqrt();
            if n == 0 || l <= 0.0 {
                return;
            }
            let d = [nv[0] / l, nv[1] / l, nv[2] / l];
            let p = self.pos0[v];
            let mut c = CLEAR_RADIUS;
            for dir in [d, [-d[0], -d[1], -d[2]]] {
                if let Some(h) = bvh.intersect_closest(p, dir, 1e-5, c) {
                    c = c.min(h.t);
                }
            }
            *o = c;
        });
        out
    }

    /// Whether the face-direction check is needed for `pl` with `c` whose
    /// tracked-point error is `h2` (squared): only when that error reaches
    /// a quarter of the clearance of a vertex around the collapse.
    fn near_layer(&self, pl: &Plan, h2: f64) -> bool {
        if self.clear.is_empty() {
            return false;
        }
        let r = 4.0 * h2.max(0.0).sqrt();
        let near = |v: u32| (self.clear[v as usize] as f64) <= r;
        for v in [pl.gone, pl.keep] {
            if near(v) {
                return true;
            }
            for &t in self.tris_of(v) {
                if self.alive_tri(t) && self.tv[t as usize].into_iter().any(near) {
                    return true;
                }
            }
        }
        false
    }

    /// The input triangle nearest `q` found by a surface walk from input
    /// vertex `start` (squared distance, triangle; an upper bound).
    fn walk_tri(&self, start: u32, q: [f64; 3]) -> (f64, u32) {
        let (_, u, _) = self.descend(start, q, f64::NEG_INFINITY);
        let (s, n) = (
            self.oadj_start[u as usize] as usize,
            self.oadj_len[u as usize] as usize,
        );
        let mut m = (f64::INFINITY, NONE);
        for &t in &self.oadj[s..s + n] {
            let d = point_tri_dist2(q, &self.tv0(t));
            if d < m.0 {
                m = (d, t);
            }
        }
        m
    }

    /// The cached vanish cost of `pl`'s edge: (value, exact). Exact while
    /// the edge's version and the shell epoch are unchanged; otherwise an
    /// estimate for the queue key (with the same version it is even a lower
    /// bound: shells only disappear, and each point's distance is a minimum
    /// over the shells left).
    fn vanish_lookup(&self, pl: &Plan) -> (f64, bool) {
        let key = edge_key(pl.gone, pl.keep);
        let ver = self.ver(pl.gone, pl.keep);
        match self.vcache.lock().unwrap().get(&key) {
            Some(&(v, e, h)) => (h, v == ver && e == self.shell_epoch),
            None => (0.0, false),
        }
    }

    /// The exact vanish cost of `pl`.
    fn vanish_exact(&self, pl: &Plan) -> f64 {
        if pl.vh_exact {
            pl.vh
        } else {
            self.vanish_cached(pl)
        }
    }

    /// The exact vanish cost of `pl`, from the cache when still current.
    fn vanish_cached(&self, pl: &Plan) -> f64 {
        let key = edge_key(pl.gone, pl.keep);
        let tag = (self.ver(pl.gone, pl.keep), self.shell_epoch);
        if let Some(&(v, e, h)) = self.vcache.lock().unwrap().get(&key) {
            if (v, e) == tag {
                return h;
            }
        }
        let h = self.vanish_cost(pl);
        self.vcache.lock().unwrap().insert(key, (tag.0, tag.1, h));
        h
    }

    /// Squared distance from what vanishes with `pl` (the end points, the
    /// vertices opposite, their input positions and the points carried by the
    /// dying triangles) to the anchor shells.
    fn vanish_cost(&self, pl: &Plan) -> f64 {
        let (Some(anchor), Some((small, small_ids))) = (&self.anchor, &self.small) else {
            return 0.0;
        };
        let own = self.tshell[pl.adj[0] as usize];
        let mut worst = 0f64;
        let mut probe = |q: [f64; 3]| {
            let q32 = [q[0] as f32, q[1] as f32, q[2] as f32];
            if anchor.closest_point(q32, worst as f32).is_some() {
                return;
            }
            // Upper bound: the anchors. Then the input triangles of other
            // shells that still have live triangles, within that radius.
            let mut d = anchor
                .closest_point(q32, f32::INFINITY)
                .map_or(f64::INFINITY, |h| h.dist2 as f64);
            let r = d.sqrt().min(VANISH_RADIUS) as f32;
            let lo = [q32[0] - r, q32[1] - r, q32[2] - r];
            let hi = [q32[0] + r, q32[1] + r, q32[2] + r];
            small.for_each_box_overlap(lo, hi, |i| {
                let t = small_ids[i as usize];
                let s = self.tshell[t as usize];
                if s == own || self.shell_live[s as usize] == 0 {
                    return;
                }
                let c = self.tv0(t);
                d = d.min(point_tri_dist2(q, &c));
            });
            worst = worst.max(d);
        };
        for &t in &pl.adj[..pl.nadj] {
            for x in self.tv[t as usize] {
                probe(self.pos[x as usize]);
                if !self.moved[x as usize] {
                    continue;
                }
                let p = self.pos0[x as usize];
                probe([p[0] as f64, p[1] as f64, p[2] as f64]);
            }
            let mut pt = self.thead[t as usize];
            while pt != NONE {
                probe(self.ppos[pt as usize]);
                pt = self.pnext[pt as usize];
            }
        }
        worst
    }

    /// Input corner positions of input triangle `t`, by its original
    /// vertices (vertex ids never change, only positions).
    fn tv0(&self, t: u32) -> [[f64; 3]; 3] {
        self.tv_orig[t as usize].map(|v| {
            let p = self.pos0[v as usize];
            [p[0] as f64, p[1] as f64, p[2] as f64]
        })
    }

    /// Before a collapse: takes the points of every live triangle of `g` and
    /// `k` into `pbuf` and adds the input positions that leave the surface.
    fn gather_points(&mut self, pl: &Plan, c: &Cand) {
        let (g, k) = (pl.gone, pl.keep);
        let mut buf = std::mem::take(&mut self.pbuf);
        buf.clear();
        for v in [g, k] {
            for i in 0..self.adj_len[v as usize] as usize {
                let t = self.adj[self.adj_start[v as usize] as usize + i];
                if !self.alive_tri(t) {
                    continue;
                }
                let mut pt = std::mem::replace(&mut self.thead[t as usize], NONE);
                while pt != NONE {
                    buf.push(pt);
                    pt = self.pnext[pt as usize];
                }
            }
        }
        for v in [g, k] {
            if !self.moved[v as usize] && (v == g || c.p != self.pos[k as usize]) {
                buf.push(self.ppos.len() as u32);
                self.ppos.push(self.pos[v as usize]);
                self.pnext.push(NONE);
            }
        }
        self.pbuf = buf;
    }

    /// After a collapse: gives every gathered point to the nearest triangle
    /// around `k` (points of a vanished shell are dropped).
    fn scatter_points(&mut self, k: u32) {
        let buf = std::mem::take(&mut self.pbuf);
        let mut fan = FAN.with(|f| std::mem::take(&mut *f.borrow_mut()));
        fan.clear();
        for &t in self.tris_of(k) {
            if self.alive_tri(t) {
                fan.push((t, self.tv[t as usize].map(|x| self.pos[x as usize])));
            }
        }
        if !fan.is_empty() {
            let mut tmp = std::mem::take(&mut self.ptmp);
            tmp.clear();
            for &pt in &buf {
                let q = self.ppos[pt as usize];
                let mut best = (f64::INFINITY, fan[0].0);
                for (t, c) in &fan {
                    let d = point_tri_dist2(q, c);
                    if d < best.0 {
                        best = (d, *t);
                    }
                }
                tmp.push((best.1, best.0, pt));
            }
            // Each triangle keeps its farthest points only: the nearer ones
            // rarely decide the maximum, and the lists stay short.
            tmp.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
            for (t, _) in &fan {
                self.terr[*t as usize] = 0.0;
            }
            // Lists run farthest first, so a measurement's running maximum
            // rises early and the nearer points stop at their first test.
            let mut i = 0;
            while i < tmp.len() {
                let t = tmp[i].0;
                let mut j = i;
                while j < tmp.len() && tmp[j].0 == t {
                    j += 1;
                }
                self.terr[t as usize] = tmp[i].1 as f32;
                let kept = &tmp[i..j.min(i + self.params.max_points)];
                for &(_, _, pt) in kept.iter().rev() {
                    self.pnext[pt as usize] = self.thead[t as usize];
                    self.thead[t as usize] = pt;
                }
                i = j;
            }
            self.ptmp = tmp;
        }
        FAN.with(|f| *f.borrow_mut() = fan);
        self.pbuf = buf;
    }

    // ----- collapse ----------------------------------------------------------

    fn collapse(&mut self, pl: &Plan, c: &Cand) {
        self.epoch += 1;
        let (g, k) = (pl.gone, pl.keep);
        if self.params.track {
            self.gather_points(pl, c);
        }
        // Attributes of the merged wedges (before their quadrics merge).
        if pl.mode != Mode::Half {
            let mut vals = [[0f64; 32]; 2];
            let na = self.na.min(32);
            for (i, &(wg, wk)) in pl.pairs[..pl.npairs].iter().enumerate() {
                for d in 0..na {
                    vals[i][d] = self.new_attr(pl.mode, wg, wk, d, c);
                }
            }
            for (i, &(_, wk)) in pl.pairs[..pl.npairs].iter().enumerate() {
                let b = wk as usize * self.na;
                self.wattr[b..b + na].copy_from_slice(&vals[i][..na]);
            }
        }
        if pl.nsolo > 0 {
            let na = self.na;
            for &w in &pl.solo[..pl.nsolo] {
                for d in 0..na {
                    let x = self.solo_attr(w, d, c);
                    self.wattr[w as usize * na + d] = x;
                }
            }
        }
        let ws = 4 * self.m + 1;
        for &(wg, wk) in &pl.pairs[..pl.npairs] {
            for j in 0..ws {
                let x = self.wq[wg as usize * ws + j];
                self.wq[wk as usize * ws + j] += x;
            }
        }
        let qg = self.vq[g as usize];
        self.vq[k as usize].add(&qg);

        // Feature edges of g move to k.
        let ring = if pl.mode == Mode::Line && self.features.is_some() {
            self.ring(g)
        } else {
            None
        };
        if let (Some((ring, n)), Some(f)) = (ring, self.features.as_mut()) {
            f.remove(&edge_key(g, k));
            for &(x, ..) in &ring[..n] {
                if x != k && f.remove(&edge_key(g, x)) {
                    f.insert(edge_key(k, x));
                }
            }
        }

        // Vertices opposite the edge (before their triangles die).
        let mut opp = [NONE; 2];
        for (i, &t) in pl.adj[..pl.nadj].iter().enumerate() {
            opp[i] = self.tv[t as usize]
                .into_iter()
                .find(|&x| x != g && x != k)
                .unwrap_or(NONE);
        }

        // Triangles.
        let mut tmp = std::mem::take(&mut self.tmp);
        tmp.clear();
        for i in 0..self.adj_len[k as usize] as usize {
            let t = self.adj[self.adj_start[k as usize] as usize + i];
            if !self.alive_tri(t) {
                continue;
            }
            if self.tv[t as usize].contains(&g) {
                self.tv[t as usize][0] = NONE;
                self.live_tris -= 1;
                if let Some(n) = self.tshell.get(t as usize) {
                    self.shell_live[*n as usize] -= 1;
                    if self.shell_live[*n as usize] == 0 {
                        self.shell_epoch = self.shell_epoch.wrapping_add(1);
                    }
                }
            } else {
                tmp.push(t);
            }
        }
        for i in 0..self.adj_len[g as usize] as usize {
            let t = self.adj[self.adj_start[g as usize] as usize + i];
            if !self.alive_tri(t) {
                continue;
            }
            let tu = t as usize;
            for corner in 0..3 {
                if self.tv[tu][corner] == g {
                    self.tv[tu][corner] = k;
                    let w = self.tw[tu][corner];
                    if let Some(p) = pl.pairs[..pl.npairs].iter().find(|p| p.0 == w) {
                        self.tw[tu][corner] = p.1;
                    }
                }
            }
            tmp.push(t);
        }
        let ku = k as usize;
        if tmp.len() as u32 <= self.adj_cap[ku] {
            let s = self.adj_start[ku] as usize;
            self.adj[s..s + tmp.len()].copy_from_slice(&tmp);
        } else {
            if self.adj.len() > 3 * self.adj_initial + 1024 {
                self.compact_adjacency();
            }
            self.adj_start[ku] = self.adj.len() as u32;
            self.adj_cap[ku] = (tmp.len() + tmp.len() / 2) as u32;
            self.adj.extend_from_slice(&tmp);
            self.adj
                .resize(self.adj_start[ku] as usize + self.adj_cap[ku] as usize, 0);
        }
        self.adj_len[ku] = tmp.len() as u32;
        self.adj_len[g as usize] = 0;
        self.tmp = tmp;

        // Skin weights and vertex attributes, interpolated along the edge.
        if pl.mode != Mode::Half && c.t < 1.0 {
            let t = c.t;
            if let Some(sk) = &mut self.skin {
                let mut buf = [Influence::default(); 2 * MAX_INFLUENCES];
                let mut n = 0;
                for (src, f) in [(g as usize, 1.0 - t), (ku, t)] {
                    for inf in sk.get(src) {
                        let w = inf.weight * f as f32;
                        match buf[..n].iter_mut().find(|x| x.bone == inf.bone) {
                            Some(x) => x.weight += w,
                            None => {
                                buf[n] = Influence {
                                    bone: inf.bone,
                                    weight: w,
                                };
                                n += 1;
                            }
                        }
                    }
                }
                let n = crate::skin::prune_top_k(&mut buf[..n], self.params.max_influences);
                // Infallible: at most MAX_INFLUENCES entries, bone ids unchanged.
                let _ = sk.set(ku, &buf[..n]);
            }
            let nva = self.nva;
            for d in 0..nva {
                let (a, b) = (self.vattr[g as usize * nva + d], self.vattr[ku * nva + d]);
                self.vattr[ku * nva + d] = a + (b - a) * t;
            }
        }
        if self.pos[ku] != c.p {
            self.pos[ku] = c.p;
            self.moved[ku] = true;
        }
        self.stamp[g as usize] = NONE;
        self.stamp[ku] = self.stamp[ku].wrapping_add(1);
        if self.stamp[ku] == NONE {
            self.stamp[ku] = 0;
        }
        // Vertices left without triangles (eroded shells) die.
        for x in opp {
            if x != NONE && !self.tris_of(x).iter().any(|&t| self.alive_tri(t)) {
                self.stamp[x as usize] = NONE;
            }
        }
        if self.adj_len[ku] == 0 {
            self.stamp[ku] = NONE;
        }
        if self.params.track {
            self.scatter_points(k);
        }
    }

    fn compact_adjacency(&mut self) {
        let mut adj = Vec::with_capacity(self.adj_initial);
        for v in 0..self.adj_len.len() {
            let s = self.adj_start[v] as usize;
            let n = self.adj_len[v] as usize;
            let start = adj.len();
            for i in s..s + n {
                let t = self.adj[i];
                if self.tv[t as usize][0] != NONE {
                    adj.push(t);
                }
            }
            self.adj_start[v] = start as u32;
            self.adj_len[v] = (adj.len() - start) as u32;
            self.adj_cap[v] = self.adj_len[v];
        }
        self.adj = adj;
        self.adj_initial = self.adj.len();
    }

    // ----- driver ------------------------------------------------------------

    fn all_edges(&self) -> Vec<(u32, u32)> {
        let mut out = Vec::with_capacity(self.live_tris * 3 / 2 + 16);
        for v in 0..self.pos.len() as u32 {
            if self.stamp[v as usize] == NONE {
                continue;
            }
            let start = out.len();
            for &t in self.tris_of(v) {
                if !self.alive_tri(t) {
                    continue;
                }
                for x in self.tv[t as usize] {
                    if x > v && !out[start..].iter().any(|e: &(u32, u32)| e.1 == x) {
                        out.push((v, x));
                    }
                }
            }
        }
        out
    }

    /// Version tag of an edge's end points (29 bits; the top bits of an
    /// entry's tag mark a measured cost and its candidate).
    #[inline]
    fn tag(&self, a: u32, b: u32) -> u32 {
        (self.stamp[a as usize].wrapping_mul(0x9e37_79b9) ^ self.stamp[b as usize].rotate_left(16))
            & !META
    }

    /// An entry carrying a cost measured at the current geometry.
    #[inline]
    fn trusted(&self, e: &Entry, ver: u32) -> bool {
        e.tag & EXACT != 0 && ver == self.ver(e.a, e.b)
    }

    /// Slots of the plan cache (a power of two).
    const PCACHE: usize = 64;

    #[inline]
    fn pslot(a: u32, b: u32) -> (u64, usize) {
        let key = (a as u64) << 32 | b as u64;
        let h = key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - Self::PCACHE.trailing_zeros());
        (key, h as usize)
    }

    /// Remembers `p` (the plan of `(a, b)` now) until the next collapse.
    /// Plans of vanishing shells are not kept: they read the vanish cache,
    /// which measurements update between collapses.
    fn plan_keep(&mut self, a: u32, b: u32, p: &Plan) {
        if p.vanish {
            return;
        }
        if self.pcache.is_empty() {
            self.pcache = vec![(u64::MAX, u64::MAX, *p); Self::PCACHE];
        }
        let (key, i) = Self::pslot(a, b);
        self.pcache[i] = (key, self.epoch, *p);
    }

    /// [`Work::plan`] of `(a, b)` from the cache, or `None` if not there.
    #[inline]
    fn plan_peek(&self, a: u32, b: u32) -> Option<Plan> {
        let (key, i) = Self::pslot(a, b);
        match self.pcache.get(i) {
            Some(&(k, e, p)) if k == key && e == self.epoch => Some(p),
            _ => None,
        }
    }

    /// [`Work::plan`] of `(a, b)`, from the cache when it was made since the
    /// last collapse (nothing a plan reads changes in between).
    fn plan_cached(&mut self, a: u32, b: u32) -> Option<Plan> {
        if let Some(p) = self.plan_peek(a, b) {
            return Some(p);
        }
        let p = self.plan(a, b, false)?;
        self.plan_keep(a, b, &p);
        Some(p)
    }

    /// Pops up to `params.batch - 1` more valid unmeasured entries after
    /// `first`, measures all of them in parallel (the cheapest candidate by
    /// full cost, validity left to the pop) and pushes them back with their
    /// measured costs; measured entries met on the way go back unchanged.
    /// Deterministic: the batch depends only on the queue order.
    fn measure_batch(
        &mut self,
        first: Entry,
        heap: &mut RadixHeap,
        mheap: &mut BinaryHeap<Measured>,
        st: &mut RunStats,
    ) -> bool {
        let mut batch = std::mem::take(&mut self.batch);
        batch.clear();
        batch.push(first);
        // Not past the next measured entry: what lies beyond is not needed
        // before it is taken.
        let limit = mheap.peek().map_or(f64::INFINITY, |m| m.0.cost());
        while batch.len() < self.params.batch && heap.peek_cost() <= limit {
            let Some(e) = heap.pop() else { break };
            if self.stamp[e.a as usize] == NONE
                || self.stamp[e.b as usize] == NONE
                || self.tag(e.a, e.b) != e.tag & !META
            {
                continue;
            }
            batch.push(e);
        }
        if batch.len() < PAR_BATCH {
            // Too few to share out: measuring the others ahead of time would
            // mostly be wasted (a collapse nearby makes them stale). The
            // first one is measured and taken as usual.
            for &e in &batch[1..] {
                heap.push(e);
            }
            self.batch = batch;
            return false;
        }
        let mut out = std::mem::take(&mut self.batch_out);
        out.clear();
        out.resize(batch.len(), (NONE, 0.0));
        {
            let me = &*self;
            let b = &batch;
            par_fill(&mut out, |i, o| {
                let e = b[i];
                let Some(pl) = me.plan_peek(e.a, e.b).or_else(|| me.plan(e.a, e.b, false)) else {
                    return;
                };
                let idx = [0, 1, 2, 3];
                if let Some((j, cost)) = me.cheapest(&pl, &idx[..pl.ncand]) {
                    *o = (j as u32, cost);
                }
            });
        }
        st.evals += batch.len();
        st.batches += 1;
        for (e, &(j, cost)) in batch.iter().zip(&out) {
            if j == NONE {
                continue;
            }
            // A vanishing shell's cost depends on other shells: when taken,
            // the pop measures it once more instead of trusting it.
            let mut en = self.entry(e.a, e.b, cost);
            en.tag |= EXACT | (j << 29);
            mheap.push(Measured(en, self.ver(e.a, e.b)));
        }
        self.batch = batch;
        self.batch_out = out;
        true
    }

    #[inline]
    fn ver(&self, a: u32, b: u32) -> u32 {
        self.gver[a as usize].wrapping_mul(0x85eb_ca6b) ^ self.gver[b as usize].rotate_left(13)
    }

    #[inline]
    fn entry(&self, a: u32, b: u32, cost: f64) -> Entry {
        Entry {
            key: key_of(cost),
            a,
            b,
            tag: self.tag(a, b),
        }
    }

    fn build_heap(&self) -> RadixHeap {
        let edges = self.all_edges();
        // Store only the final f32 keys. NONE is above +infinity.
        let mut keys = vec![NONE; edges.len()];
        par_chunks_fill(&mut keys, 1024, |ci, out| {
            for (i, key) in out.iter_mut().enumerate() {
                let (a, b) = edges[ci * 1024 + i];
                if let Some(p) = self.plan(a, b, true) {
                    if !p.est.is_nan() {
                        *key = key_of(p.est);
                    }
                }
            }
        });
        let min = keys.iter().copied().min().unwrap_or(NONE);
        let mut heap = RadixHeap::new(if min == NONE { 0 } else { min });
        for ((a, b), key) in edges.into_iter().zip(keys) {
            if key != NONE {
                heap.push(Entry {
                    key,
                    a,
                    b,
                    tag: self.tag(a, b),
                });
            }
        }
        heap
    }

    /// Collapses edges until at most `target` triangles are left, the cheapest
    /// remaining collapse costs more than `max_cost`, or nothing can collapse.
    pub fn run(&mut self, target: usize, max_cost: f64) -> RunStats {
        let mut st = RunStats::default();
        let guard = self.params.track;
        'rounds: for _ in 0..MAX_ROUNDS {
            if self.live_tris <= target {
                break;
            }
            st.rounds += 1;
            let mut heap = self.build_heap();
            // Entries with measured costs, kept apart from the radix heap:
            // a batch pops ahead in it, and its monotone floor would flatten
            // the order of costs measured below that point.
            let mut mheap = std::mem::take(&mut self.mheap);
            mheap.clear();
            let mut collapsed = 0usize;
            loop {
                let from_m = mheap
                    .peek()
                    .is_some_and(|m: &Measured| m.0.cost() <= heap.peek_cost());
                let Measured(e, ver) = if from_m {
                    mheap.pop().expect("peeked")
                } else {
                    match heap.pop() {
                        Some(e) => Measured(e, 0),
                        None => break,
                    }
                };
                if self.live_tris <= target {
                    break 'rounds;
                }
                if self.stamp[e.a as usize] == NONE
                    || self.stamp[e.b as usize] == NONE
                    || self.tag(e.a, e.b) != e.tag & !META
                {
                    continue;
                }
                let trusted = guard && self.trusted(&e, ver);
                // Queue keys of the guard are estimates: only a measured
                // cost ends an error-bounded run.
                let real = if trusted && e.tag & FLIPOK != 0 {
                    e.cost() / FLIP_PENALTY
                } else {
                    e.cost()
                };
                if (!guard || trusted) && real > max_cost {
                    st.error_limited = true;
                    break 'rounds;
                }
                st.pops += 1;
                // Measure a batch of the cheapest unmeasured edges in
                // parallel; they go back with their measured costs.
                if guard
                    && !trusted
                    && self.params.batch > 1
                    && self.measure_batch(e, &mut heap, &mut mheap, &mut st)
                {
                    continue;
                }
                let Some(pl) = self.plan_cached(e.a, e.b) else {
                    continue;
                };
                let next = heap
                    .peek_cost()
                    .min(mheap.peek().map_or(f64::INFINITY, |m| m.0.cost()));
                let (mut best, mut best_q, mut best_i) = (None::<Cand>, 0.0, 0usize);
                // A measured entry carries its cost and candidate.
                let flip_ok = trusted && e.tag & FLIPOK != 0;
                if trusted && !pl.vanish {
                    let i = ((e.tag >> 29) & 3) as usize;
                    if i < pl.ncand && self.valid(&pl, &pl.cands[i]) {
                        let cost = if flip_ok { e.cost() / FLIP_PENALTY } else { e.cost() };
                        best = Some(Cand {
                            cost,
                            ..pl.cands[i]
                        });
                        best_q = pl.cands[i].cost;
                        best_i = i;
                    }
                }
                if best.is_none() && guard {
                    // The cheapest valid candidate by full cost (validity
                    // tested only for candidates that could still win).
                    let idx = [0usize, 1, 2, 3];
                    let n = (0..pl.ncand)
                        .take_while(|&i| self.params.quadric_weight * pl.cands[i].cost <= max_cost)
                        .count();
                    st.evals += 1;
                    let mut mark = std::mem::take(&mut self.mark);
                    let mut gen = self.gen;
                    let found = self.cheapest_by(&pl, &idx[..n], |i| {
                        self.valid_with(&pl, &pl.cands[i], &mut mark, &mut gen)
                    });
                    self.mark = mark;
                    self.gen = gen;
                    if let Some((i, cost)) = found {
                        best = Some(Cand {
                            cost,
                            ..pl.cands[i]
                        });
                        best_q = pl.cands[i].cost;
                        best_i = i;
                    }
                } else if best.is_none() {
                    // Plain quadric: candidates come sorted by cost, so the
                    // first valid one is the cheapest.
                    for i in 0..pl.ncand {
                        let c = pl.cands[i];
                        if c.cost > max_cost {
                            break;
                        }
                        if self.valid(&pl, &c) {
                            best = Some(c);
                            best_q = c.cost;
                            best_i = i;
                            break;
                        }
                    }
                }
                let Some(mut c) = best else {
                    st.refused += 1;
                    continue;
                };
                // Costlier than it was queued at and than the next entry:
                // requeue with the measured cost (lazy evaluation).
                let kc = key_of(c.cost);
                if kc > key_of(next) && kc > e.key {
                    st.requeued += 1;
                    let mut en = self.entry(e.a, e.b, c.cost);
                    if guard && !pl.vanish {
                        en.tag |= EXACT | ((best_i as u32) << 29);
                        mheap.push(Measured(en, self.ver(e.a, e.b)));
                    } else {
                        heap.push(en);
                    }
                    continue;
                }
                if c.cost > max_cost {
                    st.error_limited = true;
                    break 'rounds;
                }
                if guard
                    && self.params.face_check
                    && !pl.vanish
                    && !flip_ok
                    && self.near_layer(&pl, c.cost - self.params.quadric_weight * best_q)
                    && !self.faces_input(&pl, &c)
                {
                    match self.flip_alternative(
                        &pl,
                        &mut c,
                        &mut best_q,
                        &mut best_i,
                        max_cost,
                        next,
                        e,
                        &mut mheap,
                        &mut st,
                    ) {
                        Alt::Collapse => {}
                        Alt::Requeued => continue,
                        Alt::Defer => {
                            // Deferred, not refused: refusing leaves only
                            // worse collapses at low triangle counts.
                            st.flip_refused += 1;
                            let mut en = self.entry(e.a, e.b, c.cost * FLIP_PENALTY);
                            en.tag |= EXACT | FLIPOK | ((best_i as u32) << 29);
                            mheap.push(Measured(en, self.ver(e.a, e.b)));
                            continue;
                        }
                    }
                }
                self.collapse(&pl, &c);
                if guard {
                    let h = (c.cost - self.params.quadric_weight * best_q).max(0.0);
                    self.verr[pl.keep as usize] = h as f32;
                    if best_q > 1e-300 && !pl.vanish {
                        self.ratio = 0.95 * self.ratio + 0.05 * (h / best_q).min(1e6);
                    }
                }
                st.collapses += 1;
                collapsed += 1;
                st.max_cost = st.max_cost.max(c.cost);
                self.push_ring(pl.keep, &mut heap);
            }
            self.mheap = mheap;
            if collapsed == 0 {
                break;
            }
        }
        st
    }

    /// The chosen candidate of `pl` would turn a triangle away from the
    /// input: tries the other valid candidates, cheapest first, for one that
    /// faces the input and costs less than the deferral's penalised cost.
    /// [`Alt::Collapse`]: `c` (and `best_q`, `best_i`) now hold it and it
    /// still comes before `next`; [`Alt::Requeued`]: it went back in the
    /// queue at its cost; [`Alt::Defer`]: none.
    #[allow(clippy::too_many_arguments)]
    fn flip_alternative(
        &mut self,
        pl: &Plan,
        c: &mut Cand,
        best_q: &mut f64,
        best_i: &mut usize,
        max_cost: f64,
        next: f64,
        e: Entry,
        mheap: &mut BinaryHeap<Measured>,
        st: &mut RunStats,
    ) -> Alt {
        let qw = self.params.quadric_weight;
        let mut idx = [0usize; 4];
        let mut n = 0;
        for i in 0..pl.ncand {
            if i != *best_i && qw * pl.cands[i].cost <= max_cost && self.valid(pl, &pl.cands[i]) {
                idx[n] = i;
                n += 1;
            }
        }
        let limit = c.cost * FLIP_PENALTY;
        while n > 0 {
            st.evals += 1;
            let Some((i, cost)) = self.cheapest(pl, &idx[..n]) else {
                return Alt::Defer;
            };
            if cost >= limit || cost > max_cost {
                return Alt::Defer;
            }
            let alt = Cand { cost, ..pl.cands[i] };
            if self.near_layer(pl, cost - qw * pl.cands[i].cost) && !self.faces_input(pl, &alt) {
                let j = idx[..n].iter().position(|&x| x == i).expect("from idx");
                idx[j] = idx[n - 1];
                n -= 1;
                continue;
            }
            if key_of(cost) <= key_of(next) {
                *c = alt;
                *best_q = pl.cands[i].cost;
                *best_i = i;
                return Alt::Collapse;
            }
            // Not the cheapest collapse any more: back in the queue with
            // this candidate and its measured cost.
            st.requeued += 1;
            let mut en = self.entry(e.a, e.b, cost);
            en.tag |= EXACT | ((i as u32) << 29);
            mheap.push(Measured(en, self.ver(e.a, e.b)));
            return Alt::Requeued;
        }
        Alt::Defer
    }

    fn push_ring(&mut self, k: u32, heap: &mut RadixHeap) {
        let gen = self.next_gen();
        self.gver[k as usize] = self.gver[k as usize].wrapping_add(1);
        for i in 0..self.adj_len[k as usize] as usize {
            let t = self.adj[self.adj_start[k as usize] as usize + i];
            if !self.alive_tri(t) {
                continue;
            }
            for x in self.tv[t as usize] {
                if x == k || self.mark[x as usize] == gen {
                    continue;
                }
                self.mark[x as usize] = gen;
                self.gver[x as usize] = self.gver[x as usize].wrapping_add(1);
                if let Some(p) = self.plan(k, x, true) {
                    heap.push(self.entry(k, x, p.est));
                    self.plan_keep(k, x, &p);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::point_tri_dist2;

    /// Degenerate triangles (fuzz target `decimate`, "max_error inf"): a
    /// zero-length edge used to give 0/0 in its edge region, and a zero-area
    /// triangle 1/0 in the face region. They are measured by their edges.
    #[test]
    fn point_tri_dist2_degenerate_triangles() {
        let (a, c) = ([0.0, 0.0, 0.0], [2.0, 0.0, 0.0]);
        let b = [1.0, 0.0, 0.0];
        let p = [1.0, 1.0, 0.0];
        let q = [3.0, 0.0, 0.0];
        for (t, at_p, at_q) in [
            ([a, a, c], 1.0, 1.0),
            ([a, c, a], 1.0, 1.0),
            ([c, a, a], 1.0, 1.0),
            ([a, a, a], 2.0, 9.0),
            ([a, b, c], 1.0, 1.0),
            ([c, a, b], 1.0, 1.0),
            ([a, c, b], 1.0, 1.0),
        ] {
            assert_eq!(point_tri_dist2(p, &t), at_p, "{t:?} to {p:?}");
            assert_eq!(point_tri_dist2(q, &t), at_q, "{t:?} to {q:?}");
        }
        // A point on the degenerate triangle itself.
        assert_eq!(point_tri_dist2(b, &[a, a, c]), 0.0);
        // A proper triangle is unchanged.
        let t = [a, c, [0.0, 2.0, 0.0]];
        assert_eq!(point_tri_dist2([0.5, 0.5, 1.0], &t), 1.0);
    }
}
