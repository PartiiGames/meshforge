//! A 4-wide BVH for bake rays ("QBVH": Dammertz, Hanika and Keller,
//! "Shallow bounding volume hierarchies for fast SIMD ray tracing of
//! incoherent rays", EGSR 2008; Wald et al., "Getting rid of packets",
//! 2008).
//!
//! Built by collapsing the crate's binary SAH BVH ([`Bvh`]): every
//! interior node takes up to four descendants, repeatedly opening the
//! child with the largest surface area. Nodes store their four child boxes
//! as structure-of-arrays (`[[f32; 4]; 3]`), so one ray is tested against
//! four boxes in lane-wise loops the compiler turns into 4-wide SIMD; leaves
//! (at most four triangles, the binary tree's leaf size) are stored the same
//! way and tested four at a time (Möller–Trumbore, the binary BVH's exact
//! formula and edge tolerance, so any-hit answers match it). Single rays,
//! no packets: bake rays from one texel go in every direction.

use crate::math::{Point3, Vec3};
use crate::weights::bvh::{Bvh, RayHit, MAX_LEAF};

const LEAF: u32 = 1 << 31;
const NONE: u32 = u32::MAX;
/// Edge tolerance of the triangle test (as `weights::bvh`).
const TOL: f32 = 1e-6;

#[derive(Clone, Copy, Debug)]
struct Node4 {
    bmin: [[f32; 4]; 3],
    bmax: [[f32; 4]; 3],
    /// Interior child: node index; leaf: `LEAF | packet`; empty: `NONE`.
    child: [u32; 4],
}

#[derive(Clone, Copy, Debug)]
struct Packet {
    v0: [[f32; 4]; 3],
    e1: [[f32; 4]; 3],
    e2: [[f32; 4]; 3],
    /// Input triangle index per lane (`NONE` for padding).
    id: [u32; 4],
}

/// A 4-wide BVH over a triangle list.
#[derive(Clone, Debug, Default)]
pub struct Bvh4 {
    nodes: Vec<Node4>,
    packets: Vec<Packet>,
}

/// Rays per [`Bvh4::intersect_any_fan`] call.
pub(crate) const FAN: usize = 64;

/// Live lanes from which a box or triangle test runs over every lane at
/// once instead of lane by lane.
const DENSE_MIN: u32 = 12;

/// Packs one 0/1 byte per lane into a mask (bit `r` = lane `r`): eight
/// lanes at a time, one multiply moves byte `j`'s low bit to bit `56 + j`
/// (the partial products never collide or carry into the top byte).
#[inline(always)]
fn pack(ok: &[u8; FAN]) -> u64 {
    let mut bits = 0u64;
    for (g, c) in ok.chunks_exact(8).enumerate() {
        let x = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
        bits |= (x.wrapping_mul(0x0102_0408_1020_4080) >> 56) << (8 * g);
    }
    bits
}

/// Up to [`FAN`] ray directions sharing one origin, structure-of-arrays,
/// with their safe inverses.
#[derive(Clone)]
pub(crate) struct Fan {
    d: [[f32; FAN]; 3],
    inv: [[f32; FAN]; 3],
    len: usize,
}

impl Default for Fan {
    fn default() -> Self {
        Fan { d: [[0.0; FAN]; 3], inv: [[1.0; FAN]; 3], len: 0 }
    }
}

impl Fan {
    /// Empties the fan. The old lanes keep their values; nothing reads a
    /// lane at or past `len` (the traversal masks them out).
    pub(crate) fn clear(&mut self) {
        self.len = 0;
    }

    /// Number of rays.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Adds a direction; false (and nothing added) when full. A zero, NaN
    /// or infinite component is allowed: it gets the same safe inverse as a
    /// single ray's, so the lane's answer is [`Bvh4::intersect_any`]'s
    /// (a NaN direction never hits).
    #[inline(always)]
    pub(crate) fn push(&mut self, d: Vec3) -> bool {
        if self.len == FAN {
            return false;
        }
        for a in 0..3 {
            self.d[a][self.len] = d[a];
            self.inv[a][self.len] = safe_inv(d[a]);
        }
        self.len += 1;
        true
    }

    /// Slab test of every lane against one box, given `box - origin`
    /// (`lo`, `hi`): the mask of lanes whose ray enters it within
    /// `[t_min, t_max]` (lanes past `len` hold harmless filler).
    #[inline(always)]
    fn boxes_dense(&self, lo: [f32; 3], hi: [f32; 3], t_min: f32, t_max: f32) -> u64 {
        let mut tn = [t_min; FAN];
        let mut tf = [t_max; FAN];
        for a in 0..3 {
            for r in 0..FAN {
                let t1 = lo[a] * self.inv[a][r];
                let t2 = hi[a] * self.inv[a][r];
                let (l, h) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
                tn[r] = if l > tn[r] { l } else { tn[r] };
                tf[r] = if h < tf[r] { h } else { tf[r] };
            }
        }
        let mut ok = [0u8; FAN];
        for r in 0..FAN {
            ok[r] = (tn[r] <= tf[r]) as u8;
        }
        pack(&ok)
    }

    /// [`Fan::boxes_dense`] for the lanes in `m` only, one at a time.
    #[inline(always)]
    fn boxes_sparse(&self, lo: [f32; 3], hi: [f32; 3], t_min: f32, t_max: f32, m: u64) -> u64 {
        let mut bits = 0u64;
        let mut rest = m;
        while rest != 0 {
            let r = rest.trailing_zeros() as usize;
            rest &= rest - 1;
            let (mut tn, mut tf) = (t_min, t_max);
            for a in 0..3 {
                let t1 = lo[a] * self.inv[a][r];
                let t2 = hi[a] * self.inv[a][r];
                let (l, h) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
                tn = if l > tn { l } else { tn };
                tf = if h < tf { h } else { tf };
            }
            bits |= ((tn <= tf) as u64) << r;
        }
        bits
    }

    /// Möller–Trumbore of the lanes in `m` against a packet's triangles:
    /// the mask of lanes that hit one ([`Bvh4::tris`]' arithmetic, with
    /// the origin-only terms computed once per triangle).
    #[inline(always)]
    fn tris(&self, p: &Packet, o: Point3, t_min: f32, t_max: f32, m: u64) -> u64 {
        let mut bits = 0u64;
        for k in 0..4 {
            if p.id[k] == NONE {
                continue;
            }
            let e1 = [p.e1[0][k], p.e1[1][k], p.e1[2][k]];
            let e2 = [p.e2[0][k], p.e2[1][k], p.e2[2][k]];
            let tv = [o[0] - p.v0[0][k], o[1] - p.v0[1][k], o[2] - p.v0[2][k]];
            let qv = [tv[1] * e1[2] - tv[2] * e1[1], tv[2] * e1[0] - tv[0] * e1[2], tv[0] * e1[1] - tv[1] * e1[0]];
            let tq = e2[0] * qv[0] + e2[1] * qv[1] + e2[2] * qv[2];
            let live = m & !bits;
            if live.count_ones() >= DENSE_MIN {
                // Every lane at once (the compiler vectorises the loop),
                // then keep the live ones.
                let mut ok = [0u8; FAN];
                for r in 0..FAN {
                    let d = [self.d[0][r], self.d[1][r], self.d[2][r]];
                    let pv = [d[1] * e2[2] - d[2] * e2[1], d[2] * e2[0] - d[0] * e2[2], d[0] * e2[1] - d[1] * e2[0]];
                    let det = e1[0] * pv[0] + e1[1] * pv[1] + e1[2] * pv[2];
                    let inv = 1.0 / det;
                    let u = (tv[0] * pv[0] + tv[1] * pv[1] + tv[2] * pv[2]) * inv;
                    let w = (d[0] * qv[0] + d[1] * qv[1] + d[2] * qv[2]) * inv;
                    let t = tq * inv;
                    ok[r] = ((det != 0.0)
                        & det.is_finite()
                        & (-TOL..=1.0 + TOL).contains(&u)
                        & (w >= -TOL)
                        & (u + w <= 1.0 + TOL)
                        & (t > t_min)
                        & (t < t_max)) as u8;
                }
                bits |= pack(&ok) & live;
                continue;
            }
            let mut rest = live;
            while rest != 0 {
                let r = rest.trailing_zeros() as usize;
                rest &= rest - 1;
                let d = [self.d[0][r], self.d[1][r], self.d[2][r]];
                let pv = [d[1] * e2[2] - d[2] * e2[1], d[2] * e2[0] - d[0] * e2[2], d[0] * e2[1] - d[1] * e2[0]];
                let det = e1[0] * pv[0] + e1[1] * pv[1] + e1[2] * pv[2];
                let inv = 1.0 / det;
                let u = (tv[0] * pv[0] + tv[1] * pv[1] + tv[2] * pv[2]) * inv;
                let w = (d[0] * qv[0] + d[1] * qv[1] + d[2] * qv[2]) * inv;
                let t = tq * inv;
                let ok = (det != 0.0)
                    & det.is_finite()
                    & (-TOL..=1.0 + TOL).contains(&u)
                    & (w >= -TOL)
                    & (u + w <= 1.0 + TOL)
                    & (t > t_min)
                    & (t < t_max);
                bits |= (ok as u64) << r;
            }
        }
        bits
    }
}

/// Traversal stack: a fixed array, spilling to the heap past its size, so
/// a deep tree (degenerate input) never drops a node.
struct Stack<T: Copy, const N: usize> {
    buf: [T; N],
    sp: usize,
    spill: Vec<T>,
}

impl<T: Copy, const N: usize> Stack<T, N> {
    #[inline]
    fn new(fill: T) -> Self {
        Stack { buf: [fill; N], sp: 0, spill: Vec::new() }
    }

    #[inline]
    fn push(&mut self, v: T) {
        if self.sp < N {
            self.buf[self.sp] = v;
            self.sp += 1;
        } else {
            self.spill.push(v);
        }
    }

    /// Last pushed first: the spill (filled only once the array is full)
    /// empties before the array.
    #[inline]
    fn pop(&mut self) -> Option<T> {
        if let Some(v) = self.spill.pop() {
            return Some(v);
        }
        if self.sp == 0 {
            return None;
        }
        self.sp -= 1;
        Some(self.buf[self.sp])
    }
}

#[inline]
fn half_area(min: [f32; 3], max: [f32; 3]) -> f32 {
    let d = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    d[0] * d[1] + d[1] * d[2] + d[2] * d[0]
}

/// `1 / x`, kept finite (sign of `x`, ±1e30 for zero or subnormal) so slab
/// products never make NaN.
#[inline]
fn safe_inv(x: f32) -> f32 {
    let r = 1.0 / x;
    if r.is_finite() {
        r
    } else {
        1e30f32.copysign(x)
    }
}

