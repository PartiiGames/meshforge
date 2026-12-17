//! Automatic chart segmentation.
//!
//! Charts are grown greedily from flat seed faces over edges that are not
//! cut. A chart accepts a face while the chart's normals still fit a
//! *developable proxy*: a cone (or plane, or cylinder) given by an axis `a`
//! and an angle, i.e. `n · a ≈ const` for every face normal `n`. This is the
//! developable-surface fitting idea of D. Julius, V. Kraevoy, A. Sheffer,
//! "D-Charts: Quasi-Developable Mesh Segmentation", Eurographics 2005; the
//! best axis for a set of normals is the eigenvector of the smallest
//! eigenvalue of their area-weighted covariance, and that eigenvalue is the
//! squared RMS deviation, so a chart's fit is updated in O(1) per face from
//! running sums. The growth order is a priority queue on deviation from the
//! proxy plus a boundary-length term that keeps charts compact and seams
//! short (in the spirit of the chart growing of Lévy et al. 2002 and Sander
//! et al., "Multi-Chart Geometry Images", SGP 2003).
//!
//! Afterwards, tiny charts are merged into a neighbour when the merged fit
//! stays within a looser bound.

use super::chart::{Ctx, HeapItem};

#[path = "segment_patch.rs"]
mod patch;
use super::geom::*;
use crate::handles::FaceId;
use std::collections::BinaryHeap;

/// Running normal statistics of a chart.
#[derive(Clone, Copy, Default)]
struct Stats {
    s: [[f64; 3]; 3],
    m: V3,
    a: f64,
}

impl Stats {
    fn add(&mut self, n: V3, a: f64) {
        for i in 0..3 {
            for j in 0..3 {
                self.s[i][j] += a * n[i] * n[j];
            }
        }
        self.m = add3(self.m, scale3(n, a));
        self.a += a;
    }
    fn merged(&self, o: &Stats) -> Stats {
        let mut r = *self;
        for i in 0..3 {
            for j in 0..3 {
                r.s[i][j] += o.s[i][j];
            }
        }
        r.m = add3(r.m, o.m);
        r.a += o.a;
        r
    }
    /// (RMS deviation of n·axis, axis, mean n·axis).
    fn fit(&self) -> (f64, V3, f64) {
        if self.a <= 0.0 {
            return (0.0, [0.0, 0.0, 1.0], 1.0);
        }
        let inv = 1.0 / self.a;
        let mu = scale3(self.m, inv);
        let mut c = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                c[i][j] = self.s[i][j] * inv - mu[i] * mu[j];
            }
        }
        let (lam, axis) = sym3_min_eigen(c);
        (lam.max(0.0).sqrt(), axis, dot3(mu, axis))
    }
}

pub(crate) struct FaceGeom {
    pub normal: Vec<V3>,
    pub area: Vec<f64>,
    /// Angle defect `2π - Σ corner angles` per vertex slot (0 on boundaries).
    pub defect: Vec<f64>,
    /// Per vertex slot: true if an incident edge has a dihedral angle over 60°.
    pub sharp: Vec<bool>,
}

pub(crate) fn face_geometry(ctx: &Ctx) -> FaceGeom {
    let m = ctx.mesh;
    let n = m.face_slots();
    // Per face and per vertex in parallel (each value on its own).
    let na: Vec<(V3, f64)> = map_slots(n, |fi| {
        let f = FaceId::new(fi as u32);
        if !m.is_face_alive(f) {
            return ([0.0; 3], 0.0);
        }
        let mut s = [0.0; 3];
        for t in ctx.face_tris(f) {
            let p = t.map(|h| v3(m.position(m.from_vertex(h))));
            s = add3(s, cross3(sub3(p[1], p[0]), sub3(p[2], p[0])));
        }
        (norm3(s), 0.5 * len3(s))
    });
    let (normal, area): (Vec<V3>, Vec<f64>) = na.into_iter().unzip();
    let nv = m.vertex_slots();
    let defect: Vec<f64> = map_slots(nv, |vi| {
        let v = crate::VertId::new(vi as u32);
        if !m.is_vertex_alive(v) {
            return 0.0;
        }
        let mut sum = 0.0;
        for h in m.vertex_outgoing(v) {
            if m.face(h).is_none() {
                return 0.0;
            }
            // Corner angle at v in face(h): between h and prev(h) reversed.
            let p = v3(m.position(v));
            let a = sub3(v3(m.position(m.to_vertex(h))), p);
            let b = sub3(v3(m.position(m.from_vertex(m.prev(h)))), p);
            sum += libm::atan2(len3(cross3(a, b)), dot3(a, b));
        }
        2.0 * std::f64::consts::PI - sum
    });
    let mut sharp = vec![false; nv];
    let cos30 = libm::cos(60f64.to_radians());
    for e in m.edges() {
        let h = e.halfedge(0);
        if let (Some(f), Some(g)) = (m.face(h), m.face(h.twin())) {
            if dot3(normal[f.index()], normal[g.index()]) < cos30 {
                let (a, b) = m.edge_vertices(e);
                sharp[a.index()] = true;
                sharp[b.index()] = true;
            }
        }
    }
    FaceGeom {
        normal,
        area,
        defect,
        sharp,
    }
}

/// Growth limits.
#[derive(Clone, Copy)]
struct Limits {
    /// RMS deviation of `n · axis` from its mean.
    tol: f64,
    /// Per-face deviation of `n · axis` from the mean.
    face_tol: f64,
    /// Cosine of the largest angle between a face normal and the chart's mean normal.
    cone_cos: f64,
    /// Largest |angle defect| of a chart-interior vertex.
    vertex_defect: f64,
    /// Largest total |angle defect| inside one chart (greedy growth).
    chart_curvature: f64,
}

/// Per-face tables of the segmentation (read-only once built), shared by
/// the segmentation states of all regions.
struct Tables {
    /// Non-cut face adjacency (CSR): neighbour face and shared edge length.
    adj_start: Vec<u32>,
    adj: Vec<(u32, f64)>,
    perim: Vec<f64>,
    centroid: Vec<V3>,
    on_cut: Vec<bool>,
    /// Face slot -> vertex slots, in `face_vertices` order (CSR).
    fv_start: Vec<u32>,
    fv: Vec<u32>,
    /// Vertex slot -> face slots, in `vertex_faces` order (CSR).
    vf_start: Vec<u32>,
    vf: Vec<u32>,
    /// Per face slot: no vertex of the face that could become chart-interior
    /// has an angle defect over its limit, so [`Seg::interior_gain`] is never
    /// `None` for it (whatever the labels).
    safe: Vec<bool>,
}

