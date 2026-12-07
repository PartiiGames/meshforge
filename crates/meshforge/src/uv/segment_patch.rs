//! Coarse segmentation for large meshes (from [`PATCH_MIN_FACES`] faces):
//! the greedy growth and the Lloyd rounds of [`Seg`] run on *patches*
//! (small groups of adjacent faces with nearly the same normal) instead of
//! single faces; the merge then reads chart borders off the patch graph and
//! the face-level smoothing finishes the charts.
//!
//! Every acceptance test of the face version is kept, checked on the
//! patch's faces: the chart's developable fit (exact, the normal statistics
//! are sums), each face's deviation from the proxy and its angle to the
//! mean normal, and the angle defect of every vertex the patch would make
//! chart-interior (patches never enclose a vertex over its defect limit, so
//! they never make one interior on their own). Only the growth order is
//! coarser: one priority-queue step per patch instead of per face.
//!
//! Everything is sequential and in a fixed order, so the result does not
//! depend on the thread count.

use super::{Item, Seg, Stats, NOLABEL};
use crate::handles::FaceId;
use crate::uv::chart::HeapItem;
use crate::uv::geom::*;
use std::collections::BinaryHeap;

/// Faces per patch for a mesh of `faces` live faces: 1 (no patches: the
/// face-level path) below [`PATCH_MIN_FACES`], then `faces / 2048` clamped
/// to 12 ..= 32 (12 below 26,624 faces, then faces / 2048, 32 from 64k).
pub(super) fn patch_size(faces: usize) -> usize {
    if faces < PATCH_MIN_FACES {
        1
    } else {
        (faces / 2048).clamp(12, 32)
    }
}

/// Meshes from this many faces segment on patches (standard quality).
///
/// History: patches started at 4096 faces, with a fixed 5-degree patch
/// angle and 16 to 32 faces per patch. On coarse meshes the 5 degrees were
/// below the angle between neighbouring faces (about 5.6 degrees around a
/// 63 x 64 UV sphere), so patches held about 3 faces and the patch path
/// saved little; below 4096 faces the face-level growth and its four Lloyd
/// rounds were most of the unwrap. With the patch angle scaled to the
/// mesh ([`patch_cos`]) and 12 faces per patch, the patch path is faster
/// from 2048 faces (uv_sphere 63 x 64: segmentation 5.0 -> 2.6 ms on 4
/// threads) and every `uv_quality` input (base, `--set big` and `--set
/// board`) stays no worse than Blender's Smart UV Project (except the known
/// `cylinder_256x96` packing, which improved from 71.8 % to 72.8 %).
const PATCH_MIN_FACES: usize = 2048;

/// Cosine of the smallest patch angle limit (5 degrees). Literals, not
/// `cos()` at run time: libm results may differ in the last bit between
/// targets, and the thresholds must not.
const PATCH_COS: f64 = 0.996_194_698_091_745_5;
/// Cosine of the largest patch angle limit (12 degrees).
const PATCH_COS_MAX_ANGLE: f64 = 0.978_147_600_733_805_7;
/// Cosine of 4 degrees: from this angle between neighbours on, three times
/// it is past the 12-degree cap.
const COS_4_DEG: f64 = 0.997_564_050_259_824_2;

/// Cosine of the patch angle limit of a mesh: three times the angle
/// between neighbouring face normals at the 75th percentile (over the
/// uncut adjacencies), clamped to 5 ..= 12 degrees. A coarse mesh gets
/// patches of several faces in every direction; a fine one keeps the
/// 5-degree patches (`cylinder_256x96`, the 256 x 128 and finer spheres).
/// Computed with the triple-angle formula, so no libm call.
fn patch_cos(seg: &Seg<'_, '_>) -> f64 {
    let mut c: Vec<f64> = Vec::with_capacity(seg.adj.len());
    for f in 0..seg.label.len() {
        let n = seg.g.normal[f];
        c.extend(
            seg.nbrs(f)
                .iter()
                .map(|&(o, _)| dot3(n, seg.g.normal[o as usize])),
        );
    }
    if c.is_empty() {
        return PATCH_COS;
    }
    // The 25th percentile of the cosines is the 75th of the angles.
    let i = c.len() / 4;
    let (_, &mut q, _) = c.select_nth_unstable_by(i, |a, b| a.total_cmp(b));
    if q.is_nan() || q <= COS_4_DEG {
        return PATCH_COS_MAX_ANGLE;
    }
    // cos 3θ = 4 cos³θ - 3 cos θ (θ < 4 degrees here).
    let c3 = 4.0 * q * q * q - 3.0 * q;
    c3.clamp(PATCH_COS_MAX_ANGLE, PATCH_COS)
}

