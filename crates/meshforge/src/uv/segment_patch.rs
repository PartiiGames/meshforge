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

/// Lloyd seeds `(proxy, patch, region)`.
type Seeds = Vec<(u32, u32, u32)>;

/// A Lloyd proxy: the chart's plane fit, unit mean normal and radius.
pub(super) struct Proxy {
    fit: (f64, V3, f64),
    mn: V3,
    radius: f64,
}

/// Number of regions the patch-level growth and Lloyd rounds run in, in
/// parallel, for a mesh of `faces` live faces: 1 (the whole mesh at once)
/// below [`REGION_MIN_FACES`], then the largest power of two up to
/// `faces / 8192`, at most 8. Depends only on the mesh, never on the
/// thread count.
pub(super) fn region_count(faces: usize) -> usize {
    if faces < REGION_MIN_FACES {
        1
    } else {
        let r = (faces / 8192).clamp(2, 8);
        1 << (usize::BITS - 1 - r.leading_zeros())
    }
}

/// Meshes from this many faces segment in regions ([`region_count`]).
pub(super) const REGION_MIN_FACES: usize = 16_384;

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
                .map(|&o| dot3(n, seg.g.normal[o as usize])),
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

/// Patch of each face slot (`NOLABEL` for dead faces and, in a
/// [`Patches::subset`], for faces outside it).
enum FaceOf<'p> {
    /// The whole patch graph: one patch id per face slot.
    Own(Vec<u32>),
    /// A subset: the whole graph's per-face patch ids (borrowed, not one
    /// face-slot array per subset), mapped through `loc` (whole-graph patch
    /// id -> subset patch id, `NOLABEL` outside the subset).
    Sub { of: &'p [u32], loc: Vec<u32> },
}

impl FaceOf<'_> {
    #[inline]
    fn get(&self, f: u32) -> u32 {
        match self {
            FaceOf::Own(of) => of[f as usize],
            FaceOf::Sub { of, loc } => {
                let g = of[f as usize];
                if g == NOLABEL {
                    NOLABEL
                } else {
                    loc[g as usize]
                }
            }
        }
    }
}

/// The patch graph.
pub(super) struct Patches<'p> {
    /// Patch of each face slot.
    of: FaceOf<'p>,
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