/// Segmentation state.
struct Seg<'c, 'a> {
    ctx: &'c Ctx<'a>,
    g: &'c FaceGeom,
    lim: Limits,
    t: &'c Tables,
    label: Vec<u32>,
    charts: Vec<Vec<FaceId>>,
    stats: Vec<Stats>,
    curvs: Vec<f64>,
}

impl std::ops::Deref for Seg<'_, '_> {
    type Target = Tables;
    fn deref(&self) -> &Tables {
        self.t
    }
}

const NOLABEL: u32 = u32::MAX;

const SHARP_DEFECT: f64 = 0.02;

/// Labels every live face with a chart id (in `ctx.label`); returns the
/// charts' face lists.
/// `patches`: large meshes may segment on patches (see `segment_patch.rs`);
/// false keeps the face-level growth at any size.
pub(crate) fn auto_charts(
    ctx: &mut Ctx,
    g: &FaceGeom,
    tol: f64,
    patches: bool,
) -> Vec<Vec<FaceId>> {
    auto_charts_in(ctx, g, tol, patches, None)
}

fn limits(tol: f64) -> Limits {
    Limits {
        tol,
        face_tol: 2.5 * tol,
        cone_cos: libm::cos(75f64.to_radians()),
        vertex_defect: 0.35,
        chart_curvature: 2.0,
    }
}

/// [`auto_charts`]; `regions` overrides [`patch::region_count`] (tests).
fn auto_charts_in(
    ctx: &mut Ctx,
    g: &FaceGeom,
    tol: f64,
    patches: bool,
    regions: Option<usize>,
) -> Vec<Vec<FaceId>> {
    auto_charts_lim(ctx, g, limits(tol), patches, regions)
}

/// [`auto_charts_in`] with the limits given (tests stress the vertex limit).
fn auto_charts_lim(
    ctx: &mut Ctx,
    g: &FaceGeom,
    lim: Limits,
    patches: bool,
    regions: Option<usize>,
) -> Vec<Vec<FaceId>> {
    let charts = {
        let t = Tables::new(ctx, g, lim);
        let mut seg = Seg::new(ctx, g, lim, &t);
        let order = seg.seed_order();
        let k = if patches {
            patch::patch_size(ctx.mesh.num_faces())
        } else {
            1
        };
        if k > 1 {
            // Large mesh: growth and Lloyd on patches of about k faces.
            let pt = patch::Patches::build(&seg, &order, k);
            let nr = regions.unwrap_or_else(|| patch::region_count(ctx.mesh.num_faces()));
            if nr > 1 {
                // Large mesh: the Lloyd floods run per region in parallel.
                let regions = pt.regions(nr);
                let mut region_of = vec![0u32; pt.len()];
                for (r, ids) in regions.iter().enumerate() {
                    for &p in ids {
                        region_of[p as usize] = r as u32;
                    }
                }
                let subs: Vec<(Vec<u32>, patch::Patches)> =
                    super::par_map_each(&regions, |ids| (ids.clone(), pt.subset(ids)));
                // Over-limit vertices with faces in two or more regions: the
                // region floods cannot see all of their faces.
                let risky: Vec<u32> = ctx
                    .mesh
                    .vertices()
                    .map(|v| v.index())
                    .filter(|&v| {
                        let vf = seg.vert_faces(v);
                        !vf.is_empty()
                            && seg.g.defect[v].abs() > seg.vlimit(v)
                            && vf.iter().any(|&f| {
                                region_of[pt.patch_of(f)] != region_of[pt.patch_of(vf[0])]
                            })
                    })
                    .map(|v| v as u32)
                    .collect();
                let mut plab = vec![NOLABEL; pt.len()];
                seg.grow_greedy_patches(&pt, &mut plab);
                for round in 0..4 {
                    seg.lloyd_patches_split(&pt, &mut plab, round == 3, &subs, &region_of, &risky);
                    seg.grow_greedy_patches(&pt, &mut plab);
                }
            } else {
                let mut plab = vec![NOLABEL; pt.len()];
                seg.grow_greedy_patches(&pt, &mut plab);
                for round in 0..4 {
                    seg.lloyd_patches(&pt, &mut plab, round == 3);
                    seg.grow_greedy_patches(&pt, &mut plab);
                }
            }
            seg.merge(Some(&pt));
            seg.smooth(true);
        } else {
            seg.grow_greedy(&order);
            for _ in 0..4 {
                seg.lloyd();
                seg.grow_greedy(&order);
            }
            seg.merge(None);
            seg.smooth(false);
        }
        seg.charts
    };
    let charts: Vec<Vec<FaceId>> = charts.into_iter().filter(|c| !c.is_empty()).collect();
    for c in &charts {
        let l = ctx.fresh_label();
        for f in c {
            ctx.label[f.index()] = l;
        }
    }
    charts
}

impl<'c, 'a> Seg<'c, 'a> {
    fn new(ctx: &'c Ctx<'a>, g: &'c FaceGeom, lim: Limits, t: &'c Tables) -> Self {
        Seg {
            ctx,
            g,
            lim,
            t,
            label: vec![NOLABEL; ctx.mesh.face_slots()],
            charts: Vec::new(),
            stats: Vec::new(),
            curvs: Vec::new(),
        }
    }
}

