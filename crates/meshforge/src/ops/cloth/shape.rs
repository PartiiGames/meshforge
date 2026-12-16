//! Region shape matching for stiff cloth (opt-in, [`super::ClothOptions::shape_stiffness`]).
//!
//! Müller, Heidelberger, Teschner, Gross, "Meshless Deformations Based on
//! Shape Matching" (SIGGRAPH 2005), with overlapping regions as in Rivers
//! and James, "FastLSM: Fast Lattice Shape Matching for Robust Real-Time
//! Deformation" (SIGGRAPH 2007), on a cloth mesh instead of a lattice: the
//! stiff vertices are covered by overlapping spherical clusters (centres
//! picked greedily in vertex order at most `0.6 r` apart, each holding the
//! stiff vertices within `r` of its centre at rest). Each pass every
//! cluster finds its best rigid fit to the rest shape (its mass-weighted
//! centroid and the rotation of `A_pq`, extracted with the warm-started
//! method of Müller, Bender, Chentanez, Macklin, "A Robust Method to Extract
//! the Rotational Part of Deformations", MIG 2016), and every vertex is
//! pulled towards the mean of its clusters' goal positions as an XPBD
//! zero-length constraint of stiffness `s·m` (per unit mass `s`, 1/s²),
//! with its multiplier kept over the substep's iterations. So a region
//! holds its modelled shape with few substeps (one cluster spans many
//! rings: no Gauss-Seidel chain to converge along); measured at 8
//! substeps, a 10 cm strip clamped at one end drops 3.6 mm at `s` = 1e5
//! and 2.6 mm at 1e7 (98 mm without; tests_stiff.rs). Cluster radii are in
//! metres and pinned vertices weigh in proportion to the radius in mean
//! edges ([`PIN_WEIGHT`]), so a stiff region holds the same shape at any
//! mesh resolution (tests/cloth_stiff_res.rs).
//!
//! Deterministic: clusters are solved independently from the same
//! positions, vertices then take their clusters' goals in a fixed order.

use std::collections::HashMap;

use crate::math::{add, cross, dot, length, scale, sub, Point3, Vec3};

/// Weight of a pinned vertex in a cluster's fit, over its mass, per
/// mean rest edge of the cluster's radius: in a level of radius `r` a pin
/// weighs `PIN_WEIGHT · r / e` times its mass (`e` the mean rest edge).
/// Pins are a line (a band, an edge) or a few points, so a cluster holds
/// about `r / e` of them against `(r / e)²` free vertices: with a weight in
/// proportion to `r / e` the pins' share of every fit is the same at any
/// mesh resolution and at every level. A fixed multiplier (1e3, before)
/// anchored a cluster less the finer the mesh: a cap's crown turned down
/// about its pinned band 1.6 mm at 2.2k vertices and 8.7 mm at 8.4k
/// (bench-runs HANDOFF-stiff-res). At 4 edges per radius (the smallest
/// level of the 2.2k cap) a pin weighs 1e5 times its mass.
pub(crate) const PIN_WEIGHT: f32 = 2.5e4;

/// Most mean edges of radius counted in a pin's weight ([`PIN_WEIGHT`]):
/// a pin weighs at most 2.5e7 times its mass.
const MAX_PIN_SPAN: f32 = 1e3;

/// A pin's weight (times its mass) in the fits of clusters of radius `r` on
/// a mesh of mean edge `edge`: [`PIN_WEIGHT`] per edge of radius. `r / edge`
/// is at least 1 (the radius is raised to one mean edge) and at most
/// [`MAX_PIN_SPAN`] (a huge radius on a tiny mesh: the weight stays finite
/// and far from f32's range); a degenerate edge leaves the base weight.
pub(crate) fn pin_weight(r: f32, edge: f32) -> f32 {
    let span = if edge > 0.0 && (r / edge).is_finite() { (r / edge).clamp(1.0, MAX_PIN_SPAN) } else { 1.0 };
    PIN_WEIGHT * span
}

