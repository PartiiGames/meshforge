//! Bounding volume hierarchy over triangles (design §3.3).
//!
//! Binned-SAH build (16 bins on the widest centroid axis, leaves of at most
//! [`MAX_LEAF`] triangles), stored in flat arrays: one node vector, triangle
//! vertices copied into leaf order for cache-friendly traversal. Queries:
//!
//! - [`Bvh::intersect_any`]: does a segment hit anything (bone visibility),
//! - [`Bvh::intersect_closest`]: first hit along a ray, with barycentrics,
//! - [`Bvh::closest_point`]: nearest surface point with barycentrics (transfer).
//!
//! Ray tests are two-sided (back faces hit too). All math is `f32`; callers
//! offset ray origins off the surface themselves.

use crate::math::{cross, dot, sub, Point3, Vec3};

/// Maximum triangles per leaf.
pub const MAX_LEAF: usize = 4;
const BINS: usize = 16;
const MAX_SAH_DEPTH: usize = 40;

#[derive(Clone, Copy, Debug)]
struct Node {
    min: [f32; 3],
    max: [f32; 3],
    /// Leaf: first triangle (in leaf order). Interior: left child (right is +1).
    first: u32,
    /// Triangle count; 0 for interior nodes.
    count: u32,
}

/// A ray hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    /// Distance along the ray, in units of the direction's length.
    pub t: f32,
    /// Input triangle index.
    pub tri: u32,
    /// Barycentric coordinates `(w0, w1, w2)` of the hit point.
    pub bary: [f32; 3],
}

/// A closest-point query result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointHit {
    /// Input triangle index.
    pub tri: u32,
    /// The closest point on the surface.
    pub point: Point3,
    /// Its barycentric coordinates in triangle `tri`.
    pub bary: [f32; 3],
    /// Squared distance from the query point.
    pub dist2: f32,
}

/// A BVH over a triangle list.
#[derive(Clone, Debug, Default)]
pub struct Bvh {
    nodes: Vec<Node>,
    /// Triangle vertices in leaf order.
    verts: Vec<[Point3; 3]>,
    /// Leaf order to input triangle index.
    tri_id: Vec<u32>,
}

#[derive(Clone, Copy)]
struct Bin {
    min: [f32; 3],
    max: [f32; 3],
    count: u32,
}

const EMPTY_BIN: Bin = Bin {
    min: [f32::INFINITY; 3],
    max: [f32::NEG_INFINITY; 3],
    count: 0,
};

#[inline]
fn grow(min: &mut [f32; 3], max: &mut [f32; 3], bmin: &[f32; 3], bmax: &[f32; 3]) {
    for k in 0..3 {
        min[k] = min[k].min(bmin[k]);
        max[k] = max[k].max(bmax[k]);
    }
}

#[inline]
fn half_area(min: &[f32; 3], max: &[f32; 3]) -> f32 {
    let d = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    if d[0] < 0.0 {
        return 0.0;
    }
    d[0] * d[1] + d[1] * d[2] + d[2] * d[0]
}

impl Bvh {
    /// Builds a BVH over the triangles `tris` of `positions`. Triangles with an
    /// out-of-range index are skipped.
    pub fn new(positions: &[Point3], tris: &[[u32; 3]]) -> Bvh {
        Self::new_par(positions, tris, PAR_MIN)
    }

    /// [`Bvh::new`], splitting ranges of at least `par_min` triangles in
    /// parallel (with `rayon`) instead of the default threshold: the same
    /// tree whatever `par_min` is, so a caller that builds a mid-sized tree
    /// on the clock (the shrinkwrap modifier's target) can spread it.
    pub(crate) fn new_par(positions: &[Point3], tris: &[[u32; 3]], par_min: usize) -> Bvh {
        let n = positions.len();
        #[cfg(not(feature = "rayon"))]
        let _ = par_min;
        #[cfg(feature = "rayon")]
        if tris.len() >= par_min {
            use rayon::prelude::*;
            if tris.par_iter().all(|t| t.iter().all(|&v| (v as usize) < n)) {
                let verts = tris.par_iter().map(|t| t.map(|v| positions[v as usize])).collect();
                return Self::build_with(verts, (0..tris.len() as u32).collect(), par_min, PAR_SCAN);
            }
        }
        let mut verts = Vec::with_capacity(tris.len());
        let mut tri_id = Vec::with_capacity(tris.len());
        for (i, t) in tris.iter().enumerate() {
            if t.iter().all(|&v| (v as usize) < n) {
                verts.push(t.map(|v| positions[v as usize]));
                tri_id.push(i as u32);
            }
        }
        Self::build(verts, tri_id)
    }

    /// Builds a BVH over a flat `u32` index list (3 per triangle).
    pub fn from_indices(positions: &[Point3], indices: &[u32]) -> Bvh {
        let tris: Vec<[u32; 3]> = indices
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        Self::new(positions, &tris)
    }

    fn build(verts: Vec<[Point3; 3]>, tri_id: Vec<u32>) -> Bvh {
        Self::build_with(verts, tri_id, PAR_MIN, PAR_SCAN)
    }

    /// [`Bvh::build`], splitting ranges of at least `par_min` triangles in
    /// parallel and scanning ranges of at least `par_scan` in parallel (the
    /// tree does not depend on either).
    fn build_with(
        mut verts: Vec<[Point3; 3]>,
        mut tri_id: Vec<u32>,
        par_min: usize,
        par_scan: usize,
    ) -> Bvh {
        let nt = verts.len();
        let mut bmin = vec![[0f32; 3]; nt];
        let mut bmax = vec![[0f32; 3]; nt];
        let mut cen = vec![[0f32; 3]; nt];
        let tri_box = |v: &[Point3; 3], lo: &mut [f32; 3], hi: &mut [f32; 3], c: &mut [f32; 3]| {
            for k in 0..3 {
                lo[k] = v[0][k].min(v[1][k]).min(v[2][k]);
                hi[k] = v[0][k].max(v[1][k]).max(v[2][k]);
                c[k] = 0.5 * (lo[k] + hi[k]);
            }
        };
        #[cfg(feature = "rayon")]
        if nt >= par_min {
            use rayon::prelude::*;
            const CH: usize = 4096;
            verts
                .par_chunks(CH)
                .zip(bmin.par_chunks_mut(CH))
                .zip(bmax.par_chunks_mut(CH).zip(cen.par_chunks_mut(CH)))
                .for_each(|((v, lo), (hi, c))| {
                    for i in 0..v.len() {
                        tri_box(&v[i], &mut lo[i], &mut hi[i], &mut c[i]);
                    }
                });
        }
        if !(cfg!(feature = "rayon") && nt >= par_min) {
            for i in 0..nt {
                tri_box(&verts[i], &mut bmin[i], &mut bmax[i], &mut cen[i]);
            }
        }
        let mut order: Vec<u32> = (0..nt as u32).collect();
        let boxes = Boxes {
            bmin: &bmin,
            bmax: &bmax,
            cen: &cen,
            par_min,
            par_scan,
        };
        let tree = build_sub(&boxes, &mut order, 0, 0);
        // Lay the nodes out in the order a single depth-first build
        // allocates them: a node's two children side by side when it is
        // split, then the left subtree's nodes, then the right's.
        let mut nodes: Vec<Node> = Vec::with_capacity(2 * nt / MAX_LEAF + 1);
        nodes.push(EMPTY_NODE);
        place(tree, 0, &mut nodes);
        drop((bmin, bmax, cen));
        // Reorder triangles into leaf order.
        let old_verts = std::mem::take(&mut verts);
        let old_ids = std::mem::take(&mut tri_id);
        #[cfg(feature = "rayon")]
        if nt >= par_min {
            use rayon::prelude::*;
            verts = order.par_iter().map(|&t| old_verts[t as usize]).collect();
            tri_id = order.par_iter().map(|&t| old_ids[t as usize]).collect();
        }
        if !(cfg!(feature = "rayon") && nt >= par_min) {
            verts = order.iter().map(|&t| old_verts[t as usize]).collect();
            tri_id = order.iter().map(|&t| old_ids[t as usize]).collect();
        }
        if nt == 0 {
            nodes.clear();
        }
        Bvh {
            nodes,
            verts,
            tri_id,
        }
    }

    /// Number of triangles indexed.
    pub fn num_triangles(&self) -> usize {
        self.verts.len()
    }

    /// Number of nodes.
    pub fn num_nodes(&self) -> usize {
        self.nodes.len()
    }

    /// Node `i` as `(min, max, first, count)`: a leaf (`count > 0`) holds
    /// triangles `first..first + count` in leaf order, an interior node has
    /// children `first` and `first + 1`. Node 0 is the root. For wide
    /// trees built from this one (`bake::bvh4`).
    #[cfg_attr(not(feature = "bake"), allow(dead_code))]
    pub(crate) fn node(&self, i: usize) -> ([f32; 3], [f32; 3], u32, u32) {
        let n = &self.nodes[i];
        (n.min, n.max, n.first, n.count)
    }

    /// Triangle vertices in leaf order, and each one's input index.
    #[cfg_attr(not(feature = "bake"), allow(dead_code))]
    pub(crate) fn leaf_triangles(&self) -> (&[[Point3; 3]], &[u32]) {
        (&self.verts, &self.tri_id)
    }

    /// Moves the triangles to new `positions` (the same triangle list
    /// `tris` the tree was built from, every index in range) and refits the
    /// boxes bottom up, keeping the tree's shape: O(n), no allocation. For
    /// meshes that deform a little each frame (a skinned body) this is much
    /// cheaper than a rebuild; queries stay exact, only slower if the
    /// deformation is large. Children always come after their parent in
    /// `nodes`, so one reverse pass sees every child before its parent.
    pub fn refit(&mut self, positions: &[Point3], tris: &[[u32; 3]]) {
        let (verts, ids) = (&mut self.verts, &self.tri_id);
        crate::ops::util::fill(verts, |i| tris[ids[i] as usize].map(|v| positions[v as usize]));
        for ni in (0..self.nodes.len()).rev() {
            let n = self.nodes[ni];
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            if n.count > 0 {
                for t in &self.verts[n.first as usize..(n.first + n.count) as usize] {
                    for p in t {
                        grow(&mut lo, &mut hi, p, p);
                    }
                }
            } else {
                let (l, r) = (self.nodes[n.first as usize], self.nodes[n.first as usize + 1]);
                grow(&mut lo, &mut hi, &l.min, &l.max);
                grow(&mut lo, &mut hi, &r.min, &r.max);
            }
            self.nodes[ni].min = lo;
            self.nodes[ni].max = hi;
        }
    }