impl Tables {
    fn new(ctx: &Ctx<'_>, g: &FaceGeom, lim: Limits) -> Self {
        let m = ctx.mesh;
        let nf = m.face_slots();
        let pos = |v: crate::VertId| v3(m.position(v));
        let mut on_cut = vec![false; m.vertex_slots()];
        for e in m.edges() {
            if ctx.cut[e.index()] {
                let (a, b) = m.edge_vertices(e);
                on_cut[a.index()] = true;
                on_cut[b.index()] = true;
            }
        }
        let nv = m.vertex_slots();
        let (vf_start, vf) = par_csr(nv, |vi, out: &mut Vec<u32>| {
            let v = crate::VertId::new(vi as u32);
            if m.is_vertex_alive(v) {
                out.extend(m.vertex_faces(v).map(|f| f.raw()));
            }
        });
        let vlimit = |v: usize| {
            if g.sharp[v] {
                SHARP_DEFECT
            } else {
                lim.vertex_defect
            }
        };
        // Collect all face data in one half-edge walk. Cut edges still
        // contribute to perimeter, centroid and vertex incidence.
        const CHUNK: usize = 512;
        struct Faces {
            adj: Vec<(u32, f64)>,
            verts: Vec<u32>,
            rows: Vec<(u32, u32, f64, V3, bool)>,
        }
        let chunks = map_slots(nf.div_ceil(CHUNK), |i| {
            let lo = i * CHUNK;
            let hi = nf.min(lo + CHUNK);
            let mut adj = Vec::with_capacity(4 * (hi - lo));
            let mut verts = Vec::with_capacity(4 * (hi - lo));
            let mut rows = Vec::with_capacity(hi - lo);
            for fi in lo..hi {
                let f = FaceId::new(fi as u32);
                let start = verts.len();
                let mut c = [0.0; 3];
                let mut p = 0.0f64;
                let mut safe = true;
                if m.is_face_alive(f) {
                    for h in m.face_halfedges(f) {
                        let v = m.from_vertex(h);
                        verts.push(v.raw());
                        let vi = v.index();
                        safe &= on_cut[vi] || g.defect[vi].abs() <= vlimit(vi);
                        let a = pos(v);
                        c = add3(c, a);
                        let l = len3(sub3(a, pos(m.to_vertex(h))));
                        p += l;
                        if !ctx.cut[h.edge().index()] {
                            if let Some(o) = m.face(h.twin()) {
                                adj.push((o.raw(), l));
                            }
                        }
                    }
                    c = scale3(c, 1.0 / (verts.len() - start) as f64);
                } else {
                    p = 1.0;
                }
                rows.push((adj.len() as u32, verts.len() as u32, p.max(1e-300), c, safe));
            }
            Faces { adj, verts, rows }
        });
        let mut adj = Vec::with_capacity(chunks.iter().map(|c| c.adj.len()).sum());
        let mut fv = Vec::with_capacity(chunks.iter().map(|c| c.verts.len()).sum());
        let mut adj_start = Vec::with_capacity(nf + 1);
        let mut fv_start = Vec::with_capacity(nf + 1);
        adj_start.push(0);
        fv_start.push(0);
        let mut perim = Vec::with_capacity(nf);
        let mut centroid = Vec::with_capacity(nf);
        let mut safe = Vec::with_capacity(nf);
        for chunk in chunks {
            for (a, v, p, c, ok) in chunk.rows {
                adj_start.push(adj.len() as u32 + a);
                fv_start.push(fv.len() as u32 + v);
                perim.push(p);
                centroid.push(c);
                safe.push(ok);
            }
            adj.extend_from_slice(&chunk.adj);
            fv.extend_from_slice(&chunk.verts);
        }
        Tables {
            adj_start,
            adj,
            perim,
            centroid,
            on_cut,
            fv_start,
            fv,
            vf_start,
            vf,
            safe,
        }
    }
}

impl<'c, 'a> Seg<'c, 'a> {
    #[inline]
    fn face_verts(&self, f: usize) -> &[u32] {
        &self.fv[self.fv_start[f] as usize..self.fv_start[f + 1] as usize]
    }

    #[inline]
    fn vert_faces(&self, v: usize) -> &[u32] {
        &self.vf[self.vf_start[v] as usize..self.vf_start[v + 1] as usize]
    }

    /// `self.interior_gain(f, c).is_some()`, skipping the work for faces
    /// that can never be refused.
    #[inline]
    fn can_add(&self, f: usize, c: u32) -> bool {
        self.safe[f] || self.interior_gain(f, c).is_some()
    }

    #[inline]
    fn nbrs(&self, f: usize) -> &[(u32, f64)] {
        &self.adj[self.adj_start[f] as usize..self.adj_start[f + 1] as usize]
    }

    #[inline]
    fn dev(&self, f: usize, fit: &(f64, V3, f64)) -> f64 {
        (dot3(self.g.normal[f], fit.1) - fit.2).abs()
    }

    /// Faces, flattest first (smallest normal change to any neighbour).
    fn seed_order(&self) -> Vec<u32> {
        let m = self.ctx.mesh;
        let faces: Vec<u32> = m.faces().map(|f| f.raw()).collect();
        // Key: `-flat` mapped onto u64 in `f64::total_cmp` order, then the
        // face id (integer keys sort faster than the float comparison; the
        // same order).
        let mut order: Vec<(u64, u32)> = super::par_map(&faces, |&f| {
            let n = self.g.normal[f as usize];
            let flat = self
                .nbrs(f as usize)
                .iter()
                .map(|&(o, _)| dot3(n, self.g.normal[o as usize]))
                .fold(1.0f64, f64::min);
            let b = (-flat).to_bits();
            (if b >> 63 == 1 { !b } else { b | (1 << 63) }, f)
        });
        // Keys are unique (face ids break ties), so any sort gives this order.
        #[cfg(feature = "rayon")]
        {
            use rayon::slice::ParallelSliceMut;
            order.par_sort_unstable();
        }
        #[cfg(not(feature = "rayon"))]
        order.sort_unstable();
        order.into_iter().map(|x| x.1).collect()
    }

    /// True if adding `f` to chart `c` would make a vertex with a large
    /// angle defect interior to `c`; also returns the curvature made interior.
    fn interior_gain(&self, f: usize, c: u32) -> Option<f64> {
        let mut k = 0.0;
        for &v in self.face_verts(f) {
            let vi = v as usize;
            if self.on_cut[vi] {
                continue;
            }
            if self
                .vert_faces(vi)
                .iter()
                .all(|&x| x as usize == f || self.label[x as usize] == c)
            {
                let d = self.g.defect[vi].abs();
                if d > self.vlimit(vi) {
                    return None;
                }
                k += d;
            }
        }
        Some(k)
    }

    /// Largest |angle defect| allowed at a chart-interior vertex: folds
    /// along straight creases are developable, curved creases are not.
    fn vlimit(&self, v: usize) -> f64 {
        if self.g.sharp[v] {
            SHARP_DEFECT
        } else {
            self.lim.vertex_defect
        }
    }

    fn area(&self, f: usize) -> f64 {
        self.g.area[f].max(1e-30)
    }