/// Most clusters of one level a vertex belongs to; later clusters leave
/// it out. Cluster centres are over `0.6 r` apart, so a flat surface puts a
/// vertex in about 8 and the densest cases measured (stacked sheets, a
/// solid block of vertices, random clouds) in at most 26; more than 32
/// needs centres packed near-optimally around a vertex (an adversarial
/// vertex order can put 36 within `r`). Whatever the input, it bounds a
/// level's memory and time per vertex (the command's budget,
/// `CLOTH_SHAPE_BYTES_PER_VERTEX_LEVEL` in `ops::cloth::budget`).
pub(crate) const MAX_CLUSTERS_PER_VERTEX: usize = 32;

/// Clusters over the stiff vertices and their solver state.
#[derive(Clone, Debug)]
pub(crate) struct Level {
    /// Cluster `c`'s members are `members[start[c]..start[c + 1]]`.
    start: Vec<u32>,
    members: Vec<u32>,
    /// Each member's rest offset from its cluster's rest centroid.
    rest_off: Vec<Point3>,
    /// Each member's mass share (normalised per cluster to sum to 1).
    mass: Vec<f32>,
    /// Each cluster's rotation (unit quaternion `[x, y, z, w]`), warm
    /// start for the next pass.
    rot: Vec<[f32; 4]>,
    /// Free stiff vertices, with their member slots in `vslots[vstart[k]..vstart[k + 1]]`.
    verts: Vec<u32>,
    vstart: Vec<u32>,
    vslots: Vec<u32>,
    /// Per free stiff vertex: `α / h²` and `1 / (w + α / h²)`.
    at: Vec<f32>,
    inv_denom: Vec<f32>,
    /// Per free stiff vertex: XPBD multiplier this substep.
    lam: Vec<Vec3>,
    /// Scratch: each member's goal position.
    goal: Vec<Point3>,
    /// Scratch: each cluster's centroid, rotation matrix (columns) and
    /// rest centroid (offset from the unweighted one; 0 without boosts).
    fit: Vec<(Point3, [Vec3; 3], Point3)>,
    /// Cluster memberships left out by [`MAX_CLUSTERS_PER_VERTEX`]. It
    /// also counts those of a cluster that, after the cut, kept fewer than
    /// 3 members and was dropped whole.
    capped: usize,
}