/// Sorts up to four `(distance, child)` far to near (insertion sort).
#[inline]
fn sort_far_first(v: &mut [(f32, u32)]) {
    for i in 1..v.len() {
        let mut j = i;
        while j > 0 && v[j - 1].0 < v[j].0 {
            v.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// A built child: its code and bounds.
type Built = (u32, [f32; 3], [f32; 3]);

/// Builder state of [`Bvh4::new_linear`].
struct Linear<'a> {
    positions: &'a [Point3],
    tris: &'a [[u32; 3]],
    /// `(morton << 32) | triangle`, sorted.
    keys: &'a [u64],
}

/// Ranges at least this large are split at the top of the tree; smaller
/// ones are built as separate jobs (in parallel with rayon), then appended
/// in order, so the tree is the same for any thread count.
const LINEAR_JOB_MIN: usize = 1 << 14;

impl Linear<'_> {
    fn tri(&self, k: usize) -> u32 {
        self.keys[k] as u32
    }

    /// Split point of `s..e` at the highest differing Morton bit (middle if
    /// all codes are equal).
    fn split(&self, s: usize, e: usize) -> usize {
        let (a, b) = (self.keys[s] >> 32, self.keys[e - 1] >> 32);
        if a == b {
            return (s + e) / 2;
        }
        let bit = 63 - (a ^ b).leading_zeros();
        // First index whose code has `bit` set (codes are sorted).
        let (mut lo, mut hi) = (s, e - 1);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if (self.keys[mid] >> 32) >> bit & 1 == 1 {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo.clamp(s + 1, e - 1)
    }

    /// Two levels of splits of `s..e` (more than four triangles): up to four
    /// child ranges. At most 16 triangles are cut into runs of 4 in Morton
    /// order instead, so leaves are full (bit splits left them ~70 % full:
    /// more packets and boxes per ray).
    fn quarter(&self, s: usize, e: usize) -> Vec<(usize, usize)> {
        if e - s <= 16 {
            return (s..e).step_by(4).map(|a| (a, (a + 4).min(e))).collect();
        }
        let m = self.split(s, e);
        let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(4);
        for (a, b) in [(s, m), (m, e)] {
            if b - a > 4 {
                let mm = self.split(a, b);
                ranges.push((a, mm));
                ranges.push((mm, b));
            } else {
                ranges.push((a, b));
            }
        }
        ranges
    }

    /// The top of the tree, down to ranges smaller than
    /// [`LINEAR_JOB_MIN`]: their nodes go into `out` (pre-order), each
    /// smaller range becomes a job `(start, end)` in `jobs`, and its slot is
    /// recorded in `slots` (node, child) to be filled once the job is built.
    /// Returns the node's index.
    fn build_top(&self, s: usize, e: usize, out: &mut Bvh4, jobs: &mut Vec<(usize, usize)>, slots: &mut Vec<(usize, usize)>) -> u32 {
        let at = out.nodes.len();
        out.nodes.push(Node4 { bmin: [[0.0; 4]; 3], bmax: [[0.0; 4]; 3], child: [NONE; 4] });
        for (k, (a, b)) in self.quarter(s, e).into_iter().enumerate() {
            if b - a >= LINEAR_JOB_MIN {
                let c = self.build_top(a, b, out, jobs, slots);
                out.nodes[at].child[k] = c;
            } else {
                jobs.push((a, b));
                slots.push((at, k));
            }
        }
        at as u32
    }

    /// Builds the whole tree: the top serially, the jobs (in parallel with
    /// rayon) each into a tree of its own, appended once in job order, then
    /// the top's boxes from their children, deepest first.
    fn build_jobs(&self, out: &mut Bvh4) {
        let (mut jobs, mut slots) = (Vec::new(), Vec::new());
        self.build_top(0, self.keys.len(), out, &mut jobs, &mut slots);
        let top = out.nodes.len();
        let one = |&(a, b): &(usize, usize)| {
            let mut sub = Bvh4::default();
            let r = self.build(a, b, &mut sub);
            (sub, r)
        };
        #[cfg(feature = "rayon")]
        let parts: Vec<(Bvh4, Built)> = {
            use rayon::prelude::*;
            jobs.par_iter().map(one).collect()
        };
        #[cfg(not(feature = "rayon"))]
        let parts: Vec<(Bvh4, Built)> = jobs.iter().map(one).collect();
        // Job `j`'s nodes go after the top's and every earlier job's, its
        // packets after the earlier jobs', with child
        // codes shifted by those offsets.
        let (mut node_off, mut pack_off) = (
            Vec::with_capacity(parts.len() + 1),
            Vec::with_capacity(parts.len() + 1),
        );
        // The top holds interior nodes only.
        assert!(out.packets.is_empty());
        let (mut no, mut po) = (top, 0);
        for (sub, _) in &parts {
            node_off.push(no);
            pack_off.push(po);
            no += sub.nodes.len();
            po += sub.packets.len();
        }
        node_off.push(no);
        pack_off.push(po);
        let fix = |c: u32, j: usize| -> u32 {
            if c == NONE {
                c
            } else if c & LEAF != 0 {
                LEAF | ((c & !LEAF) + pack_off[j] as u32)
            } else {
                c + node_off[j] as u32
            }
        };
        // Built in place, in parallel with rayon (each element written once;
        // a serial append copied ~160 MB for a 2M-triangle source).
        let job_of = |off: &[usize], i: usize| off.partition_point(|&o| o <= i) - 1;
        let node_at = |i: usize| -> Node4 {
            if i < top {
                return out.nodes[i];
            }
            let j = job_of(&node_off, i);
            let mut nd = parts[j].0.nodes[i - node_off[j]];
            nd.child = nd.child.map(|c| fix(c, j));
            nd
        };
        let packet_at = |i: usize| -> Packet {
            let j = job_of(&pack_off, i);
            parts[j].0.packets[i - pack_off[j]]
        };
        #[cfg(feature = "rayon")]
        let (nodes, packets): (Vec<Node4>, Vec<Packet>) = {
            use rayon::prelude::*;
            rayon::join(
                || (0..no).into_par_iter().map(node_at).collect(),
                || (0..po).into_par_iter().map(packet_at).collect(),
            )
        };
        #[cfg(not(feature = "rayon"))]
        let (nodes, packets): (Vec<Node4>, Vec<Packet>) = (
            (0..no).map(node_at).collect(),
            (0..po).map(packet_at).collect(),
        );
        out.nodes = nodes;
        out.packets = packets;
        for (j, ((_, (code, mn, mx)), &(at, k))) in parts.iter().zip(&slots).enumerate() {
            let slot = &mut out.nodes[at];
            slot.child[k] = fix(*code, j);
            for a in 0..3 {
                slot.bmin[a][k] = mn[a];
                slot.bmax[a][k] = mx[a];
            }
        }
        // Top nodes come before their top children (pre-order): fill boxes
        // from the last one back.
        for at in (0..top).rev() {
            for k in 0..4 {
                let c = out.nodes[at].child[k];
                if c == NONE || c & LEAF != 0 || c as usize >= top {
                    continue;
                }
                let ch = out.nodes[c as usize];
                let (mut mn, mut mx) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                for j in 0..4 {
                    if ch.child[j] == NONE {
                        continue;
                    }
                    for a in 0..3 {
                        mn[a] = mn[a].min(ch.bmin[a][j]);
                        mx[a] = mx[a].max(ch.bmax[a][j]);
                    }
                }
                for a in 0..3 {
                    out.nodes[at].bmin[a][k] = mn[a];
                    out.nodes[at].bmax[a][k] = mx[a];
                }
            }
        }
    }

    /// Builds `s..e` into `out` (pre-order: a node's index is taken before
    /// its children's); returns its child code and bounds.
    fn build(&self, s: usize, e: usize, out: &mut Bvh4) -> Built {
        if e - s <= 4 {
            let mut p = Packet { v0: [[0.0; 4]; 3], e1: [[0.0; 4]; 3], e2: [[0.0; 4]; 3], id: [NONE; 4] };
            let (mut mn, mut mx) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for (k, idx) in (s..e).enumerate() {
                let i = self.tri(idx);
                let v = self.tris[i as usize].map(|j| self.positions[j as usize]);
                for a in 0..3 {
                    p.v0[a][k] = v[0][a];
                    p.e1[a][k] = v[1][a] - v[0][a];
                    p.e2[a][k] = v[2][a] - v[0][a];
                    for q in &v {
                        mn[a] = mn[a].min(q[a]);
                        mx[a] = mx[a].max(q[a]);
                    }
                }
                p.id[k] = i;
            }
            out.packets.push(p);
            return (LEAF | (out.packets.len() - 1) as u32, mn, mx);
        }
        let ranges = self.quarter(s, e);
        let at = out.nodes.len();
        out.nodes.push(Node4 { bmin: [[0.0; 4]; 3], bmax: [[0.0; 4]; 3], child: [NONE; 4] });
        let mut kids: Vec<Built> = Vec::with_capacity(4);
        for &(a, b) in &ranges {
            kids.push(self.build(a, b, out));
        }
        let (mut mn, mut mx) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        let mut node = Node4 { bmin: [[0.0; 4]; 3], bmax: [[0.0; 4]; 3], child: [NONE; 4] };
        for (k, &(code, cmn, cmx)) in kids.iter().enumerate() {
            node.child[k] = code;
            for a in 0..3 {
                node.bmin[a][k] = cmn[a];
                node.bmax[a][k] = cmx[a];
                mn[a] = mn[a].min(cmn[a]);
                mx[a] = mx[a].max(cmx[a]);
            }
        }
        out.nodes[at] = node;
        (at as u32, mn, mx)
    }
}

impl Bvh4 {
    /// Builds over the triangles `tris` of `positions` (out-of-range
    /// triangles are skipped, as in [`Bvh::new`]).
    pub fn new(positions: &[Point3], tris: &[[u32; 3]]) -> Bvh4 {
        Self::from_binary(&Bvh::new(positions, tris))
    }

    /// Collapses a binary BVH.
    pub fn from_binary(b: &Bvh) -> Bvh4 {
        let mut out = Bvh4::default();
        if b.num_nodes() == 0 {
            return out;
        }
        let (verts, ids) = b.leaf_triangles();
        let (_, _, _, root_count) = b.node(0);
        if root_count > 0 {
            // A single leaf: one node with one slot.
            let mut n = Node4 { bmin: [[0.0; 4]; 3], bmax: [[0.0; 4]; 3], child: [NONE; 4] };
            let (mn, mx, first, count) = b.node(0);
            for a in 0..3 {
                n.bmin[a][0] = mn[a];
                n.bmax[a][0] = mx[a];
            }
            n.child[0] = LEAF | out.leaf(verts, ids, first, count);
            out.nodes.push(n);
            return out;
        }
        out.collapse(b, 0, verts, ids);
        out
    }

    /// Builds directly from Morton-ordered triangle centroids (a linear
    /// BVH: Lauterbach et al., "Fast BVH construction on GPUs", 2009;
    /// Karras, "Maximizing parallelism in the construction of BVHs", 2012):
    /// one sort, then ranges split at their highest differing Morton bit,
    /// two levels per 4-wide node (codes on the bounding cube, so a thin
    /// axis is not split as often as a wide one; ranges of at most 16
    /// triangles cut into full leaves of 4; only the normal bake uses it:
    /// AO, thickness, curvature and lightmaps build the SAH tree with
    /// [`Bvh4::new`]). Several times faster to build than the
    /// SAH tree, with somewhat slower traversal for incoherent rays: for
    /// bakes whose cost is the build (normal maps from a dense source).
    /// The tree depends only on the input, not on the thread count.
    pub fn new_linear(positions: &[Point3], tris: &[[u32; 3]]) -> Bvh4 {
        let n = positions.len();
        let ok = |i: &u32| tris[*i as usize].iter().all(|&v| (v as usize) < n);
        // In parallel with rayon (order kept; min / max are exact in any
        // order, so the keys and the tree do not depend on the thread count;
        // a -0.0 / 0.0 tie may pick either zero, which quantises the same).
        #[cfg(feature = "rayon")]
        let valid: Vec<u32> = {
            use rayon::prelude::*;
            (0..tris.len() as u32).into_par_iter().filter(ok).collect()
        };
        #[cfg(not(feature = "rayon"))]
        let valid: Vec<u32> = (0..tris.len() as u32).filter(ok).collect();
        if valid.is_empty() {
            return Bvh4::default();
        }
        let cen = |i: u32| -> [f32; 3] {
            let t = tris[i as usize];
            let (a, b, c) = (positions[t[0] as usize], positions[t[1] as usize], positions[t[2] as usize]);
            [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0, (a[2] + b[2] + c[2]) / 3.0]
        };
        type Range3 = ([f32; 3], [f32; 3]);
        let empty: Range3 = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        let grow = |(mut lo, mut hi): Range3, c: [f32; 3]| -> Range3 {
            for a in 0..3 {
                lo[a] = lo[a].min(c[a]);
                hi[a] = hi[a].max(c[a]);
            }
            (lo, hi)
        };
        #[cfg(feature = "rayon")]
        let (lo, hi) = {
            use rayon::prelude::*;
            let join = |a: Range3, b: Range3| -> Range3 {
                (
                    std::array::from_fn(|k| a.0[k].min(b.0[k])),
                    std::array::from_fn(|k| a.1[k].max(b.1[k])),
                )
            };
            valid
                .par_iter()
                .fold(|| empty, |r, &i| grow(r, cen(i)))
                .reduce(|| empty, join)
        };
        #[cfg(not(feature = "rayon"))]
        let (lo, hi) = valid.iter().fold(empty, |r, &i| grow(r, cen(i)));
        // One scale for all axes (the bounding cube): a per-axis scale
        // stretched thin axes (a terrain's height) to 10 bits like the
        // wide ones, so the tree split them as often and traversal of the
        // normal bake's short rays was ~15 % slower.
        let emax = (0..3)
            .map(|a| hi[a] - lo[a])
            .filter(|e| e.is_finite())
            .fold(0.0f32, f32::max);
        let scale: [f32; 3] = std::array::from_fn(|a| {
            if hi[a] > lo[a] && emax.is_finite() && emax > 0.0 {
                1023.0 / emax
            } else {
                0.0
            }
        });
        let spread = |x: u32| -> u64 {
            // 10 bits -> every third bit of 30.
            let mut x = (x & 0x3ff) as u64;
            x = (x | (x << 16)) & 0x0300_00ff;
            x = (x | (x << 8)) & 0x0300_f00f;
            x = (x | (x << 4)) & 0x030c_30c3;
            (x | (x << 2)) & 0x0924_9249
        };
        let key = |i: u32| -> u64 {
            let c = cen(i);
            let q: [u32; 3] = std::array::from_fn(|a| (((c[a] - lo[a]) * scale[a]) as u32).min(1023));
            let code = spread(q[0]) | (spread(q[1]) << 1) | (spread(q[2]) << 2);
            (code << 32) | i as u64
        };
        #[cfg(feature = "rayon")]
        let mut keys: Vec<u64> = {
            use rayon::prelude::*;
            let mut k: Vec<u64> = valid.par_iter().map(|&i| key(i)).collect();
            k.par_sort_unstable();
            k
        };
        #[cfg(not(feature = "rayon"))]
        let mut keys: Vec<u64> = {
            let mut k: Vec<u64> = valid.iter().map(|&i| key(i)).collect();
            k.sort_unstable();
            k
        };
        keys.shrink_to_fit();
        let ctx = Linear { positions, tris, keys: &keys };
        let mut out = Bvh4::default();
        if keys.len() >= LINEAR_JOB_MIN {
            ctx.build_jobs(&mut out);
            return out;
        }
        let (code, bmin, bmax) = ctx.build(0, keys.len(), &mut out);
        if code & LEAF != 0 {
            // A single leaf: wrap it in one node.
            let mut node = Node4 { bmin: [[0.0; 4]; 3], bmax: [[0.0; 4]; 3], child: [NONE; 4] };
            for a in 0..3 {
                node.bmin[a][0] = bmin[a];
                node.bmax[a][0] = bmax[a];
            }
            node.child[0] = code;
            out.nodes.push(node);
        } else if code != 0 {
            // The root must be node 0 (it is: built first, pre-order).
            unreachable!("root not at 0");
        }
        out
    }

    fn leaf(&mut self, verts: &[[Point3; 3]], ids: &[u32], first: u32, count: u32) -> u32 {
        debug_assert!(count as usize <= MAX_LEAF && MAX_LEAF <= 4);
        let mut p = Packet { v0: [[0.0; 4]; 3], e1: [[0.0; 4]; 3], e2: [[0.0; 4]; 3], id: [NONE; 4] };
        for k in 0..count as usize {
            let v = verts[first as usize + k];
            for a in 0..3 {
                p.v0[a][k] = v[0][a];
                p.e1[a][k] = v[1][a] - v[0][a];
                p.e2[a][k] = v[2][a] - v[0][a];
            }
            p.id[k] = ids[first as usize + k];
        }
        self.packets.push(p);
        (self.packets.len() - 1) as u32
    }

    /// Makes a 4-wide node for interior binary node `bi`; returns its index.
    fn collapse(&mut self, b: &Bvh, bi: u32, verts: &[[Point3; 3]], ids: &[u32]) -> u32 {
        let (_, _, first, _) = b.node(bi as usize);
        let mut kids: Vec<u32> = vec![first, first + 1];
        while kids.len() < 4 {
            // Open the interior child with the largest surface area.
            let best = kids
                .iter()
                .enumerate()
                .filter(|(_, &c)| b.node(c as usize).3 == 0)
                .max_by(|(_, &x), (_, &y)| {
                    let (ax, bx, _, _) = b.node(x as usize);
                    let (ay, by, _, _) = b.node(y as usize);
                    half_area(ax, bx).total_cmp(&half_area(ay, by))
                })
                .map(|(i, _)| i);
            let Some(i) = best else { break };
            let c = kids.remove(i);
            let (_, _, f, _) = b.node(c as usize);
            kids.insert(i, f + 1);
            kids.insert(i, f);
        }
        let at = self.nodes.len();
        self.nodes.push(Node4 { bmin: [[0.0; 4]; 3], bmax: [[0.0; 4]; 3], child: [NONE; 4] });
        let mut node = self.nodes[at];
        for (k, &c) in kids.iter().enumerate() {
            let (mn, mx, f, count) = b.node(c as usize);
            for a in 0..3 {
                node.bmin[a][k] = mn[a];
                node.bmax[a][k] = mx[a];
            }
            node.child[k] = if count > 0 { LEAF | self.leaf(verts, ids, f, count) } else { self.collapse(b, c, verts, ids) };
        }
        self.nodes[at] = node;
        at as u32
    }

    /// Entry distances of the ray into the node's four boxes (`f32::INFINITY`
    /// where it misses or the slot is empty).
    #[inline]
    fn boxes(n: &Node4, o: Point3, inv: Vec3, t_min: f32, t_max: f32) -> [f32; 4] {
        let mut tn = [t_min; 4];
        let mut tf = [t_max; 4];
        // Plain compares (not f32::min/max, whose NaN rules block SIMD);
        // inv is finite, so no NaN arises from finite boxes.
        for a in 0..3 {
            for k in 0..4 {
                let t1 = (n.bmin[a][k] - o[a]) * inv[a];
                let t2 = (n.bmax[a][k] - o[a]) * inv[a];
                let (lo, hi) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
                tn[k] = if lo > tn[k] { lo } else { tn[k] };
                tf[k] = if hi < tf[k] { hi } else { tf[k] };
            }
        }
        let mut out = [f32::INFINITY; 4];
        for k in 0..4 {
            out[k] = if (tn[k] <= tf[k]) & (n.child[k] != NONE) { tn[k] } else { f32::INFINITY };
        }
        out
    }

    /// Möller–Trumbore against a packet's four triangles: `(t, u, v)` per
    /// lane, `t = INFINITY` for a miss.
    #[inline]
    fn tris(p: &Packet, o: Point3, d: Vec3, t_min: f32, t_max: f32) -> ([f32; 4], [f32; 4], [f32; 4]) {
        let mut tt = [f32::INFINITY; 4];
        let mut uu = [0.0f32; 4];
        let mut ww = [0.0f32; 4];
        for k in 0..4 {
            let e1 = [p.e1[0][k], p.e1[1][k], p.e1[2][k]];
            let e2 = [p.e2[0][k], p.e2[1][k], p.e2[2][k]];
            let pv = [d[1] * e2[2] - d[2] * e2[1], d[2] * e2[0] - d[0] * e2[2], d[0] * e2[1] - d[1] * e2[0]];
            let det = e1[0] * pv[0] + e1[1] * pv[1] + e1[2] * pv[2];
            let inv = 1.0 / det;
            let tv = [o[0] - p.v0[0][k], o[1] - p.v0[1][k], o[2] - p.v0[2][k]];
            let u = (tv[0] * pv[0] + tv[1] * pv[1] + tv[2] * pv[2]) * inv;
            let qv = [tv[1] * e1[2] - tv[2] * e1[1], tv[2] * e1[0] - tv[0] * e1[2], tv[0] * e1[1] - tv[1] * e1[0]];
            let w = (d[0] * qv[0] + d[1] * qv[1] + d[2] * qv[2]) * inv;
            let t = (e2[0] * qv[0] + e2[1] * qv[1] + e2[2] * qv[2]) * inv;
            // Non-short-circuit `&` so the lanes stay branch-free.
            let ok = (det != 0.0)
                & det.is_finite()
                & (-TOL..=1.0 + TOL).contains(&u)
                & (w >= -TOL)
                & (u + w <= 1.0 + TOL)
                & (t > t_min)
                & (t < t_max);
            tt[k] = if ok { t } else { f32::INFINITY };
            uu[k] = u;
            ww[k] = w;
        }
        (tt, uu, ww)
    }

    /// True if the ray `origin + t·dir` hits a triangle for some `t` in `(t_min, t_max)`.
    pub fn intersect_any(&self, o: Point3, d: Vec3, t_min: f32, t_max: f32) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        let inv = d.map(safe_inv);
        let mut stack = Stack::<u32, 128>::new(0);
        stack.push(0);
        while let Some(ni) = stack.pop() {
            let n = &self.nodes[ni as usize];
            let hit = Self::boxes(n, o, inv, t_min, t_max);
            // Leaves first; interior children pushed far to near, so the
            // nearest (where occluders are likeliest) is visited next.
            let mut order = [(f32::INFINITY, NONE); 4];
            let mut m = 0;
            for k in 0..4 {
                if hit[k] == f32::INFINITY {
                    continue;
                }
                let c = n.child[k];
                if c & LEAF != 0 {
                    let (t, _, _) = Self::tris(&self.packets[(c & !LEAF) as usize], o, d, t_min, t_max);
                    if (t[0] < f32::INFINITY) | (t[1] < f32::INFINITY) | (t[2] < f32::INFINITY) | (t[3] < f32::INFINITY) {
                        return true;
                    }
                } else {
                    order[m] = (hit[k], c);
                    m += 1;
                }
            }
            sort_far_first(&mut order[..m]);
            for &(_, c) in &order[..m] {
                stack.push(c);
            }
        }
        false
    }

    /// Any-hit for a fan of up to [`FAN`] rays sharing one origin (an AO
    /// texel's samples): bit `r` of the result is set when ray `r` hits a
    /// triangle for some `t` in `(t_min, t_max)`. The rays traverse the tree
    /// together, each node carrying the mask of rays still inside it, so a
    /// node's boxes are loaded once for all of them, and the parts of each
    /// test that depend only on the origin (`box - o`; per triangle `o - v0`
    /// and its cross product with `e1`) are computed once. Every ray's
    /// answer is bit-for-bit [`Bvh4::intersect_any`]'s: the same slab and
    /// Möller–Trumbore arithmetic in the same order.
    #[inline(always)]
    pub(crate) fn intersect_any_fan(&self, o: Point3, fan: &Fan, t_min: f32, t_max: f32) -> u64 {
        let n = fan.len.min(FAN);
        if self.nodes.is_empty() || n == 0 {
            return 0;
        }
        let all = if n == FAN { u64::MAX } else { (1u64 << n) - 1 };
        let mut hit = 0u64;
        let mut stack = Stack::<(u32, u64), 128>::new((0, 0));
        stack.push((0, all));
        while let Some((ni, m)) = stack.pop() {
            let m = m & !hit;
            if m == 0 {
                continue;
            }
            let node = &self.nodes[ni as usize];
            for k in 0..4 {
                let c = node.child[k];
                if c == NONE {
                    continue;
                }
                let lo = [0, 1, 2].map(|a| node.bmin[a][k] - o[a]);
                let hi = [0, 1, 2].map(|a| node.bmax[a][k] - o[a]);
                let inside = if m.count_ones() >= DENSE_MIN { fan.boxes_dense(lo, hi, t_min, t_max) & m } else { fan.boxes_sparse(lo, hi, t_min, t_max, m) };
                let inside = inside & !hit;
                if inside == 0 {
                    continue;
                }
                if c & LEAF != 0 {
                    hit |= fan.tris(&self.packets[(c & !LEAF) as usize], o, t_min, t_max, inside);
                    if hit == all {
                        return hit;
                    }
                } else {
                    stack.push((c, inside));
                }
            }
        }
        hit
    }

    /// The nearest hit with `t` in `(t_min, t_max)` (barycentrics as [`Bvh::intersect_closest`]).
    pub fn intersect_closest(&self, o: Point3, d: Vec3, t_min: f32, t_max: f32) -> Option<RayHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = d.map(safe_inv);
        let mut best: Option<RayHit> = None;
        let mut t_far = t_max;
        let mut stack = Stack::<(u32, f32), 128>::new((0, 0.0));
        stack.push((0, t_min));
        while let Some((ni, tn)) = stack.pop() {
            if tn >= t_far {
                continue;
            }
            let n = &self.nodes[ni as usize];
            let hit = Self::boxes(n, o, inv, t_min, t_far);
            // Leaves now; interior children pushed far to near.
            let mut order = [(f32::INFINITY, NONE); 4];
            let mut m = 0;
            for k in 0..4 {
                if hit[k] == f32::INFINITY {
                    continue;
                }
                let c = n.child[k];
                if c & LEAF != 0 {
                    let p = &self.packets[(c & !LEAF) as usize];
                    let (t, u, w) = Self::tris(p, o, d, t_min, t_far);
                    for j in 0..4 {
                        if t[j] < t_far {
                            t_far = t[j];
                            best = Some(RayHit { t: t[j], tri: p.id[j], bary: [1.0 - u[j] - w[j], u[j], w[j]] });
                        }
                    }
                } else {
                    order[m] = (hit[k], c);
                    m += 1;
                }
            }
            sort_far_first(&mut order[..m]);
            for &(t, c) in &order[..m] {
                if t < t_far {
                    stack.push((c, t));
                }
            }
        }
        best
    }
}