    /// Heap bytes held.
    pub fn memory_bytes(&self) -> usize {
        self.nodes.len() * std::mem::size_of::<Node>()
            + self.verts.len() * 36
            + self.tri_id.len() * 4
    }

    /// True if the ray `origin + t·dir` hits a triangle for some `t` in
    /// `(t_min, t_max)`. With `dir = target − origin` and `t_max = 1`, this is a
    /// segment test.
    pub fn intersect_any(&self, origin: Point3, dir: Vec3, t_min: f32, t_max: f32) -> bool {
        self.traverse_ray::<false>(origin, dir, t_min, t_max, true).is_some()
    }

    /// The nearest hit with `t` in `(t_min, t_max)`.
    pub fn intersect_closest(
        &self,
        origin: Point3,
        dir: Vec3,
        t_min: f32,
        t_max: f32,
    ) -> Option<RayHit> {
        self.traverse_ray::<false>(origin, dir, t_min, t_max, false)
    }

    /// [`intersect_closest`](Self::intersect_closest) with box tests
    /// widened by a few ulps and the triangle test in `f64`, so a ray
    /// through an edge (where two axis-aligned faces meet, say, far from
    /// the ray's origin) is not lost to rounding. Used by the shrinkwrap
    /// modifier, which must hit every edge of its target.
    #[cfg(feature = "modifiers")]
    pub(crate) fn intersect_closest_padded(
        &self,
        origin: Point3,
        dir: Vec3,
        t_min: f32,
        t_max: f32,
    ) -> Option<RayHit> {
        let inv = dir.map(|x| 1.0 / x);
        if inv.iter().any(|x| x.is_infinite()) {
            self.walk_padded::<false, true, false>(origin, dir, t_min, t_max, None)
        } else {
            self.walk_padded::<true, true, false>(origin, dir, t_min, t_max, None)
        }
    }

    /// The child boxes of each interior node in the lanes of one paired
    /// box test, for [`intersect_closest_padded_pairs`](Self::intersect_closest_padded_pairs).
    /// Empty where that test is not built (other than x86_64 and aarch64,
    /// which have 4-lane SIMD in their baseline).
    #[cfg(feature = "modifiers")]
    pub(crate) fn pair_boxes(&self) -> PairBoxes {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            let w = self
                .nodes
                .iter()
                .map(|n| {
                    let mut p = PairNode { lanes: [[0.0; 4]; 3] };
                    if n.count == 0 {
                        let (l, r) = (&self.nodes[n.first as usize], &self.nodes[n.first as usize + 1]);
                        for k in 0..3 {
                            p.lanes[k] = [l.min[k], r.min[k], l.max[k], r.max[k]];
                        }
                    }
                    p
                })
                .collect();
            PairBoxes { w }
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        PairBoxes {}
    }

    /// [`intersect_closest_padded`](Self::intersect_closest_padded), the
    /// same bits, testing both children of a node in one pass over
    /// `pairs` ([`pair_boxes`](Self::pair_boxes) of this tree) when the ray
    /// allows it: a finite origin, a direction with no zero (or tiny)
    /// component and no NaN in the range.
    ///
    /// Why that gives the same bits: box bounds are never NaN (min/max
    /// grown from infinities skip NaN), but they and `bound - o` can be
    /// infinite. With every `1 / d` finite and non-zero, `(bound - o) / d`
    /// is then never NaN, and the vector selects give the scalar test's
    /// values (up to the sign of a zero, which no comparison or `abs`
    /// sees). The one way to a NaN box value is an infinite direction
    /// component (`1 / d` = 0, times an infinite `bound - o`, from an
    /// infinite vertex or a huge origin). Such a ray hits nothing in
    /// either walk: in `f64`, `d x e2` then has two components that are
    /// infinite or NaN, so every triangle's `det` is non-finite and every
    /// triangle test fails. Both walks return `None`, whatever the box
    /// tests decided.
    #[cfg(feature = "modifiers")]
    pub(crate) fn intersect_closest_padded_pairs(
        &self,
        pairs: &PairBoxes,
        origin: Point3,
        dir: Vec3,
        t_min: f32,
        t_max: f32,
    ) -> Option<RayHit> {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            let inv = dir.map(|x| 1.0 / x);
            if pairs.w.len() == self.nodes.len()
                && origin.iter().chain(&inv).all(|x| x.is_finite())
                && !t_min.is_nan()
                && !t_max.is_nan()
            {
                return self.walk_padded::<true, true, true>(origin, dir, t_min, t_max, Some(pairs));
            }
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        let _ = pairs;
        self.intersect_closest_padded(origin, dir, t_min, t_max)
    }