impl Level {
    /// Clusters of radius `radius` over the vertices with `stiff[v] > 0`
    /// (rest positions `x`, masses `mass` by slot; 0 for slots not in the
    /// cloth); `w` are the inverse masses (0: pinned, kept in clusters but
    /// never moved). `h` is the substep; `cap` the most clusters a vertex
    /// joins ([`MAX_CLUSTERS_PER_VERTEX`]; smaller in tests); `pin_weight`
    /// a pinned vertex's weight in the fits over its mass. `None` if no
    /// vertex is stiff.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        x: &[Point3],
        mass: &[f32],
        w: &[f32],
        stiff: &[f32],
        radius: f32,
        h: f32,
        cap: usize,
        pin_weight: f32,
    ) -> Option<Level> {
        debug_assert!(cap <= u8::MAX as usize, "memberships are counted in a u8");
        let n = x.len();
        let pick: Vec<u32> = (0..n as u32)
            .filter(|&v| stiff[v as usize] > 0.0 && mass[v as usize] > 0.0)
            .collect();
        if pick.is_empty() || !(radius > 0.0 && radius.is_finite()) {
            return None;
        }
        // Cells of the radius. Keys are clamped to ±i64::MAX/4 so the
        // neighbour loop's ±1 can't overflow, whatever the positions (the
        // library API takes any finite or non-finite input; NaN keys to 0).
        let cell = radius as f64;
        const KMAX: f64 = (i64::MAX / 4) as f64;
        let key = |p: Point3| -> (i64, i64, i64) {
            let f = |c: f32| (c as f64 / cell).floor().clamp(-KMAX, KMAX) as i64;
            (f(p[0]), f(p[1]), f(p[2]))
        };
        let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();
        for &v in &pick {
            grid.entry(key(x[v as usize])).or_default().push(v);
        }
        let near = |p: Point3, r: f32, out: &mut Vec<u32>| {
            out.clear();
            let (a, b, c) = key(p);
            for i in a - 1..=a + 1 {
                for j in b - 1..=b + 1 {
                    for k in c - 1..=c + 1 {
                        if let Some(l) = grid.get(&(i, j, k)) {
                            for &v in l {
                                let d = sub(x[v as usize], p);
                                if dot(d, d) <= r * r {
                                    out.push(v);
                                }
                            }
                        }
                    }
                }
            }
            out.sort_unstable();
        };
        // Centres: greedy in vertex order, each vertex within 0.6 r of one.
        let spacing = 0.6 * radius;
        let mut covered = vec![false; n];
        let mut centres = Vec::new();
        let mut buf = Vec::new();
        for &v in &pick {
            if covered[v as usize] {
                continue;
            }
            centres.push(v);
            near(x[v as usize], spacing, &mut buf);
            for &u in &buf {
                covered[u as usize] = true;
            }
        }
        // Pinned vertices weigh `pin_weight` times their mass in the fit
        // (Müller et al.: fixed particles have infinite mass), so a
        // cluster holding pins keeps to them instead of turning about them.
        let fw = |v: u32| if w[v as usize] > 0.0 { mass[v as usize] } else { pin_weight * mass[v as usize] };
        // Two passes over the centres with the same decisions: the first
        // counts clusters and memberships, the second fills arrays of
        // exactly that size (no growth by doubling: the build's peak is
        // what is kept plus its scratch).
        let mut count = vec![0u8; n];
        let mut capped = 0;
        let (mut nc, mut nm) = (0usize, 0usize);
        let mut built = None;
        for pass in 0..2 {
            if pass == 1 {
                count.fill(0);
            }
            let mut start = Vec::with_capacity(if pass == 1 { nc + 1 } else { 0 });
            let mut members = Vec::with_capacity(if pass == 1 { nm } else { 0 });
            let mut rest_off = Vec::with_capacity(if pass == 1 { nm } else { 0 });
            let mut mshare = Vec::with_capacity(if pass == 1 { nm } else { 0 });
            start.push(0u32);
            for &c in &centres {
                near(x[c as usize], radius, &mut buf);
                let before = buf.len();
                buf.retain(|&v| (count[v as usize] as usize) < cap);
                if pass == 0 {
                    capped += before - buf.len();
                }
                if buf.len() < 3 {
                    continue;
                }
                for &v in &buf {
                    count[v as usize] += 1;
                }
                if pass == 0 {
                    nc += 1;
                    nm += buf.len();
                    continue;
                }
                let tot: f32 = buf.iter().map(|&v| fw(v)).sum();
                let mut cen = [0.0f32; 3];
                for &v in &buf {
                    cen = add(cen, scale(x[v as usize], fw(v) / tot));
                }
                for &v in &buf {
                    members.push(v);
                    rest_off.push(sub(x[v as usize], cen));
                    mshare.push(fw(v) / tot);
                }
                start.push(members.len() as u32);
            }
            if pass == 1 {
                built = Some((start, members, rest_off, mshare));
            }
        }
        // The grid and the centre scratch go before the per-vertex half,
        // so they never add to its peak.
        drop((grid, covered, centres, buf));
        let (start, members, rest_off, mshare) = built?;
        if members.is_empty() {
            return None;
        }
        Self::finish(x, mass, w, stiff, h, &pick, &count, start, members, rest_off, mshare, capped)
    }

    /// The per-vertex half of [`Level::new`]: each free stiff vertex's
    /// member slots (`count[v]` of them), its compliance and its solver
    /// state, in arrays of exact size.
    #[allow(clippy::too_many_arguments)]
    fn finish(
        x: &[Point3],
        mass: &[f32],
        w: &[f32],
        stiff: &[f32],
        h: f32,
        pick: &[u32],
        count: &[u8],
        start: Vec<u32>,
        members: Vec<u32>,
        rest_off: Vec<Point3>,
        mshare: Vec<f32>,
        capped: usize,
    ) -> Option<Level> {
        let n = x.len();
        // Every vertex's member slots, compressed (offsets, then slots).
        let mut soff = vec![0u32; n + 1];
        for v in 0..n {
            soff[v + 1] = soff[v] + count[v] as u32;
        }
        let mut fill = soff.clone();
        let mut slot_list = vec![0u32; members.len()];
        for (s, &v) in members.iter().enumerate() {
            slot_list[fill[v as usize] as usize] = s as u32;
            fill[v as usize] += 1;
        }
        drop(fill);
        let inv_h2 = 1.0 / (h * h);
        // α = 1 / (s·m): a stiffness of s per unit mass.
        let alpha = |vi: usize| inv_h2 / (stiff[vi] * mass[vi]);
        let takes = |vi: usize| w[vi] > 0.0 && count[vi] > 0 && alpha(vi).is_finite();
        let (nv, ns) = pick
            .iter()
            .filter(|&&v| takes(v as usize))
            .fold((0usize, 0usize), |a, &v| (a.0 + 1, a.1 + count[v as usize] as usize));
        let mut verts = Vec::with_capacity(nv);
        let mut vstart = Vec::with_capacity(nv + 1);
        let mut vslots = Vec::with_capacity(ns);
        let mut at = Vec::with_capacity(nv);
        let mut inv_denom = Vec::with_capacity(nv);
        vstart.push(0u32);
        for &v in pick {
            let vi = v as usize;
            if !takes(vi) {
                continue;
            }
            let a = alpha(vi);
            verts.push(v);
            vslots.extend_from_slice(&slot_list[soff[vi] as usize..soff[vi + 1] as usize]);
            vstart.push(vslots.len() as u32);
            at.push(a);
            inv_denom.push(1.0 / (w[vi] + a));
        }
        // The slot lists are scratch: gone before the solver state is made.
        drop((soff, slot_list));
        if verts.is_empty() {
            // No free stiff vertex: nothing for the clusters to move.
            return None;
        }
        let nc = start.len() - 1;
        let nm = members.len();
        let nv = verts.len();
        Some(Level {
            start,
            members,
            rest_off,
            mass: mshare,
            rot: vec![[0.0, 0.0, 0.0, 1.0]; nc],
            verts,
            vstart,
            vslots,
            at,
            inv_denom,
            lam: vec![[0.0; 3]; nv],
            goal: vec![[0.0; 3]; nm],
            fit: vec![([0.0; 3], [[0.0; 3]; 3], [0.0; 3]); nc],
            capped,
        })
    }

    /// Number of clusters, and the mean clusters per stiff vertex.
    pub(crate) fn stats(&self) -> (usize, f32) {
        let nc = self.start.len() - 1;
        (nc, self.vslots.len() as f32 / self.verts.len().max(1) as f32)
    }

    pub(crate) fn memory_bytes(&self) -> usize {
        self.start.capacity() * 4
            + self.members.capacity() * 4
            + self.rest_off.capacity() * 12
            + self.mass.capacity() * 4
            + self.rot.capacity() * 16
            + (self.verts.capacity() + self.vstart.capacity() + self.vslots.capacity()) * 4
            + (self.at.capacity() + self.inv_denom.capacity()) * 4
            + self.lam.capacity() * 12
            + self.goal.capacity() * 12
            + self.fit.capacity() * 60
    }

    /// Starts a substep (multipliers to zero).
    pub(crate) fn begin(&mut self) {
        self.lam.fill([0.0; 3]);
    }

    /// One shape-matching pass on `x` (inverse masses `w`). `boost` (by
    /// vertex slot, or empty) multiplies vertices' weights in the fit.
    pub(crate) fn solve(&mut self, x: &mut [Point3], w: &[f32], boost: &[f32]) {
        let Level { start, members, rest_off, mass, rot, fit, goal, .. } = self;
        {
            let xr: &[Point3] = x;
            let (start, members, rest_off, mass) = (&*start, &*members, &*rest_off, &*mass);
            let rot_r: &[[f32; 4]] = rot;
            crate::ops::util::fill(fit, |c| {
                let (s, e) = (start[c] as usize, start[c + 1] as usize);
                let wt = |k: usize| if boost.is_empty() { mass[k] } else { mass[k] * boost[members[k] as usize] };
                let mut cen = [0.0f32; 3];
                let mut c0 = [0.0f32; 3];
                if boost.is_empty() {
                    for k in s..e {
                        cen = add(cen, scale(xr[members[k] as usize], mass[k]));
                    }
                } else {
                    let tot: f32 = (s..e).map(wt).sum();
                    for k in s..e {
                        cen = add(cen, scale(xr[members[k] as usize], wt(k) / tot));
                        c0 = add(c0, scale(rest_off[k], wt(k) / tot));
                    }
                }
                // A = Σ m (x - c) (q - q0)ᵀ, by columns. The centroids use
                // the contact-boosted weights, so vertices on a collider
                // anchor the cluster's position (mass scaling); A uses the
                // true masses, so the whole cluster, not its contacting
                // edge, sets its turn. (Boosted weights in A too gave the
                // same results on the hat on the head form, in a local
                // run; the true masses keep a contact from dominating the
                // turn of a cluster it barely touches.)
                let mut a = [[0.0f32; 3]; 3];
                for k in s..e {
                    let p = sub(xr[members[k] as usize], cen);
                    let q = sub(rest_off[k], c0);
                    let m = mass[k];
                    for (col, &qc) in a.iter_mut().zip(&q) {
                        *col = add(*col, scale(p, m * qc));
                    }
                }
                (cen, extract_rotation(&a, rot_r[c]).1, c0)
            });
        }
        // Warm start: keep each cluster's rotation as a quaternion.
        for (q, (_, r, _)) in rot.iter_mut().zip(fit.iter()) {
            *q = quat_from_matrix(r);
        }
        let nc = start.len() - 1;
        for c in 0..nc {
            let (cen, r, c0) = fit[c];
            for k in start[c] as usize..start[c + 1] as usize {
                let q = sub(rest_off[k], c0);
                goal[k] = add(cen, add(add(scale(r[0], q[0]), scale(r[1], q[1])), scale(r[2], q[2])));
            }
        }
        for (k, &v) in self.verts.iter().enumerate() {
            let vi = v as usize;
            let sl = &self.vslots[self.vstart[k] as usize..self.vstart[k + 1] as usize];
            let mut g = [0.0f32; 3];
            for &s in sl {
                g = add(g, self.goal[s as usize]);
            }
            let g = scale(g, 1.0 / sl.len() as f32);
            let c = sub(x[vi], g);
            let lam = self.lam[k];
            let dl = scale(add(c, scale(lam, self.at[k])), -self.inv_denom[k]);
            self.lam[k] = add(lam, dl);
            x[vi] = add(x[vi], scale(dl, w[vi]));
        }
    }
}