/// The patch graph.
pub(super) struct Patches {
    /// Patch of each face slot (`NOLABEL` for dead faces).
    of: Vec<u32>,
    /// `faces[start[p]..start[p + 1]]`: patch `p`'s faces (growth order).
    start: Vec<u32>,
    faces: Vec<u32>,
    stats: Vec<Stats>,
    /// Area-weighted mean of the face centroids.
    centroid: Vec<V3>,
    /// Boundary length (edges to other patches, cuts and mesh borders).
    perim: Vec<f64>,
    /// Number of face sides on the patch boundary.
    outside: Vec<u32>,
    /// Neighbour patches (CSR): (patch, shared length, shared sides).
    adj_start: Vec<u32>,
    adj: Vec<(u32, f64, u32)>,
    /// Sum of |angle defect| of vertices whose faces are all in the patch
    /// (and that are not on a cut).
    inner_defect: Vec<f64>,
    /// Vertices of the patch with faces outside it, not on a cut (CSR).
    bv_start: Vec<u32>,
    bv: Vec<u32>,
    /// All faces of the patch are `Seg::safe`.
    safe: Vec<bool>,
    /// Unit mean normal of the patch and the largest distance of a face
    /// normal from it: bounds every face's acceptance test at once.
    nrm: Vec<V3>,
    spread: Vec<f64>,
}

impl Patches {
    pub(super) fn len(&self) -> usize {
        self.stats.len()
    }

    /// Adds to `map` the border length between every pair of charts
    /// `(a, b)`, `a < b`, given face labels in which every patch lies in
    /// one chart.
    pub(super) fn chart_borders(
        &self,
        label: &[u32],
        map: &mut std::collections::HashMap<(u32, u32), f64>,
    ) {
        let lab = |p: usize| label[self.faces[self.start[p] as usize] as usize];
        for p in 0..self.len() {
            let la = lab(p);
            for &(q, l, _) in self.nbrs(p) {
                let lb = lab(q as usize);
                if la < lb {
                    *map.entry((la, lb)).or_default() += l;
                }
            }
        }
    }

    fn faces_of(&self, p: usize) -> &[u32] {
        &self.faces[self.start[p] as usize..self.start[p + 1] as usize]
    }

    fn nbrs(&self, p: usize) -> &[(u32, f64, u32)] {
        &self.adj[self.adj_start[p] as usize..self.adj_start[p + 1] as usize]
    }

    fn bverts(&self, p: usize) -> &[u32] {
        &self.bv[self.bv_start[p] as usize..self.bv_start[p + 1] as usize]
    }

    /// Builds patches of at most `k` faces by breadth-first growth from the
    /// faces in `order` (flattest first), over uncut edges, keeping every
    /// face within the patch angle ([`patch_cos`], 5 to 12 degrees) of the
    /// seed's normal.
    pub(super) fn build(seg: &Seg<'_, '_>, order: &[u32], k: usize) -> Patches {
        let nf = seg.label.len();
        let cos_p = patch_cos(seg);
        let mut of = vec![NOLABEL; nf];
        let mut start = vec![0u32];
        let mut faces: Vec<u32> = Vec::with_capacity(nf);
        let mut queue: Vec<u32> = Vec::with_capacity(k);
        for &seed in order {
            if of[seed as usize] != NOLABEL {
                continue;
            }
            let p = (start.len() - 1) as u32;
            let n0 = seg.g.normal[seed as usize];
            let first = faces.len();
            of[seed as usize] = p;
            faces.push(seed);
            queue.clear();
            queue.push(seed);
            let mut qi = 0;
            'grow: while qi < queue.len() {
                let f = queue[qi] as usize;
                qi += 1;
                for &(o, _) in seg.nbrs(f) {
                    if faces.len() - first >= k {
                        break 'grow;
                    }
                    let oi = o as usize;
                    if of[oi] != NOLABEL || dot3(n0, seg.g.normal[oi]) < cos_p {
                        continue;
                    }
                    if !seg.safe[oi] && encloses_unsafe(seg, &of, p, oi) {
                        continue;
                    }
                    of[oi] = p;
                    faces.push(o);
                    queue.push(o);
                }
            }
            start.push(faces.len() as u32);
        }
        let np = start.len() - 1;