/// An 8-wide node: one ray tests all eight child boxes at once (two
/// 4-wide steps on baseline x86-64, one with AVX2).
#[derive(Clone, Copy, Debug)]
struct Node8 {
    bmin: [[f32; 8]; 3],
    bmax: [[f32; 8]; 3],
    /// As [`Node4::child`].
    child: [u32; 8],
}

/// An 8-wide BVH: the same SAH binary tree and the same 4-triangle leaf
/// packets as [`Bvh4::new`], collapsed three levels per node instead of
/// two, so single rays visit fewer nodes.
#[derive(Clone, Debug, Default)]
pub struct Bvh8 {
    nodes: Vec<Node8>,
    packets: Vec<Packet>,
}

impl Bvh8 {
    /// Builds over the triangles `tris` of `positions` (as [`Bvh4::new`]).
    pub fn new(positions: &[Point3], tris: &[[u32; 3]]) -> Bvh8 {
        Self::from_binary(&Bvh::new(positions, tris))
    }

    /// Collapses a binary BVH.
    pub fn from_binary(b: &Bvh) -> Bvh8 {
        let mut out = Bvh8::default();
        if b.num_nodes() == 0 {
            return out;
        }
        let (verts, ids) = b.leaf_triangles();
        let (mn, mx, first, count) = b.node(0);
        if count > 0 {
            let mut n = Node8 { bmin: [[0.0; 8]; 3], bmax: [[0.0; 8]; 3], child: [NONE; 8] };
            for a in 0..3 {
                n.bmin[a][0] = mn[a];
                n.bmax[a][0] = mx[a];
            }
            n.child[0] = LEAF | out.leaf(verts, ids, first, count);
            out.nodes.push(n);
            return out;
        }
        out.collapse(b, 0, verts, ids);
        out
    }