    /// The padded walk of [`traverse_ray`](Self::traverse_ray) (`PAD`,
    /// closest hit) with the same visits, tests and tie-breaks, cheaper:
    /// - `FINITE` (no axis of `1 / d` is infinite): the box test skips the
    ///   parallel-slab branch;
    /// - `BATCH`: a leaf's triangles are tested together (each one's `t`,
    ///   `u`, `w` do not depend on the best hit so far), then accepted in
    ///   leaf order against the best `t`, as the one-by-one tests do;
    /// - a node popped with the best `t` unchanged since it was pushed is
    ///   not tested again (the same test gave Some then);
    /// - `PAIR` (x86_64 or aarch64, `FINITE`, `pairs` given, no NaN in the
    ///   ray: see [`intersect_closest_padded_pairs`](Self::intersect_closest_padded_pairs)):
    ///   both children's boxes are tested in one 4-lane pass.
    #[cfg(feature = "modifiers")]
    #[allow(unused_variables)]
    fn walk_padded<const FINITE: bool, const BATCH: bool, const PAIR: bool>(
        &self,
        o: Point3,
        d: Vec3,
        t_min: f32,
        t_max: f32,
        pairs: Option<&PairBoxes>,
    ) -> Option<RayHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = d.map(|x| 1.0 / x);
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        let (pw, pr) = (pairs.map_or(&[][..], |p| &p.w[..]), PairRay::new(o, inv));
        let test = |n: &Node, t_far: f32| {
            if FINITE {
                slab_pad_finite(n, o, inv, t_min, t_far)
            } else {
                slab::<true>(n, o, inv, t_min, t_far)
            }
        };
        let ray = Ray64 {
            o: o.map(|x| x as f64),
            d: d.map(|x| x as f64),
            t_min: t_min as f64,
        };
        let mut best: Option<RayHit> = None;
        let mut t_far = t_max;
        // Each pushed node with the best t (bits) at its push.
        let mut stack = [(0u32, 0u32); 64];
        let mut sp = 0usize;
        let mut ni = 0u32;
        test(&self.nodes[0], t_far)?;
        loop {
            let node = &self.nodes[ni as usize];
            if node.count > 0 {
                let s = node.first as usize;
                let e = s + node.count as usize;
                if BATCH {
                    let mut i = s;
                    while i < e {
                        let n = (e - i).min(4);
                        let h = ray_tri4_f64(&ray, &self.verts[i..i + n]);
                        for l in 0..n {
                            if h.ok[l] && h.t[l] < t_far as f64 {
                                let (t, u, v) = (h.t[l] as f32, h.u[l] as f32, h.w[l] as f32);
                                t_far = t;
                                best = Some(RayHit {
                                    t,
                                    tri: self.tri_id[i + l],
                                    bary: [1.0 - u - v, u, v],
                                });
                            }
                        }
                        i += n;
                    }
                } else {
                    for i in s..e {
                        if let Some((t, u, v)) = ray_tri_f64(o, d, &self.verts[i], t_min, t_far) {
                            t_far = t;
                            best = Some(RayHit {
                                t,
                                tri: self.tri_id[i],
                                bary: [1.0 - u - v, u, v],
                            });
                        }
                    }
                }
            } else {
                let (l, r) = (node.first, node.first + 1);
                #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
                let (tl, tr) = if PAIR {
                    pr.test(&pw[ni as usize], t_min, t_far)
                } else {
                    (test(&self.nodes[l as usize], t_far), test(&self.nodes[r as usize], t_far))
                };
                #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
                let (tl, tr) = (test(&self.nodes[l as usize], t_far), test(&self.nodes[r as usize], t_far));
                match (tl, tr) {
                    (Some(a), Some(b)) => {
                        let (near, far) = if a <= b { (l, r) } else { (r, l) };
                        if sp < stack.len() {
                            stack[sp] = (far, t_far.to_bits());
                            sp += 1;
                        }
                        ni = near;
                        continue;
                    }
                    (Some(_), None) => {
                        ni = l;
                        continue;
                    }
                    (None, Some(_)) => {
                        ni = r;
                        continue;
                    }
                    (None, None) => {}
                }
            }
            // Pop, skipping nodes now beyond the best hit.
            loop {
                if sp == 0 {
                    return best;
                }
                sp -= 1;
                let (c, at) = stack[sp];
                if at == t_far.to_bits() || test(&self.nodes[c as usize], t_far).is_some() {
                    ni = c;
                    break;
                }
            }
        }
    }

    /// The padded walk as [`traverse_ray`](Self::traverse_ray) does it
    /// (the reference for [`walk_padded`](Self::walk_padded)'s tests).
    #[cfg(all(test, feature = "modifiers"))]
    pub(crate) fn intersect_closest_padded_ref(
        &self,
        origin: Point3,
        dir: Vec3,
        t_min: f32,
        t_max: f32,
    ) -> Option<RayHit> {
        self.traverse_ray::<true>(origin, dir, t_min, t_max, false)
    }

    /// [`walk_padded`](Self::walk_padded) with the leaf triangles tested
    /// one by one (profiling only).
    #[cfg(all(test, feature = "modifiers"))]
    pub(crate) fn intersect_closest_padded_serial_leaf(
        &self,
        origin: Point3,
        dir: Vec3,
        t_min: f32,
        t_max: f32,
    ) -> Option<RayHit> {
        let inv = dir.map(|x| 1.0 / x);
        if inv.iter().any(|x| x.is_infinite()) {
            self.walk_padded::<false, false, false>(origin, dir, t_min, t_max, None)
        } else {
            self.walk_padded::<true, false, false>(origin, dir, t_min, t_max, None)
        }
    }

    /// [`intersect_closest_padded_pairs`](Self::intersect_closest_padded_pairs)
    /// with the leaf triangles tested one by one (profiling only).
    #[cfg(all(test, feature = "modifiers"))]
    pub(crate) fn intersect_closest_padded_pairs_serial_leaf(
        &self,
        pairs: &PairBoxes,
        origin: Point3,
        dir: Vec3,
        t_min: f32,
        t_max: f32,
    ) -> Option<RayHit> {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            let inv = dir.map(|x| 1.0 / x);
            if origin.iter().chain(&inv).all(|x| x.is_finite()) && !t_min.is_nan() && !t_max.is_nan() {
                return self.walk_padded::<true, false, true>(origin, dir, t_min, t_max, Some(pairs));
            }
        }
        let _ = pairs;
        self.intersect_closest_padded_serial_leaf(origin, dir, t_min, t_max)
    }

    /// Visits of the padded walk for one ray: (interior nodes, box tests,
    /// leaves, triangle tests, accepted hits), profiling only.
    #[cfg(all(test, feature = "modifiers"))]
    pub(crate) fn padded_walk_counts(&self, o: Point3, d: Vec3, t_min: f32, t_max: f32) -> [u32; 5] {
        let mut c = [0u32; 5];
        if self.nodes.is_empty() {
            return c;
        }
        let inv = d.map(|x| 1.0 / x);
        let mut t_far = t_max;
        let mut stack = [0u32; 64];
        let mut sp = 0usize;
        let mut ni = 0u32;
        c[1] += 1;
        if slab::<true>(&self.nodes[0], o, inv, t_min, t_far).is_none() {
            return c;
        }
        loop {
            let node = &self.nodes[ni as usize];
            if node.count > 0 {
                c[2] += 1;
                let s = node.first as usize;
                for i in s..s + node.count as usize {
                    c[3] += 1;
                    if let Some((t, _, _)) = ray_tri_f64(o, d, &self.verts[i], t_min, t_far) {
                        c[4] += 1;
                        t_far = t;
                    }
                }
            } else {
                c[0] += 1;
                c[1] += 2;
                let (l, r) = (node.first, node.first + 1);
                let tl = slab::<true>(&self.nodes[l as usize], o, inv, t_min, t_far);
                let tr = slab::<true>(&self.nodes[r as usize], o, inv, t_min, t_far);
                match (tl, tr) {
                    (Some(a), Some(b)) => {
                        let (near, far) = if a <= b { (l, r) } else { (r, l) };
                        if sp < stack.len() {
                            stack[sp] = far;
                            sp += 1;
                        }
                        ni = near;
                        continue;
                    }
                    (Some(_), None) => {
                        ni = l;
                        continue;
                    }
                    (None, Some(_)) => {
                        ni = r;
                        continue;
                    }
                    (None, None) => {}
                }
            }
            loop {
                if sp == 0 {
                    return c;
                }
                sp -= 1;
                let n = stack[sp];
                c[1] += 1;
                if slab::<true>(&self.nodes[n as usize], o, inv, t_min, t_far).is_some() {
                    ni = n;
                    break;
                }
            }
        }
    }

    fn traverse_ray<const PAD: bool>(
        &self,
        o: Point3,
        d: Vec3,
        t_min: f32,
        t_max: f32,
        any: bool,
    ) -> Option<RayHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = d.map(|x| 1.0 / x);
        let mut best: Option<RayHit> = None;
        let mut t_far = t_max;
        let mut stack = [0u32; 64];
        let mut sp = 0usize;
        let mut ni = 0u32;
        slab::<PAD>(&self.nodes[0], o, inv, t_min, t_far)?;
        loop {
            let node = &self.nodes[ni as usize];
            if node.count > 0 {
                let s = node.first as usize;
                for i in s..s + node.count as usize {
                    let h = if PAD {
                        ray_tri_f64(o, d, &self.verts[i], t_min, t_far)
                    } else {
                        ray_tri(o, d, &self.verts[i], t_min, t_far)
                    };
                    if let Some((t, u, v)) = h {
                        let hit = RayHit {
                            t,
                            tri: self.tri_id[i],
                            bary: [1.0 - u - v, u, v],
                        };
                        if any {
                            return Some(hit);
                        }
                        t_far = t;
                        best = Some(hit);
                    }
                }
            } else {
                let (l, r) = (node.first, node.first + 1);
                let tl = slab::<PAD>(&self.nodes[l as usize], o, inv, t_min, t_far);
                let tr = slab::<PAD>(&self.nodes[r as usize], o, inv, t_min, t_far);
                match (tl, tr) {
                    (Some(a), Some(b)) => {
                        let (near, far) = if a <= b { (l, r) } else { (r, l) };
                        if sp < stack.len() {
                            stack[sp] = far;
                            sp += 1;
                        }
                        ni = near;
                        continue;
                    }
                    (Some(_), None) => {
                        ni = l;
                        continue;
                    }
                    (None, Some(_)) => {
                        ni = r;
                        continue;
                    }
                    (None, None) => {}
                }
            }
            // Pop, skipping nodes now beyond the best hit.
            loop {
                if sp == 0 {
                    return best;
                }
                sp -= 1;
                let c = stack[sp];
                if slab::<PAD>(&self.nodes[c as usize], o, inv, t_min, t_far).is_some() {
                    ni = c;
                    break;
                }
            }
        }
    }

    /// Calls `f(tri)` for every input triangle whose bounding box overlaps the
    /// closed box `[min, max]` (a conservative broad phase; ops::boolean).
    pub fn for_each_box_overlap(&self, min: Point3, max: Point3, mut f: impl FnMut(u32)) {
        self.for_each_box_overlap_while(min, max, |t| {
            f(t);
            true
        });
    }

    /// [`Bvh::for_each_box_overlap`] until `f` returns false (in the same
    /// order).
    pub fn for_each_box_overlap_while(&self, min: Point3, max: Point3, mut f: impl FnMut(u32) -> bool) {
        if self.nodes.is_empty() {
            return;
        }
        let hit = |n: &Node| (0..3).all(|k| n.min[k] <= max[k] && n.max[k] >= min[k]);
        if !hit(&self.nodes[0]) {
            return;
        }
        // A growable stack: a missed node would be a missed pair.
        let mut stack: Vec<u32> = Vec::with_capacity(64);
        stack.push(0);
        while let Some(ni) = stack.pop() {
            let node = &self.nodes[ni as usize];
            if node.count > 0 {
                let s = node.first as usize;
                for i in s..s + node.count as usize {
                    let v = &self.verts[i];
                    let over = (0..3).all(|k| {
                        v[0][k].min(v[1][k]).min(v[2][k]) <= max[k]
                            && v[0][k].max(v[1][k]).max(v[2][k]) >= min[k]
                    });
                    if over && !f(self.tri_id[i]) {
                        return;
                    }
                }
            } else {
                for c in [node.first, node.first + 1] {
                    if hit(&self.nodes[c as usize]) {
                        stack.push(c);
                    }
                }
            }
        }
    }

    /// Calls `f` with every input triangle that may be within `r` of `p`.
    pub(crate) fn for_each_within(&self, p: Point3, r: f32, mut f: impl FnMut(u32, &[Point3; 3])) {
        let mut stack: Vec<u32> = (!self.nodes.is_empty()).then_some(0).into_iter().collect();
        while let Some(ni) = stack.pop() {
            let node = &self.nodes[ni as usize];
            if box_dist2(node, p) > r * r {
                continue;
            }
            if node.count > 0 {
                for i in node.first as usize..(node.first + node.count) as usize {
                    f(self.tri_id[i], &self.verts[i]);
                }
            } else {
                stack.extend([node.first + 1, node.first]);
            }
        }
    }

    /// The closest surface point to `p` within `sqrt(max_dist2)` (pass
    /// `f32::INFINITY` for no limit). Ties go to the lower leaf order.
    pub fn closest_point(&self, p: Point3, max_dist2: f32) -> Option<PointHit> {
        self.closest_point_where(p, max_dist2, |_| true)
    }

    /// Like [`Bvh::closest_point`], over only the triangles `keep` accepts
    /// (by input triangle index).
    #[inline(always)]
    pub(crate) fn closest_point_where(
        &self,
        p: Point3,
        max_dist2: f32,
        keep: impl Fn(u32) -> bool,
    ) -> Option<PointHit> {
        self.closest_filtered(p, max_dist2, keep, |_| true)
    }

    /// Componentwise face-normal bounds for crease searches. Children
    /// follow parents, so refitting needs just one reverse pass.
    pub(crate) fn normal_bounds(&self, normals: &[Vec3], bounds: &mut [(Vec3, Vec3)]) {
        for (i, node) in self.nodes.iter().enumerate().rev() {
            let j = node.first as usize;
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            if node.count == 0 {
                (lo, hi) = bounds[j];
                grow(&mut lo, &mut hi, &bounds[j + 1].0, &bounds[j + 1].1);
            } else {
                for &id in &self.tri_id[j..j + node.count as usize] {
                    let n = &normals[id as usize];
                    grow(&mut lo, &mut hi, n, n);
                }
            }
            bounds[i] = (lo, hi);
        }
    }

    /// Skip a subtree only when none of its triangles can pass `keep`.
    #[inline(always)]
    pub(crate) fn closest_filtered(
        &self,
        p: Point3,
        max_dist2: f32,
        keep: impl Fn(u32) -> bool,
        visit: impl Fn(usize) -> bool,
    ) -> Option<PointHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best: Option<PointHit> = None;
        let mut best_d2 = max_dist2;
        // Most cloth queries against a distant limb miss the root. Avoid
        // clearing the traversal stack for them. Descend the nearer child
        // directly, stacking only deferred siblings in the original order.
        if box_dist2(&self.nodes[0], p) > best_d2 {
            return None;
        }
        let mut stack = [(0u32, 0f32); 64];
        let mut sp = 0usize;
        let mut ni = 0;
        loop {
            let node = &self.nodes[ni as usize];
            if !visit(ni as usize) {
                // Entire subtree rejected. Resume at the next pending sibling.
            } else if node.count > 0 {
                let s = node.first as usize;
                for i in s..s + node.count as usize {
                    if !keep(self.tri_id[i]) {
                        continue;
                    }
                    let (q, bary) = closest_on_tri(p, &self.verts[i]);
                    let dq = sub(q, p);
                    let d2 = dot(dq, dq);
                    if d2 < best_d2 || (best.is_none() && d2 <= best_d2) {
                        best_d2 = d2;
                        best = Some(PointHit {
                            tri: self.tri_id[i],
                            point: q,
                            bary,
                            dist2: d2,
                        });
                    }
                }
            } else {
                let (l, r) = (node.first, node.first + 1);
                let dl = box_dist2(&self.nodes[l as usize], p);
                let dr = box_dist2(&self.nodes[r as usize], p);
                // Defer the far child until the near subtree is done.
                let (near, dn, far, df) = if dl <= dr {
                    (l, dl, r, dr)
                } else {
                    (r, dr, l, dl)
                };
                if df <= best_d2 && sp < stack.len() {
                    stack[sp] = (far, df);
                    sp += 1;
                }
                if dn <= best_d2 && sp < stack.len() {
                    ni = near;
                    continue;
                }
            }
            // A closer hit may have pruned pending siblings.
            loop {
                if sp == 0 {
                    return best;
                }
                sp -= 1;
                let (next, nd) = stack[sp];
                if nd <= best_d2 {
                    ni = next;
                    break;
                }
            }
        }
    }

    /// Like [`Bvh::closest_point`], but the point-triangle test runs in
    /// `f64`. The `f32` test loses most of its digits on thin triangles (off
    /// by up to ~1e-3 of the triangle's size; booleans make many), which is
    /// fine for weights but not for measuring distances between meshes. Used
    /// by `ops::decimate::quality` and the bench comparator; the weights code
    /// keeps the `f32` [`Bvh::closest_point`] so its output does not change.
    pub fn closest_point_f64(&self, p: Point3, max_dist2: f32) -> Option<PointHit> {
        self.closest_f64_walk::<false>(None, p, max_dist2)
    }

    /// [`closest_point_f64`](Self::closest_point_f64), the same bits, with
    /// both children of a node measured in one pass over `pairs`
    /// ([`pair_boxes`](Self::pair_boxes) of this tree; the same selects as
    /// `box_dist2`, lane by lane).
    #[cfg(feature = "modifiers")]
    pub(crate) fn closest_point_f64_pairs(&self, pairs: &PairBoxes, p: Point3, max_dist2: f32) -> Option<PointHit> {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        if pairs.w.len() == self.nodes.len() {
            return self.closest_f64_walk::<true>(Some(pairs), p, max_dist2);
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        let _ = pairs;
        self.closest_point_f64(p, max_dist2)
    }

    /// The walk of [`closest_point_f64`](Self::closest_point_f64); `PAIR`
    /// measures a node's children with `pairs` (given) in one pass.
    #[allow(unused_variables)]
    fn closest_f64_walk<const PAIR: bool>(
        &self,
        pairs: Option<&PairBoxes>,
        p: Point3,
        max_dist2: f32,
    ) -> Option<PointHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best: Option<PointHit> = None;
        let mut best_d2 = max_dist2;
        let mut stack = [(0u32, 0f32); 64];
        let mut sp = 1usize;
        stack[0] = (0, box_dist2(&self.nodes[0], p));
        while sp > 0 {
            sp -= 1;
            let (ni, nd) = stack[sp];
            if nd > best_d2 {
                continue;
            }
            let node = &self.nodes[ni as usize];
            if node.count > 0 {
                let s = node.first as usize;
                for i in s..s + node.count as usize {
                    let (q, bary) = closest_on_tri_f64_pt(p, &self.verts[i]);
                    let dq = sub(q, p);
                    let d2 = dot(dq, dq);
                    if d2 < best_d2 || (best.is_none() && d2 <= best_d2) {
                        best_d2 = d2;
                        best = Some(PointHit {
                            tri: self.tri_id[i],
                            point: q,
                            bary,
                            dist2: d2,
                        });
                    }
                }
            } else {
                let (l, r) = (node.first, node.first + 1);
                #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
                let (dl, dr) = match pairs {
                    Some(pw) if PAIR => pair_box_dist2(&pw.w[ni as usize], p),
                    _ => (box_dist2(&self.nodes[l as usize], p), box_dist2(&self.nodes[r as usize], p)),
                };
                #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
                let (dl, dr) = (box_dist2(&self.nodes[l as usize], p), box_dist2(&self.nodes[r as usize], p));
                // Push the far child first so the near one is popped next.
                let (near, dn, far, df) = if dl <= dr {
                    (l, dl, r, dr)
                } else {
                    (r, dr, l, dl)
                };
                if df <= best_d2 && sp < stack.len() {
                    stack[sp] = (far, df);
                    sp += 1;
                }
                if dn <= best_d2 && sp < stack.len() {
                    stack[sp] = (near, dn);
                    sp += 1;
                }
            }
        }
        best
    }
}