    /// Grows new charts from unlabelled faces, in `order`.
    fn grow_greedy(&mut self, order: &[u32]) {
        let lim = self.lim;
        let mut rejected: Vec<u32> = vec![NOLABEL; self.label.len()];
        let mut heap = BinaryHeap::new();
        for &seed in order {
            let seed = seed as usize;
            if self.label[seed] != NOLABEL {
                continue;
            }
            let c = self.charts.len() as u32;
            let mut st = Stats::default();
            st.add(self.g.normal[seed], self.area(seed));
            self.label[seed] = c;
            let mut faces = vec![FaceId::new(seed as u32)];
            let mut curv = 0.0;
            let mut fit = st.fit();
            let cost = |s: &Self, f: usize, fit: &(f64, V3, f64)| -> f64 {
                let shared: f64 = s
                    .nbrs(f)
                    .iter()
                    .filter(|(o, _)| s.label[*o as usize] == c)
                    .map(|x| x.1)
                    .sum();
                s.dev(f, fit) / lim.tol.max(1e-6) + 0.7 * (1.0 - 2.0 * shared / s.perim[f])
            };
            heap.clear();
            for &(o, _) in self.nbrs(seed) {
                if self.label[o as usize] == NOLABEL {
                    heap.push(HeapItem(cost(self, o as usize, &fit), o));
                }
            }
            while let Some(HeapItem(k, fr)) = heap.pop() {
                let f = fr as usize;
                if self.label[f] != NOLABEL || rejected[f] == c {
                    continue;
                }
                let k2 = cost(self, f, &fit);
                if k2 > k + 1e-9 {
                    heap.push(HeapItem(k2, fr));
                    continue;
                }
                let mut st2 = st;
                st2.add(self.g.normal[f], self.area(f));
                let fit2 = st2.fit();
                let gain = self.interior_gain(f, c);
                if gain.is_some_and(|k| curv + k > lim.chart_curvature) {
                    // Curvature budget spent: stop (skipping faces would leave holes).
                    break;
                }
                let n = self.g.normal[f];
                if gain.is_none()
                    || fit2.0 > lim.tol
                    || self.dev(f, &fit2) > lim.face_tol
                    || dot3(n, norm3(st2.m)) < lim.cone_cos
                {
                    rejected[f] = c;
                    continue;
                }
                curv += gain.unwrap_or(0.0);
                self.label[f] = c;
                faces.push(FaceId::new(fr));
                st = st2;
                fit = fit2;
                for &(o, _) in self.nbrs(f) {
                    if self.label[o as usize] == NOLABEL && rejected[o as usize] != c {
                        heap.push(HeapItem(cost(self, o as usize, &fit), o));
                    }
                }
            }
            self.charts.push(faces);
            self.stats.push(st);
            self.curvs.push(curv);
        }
    }

