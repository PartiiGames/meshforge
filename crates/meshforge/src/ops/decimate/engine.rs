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

use super::quadric::{cross, dot, lerp, sub, Gradient, Quadric};
use crate::hash::FxBuild;
use crate::skin::{Influence, SkinWeights, MAX_INFLUENCES};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};

/// Dead triangle marker in `tv[t][0]` and dead vertex stamp.
pub(super) const NONE: u32 = u32::MAX;

/// Most wedges a vertex may have and still be handled (more: Fixed).
const MAX_WEDGES: usize = 8;
/// Most neighbours tracked when classifying a vertex (more: Fixed).
const MAX_RING: usize = 96;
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
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    cost: f64,
    a: u32,
    b: u32,
    sa: u32,
    sb: u32,
}

impl PartialEq for Entry {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Entry {}
impl PartialOrd for Entry {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Entry {
    // Reversed: BinaryHeap is a max-heap, we pop the cheapest edge first.
    fn cmp(&self, o: &Self) -> Ordering {
        o.cost
            .total_cmp(&self.cost)
            .then_with(|| (o.a, o.b).cmp(&(self.a, self.b)))
    }
}

/// What a run did.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RunStats {
    pub collapses: usize,
    pub max_cost: f64,
    pub rounds: usize,
    pub refused: usize,
    pub error_limited: bool,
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
    pub live_tris: usize,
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
    params: Params,
}

#[inline]
fn edge_key(a: u32, b: u32) -> u64 {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    ((a as u64) << 32) | b as u64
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
            live_tris: nt,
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
            params,
        };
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
        for v in 0..nv {
            if work.adj_len[v] == 0 {
                work.stamp[v] = NONE;
            }
        }