    fn leaf(&mut self, verts: &[[Point3; 3]], ids: &[u32], first: u32, count: u32) -> u32 {
        let mut p = Packet { v0: [[0.0; 4]; 3], e1: [[0.0; 4]; 3], e2: [[0.0; 4]; 3], id: [NONE; 4] };
        for k in 0..count as usize {
            let v = verts[first as usize + k];
            for a in 0..3 {
                p.v0[a][k] = v[0][a];
                p.e1[a][k] = v[1][a] - v[0][a];
                p.e2[a][k] = v[2][a] - v[0][a];
            }
            p.id[k] = ids[first as usize + k];
        }
        self.packets.push(p);
        (self.packets.len() - 1) as u32
    }

    /// Makes an 8-wide node for interior binary node `bi` (opening the
    /// largest interior child until there are eight); returns its index.
    fn collapse(&mut self, b: &Bvh, bi: u32, verts: &[[Point3; 3]], ids: &[u32]) -> u32 {
        let (_, _, first, _) = b.node(bi as usize);
        let mut kids: Vec<u32> = vec![first, first + 1];
        while kids.len() < 8 {
            let best = kids
                .iter()
                .enumerate()
                .filter(|(_, &c)| b.node(c as usize).3 == 0)
                .max_by(|(_, &x), (_, &y)| {
                    let (ax, bx, _, _) = b.node(x as usize);
                    let (ay, by, _, _) = b.node(y as usize);
                    half_area(ax, bx).total_cmp(&half_area(ay, by))
                })
                .map(|(i, _)| i);
            let Some(i) = best else { break };
            let c = kids.remove(i);
            let (_, _, f, _) = b.node(c as usize);
            kids.insert(i, f + 1);
            kids.insert(i, f);
        }
        let at = self.nodes.len();
        self.nodes.push(Node8 { bmin: [[0.0; 8]; 3], bmax: [[0.0; 8]; 3], child: [NONE; 8] });
        let mut node = self.nodes[at];
        for (k, &c) in kids.iter().enumerate() {
            let (mn, mx, f, count) = b.node(c as usize);
            for a in 0..3 {
                node.bmin[a][k] = mn[a];
                node.bmax[a][k] = mx[a];
            }
            node.child[k] = if count > 0 { LEAF | self.leaf(verts, ids, f, count) } else { self.collapse(b, c, verts, ids) };
        }
        self.nodes[at] = node;
        at as u32
    }

    /// Entry distances into the node's eight boxes (as [`Bvh4::boxes`]).
    #[inline(always)]
    fn boxes(n: &Node8, o: Point3, inv: Vec3, t_min: f32, t_max: f32) -> [f32; 8] {
        let mut tn = [t_min; 8];
        let mut tf = [t_max; 8];
        for a in 0..3 {
            for k in 0..8 {
                let t1 = (n.bmin[a][k] - o[a]) * inv[a];
                let t2 = (n.bmax[a][k] - o[a]) * inv[a];
                let (lo, hi) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
                tn[k] = if lo > tn[k] { lo } else { tn[k] };
                tf[k] = if hi < tf[k] { hi } else { tf[k] };
            }
        }
        let mut out = [f32::INFINITY; 8];
        for k in 0..8 {
            out[k] = if (tn[k] <= tf[k]) & (n.child[k] != NONE) { tn[k] } else { f32::INFINITY };
        }
        out
    }