    /// One Lloyd iteration: reseed every chart at its most interior face and
    /// regrow all charts at once against their current proxies.
    fn lloyd(&mut self) {
        let lim = self.lim;
        let nf = self.label.len();
        let total: f64 = self.stats.iter().map(|s| s.a).sum();
        // Hop distance to the chart border, multi-source BFS.
        let mut depth = vec![u32::MAX; nf];
        let mut q = std::collections::VecDeque::new();
        for c in &self.charts {
            for &f in c {
                let fi = f.index();
                let l = self.label[fi];
                let deg = self.face_verts(fi).len();
                let inner = self
                    .nbrs(fi)
                    .iter()
                    .filter(|(o, _)| self.label[*o as usize] == l)
                    .count();
                if inner < deg {
                    depth[fi] = 0;
                    q.push_back(fi);
                }
            }
        }
        while let Some(f) = q.pop_front() {
            for &(o, _) in self.nbrs(f) {
                let o = o as usize;
                if depth[o] == u32::MAX && self.label[o] == self.label[f] {
                    depth[o] = depth[f] + 1;
                    q.push_back(o);
                }
            }
        }
        struct Proxy {
            fit: (f64, V3, f64),
            mn: V3,
            radius: f64,
            seed: usize,
        }
        let mut proxies: Vec<Proxy> = Vec::new();
        for (c, faces) in self.charts.iter().enumerate() {
            let st = &self.stats[c];
            if faces.is_empty() || (faces.len() <= 2 || st.a < 2e-4 * total) {
                continue;
            }
            let seed = faces
                .iter()
                .map(|f| f.index())
                .max_by(|&a, &b| depth[a].cmp(&depth[b]).then(b.cmp(&a)))
                .expect("non-empty");
            proxies.push(Proxy {
                fit: st.fit(),
                mn: norm3(st.m),
                radius: (st.a / std::f64::consts::PI).sqrt().max(1e-12),
                seed,
            });
        }
        'attempt: for bucketed in [nf >= 1024, false] {
            self.label.fill(NOLABEL);
            let bw = 1.0;
            let mut heap = FloodQueue::new(bucketed);
            for (c, p) in proxies.iter().enumerate() {
                heap.push(0.0, p.seed as u32, c as u32, 0.0);
            }
            while let Some(it) = heap.pop() {
                let f = it.face() as usize;
                if self.label[f] != NOLABEL {
                    continue;
                }
                let chart = it.chart();
                let p = &proxies[chart as usize];
                if f != p.seed {
                    let n = self.g.normal[f];
                    if self.dev(f, &p.fit) > lim.face_tol
                        || dot3(n, p.mn) < lim.cone_cos
                        || !self.can_add(f, chart)
                    {
                        continue;
                    }
                }
                // Equal queue keys can carry different path lengths. Replay
                // with the original single heap to preserve its tie breaking.
                if bucketed && heap.tied(it) {
                    continue 'attempt;
                }
                self.label[f] = chart;
                for &(o, _) in self.nbrs(f) {
                    let o = o as usize;
                    if self.label[o] != NOLABEL {
                        continue;
                    }
                    let d = it.dist + len3(sub3(self.centroid[o], self.centroid[f]));
                    let shared: f64 = self
                        .nbrs(o)
                        .iter()
                        .filter(|(x, _)| self.label[*x as usize] == chart)
                        .map(|x| x.1)
                        .sum();
                    let key = d / p.radius
                        + self.dev(o, &p.fit) / lim.tol.max(1e-6)
                        + bw * (1.0 - 2.0 * shared / self.perim[o]);
                    heap.push(key, o as u32, chart, d);
                }
            }
            break;
        }
        // Rebuild the chart lists, stats and curvature.
        let nc = proxies.len();
        self.charts.resize_with(nc, Vec::new);
        for chart in &mut self.charts {
            chart.clear();
        }
        self.stats = vec![Stats::default(); nc];
        self.curvs = vec![0.0; nc];
        for f in self.ctx.mesh.faces() {
            let l = self.label[f.index()];
            if l != NOLABEL {
                self.charts[l as usize].push(f);
                let (n, a) = (self.g.normal[f.index()], self.area(f.index()));
                self.stats[l as usize].add(n, a);
            }
        }
        self.recompute_curvature();
    }

    fn recompute_curvature(&mut self) {
        let m = self.ctx.mesh;
        self.curvs.iter_mut().for_each(|k| *k = 0.0);
        for v in m.vertices() {
            if self.on_cut[v.index()] {
                continue;
            }
            let mut l = None;
            let mut same = true;
            for &f in self.vert_faces(v.index()) {
                let lf = self.label[f as usize];
                match l {
                    None => l = Some(lf),
                    Some(x) if x != lf => {
                        same = false;
                        break;
                    }
                    _ => {}
                }
            }
            if let (true, Some(l)) = (same, l) {
                if l != NOLABEL {
                    self.curvs[l as usize] += self.g.defect[v.index()].abs();
                }
            }
        }
    }

    /// Merges adjacent charts, longest shared border first, while the merged
    /// chart meets every growth constraint (looser for tiny charts; tiny
    /// charts enclosed by one neighbour always merge).
    ///
    /// With `pt` (the patch path, every patch inside one chart), the shared
    /// border lengths come from the patch graph instead of every face.
    fn merge(&mut self, pt: Option<&patch::Patches>) {
        let m = self.ctx.mesh;
        let total: f64 = self.stats.iter().map(|s| s.a).sum();
        // Scratch for `can_merge`: vertex slots seen (all false between calls).
        let mut seen = vec![false; m.vertex_slots()];
        for _round in 0..16 {
            let mut map: std::collections::HashMap<(u32, u32), f64> =
                std::collections::HashMap::new();
            match pt {
                Some(pt) => pt.chart_borders(&self.label, &mut map),
                None => {
                    for f in m.faces() {
                        let la = self.label[f.index()];
                        for &(o, l) in self.nbrs(f.index()) {
                            let lb = self.label[o as usize];
                            if la < lb {
                                *map.entry((la, lb)).or_default() += l;
                            }
                        }
                    }
                }
            }
            let mut shared: Vec<((u32, u32), f64)> = map.into_iter().collect();
            shared.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0)));
            let mut touched = vec![false; self.charts.len()];
            let mut merged = 0;
            for ((a, b), _) in shared {
                let (a, b) = (a as usize, b as usize);
                if touched[a] || touched[b] {
                    continue;
                }
                let tiny = |c: usize| self.charts[c].len() <= 2 || self.stats[c].a < 2e-4 * total;
                let relax = tiny(a) || tiny(b);
                let enclosed = (tiny(a) && self.enclosed_by(a, b as u32))
                    || (tiny(b) && self.enclosed_by(b, a as u32));
                let Some((st, k)) = self.can_merge(a, b, relax, enclosed, &mut seen) else {
                    continue;
                };
                let (keep, gone) = if self.charts[a].len() >= self.charts[b].len() {
                    (a, b)
                } else {
                    (b, a)
                };
                let moved = std::mem::take(&mut self.charts[gone]);
                for f in &moved {
                    self.label[f.index()] = keep as u32;
                }
                self.charts[keep].extend(moved);
                self.stats[keep] = st;
                self.stats[gone] = Stats::default();
                self.curvs[keep] = k;
                self.curvs[gone] = 0.0;
                touched[a] = true;
                touched[b] = true;
                merged += 1;
            }
            if merged == 0 {
                break;
            }
        }
    }

    /// True if every neighbour of chart `c` across an edge is chart `other`.
    fn enclosed_by(&self, c: usize, other: u32) -> bool {
        let m = self.ctx.mesh;
        let own = c as u32;
        self.charts[c].iter().all(|&f| {
            m.face_halfedges(f).all(|h| match m.face(h.twin()) {
                None => false,
                Some(o) => {
                    let l = self.label[o.index()];
                    !self.ctx.cut[h.edge().index()] && (l == own || l == other)
                }
            })
        })
    }

    fn can_merge(
        &self,
        a: usize,
        b: usize,
        relax: bool,
        enclosed: bool,
        seen: &mut [bool],
    ) -> Option<(Stats, f64)> {
        let lim = self.lim;
        let st = self.stats[a].merged(&self.stats[b]);
        if !enclosed {
            let fit = st.fit();
            if fit.0 > if relax { 1.5 * lim.tol } else { lim.tol } {
                return None;
            }
            let mn = norm3(st.m);
            for &f in self.charts[a].iter().chain(&self.charts[b]) {
                let n = self.g.normal[f.index()];
                if self.dev(f.index(), &fit) > lim.face_tol || dot3(n, mn) < lim.cone_cos {
                    return None;
                }
            }
        }
        // Vertices that become interior only in the union.
        let small = if self.charts[a].len() <= self.charts[b].len() {
            a
        } else {
            b
        };
        let (la, lb) = (a as u32, b as u32);
        // The chart's vertices, each once, ascending (`seen` marks them and
        // is cleared again right away).
        let mut verts: Vec<u32> = Vec::new();
        for &f in &self.charts[small] {
            for &v in self.face_verts(f.index()) {
                if !seen[v as usize] {
                    seen[v as usize] = true;
                    verts.push(v);
                }
            }
        }
        for &v in &verts {
            seen[v as usize] = false;
        }
        verts.sort_unstable();
        let mut k = self.curvs[a] + self.curvs[b];
        for v in verts {
            let vi = v as usize;
            if self.on_cut[vi] {
                continue;
            }
            let (mut in_a, mut in_b, mut other) = (false, false, false);
            for &f in self.vert_faces(vi) {
                let l = self.label[f as usize];
                if l == la {
                    in_a = true;
                } else if l == lb {
                    in_b = true;
                } else {
                    other = true;
                }
            }
            if in_a && in_b && !other {
                let d = self.g.defect[vi].abs();
                if d > self.vlimit(vi) {
                    return None;
                }
                k += d;
            }
        }
        if !enclosed && k > lim.chart_curvature * if relax { 1.5 } else { 1.0 } {
            return None;
        }
        Some((st, k))
    }

    /// Moves "teeth" (faces with more border shared with a neighbouring
    /// chart than with their own) to that neighbour when its fit allows,
    /// shortening seams. A face is only moved if it touches its own chart
    /// through at most one edge, so no chart is disconnected.
    ///
    /// `fast` (the patch path): chart sizes and statistics are updated
    /// incrementally and the chart lists rebuilt once at the end (in face
    /// order), instead of rescanning the source chart for every move.
    fn smooth(&mut self, fast: bool) {
        let m = self.ctx.mesh;
        let lim = self.lim;
        let mut fits: Vec<(f64, V3, f64)> = self.stats.iter().map(|s| s.fit()).collect();
        let mut count: Vec<usize> = self.charts.iter().map(|c| c.len()).collect();
        let mut any_moved = false;
        let mut other: Vec<(u32, f64)> = Vec::new();
        for _pass in 0..8 {
            let mut moved = 0;
            for f in m.faces() {
                let fi = f.index();
                let a = self.label[fi];
                if count[a as usize] <= 1 {
                    continue;
                }
                let mut own_edges = 0;
                let mut own_len = 0.0;
                other.clear();
                for &(o, l) in self.nbrs(fi) {
                    let b = self.label[o as usize];
                    if b == a {
                        own_edges += 1;
                        if own_edges > 1 {
                            break;
                        }
                        own_len += l;
                    } else {
                        match other.iter_mut().find(|x| x.0 == b) {
                            Some(x) => x.1 += l,
                            None => other.push((b, l)),
                        }
                    }
                }
                if own_edges > 1 || other.is_empty() {
                    continue;
                }
                other.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0)));
                let (b, blen) = other[0];
                if blen <= own_len * 1.0001 {
                    continue;
                }
                let n = self.g.normal[fi];
                if self.dev(fi, &fits[b as usize]) > lim.face_tol || !self.can_add(fi, b) {
                    continue;
                }
                let mut sb = self.stats[b as usize];
                sb.add(n, self.area(fi));
                let nfit = sb.fit();
                if nfit.0 > 1.2 * lim.tol || dot3(n, norm3(sb.m)) < lim.cone_cos {
                    continue;
                }
                self.label[fi] = b;
                count[a as usize] -= 1;
                count[b as usize] += 1;
                let sa = if fast {
                    let mut sa = self.stats[a as usize];
                    sa.add(n, -self.area(fi));
                    sa
                } else {
                    self.charts[a as usize].retain(|&x| x != f);
                    self.charts[b as usize].push(f);
                    let mut sa = Stats::default();
                    for &x in &self.charts[a as usize] {
                        sa.add(self.g.normal[x.index()], self.area(x.index()));
                    }
                    sa
                };
                self.stats[a as usize] = sa;
                fits[a as usize] = sa.fit();
                self.stats[b as usize] = sb;
                fits[b as usize] = nfit;
                moved += 1;
            }
            any_moved |= moved > 0;
            if moved == 0 {
                break;
            }
        }
        if fast && any_moved {
            for c in &mut self.charts {
                c.clear();
            }
            for f in m.faces() {
                self.charts[self.label[f.index()] as usize].push(f);
            }
        }
    }
}