const EMPTY_NODE: Node = Node {
    min: [0.0; 3],
    max: [0.0; 3],
    first: 0,
    count: 0,
};

/// Ranges at least this large split their two halves in parallel.
const PAR_MIN: usize = 1 << 15;
/// Ranges at least this large scan their bounds and bins in parallel.
const PAR_SCAN: usize = 1 << 17;

/// Maps chunks of `xs` with `f` and merges the results with `merge` (an
/// exact, order-free merge: min/max/counts). Serial without rayon.
fn par_fold<T: Send>(
    xs: &[u32],
    f: impl Fn(&[u32]) -> T + Sync,
    merge: impl Fn(T, T) -> T + Sync,
) -> T {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        let parts: Vec<T> = xs.par_chunks((xs.len() / 32).max(16)).map(&f).collect();
        let mut it = parts.into_iter();
        let first = it.next().unwrap_or_else(|| f(&[]));
        it.fold(first, merge)
    }
    #[cfg(not(feature = "rayon"))]
    {
        let _ = &merge;
        f(xs)
    }
}

struct Boxes<'a> {
    bmin: &'a [[f32; 3]],
    bmax: &'a [[f32; 3]],
    cen: &'a [[f32; 3]],
    #[cfg_attr(not(feature = "rayon"), allow(dead_code))]
    par_min: usize,
    par_scan: usize,
}

/// A subtree being built: a large node split here (its halves built
/// apart, maybe in parallel), or a small subtree built depth first in one
/// piece (`nodes[0]` is its root; interior `first` indices are local).
enum Sub {
    #[cfg_attr(not(feature = "rayon"), allow(dead_code))]
    Split(Node, Box<(Sub, Sub)>),
    Flat(Vec<Node>),
}

/// The bounds of `order` (triangles `base..base + order.len()` in leaf
/// order) and where to split it (`None`: a leaf). Partitions `order`.
fn split_range(b: &Boxes, order: &mut [u32], base: usize, depth: usize) -> (Node, Option<usize>) {
    let (bmin, bmax, cen) = (b.bmin, b.bmax, b.cen);
    // Min/max and counts are exact and order-free, so the parallel scans
    // below give the same tree as the serial ones.
    let bounds = |part: &[u32]| {
        let mut r = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3], [f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
        for &t in part {
            let [a, b, c, d] = &mut r;
            grow(a, b, &bmin[t as usize], &bmax[t as usize]);
            grow(c, d, &cen[t as usize], &cen[t as usize]);
        }
        r
    };
    let count = order.len();
    let par = cfg!(feature = "rayon") && count >= b.par_scan;
    let [nmin, nmax, cmin, cmax] = if par {
        par_fold(order, bounds, |mut x, y| {
            let [a, b, c, d] = &mut x;
            grow(a, b, &y[0], &y[1]);
            grow(c, d, &y[2], &y[3]);
            x
        })
    } else {
        bounds(order)
    };
    let node = Node {
        min: nmin,
        max: nmax,
        first: base as u32,
        count: count as u32,
    };
    if count <= MAX_LEAF {
        return (node, None);
    }
    let ext = [cmax[0] - cmin[0], cmax[1] - cmin[1], cmax[2] - cmin[2]];
    let axis = if ext[0] >= ext[1] && ext[0] >= ext[2] {
        0
    } else if ext[1] >= ext[2] {
        1
    } else {
        2
    };
    let mid;
    if !(ext[axis] > 0.0) || depth >= MAX_SAH_DEPTH {
        // All centroids coincide, or the tree got deep: median split.
        order.sort_unstable_by(|&a, &b| {
            cen[a as usize][axis]
                .total_cmp(&cen[b as usize][axis])
                .then(a.cmp(&b))
        });
        mid = count / 2;
    } else {
        let scale = BINS as f32 / ext[axis];
        let bin_of = |t: u32| -> usize {
            (((cen[t as usize][axis] - cmin[axis]) * scale) as usize).min(BINS - 1)
        };
        let fill = |part: &[u32]| {
            let mut bins = [EMPTY_BIN; BINS];
            for &t in part {
                let b = &mut bins[bin_of(t)];
                grow(&mut b.min, &mut b.max, &bmin[t as usize], &bmax[t as usize]);
                b.count += 1;
            }
            bins
        };
        let bins = if par {
            par_fold(order, fill, |mut x, y| {
                for (a, b) in x.iter_mut().zip(y.iter()) {
                    grow(&mut a.min, &mut a.max, &b.min, &b.max);
                    a.count += b.count;
                }
                x
            })
        } else {
            fill(order)
        };
        // Sweep from the right for suffix areas, then from the left.
        let mut right_area = [0f32; BINS];
        let mut right_count = [0u32; BINS];
        let (mut rmin, mut rmax, mut rc) = (EMPTY_BIN.min, EMPTY_BIN.max, 0u32);
        for b in (1..BINS).rev() {
            grow(&mut rmin, &mut rmax, &bins[b].min, &bins[b].max);
            rc += bins[b].count;
            right_area[b] = half_area(&rmin, &rmax);
            right_count[b] = rc;
        }
        let (mut lmin, mut lmax, mut lc) = (EMPTY_BIN.min, EMPTY_BIN.max, 0u32);
        let mut best = (f32::INFINITY, 0usize);
        for b in 0..BINS - 1 {
            grow(&mut lmin, &mut lmax, &bins[b].min, &bins[b].max);
            lc += bins[b].count;
            if lc == 0 || right_count[b + 1] == 0 {
                continue;
            }
            let cost =
                half_area(&lmin, &lmax) * lc as f32 + right_area[b + 1] * right_count[b + 1] as f32;
            if cost < best.0 {
                best = (cost, b);
            }
        }
        if best.0 == f32::INFINITY {
            mid = count / 2;
        } else {
            let split = best.1;
            // Partition order by bin.
            let (mut i, mut j) = (0, count);
            while i < j {
                if bin_of(order[i]) <= split {
                    i += 1;
                } else {
                    j -= 1;
                    order.swap(i, j);
                }
            }
            mid = i;
        }
    }
    (node, Some(mid))
}