        // Per-patch data, each patch on its own, in chunks of patches run
        // in parallel (scratch reused within a chunk) and joined in patch
        // order: the same contents as one sequential pass.
        const CHUNK: usize = 64;
        #[derive(Default)]
        struct Chunk {
            stats: Vec<Stats>,
            centroid: Vec<V3>,
            perim: Vec<f64>,
            outside: Vec<u32>,
            safe: Vec<bool>,
            nrm: Vec<V3>,
            spread: Vec<f64>,
            inner_defect: Vec<f64>,
            adj: Vec<(u32, f64, u32)>,
            adj_len: Vec<u32>,
            bv: Vec<u32>,
            bv_len: Vec<u32>,
        }
        let chunk_ids: Vec<usize> = (0..np.div_ceil(CHUNK)).collect();
        let chunks: Vec<Chunk> = super::super::par_map(&chunk_ids, |&ci| {
            let (p0, p1) = (ci * CHUNK, ((ci + 1) * CHUNK).min(np));
            let mut out = Chunk::default();
            // Scratch: the patch's boundary sides, and its vertices in
            // first-seen order (`seen`: the same, sorted, for the lookups).
            let mut row: Vec<(u32, f64, u32)> = Vec::new();
            let mut verts: Vec<u32> = Vec::new();
            let mut seen: Vec<u32> = Vec::new();
            for p in p0 as u32..p1 as u32 {
                let pf = &faces[start[p as usize] as usize..start[p as usize + 1] as usize];
                let mut st = Stats::default();
                let mut c = [0.0; 3];
                let mut a = 0.0;
                let mut per = 0.0;
                let mut sides = 0u32;
                let mut safe = true;
                row.clear();
                verts.clear();
                seen.clear();
                for &f in pf {
                    let fi = f as usize;
                    let af = seg.area(fi);
                    st.add(seg.g.normal[fi], af);
                    c = add3(c, scale3(seg.centroid[fi], af));
                    a += af;
                    per += seg.perim[fi];
                    safe &= seg.safe[fi];
                    let deg = seg.face_verts(fi).len() as u32;
                    let mut inner_sides = 0u32;
                    for &(o, l) in seg.nbrs(fi) {
                        let q = of[o as usize];
                        if q == p {
                            per -= l;
                            inner_sides += 1;
                        } else {
                            row.push((q, l, 1));
                        }
                    }
                    sides += deg - inner_sides;
                    for &v in seg.face_verts(fi) {
                        if let Err(i) = seen.binary_search(&v) {
                            seen.insert(i, v);
                            verts.push(v);
                        }
                    }
                }
                row.sort_by_key(|x| x.0);
                let adj0 = out.adj.len();
                for &(q, l, s) in row.iter() {
                    match out.adj[adj0..].last_mut() {
                        Some(last) if last.0 == q => {
                            last.1 += l;
                            last.2 += s;
                        }
                        _ => out.adj.push((q, l, s)),
                    }
                }
                out.adj_len.push((out.adj.len() - adj0) as u32);
                let mut inner_defect = 0.0;
                let bv0 = out.bv.len();
                for &v in &verts {
                    let vi = v as usize;
                    if seg.on_cut[vi] {
                        continue;
                    }
                    if seg.vert_faces(vi).iter().all(|&x| of[x as usize] == p) {
                        inner_defect += seg.g.defect[vi].abs();
                    } else {
                        out.bv.push(v);
                    }
                }
                out.bv_len.push((out.bv.len() - bv0) as u32);
                let nrm = norm3(st.m);
                let spread = pf
                    .iter()
                    .map(|&f| len3(sub3(seg.g.normal[f as usize], nrm)))
                    .fold(0.0, f64::max);
                out.nrm.push(nrm);
                out.spread.push(spread);
                out.stats.push(st);
                out.centroid.push(scale3(c, 1.0 / a.max(1e-300)));
                out.perim.push(per.max(1e-300));
                out.outside.push(sides);
                out.safe.push(safe);
                out.inner_defect.push(inner_defect);
            }
            out
        });
        let mut stats = Vec::with_capacity(np);
        let mut centroid = Vec::with_capacity(np);
        let mut perim = Vec::with_capacity(np);
        let mut outside = Vec::with_capacity(np);
        let mut safe = Vec::with_capacity(np);
        let mut nrm = Vec::with_capacity(np);
        let mut spread = Vec::with_capacity(np);
        let mut inner_defect = Vec::with_capacity(np);
        let mut adj_start = Vec::with_capacity(np + 1);
        let mut bv_start = Vec::with_capacity(np + 1);
        adj_start.push(0u32);
        bv_start.push(0u32);
        let mut adj: Vec<(u32, f64, u32)> =
            Vec::with_capacity(chunks.iter().map(|x| x.adj.len()).sum());
        let mut bv: Vec<u32> = Vec::with_capacity(chunks.iter().map(|x| x.bv.len()).sum());
        for x in chunks {
            stats.extend_from_slice(&x.stats);
            centroid.extend_from_slice(&x.centroid);
            perim.extend_from_slice(&x.perim);
            outside.extend_from_slice(&x.outside);
            safe.extend_from_slice(&x.safe);
            nrm.extend_from_slice(&x.nrm);
            spread.extend_from_slice(&x.spread);
            inner_defect.extend_from_slice(&x.inner_defect);
            let (mut a0, mut b0) = (adj.len() as u32, bv.len() as u32);
            for (&la, &lb) in x.adj_len.iter().zip(&x.bv_len) {
                a0 += la;
                b0 += lb;
                adj_start.push(a0);
                bv_start.push(b0);
            }
            adj.extend_from_slice(&x.adj);
            bv.extend_from_slice(&x.bv);
        }
        Patches {
            of,
            start,
            faces,
            stats,
            centroid,
            perim,
            outside,
            adj_start,
            adj,
            inner_defect,
            bv_start,
            bv,
            safe,
            nrm,
            spread,
        }
    }
}