    /// As [`Bvh4::intersect_any`].
    #[inline(always)]
    pub fn intersect_any(&self, o: Point3, d: Vec3, t_min: f32, t_max: f32) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        let inv = d.map(safe_inv);
        let mut stack = Stack::<u32, 128>::new(0);
        stack.push(0);
        while let Some(ni) = stack.pop() {
            let n = &self.nodes[ni as usize];
            let hit = Self::boxes(n, o, inv, t_min, t_max);
            let mut order = [(f32::INFINITY, NONE); 8];
            let mut m = 0;
            for k in 0..8 {
                if hit[k] == f32::INFINITY {
                    continue;
                }
                let c = n.child[k];
                if c & LEAF != 0 {
                    let (t, _, _) = Bvh4::tris(&self.packets[(c & !LEAF) as usize], o, d, t_min, t_max);
                    if (t[0] < f32::INFINITY) | (t[1] < f32::INFINITY) | (t[2] < f32::INFINITY) | (t[3] < f32::INFINITY) {
                        return true;
                    }
                } else {
                    order[m] = (hit[k], c);
                    m += 1;
                }
            }
            sort_far_first(&mut order[..m]);
            for &(_, c) in &order[..m] {
                stack.push(c);
            }
        }
        false
    }

    /// As [`Bvh4::intersect_closest`].
    #[inline(always)]
    pub fn intersect_closest(&self, o: Point3, d: Vec3, t_min: f32, t_max: f32) -> Option<RayHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = d.map(safe_inv);
        let mut best: Option<RayHit> = None;
        let mut t_far = t_max;
        let mut stack = Stack::<(u32, f32), 128>::new((0, 0.0));
        stack.push((0, t_min));
        while let Some((ni, tn)) = stack.pop() {
            if tn >= t_far {
                continue;
            }
            let n = &self.nodes[ni as usize];
            let hit = Self::boxes(n, o, inv, t_min, t_far);
            let mut order = [(f32::INFINITY, NONE); 8];
            let mut m = 0;
            for k in 0..8 {
                if hit[k] == f32::INFINITY {
                    continue;
                }
                let c = n.child[k];
                if c & LEAF != 0 {
                    let p = &self.packets[(c & !LEAF) as usize];
                    let (t, u, w) = Bvh4::tris(p, o, d, t_min, t_far);
                    for j in 0..4 {
                        if t[j] < t_far {
                            t_far = t[j];
                            best = Some(RayHit { t: t[j], tri: p.id[j], bary: [1.0 - u[j] - w[j], u[j], w[j]] });
                        }
                    }
                } else {
                    order[m] = (hit[k], c);
                    m += 1;
                }
            }
            sort_far_first(&mut order[..m]);
            for &(t, c) in &order[..m] {
                if t < t_far {
                    stack.push((c, t));
                }
            }
        }
        best
    }
}

#[cfg(test)]
mod bvh8_tests {
    use super::tests::rng;
    use super::*;

    /// A bumpy grid of `2 n²` triangles (libm, so the same bits on every
    /// platform) plus `extra` random loose triangles.
    fn scene(n: u32, extra: u32, s: &mut u64) -> (Vec<Point3>, Vec<[u32; 3]>) {
        let (mut pos, mut tris) = (Vec::new(), Vec::new());
        for y in 0..=n {
            for x in 0..=n {
                let (fx, fy) = (x as f32 / n as f32 * 4.0 - 2.0, y as f32 / n as f32 * 4.0 - 2.0);
                pos.push([fx, fy, 0.4 * libm::sinf(fx * 2.0) * libm::cosf(fy * 1.5) + 0.01 * libm::sinf(fx * 37.0)]);
            }
        }
        for y in 0..n {
            for x in 0..n {
                let i = y * (n + 1) + x;
                tris.push([i, i + 1, i + n + 2]);
                tris.push([i, i + n + 2, i + n + 1]);
            }
        }
        for _ in 0..extra {
            let c = [rng(s) * 2.0, rng(s) * 2.0, rng(s)];
            let at = pos.len() as u32;
            for _ in 0..3 {
                pos.push([c[0] + rng(s) * 0.2, c[1] + rng(s) * 0.2, c[2] + rng(s) * 0.2]);
            }
            tris.push([at, at + 1, at + 2]);
        }
        (pos, tris)
    }

    fn hash8(b: &Bvh8) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |x: u32| {
            for byte in x.to_le_bytes() {
                h = (h ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
            }
        };
        for n in &b.nodes {
            for a in 0..3 {
                for k in 0..8 {
                    eat(n.bmin[a][k].to_bits());
                    eat(n.bmax[a][k].to_bits());
                }
            }
            n.child.iter().for_each(|&c| eat(c));
        }
        for p in &b.packets {
            for a in 0..3 {
                for k in 0..4 {
                    eat(p.v0[a][k].to_bits());
                    eat(p.e1[a][k].to_bits());
                    eat(p.e2[a][k].to_bits());
                }
            }
            p.id.iter().for_each(|&i| eat(i));
        }
        h
    }

    /// The 8-wide tree answers every ray exactly as the 4-wide one (same
    /// leaves, same triangle test): closest-hit `t`, triangle and
    /// barycentric bits, and any-hit; on a big scene, tiny ones (a single
    /// leaf, one triangle) and an empty one; with finite, infinite and
    /// empty `t` ranges and axis-parallel directions.
    #[test]
    fn bvh8_answers_like_bvh4() {
        let mut s = 5u64;
        let (big_p, big_t) = scene(60, 300, &mut s);
        let (small_p, small_t) = scene(1, 1, &mut s);
        let one: (Vec<Point3>, Vec<[u32; 3]>) = (vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], vec![[0, 1, 2]]);
        let empty: (Vec<Point3>, Vec<[u32; 3]>) = (vec![], vec![]);
        let key = |h: Option<RayHit>| h.map(|h| (h.t.to_bits(), h.tri, h.bary.map(f32::to_bits)));
        let mut hits = 0;
        for (pos, tris) in [(&big_p, &big_t), (&small_p, &small_t), (&one.0, &one.1), (&empty.0, &empty.1)] {
            let b = Bvh::new(pos, tris);
            let (b4, b8) = (Bvh4::from_binary(&b), Bvh8::from_binary(&b));
            for q in 0..4000 {
                let o = [rng(&mut s) * 2.5, rng(&mut s) * 2.5, rng(&mut s) * 1.5];
                let mut d = [rng(&mut s), rng(&mut s), rng(&mut s)];
                if q % 7 == 0 {
                    d[q % 3] = 0.0;
                }
                let (t0, t1) = match q % 4 {
                    0 => (0.0, f32::INFINITY),
                    1 => (0.0, 0.7),
                    2 => (0.3, 2.0),
                    _ => (1.0, 0.5),
                };
                let c4 = b4.intersect_closest(o, d, t0, t1);
                hits += c4.is_some() as u32;
                assert_eq!(key(c4), key(b8.intersect_closest(o, d, t0, t1)), "closest, query {q}");
                assert_eq!(b4.intersect_any(o, d, t0, t1), b8.intersect_any(o, d, t0, t1), "any, query {q}");
            }
        }
        assert!(hits > 800, "{hits}");
    }

    /// The 8-wide tree's layout is pinned (same on every platform).
    #[test]
    fn bvh8_is_pinned() {
        let mut s = 11u64;
        let (pos, tris) = scene(120, 500, &mut s);
        let b = Bvh8::new(&pos, &tris);
        let got = (b.nodes.len(), b.packets.len(), hash8(&b));
        assert_eq!(got, (2435, 7888, 0x3d4c_14dd_b219_b3f5), "{got:#x?}");
    }
}

#[cfg(all(test, feature = "rayon"))]
mod bvh8_probe {
    use super::tests::rng;
    use super::*;
    use rayon::prelude::*;

    fn pool() -> rayon::ThreadPool {
        rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap()
    }

    /// Times closest and any queries on both trees; reports and compares.
    fn run(name: &str, pos: &[Point3], tris: &[[u32; 3]], rays: &[(Point3, Vec3, f32)]) {
        let b = Bvh::new(pos, tris);
        let (b4, b8) = (Bvh4::from_binary(&b), Bvh8::from_binary(&b));
        let pool = pool();
        let key = |h: Option<RayHit>| h.map(|h| (h.t.to_bits(), h.tri, h.bary.map(f32::to_bits)));
        for round in 0..3 {
            let t0 = std::time::Instant::now();
            let c4: Vec<_> = pool.install(|| rays.par_iter().map(|&(o, d, t)| key(b4.intersect_closest(o, d, 0.0, t))).collect());
            let tc4 = t0.elapsed();
            let t0 = std::time::Instant::now();
            let c8: Vec<_> = pool.install(|| rays.par_iter().map(|&(o, d, t)| key(b8.intersect_closest(o, d, 0.0, t))).collect());
            let tc8 = t0.elapsed();
            let t0 = std::time::Instant::now();
            let a4: Vec<bool> = pool.install(|| rays.par_iter().map(|&(o, d, t)| b4.intersect_any(o, d, 0.0, t)).collect());
            let ta4 = t0.elapsed();
            let t0 = std::time::Instant::now();
            let a8: Vec<bool> = pool.install(|| rays.par_iter().map(|&(o, d, t)| b8.intersect_any(o, d, 0.0, t)).collect());
            let ta8 = t0.elapsed();
            let cd = c4.iter().zip(&c8).filter(|(x, y)| x != y).count();
            let ad = a4.iter().zip(&a8).filter(|(x, y)| x != y).count();
            println!(
                "PROBE8 {name} r{round}: {} rays; closest bvh4 {tc4:?} bvh8 {tc8:?} ({:.2}x); any bvh4 {ta4:?} bvh8 {ta8:?} ({:.2}x); nodes {} vs {}; closest differ {cd}, any differ {ad}",
                rays.len(),
                tc4.as_secs_f64() / tc8.as_secs_f64(),
                ta4.as_secs_f64() / ta8.as_secs_f64(),
                b4.nodes.len(),
                b8.nodes.len()
            );
        }
    }

    /// Grid quads of a rectangle `c + u*i/n + v*j/n` (two triangles each).
    fn quads(pos: &mut Vec<Point3>, tris: &mut Vec<[u32; 3]>, c: Point3, u: Vec3, v: Vec3, n: u32) {
        let base = pos.len() as u32;
        for j in 0..=n {
            for i in 0..=n {
                let (fi, fj) = (i as f32 / n as f32, j as f32 / n as f32);
                pos.push([0, 1, 2].map(|a| c[a] + u[a] * fi + v[a] * fj));
            }
        }
        for j in 0..n {
            for i in 0..n {
                let q = base + j * (n + 1) + i;
                tris.push([q, q + 1, q + n + 2]);
                tris.push([q, q + n + 2, q + n + 1]);
            }
        }
    }

