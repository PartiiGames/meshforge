//! Face-level Lloyd rounds split by region (`UvQuality::High` on large
//! meshes): the same flood as [`Seg::lloyd`], but every chart is seeded in
//! each region it covers and the regions flood in parallel, each on its own
//! faces only. The pieces are then joined: each chart keeps the piece that
//! holds its main seed (its deepest face over all regions), and one global
//! flood continues from every labelled face, so charts still cross region
//! borders. The regions, seeds and proxies depend only on the mesh, never
//! on the thread count.

use super::{Item, Seg, Stats, NOLABEL};
use crate::uv::geom::*;
use std::collections::BinaryHeap;

struct Proxy {
    fit: (f64, V3, f64),
    mn: V3,
    radius: f64,
}

impl Seg<'_, '_> {
    /// Region of every face slot: recursive coordinate bisection of the
    /// live faces' centroids into `nr` (a power of two) parts, each cut
    /// across the widest axis of its centroids' box at the median face,
    /// ties on face id.
    pub(super) fn face_regions(&self, nr: usize) -> Vec<u32> {
        let mut parts: Vec<Vec<u32>> = vec![self.ctx.mesh.faces().map(|f| f.raw()).collect()];
        let cent = &self.centroid;
        while parts.len() < nr {
            let mut next = Vec::with_capacity(2 * parts.len());
            for mut p in parts {
                if p.len() < 2 {
                    next.push(p);
                    continue;
                }
                let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                for &f in &p {
                    let c = cent[f as usize];
                    for k in 0..3 {
                        lo[k] = lo[k].min(c[k]);
                        hi[k] = hi[k].max(c[k]);
                    }
                }
                let mut ax = 0;
                for k in 1..3 {
                    if hi[k] - lo[k] > hi[ax] - lo[ax] {
                        ax = k;
                    }
                }
                p.sort_unstable_by(|&a, &b| {
                    cent[a as usize][ax]
                        .total_cmp(&cent[b as usize][ax])
                        .then(a.cmp(&b))
                });
                let b = p.split_off(p.len() / 2);
                next.push(p);
                next.push(b);
            }
            parts = next;
        }
        let mut of = vec![0u32; self.label.len()];
        for (r, p) in parts.iter().enumerate() {
            for &f in p {
                of[f as usize] = r as u32;
            }
        }
        of
    }

    /// Over-limit vertices with faces in two or more regions (the region
    /// floods cannot see all of their faces).
    pub(super) fn risky_vertices(&self, region_of: &[u32]) -> Vec<u32> {
        self.ctx
            .mesh
            .vertices()
            .map(|v| v.index())
            .filter(|&v| {
                let vf = self.vert_faces(v);
                !vf.is_empty()
                    && self.g.defect[v].abs() > self.vlimit(v)
                    && vf
                        .iter()
                        .any(|&f| region_of[f as usize] != region_of[vf[0] as usize])
            })
            .map(|v| v as u32)
            .collect()
    }

