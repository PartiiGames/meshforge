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
//! substeps, a 10 cm strip clamped at one end drops 2.2 mm at `s` = 1e5
//! and 1.6 mm at 1e7 (98 mm without; tests_stiff.rs).
//!
//! Deterministic: clusters are solved independently from the same
//! positions, vertices then take their clusters' goals in a fixed order.

use std::collections::HashMap;

use crate::math::{add, cross, dot, length, scale, sub, Point3, Vec3};

/// Weight of a pinned vertex in a cluster's fit, over its mass.
const PIN_WEIGHT: f32 = 1e3;

/// Most clusters of one level a vertex belongs to; later clusters leave
/// it out. On a surface that is flat at the cluster's scale a vertex is in
/// at most about 19 (cluster centres are over `0.6 r` apart), so only a
/// cloth crumpled or folded tighter than a cluster at rest reaches this. It
/// bounds a level's memory and time per vertex (the command's budget,
/// `SHAPE_BYTES_PER_VERTEX_LEVEL`).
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
    /// Vertices left out of a cluster by [`MAX_CLUSTERS_PER_VERTEX`].
    capped: usize,
}

impl Level {
    /// Clusters of radius `radius` over the vertices with `stiff[v] > 0`
    /// (rest positions `x`, masses `mass` by slot; 0 for slots not in the
    /// cloth); `w` are the inverse masses (0: pinned, kept in clusters but
    /// never moved). `h` is the substep. `None` if no vertex is stiff.
    pub(crate) fn new(
        x: &[Point3],
        mass: &[f32],
        w: &[f32],
        stiff: &[f32],
        radius: f32,
        h: f32,
    ) -> Option<Level> {
        let n = x.len();
        let pick: Vec<u32> = (0..n as u32)
            .filter(|&v| stiff[v as usize] > 0.0 && mass[v as usize] > 0.0)
            .collect();
        if pick.is_empty() || !(radius > 0.0 && radius.is_finite()) {
            return None;
        }
        // Cells of the radius, keyed without clamping (i64 of f64: a radius
        // of one mean edge keeps the key well inside its range).
        let cell = radius as f64;
        let key = |p: Point3| -> (i64, i64, i64) {
            let f = |c: f32| (c as f64 / cell).floor() as i64;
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
        let mut start = vec![0u32];
        let mut members = Vec::new();
        let mut rest_off = Vec::new();
        let mut mshare = Vec::new();
        let mut count = vec![0u8; n];
        let mut capped = 0;
        for &c in &centres {
            near(x[c as usize], radius, &mut buf);
            let before = buf.len();
            buf.retain(|&v| (count[v as usize] as usize) < MAX_CLUSTERS_PER_VERTEX);
            capped += before - buf.len();
            if buf.len() < 3 {
                continue;
            }
            // Pinned vertices weigh PIN_WEIGHT times their mass in the fit
            // (Müller et al.: fixed particles have infinite mass), so a
            // cluster holding pins turns about them instead of drifting.
            let fw = |v: u32| if w[v as usize] > 0.0 { mass[v as usize] } else { PIN_WEIGHT * mass[v as usize] };
            let tot: f32 = buf.iter().map(|&v| fw(v)).sum();
            let mut cen = [0.0f32; 3];
            for &v in &buf {
                cen = add(cen, scale(x[v as usize], fw(v) / tot));
            }
            for &v in &buf {
                members.push(v);
                rest_off.push(sub(x[v as usize], cen));
                mshare.push(fw(v) / tot);
                count[v as usize] += 1;
            }
            start.push(members.len() as u32);
        }
        if members.is_empty() {
            return None;
        }
        // Per free stiff vertex: its member slots.
        let mut slots_of: Vec<Vec<u32>> = vec![Vec::new(); n];
        for (s, &v) in members.iter().enumerate() {
            slots_of[v as usize].push(s as u32);
        }
        let mut verts = Vec::new();
        let mut vstart = vec![0u32];
        let mut vslots = Vec::new();
        let mut at = Vec::new();
        let mut inv_denom = Vec::new();
        let inv_h2 = 1.0 / (h * h);
        for &v in &pick {
            let vi = v as usize;
            if w[vi] <= 0.0 || slots_of[vi].is_empty() {
                continue;
            }
            // α = 1 / (s·m): a stiffness of s per unit mass.
            let a = inv_h2 / (stiff[vi] * mass[vi]);
            if !a.is_finite() {
                continue;
            }
            verts.push(v);
            vslots.extend_from_slice(&slots_of[vi]);
            vstart.push(vslots.len() as u32);
            at.push(a);
            inv_denom.push(1.0 / (w[vi] + a));
        }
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
    pub(crate) fn new(
        x: &[Point3],
        mass: &[f32],
        w: &[f32],
        stiff: &[f32],
        radius: f32,
        levels: u32,
        h: f32,
    ) -> Option<ShapeMatch> {
        let mut out = Vec::new();
        let mut r = radius;
        for _ in 0..levels.max(1) {
            out.extend(Level::new(x, mass, w, stiff, r, h));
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
    /// all levels.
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
        let mut sm = Level::new(&rest, &mass, &w, &vec![1e9; n], 1.0, 1e-3).unwrap();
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