impl Patches<'_> {
    pub(super) fn len(&self) -> usize {
        self.stats.len()
    }

    /// Splits the patches into `r` (a power of two) regions by recursive
    /// coordinate bisection of the patch centroids: each part is cut across
    /// the widest axis of its centroids' box, at the median by face count.
    /// Ties break on patch id, so the regions depend only on the mesh.
    /// Each region's patch ids come out increasing.
    pub(super) fn regions(&self, r: usize) -> Vec<Vec<u32>> {
        let mut parts: Vec<Vec<u32>> = vec![(0..self.len() as u32).collect()];
        while parts.len() < r {
            let mut next = Vec::with_capacity(2 * parts.len());
            for p in parts {
                if p.len() < 2 {
                    next.push(p);
                    continue;
                }
                let (a, b) = self.bisect(p);
                next.push(a);
                next.push(b);
            }
            parts = next;
        }
        for p in &mut parts {
            p.sort_unstable();
        }
        parts.retain(|p| !p.is_empty());
        parts
    }

    fn bisect(&self, mut ids: Vec<u32>) -> (Vec<u32>, Vec<u32>) {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for &p in &ids {
            let c = self.centroid[p as usize];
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
        let cent = &self.centroid;
        ids.sort_unstable_by(|&a, &b| {
            cent[a as usize][ax]
                .total_cmp(&cent[b as usize][ax])
                .then(a.cmp(&b))
        });
        let nf = |p: u32| self.start[p as usize + 1] - self.start[p as usize];
        let total: u64 = ids.iter().map(|&p| nf(p) as u64).sum();
        let mut acc = 0u64;
        let mut cut = ids.len() - 1;
        for (i, &p) in ids.iter().enumerate() {
            acc += nf(p) as u64;
            if 2 * acc >= total {
                cut = (i + 1).clamp(1, ids.len() - 1);
                break;
            }
        }
        let b = ids.split_off(cut);
        (ids, b)
    }

    /// The patch graph of the patches `ids` (increasing) alone, renumbered
    /// `0..ids.len()` in that order; neighbours outside become `NOLABEL`
    /// (like a cut, with their shared lengths and sides kept).
    pub(super) fn subset(&self, ids: &[u32]) -> Patches<'_> {
        let np = ids.len();
        let mut loc = vec![NOLABEL; self.len()];
        for (i, &p) in ids.iter().enumerate() {
            loc[p as usize] = i as u32;
        }
        // Per face: the whole graph's ids, mapped through `loc` (composed
        // with this subset's own map if this is a subset already).
        let of = match &self.of {
            FaceOf::Own(of) => FaceOf::Sub {
                of,
                loc: loc.clone(),
            },
            FaceOf::Sub { of, loc: l0 } => FaceOf::Sub {
                of,
                loc: l0
                    .iter()
                    .map(|&x| {
                        if x == NOLABEL {
                            NOLABEL
                        } else {
                            loc[x as usize]
                        }
                    })
                    .collect(),
            },
        };
        let mut start = Vec::with_capacity(np + 1);
        start.push(0u32);
        let mut faces = Vec::new();
        let mut adj_start = Vec::with_capacity(np + 1);
        adj_start.push(0u32);
        let mut adj = Vec::new();
        let mut bv_start = Vec::with_capacity(np + 1);
        bv_start.push(0u32);
        let mut bv = Vec::new();
        for &p in ids {
            let p = p as usize;
            faces.extend_from_slice(self.faces_of(p));
            start.push(faces.len() as u32);
            adj.extend(self.nbrs(p).iter().map(|&(q, l, s)| {
                let q = if q == NOLABEL {
                    NOLABEL
                } else {
                    loc[q as usize]
                };
                (q, l, s)
            }));
            adj_start.push(adj.len() as u32);
            bv.extend_from_slice(self.bverts(p));
            bv_start.push(bv.len() as u32);
        }
        let pick = |v: &[f64]| ids.iter().map(|&p| v[p as usize]).collect::<Vec<f64>>();
        Patches {
            of,
            start,
            faces,
            stats: ids.iter().map(|&p| self.stats[p as usize]).collect(),
            centroid: ids.iter().map(|&p| self.centroid[p as usize]).collect(),
            perim: pick(&self.perim),
            outside: ids.iter().map(|&p| self.outside[p as usize]).collect(),
            adj_start,
            adj,
            inner_defect: pick(&self.inner_defect),
            bv_start,
            bv,
            safe: ids.iter().map(|&p| self.safe[p as usize]).collect(),
            nrm: ids.iter().map(|&p| self.nrm[p as usize]).collect(),
            spread: pick(&self.spread),
        }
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

    /// The patch of face slot `f`.
    pub(super) fn patch_of(&self, f: u32) -> usize {
        self.of.get(f) as usize
    }

    pub(super) fn faces_of(&self, p: usize) -> &[u32] {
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
    pub(super) fn build(seg: &Seg<'_, '_>, order: &[u32], k: usize) -> Patches<'static> {
        let nf = seg.label.len();
        let cos_p = patch_cos(seg);
        let mut of = vec![NOLABEL; nf];
        let mut start = vec![0u32];
        let mut faces: Vec<u32> = Vec::with_capacity(nf);
        for &seed in order {
            if of[seed as usize] != NOLABEL {
                continue;
            }
            let p = (start.len() - 1) as u32;
            let n0 = seg.g.normal[seed as usize];
            let first = faces.len();
            of[seed as usize] = p;
            faces.push(seed);
            // The patch's face list is also its BFS queue.
            let mut qi = first;
            'grow: while qi < faces.len() {
                let f = faces[qi] as usize;
                qi += 1;
                for &o in seg.nbrs(f) {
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
            // first-seen order. Keep the first vertex per hash slot
            // directly and only sort collisions (including large n-gons).
            let mut row: Vec<(u32, f64, u32)> = Vec::new();
            let mut verts: Vec<u32> = Vec::new();
            let mut collisions = Vec::new();
            let mut seen = [(NOLABEL, 0u32); 128];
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
                collisions.clear();
                for &f in pf {
                    let fi = f as usize;
                    let af = seg.area(fi);
                    st.add(seg.g.normal[fi], af);
                    let (fp, fc) = super::face_perim_centroid(seg.ctx.mesh, f);
                    c = add3(c, scale3(fc, af));
                    a += af;
                    per += fp;
                    safe &= seg.safe[fi];
                    let deg = seg.face_verts(fi).len() as u32;
                    let mut inner_sides = 0u32;
                    for (o, l) in seg.nbrs_len(fi) {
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
                        let slot = &mut seen[(v.wrapping_mul(0x9e3779b9) >> 25) as usize];
                        if slot.0 != p {
                            *slot = (p, v);
                            verts.push(v);
                        } else if slot.1 != v {
                            if let Err(i) = collisions.binary_search(&v) {
                                collisions.insert(i, v);
                                verts.push(v);
                            }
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
            of: FaceOf::Own(of),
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
    fn patch_faces_fit(&self, pt: &Patches<'_>, p: usize, fit: &(f64, V3, f64), mn: V3) -> bool {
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
    fn patch_gain(&self, pt: &Patches<'_>, p: usize, c: u32) -> Option<f64> {
        let mut k = pt.inner_defect[p];
        for &v in pt.bverts(p) {
            let vi = v as usize;
            if self
                .vert_faces(vi)
                .iter()
                .all(|&x| pt.of.get(x) == p as u32 || self.label[x as usize] == c)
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
    fn patch_dev(&self, pt: &Patches<'_>, p: usize, fit: &(f64, V3, f64)) -> f64 {
        let st = &pt.stats[p];
        let m = scale3(st.m, 1.0 / st.a.max(1e-300));
        (dot3(m, fit.1) - fit.2).abs()
    }

    fn set_patch_label(&mut self, pt: &Patches<'_>, p: usize, c: u32, plab: &mut [u32]) {
        plab[p] = c;
        for &f in pt.faces_of(p) {
            self.label[f as usize] = c;
        }
    }

    /// [`Seg::grow_greedy`] over patches: new charts from unlabelled
    /// patches, in patch order (flattest seeds first).
    pub(super) fn grow_greedy_patches(&mut self, pt: &Patches<'_>, plab: &mut [u32]) {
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
    pub(super) fn lloyd_patches(&mut self, pt: &Patches<'_>, plab: &mut [u32], last: bool) {
        let (proxies, seeds, _) = self.lloyd_proxies(pt, plab, None);
        plab.iter_mut().for_each(|l| *l = NOLABEL);
        self.label.iter_mut().for_each(|l| *l = NOLABEL);
        let seeds: Vec<(u32, u32)> = seeds.into_iter().map(|(c, p, _)| (c, p)).collect();
        let mut dist = vec![0.0; pt.len()];
        self.lloyd_flood(pt, plab, &proxies, &seeds, &mut dist);
        self.lloyd_rebuild(proxies.len(), last);
    }

    /// [`Seg::lloyd_patches`] with the flood split by region: every chart
    /// gets a seed in each region it covers (its deepest patch there) and
    /// the regions flood in parallel, each on its own patches only
    /// (`subs[r]`: the region's patch ids and their [`Patches::subset`]),
    /// with the same proxies and chart ids everywhere. The depths, seeds,
    /// proxies and the rebuild stay global, so the chart count is the one
    /// growth found and a chart may span regions.
    pub(super) fn lloyd_patches_split(
        &mut self,
        pt: &Patches<'_>,
        plab: &mut [u32],
        last: bool,
        subs: &[(Vec<u32>, Patches<'_>)],
        region_of: &[u32],
        risky: &[u32],
    ) {
        let (proxies, seeds, depth) = self.lloyd_proxies(pt, plab, Some((region_of, subs.len())));
        let (ctx, g, lim, t) = (self.ctx, self.g, self.lim, self.t);
        let mut per: Vec<Vec<(u32, u32)>> = vec![Vec::new(); subs.len()];
        for &(c, p, r) in &seeds {
            per[r as usize].push((c, p));
        }
        let jobs: Vec<usize> = (0..subs.len()).collect();
        let outs = crate::uv::par_map_each(&jobs, |&r| {
            let (ids, sub) = &subs[r];
            // Seeds in the region's local patch numbering (`ids` is sorted).
            let seeds: Vec<(u32, u32)> = per[r]
                .iter()
                .map(|&(c, p)| (c, ids.binary_search(&p).expect("seed in its region") as u32))
                .collect();
            let mut rs = Seg::new(ctx, g, lim, t);
            let mut lp = vec![NOLABEL; sub.len()];
            let mut dist = vec![0.0; sub.len()];
            rs.lloyd_flood(sub, &mut lp, &proxies, &seeds, &mut dist);
            (lp, dist)
        });
        let mut dist = vec![0.0; pt.len()];
        self.label.iter_mut().for_each(|l| *l = NOLABEL);
        for ((ids, _), (lp, ld)) in subs.iter().zip(outs) {
            for (i, &p) in ids.iter().enumerate() {
                plab[p as usize] = lp[i];
                dist[p as usize] = ld[i];
                if lp[i] != NOLABEL {
                    for &f in pt.faces_of(p as usize) {
                        self.label[f as usize] = lp[i];
                    }
                }
            }
        }
        // Each region checked the vertex limits with the other regions
        // unlabelled, so an over-limit vertex on a region border may have
        // all its faces in one chart now (a patch the global flood would
        // refuse, `patch_gain` None). Reopen each such vertex: unlabel its
        // patches outside the lowest region around it. The continuation
        // below decides them with the global labels.
        for &v in risky {
            let vf = self.vert_faces(v as usize).to_vec();
            let c = self.label[vf[0] as usize];
            if c == NOLABEL || vf.iter().any(|&f| self.label[f as usize] != c) {
                continue;
            }
            let r0 = vf
                .iter()
                .map(|&f| region_of[pt.patch_of(f)])
                .min()
                .unwrap_or(0);
            for &f in &vf {
                let p = pt.patch_of(f);
                if region_of[p] != r0 && plab[p] != NOLABEL {
                    plab[p] = NOLABEL;
                    for &g in pt.faces_of(p) {
                        self.label[g as usize] = NOLABEL;
                    }
                }
            }
        }
        // Keep each chart's piece that holds its main seed (the deepest
        // patch over all regions): a chart flooded from seeds in two
        // regions may come out in pieces; the others are refilled below.
        let mut main_seed: Vec<Option<(u32, u32)>> = vec![None; proxies.len()];
        for &(c, p, _) in &seeds {
            let d = depth[p as usize];
            let b = &mut main_seed[c as usize];
            if b.is_none_or(|(bd, bp)| d > bd || (d == bd && p < bp)) {
                *b = Some((d, p));
            }
        }
        let mut keep = vec![false; pt.len()];
        let mut stack = Vec::new();
        for (c, ms) in main_seed.iter().enumerate() {
            let Some((_, p0)) = *ms else { continue };
            // Taken by another chart (as in the global flood): chart `c`
            // keeps no patch here; its pieces are refilled by the others or
            // the growth, and its empty face list is dropped with the rest
            // (`auto_charts` keeps non-empty charts only).
            if plab[p0 as usize] != c as u32 {
                continue;
            }
            keep[p0 as usize] = true;
            stack.push(p0 as usize);
            while let Some(p) = stack.pop() {
                for &(o, _, _) in pt.nbrs(p) {
                    if o != NOLABEL && !keep[o as usize] && plab[o as usize] == c as u32 {
                        keep[o as usize] = true;
                        stack.push(o as usize);
                    }
                }
            }
        }
        for p in 0..pt.len() {
            if plab[p] != NOLABEL && !keep[p] {
                plab[p] = NOLABEL;
                for &f in pt.faces_of(p) {
                    self.label[f as usize] = NOLABEL;
                }
            }
        }
        self.lloyd_continue(pt, plab, &proxies, &mut dist);
        self.lloyd_rebuild(proxies.len(), last);
    }

    /// Lloyd proxies (one per chart big enough, in chart order) and their
    /// seeds `(proxy, patch, region)`: the deepest patch of the chart (of
    /// each region it covers, with `regions`), smallest id on ties.
    fn lloyd_proxies(
        &self,
        pt: &Patches<'_>,
        plab: &[u32],
        regions: Option<(&[u32], usize)>,
    ) -> (Vec<Proxy>, Seeds, Vec<u32>) {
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
        // Seeds: the deepest patch of each chart (per region; smallest id
        // on ties).
        let nc = self.charts.len();
        let nr = regions.map_or(1, |r| r.1);
        let mut best: Vec<Option<usize>> = vec![None; nc * nr];
        for p in 0..np {
            let l = plab[p];
            if l == NOLABEL {
                continue;
            }
            let r = regions.map_or(0, |(of, _)| of[p] as usize);
            let b = &mut best[l as usize * nr + r];
            if b.is_none_or(|x| depth[p] > depth[x]) {
                *b = Some(p);
            }
        }
        let mut proxies: Vec<Proxy> = Vec::new();
        let mut seeds = Vec::new();
        for (c, faces) in self.charts.iter().enumerate() {
            let st = &self.stats[c];
            if faces.is_empty() || (faces.len() <= 2 || st.a < 2e-4 * total) {
                continue;
            }
            let own = &best[c * nr..(c + 1) * nr];
            if own.iter().all(|b| b.is_none()) {
                continue;
            }
            let id = proxies.len() as u32;
            for (r, b) in own.iter().enumerate() {
                if let Some(p) = b {
                    seeds.push((id, *p as u32, r as u32));
                }
            }
            proxies.push(Proxy {
                fit: st.fit(),
                mn: norm3(st.m),
                radius: (st.a / std::f64::consts::PI).sqrt().max(1e-12),
            });
        }
        (proxies, seeds, depth)
    }

    /// The Lloyd flood: every patch goes to the cheapest proxy that fits it,
    /// grown from the `seeds` `(proxy, patch)` (exempt from the fit test).
    /// Labels patches (`plab`) and faces; `plab` starts all `NOLABEL`.
    /// `dist[p]`: the flood distance at which `p` was labelled.
    fn lloyd_flood(
        &mut self,
        pt: &Patches<'_>,
        plab: &mut [u32],
        proxies: &[Proxy],
        seeds: &[(u32, u32)],
        dist: &mut [f64],
    ) {
        let mut seed_of = vec![NOLABEL; pt.len()];
        let mut heap: BinaryHeap<Item> = BinaryHeap::new();
        for &(c, p) in seeds {
            seed_of[p as usize] = c;
            heap.push(Item::new(0.0, p, c, 0.0));
        }
        self.lloyd_run(pt, plab, proxies, &seed_of, heap, dist);
    }

    /// Continues a split flood over the whole patch graph: from every
    /// labelled patch into its unlabelled neighbours (in patch order), as
    /// the flood would have.
    fn lloyd_continue(
        &mut self,
        pt: &Patches<'_>,
        plab: &mut [u32],
        proxies: &[Proxy],
        dist: &mut [f64],
    ) {
        let mut heap: BinaryHeap<Item> = BinaryHeap::new();
        for p in 0..pt.len() {
            if plab[p] != NOLABEL {
                self.lloyd_push(pt, plab, proxies, plab[p], p, dist[p], &mut heap);
            }
        }
        let none = vec![NOLABEL; pt.len()];
        self.lloyd_run(pt, plab, proxies, &none, heap, dist);
    }

    #[allow(clippy::too_many_arguments)]
    fn lloyd_push(
        &self,
        pt: &Patches<'_>,
        plab: &[u32],
        proxies: &[Proxy],
        chart: u32,
        p: usize,
        dp: f64,
        heap: &mut BinaryHeap<Item>,
    ) {
        let lim = self.lim;
        let bw = 1.0;
        let px = &proxies[chart as usize];
        for &(o, _, _) in pt.nbrs(p) {
            if o == NOLABEL {
                continue;
            }
            let o = o as usize;
            if plab[o] != NOLABEL {
                continue;
            }
            let d = dp + len3(sub3(pt.centroid[o], pt.centroid[p]));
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

    fn lloyd_run(
        &mut self,
        pt: &Patches<'_>,
        plab: &mut [u32],
        proxies: &[Proxy],
        seed_of: &[u32],
        mut heap: BinaryHeap<Item>,
        dist: &mut [f64],
    ) {
        while let Some(it) = heap.pop() {
            let p = it.face() as usize;
            if plab[p] != NOLABEL {
                continue;
            }
            let chart = it.chart();
            let px = &proxies[chart as usize];
            if seed_of[p] != chart
                && (!self.patch_faces_fit(pt, p, &px.fit, px.mn)
                    || (!pt.safe[p] && self.patch_gain(pt, p, chart).is_none()))
            {
                continue;
            }
            self.set_patch_label(pt, p, chart, plab);
            dist[p] = it.dist;
            self.lloyd_push(pt, plab, proxies, chart, p, it.dist, &mut heap);
        }
    }

    /// Rebuilds the chart lists, stats (and with `last` the curvature) of
    /// `nc` charts from the face labels.
    fn lloyd_rebuild(&mut self, nc: usize, last: bool) {
        // Rebuild the chart lists, stats and curvature (face order).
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