    /// Probe (ignored): 4-wide vs 8-wide single-ray traversal on a room
    /// (lightmap-like incoherent bounce and shadow rays) and a terrain
    /// (normal-bake-like rays).
    /// `cargo test --release --features rayon -p meshforge --lib bvh8_probe -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bvh4_vs_bvh8() {
        let mut s = 99u64;
        // Room: 6 walls (n = 16) and 40 boxes inside.
        let (mut pos, mut tris) = (Vec::new(), Vec::new());
        let (z, o) = ([0.0f32; 3], [2.0f32, 2.0, 2.0]);
        for (c, u, v) in [
            (z, [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]),
            (z, [0.0, 2.0, 0.0], [0.0, 0.0, 2.0]),
            (z, [0.0, 0.0, 2.0], [2.0, 0.0, 0.0]),
            (o, [-2.0, 0.0, 0.0], [0.0, -2.0, 0.0]),
            (o, [0.0, -2.0, 0.0], [0.0, 0.0, -2.0]),
            (o, [0.0, 0.0, -2.0], [-2.0, 0.0, 0.0]),
        ] {
            quads(&mut pos, &mut tris, c, u, v, 16);
        }
        for _ in 0..40 {
            let c = [1.0 + rng(&mut s) * 0.8, 1.0 + rng(&mut s) * 0.8, 0.0];
            let h = 0.1 + rng(&mut s).abs() * 0.5;
            let w = 0.05 + rng(&mut s).abs() * 0.15;
            for (cc, u, v) in [
                ([c[0] - w, c[1] - w, 0.0], [2.0 * w, 0.0, 0.0], [0.0, 0.0, h]),
                ([c[0] - w, c[1] + w, 0.0], [2.0 * w, 0.0, 0.0], [0.0, 0.0, h]),
                ([c[0] - w, c[1] - w, 0.0], [0.0, 2.0 * w, 0.0], [0.0, 0.0, h]),
                ([c[0] + w, c[1] - w, 0.0], [0.0, 2.0 * w, 0.0], [0.0, 0.0, h]),
                ([c[0] - w, c[1] - w, h], [2.0 * w, 0.0, 0.0], [0.0, 2.0 * w, 0.0]),
            ] {
                quads(&mut pos, &mut tris, cc, u, v, 4);
            }
        }
        let rays: Vec<(Point3, Vec3, f32)> = (0..2_000_000)
            .map(|i| {
                let o = [1.0 + rng(&mut s) * 0.99, 1.0 + rng(&mut s) * 0.99, 1.0 + rng(&mut s) * 0.99];
                let d = [rng(&mut s), rng(&mut s), rng(&mut s)];
                // Half bounce rays (to infinity), half shadow rays (finite).
                let t = if i % 2 == 0 { f32::INFINITY } else { 0.2 + rng(&mut s).abs() * 2.0 };
                (o, d, t)
            })
            .collect();
        println!("PROBE8 room: {} triangles", tris.len());
        run("room", &pos, &tris, &rays);
        // Terrain: 2M triangles, rays down from just above (normal-bake-like).
        let n = 1000u32;
        let zf = |x: f32, y: f32| 0.3 * libm::sinf(3.0 * x) * libm::cosf(2.5 * y) + 0.05 * libm::sinf(17.0 * x) * libm::cosf(13.0 * y);
        let (mut pos, mut tris) = (Vec::new(), Vec::new());
        for j in 0..=n {
            for i in 0..=n {
                let (x, y) = (i as f32 / n as f32 * 2.0 - 1.0, j as f32 / n as f32 * 2.0 - 1.0);
                pos.push([x, y, zf(x, y)]);
            }
        }
        for j in 0..n {
            for i in 0..n {
                let q = j * (n + 1) + i;
                tris.push([q, q + 1, q + n + 2]);
                tris.push([q, q + n + 2, q + n + 1]);
            }
        }
        let rays: Vec<(Point3, Vec3, f32)> = (0..1_000_000)
            .map(|_| {
                let (x, y) = (rng(&mut s) * 0.99, rng(&mut s) * 0.99);
                ([x, y, zf(x, y) + 0.05], [rng(&mut s) * 0.2, rng(&mut s) * 0.2, -1.0], 0.15)
            })
            .collect();
        run("terrain", &pos, &tris, &rays);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic pseudo-random values in [-1, 1).
    pub(super) fn rng(seed: &mut u64) -> f32 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }

    #[test]
    fn pack_matches_lane_by_lane() {
        let mut s = 3u64;
        for _ in 0..2000 {
            let mut ok = [0u8; FAN];
            let mut want = 0u64;
            for (r, b) in ok.iter_mut().enumerate() {
                *b = (rng(&mut s) > 0.0) as u8;
                want |= (*b as u64) << r;
            }
            assert_eq!(pack(&ok), want);
        }
        // Every 8-lane pattern in every group.
        for p in 0..256u64 {
            for g in 0..FAN / 8 {
                let mut ok = [0u8; FAN];
                for j in 0..8 {
                    ok[8 * g + j] = (p >> j & 1) as u8;
                }
                assert_eq!(pack(&ok), p << (8 * g), "pattern {p:#x} group {g}");
            }
        }
        assert_eq!(pack(&[1; FAN]), u64::MAX);
        assert_eq!(pack(&[0; FAN]), 0);
    }

    #[test]
    fn matches_the_binary_bvh() {
        let mut s = 7u64;
        let mut pos = Vec::new();
        let mut tris = Vec::new();
        for i in 0..2000u32 {
            let c = [rng(&mut s) * 5.0, rng(&mut s) * 5.0, rng(&mut s) * 5.0];
            for _ in 0..3 {
                pos.push([c[0] + rng(&mut s) * 0.4, c[1] + rng(&mut s) * 0.4, c[2] + rng(&mut s) * 0.4]);
            }
            tris.push([3 * i, 3 * i + 1, 3 * i + 2]);
        }
        let b = Bvh::new(&pos, &tris);
        let b4 = Bvh4::from_binary(&b);
        let mut hits = 0;
        for _ in 0..5000 {
            let o = [rng(&mut s) * 6.0, rng(&mut s) * 6.0, rng(&mut s) * 6.0];
            let mut d = [rng(&mut s), rng(&mut s), rng(&mut s)];
            if hits % 7 == 0 {
                d[1] = 0.0; // axis-parallel components
            }
            let tm = if hits % 3 == 0 { 2.0 } else { f32::INFINITY };
            assert_eq!(b.intersect_any(o, d, 0.0, tm), b4.intersect_any(o, d, 0.0, tm));
            let (x, y) = (b.intersect_closest(o, d, 0.0, tm), b4.intersect_closest(o, d, 0.0, tm));
            assert_eq!(x.map(|h| h.t), y.map(|h| h.t));
            hits += x.is_some() as usize;
        }
        assert!(hits > 500, "{hits}");
    }

    /// A fan answers bit-for-bit like one ray at a time, on a random soup
    /// and on a dense heightfield (rays from just above the surface), for
    /// full and partial fans.
    #[test]
    fn fans_answer_like_single_rays() {
        let mut s = 5u64;
        let mut pos = Vec::new();
        let mut tris = Vec::new();
        for i in 0..1500u32 {
            let c = [rng(&mut s) * 3.0, rng(&mut s) * 3.0, rng(&mut s) * 3.0];
            for _ in 0..3 {
                pos.push([c[0] + rng(&mut s) * 0.5, c[1] + rng(&mut s) * 0.5, c[2] + rng(&mut s) * 0.5]);
            }
            tris.push([3 * i, 3 * i + 1, 3 * i + 2]);
        }
        let n = 40u32;
        let base = pos.len() as u32;
        for y in 0..=n {
            for x in 0..=n {
                let (fx, fy) = (x as f32 / n as f32 * 4.0 - 2.0, y as f32 / n as f32 * 4.0 - 2.0);
                pos.push([fx, fy, -4.0 + 0.3 * (fx * 3.0).sin() * (fy * 2.0).cos()]);
            }
        }
        for y in 0..n {
            for x in 0..n {
                let i = base + y * (n + 1) + x;
                tris.push([i, i + 1, i + n + 2]);
                tris.push([i, i + n + 2, i + n + 1]);
            }
        }
        for b4 in [Bvh4::new(&pos, &tris), Bvh4::new_linear(&pos, &tris)] {
            let mut fan = Fan::default();
            let mut hits = 0;
            for q in 0..300 {
                let o = if q % 2 == 0 {
                    [rng(&mut s) * 3.0, rng(&mut s) * 3.0, rng(&mut s) * 3.0]
                } else {
                    let (fx, fy) = (rng(&mut s) * 1.9, rng(&mut s) * 1.9);
                    [fx, fy, -4.0 + 0.3 * (fx * 3.0).sin() * (fy * 2.0).cos() + 1e-4]
                };
                let len = [64usize, 1, 17, 63][q % 4];
                fan.clear();
                let mut dirs = Vec::new();
                for r in 0..len {
                    let mut d = [rng(&mut s), rng(&mut s), rng(&mut s).abs()];
                    if r % 9 == 0 {
                        d[0] = 0.0;
                    }
                    assert!(fan.push(d));
                    dirs.push(d);
                }
                let tm = if q % 3 == 0 { f32::INFINITY } else { 0.7 };
                let got = b4.intersect_any_fan(o, &fan, 0.0, tm);
                for (r, &d) in dirs.iter().enumerate() {
                    let one = b4.intersect_any(o, d, 0.0, tm);
                    assert_eq!(got >> r & 1 == 1, one, "query {q} ray {r}");
                    hits += one as usize;
                }
                assert_eq!(got.checked_shr(len as u32).unwrap_or(0), 0);
            }
            assert!(hits > 1000, "{hits}");
        }
        let mut f = Fan::default();
        for _ in 0..FAN {
            assert!(f.push([0.0, 0.0, 1.0]));
        }
        assert!(!f.push([0.0, 0.0, 1.0]));
    }

    /// Past LINEAR_JOB_MIN triangles (so the linear build runs its parallel
    /// jobs): the linear and SAH trees agree on any-hit and on the closest
    /// distance bit for bit, and fans of awkward sizes and lanes (NaN,
    /// infinite, zero and subnormal direction components; non-zero, NaN and
    /// empty `t` ranges) answer like single rays on both trees. Degenerate
    /// triangles (a point, a segment) are in the scene.
    #[test]
    fn big_trees_and_awkward_fans_agree() {
        let mut s = 21u64;
        let n = 96u32;
        let mut pos = Vec::new();
        for y in 0..=n {
            for x in 0..=n {
                let (fx, fy) = (x as f32 / n as f32 * 4.0 - 2.0, y as f32 / n as f32 * 4.0 - 2.0);
                pos.push([fx, fy, 0.4 * (fx * 2.0).sin() * (fy * 1.5).cos()]);
            }
        }
        let mut tris = Vec::new();
        for y in 0..n {
            for x in 0..n {
                let i = y * (n + 1) + x;
                tris.push([i, i + 1, i + n + 2]);
                tris.push([i, i + n + 2, i + n + 1]);
            }
        }
        for i in 0..400u32 {
            let c = [rng(&mut s) * 2.0, rng(&mut s) * 2.0, rng(&mut s) + 0.8];
            let b = pos.len() as u32;
            for _ in 0..3 {
                pos.push([c[0] + rng(&mut s) * 0.2, c[1] + rng(&mut s) * 0.2, c[2] + rng(&mut s) * 0.2]);
            }
            tris.push(match i % 4 {
                0 => [b, b, b],         // a point
                1 => [b, b + 1, b + 1], // a segment
                _ => [b, b + 1, b + 2],
            });
        }
        assert!(tris.len() >= LINEAR_JOB_MIN);
        let (sah, lin) = (Bvh4::new(&pos, &tris), Bvh4::new_linear(&pos, &tris));
        let mut hits = 0;
        for k in 0..4000 {
            let o = [rng(&mut s) * 2.0, rng(&mut s) * 2.0, rng(&mut s) * 1.5];
            let d = [rng(&mut s), rng(&mut s), rng(&mut s)];
            let tm = if k % 2 == 0 { 0.8 } else { f32::INFINITY };
            assert_eq!(sah.intersect_any(o, d, 0.0, tm), lin.intersect_any(o, d, 0.0, tm));
            let (a, b) = (sah.intersect_closest(o, d, 0.0, tm), lin.intersect_closest(o, d, 0.0, tm));
            assert_eq!(a.map(|h| h.t.to_bits()), b.map(|h| h.t.to_bits()));
            hits += a.is_some() as usize;
        }
        assert!(hits > 800, "{hits}");
        let odd = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -0.0, 1e-40, -1e-40];
        let ranges = [(0.0, 0.6), (0.3, f32::INFINITY), (f32::NAN, 1.0), (0.0, f32::NAN), (1.0, 0.5), (0.0, 0.0)];
        let mut fan = Fan::default();
        for (q, &len) in [1usize, 11, 12, 13, 63, 64].iter().cycle().take(120).enumerate() {
            let o = [rng(&mut s) * 1.9, rng(&mut s) * 1.9, 0.5 + rng(&mut s).abs()];
            fan.clear();
            let mut dirs = Vec::new();
            for r in 0..len {
                let mut d = [rng(&mut s), rng(&mut s), -rng(&mut s).abs()];
                if r % 5 == 1 {
                    d[(r / 5) % 3] = odd[(q + r) % odd.len()];
                }
                assert!(fan.push(d));
                dirs.push(d);
            }
            let (t0, t1) = ranges[q % ranges.len()];
            for b4 in [&sah, &lin] {
                let got = b4.intersect_any_fan(o, &fan, t0, t1);
                for (r, &d) in dirs.iter().enumerate() {
                    assert_eq!(got >> r & 1 == 1, b4.intersect_any(o, d, t0, t1), "query {q} ray {r} dir {d:?} range {t0}..{t1}");
                }
                if len < 64 {
                    assert_eq!(got >> len, 0);
                }
            }
        }
    }

    #[test]
    fn linear_build_answers_like_the_sah_tree() {
        let mut s = 11u64;
        let mut pos = Vec::new();
        let mut tris = Vec::new();
        for i in 0..3000u32 {
            let c = [rng(&mut s) * 5.0, rng(&mut s) * 5.0, rng(&mut s) * 5.0];
            for _ in 0..3 {
                pos.push([c[0] + rng(&mut s) * 0.4, c[1] + rng(&mut s) * 0.4, c[2] + rng(&mut s) * 0.4]);
            }
            tris.push([3 * i, 3 * i + 1, 3 * i + 2]);
        }
        tris.push([0, 1, 99_999]); // out of range: skipped
        let a = Bvh4::new(&pos, &tris);
        let b = Bvh4::new_linear(&pos, &tris);
        for _ in 0..4000 {
            let o = [rng(&mut s) * 6.0, rng(&mut s) * 6.0, rng(&mut s) * 6.0];
            let d = [rng(&mut s), rng(&mut s), rng(&mut s)];
            assert_eq!(a.intersect_any(o, d, 0.0, 3.0), b.intersect_any(o, d, 0.0, 3.0));
            assert_eq!(
                a.intersect_closest(o, d, 0.0, 3.0).map(|h| h.t),
                b.intersect_closest(o, d, 0.0, 3.0).map(|h| h.t)
            );
        }
        let one = Bvh4::new_linear(&pos[..3], &[[0, 1, 2]]);
        assert_eq!(one.nodes.len(), 1);
        assert!(Bvh4::new_linear(&[], &[]).nodes.is_empty());
    }

    /// Every bit of a tree, for exact comparisons.
    #[cfg(feature = "rayon")]
    fn bits(b: &Bvh4) -> Vec<u32> {
        let mut v = Vec::new();
        for n in &b.nodes {
            v.extend(n.bmin.iter().chain(&n.bmax).flatten().map(|x| x.to_bits()));
            v.extend(n.child);
        }
        for p in &b.packets {
            v.extend(p.v0.iter().chain(&p.e1).chain(&p.e2).flatten().map(|x| x.to_bits()));
            v.extend(p.id);
        }
        v
    }

    /// Above the parallel thresholds (linear build 16k, SAH split 32k and
    /// scan 128k triangles), both builds give the same tree on 1 and 8 threads.
    #[cfg(feature = "rayon")]
    #[test]
    fn parallel_builds_match_one_thread() {
        let mut s = 5u64;
        let (mut pos, mut tris) = (Vec::new(), Vec::new());
        for i in 0..150_000u32 {
            let c = [rng(&mut s) * 20.0, rng(&mut s) * 20.0, rng(&mut s) * 2.0];
            for _ in 0..3 {
                pos.push([c[0] + rng(&mut s) * 0.1, c[1] + rng(&mut s) * 0.1, c[2] + rng(&mut s) * 0.1]);
            }
            tris.push([3 * i, 3 * i + 1, 3 * i + 2]);
        }
        let run = || (bits(&Bvh4::new(&pos, &tris)), bits(&Bvh4::new_linear(&pos, &tris)));
        let pool = |n| rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap();
        let one = pool(1).install(run);
        let many = pool(8).install(run);
        assert!(one == many, "trees differ between 1 and 8 threads");
    }

    #[test]
    fn deep_trees_spill_the_stack() {
        let mut st = Stack::<u32, 2>::new(0);
        for k in 0..5 {
            st.push(k);
        }
        let out: Vec<u32> = std::iter::from_fn(|| st.pop()).collect();
        assert_eq!(out, [4, 3, 2, 1, 0]);
    }

    #[test]
    fn small_and_empty() {
        let b4 = Bvh4::new(&[], &[]);
        assert!(!b4.intersect_any([0.0; 3], [0.0, 0.0, 1.0], 0.0, 1.0));
        let pos = [[-1.0, -1.0, 1.0], [1.0, -1.0, 1.0], [0.0, 1.0, 1.0]];
        let b4 = Bvh4::new(&pos, &[[0, 1, 2]]);
        assert!(b4.intersect_any([0.0; 3], [0.0, 0.0, 1.0], 0.0, 2.0));
        let h = b4.intersect_closest([0.0; 3], [0.0, 0.0, 1.0], 0.0, 2.0).unwrap();
        assert!((h.t - 1.0).abs() < 1e-6 && h.tri == 0);
        assert!(!b4.intersect_any([0.0; 3], [0.0, 0.0, -1.0], 0.0, 2.0));
    }
}