/// True if adding face `f` to patch `p` would put every face around one of
/// `f`'s over-limit vertices into the patch.
fn encloses_unsafe(seg: &Seg<'_, '_>, of: &[u32], p: u32, f: usize) -> bool {
    seg.face_verts(f).iter().any(|&v| {
        let vi = v as usize;
        !seg.on_cut[vi]
            && seg.g.defect[vi].abs() > seg.vlimit(vi)
            && seg
                .vert_faces(vi)
                .iter()
                .all(|&x| x as usize == f || of[x as usize] == p)
    })
}

impl Seg<'_, '_> {
    /// The face tests of the growth: every face of patch `p` within the
    /// per-face deviation of `fit` and the cone around the mean normal `mn`.
    fn patch_faces_fit(&self, pt: &Patches, p: usize, fit: &(f64, V3, f64), mn: V3) -> bool {
        let lim = self.lim;
        // Every face normal is within `spread` of the patch's unit mean
        // normal `c`, so its deviation is within `spread` of c's and its
        // dot with `mn` too (unit axis and `mn`): decide without the faces
        // when the bound is clear by a margin, else test each face (the
        // same answer either way).
        let (c, r) = (pt.nrm[p], pt.spread[p] + 1e-9);
        let dev_c = (dot3(c, fit.1) - fit.2).abs();
        let cone_c = dot3(c, mn);
        if dev_c + r <= lim.face_tol && cone_c - r >= lim.cone_cos {
            return true;
        }
        if dev_c - r > lim.face_tol || cone_c + r < lim.cone_cos {
            return false;
        }
        pt.faces_of(p).iter().all(|&f| {
            let f = f as usize;
            self.dev(f, fit) <= lim.face_tol && dot3(self.g.normal[f], mn) >= lim.cone_cos
        })
    }