/// Builds the subtree over `order` (leaf-order triangles from `base`).
fn build_sub(b: &Boxes, order: &mut [u32], base: usize, depth: usize) -> Sub {
    #[cfg(feature = "rayon")]
    if order.len() >= b.par_min {
        let (node, split) = split_range(b, order, base, depth);
        let Some(mid) = split else {
            return Sub::Flat(vec![node]);
        };
        let (lo, hi) = order.split_at_mut(mid);
        let (l, r) = rayon::join(
            || build_sub(b, lo, base, depth + 1),
            || build_sub(b, hi, base + mid, depth + 1),
        );
        return Sub::Split(node, Box::new((l, r)));
    }
    // Depth first with a work stack of (node, start, end, depth) over
    // `order`. Depth is capped (median splits below MAX_SAH_DEPTH) so the
    // fixed 64-entry traversal stacks can never overflow.
    let mut nodes = vec![EMPTY_NODE];
    let mut work = vec![(0usize, 0usize, order.len(), depth)];
    while let Some((ni, s, e, depth)) = work.pop() {
        let (node, split) = split_range(b, &mut order[s..e], base + s, depth);
        nodes[ni] = node;
        let Some(mid) = split else { continue };
        let left = nodes.len();
        nodes.push(EMPTY_NODE);
        nodes.push(EMPTY_NODE);
        nodes[ni].first = left as u32;
        nodes[ni].count = 0;
        work.push((left + 1, s + mid, e, depth + 1));
        work.push((left, s, s + mid, depth + 1));
    }
    Sub::Flat(nodes)
}

/// Writes subtree `t` with its root at `nodes[at]`, its other nodes
/// appended (in single-build order).
fn place(t: Sub, at: usize, nodes: &mut Vec<Node>) {
    match t {
        Sub::Flat(sub) => {
            // `sub[1..]` lands at `nodes.len()..`: local index i -> i + off.
            let off = nodes.len() as u32 - 1;
            let fix = |mut n: Node| {
                if n.count == 0 {
                    n.first += off;
                }
                n
            };
            nodes[at] = fix(sub[0]);
            nodes.extend(sub[1..].iter().map(|&n| fix(n)));
        }
        Sub::Split(mut node, kids) => {
            let left = nodes.len();
            node.first = left as u32;
            node.count = 0;
            nodes[at] = node;
            nodes.push(EMPTY_NODE);
            nodes.push(EMPTY_NODE);
            let (l, r) = *kids;
            place(l, left, nodes);
            place(r, left + 1, nodes);
        }
    }
}

/// Entry distance of the ray into the node box, if it overlaps `(t_min, t_max)`.
#[inline]
fn slab<const PAD: bool>(n: &Node, o: Point3, inv: Vec3, t_min: f32, t_max: f32) -> Option<f32> {
    let mut t0 = t_min;
    let mut t1 = t_max;
    for k in 0..3 {
        if inv[k].is_infinite() {
            // Ray parallel to this slab: inside it or never (avoids 0 · inf).
            let e = if PAD {
                1e-6 * (o[k].abs() + n.min[k].abs().max(n.max[k].abs()))
            } else {
                0.0
            };
            if o[k] < n.min[k] - e || o[k] > n.max[k] + e {
                return None;
            }
            continue;
        }
        let a = (n.min[k] - o[k]) * inv[k];
        let b = (n.max[k] - o[k]) * inv[k];
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        t0 = t0.max(lo);
        t1 = t1.min(hi);
    }
    if PAD {
        // A few ulps of the larger end: rounding in the products above.
        t1 += 4e-6 * t0.abs().max(t1.abs()).max(1e-6);
    }
    if t0 <= t1 {
        Some(t0)
    } else {
        None
    }
}

/// [`slab`]`::<true>` for a ray with no infinite axis in `inv` (the
/// parallel-slab branch never taken): the same values.
#[cfg(feature = "modifiers")]
#[inline(always)]
fn slab_pad_finite(n: &Node, o: Point3, inv: Vec3, t_min: f32, t_max: f32) -> Option<f32> {
    let mut t0 = t_min;
    let mut t1 = t_max;
    for k in 0..3 {
        let a = (n.min[k] - o[k]) * inv[k];
        let b = (n.max[k] - o[k]) * inv[k];
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        t0 = t0.max(lo);
        t1 = t1.min(hi);
    }
    t1 += 4e-6 * t0.abs().max(t1.abs()).max(1e-6);
    if t0 <= t1 {
        Some(t0)
    } else {
        None
    }
}

/// The child boxes of each node (by node index) for the paired box test:
/// lane form `[left.min[k], right.min[k], left.max[k], right.max[k]]` per
/// axis `k`, zero for leaves ([`Bvh::pair_boxes`]).
#[cfg_attr(not(feature = "modifiers"), allow(dead_code))]
pub(crate) struct PairBoxes {
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    w: Vec<PairNode>,
}

#[cfg(feature = "modifiers")]
impl PairBoxes {
    /// Bytes held.
    #[allow(dead_code)]
    pub(crate) fn memory_bytes(&self) -> usize {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            self.w.capacity() * std::mem::size_of::<PairNode>()
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        0
    }
}

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
#[derive(Clone, Copy)]
#[repr(C, align(64))]
struct PairNode {
    lanes: [[f32; 4]; 3],
}

/// A finite ray's origin and inverse direction for the paired box test.
#[cfg(all(feature = "modifiers", any(target_arch = "x86_64", target_arch = "aarch64")))]
struct PairRay {
    o: Point3,
    inv: Vec3,
}

#[cfg(all(feature = "modifiers", any(target_arch = "x86_64", target_arch = "aarch64")))]
impl PairRay {
    #[inline(always)]
    fn new(o: Point3, inv: Vec3) -> PairRay {
        PairRay { o, inv }
    }

    /// [`slab_pad_finite`] of a node's two children at once: lanes
    /// `[aL, aR, bL, bR]` per axis (`a` from the min side, `b` from the
    /// max side), each `(bound - o) * inv` as there, then per child the
    /// lesser and greater of `a` and `b`, the entry and exit over the axes,
    /// the pad and the comparison, in the scalar test's order. Written as
    /// 4-lane array code so it compiles to one SIMD pass. While no lane
    /// is NaN these selects give the values of the scalar selects and
    /// `f32::max`/`min`; a tie of +0 and -0 may keep the other zero, which
    /// changes no comparison, `abs` or sum below. A lane is NaN only for
    /// an infinite direction component times an infinite `bound - o`
    /// (see [`Bvh::intersect_closest_padded_pairs`]): such a ray hits no
    /// triangle, so the walk's result is `None` either way.
    #[inline(always)]
    fn test(&self, p: &PairNode, t_min: f32, t_max: f32) -> (Option<f32>, Option<f32>) {
        let mut t0 = [t_min; 4];
        let mut t1 = [t_max; 4];
        for k in 0..3 {
            let (o, inv, b) = (self.o[k], self.inv[k], &p.lanes[k]);
            let x = [(b[0] - o) * inv, (b[1] - o) * inv, (b[2] - o) * inv, (b[3] - o) * inv];
            let s = [x[2], x[3], x[0], x[1]];
            for j in 0..4 {
                let lo = if x[j] < s[j] { x[j] } else { s[j] };
                let hi = if x[j] > s[j] { x[j] } else { s[j] };
                t0[j] = if t0[j] > lo { t0[j] } else { lo };
                t1[j] = if t1[j] < hi { t1[j] } else { hi };
            }
        }
        let mut ok = [false; 4];
        for j in 0..4 {
            let (a, b) = (t0[j].abs(), t1[j].abs());
            let m = if a > b { a } else { b };
            let m = if m > 1e-6 { m } else { 1e-6 };
            ok[j] = t0[j] <= t1[j] + 4e-6 * m;
        }
        (ok[0].then_some(t0[0]), ok[1].then_some(t0[1]))
    }
}

/// [`box_dist2`] of a node's two children at once (`p.lanes`, see
/// [`PairBoxes`]): the same selects and sums, lane by lane.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
#[cfg_attr(not(feature = "modifiers"), allow(dead_code))]
#[inline(always)]
fn pair_box_dist2(n: &PairNode, p: Point3) -> (f32, f32) {
    let mut d2 = [0.0f32; 2];
    for k in 0..3 {
        let b = &n.lanes[k];
        // [min - p (left, right), p - max (left, right)]
        let x = [b[0] - p[k], b[1] - p[k], p[k] - b[2], p[k] - b[3]];
        for j in 0..2 {
            let (lo, hi) = (x[j], x[j + 2]);
            let d = if lo > 0.0 { lo } else { 0.0 };
            let d = if hi > d { hi } else { d };
            d2[j] += d * d;
        }
    }
    (d2[0], d2[1])
}

/// A ray in `f64` for [`ray_tri4_f64`].
#[cfg(feature = "modifiers")]
struct Ray64 {
    o: [f64; 3],
    d: [f64; 3],
    t_min: f64,
}

/// [`ray_tri4_f64`]'s lanes: `ok[l]` if triangle `l` is hit with
/// `t > t_min` (the caller still checks `t < t_max`).
#[cfg(feature = "modifiers")]
struct Hits4 {
    ok: [bool; 4],
    t: [f64; 4],
    u: [f64; 4],
    w: [f64; 4],
}