/// Shape matching over one or more cluster sizes: `levels` sizes from
/// `radius` up, each 3x the last, solved coarse to fine (each its own
/// XPBD constraint), so a whole stiff region (a brim, a panel) is held by
/// its large clusters and the small ones keep its local shape.
#[derive(Clone, Debug)]
pub(crate) struct ShapeMatch {
    levels: Vec<Level>,
}

/// Cluster radii grow by this factor per level.
pub(crate) const LEVEL_RATIO: f32 = 3.0;

impl ShapeMatch {
    /// Back to the warm starts of a new fit (every cluster's rotation the
    /// identity), for a cloth put in a new shape.
    pub(crate) fn forget(&mut self) {
        for l in &mut self.levels {
            l.rot.iter_mut().for_each(|q| *q = [0.0, 0.0, 0.0, 1.0]);
        }
    }

    /// Levels from `radius` up; `edge` is the mean rest edge (for the
    /// pins' weight, [`PIN_WEIGHT`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        x: &[Point3],
        mass: &[f32],
        w: &[f32],
        stiff: &[f32],
        radius: f32,
        levels: u32,
        h: f32,
        edge: f32,
    ) -> Option<ShapeMatch> {
        let mut out = Vec::new();
        let mut r = radius;
        for _ in 0..levels.max(1) {
            out.extend(Level::new(x, mass, w, stiff, r, h, MAX_CLUSTERS_PER_VERTEX, pin_weight(r, edge)));
            r *= LEVEL_RATIO;
        }
        out.reverse();
        (!out.is_empty()).then_some(ShapeMatch { levels: out })
    }

    /// Clusters over all levels and the mean clusters per stiff vertex
    /// summed over levels.
    pub(crate) fn stats(&self) -> (usize, f32) {
        self.levels.iter().map(|l| l.stats()).fold((0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1))
    }

    /// Cluster memberships left out by [`MAX_CLUSTERS_PER_VERTEX`], over
    /// all levels (including those of clusters then dropped for keeping
    /// fewer than 3 members).
    pub(crate) fn capped(&self) -> usize {
        self.levels.iter().map(|l| l.capped).sum()
    }

    pub(crate) fn memory_bytes(&self) -> usize {
        self.levels.iter().map(|l| l.memory_bytes()).sum()
    }

    pub(crate) fn begin(&mut self) {
        for l in &mut self.levels {
            l.begin();
        }
    }

    pub(crate) fn solve(&mut self, x: &mut [Point3], w: &[f32], boost: &[f32]) {
        for l in &mut self.levels {
            l.solve(x, w, boost);
        }
    }
}