    /// One Lloyd round with the flood split by region (see the module).
    pub(super) fn lloyd_split(&mut self, region_of: &[u32], nr: usize, risky: &[u32]) {
        let nf = self.label.len();
        let total: f64 = self.stats.iter().map(|s| s.a).sum();
        let depth = self.lloyd_depth();
        // Seeds per (chart, region): the deepest face, smallest id on ties.
        let nc = self.charts.len();
        let mut best: Vec<Option<usize>> = vec![None; nc * nr];
        for (c, faces) in self.charts.iter().enumerate() {
            for f in faces {
                let f = f.index();
                let b = &mut best[c * nr + region_of[f] as usize];
                if b.is_none_or(|x| depth[f] > depth[x] || (depth[f] == depth[x] && f < x)) {
                    *b = Some(f);
                }
            }
        }
        let mut proxies: Vec<Proxy> = Vec::new();
        // (proxy, face, region)
        let mut seeds: Vec<(u32, u32, u32)> = Vec::new();
        for (c, faces) in self.charts.iter().enumerate() {
            let st = &self.stats[c];
            if faces.is_empty() || (faces.len() <= 2 || st.a < 2e-4 * total) {
                continue;
            }
            let id = proxies.len() as u32;
            for (r, b) in best[c * nr..(c + 1) * nr].iter().enumerate() {
                if let Some(f) = b {
                    seeds.push((id, *f as u32, r as u32));
                }
            }
            proxies.push(Proxy {
                fit: st.fit(),
                mn: norm3(st.m),
                radius: (st.a / std::f64::consts::PI).sqrt().max(1e-12),
            });
        }
        let mut seed_of = vec![NOLABEL; nf];
        for &(c, f, _) in &seeds {
            seed_of[f as usize] = c;
        }
        // The region floods, in parallel; each sees only its own faces.
        let (ctx, g, lim, t) = (self.ctx, self.g, self.lim, self.t);
        let jobs: Vec<u32> = (0..nr as u32).collect();
        let outs = crate::uv::par_map_each(&jobs, |&r| {
            let mut rs = Seg::new(ctx, g, lim, t);
            let mut dist = vec![0.0; nf];
            let mut heap: BinaryHeap<Item> = BinaryHeap::new();
            for &(c, f, sr) in &seeds {
                if sr == r {
                    heap.push(Item::new(0.0, f, c, 0.0));
                }
            }
            rs.lloyd_split_run(&proxies, &seed_of, heap, Some((region_of, r)), &mut dist);
            (rs.label, dist)
        });
        let mut dist = vec![0.0; nf];
        self.label.iter_mut().for_each(|l| *l = NOLABEL);
        for (r, (lab, d)) in outs.into_iter().enumerate() {
            for f in 0..nf {
                if region_of[f] == r as u32 && lab[f] != NOLABEL {
                    self.label[f] = lab[f];
                    dist[f] = d[f];
                }
            }
        }
        // An over-limit vertex on a region border may now be inside one
        // chart (each region checked the limit with the others unlabelled):
        // unlabel its faces outside the lowest region around it; the global
        // flood below decides them.
        for &v in risky {
            let vf = self.vert_faces(v as usize).to_vec();
            let c = self.label[vf[0] as usize];
            if c == NOLABEL || vf.iter().any(|&f| self.label[f as usize] != c) {
                continue;
            }
            let r0 = vf.iter().map(|&f| region_of[f as usize]).min().unwrap_or(0);
            for &f in &vf {
                if region_of[f as usize] != r0 {
                    self.label[f as usize] = NOLABEL;
                }
            }
        }
        // Each chart keeps the connected piece holding its main seed.
        let mut main_seed: Vec<Option<(u32, u32)>> = vec![None; proxies.len()];
        for &(c, f, _) in &seeds {
            let d = depth[f as usize];
            let b = &mut main_seed[c as usize];
            if b.is_none_or(|(bd, bf)| d > bd || (d == bd && f < bf)) {
                *b = Some((d, f));
            }
        }
        let mut keep = vec![false; nf];
        let mut stack = Vec::new();
        for (c, ms) in main_seed.iter().enumerate() {
            let Some((_, f0)) = *ms else { continue };
            // Taken by another chart: chart `c` keeps nothing here (its
            // empty list is dropped by `auto_charts`).
            if self.label[f0 as usize] != c as u32 {
                continue;
            }
            keep[f0 as usize] = true;
            stack.push(f0 as usize);
            while let Some(f) = stack.pop() {
                for &(o, _) in self.nbrs(f) {
                    let o = o as usize;
                    if !keep[o] && self.label[o] == c as u32 {
                        keep[o] = true;
                        stack.push(o);
                    }
                }
            }
        }
        for f in 0..nf {
            if self.label[f] != NOLABEL && !keep[f] {
                self.label[f] = NOLABEL;
            }
        }
        // Continue over the whole mesh from every labelled face.
        let mut heap: BinaryHeap<Item> = BinaryHeap::new();
        for f in 0..nf {
            let c = self.label[f];
            if c != NOLABEL {
                self.lloyd_split_push(&proxies[c as usize], c, f, dist[f], None, &mut heap);
            }
        }
        let none = vec![NOLABEL; nf];
        self.lloyd_split_run(&proxies, &none, heap, None, &mut dist);
        // Rebuild the chart lists, stats and curvature.
        let np = proxies.len();
        self.charts = vec![Vec::new(); np];
        self.curvs = vec![0.0; np];
        for f in self.ctx.mesh.faces() {
            let l = self.label[f.index()];
            if l != NOLABEL {
                self.charts[l as usize].push(f);
            }
        }
        self.stats = crate::uv::par_map(&self.charts, |faces| {
            let mut st = Stats::default();
            for f in faces {
                st.add(self.g.normal[f.index()], self.area(f.index()));
            }
            st
        });
        self.recompute_curvature();
    }

    fn lloyd_split_run(
        &mut self,
        proxies: &[Proxy],
        seed_of: &[u32],
        mut heap: BinaryHeap<Item>,
        mask: Option<(&[u32], u32)>,
        dist: &mut [f64],
    ) {
        let lim = self.lim;
        while let Some(it) = heap.pop() {
            let f = it.face() as usize;
            if self.label[f] != NOLABEL {
                continue;
            }
            let chart = it.chart();
            let p = &proxies[chart as usize];
            if seed_of[f] != chart {
                let n = self.g.normal[f];
                if self.dev(f, &p.fit) > lim.face_tol
                    || dot3(n, p.mn) < lim.cone_cos
                    || !self.can_add(f, chart)
                {
                    continue;
                }
            }
            self.label[f] = chart;
            dist[f] = it.dist;
            self.lloyd_split_push(p, chart, f, it.dist, mask, &mut heap);
        }
    }

    fn lloyd_split_push(
        &self,
        p: &Proxy,
        chart: u32,
        f: usize,
        df: f64,
        mask: Option<(&[u32], u32)>,
        heap: &mut BinaryHeap<Item>,
    ) {
        let lim = self.lim;
        let bw = 1.0;
        for &(o, _) in self.nbrs(f) {
            let o = o as usize;
            if self.label[o] != NOLABEL || mask.is_some_and(|(of, r)| of[o] != r) {
                continue;
            }
            let d = df + len3(sub3(self.centroid[o], self.centroid[f]));
            let shared: f64 = self
                .nbrs(o)
                .iter()
                .filter(|(x, _)| self.label[*x as usize] == chart)
                .map(|x| x.1)
                .sum();
            let key = d / p.radius
                + self.dev(o, &p.fit) / lim.tol.max(1e-6)
                + bw * (1.0 - 2.0 * shared / self.perim[o]);
            heap.push(Item::new(key, o as u32, chart, d));
        }
    }
}