    /// Curvature made chart-interior by adding patch `p` to chart `c`
    /// (`None` if a vertex over its defect limit would become interior).
    fn patch_gain(&self, pt: &Patches, p: usize, c: u32) -> Option<f64> {
        let mut k = pt.inner_defect[p];
        for &v in pt.bverts(p) {
            let vi = v as usize;
            if self
                .vert_faces(vi)
                .iter()
                .all(|&x| pt.of[x as usize] == p as u32 || self.label[x as usize] == c)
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

    /// Deviation of patch `p`'s mean normal from the proxy `fit`.
    fn patch_dev(&self, pt: &Patches, p: usize, fit: &(f64, V3, f64)) -> f64 {
        let st = &pt.stats[p];
        let m = scale3(st.m, 1.0 / st.a.max(1e-300));
        (dot3(m, fit.1) - fit.2).abs()
    }

    fn set_patch_label(&mut self, pt: &Patches, p: usize, c: u32, plab: &mut [u32]) {
        plab[p] = c;
        for &f in pt.faces_of(p) {
            self.label[f as usize] = c;
        }
    }

    /// [`Seg::grow_greedy`] over patches: new charts from unlabelled
    /// patches, in patch order (flattest seeds first).
    pub(super) fn grow_greedy_patches(&mut self, pt: &Patches, plab: &mut [u32]) {
        let lim = self.lim;
        let np = pt.len();
        let mut rejected: Vec<u32> = vec![NOLABEL; np];
        let mut heap: BinaryHeap<HeapItem> = BinaryHeap::new();
        for seed in 0..np {
            if plab[seed] != NOLABEL {
                continue;
            }
            let c = self.charts.len() as u32;
            let mut st = pt.stats[seed];
            let mut faces: Vec<FaceId> = Vec::new();
            self.set_patch_label(pt, seed, c, plab);
            faces.extend(pt.faces_of(seed).iter().map(|&f| FaceId::new(f)));
            let mut curv = self.patch_gain(pt, seed, c).unwrap_or(0.0);
            let mut fit = st.fit();
            let cost = |s: &Self, plab: &[u32], q: usize, fit: &(f64, V3, f64)| -> f64 {
                let shared: f64 = pt
                    .nbrs(q)
                    .iter()
                    .filter(|x| x.0 != NOLABEL && plab[x.0 as usize] == c)
                    .map(|x| x.1)
                    .sum();
                s.patch_dev(pt, q, fit) / lim.tol.max(1e-6)
                    + 0.7 * (1.0 - 2.0 * shared / pt.perim[q])
            };
            heap.clear();
            for &(o, _, _) in pt.nbrs(seed) {
                if o != NOLABEL && plab[o as usize] == NOLABEL {
                    heap.push(HeapItem(cost(self, plab, o as usize, &fit), o));
                }
            }
            while let Some(HeapItem(k, qr)) = heap.pop() {
                let q = qr as usize;
                if plab[q] != NOLABEL || rejected[q] == c {
                    continue;
                }
                let k2 = cost(self, plab, q, &fit);
                if k2 > k + 1e-9 {
                    heap.push(HeapItem(k2, qr));
                    continue;
                }
                let st2 = st.merged(&pt.stats[q]);
                let fit2 = st2.fit();
                let gain = self.patch_gain(pt, q, c);
                if gain.is_some_and(|k| curv + k > lim.chart_curvature) {
                    break;
                }
                if gain.is_none()
                    || fit2.0 > lim.tol
                    || !self.patch_faces_fit(pt, q, &fit2, norm3(st2.m))
                {
                    rejected[q] = c;
                    continue;
                }
                curv += gain.unwrap_or(0.0);
                self.set_patch_label(pt, q, c, plab);
                faces.extend(pt.faces_of(q).iter().map(|&f| FaceId::new(f)));
                st = st2;
                fit = fit2;
                for &(o, _, _) in pt.nbrs(q) {
                    if o != NOLABEL && plab[o as usize] == NOLABEL && rejected[o as usize] != c {
                        heap.push(HeapItem(cost(self, plab, o as usize, &fit), o));
                    }
                }
            }
            self.charts.push(faces);
            self.stats.push(st);
            self.curvs.push(curv);
        }
    }

    /// [`Seg::lloyd`] over patches. The charts' interior curvature is only
    /// needed after the last round (by the merge), so `last` recomputes it.
    pub(super) fn lloyd_patches(&mut self, pt: &Patches, plab: &mut [u32], last: bool) {
        let lim = self.lim;
        let np = pt.len();
        let total: f64 = self.stats.iter().map(|s| s.a).sum();
        // Hop distance (in patches) to the chart border.
        let mut depth = vec![u32::MAX; np];
        let mut q = std::collections::VecDeque::new();
        for p in 0..np {
            let l = plab[p];
            let same: u32 = pt
                .nbrs(p)
                .iter()
                .filter(|x| x.0 != NOLABEL && plab[x.0 as usize] == l)
                .map(|x| x.2)
                .sum();
            if same < pt.outside[p] {
                depth[p] = 0;
                q.push_back(p);
            }
        }
        while let Some(p) = q.pop_front() {
            for &(o, _, _) in pt.nbrs(p) {
                if o == NOLABEL {
                    continue;
                }
                let o = o as usize;
                if depth[o] == u32::MAX && plab[o] == plab[p] {
                    depth[o] = depth[p] + 1;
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
        // Seeds: the deepest patch of each chart (smallest id on ties).
        let nc = self.charts.len();
        let mut best: Vec<Option<usize>> = vec![None; nc];
        for p in 0..np {
            let l = plab[p];
            if l == NOLABEL {
                continue;
            }
            let b = &mut best[l as usize];
            if b.is_none_or(|x| depth[p] > depth[x]) {
                *b = Some(p);
            }
        }
        let mut proxies: Vec<Proxy> = Vec::new();
        for (c, faces) in self.charts.iter().enumerate() {
            let st = &self.stats[c];
            if faces.is_empty() || (faces.len() <= 2 || st.a < 2e-4 * total) {
                continue;
            }
            let Some(seed) = best[c] else { continue };
            proxies.push(Proxy {
                fit: st.fit(),
                mn: norm3(st.m),
                radius: (st.a / std::f64::consts::PI).sqrt().max(1e-12),
                seed,
            });
        }
        plab.iter_mut().for_each(|l| *l = NOLABEL);
        self.label.iter_mut().for_each(|l| *l = NOLABEL);
        let bw = 1.0;
        let mut heap: BinaryHeap<Item> = BinaryHeap::new();
        for (c, p) in proxies.iter().enumerate() {
            heap.push(Item::new(0.0, p.seed as u32, c as u32, 0.0));
        }
        while let Some(it) = heap.pop() {
            let p = it.face() as usize;
            if plab[p] != NOLABEL {
                continue;
            }
            let chart = it.chart();
            let px = &proxies[chart as usize];
            if p != px.seed
                && (!self.patch_faces_fit(pt, p, &px.fit, px.mn)
                    || (!pt.safe[p] && self.patch_gain(pt, p, chart).is_none()))
            {
                continue;
            }
            self.set_patch_label(pt, p, chart, plab);
            for &(o, _, _) in pt.nbrs(p) {
                if o == NOLABEL {
                    continue;
                }
                let o = o as usize;
                if plab[o] != NOLABEL {
                    continue;
                }
                let d = it.dist + len3(sub3(pt.centroid[o], pt.centroid[p]));
                let shared: f64 = pt
                    .nbrs(o)
                    .iter()
                    .filter(|x| x.0 != NOLABEL && plab[x.0 as usize] == chart)
                    .map(|x| x.1)
                    .sum();
                let key = d / px.radius
                    + self.patch_dev(pt, o, &px.fit) / lim.tol.max(1e-6)
                    + bw * (1.0 - 2.0 * shared / pt.perim[o]);
                heap.push(Item::new(key, o as u32, chart, d));
            }
        }
        // Rebuild the chart lists, stats and curvature (face order).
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
        if last {
            self.recompute_curvature();
        }
    }
}