/// The rotation closest to `a` (columns), from the warm start `q`
/// (Müller, Bender, Chentanez, Macklin 2016): returns the quaternion and
/// the matrix (columns).
fn extract_rotation(a: &[Vec3; 3], q0: [f32; 4]) -> ([f32; 4], [Vec3; 3]) {
    let mut q = q0;
    let mut r = quat_to_matrix(q);
    for _ in 0..8 {
        let num = add(add(cross(r[0], a[0]), cross(r[1], a[1])), cross(r[2], a[2]));
        let den = (dot(r[0], a[0]) + dot(r[1], a[1]) + dot(r[2], a[2])).abs() + 1e-9;
        let om = scale(num, 1.0 / den);
        let wl = length(om);
        if wl.is_nan() || wl <= 1e-9 || !wl.is_finite() {
            break;
        }
        let half = 0.5 * wl;
        let s = libm::sinf(half) / wl;
        let dq = [om[0] * s, om[1] * s, om[2] * s, libm::cosf(half)];
        q = quat_mul(dq, q);
        let ql = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
        q = [q[0] / ql, q[1] / ql, q[2] / ql, q[3] / ql];
        r = quat_to_matrix(q);
    }
    (q, r)
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// Rotation matrix (columns) of a unit quaternion.
fn quat_to_matrix(q: [f32; 4]) -> [Vec3; 3] {
    let [x, y, z, w] = q;
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + w * z), 2.0 * (x * z - w * y)],
        [2.0 * (x * y - w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + w * x)],
        [2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

/// Unit quaternion of a rotation matrix (columns).
fn quat_from_matrix(r: &[Vec3; 3]) -> [f32; 4] {
    // m[row][col] = r[col][row]
    let m = |i: usize, j: usize| r[j][i];
    let tr = m(0, 0) + m(1, 1) + m(2, 2);
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [(m(2, 1) - m(1, 2)) / s, (m(0, 2) - m(2, 0)) / s, (m(1, 0) - m(0, 1)) / s, 0.25 * s]
    } else if m(0, 0) > m(1, 1) && m(0, 0) > m(2, 2) {
        let s = (1.0 + m(0, 0) - m(1, 1) - m(2, 2)).sqrt() * 2.0;
        [0.25 * s, (m(0, 1) + m(1, 0)) / s, (m(0, 2) + m(2, 0)) / s, (m(2, 1) - m(1, 2)) / s]
    } else if m(1, 1) > m(2, 2) {
        let s = (1.0 + m(1, 1) - m(0, 0) - m(2, 2)).sqrt() * 2.0;
        [(m(0, 1) + m(1, 0)) / s, 0.25 * s, (m(1, 2) + m(2, 1)) / s, (m(0, 2) - m(2, 0)) / s]
    } else {
        let s = (1.0 + m(2, 2) - m(0, 0) - m(1, 1)).sqrt() * 2.0;
        [(m(0, 2) + m(2, 0)) / s, (m(1, 2) + m(2, 1)) / s, 0.25 * s, (m(1, 0) - m(0, 1)) / s]
    };
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l > 0.0 && l.is_finite() {
        [q[0] / l, q[1] / l, q[2] / l, q[3] / l]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every array a level keeps holds exactly what it uses.
    fn assert_exact(l: &Level) {
        assert_eq!(l.start.capacity(), l.start.len());
        assert_eq!(l.members.capacity(), l.members.len());
        assert_eq!(l.rest_off.capacity(), l.rest_off.len());
        assert_eq!(l.mass.capacity(), l.mass.len());
        assert_eq!(l.verts.capacity(), l.verts.len());
        assert_eq!(l.vstart.capacity(), l.vstart.len());
        assert_eq!(l.vslots.capacity(), l.vslots.len());
        assert_eq!(l.at.capacity(), l.at.len());
        assert_eq!(l.inv_denom.capacity(), l.inv_denom.len());
        assert_eq!(l.vslots.len(), l.members.len());
    }

    /// `layers` flat `n` x `n` grids of spacing `e`, `gap` apart.
    fn stack(layers: usize, n: usize, e: f32, gap: f32) -> Vec<Point3> {
        let mut x = Vec::new();
        for l in 0..layers {
            for j in 0..n {
                for i in 0..n {
                    x.push([i as f32 * e, l as f32 * gap, j as f32 * e]);
                }
            }
        }
        x
    }

    fn most_per_vertex(l: &Level) -> usize {
        (0..l.verts.len()).map(|k| (l.vstart[k + 1] - l.vstart[k]) as usize).max().unwrap_or(0)
    }

    #[test]
    fn the_membership_cap_cuts_and_the_arrays_are_exact() {
        // A thick stack, default radius (4 spacings): the greedy centres
        // reach each vertex in up to the uncapped count; a cap below it
        // cuts, every vertex then sits in at most `cap` clusters, and the
        // level's memory follows the per-membership bound.
        let x = stack(12, 16, 0.01, 0.005);
        let n = x.len();
        let (m, w, s) = (vec![1e-3; n], vec![1e3; n], vec![1e5; n]);
        let full = Level::new(&x, &m, &w, &s, 0.04, 1e-3, MAX_CLUSTERS_PER_VERTEX, PIN_WEIGHT).unwrap();
        assert_eq!(full.capped, 0);
        assert_exact(&full);
        let (nc, nm, nv) = (full.start.len() - 1, full.members.len(), full.verts.len());
        assert_eq!(full.memory_bytes(), 36 * nm + 80 * nc + 28 * nv + 8);
        let most = most_per_vertex(&full);
        assert!(most > 8, "{most}");
        for cap in [4, 8] {
            let l = Level::new(&x, &m, &w, &s, 0.04, 1e-3, cap, PIN_WEIGHT).unwrap();
            assert!(l.capped > 0, "cap {cap}");
            assert!(most_per_vertex(&l) <= cap, "cap {cap}");
            assert_exact(&l);
            // Kept: exactly 36 bytes per membership (member, rest offset,
            // mass share, goal, slot), 80 per cluster (at most one per
            // vertex) and 28 of solver state per free vertex (+ 8 for the
            // two offset arrays' ends): at the cap of 32, at most 1,260
            // bytes per vertex.
            let (nc, nm, nv) = (l.start.len() - 1, l.members.len(), l.verts.len());
            assert_eq!(l.memory_bytes(), 36 * nm + 80 * nc + 28 * nv + 8, "cap {cap}");
            let per_vertex = l.memory_bytes() as f64 / n as f64;
            let bound = (36 * cap + 80 + 28) as f64;
            assert!(per_vertex <= bound, "cap {cap}: {per_vertex} > {bound}");
        }
    }

    #[test]
    fn rotation_extraction_recovers_a_rotation() {
        let q = [0.3f32, -0.2, 0.5, 0.78];
        let l = (q.iter().map(|x| x * x).sum::<f32>()).sqrt();
        let q = q.map(|x| x / l);
        let r = quat_to_matrix(q);
        // A = R · diag(2, 1, 0.5): its rotation is R.
        let a = [scale(r[0], 2.0), r[1], scale(r[2], 0.5)];
        let (_, got) = extract_rotation(&a, [0.0, 0.0, 0.0, 1.0]);
        let (_, got2) = extract_rotation(&a, quat_from_matrix(&got));
        for c in 0..3 {
            for k in 0..3 {
                assert!((got2[c][k] - r[c][k]).abs() < 1e-3, "{got2:?} vs {r:?}");
            }
        }
        let back = quat_to_matrix(quat_from_matrix(&r));
        for c in 0..3 {
            for k in 0..3 {
                assert!((back[c][k] - r[c][k]).abs() < 1e-5);
            }
        }
    }
}

#[cfg(test)]
mod tests_solve {
    use super::*;

    #[test]
    fn a_bent_cluster_goes_back_to_a_rigid_turn() {
        // Rest: a flat 5 x 5 grid, 1 cm spacing. Now: turned 30° about z
        // and then bent.
        let mut rest = Vec::new();
        for j in 0..5 {
            for i in 0..5 {
                rest.push([i as f32 * 0.01, 0.0, j as f32 * 0.01]);
            }
        }
        let n = rest.len();
        let mass = vec![1e-4f32; n];
        let w = vec![1e4f32; n];
        let mut sm = Level::new(&rest, &mass, &w, &vec![1e9; n], 1.0, 1e-3, MAX_CLUSTERS_PER_VERTEX, PIN_WEIGHT).unwrap();
        let (c, s) = (0.5f32.sqrt() * 1.2247449, 0.5);
        let mut x: Vec<Point3> = rest
            .iter()
            .map(|p| {
                let bent = [p[0], -20.0 * p[0] * p[0], p[2]];
                [c * bent[0] - s * bent[1], s * bent[0] + c * bent[1], bent[2]]
            })
            .collect();
        for _ in 0..3 {
            sm.begin();
            sm.solve(&mut x, &w, &[]);
        }
        // Rigid now: every pairwise distance as at rest.
        for a in 0..n {
            for b in 0..n {
                let d0 = length(sub(rest[a], rest[b]));
                let d1 = length(sub(x[a], x[b]));
                assert!((d0 - d1).abs() < 1e-4, "{a} {b}: {d0} vs {d1}");
            }
        }
    }
}
