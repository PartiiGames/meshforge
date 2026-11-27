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
    let mut normal = vec![[0.0; 3]; n];
    let mut area = vec![0.0; n];
    for f in m.faces() {
        let mut s = [0.0; 3];
        for t in ctx.face_tris(f) {
            let p = t.map(|h| v3(m.position(m.from_vertex(h))));
            s = add3(s, cross3(sub3(p[1], p[0]), sub3(p[2], p[0])));
        }
        area[f.index()] = 0.5 * len3(s);
        normal[f.index()] = norm3(s);
    }
    let nv = m.vertex_slots();
    let mut defect = vec![0.0; nv];
    let mut sharp = vec![false; nv];
    let cos30 = 60f64.to_radians().cos();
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
    for v in m.vertices() {
        let mut sum = 0.0;
        let mut boundary = false;
        for h in m.vertex_outgoing(v) {
            if m.face(h).is_none() {
                boundary = true;
                continue;
            }
            // Corner angle at v in face(h): between h and prev(h) reversed.
            let p = v3(m.position(v));
            let a = sub3(v3(m.position(m.to_vertex(h))), p);
            let b = sub3(v3(m.position(m.from_vertex(m.prev(h)))), p);
            sum += len3(cross3(a, b)).atan2(dot3(a, b));
        }
        if !boundary {
            defect[v.index()] = 2.0 * std::f64::consts::PI - sum;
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

/// Segmentation state.
struct Seg<'c, 'a> {
    ctx: &'c Ctx<'a>,
    g: &'c FaceGeom,
    lim: Limits,
    /// Non-cut face adjacency (CSR): neighbour face and shared edge length.
    adj_start: Vec<u32>,
    adj: Vec<(u32, f64)>,
    perim: Vec<f64>,
    centroid: Vec<V3>,
    on_cut: Vec<bool>,
    label: Vec<u32>,
    charts: Vec<Vec<FaceId>>,
    stats: Vec<Stats>,
    curvs: Vec<f64>,
}

const NOLABEL: u32 = u32::MAX;

const SHARP_DEFECT: f64 = 0.02;

/// Labels every live face with a chart id (in `ctx.label`); returns the
/// charts' face lists.
pub(crate) fn auto_charts(ctx: &mut Ctx, g: &FaceGeom, tol: f64) -> Vec<Vec<FaceId>> {
    let lim = Limits {
        tol,
        face_tol: 2.5 * tol,
        cone_cos: 75f64.to_radians().cos(),
        vertex_defect: 0.35,
        chart_curvature: 2.0,
    };
    let charts = {
        let mut seg = Seg::new(ctx, g, lim);
        let order = seg.seed_order();
        seg.grow_greedy(&order);
        for _ in 0..4 {
            seg.lloyd();
            seg.grow_greedy(&order);
        }
        seg.merge();
        seg.smooth();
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
    fn new(ctx: &'c Ctx<'a>, g: &'c FaceGeom, lim: Limits) -> Self {
        let m = ctx.mesh;
        let nf = m.face_slots();
        let pos = |v: crate::VertId| v3(m.position(v));
        let mut adj_start = vec![0u32; nf + 1];
        let mut adj = Vec::new();
        let mut perim = vec![1.0; nf];
        let mut centroid = vec![[0.0; 3]; nf];
        for fi in 0..nf {
            let f = FaceId::new(fi as u32);
            if m.is_face_alive(f) {
                let mut p = 0.0;
                let mut c = [0.0; 3];
                let mut k = 0.0;
                for h in m.face_halfedges(f) {
                    let a = pos(m.from_vertex(h));
                    let l = len3(sub3(a, pos(m.to_vertex(h))));
                    p += l;
                    c = add3(c, a);
                    k += 1.0;
                    if !ctx.cut[h.edge().index()] {
                        if let Some(o) = m.face(h.twin()) {
                            adj.push((o.raw(), l));
                        }
                    }
                }
                perim[fi] = p.max(1e-300);
                centroid[fi] = scale3(c, 1.0 / k);
            }
            adj_start[fi + 1] = adj.len() as u32;
        }
        let mut on_cut = vec![false; m.vertex_slots()];
        for e in m.edges() {
            if ctx.cut[e.index()] {
                let (a, b) = m.edge_vertices(e);
                on_cut[a.index()] = true;
                on_cut[b.index()] = true;
            }
        }
        Seg {
            ctx,
            g,
            lim,
            adj_start,
            adj,
            perim,
            centroid,
            on_cut,
            label: vec![NOLABEL; nf],
            charts: Vec::new(),
            stats: Vec::new(),
            curvs: Vec::new(),
        }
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
        let mut order: Vec<(f64, u32)> = m
            .faces()
            .map(|f| {
                let n = self.g.normal[f.index()];
                let flat = self
                    .nbrs(f.index())
                    .iter()
                    .map(|&(o, _)| dot3(n, self.g.normal[o as usize]))
                    .fold(1.0f64, f64::min);
                (-flat, f.raw())
            })
            .collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        order.into_iter().map(|x| x.1).collect()
    }

    /// True if adding `f` to chart `c` would make a vertex with a large
    /// angle defect interior to `c`; also returns the curvature made interior.
    fn interior_gain(&self, f: usize, c: u32) -> Option<f64> {
        let m = self.ctx.mesh;
        let mut k = 0.0;
        for v in m.face_vertices(FaceId::new(f as u32)) {
            let vi = v.index();
            if self.on_cut[vi] {
                continue;
            }
            if m.vertex_faces(v)
                .all(|x| x.index() == f || self.label[x.index()] == c)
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
                let deg = self.ctx.mesh.face_degree(f);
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
        self.label.iter_mut().for_each(|l| *l = NOLABEL);
        let bw = 1.0;
        let mut heap: BinaryHeap<Item> = BinaryHeap::new();
        for (c, p) in proxies.iter().enumerate() {
            heap.push(Item {
                key: 0.0,
                face: p.seed as u32,
                chart: c as u32,
                dist: 0.0,
            });
        }
        while let Some(it) = heap.pop() {
            let f = it.face as usize;
            if self.label[f] != NOLABEL {
                continue;
            }
            let p = &proxies[it.chart as usize];
            if f != p.seed {
                let n = self.g.normal[f];
                if self.dev(f, &p.fit) > lim.face_tol
                    || dot3(n, p.mn) < lim.cone_cos
                    || self.interior_gain(f, it.chart).is_none()
                {
                    continue;
                }
            }
            self.label[f] = it.chart;
            for &(o, _) in self.nbrs(f) {
                let o = o as usize;
                if self.label[o] != NOLABEL {
                    continue;
                }
                let d = it.dist + len3(sub3(self.centroid[o], self.centroid[f]));
                let shared: f64 = self
                    .nbrs(o)
                    .iter()
                    .filter(|(x, _)| self.label[*x as usize] == it.chart)
                    .map(|x| x.1)
                    .sum();
                let key = d / p.radius
                    + self.dev(o, &p.fit) / lim.tol.max(1e-6)
                    + bw * (1.0 - 2.0 * shared / self.perim[o]);
                heap.push(Item {
                    key,
                    face: o as u32,
                    chart: it.chart,
                    dist: d,
                });
            }
        }
        // Rebuild the chart lists, stats and curvature.
        let nc = proxies.len();
        self.charts = vec![Vec::new(); nc];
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
            for f in m.vertex_faces(v) {
                let lf = self.label[f.index()];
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
    fn merge(&mut self) {
        let m = self.ctx.mesh;
        let total: f64 = self.stats.iter().map(|s| s.a).sum();
        for _round in 0..16 {
            let mut map: std::collections::HashMap<(u32, u32), f64> =
                std::collections::HashMap::new();
            for f in m.faces() {
                let la = self.label[f.index()];
                for &(o, l) in self.nbrs(f.index()) {
                    let lb = self.label[o as usize];
                    if la < lb {
                        *map.entry((la, lb)).or_default() += l;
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
                let Some((st, k)) = self.can_merge(a, b, relax, enclosed) else {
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

    fn can_merge(&self, a: usize, b: usize, relax: bool, enclosed: bool) -> Option<(Stats, f64)> {
        let m = self.ctx.mesh;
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
        let mut verts: Vec<u32> = self.charts[small]
            .iter()
            .flat_map(|&f| m.face_vertices(f).map(|v| v.raw()))
            .collect();
        verts.sort_unstable();
        verts.dedup();
        let mut k = self.curvs[a] + self.curvs[b];
        for v in verts {
            let vi = v as usize;
            if self.on_cut[vi] {
                continue;
            }
            let (mut in_a, mut in_b, mut other) = (false, false, false);
            for f in m.vertex_faces(crate::VertId::new(v)) {
                let l = self.label[f.index()];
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
    fn smooth(&mut self) {
        let m = self.ctx.mesh;
        let lim = self.lim;
        let mut fits: Vec<(f64, V3, f64)> = self.stats.iter().map(|s| s.fit()).collect();
        for _pass in 0..8 {
            let mut moved = 0;
            for f in m.faces() {
                let fi = f.index();
                let a = self.label[fi];
                if self.charts[a as usize].len() <= 1 {
                    continue;
                }
                let mut own_edges = 0;
                let mut own_len = 0.0;
                let mut other: Vec<(u32, f64)> = Vec::new();
                for &(o, l) in self.nbrs(fi) {
                    let b = self.label[o as usize];
                    if b == a {
                        own_edges += 1;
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
                if self.dev(fi, &fits[b as usize]) > lim.face_tol
                    || self.interior_gain(fi, b).is_none()
                {
                    continue;
                }
                let mut sb = self.stats[b as usize];
                sb.add(n, self.area(fi));
                let nfit = sb.fit();
                if nfit.0 > 1.2 * lim.tol || dot3(n, norm3(sb.m)) < lim.cone_cos {
                    continue;
                }
                self.label[fi] = b;
                self.charts[a as usize].retain(|&x| x != f);
                self.charts[b as usize].push(f);
                let mut sa = Stats::default();
                for &x in &self.charts[a as usize] {
                    sa.add(self.g.normal[x.index()], self.area(x.index()));
                }
                self.stats[a as usize] = sa;
                fits[a as usize] = sa.fit();
                self.stats[b as usize] = sb;
                fits[b as usize] = nfit;
                moved += 1;
            }
            if moved == 0 {
                break;
            }
        }
    }
}

/// Lloyd growth queue item (smallest key first).
#[derive(Clone, Copy, PartialEq)]
struct Item {
    key: f64,
    face: u32,
    chart: u32,
    dist: f64,
}
impl Eq for Item {}
impl PartialOrd for Item {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Item {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        o.key
            .total_cmp(&self.key)
            .then_with(|| o.face.cmp(&self.face))
            .then_with(|| o.chart.cmp(&self.chart))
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