/// [`ray_tri_f64`] for up to 4 triangles `v` at once, without the `t_max`
/// test: the same operations lane by lane, so each lane's `t`, `u`, `w`
/// are the bits `ray_tri_f64` computes, and `ok` with `t < t_max` is its
/// hit test. Lanes past `v.len()` repeat triangle 0 and are not `ok`.
#[cfg(feature = "modifiers")]
#[inline(always)]
fn ray_tri4_f64(r: &Ray64, v: &[[Point3; 3]]) -> Hits4 {
    const TOL: f64 = 1e-9;
    let n = v.len();
    let mut p0 = [[0f64; 4]; 3];
    let mut e1 = [[0f64; 4]; 3];
    let mut e2 = [[0f64; 4]; 3];
    for l in 0..4 {
        let tri = &v[if l < n { l } else { 0 }];
        for k in 0..3 {
            let a = tri[0][k] as f64;
            p0[k][l] = a;
            e1[k][l] = tri[1][k] as f64 - a;
            e2[k][l] = tri[2][k] as f64 - a;
        }
    }
    let (o, d) = (r.o, r.d);
    let mut h = Hits4 {
        ok: [false; 4],
        t: [0.0; 4],
        u: [0.0; 4],
        w: [0.0; 4],
    };
    for l in 0..4 {
        // pv = d x e2; det = e1 . pv
        let pv = [
            d[1] * e2[2][l] - d[2] * e2[1][l],
            d[2] * e2[0][l] - d[0] * e2[2][l],
            d[0] * e2[1][l] - d[1] * e2[0][l],
        ];
        let det = e1[0][l] * pv[0] + e1[1][l] * pv[1] + e1[2][l] * pv[2];
        let inv = 1.0 / det;
        // tv = o - p0; u = (tv . pv) / det
        let tv = [o[0] - p0[0][l], o[1] - p0[1][l], o[2] - p0[2][l]];
        let u = (tv[0] * pv[0] + tv[1] * pv[1] + tv[2] * pv[2]) * inv;
        // qv = tv x e1; w = (d . qv) / det; t = (e2 . qv) / det
        let qv = [
            tv[1] * e1[2][l] - tv[2] * e1[1][l],
            tv[2] * e1[0][l] - tv[0] * e1[2][l],
            tv[0] * e1[1][l] - tv[1] * e1[0][l],
        ];
        let w = (d[0] * qv[0] + d[1] * qv[1] + d[2] * qv[2]) * inv;
        let t = (e2[0][l] * qv[0] + e2[1][l] * qv[1] + e2[2][l] * qv[2]) * inv;
        let det_ok = det != 0.0 && det.is_finite();
        let u_ok = (-TOL..=1.0 + TOL).contains(&u);
        let w_ok = !(w < -TOL || u + w > 1.0 + TOL);
        h.ok[l] = l < n && det_ok && u_ok && w_ok && t > r.t_min;
        h.t[l] = t;
        h.u[l] = u;
        h.w[l] = w;
    }
    h
}

#[inline]
fn box_dist2(n: &Node, p: Point3) -> f32 {
    let mut d2 = 0.0;
    for k in 0..3 {
        // Explicit selects avoid the extra NaN checks of two f32::max
        // calls on wasm. An unordered difference still loses to zero
        // (or to the other distance), and squaring clears signed zero.
        let lo = n.min[k] - p[k];
        let hi = p[k] - n.max[k];
        let d = if lo > 0.0 { lo } else { 0.0 };
        let d = if hi > d { hi } else { d };
        d2 += d * d;
    }
    d2
}

/// [`ray_tri`] in `f64`: far from small triangles the `f32` barycentrics
/// lose more than the edge tolerance, so a ray through a shared edge could
/// miss both triangles.
fn ray_tri_f64(o: Point3, d: Vec3, v: &[Point3; 3], t_min: f32, t_max: f32) -> Option<(f32, f32, f32)> {
    let f = |p: Point3| [p[0] as f64, p[1] as f64, p[2] as f64];
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let (o, d, v0) = (f(o), f(d), f(v[0]));
    let e1 = sub(f(v[1]), v0);
    let e2 = sub(f(v[2]), v0);
    let pv = cross(d, e2);
    let det = dot(e1, pv);
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let inv = 1.0 / det;
    let tv = sub(o, v0);
    const TOL: f64 = 1e-9;
    let u = dot(tv, pv) * inv;
    if !(-TOL..=1.0 + TOL).contains(&u) {
        return None;
    }
    let qv = cross(tv, e1);
    let w = dot(d, qv) * inv;
    if w < -TOL || u + w > 1.0 + TOL {
        return None;
    }
    let t = dot(e2, qv) * inv;
    if t > t_min as f64 && t < t_max as f64 {
        Some((t as f32, u as f32, w as f32))
    } else {
        None
    }
}

/// Möller–Trumbore, two-sided, with a tiny edge tolerance. Returns `(t, u, v)` with the hit at
/// `(1 − u − v)·v0 + u·v1 + v·v2`.
#[inline]
fn ray_tri(o: Point3, d: Vec3, v: &[Point3; 3], t_min: f32, t_max: f32) -> Option<(f32, f32, f32)> {
    let e1 = sub(v[1], v[0]);
    let e2 = sub(v[2], v[0]);
    let pv = cross(d, e2);
    let det = dot(e1, pv);
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let inv = 1.0 / det;
    let tv = sub(o, v[0]);
    // A small barycentric tolerance closes the cracks that rounding opens
    // along shared edges (a ray through an edge must hit one of its triangles).
    const TOL: f32 = 1e-6;
    let u = dot(tv, pv) * inv;
    if !(-TOL..=1.0 + TOL).contains(&u) {
        return None;
    }
    let qv = cross(tv, e1);
    let w = dot(d, qv) * inv;
    if w < -TOL || u + w > 1.0 + TOL {
        return None;
    }
    let t = dot(e2, qv) * inv;
    if t > t_min && t < t_max {
        Some((t, u, w))
    } else {
        None
    }
}