#[cfg(test)]
mod perf {
    use super::tests::rng;
    use super::*;

    /// `cargo test --profile loop -p meshforge --lib bvh4::perf -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn rays_per_second() {
        let m = crate::Mesh::torus(1.0, 0.3, 512, 128);
        let t = m.to_tri_mesh();
        let tris: Vec<[u32; 3]> = t.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        let t0 = std::time::Instant::now();
        let b = Bvh::new(&t.positions, &tris);
        let tb = t0.elapsed();
        let t0 = std::time::Instant::now();
        let b4 = Bvh4::from_binary(&b);
        let tc = t0.elapsed();
        eprintln!("tris {} build {:?} collapse {:?} nodes {} packets {}", tris.len(), tb, tc, b4.nodes.len(), b4.packets.len());
        let mut s = 1u64;
        let mut rays = Vec::new();
        for i in 0..400_000 {
            let v = t.positions[(i * 7919) % t.positions.len()];
            let n = t.normals.as_ref().unwrap()[(i * 7919) % t.positions.len()];
            let mut d = [rng(&mut s), rng(&mut s), rng(&mut s)];
            if d[0] * n[0] + d[1] * n[1] + d[2] * n[2] > 0.0 {
                d = d.map(|x| -x);
            }
            rays.push(([v[0] - n[0] * 1e-4, v[1] - n[1] * 1e-4, v[2] - n[2] * 1e-4], d));
        }
        for (name, f) in [
            ("bin any", &(|o, d| b.intersect_any(o, d, 0.0, 0.6)) as &dyn Fn(Point3, Vec3) -> bool),
            ("b4 any", &|o, d| b4.intersect_any(o, d, 0.0, 0.6)),
            ("bin closest", &|o, d| b.intersect_closest(o, d, 0.0, 0.6).is_some()),
            ("b4 closest", &|o, d| b4.intersect_closest(o, d, 0.0, 0.6).is_some()),
        ] {
            let t0 = std::time::Instant::now();
            let mut h = 0;
            for &(o, d) in &rays {
                h += f(o, d) as usize;
            }
            let dt = t0.elapsed().as_secs_f64();
            eprintln!("{name}: {:.2} Mrays/s, hits {h}", rays.len() as f64 / dt / 1e6);
        }
    }

    /// Build time of a 2M-triangle heightfield (the normal bake's source).
    #[test]
    #[ignore]
    fn build_2m() {
        let n = 1024u32;
        let w = n + 1;
        let mut pos = Vec::new();
        for j in 0..=n {
            for i in 0..=n {
                let (x, y) = (i as f32 / n as f32 * 2.0 - 1.0, j as f32 / n as f32 * 2.0 - 1.0);
                pos.push([x, y, 0.3 * (3.0 * x).sin() * (2.5 * y).cos() + 0.02 * (40.0 * x).sin() * (37.0 * y).sin()]);
            }
        }
        let mut tris = Vec::new();
        for j in 0..n {
            for i in 0..n {
                let v = j * w + i;
                tris.push([v, v + 1, v + 1 + w]);
                tris.push([v, v + 1 + w, v + w]);
            }
        }
        let build = || {
            for _ in 0..2 {
                let t0 = std::time::Instant::now();
                let b = Bvh::new(&pos, &tris);
                let tb = t0.elapsed();
                let t0 = std::time::Instant::now();
                let b4 = Bvh4::from_binary(&b);
                let tc = t0.elapsed();
                let t0 = std::time::Instant::now();
                let bl = Bvh4::new_linear(&pos, &tris);
                let tl = t0.elapsed();
                let t0 = std::time::Instant::now();
                let mut hl = 0usize;
                for i in 0..1_000_000u32 {
                    let (x, y) = ((i % 1000) as f32 / 500.0 - 1.0, (i / 1000) as f32 / 500.0 - 1.0);
                    hl += bl.intersect_closest([x, y, 0.5], [0.0, 0.0, -1.0], 0.0, 1.0).is_some() as usize;
                }
                eprintln!("linear build {:?} ({} nodes); 1M down rays {:?} ({hl} hits)", tl, bl.nodes.len(), t0.elapsed());
                // Normal-bake-like rays: straight down from 0.05 above, 1M of them.
                let t0 = std::time::Instant::now();
                let mut h = 0usize;
                for i in 0..1_000_000u32 {
                    let (x, y) = ((i % 1000) as f32 / 500.0 - 1.0, (i / 1000) as f32 / 500.0 - 1.0);
                    h += b4.intersect_closest([x, y, 0.5], [0.0, 0.0, -1.0], 0.0, 1.0).is_some() as usize;
                }
                eprintln!("2M build {:?} collapse {:?} ({} nodes); 1M down rays {:?} ({h} hits)", tb, tc, b4.nodes.len(), t0.elapsed());
            }
        };
        #[cfg(feature = "rayon")]
        rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap().install(build);
        #[cfg(not(feature = "rayon"))]
        build();
        // AO-like rays over the field.
        let b4 = Bvh4::new(&pos, &tris);
        let b = Bvh::new(&pos, &tris);
        let mut s = 3u64;
        let rays: Vec<(Point3, Vec3)> = (0..400_000)
            .map(|i| {
                let p = pos[(i * 7919) % pos.len()];
                let d = [rng(&mut s) * 0.7, rng(&mut s) * 0.7, rng(&mut s).abs() + 0.1];
                ([p[0], p[1], p[2] + 1e-4], d)
            })
            .collect();
        for (name, any) in [("bin", false), ("b4", true)] {
            let t0 = std::time::Instant::now();
            let h: usize = rays.iter().map(|&(o, d)| if any { b4.intersect_any(o, d, 0.0, 0.5) } else { b.intersect_any(o, d, 0.0, 0.5) } as usize).sum();
            eprintln!("terrain AO {name}: {:.2} Mrays/s, hits {h}", rays.len() as f64 / t0.elapsed().as_secs_f64() / 1e6);
        }
    }
}