// Indexed parallel collection without allocating a vector of slot ids.
fn map_slots<T: Send>(n: usize, f: impl Fn(usize) -> T + Send + Sync) -> Vec<T> {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        (0..n).into_par_iter().map(f).collect()
    }
    #[cfg(not(feature = "rayon"))]
    (0..n).map(f).collect()
}

/// A CSR table of `n` rows built in parallel chunks: `row(i, out)` appends
/// row `i`; rows are concatenated in index order, so the result is the same
/// as one sequential pass (and does not depend on the thread count).
fn par_csr<T: Send + Sync + Copy>(
    n: usize,
    row: impl Fn(usize, &mut Vec<T>) + Sync + Send,
) -> (Vec<u32>, Vec<T>) {
    const CHUNK: usize = 1024;
    let chunks: Vec<usize> = (0..n.div_ceil(CHUNK)).collect();
    let parts: Vec<(Vec<u32>, Vec<T>)> = super::par_map(&chunks, |&c| {
        let (a, b) = (c * CHUNK, ((c + 1) * CHUNK).min(n));
        let mut lens = Vec::with_capacity(b - a);
        let mut data = Vec::new();
        for i in a..b {
            let before = data.len();
            row(i, &mut data);
            lens.push((data.len() - before) as u32);
        }
        (lens, data)
    });
    let total: usize = parts.iter().map(|p| p.1.len()).sum();
    let mut start = Vec::with_capacity(n + 1);
    start.push(0u32);
    let mut data = Vec::with_capacity(total);
    for (lens, d) in parts {
        for l in lens {
            let s = *start.last().expect("non-empty");
            start.push(s + l);
        }
        data.extend_from_slice(&d);
    }
    (start, data)
}

/// The face flood spends most of its time pushing and popping keys
/// near 0..2. Partition that range into small heaps, with the end heaps
/// also holding the tails. The mask finds the first nonempty heap even
/// when adding a shared edge drives the next key below the previous one.
/// Each heap still compares full keys, so no priorities are rounded.
struct FloodQueue {
    heaps: Vec<BinaryHeap<Item>>,
    occupied: u64,
}

impl FloodQueue {
    fn new(bucketed: bool) -> Self {
        Self {
            heaps: vec![BinaryHeap::new(); if bucketed { 64 } else { 1 }],
            occupied: 0,
        }
    }

    fn push(&mut self, key: f64, face: u32, chart: u32, dist: f64) {
        // Saturating cast puts negative values in the first bucket.
        // Positive NaNs sort after +infinity under total_cmp.
        let i = if key.is_nan() && key.is_sign_positive() {
            self.heaps.len() - 1
        } else {
            ((key * 32.0) as usize).min(self.heaps.len() - 1)
        };
        self.occupied |= 1 << i;
        self.heaps[i].push(Item::new(key, face, chart, dist));
    }

    fn pop(&mut self) -> Option<Item> {
        let i = self.occupied.trailing_zeros() as usize;
        let heap = self.heaps.get_mut(i)?;
        let item = heap.pop();
        if heap.is_empty() {
            self.occupied &= self.occupied - 1;
        }
        item
    }

    fn tied(&self, item: Item) -> bool {
        self.heaps
            .get(self.occupied.trailing_zeros() as usize)
            .and_then(BinaryHeap::peek)
            == Some(&item)
    }
}