        // Classification (parallel), then constraint planes (sequential, few).
        let mut cls = vec![(Kind::Free, false); nv];
        {
            let w = &work;
            par_fill(&mut cls, |v, out| {
                if w.stamp[v] == NONE {
                    *out = (Kind::Fixed, false);
                    return;
                }
                *out = w.classify(v as u32, inp.locked[v]);
            });
        }
        for v in 0..nv {
            work.kind[v] = cls[v].0;
            work.border[v] = cls[v].1;
        }
        drop(cls);
        for v in 0..nv as u32 {
            if work.kind[v as usize] != Kind::Free && work.stamp[v as usize] != NONE {
                work.add_constraint_planes(v);
            }
        }
        work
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
        self.wedge_at(t1, a) != self.wedge_at(t2, a) && self.wedge_at(t1, b) != self.wedge_at(t2, b)
    }

    fn is_feature_dihedral(&self, t1: u32, t2: u32) -> bool {
        let Some(c) = self.params.feature_cos else {
            return false;
        };
        let (n1, n2) = (self.tri_normal(t1), self.tri_normal(t2));
        let l = (dot(n1, n1) * dot(n2, n2)).sqrt();
        l > 0.0 && dot(n1, n2) < c * l
    }

    /// `(kind, on a boundary)` of a live vertex.
    fn classify(&self, v: u32, locked: bool) -> (Kind, bool) {
        let Some((ring, n)) = self.ring(v) else {
            return (Kind::Fixed, true);
        };
        let mut deg = 0usize;
        let mut border = false;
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
                _ => deg += 3,
            }
        }
        let mut wedges = [0u32; MAX_WEDGES];
        let nw = self.wedges_of(v, &mut wedges);
        let kind = if locked || nw.is_none() {
            Kind::Fixed
        } else if deg == 0 && nw == Some(1) {
            Kind::Free
        } else if deg == 2 && nw.is_some_and(|n| n <= 2) {
            Kind::Chain
        } else {
            Kind::Fixed
        };
        (kind, border)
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
    pub fn plan(&self, a: u32, b: u32) -> Option<Plan> {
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
        for &t in self.tris_of(a) {
            if !self.alive_tri(t) {
                continue;
            }
            la += 1;
            let tv = self.tv[t as usize];
            if tv.contains(&b) {
                if nadj == 2 {
                    return None;
                }
                adj[nadj] = t;
                nadj += 1;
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
        for &t in self.tris_of(b) {
            if !self.alive_tri(t) {
                continue;
            }
            lb += 1;
            let w = self.wedge_at(t, b);
            if !wb[..nb].contains(&w) {
                if nb == MAX_WEDGES {
                    return None;
                }
                wb[nb] = w;
                nb += 1;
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
        for &t in &adj[..nadj] {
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
        if !wg[..ng]
            .iter()
            .all(|w| pairs[..npairs].iter().any(|p| p.0 == *w))
        {
            return None;
        }
        if mode != Mode::Half
            && !wk[..nk]
                .iter()
                .all(|w| pairs[..npairs].iter().any(|p| p.1 == *w))
        {
            return None;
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
        if la + lb <= 2 * nadj {
            if !self.can_erode(keep) || !self.can_erode(gone) {
                return None;
            }
            erode[nerode] = pg;
            erode[nerode + 1] = pk;
            nerode += 2;
        }
        let mut cands = [Cand::default(); 4];
        let mut ncand = 0;
        let mut push = |p: [f64; 3], t: f64, cands: &mut [Cand; 4]| {
            let lost = erode[..nerode]
                .iter()
                .map(|x| dot(sub(*x, p), sub(*x, p)))
                .fold(0.0, f64::max);
            cands[ncand] = Cand {
                cost: q.eval(p) / wsum + lost,
                p,
                t,
            };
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
        Some(Plan {
            mode,
            keep,
            gone,
            pairs,
            npairs,
            adj,
            nadj,
            cands,
            ncand,
        })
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
        if self.gen >= u32::MAX - 4 {
            self.mark.fill(0);
            self.gen = 0;
        }
        self.gen += 1;
        self.gen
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
        let (g, k) = (pl.gone, pl.keep);
        // Link condition: the rings of g and k share exactly the vertices
        // opposite the edge.
        let mark_n = self.next_gen();
        let seen = self.next_gen();
        for i in 0..self.adj_len[g as usize] as usize {
            let t = self.adj[self.adj_start[g as usize] as usize + i];
            if self.alive_tri(t) {
                for x in self.tv[t as usize] {
                    if x != g {
                        self.mark[x as usize] = mark_n;
                    }
                }
            }
        }
        let mut common = 0;
        for i in 0..self.adj_len[k as usize] as usize {
            let t = self.adj[self.adj_start[k as usize] as usize + i];
            if self.alive_tri(t) {
                for x in self.tv[t as usize] {
                    if x != k && x != g && self.mark[x as usize] == mark_n {
                        self.mark[x as usize] = seen;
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
        if self.live_count(g) + self.live_count(k) <= 2 * pl.nadj
            && !(self.can_erode(g) && self.can_erode(k))
        {
            return false;
        }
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
            let uv_of = |w: u32, me: &Work| -> [f64; 2] {
                for (i, &(wg, wk)) in pl.pairs[..pl.npairs].iter().enumerate() {
                    if w == wg || w == wk {
                        return nuv[i];
                    }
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

    // ----- collapse ----------------------------------------------------------

    fn collapse(&mut self, pl: &Plan, c: &Cand) {
        let (g, k) = (pl.gone, pl.keep);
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
            if x != NONE && self.live_count(x) == 0 {
                self.stamp[x as usize] = NONE;
            }
        }
        if self.adj_len[ku] == 0 {
            self.stamp[ku] = NONE;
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

    fn entry(&self, a: u32, b: u32, cost: f64) -> Entry {
        Entry {
            cost,
            a,
            b,
            sa: self.stamp[a as usize],
            sb: self.stamp[b as usize],
        }
    }

    fn build_heap(&self) -> BinaryHeap<Entry> {
        let edges = self.all_edges();
        let mut costs = vec![f64::NAN; edges.len()];
        par_chunks_fill(&mut costs, 1024, |ci, out| {
            for (i, c) in out.iter_mut().enumerate() {
                let (a, b) = edges[ci * 1024 + i];
                if let Some(p) = self.plan(a, b) {
                    *c = p.cands[0].cost;
                }
            }
        });
        let entries: Vec<Entry> = edges
            .iter()
            .zip(&costs)
            .filter(|(_, c)| !c.is_nan())
            .map(|(&(a, b), &c)| self.entry(a, b, c))
            .collect();
        BinaryHeap::from(entries)
    }

    /// Collapses edges until at most `target` triangles are left, the cheapest
    /// remaining collapse costs more than `max_cost`, or nothing can collapse.
    pub fn run(&mut self, target: usize, max_cost: f64) -> RunStats {
        let mut st = RunStats::default();
        'rounds: for _ in 0..MAX_ROUNDS {
            if self.live_tris <= target {
                break;
            }
            st.rounds += 1;
            let mut heap = self.build_heap();
            let mut collapsed = 0usize;
            while let Some(e) = heap.pop() {
                if self.live_tris <= target {
                    break 'rounds;
                }
                if self.stamp[e.a as usize] != e.sa || self.stamp[e.b as usize] != e.sb {
                    continue;
                }
                if e.cost > max_cost {
                    st.error_limited = true;
                    break 'rounds;
                }
                let Some(pl) = self.plan(e.a, e.b) else {
                    continue;
                };
                let next = heap.peek().map_or(f64::INFINITY, |x| x.cost);
                let mut handled = false;
                for i in 0..pl.ncand {
                    let c = pl.cands[i];
                    if c.cost > max_cost {
                        break;
                    }
                    if !self.valid(&pl, &c) {
                        continue;
                    }
                    handled = true;
                    if i > 0 && c.cost > next {
                        heap.push(self.entry(e.a, e.b, c.cost));
                        break;
                    }
                    self.collapse(&pl, &c);
                    st.collapses += 1;
                    collapsed += 1;
                    st.max_cost = st.max_cost.max(c.cost);
                    self.push_ring(pl.keep, &mut heap);
                    break;
                }
                if !handled {
                    st.refused += 1;
                }
            }
            if collapsed == 0 {
                break;
            }
        }
        st
    }

    fn push_ring(&mut self, k: u32, heap: &mut BinaryHeap<Entry>) {
        let gen = self.next_gen();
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
                if let Some(p) = self.plan(k, x) {
                    heap.push(self.entry(k, x, p.cands[0].cost));
                }
            }
        }
    }
}