#[cfg(test)]
mod linear_pin_tests {
    use super::*;

    /// FNV-1a over every node and packet, bit for bit.
    pub(super) fn tree_hash(b: &Bvh4) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |x: u32| {
            for byte in x.to_le_bytes() {
                h = (h ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
            }
        };
        for n in &b.nodes {
            for a in 0..3 {
                for k in 0..4 {
                    eat(n.bmin[a][k].to_bits());
                    eat(n.bmax[a][k].to_bits());
                }
            }
            n.child.iter().for_each(|&c| eat(c));
        }
        for p in &b.packets {
            for a in 0..3 {
                for k in 0..4 {
                    eat(p.v0[a][k].to_bits());
                    eat(p.e1[a][k].to_bits());
                    eat(p.e2[a][k].to_bits());
                }
            }
            p.id.iter().for_each(|&c| eat(c));
        }
        eat(b.nodes.len() as u32);
        eat(b.packets.len() as u32);
        h
    }

    /// A bumpy 300 x 300 grid (180,000 triangles, so many parallel jobs)
    /// plus degenerate and out-of-range triangles.
    pub(super) fn scene() -> (Vec<Point3>, Vec<[u32; 3]>) {
        let n = 300u32;
        let mut pos = Vec::new();
        for y in 0..=n {
            for x in 0..=n {
                let (fx, fy) = (
                    x as f32 / n as f32 * 4.0 - 2.0,
                    y as f32 / n as f32 * 4.0 - 2.0,
                );
                pos.push([
                    fx,
                    fy,
                    0.4 * (fx * 2.0).sin() * (fy * 1.5).cos() + 0.01 * (fx * 37.0).sin(),
                ]);
            }
        }
        let mut tris = Vec::new();
        for y in 0..n {
            for x in 0..n {
                let i = y * (n + 1) + x;
                tris.push([i, i + 1, i + n + 2]);
                tris.push([i, i + n + 2, i + n + 1]);
            }
        }
        tris.push([0, 0, 0]);
        tris.push([1, 2, 2]);
        tris.push([0, 1, u32::MAX]);
        (pos, tris)
    }

    /// The linear build's tree, bit for bit (Morton codes on the bounding
    /// cube, full leaves; the per-axis tree of main 18ba321 hashed
    /// 0x1c9dc44054d401dc with 32567 nodes, 65075 packets, the hash that
    /// main's parallel merge was pinned to and that a 2014e68 checkout
    /// reproduces), and does not depend on the thread count.
    #[test]
    fn linear_tree_is_pinned_and_thread_independent() {
        let (pos, tris) = scene();
        let b = Bvh4::new_linear(&pos, &tris);
        let got = (b.nodes.len(), b.packets.len(), tree_hash(&b));
        assert_eq!(got, (26835, 55142, 0x6771_5180_9f97_a384), "{got:#x?}");
        #[cfg(feature = "rayon")]
        for th in [1, 3, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(th)
                .build()
                .unwrap();
            let bt = pool.install(|| Bvh4::new_linear(&pos, &tris));
            assert_eq!(tree_hash(&bt), tree_hash(&b), "{th} threads");
        }
    }
}
#[cfg(all(test, feature = "rayon"))]
mod linear_probe {
    use super::*;

    /// Times the build and 1M closest-hit queries of a tree on 4 threads
    /// (and 250k on one); returns the hits (t bits, triangle).
    fn time(
        name: &str,
        b: impl Fn() -> Bvh4 + Sync,
        rays: &[(Point3, Vec3)],
        t_max: f32,
    ) -> Vec<Option<(u32, u32)>> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let mut out = Vec::new();
        for _ in 0..2 {
            let t0 = std::time::Instant::now();
            let bvh = pool.install(&b);
            let tb = t0.elapsed();
            let t0 = std::time::Instant::now();
            out = pool.install(|| {
                use rayon::prelude::*;
                rays.par_iter()
                    .map(|&(o, d)| {
                        bvh.intersect_closest(o, d, 0.0, t_max)
                            .map(|h| (h.t.to_bits(), h.tri))
                    })
                    .collect()
            });
            let tr = t0.elapsed();
            let t0 = std::time::Instant::now();
            let n1 = rays.len() / 4;
            std::hint::black_box(
                rays[..n1]
                    .iter()
                    .filter(|&&(o, d)| bvh.intersect_closest(o, d, 0.0, t_max).is_some())
                    .count(),
            );
            let t1 = t0.elapsed();
            println!(
                "PROBE {name}: build {tb:?} (4 thr), {} rays {tr:?} (4 thr), {n1} rays {t1:?} (1 thr), nodes {} packets {}, hits {}",
                rays.len(),
                bvh.nodes.len(),
                bvh.packets.len(),
                out.iter().filter(|h| h.is_some()).count()
            );
        }
        out
    }

    fn compare(name: &str, a: &[Option<(u32, u32)>], b: &[Option<(u32, u32)>]) {
        let (dt, dtri) = a.iter().zip(b).fold((0, 0), |(x, y), (p, q)| match (p, q) {
            (Some(p), Some(q)) => (x + (p.0 != q.0) as u32, y + (p.1 != q.1) as u32),
            (None, None) => (x, y),
            _ => (x + 1, y + 1),
        });
        println!("PROBE {name}: t differs {dt}, tri differs {dtri}");
    }

    /// Probe (ignored): the linear tree against the SAH tree on a
    /// 2M-triangle terrain with 1M short down rays (the normal bake's
    /// shape), on a long thin 2M-triangle tube (10 x 0.4 x 0.4) with 1M
    /// short rays towards its axis, and on a 20 x 20 plane under a 0.2 x 0.2
    /// patch of 2M triangles with 1M short down rays onto the patch. `cargo test --release --features rayon
    /// -p meshforge --lib linear_probe -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn linear_vs_sah() {
        let n = 1024u32;
        let z = |x: f32, y: f32| {
            0.3 * (6.0 * x).sin() * (5.0 * y).cos() + 0.02 * (80.0 * x).sin() * (74.0 * y).sin()
        };
        let grid = |w: u32, h: u32, f: &dyn Fn(u32, u32) -> Point3| {
            let mut pos = Vec::new();
            for j in 0..=h {
                for i in 0..=w {
                    pos.push(f(i, j));
                }
            }
            let mut tris = Vec::new();
            for j in 0..h {
                for i in 0..w {
                    let v = j * (w + 1) + i;
                    tris.push([v, v + 1, v + w + 2]);
                    tris.push([v, v + w + 2, v + w + 1]);
                }
            }
            (pos, tris)
        };
        let (pos, tris) = grid(n, n, &|i, j| {
            let (x, y) = (
                i as f32 / n as f32 * 2.0 - 1.0,
                j as f32 / n as f32 * 2.0 - 1.0,
            );
            [x, y, z(x, y)]
        });
        let m = 1000u32;
        let rays: Vec<(Point3, Vec3)> = (0..m * m)
            .map(|k| {
                let (x, y) = (
                    (k % m) as f32 / m as f32 * 1.9 - 0.95,
                    (k / m) as f32 / m as f32 * 1.9 - 0.95,
                );
                let zs = 0.3 * (6.0 * x).sin() * (5.0 * y).cos();
                let d = [0.05 * (3.0 * x).cos(), 0.04 * (2.0 * y).sin(), -1.0];
                let l = (d[0] * d[0] + d[1] * d[1] + 1.0f32).sqrt();
                ([x, y, zs + 0.05], d.map(|c| c / l))
            })
            .collect();
        let a = time(
            "terrain linear",
            || Bvh4::new_linear(&pos, &tris),
            &rays,
            0.15,
        );
        let b = time("terrain sah", || Bvh4::new(&pos, &tris), &rays, 0.15);
        compare("terrain sah vs linear", &b, &a);
        // Tube: 4096 along x (length 10), 256 around (radius 0.2 + ripple).
        let (u, v) = (4096u32, 256u32);
        let (pos, tris) = grid(u, v, &|i, j| {
            let (x, th) = (
                i as f32 / u as f32 * 10.0 - 5.0,
                j as f32 / v as f32 * std::f32::consts::TAU,
            );
            let r = 0.2 + 0.01 * (40.0 * x).sin() * (7.0 * th).cos();
            [x, r * th.cos(), r * th.sin()]
        });
        let rays: Vec<(Point3, Vec3)> = (0..m * m)
            .map(|k| {
                let (x, th) = (
                    (k % m) as f32 / m as f32 * 9.8 - 4.9,
                    (k / m) as f32 / m as f32 * std::f32::consts::TAU,
                );
                let r = 0.25;
                ([x, r * th.cos(), r * th.sin()], [0.0, -th.cos(), -th.sin()])
            })
            .collect();
        let a = time("tube linear", || Bvh4::new_linear(&pos, &tris), &rays, 0.15);
        let b = time("tube sah", || Bvh4::new(&pos, &tris), &rays, 0.15);
        compare("tube sah vs linear", &b, &a);
        // A large plane (20 x 20, two triangles) under a small dense
        // terrain patch (0.2 x 0.2, 2M triangles): the bounding cube is set
        // by the plane, so the patch gets few Morton cells per axis.
        let (mut pos, mut tris) = grid(n, n, &|i, j| {
            let (x, y) = (i as f32 / n as f32 * 0.2 - 0.1, j as f32 / n as f32 * 0.2 - 0.1);
            [x, y, 0.05 + 0.1 * z(10.0 * x, 10.0 * y)]
        });
        let b0 = pos.len() as u32;
        pos.extend([[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]]);
        tris.extend([[b0, b0 + 1, b0 + 2], [b0, b0 + 2, b0 + 3]]);
        let rays: Vec<(Point3, Vec3)> = (0..m * m)
            .map(|k| {
                let (x, y) = ((k % m) as f32 / m as f32 * 0.19 - 0.095, (k / m) as f32 / m as f32 * 0.19 - 0.095);
                ([x, y, 0.05 + 0.1 * 0.3 * (60.0 * x).sin() * (50.0 * y).cos() + 0.01], [0.0, 0.0, -1.0])
            })
            .collect();
        let a = time("plane+patch linear", || Bvh4::new_linear(&pos, &tris), &rays, 0.1);
        let b = time("plane+patch sah", || Bvh4::new(&pos, &tris), &rays, 0.1);
        compare("plane+patch sah vs linear", &b, &a);
    }
}