/// Lloyd growth queue item (smallest key first, then smallest face, then
/// smallest chart). The order is kept in one integer, `ord`.
#[derive(Clone, Copy)]
struct Item {
    /// `(total-order bits of key, face, chart)`, compared as one integer:
    /// the same order as `f64::total_cmp` on the key, then face, then chart.
    ord: u128,
    dist: f64,
}
impl Item {
    #[inline]
    fn new(key: f64, face: u32, chart: u32, dist: f64) -> Item {
        let b = key.to_bits();
        // Monotone map of f64::total_cmp order onto u64.
        let k = if b >> 63 == 1 { !b } else { b | (1 << 63) };
        Item {
            ord: (k as u128) << 64 | (face as u128) << 32 | chart as u128,
            dist,
        }
    }
    #[inline]
    fn face(&self) -> u32 {
        (self.ord >> 32) as u32
    }
    #[inline]
    fn chart(&self) -> u32 {
        self.ord as u32
    }
}
impl PartialEq for Item {
    fn eq(&self, o: &Self) -> bool {
        self.ord == o.ord
    }
}
impl Eq for Item {}
impl PartialOrd for Item {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Item {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        o.ord.cmp(&self.ord)
    }
}

/// Charts = connected components over non-cut edges.
pub(crate) fn seam_charts(ctx: &mut Ctx) -> Vec<Vec<FaceId>> {
    let m = ctx.mesh;
    let mut charts = Vec::new();
    let mut seen = vec![false; m.face_slots()];
    for f0 in m.faces() {
        if seen[f0.index()] {
            continue;
        }
        let l = ctx.fresh_label();
        let mut comp = vec![f0];
        seen[f0.index()] = true;
        let mut i = 0;
        while i < comp.len() {
            let f = comp[i];
            i += 1;
            ctx.label[f.index()] = l;
            for h in m.face_halfedges(f) {
                if ctx.cut[h.edge().index()] {
                    continue;
                }
                if let Some(g) = m.face(h.twin()) {
                    if !seen[g.index()] {
                        seen[g.index()] = true;
                        comp.push(g);
                    }
                }
            }
        }
        charts.push(comp);
    }
    charts
}

#[cfg(test)]
mod region_tests {
    #[test]
    fn flood_priorities_match_single_heap() {
        let mut q = FloodQueue::new(true);
        let mut reference = BinaryHeap::new();
        let keys = [
            1.5,
            0.0,
            -0.0,
            0.03125,
            -2.0,
            10.0,
            f64::INFINITY,
            f64::NAN,
            -f64::NAN,
        ];
        for i in 0..256 {
            let key = keys[i % keys.len()];
            q.push(key, i as u32, 0, 0.0);
            reference.push(Item::new(key, i as u32, 0, 0.0));
            if i % 3 == 0 {
                assert!(q.pop() == reference.pop());
            }
        }
        while let Some(item) = reference.pop() {
            assert!(q.pop() == Some(item));
        }
        assert!(q.pop().is_none());
        q.push(0.75, 1, 2, 3.0);
        q.push(0.75, 1, 2, 4.0);
        let first = q.pop().unwrap();
        assert!(q.tied(first));
    }

    use super::*;
    use crate::mesh::Mesh;

    /// Region-split diagnostics for `mesh`: charts with and without the
    /// split, the region-border edges, and how many of them the split
    /// turns into extra chart seams (with the charts they touch).
    fn border_stats(name: &str, mesh: &Mesh) -> String {
        let tol = libm::sin(12f64.to_radians());
        let nf = mesh.num_faces();
        let nr = patch::region_count(nf);
        let run = |r: Option<usize>| {
            let mut ctx = Ctx::new(mesh);
            let g = face_geometry(&ctx);
            auto_charts_in(&mut ctx, &g, tol, true, r);
            ctx.label.clone()
        };
        let (with, without) = (run(None), run(Some(1)));
        let ctx = Ctx::new(mesh);
        let g = face_geometry(&ctx);
        let t = Tables::new(&ctx, &g, limits(tol));
        let seg = Seg::new(&ctx, &g, limits(tol), &t);
        let k = patch::patch_size(nf);
        let mut region = vec![u32::MAX; mesh.face_slots()];
        if k > 1 && nr > 1 {
            let pt = patch::Patches::build(&seg, &seg.seed_order(), k);
            for (r, ids) in pt.regions(nr).iter().enumerate() {
                for &p in ids {
                    for &f in pt.faces_of(p as usize) {
                        region[f as usize] = r as u32;
                    }
                }
            }
        }
        let (mut border, mut cut_with, mut cut_without, mut extra) = (0, 0, 0, 0);
        let mut touched = std::collections::BTreeSet::new();
        for f in mesh.faces() {
            let f = f.index();
            for &(x, _) in seg.nbrs(f) {
                let x = x as usize;
                if x <= f || region[f] == region[x] {
                    continue;
                }
                border += 1;
                let cw = with[f] != with[x];
                let co = without[f] != without[x];
                cut_with += cw as usize;
                cut_without += co as usize;
                if cw && !co {
                    extra += 1;
                    touched.insert(with[f]);
                    touched.insert(with[x]);
                }
            }
        }
        let count = |l: &[u32]| {
            let mut v: Vec<u32> = l.iter().copied().filter(|&x| x != u32::MAX).collect();
            v.sort_unstable();
            v.dedup();
            v.len()
        };
        format!(
            "REGIONS {name} faces {nf} regions {nr} charts_split {} charts_whole {} \
             border_edges {border} cut_split {cut_with} cut_whole {cut_without} \
             extra_seam_edges {extra} charts_cut_by_border {}",
            count(&with),
            count(&without),
            touched.len()
        )
    }

    /// A cone of `segs` x `rings` quads (plus the apex fan) and radius 1
    /// at `(x, 0, 0)`, open at the base: its apex is over the vertex limit
    /// when the cone is low (defect 2 pi (1 - sin a)).
    fn cone_parts(
        x: f32,
        height: f32,
        segs: u32,
        rings: u32,
        pos: &mut Vec<[f32; 3]>,
        faces: &mut Vec<Vec<u32>>,
    ) {
        let apex = pos.len() as u32;
        pos.push([x, height, 0.0]);
        let first = pos.len() as u32;
        for r in 1..=rings {
            let t = r as f32 / rings as f32;
            for s in 0..segs {
                let a = s as f32 / segs as f32 * std::f32::consts::TAU;
                pos.push([x + t * libm::cosf(a), height * (1.0 - t), t * libm::sinf(a)]);
            }
        }
        let at = |r: u32, s: u32| first + (r - 1) * segs + s % segs;
        for s in 0..segs {
            faces.push(vec![apex, at(1, s + 1), at(1, s)]);
        }
        for r in 1..rings {
            for s in 0..segs {
                faces.push(vec![at(r, s), at(r, s + 1), at(r + 1, s + 1), at(r + 1, s)]);
            }
        }
    }