/// Closest point on triangle `v` to `p`, by Voronoi region of the triangle
/// (vertex, edge or face), with barycentrics.
pub(super) fn closest_on_tri(p: Point3, v: &[Point3; 3]) -> (Point3, [f32; 3]) {
    let (a, b, c) = (v[0], v[1], v[2]);
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    // `d1 > d3`: edge ab has non-zero length (`d1 - d3` is its squared
    // length); a collapsed edge falls through to the other regions.
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 && d1 > d3 {
        let t = d1 / (d1 - d3);
        return (lerp(a, ab, t), [1.0 - t, t, 0.0]);
    }
    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 && d2 > d6 {
        let t = d2 / (d2 - d6);
        return (lerp(a, ac, t), [1.0 - t, 0.0, t]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 && (d4 - d3) + (d5 - d6) > 0.0 {
        let t = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (lerp(b, sub(c, b), t), [0.0, 1.0 - t, t]);
    }
    let sum = va + vb + vc;
    if !(sum > 0.0) || !sum.is_finite() {
        // Degenerate (zero-area) triangle: fall back to the nearest vertex.
        let da = dot(ap, ap);
        let db = dot(bp, bp);
        let dc = dot(cp, cp);
        return if da <= db && da <= dc {
            (a, [1.0, 0.0, 0.0])
        } else if db <= dc {
            (b, [0.0, 1.0, 0.0])
        } else {
            (c, [0.0, 0.0, 1.0])
        };
    }
    let denom = 1.0 / sum;
    let s = vb * denom;
    let t = vc * denom;
    let q = [
        a[0] + ab[0] * s + ac[0] * t,
        a[1] + ab[1] * s + ac[1] * t,
        a[2] + ab[2] * s + ac[2] * t,
    ];
    (q, [1.0 - s - t, s, t])
}

#[inline]
fn lerp(a: Point3, d: Vec3, t: f32) -> Point3 {
    [a[0] + d[0] * t, a[1] + d[1] * t, a[2] + d[2] * t]
}

/// Squared distance from `p` to the triangle `v`, exactly as
/// [`Bvh::closest_point_f64`] measures each triangle.
#[cfg(feature = "modifiers")]
pub(crate) fn dist2_to_tri_f64(p: Point3, v: &[Point3; 3]) -> f32 {
    let (q, _) = closest_on_tri_f64_pt(p, v);
    let dq = sub(q, p);
    dot(dq, dq)
}

/// [`closest_on_tri`] computed in `f64` (see [`Bvh::closest_point_f64`]).
fn closest_on_tri_f64_pt(p: Point3, v: &[Point3; 3]) -> (Point3, [f32; 3]) {
    let w = |x: Point3| [x[0] as f64, x[1] as f64, x[2] as f64];
    let (q, bary) = closest_on_tri_f64(w(p), w(v[0]), w(v[1]), w(v[2]));
    (
        [q[0] as f32, q[1] as f32, q[2] as f32],
        [bary[0] as f32, bary[1] as f32, bary[2] as f32],
    )
}

type D3 = [f64; 3];

#[inline]
fn sub64(a: D3, b: D3) -> D3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn dot64(a: D3, b: D3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn lerp64(a: D3, d: D3, t: f64) -> D3 {
    [a[0] + d[0] * t, a[1] + d[1] * t, a[2] + d[2] * t]
}

pub(crate) fn closest_on_tri_f64(p: D3, a: D3, b: D3, c: D3) -> (D3, D3) {
    let ab = sub64(b, a);
    let ac = sub64(c, a);
    let ap = sub64(p, a);
    let d1 = dot64(ab, ap);
    let d2 = dot64(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = sub64(p, b);
    let d3 = dot64(ab, bp);
    let d4 = dot64(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    // `d1 > d3`: edge ab has non-zero length (`d1 - d3` is its squared
    // length); a collapsed edge falls through to the other regions.
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 && d1 > d3 {
        let t = d1 / (d1 - d3);
        return (lerp64(a, ab, t), [1.0 - t, t, 0.0]);
    }
    let cp = sub64(p, c);
    let d5 = dot64(ab, cp);
    let d6 = dot64(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 && d2 > d6 {
        let t = d2 / (d2 - d6);
        return (lerp64(a, ac, t), [1.0 - t, 0.0, t]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 && (d4 - d3) + (d5 - d6) > 0.0 {
        let t = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (lerp64(b, sub64(c, b), t), [0.0, 1.0 - t, t]);
    }
    let sum = va + vb + vc;
    if !(sum > 0.0) || !sum.is_finite() {
        // Degenerate (zero-area) triangle: fall back to the nearest vertex.
        let da = dot64(ap, ap);
        let db = dot64(bp, bp);
        let dc = dot64(cp, cp);
        return if da <= db && da <= dc {
            (a, [1.0, 0.0, 0.0])
        } else if db <= dc {
            (b, [0.0, 1.0, 0.0])
        } else {
            (c, [0.0, 0.0, 1.0])
        };
    }
    let denom = 1.0 / sum;
    let s = vb * denom;
    let t = vc * denom;
    let q = [
        a[0] + ab[0] * s + ac[0] * t,
        a[1] + ab[1] * s + ac[1] * t,
        a[2] + ab[2] * s + ac[2] * t,
    ];
    (q, [1.0 - s - t, s, t])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A triangle with two corners at the same position (a zero-length
    /// edge) gave 0/0 in that edge's region: a NaN point, so a BVH of only
    /// such triangles found nothing (fuzz target `decimate`).
    #[test]
    fn closest_on_tri_zero_length_edge() {
        let (a, c) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        let p = [0.5, 1.0, 0.0];
        for v in [[a, a, c], [a, c, a], [c, a, a]] {
            let (q, _) = closest_on_tri(p, &v);
            assert_eq!(q, [0.5, 0.0, 0.0], "{v:?}");
            let d = [0.5, 1.0, 0.0].map(|x: f32| x as f64);
            let v64 = v.map(|x| x.map(|y| y as f64));
            let (q, _) = closest_on_tri_f64(d, v64[0], v64[1], v64[2]);
            assert_eq!(q, [0.5, 0.0, 0.0], "{v:?}");
        }
        let b = Bvh::new(&[a, a, c], &[[0, 1, 2]]);
        let hit = b.closest_point(p, f32::INFINITY).unwrap();
        assert_eq!(hit.dist2, 1.0);
    }
    use crate::Mesh;

    #[test]
    fn closest_point_f64_exact_on_thin_triangles() {
        // Thin triangles from a boolean result: the centroid lies on the
        // triangle, so its closest point is itself. The f32 test is off by
        // 9e-5 and 2e-5 here; the f64 one is exact.
        let tris = [
            [
                [0.5448951f32, 0.81549317, 0.19509032],
                [0.60414094, 0.72682554, 0.2976319],
                [0.60420346, 0.72703165, 0.2969727],
            ],
            [
                [-0.6, -0.7, -0.37502334],
                [-0.6, -0.7, 0.37502334],
                [-0.60121363, -0.6876781, 0.3947949],
            ],
        ];
        for t in tris {
            let p: Point3 = std::array::from_fn(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0);
            let (q, _) = closest_on_tri_f64_pt(p, &t);
            let d = sub(q, p);
            assert!(dot(d, d).sqrt() < 1e-6, "{:?}", dot(d, d).sqrt());
            let bvh = Bvh::new(&t, &[[0, 1, 2]]);
            let h = bvh.closest_point_f64(p, f32::INFINITY).unwrap();
            assert!(h.dist2.sqrt() < 1e-6);
        }
    }

    fn brute_closest(pos: &[Point3], tris: &[[u32; 3]], p: Point3) -> f32 {
        tris.iter()
            .map(|t| {
                let (q, _) = closest_on_tri(p, &t.map(|i| pos[i as usize]));
                let d = sub(q, p);
                dot(d, d)
            })
            .fold(f32::INFINITY, f32::min)
    }

    fn brute_ray(pos: &[Point3], tris: &[[u32; 3]], o: Point3, d: Vec3) -> Option<f32> {
        tris.iter()
            .filter_map(|t| ray_tri(o, d, &t.map(|i| pos[i as usize]), 0.0, f32::INFINITY))
            .map(|h| h.0)
            .reduce(f32::min)
    }

    fn sphere() -> (Vec<Point3>, Vec<[u32; 3]>) {
        let t = Mesh::uv_sphere(1.0, 24, 16).to_tri_mesh();
        let tris = t
            .indices
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        (t.positions, tris)
    }

    /// Deterministic pseudo-random points in [-2, 2]^3.
    fn points(n: usize) -> Vec<Point3> {
        let mut s = 0x2545_f491_u64;
        let mut r = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % 100_000) as f32 / 25_000.0 - 2.0
        };
        (0..n).map(|_| [r(), r(), r()]).collect()
    }

    #[test]
    fn filtered_contact_visits_deferred_sibling_at_radius_limit() {
        // Two separated leaves. The near leaf fails the normal filter,
        // and the far one is exactly at the inclusive contact radius.
        let pos = [
            [0., 0., 0.], [0., 1., 0.], [0., 0., 1.],
            [2., 0., 0.], [2., 1., 0.], [2., 0., 1.],
        ];
        let mut tris = vec![[0, 1, 2]; MAX_LEAF];
        tris.extend([[3, 4, 5]; MAX_LEAF]);
        let bvh = Bvh::new(&pos, &tris);
        let p = [0., 0.25, 0.25];
        let far = |id: u32| id as usize >= MAX_LEAF;
        assert!(bvh.closest_point_where(p, 3.99, far).is_none());
        assert_eq!(bvh.closest_point_where(p, 4.0, far).unwrap().point, [2., 0.25, 0.25]);
        // Equal distances keep the first leaf visited.
        let mid = [1., 0.25, 0.25];
        assert_eq!(bvh.closest_point(mid, 1.0).unwrap().point, [0., 0.25, 0.25]);
    }

    #[test]
    fn closest_point_matches_brute_force() {
        let (pos, tris) = sphere();
        let bvh = Bvh::new(&pos, &tris);
        assert_eq!(bvh.num_triangles(), tris.len());
        for p in points(300) {
            let h = bvh.closest_point(p, f32::INFINITY).unwrap();
            let b = brute_closest(&pos, &tris, p);
            assert!(
                (h.dist2 - b).abs() <= 1e-5 * (1.0 + b),
                "{} vs {}",
                h.dist2,
                b
            );
            // Barycentrics reproduce the point.
            let t = tris[h.tri as usize].map(|i| pos[i as usize]);
            for k in 0..3 {
                let q = h.bary[0] * t[0][k] + h.bary[1] * t[1][k] + h.bary[2] * t[2][k];
                assert!((q - h.point[k]).abs() < 1e-5);
            }
        }
        // Distance cap.
        assert!(bvh.closest_point([5.0, 0.0, 0.0], 1.0).is_none());
    }

    #[test]
    fn rays_match_brute_force() {
        let (pos, tris) = sphere();
        let bvh = Bvh::new(&pos, &tris);
        let pts = points(400);
        for w in pts.chunks_exact(2) {
            let (o, d) = (w[0], sub(w[1], w[0]));
            let b = brute_ray(&pos, &tris, o, d);
            let h = bvh.intersect_closest(o, d, 0.0, f32::INFINITY);
            assert_eq!(b.is_some(), h.is_some());
            if let (Some(b), Some(h)) = (b, h) {
                assert!((b - h.t).abs() < 1e-5);
            }
            assert_eq!(
                bvh.intersect_any(o, d, 0.0, 1.0),
                b.is_some_and(|t| t < 1.0)
            );
        }
        // From the centre every direction hits the sphere at t = 1 (radius).
        let h = bvh
            .intersect_closest([0.0; 3], [0.0, 0.0, 1.0], 0.0, 10.0)
            .unwrap();
        assert!((h.t - 1.0).abs() < 0.02);
        assert!(!bvh.intersect_any([0.0; 3], [0.0, 0.0, 0.5], 0.0, 1.0));
    }

    /// The padded walk ([`Bvh::intersect_closest_padded`]: finite and
    /// parallel-slab boxes, batched leaves, skipped re-tests) gives the
    /// bits of the one-by-one walk on rays that cross edges and corners of
    /// a grid box (many exact ties), rays along the axes (infinite slabs),
    /// rays from on the surface, capped rays, rays with infinite direction
    /// components (some from huge origins), random rays at a sphere, and
    /// rays at [`odd_soup`] (duplicate, zero-area, far-off and non-finite
    /// triangles).
    #[cfg(feature = "modifiers")]
    #[test]
    fn padded_walk_is_the_reference_walk() {
        // A 1.2 box of 8 x 8 quads a side (two triangles each), unwelded.
        let (mut pos, mut tris) = (Vec::new(), Vec::new());
        let n = 8usize;
        for axis in 0..3 {
            for side in [-0.6f32, 0.6] {
                let b = pos.len() as u32;
                for j in 0..=n {
                    for i in 0..=n {
                        let mut q = [0.0; 3];
                        q[axis] = side;
                        q[(axis + 1) % 3] = -0.6 + 1.2 * i as f32 / n as f32;
                        q[(axis + 2) % 3] = -0.6 + 1.2 * j as f32 / n as f32;
                        pos.push(q);
                    }
                }
                let w = (n + 1) as u32;
                for j in 0..n as u32 {
                    for i in 0..n as u32 {
                        let a = b + j * w + i;
                        tris.push([a, a + 1, a + w + 1]);
                        tris.push([a, a + w + 1, a + w]);
                    }
                }
            }
        }
        let hb = |h: Option<RayHit>| h.map(|h| (h.t.to_bits(), h.tri, h.bary.map(f32::to_bits)));
        let check = |bvh: &Bvh, o: Point3, d: Vec3, t_min: f32, t_max: f32| {
            let want = hb(bvh.intersect_closest_padded_ref(o, d, t_min, t_max));
            let pairs = bvh.pair_boxes();
            assert_eq!(hb(bvh.intersect_closest_padded(o, d, t_min, t_max)), want, "{o:?} {d:?}");
            assert_eq!(hb(bvh.intersect_closest_padded_serial_leaf(o, d, t_min, t_max)), want, "{o:?} {d:?}");
            assert_eq!(hb(bvh.intersect_closest_padded_pairs(&pairs, o, d, t_min, t_max)), want, "{o:?} {d:?}");
            assert_eq!(
                hb(bvh.intersect_closest_padded_pairs_serial_leaf(&pairs, o, d, t_min, t_max)),
                want,
                "{o:?} {d:?}"
            );
            want.is_some()
        };
        let bvh = Bvh::new(&pos, &tris);
        let mut hits = 0;
        // Through grid vertices and edge midpoints, from outside and from
        // the centre, along the axes and diagonals.
        let g = |k: i32| -0.6 + 1.2 * k as f32 / (2 * n) as f32;
        for a in 0..=(2 * n as i32) {
            for b in 0..=(2 * n as i32) {
                let (x, y) = (g(a), g(b));
                for d in [[0.0, 0.0, -1.0], [0.0, 0.0, 1.0], [0.3, 0.0, -1.0], [0.25, -0.5, 1.0], [1e-30, 0.0, -1.0]] {
                    for oz in [2.0, 0.0, 0.6, -0.6] {
                        for (tn, tx) in [(-1e-6, f32::INFINITY), (0.0, 1.0)] {
                            hits += check(&bvh, [x, y, oz], d, tn, tx) as usize;
                        }
                    }
                }
            }
        }
        assert!(hits > 1000, "{hits}");
        // Rays the paired test must hand back to the scalar one (NaN, an
        // infinite origin, a NaN range) and far-off origins.
        for (o, d, tn, tx) in [
            ([f32::NAN, 0.0, 2.0], [0.0, 0.0, -1.0], -1e-6, f32::INFINITY),
            ([0.1, 0.2, 2.0], [f32::NAN, 0.1, -1.0], -1e-6, f32::INFINITY),
            ([0.1, 0.2, f32::INFINITY], [0.1, 0.1, -1.0], -1e-6, f32::INFINITY),
            ([0.1, 0.2, 2.0], [0.1, 0.1, -1.0], -1e-6, f32::NAN),
            ([0.1, 0.2, 3e38], [1e-30, 1e-30, -1.0], -1e-6, f32::INFINITY),
            ([0.1, 0.2, 2.0], [1e-40, 3e38, -3e38], -1e-6, f32::INFINITY),
        ] {
            check(&bvh, o, d, tn, tx);
        }
        // Infinite direction components (1 / d = 0: the only way to a NaN
        // in the paired box test, with an infinite `bound - o`), with
        // plain, huge and infinite-box (the soup's) targets.
        let soup = odd_soup();
        let sb = Bvh::new(&soup.0, &soup.1);
        let inf = f32::INFINITY;
        for o in [[0.1f32, 0.2, 2.0], [3e38, -3e38, 1.0], [0.25, 0.3, -3e38], [1e6, 1e6, 1e6], [0.0, 0.0, 0.0]] {
            for d in [[inf, 0.0, 0.0], [0.0, -inf, 0.0], [0.1, 0.2, inf], [inf, -inf, 1.0], [inf, inf, inf], [-1.0, 0.5, 0.25], [1e-30, 0.0, -1.0]] {
                for (tn, tx) in [(-1e-6, inf), (0.0, 1.0), (-inf, inf)] {
                    check(&bvh, o, d, tn, tx);
                    check(&sb, o, d, tn, tx);
                }
            }
        }
        // Rays at the soup: through its duplicate, zero-area, far-off and
        // non-finite triangles.
        let pts = points(2000);
        for w in pts.chunks_exact(2) {
            check(&sb, w[0], sub(w[1], w[0]), -1e-6, inf);
            check(&sb, [w[0][0], w[0][1], 5.0], [0.0, 0.0, -1.0], -1e-6, inf);
        }
        for t in &soup.1 {
            let c: Point3 = std::array::from_fn(|k| (soup.0[t[0] as usize][k] + soup.0[t[1] as usize][k] + soup.0[t[2] as usize][k]) / 3.0);
            for d in [[0.0, 0.0, -1.0], [0.3, -0.2, -1.0], [-0.1, 0.0, 1.0]] {
                let o = [c[0] - d[0], c[1] - d[1], c[2] - d[2]];
                check(&sb, o, d, -1e-6, inf);
            }
        }
        // Random rays at the box and at a sphere.
        let pts = points(2000);
        let (spos, stris) = sphere();
        let sb = Bvh::new(&spos, &stris);
        for w in pts.chunks_exact(2) {
            let d = sub(w[1], w[0]);
            check(&bvh, w[0], d, -1e-6, f32::INFINITY);
            check(&sb, w[0], d, -1e-6, f32::INFINITY);
            check(&sb, w[0], d, 0.0, 0.5);
        }
    }

    /// The paired closest-point walk gives the bits of the one-box walk,
    /// for points inside, outside and on a sphere, with distance caps, for
    /// points with a NaN or an infinite coordinate, and on [`odd_soup`].
    #[cfg(feature = "modifiers")]
    #[test]
    fn paired_closest_is_the_reference_walk() {
        let (pos, tris) = sphere();
        let bvh = Bvh::new(&pos, &tris);
        let pairs = bvh.pair_boxes();
        let hb = |h: Option<PointHit>| {
            h.map(|h| (h.tri, h.point.map(f32::to_bits), h.bary.map(f32::to_bits), h.dist2.to_bits()))
        };
        let mut qs = points(600);
        qs.extend(pos.iter().copied());
        qs.extend([[f32::NAN, 0.0, 0.0], [0.0, f32::INFINITY, 0.0], [0.0, 0.0, -f32::INFINITY], [-0.0, 0.0, 0.0]]);
        for p in qs {
            for cap in [f32::INFINITY, 0.25, 1e-4, 0.0] {
                assert_eq!(hb(bvh.closest_point_f64_pairs(&pairs, p, cap)), hb(bvh.closest_point_f64(p, cap)), "{p:?} {cap}");
            }
        }
        // The soup: duplicate, zero-area, far-off and non-finite triangles,
        // queried at random points, at its own vertices and far away.
        let (spos, stris) = odd_soup();
        let sb = Bvh::new(&spos, &stris);
        let sp = sb.pair_boxes();
        let mut qs = points(600);
        qs.extend(spos.iter().copied());
        qs.extend([[1e6, 1e6, 1e6], [-3e38, 0.0, 3e38], [f32::NAN; 3], [f32::INFINITY, 0.0, 0.0]]);
        for p in qs {
            for cap in [f32::INFINITY, 1.0, 1e-4, 0.0] {
                assert_eq!(hb(sb.closest_point_f64_pairs(&sp, p, cap)), hb(sb.closest_point_f64(p, cap)), "{p:?} {cap}");
            }
        }
    }

    /// A triangle soup of odd cases for the paired walks' tests: a grid of
    /// ordinary triangles, each also listed twice (duplicates), zero-area
    /// triangles (collinear and all corners equal), triangles far from the
    /// origin (1e6 and near f32::MAX) and triangles with an infinite or a
    /// NaN corner.
    #[cfg(feature = "modifiers")]
    fn odd_soup() -> (Vec<Point3>, Vec<[u32; 3]>) {
        let (mut pos, mut tris) = (Vec::new(), Vec::new());
        let mut tri = |pos: &mut Vec<Point3>, t: [Point3; 3]| {
            let b = pos.len() as u32;
            pos.extend(t);
            tris.push([b, b + 1, b + 2]);
        };
        for j in 0..6 {
            for i in 0..6 {
                let (x, y) = (-0.6 + 0.2 * i as f32, -0.6 + 0.2 * j as f32);
                let t = [[x, y, 0.0], [x + 0.2, y, 0.0], [x, y + 0.2, 0.05]];
                tri(&mut pos, t);
                tri(&mut pos, t);
            }
        }
        tri(&mut pos, [[0.0, 0.0, 0.5], [0.5, 0.5, 0.5], [1.0, 1.0, 0.5]]);
        tri(&mut pos, [[0.2, 0.2, 0.3]; 3]);
        tri(&mut pos, [[-0.4, 0.1, 0.2], [-0.4, 0.1, 0.2], [0.4, 0.1, 0.2]]);
        tri(&mut pos, [[1e6, 1e6, 0.0], [1e6 + 1.0, 1e6, 0.0], [1e6, 1e6 + 1.0, 0.0]]);
        tri(&mut pos, [[3e38, -3e38, 1.0], [-3e38, 3e38, 1.0], [3e38, 3e38, -1.0]]);
        tri(&mut pos, [[f32::INFINITY, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        tri(&mut pos, [[0.0, f32::NEG_INFINITY, 0.1], [0.3, 0.0, 0.1], [0.0, 0.3, 0.1]]);
        tri(&mut pos, [[f32::NAN, 0.0, 0.0], [0.1, 0.1, -0.2], [0.2, -0.1, -0.2]]);
        tri(&mut pos, [[f32::NAN; 3], [f32::NAN; 3], [f32::NAN; 3]]);
        (pos, tris)
    }

    #[test]
    fn new_par_is_the_tree_of_new() {
        let (pos, tris) = sphere();
        let (a, b) = (Bvh::new(&pos, &tris), Bvh::new_par(&pos, &tris, 16));
        let vbits = |v: &[[Point3; 3]]| -> Vec<[[u32; 3]; 3]> {
            v.iter().map(|t| t.map(|p| p.map(f32::to_bits))).collect()
        };
        assert_eq!(a.tri_id, b.tri_id);
        assert_eq!(vbits(&a.verts), vbits(&b.verts));
        assert_eq!(a.nodes.len(), b.nodes.len());
        let nbits = |n: &Node| (n.min.map(f32::to_bits), n.max.map(f32::to_bits), n.first, n.count);
        for (x, y) in a.nodes.iter().zip(&b.nodes) {
            assert_eq!(nbits(x), nbits(y));
        }
    }

    #[test]
    fn parallel_build_is_the_serial_tree() {
        // A sphere fine enough that every level splits in parallel at a
        // small threshold: the layout must not depend on it.
        let (pos, tris) = sphere();
        let mk = |par_min| {
            let verts: Vec<[Point3; 3]> = tris.iter().map(|t| t.map(|v| pos[v as usize])).collect();
            let ids = (0..tris.len() as u32).collect();
            Bvh::build_with(verts, ids, par_min, par_min)
        };
        let (a, b) = (mk(usize::MAX), mk(8));
        assert_eq!(a.tri_id, b.tri_id);
        assert_eq!(a.verts, b.verts);
        assert_eq!(a.nodes.len(), b.nodes.len());
        for (x, y) in a.nodes.iter().zip(&b.nodes) {
            assert_eq!(
                (x.min, x.max, x.first, x.count),
                (y.min, y.max, y.first, y.count)
            );
        }
    }

    #[test]
    fn degenerate_inputs() {
        let empty = Bvh::new(&[], &[]);
        assert!(empty.closest_point([0.0; 3], f32::INFINITY).is_none());
        assert!(!empty.intersect_any([0.0; 3], [1.0, 0.0, 0.0], 0.0, 1.0));
        // Many identical triangles (all centroids equal) and a zero-area one.
        let pos = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [2.0, 0.0, 0.0],
        ];
        let mut tris = vec![[0, 1, 2]; 40];
        tris.push([0, 1, 3]);
        let bvh = Bvh::new(&pos, &tris);
        let h = bvh.closest_point([0.2, 0.2, 1.0], f32::INFINITY).unwrap();
        assert!((h.dist2 - 1.0).abs() < 1e-6);
        assert!(bvh.intersect_any([0.2, 0.2, 1.0], [0.0, 0.0, -2.0], 0.0, 1.0));
        let h = bvh.closest_point([3.0, 0.0, 0.0], f32::INFINITY).unwrap();
        assert!((h.dist2 - 1.0).abs() < 1e-6);
    }
}