    fn mesh_of(pos: &[[f32; 3]], faces: &[Vec<u32>]) -> Mesh {
        let f: Vec<&[u32]> = faces.iter().map(|f| f.as_slice()).collect();
        Mesh::from_polygons(pos, &f).unwrap()
    }

    /// Low cones (apex defect about 0.9 rad, over the 0.35 limit), wider
    /// than high, so the bisection cuts through the apex.
    fn cone(height: f32, segs: u32, rings: u32) -> Mesh {
        let (mut pos, mut faces) = (Vec::new(), Vec::new());
        cone_parts(0.0, height, segs, rings, &mut pos, &mut faces);
        mesh_of(&pos, &faces)
    }

    /// Three disjoint low cones in a row (one mesh, three components).
    fn three_cones(segs: u32, rings: u32) -> Mesh {
        let (mut pos, mut faces) = (Vec::new(), Vec::new());
        for i in 0..3 {
            cone_parts(3.0 * i as f32, 0.6, segs, rings, &mut pos, &mut faces);
        }
        mesh_of(&pos, &faces)
    }

    /// Runs the automatic charts with `regions` forced and checks: every
    /// live face labelled, every chart edge-connected, and no vertex over
    /// its defect limit (off the cuts) with all its faces in one chart.
    fn check_invariants(name: &str, mesh: &Mesh, regions: usize) {
        check_invariants_lim(name, mesh, regions, limits(libm::sin(12f64.to_radians())))
    }

    /// [`check_invariants`] with the limits given.
    fn check_invariants_lim(name: &str, mesh: &Mesh, regions: usize, lim: Limits) {
        let mut ctx = Ctx::new(mesh);
        let g = face_geometry(&ctx);
        assert!(mesh.num_faces() >= 2048, "{name}: patch path");
        let charts = auto_charts_lim(&mut ctx, &g, lim, true, Some(regions));
        let t = Tables::new(&ctx, &g, lim);
        let seg = Seg::new(&ctx, &g, lim, &t);
        for f in mesh.faces() {
            assert_ne!(
                ctx.label[f.index()],
                u32::MAX,
                "{name} r{regions}: face {} unlabelled",
                f.index()
            );
        }
        for (i, c) in charts.iter().enumerate() {
            assert!(!c.is_empty(), "{name} r{regions}: chart {i} empty");
            let l = ctx.label[c[0].index()];
            let mut seen = std::collections::HashSet::from([c[0].index()]);
            let mut stack = vec![c[0].index()];
            while let Some(f) = stack.pop() {
                for &(o, _) in seg.nbrs(f) {
                    let o = o as usize;
                    if ctx.label[o] == l && seen.insert(o) {
                        stack.push(o);
                    }
                }
            }
            assert_eq!(
                seen.len(),
                c.len(),
                "{name} r{regions}: chart {i} not connected"
            );
        }
        for v in mesh.vertices() {
            let v = v.index();
            let vf = seg.vert_faces(v);
            if vf.is_empty() || seg.on_cut[v] || g.defect[v].abs() <= seg.vlimit(v) {
                continue;
            }
            let l = ctx.label[vf[0] as usize];
            assert!(
                vf.iter().any(|&f| ctx.label[f as usize] != l),
                "{name} r{regions}: over-limit vertex {v} (defect {:.3}) inside chart {l}",
                g.defect[v]
            );
        }
    }

    /// Chart invariants on low cones (apex defect 0.37 and 0.9 rad, limit
    /// 0.35) with 1 (the whole mesh), 2, 4 and 8 regions. This passes with or
    /// without the border repair in `lloyd_patches_split`; the case that
    /// guards the repair is `low_vertex_limit_holds_across_regions`.
    #[test]
    fn over_limit_vertex_stays_on_a_chart_border_across_regions() {
        for h in [0.36f32, 0.6] {
            let m = cone(h, 64, 40);
            for r in [1, 2, 4, 8] {
                check_invariants(&format!("cone h{h}"), &m, r);
            }
        }
    }

    /// The same with a vertex limit low enough that many vertices of a
    /// smooth mesh are over it (sphere 64x32: defects about 0.006 rad), so
    /// region borders cross many of them. Without the border repair in
    /// `lloyd_patches_split` this failed with 2, 4 and 8 regions (e.g.
    /// "torus r2: over-limit vertex 518 (defect 0.007) inside chart 106"),
    /// never with one.
    #[test]
    fn low_vertex_limit_holds_across_regions() {
        let mut lim = limits(libm::sin(12f64.to_radians()));
        for vd in [0.004, 0.006, 0.008] {
            lim.vertex_defect = vd;
            for (name, m) in [
                ("sphere", Mesh::uv_sphere(1.0, 64, 32)),
                ("torus", Mesh::torus(0.5, 0.15, 64, 32)),
            ] {
                for r in [1, 2, 4, 8] {
                    check_invariants_lim(&format!("{name} vd{vd}"), &m, r, lim);
                }
            }
        }
    }

    /// Faces labelled, charts connected, vertex limits kept, with forced
    /// regions on small meshes, a multi-component one included.
    #[test]
    fn forced_regions_keep_the_chart_invariants() {
        let cases: Vec<(&str, Mesh)> = vec![
            ("three_cones", three_cones(32, 24)),
            ("sphere", Mesh::uv_sphere(1.0, 64, 32)),
            ("torus", Mesh::torus(0.5, 0.15, 64, 32)),
        ];
        for (name, m) in &cases {
            for r in [1, 2, 4, 8] {
                check_invariants(name, m, r);
            }
        }
    }

    #[test]
    fn small_meshes_take_one_region() {
        assert_eq!(patch::region_count(16_383), 1);
        assert_eq!(patch::region_count(16_384), 2);
        assert_eq!(patch::region_count(32_768), 4);
        assert_eq!(patch::region_count(65_536), 8);
        assert_eq!(patch::region_count(10_000_000), 8);
    }

    /// Prints [`border_stats`] for the 256x128 sphere and every OBJ in
    /// `MESHFORGE_REGION_OBJS` (colon-separated).
    #[test]
    #[ignore]
    fn region_border_report() {
        let m = Mesh::uv_sphere(1.0, 256, 128);
        println!("{}", border_stats("uv_sphere_256x128", &m));
        if let Ok(list) = std::env::var("MESHFORGE_REGION_OBJS") {
            for p in list.split(':').filter(|p| !p.is_empty()) {
                let m = crate::io::obj::import_obj(&std::fs::read(p).unwrap()).unwrap();
                println!("{}", border_stats(p, &m));
            }
        }
    }
}
