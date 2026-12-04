//! Skin weight transfer by weight inpainting (design §4.6, milestone W3).
//!
//! Method: R. Abdrashitov, K. Raichstat, J. Monsen, D. Hill, *Robust Skin
//! Weights Transfer via Weight Inpainting*, SIGGRAPH Asia 2023 Technical
//! Communications [ARMH23]. Written from the paper; no implementation was
//! read. The steps, on the **welded** destination mesh:
//!
//! 1. **Weld** coincident destination vertices ([`super::weld::weld`]), so
//!    vertices split at UV or normal seams are one unknown and get identical
//!    weights (the collar and bracer "tears").
//! 2. **Match** every welded vertex to its closest point on the source
//!    surface ([`super::bvh::Bvh::closest_point`]). A match is kept when it is
//!    closer than `max_distance_rel × source bbox diagonal` and the normals
//!    agree within `max_normal_angle_deg` (or disagree by that much, with
//!    `allow_flipped_normals`, for linings and back faces). The matched weight
//!    is the barycentric blend of the source triangle's vertex weights, with
//!    `exclude_joints` removed.
//! 3. **Exact band.** Vertices closer than the exact distance (default 5 mm)
//!    always match, whatever their normal, and are never smoothed: they move
//!    exactly like the body under them, which is what stops poke-through.
//! 4. **Inpaint** the unmatched vertices: minimise `Σ_j w_jᵀ Q w_j` with the
//!    matched vertices as Dirichlet constraints, where `Q = K M⁻¹ K`
//!    (biharmonic, default) or `Q = K` (Laplacian), `K`/`M` the robust
//!    Laplacian of the destination ([`super::laplacian`], Sharp & Crane 2020),
//!    so open, non-manifold and sliver-ridden garments are fine. `Q_UU` is
//!    the same for every joint: one factorisation, batched right-hand sides.
//! 5. **Shells with no match at all** (a floating accessory): plain closest
//!    point without thresholds, then smoothing over the shell. Reported.
//! 6. **Boundary smoothing** of the inpainted vertices within two rings of
//!    the matched/inpainted boundary, as [ARMH23] recommends, with the
//!    matched vertices held fixed (smoothing them too made sleeves poke
//!    through the shoulder in the W5 evaluation).
//! 7. **Part rules** ([`PartRule`]): rigid shells, rigid to a joint, capped
//!    joint shares (mantles), blending into a joint (helmets).
//! 8. **Sleeve cuffs**, opt-in ([`TransferOptions::cuff_cap`], set by
//!    [`TransferOptions::for_garments`]): the hand + finger share around each
//!    wrist is capped, the excess going to the hand's parent, with the same
//!    function `auto_weights_with` runs on its garment shells (design §15).
//! 9. Top-4 (or 8), min-weight cut, normalise ([`super::post`]), scatter back
//!    to the input vertices.

mod inpaint;
mod parts;

use super::api::{
    CuffCap, PartMode, PartRule, PartSelector, ShellMethod, ShellReport, ShellRole, ShellSelector,
    SkinnedMeshRef, TransferOptions, WeightsOutput, WeightsReport,
};
use super::bvh::Bvh;
use super::laplacian::{robust_laplacian, Laplacian, LaplacianOptions};
use super::post::{finalize4, finalize8, smooth, FinalizeOptions, Influences4};
use super::skeleton_roles::{default_roles, Rig};
use super::weld::{weld, Shells, Weld, UNMAPPED};
use super::{TriMeshRef, WeightsError};
use crate::math::{add, cross, dot, length, scale, sub, Aabb, Point3, Vec3};
use crate::skin::{Influence, SkinWeights, MAX_INFLUENCES};

/// Upper bound of the automatic exact distance (5 mm in glTF metres).
pub const AUTO_EXACT_MAX: f32 = 0.005;

/// Per-shell transfer counters (welded vertices).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellTransferStats {
    /// Matched to the source (exact ones included).
    pub matched: usize,
    /// In the exact band.
    pub exact: usize,
    /// Filled by inpainting.
    pub inpainted: usize,
}

/// Transfer-specific diagnostics, on top of the [`WeightsReport`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransferStats {
    /// One entry per welded shell, in the order of `report.shells`.
    pub shells: Vec<ShellTransferStats>,
    /// Exact-band distance used (model units).
    pub exact_distance: f32,
    /// Match distance used (model units).
    pub max_distance: f32,
    /// Welded vertices in the collar zone ([`TransferOptions::neck_collar`]
    /// with [`TransferOptions::garment_band`]); 0 when the garment has no
    /// neck opening (no collar rule ran) or the rule is off.
    pub collar_vertices: usize,
    /// Diagnostics only ([`TransferOptions::trace_vertices`]): each traced
    /// vertex's row after each step.
    #[doc(hidden)]
    pub trace: Vec<TraceRow>,
}

/// One traced row ([`TransferStats::trace`]): the input vertex, the step,
/// a value the step reports (match status, zone, glue share, ...), the row.
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TraceRow {
    pub vertex: u32,
    pub step: &'static str,
    pub value: f32,
    pub row: Vec<(u16, f32)>,
}

/// Records traced rows (input vertex, welded vertex).
struct Tracer {
    ids: Vec<(u32, u32)>,
    rows: Vec<TraceRow>,
}

impl Tracer {
    fn rec(&mut self, step: &'static str, weights: &SkinWeights, value: impl Fn(usize) -> f32) {
        for &(i, m) in &self.ids {
            let row = weights.get(m as usize);
            let s: f32 = row.iter().map(|x| x.weight).sum::<f32>().max(1e-9);
            let mut r: Vec<(u16, f32)> = row.iter().map(|x| (x.bone, x.weight / s)).collect();
            r.sort_by(|a, b| b.1.total_cmp(&a.1));
            self.rows.push(TraceRow { vertex: i, step, value: value(m as usize), row: r });
        }
    }
}

/// Transfers skin weights from `src` onto `dst` (design §7 customer
/// signature). Never panics on bad input and always returns one row per
/// vertex of `dst`: on an input error, every row binds fully to joint 0.
pub fn transfer_weights(
    src: &SkinnedMeshRef,
    dst: &TriMeshRef,
    opts: &TransferOptions,
) -> Vec<Influences4> {
    match transfer_weights_with(src, dst, opts) {
        Ok(o) => o.weights,
        Err(_) => vec![([0; 4], [1.0, 0.0, 0.0, 0.0]); dst.positions.len()],
    }
}

/// Wall clock where the target has one (`wasm32-unknown-unknown` does not).
struct Clock {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    t: std::time::Instant,
}

impl Clock {
    fn start() -> Clock {
        Clock {
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            t: std::time::Instant::now(),
        }
    }
    fn lap(&mut self, name: &'static str, out: &mut Vec<(&'static str, f32)>) {
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        {
            let now = std::time::Instant::now();
            out.push((name, (now - self.t).as_secs_f32() * 1e3));
            self.t = now;
        }
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        let _ = (name, out);
    }
}

/// Up to 8 influences, unsorted, summing to 1 (or empty).
#[derive(Clone, Copy, Debug, Default)]
struct Row8 {
    n: u8,
    j: [u16; MAX_INFLUENCES],
    w: [f32; MAX_INFLUENCES],
}

impl Row8 {
    fn as_influences(&self) -> Vec<Influence> {
        let mut v: Vec<Influence> = (0..self.n as usize)
            .map(|i| Influence {
                bone: self.j[i],
                weight: self.w[i],
            })
            .collect();
        v.sort_unstable_by(|a, b| b.weight.total_cmp(&a.weight).then(a.bone.cmp(&b.bone)));
        v
    }
}

/// Accumulates weighted joint contributions, keeps the 8 largest, normalises.
#[derive(Default)]
struct Blend {
    acc: Vec<(u16, f64)>,
}

impl Blend {
    fn clear(&mut self) {
        self.acc.clear();
    }
    fn add(&mut self, j: u16, w: f64) {
        if !(w > 0.0) {
            return;
        }
        if let Some(e) = self.acc.iter_mut().find(|e| e.0 == j) {
            e.1 += w;
        } else {
            self.acc.push((j, w));
        }
    }
    fn finish(&mut self) -> Row8 {
        self.acc
            .sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        self.acc.truncate(MAX_INFLUENCES);
        let s: f64 = self.acc.iter().map(|e| e.1).sum();
        let mut r = Row8::default();
        if !(s > 0.0) || !s.is_finite() {
            return r;
        }
        for (i, &(j, w)) in self.acc.iter().enumerate() {
            r.j[i] = j;
            r.w[i] = (w / s) as f32;
        }
        r.n = self.acc.len() as u8;
        r
    }
}

/// Area-weighted vertex normals of a triangle list (zero for unused vertices).
fn vertex_normals(positions: &[Point3], tris: &[[u32; 3]]) -> Vec<Vec3> {
    let mut acc = vec![[0f32; 3]; positions.len()];
    for t in tris {
        let p = t.map(|i| positions[i as usize]);
        let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        for &i in t {
            acc[i as usize] = add(acc[i as usize], n);
        }
    }
    for n in &mut acc {
        let l = length(*n);
        *n = if l > 0.0 {
            scale(*n, 1.0 / l)
        } else {
            [0.0; 3]
        };
    }
    acc
}

fn unit_or_zero(n: Vec3) -> Vec3 {
    let l = length(n);
    if l > 1e-12 && l.is_finite() {
        scale(n, 1.0 / l)
    } else {
        [0.0; 3]
    }
}

/// A transfer source prepared once (BVH, normals, size) and reused for
/// every destination: hlab transfers one body onto many garments, hair and
/// accessories, and the BVH is the largest fixed cost of a call.
pub struct TransferSource<'a> {
    positions: &'a [Point3],
    indices: &'a [u32],
    weights: &'a [Influences4],
    bvh: Bvh,
    /// Unit normal per source vertex (zero where unknown).
    normals: Vec<Vec3>,
    diag: f32,
}

impl<'a> TransferSource<'a> {
    /// Validates `src` and builds its BVH and normals (input normals if
    /// given, else area-weighted normals smoothed across seams).
    pub fn new(src: &SkinnedMeshRef<'a>) -> Result<Self, WeightsError> {
        src.mesh.validate()?;
        if src.weights.len() != src.mesh.positions.len() {
            return Err(WeightsError::WeightCount {
                weights: src.weights.len(),
                vertices: src.mesh.positions.len(),
            });
        }
        let diag =
            Aabb::from_points(src.mesh.positions.iter().copied()).map_or(0.0, |b| length(b.size()));
        let bvh = Bvh::from_indices(src.mesh.positions, src.mesh.indices);
        let normals = match src.mesh.normals {
            Some(nr) => nr.iter().map(|&n| unit_or_zero(n)).collect(),
            None => {
                let sw = weld(&src.mesh, 1e-5);
                let wn = vertex_normals(&sw.positions, &sw.tris);
                sw.scatter(&wn, [0.0; 3])
            }
        };
        Ok(TransferSource {
            positions: src.mesh.positions,
            indices: src.mesh.indices,
            weights: src.weights,
            bvh,
            normals,
            diag,
        })
    }

    /// Heap bytes held (BVH and normals).
    pub fn memory_bytes(&self) -> usize {
        self.bvh.memory_bytes() + self.normals.len() * 12
    }
}

/// The source as seen by one call (with that call's excluded joints).
struct Source<'s> {
    positions: &'s [Point3],
    indices: &'s [u32],
    bvh: &'s Bvh,
    normals: &'s [Vec3],
    weights: &'s [Influences4],
    excluded: &'s [u16],
    diag: f32,
}

impl Source<'_> {
    /// Barycentric blend of the weights at the corners of source triangle `t`.
    fn blend(&self, t: u32, bary: [f32; 3], b: &mut Blend) -> Row8 {
        b.clear();
        let tri = &self.indices[3 * t as usize..3 * t as usize + 3];
        for k in 0..3 {
            let (j, w) = &self.weights[tri[k] as usize];
            let s: f64 = (0..4)
                .filter(|&i| w[i] > 0.0 && w[i].is_finite() && !self.excluded.contains(&j[i]))
                .map(|i| w[i] as f64)
                .sum();
            if !(s > 0.0) {
                continue;
            }
            for i in 0..4 {
                if w[i] > 0.0 && w[i].is_finite() && !self.excluded.contains(&j[i]) {
                    b.add(j[i], bary[k].max(0.0) as f64 * w[i] as f64 / s);
                }
            }
        }
        b.finish()
    }

    fn normal_at(&self, t: u32, bary: [f32; 3]) -> Vec3 {
        let tri = &self.indices[3 * t as usize..3 * t as usize + 3];
        let mut n = [0f32; 3];
        for k in 0..3 {
            n = add(n, scale(self.normals[tri[k] as usize], bary[k]));
        }
        unit_or_zero(n)
    }

    /// Closest-point copy with no thresholds (fallback).
    fn closest_copy(&self, p: Point3, b: &mut Blend) -> Row8 {
        match self.bvh.closest_point(p, f32::INFINITY) {
            Some(h) => self.blend(h.tri, h.bary, b),
            None => self.nearest_vertex_copy(p),
        }
    }

    /// For a source without triangles: the nearest source vertex's weights.
    fn nearest_vertex_copy(&self, p: Point3) -> Row8 {
        let mut best = (f32::INFINITY, usize::MAX);
        for (i, q) in self.positions.iter().enumerate() {
            let d = sub(*q, p);
            let d2 = dot(d, d);
            if d2 < best.0 {
                best = (d2, i);
            }
        }
        let mut b = Blend::default();
        if best.1 != usize::MAX {
            let (j, w) = &self.weights[best.1];
            for i in 0..4 {
                if w[i].is_finite() && !self.excluded.contains(&j[i]) {
                    b.add(j[i], w[i] as f64);
                }
            }
        }
        b.finish()
    }
}

/// Match status of a welded destination vertex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Unmatched,
    Matched,
    Exact,
}

struct MatchParams {
    max_d2: f32,
    exact: f32,
    cos_max: f32,
    flipped: bool,
}

fn match_vertex(
    src: &Source,
    p: Point3,
    n: Vec3,
    mp: &MatchParams,
    b: &mut Blend,
) -> (Status, f32, Row8) {
    let Some(h) = src.bvh.closest_point(p, mp.max_d2) else {
        return (Status::Unmatched, f32::INFINITY, Row8::default());
    };
    let d = h.dist2.max(0.0).sqrt();
    let status = if d <= mp.exact {
        Status::Exact
    } else {
        let ns = src.normal_at(h.tri, h.bary);
        let c = dot(n, ns);
        let degenerate = dot(n, n) == 0.0 || dot(ns, ns) == 0.0;
        if degenerate || c >= mp.cos_max || (mp.flipped && -c >= mp.cos_max) {
            Status::Matched
        } else {
            Status::Unmatched
        }
    };
    if status == Status::Unmatched {
        return (status, d, Row8::default());
    }
    let row = src.blend(h.tri, h.bary, b);
    if row.n == 0 {
        // All of the source weight was on excluded joints.
        return (Status::Unmatched, d, row);
    }
    (status, d, row)
}

fn run_matches(
    src: &Source,
    positions: &[Point3],
    normals: &[Vec3],
    mp: &MatchParams,
) -> (Vec<Status>, Vec<Row8>) {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        positions
            .par_iter()
            .zip(normals.par_iter())
            .map_init(Blend::default, |b, (&p, &n)| {
                let m = match_vertex(src, p, n, mp, b);
                (m.0, m.2)
            })
            .unzip()
    }
    #[cfg(not(feature = "rayon"))]
    {
        let mut b = Blend::default();
        let mut status = Vec::with_capacity(positions.len());
        let mut rows = Vec::with_capacity(positions.len());
        for (&p, &n) in positions.iter().zip(normals) {
            let m = match_vertex(src, p, n, mp, &mut b);
            status.push(m.0);
            rows.push(m.2);
        }
        (status, rows)
    }
}

/// Loose cloth (design §13): a matched vertex farther than the exact band
/// from the body takes the average of the body's weights over a ball of
/// radius `k·(d − exact)` (at most 3 % of the source diagonal) around its
/// closest point, walked over the welded source surface, with the weight
/// `(1 − (r/R)²)²`, instead of the weights at the closest point alone. A
/// sleeve cuff that stands off the wrist then blends the hand and forearm
/// as the skin it spans does, so its rings do not roll by different angles
/// and fold (the closest-point copy put hand 0.26 and 0.65 on the two ends
/// of one cuff triangle 75 mm off the forearm axis). Vertices within the
/// exact band are untouched. Sequential, in vertex order (deterministic).
fn loose_blend(
    src: &Source,
    dpos: &[Point3],
    status: &[Status],
    rows: &mut [Row8],
    exact: f32,
    k: f32,
) {
    let r_max = 0.03 * src.diag;
    let loose: Vec<usize> = (0..dpos.len())
        .filter(|&v| status[v] == Status::Matched)
        .collect();
    if loose.is_empty() {
        return;
    }
    let sw = weld(&TriMeshRef::new(src.positions, src.indices), 1e-5);
    let (off, nb) = adjacency(sw.num_vertices(), &sw.tris);
    let mut seen = vec![u32::MAX; sw.num_vertices()];
    let mut stack: Vec<u32> = Vec::new();
    let mut b = Blend::default();
    for (stamp, &v) in loose.iter().enumerate() {
        let Some(h) = src.bvh.closest_point(dpos[v], f32::INFINITY) else {
            continue;
        };
        let d = h.dist2.max(0.0).sqrt();
        let r = (k * (d - exact)).min(r_max);
        if !(r > 0.0) {
            continue;
        }
        let c = h.point;
        b.clear();
        stack.clear();
        let tri = &src.indices[3 * h.tri as usize..3 * h.tri as usize + 3];
        for &i in tri {
            let m = sw.vert_map[i as usize];
            if m != UNMAPPED && seen[m as usize] != stamp as u32 {
                seen[m as usize] = stamp as u32;
                stack.push(m);
            }
        }
        let mut any = false;
        while let Some(m) = stack.pop() {
            let q = sw.positions[m as usize];
            let e = sub(q, c);
            let x = dot(e, e) / (r * r);
            if x < 1.0 {
                let g = ((1.0 - x) * (1.0 - x)) as f64;
                let (j, w) = &src.weights[sw.vert_src[m as usize] as usize];
                let s: f64 = (0..4)
                    .filter(|&i| w[i] > 0.0 && w[i].is_finite() && !src.excluded.contains(&j[i]))
                    .map(|i| w[i] as f64)
                    .sum();
                if s > 0.0 {
                    for i in 0..4 {
                        if w[i] > 0.0 && w[i].is_finite() && !src.excluded.contains(&j[i]) {
                            b.add(j[i], g * w[i] as f64 / s);
                            any = true;
                        }
                    }
                }
            }
            // Walk on while inside the ball (the triangle's own corners may
            // lie outside it on a coarse body; they still seed the walk).
            if x < 1.0 || tri.iter().any(|&i| sw.vert_map[i as usize] == m) {
                for &o in &nb[off[m as usize] as usize..off[m as usize + 1] as usize] {
                    if seen[o as usize] != stamp as u32 {
                        seen[o as usize] = stamp as u32;
                        stack.push(o);
                    }
                }
            }
        }
        if any {
            let row = b.finish();
            if row.n > 0 {
                rows[v] = row;
            }
        }
    }
}

/// Validates a [`CuffCap`] and builds its rig.
fn cuff_rig(c: &CuffCap) -> Result<Rig, WeightsError> {
    c.skeleton.validate()?;
    let roles = match &c.joint_roles {
        Some(r) if r.len() != c.skeleton.len() => {
            return Err(WeightsError::JointRoleCount {
                roles: r.len(),
                joints: c.skeleton.len(),
            })
        }
        Some(r) => r.clone(),
        None => default_roles(&c.skeleton),
    };
    Ok(Rig::new(&c.skeleton, &roles))
}

/// [`super::heat::cuff_cap`] over the welded rows, rigid part vertices
/// excluded; only the rows it changed are written back.
fn cap_cuffs(c: &CuffCap, rig: &Rig, pos: &[Point3], rigid: &[bool], weights: &mut SkinWeights) {
    // The cap reads shares of a row summing to 1 (inpainted and smoothed
    // rows are only normalised at the end).
    let mut rows: Vec<(u32, Vec<Influence>)> = (0..weights.len())
        .filter(|&v| !rigid[v])
        .map(|v| {
            let mut r = weights.get(v).to_vec();
            let s: f32 = r.iter().map(|i| i.weight).sum();
            if s > 0.0 {
                r.iter_mut().for_each(|i| i.weight /= s);
            }
            (v as u32, r)
        })
        .collect();
    let before: Vec<usize> = rows.iter().map(|r| r.1.len()).collect();
    super::heat::cuff_cap(&mut rows, pos, rig, &c.skeleton, c.max_hand_share);
    for ((v, row), n0) in rows.iter().zip(before) {
        // The cap moves weight to the parent by pushing one entry per hand.
        if row.len() != n0 {
            super::heat::set_row(weights, *v as usize, row);
        }
    }
}

/// The garment rules' context (design §21.4): the body scale, the mean
/// edge length and the arm joints, all from the source, the skeleton and
/// the destination mesh.
struct GarmentCtx {
    /// Body height / 1.75 (the source's vertical extent).
    k: f32,
    /// Mean edge length of the destination.
    edge: f32,
    /// Joints of the arms: each upper arm joint and its descendants.
    arm: Vec<bool>,
    /// The upper arm joints' heads.
    upper_arms: Vec<Point3>,
    /// The neck joint's head.
    neck: Option<Point3>,
}

impl GarmentCtx {
    fn new(source: &Source, opts: &TransferOptions, rig: Option<&Rig>, pos: &[Point3], tris: &[[u32; 3]]) -> Option<GarmentCtx> {
        let (cc, rig) = (opts.cuff_cap.as_ref()?, rig?);
        let skel = &cc.skeleton;
        let (lo, hi) = source.positions.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[1]), h.max(p[1])));
        let k = ((hi - lo) / 1.75).clamp(0.3, 3.0);
        let (mut sum, mut cnt) = (0.0f64, 0usize);
        for t in tris {
            for q in 0..3 {
                sum += length(sub(pos[t[q] as usize], pos[t[(q + 1) % 3] as usize])) as f64;
                cnt += 1;
            }
        }
        let edge = if cnt > 0 { (sum / cnt as f64) as f32 } else { 0.016 * k };
        let nj = skel.len();
        let mut arm = vec![false; nj];
        for sh in &rig.shoulders {
            for j in 0..nj {
                let mut cur = Some(j as u16);
                while let Some(c) = cur {
                    if c == sh.arm {
                        arm[j] = true;
                        break;
                    }
                    cur = skel.bones[c as usize].parent;
                }
            }
        }
        Some(GarmentCtx {
            k,
            edge: edge.max(1e-6),
            arm,
            upper_arms: rig.shoulders.iter().map(|s| rig.pos[s.arm as usize]).collect(),
            neck: rig.shoulders.first().and_then(|s| s.neck).map(|j| rig.pos[j as usize]),
        })
    }

    /// Rounds for `r` given at 16 mm·k edges, scaled when `scale` so the
    /// smoothing reaches the same distance on any mesh (diffusion reach goes
    /// as edge·√rounds).
    fn rounds(&self, r: u32, scale: bool) -> usize {
        if !scale {
            return r as usize;
        }
        let f = (0.016 * self.k / self.edge).powi(2);
        ((r as f32 * f).round() as usize).clamp(1, 8 * r as usize)
    }

    fn arm_share(&self, row: &[Influence]) -> f32 {
        let s: f32 = row.iter().map(|x| x.weight).sum::<f32>().max(1e-9);
        row.iter().filter(|x| self.arm.get(x.bone as usize).copied().unwrap_or(false)).map(|x| x.weight).sum::<f32>() / s
    }

    /// Sleeves: vertices whose closest body row is half or more on an arm
    /// take that row and are held.
    fn sleeves(&self, source: &Source, pos: &[Point3], rigid: &[bool], weights: &mut SkinWeights, held: &mut [bool]) {
        let mut b = Blend::default();
        for v in 0..weights.len().min(pos.len()) {
            if rigid[v] {
                continue;
            }
            let row = source.closest_copy(pos[v], &mut b).as_influences();
            if self.arm_share(&row) >= 0.5 {
                super::heat::set_row(weights, v, &row);
                held[v] = true;
            }
        }
    }

    /// Holds arm-dominant rows within 15 mm·k of the skin.
    fn hold_arm(&self, source: &Source, pos: &[Point3], weights: &SkinWeights, held: &mut [bool]) {
        let r = 0.015 * self.k;
        for v in 0..weights.len().min(pos.len()) {
            if held[v] || self.arm_share(weights.get(v)) < 0.5 {
                continue;
            }
            if source.bvh.closest_point(pos[v], r * r).is_some() {
                held[v] = true;
            }
        }
    }

    /// The armpit zone: within 0.12·k of a point 0.07·k under each upper
    /// arm joint.
    fn armpits(&self, pos: &[Point3]) -> Vec<bool> {
        let c: Vec<Point3> = self.upper_arms.iter().map(|a| [a[0], a[1] - 0.07 * self.k, a[2]]).collect();
        pos.iter().map(|p| c.iter().any(|q| length(sub(*p, *q)) < 0.12 * self.k)).collect()
    }

    /// The collar band (design §21.4): the garment's boundary loop nearest
    /// the neck joint, if one comes within `0.15·k` of it ([`neck_opening`]);
    /// the zone is 1 within `0.05·k` along the mesh from it, fading to 0 at
    /// `0.10·k`. `None` when there is no such opening.
    fn collar_band(&self, source: &Source, pos: &[Point3], tris: &[[u32; 3]], v5: bool, standoff: bool) -> Option<Vec<f32>> {
        let neck = self.neck?;
        let loop_v = neck_opening(pos, tris, neck, 0.15 * self.k, 0.10 * self.k)?;
        let far = if standoff { 0.15 * self.k } else { 0.10 * self.k };
        let d = geodesic_from(pos, tris, &loop_v, far);
        let a = 0.05 * self.k;
        let ss = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let off = 0.02 * self.k;
        Some(
            d.iter()
                .enumerate()
                .map(|(v, &x)| {
                    // rule 4: cloth standing off the skin reaches farther
                    let b = if standoff && x < far && source.bvh.closest_point(pos[v], off * off).is_none() { 0.15 * self.k } else { 0.10 * self.k };
                    let mut z = if x <= a { 1.0 } else if x >= b { 0.0 } else { 1.0 - ss((x - a) / (b - a)) };
                    if v5 {
                        // rule 1: and within a sphere round the neck joint
                        let r = 0.15 * self.k;
                        z *= 1.0 - ss((length(sub(pos[v], neck)) - 0.6 * r) / (0.4 * r));
                    }
                    z
                })
                .collect(),
        )
    }
}

/// The boundary loop of `tris` nearest `neck` (by its closest vertex),
/// when that vertex is within `max_d`: the vertices of a garment's neck
/// opening, those within `spread` of the closest one's distance. `None` for a closed garment or an opening far from the neck (a
/// skirt's waist). Boundary edges are those used by exactly one triangle;
/// loops are their connected components.
pub(crate) fn neck_opening(pos: &[Point3], tris: &[[u32; 3]], neck: Point3, max_d: f32, spread: f32) -> Option<Vec<u32>> {
    let mut count: std::collections::HashMap<(u32, u32), u32> = std::collections::HashMap::new();
    for t in tris {
        for q in 0..3 {
            let (a, b) = (t[q], t[(q + 1) % 3]);
            *count.entry((a.min(b), a.max(b))).or_insert(0) += 1;
        }
    }
    let mut adj: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
    let mut edges: Vec<(u32, u32)> = count.into_iter().filter(|e| e.1 == 1).map(|e| e.0).collect();
    edges.sort_unstable();
    for &(a, b) in &edges {
        adj.entry(a).or_default().push(b);
        adj.entry(b).or_default().push(a);
    }
    let mut verts: Vec<u32> = adj.keys().copied().collect();
    verts.sort_unstable();
    let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut best: Option<(f32, Vec<u32>)> = None;
    for &s in &verts {
        if !seen.insert(s) {
            continue;
        }
        let mut comp = vec![s];
        let mut stack = vec![s];
        while let Some(v) = stack.pop() {
            for &o in &adj[&v] {
                if seen.insert(o) {
                    comp.push(o);
                    stack.push(o);
                }
            }
        }
        let d = comp.iter().map(|&v| length(sub(pos[v as usize], neck))).fold(f32::MAX, f32::min);
        if d <= max_d && best.as_ref().is_none_or(|b| d < b.0) {
            best = Some((d, comp));
        }
    }
    // only the loop's part near the neck: on an open sheet (a cape) the
    // one boundary loop also runs down the sides and the hem
    best.map(|(d, comp)| comp.into_iter().filter(|&v| length(sub(pos[v as usize], neck)) <= d + spread).collect())
}

/// Distance along the mesh's edges from `seeds` (Dijkstra), capped at
/// `cap` (farther vertices get `f32::MAX`).
pub(crate) fn geodesic_from(pos: &[Point3], tris: &[[u32; 3]], seeds: &[u32], cap: f32) -> Vec<f32> {
    let n = pos.len();
    let (off, nb) = adjacency(n, tris);
    let mut d = vec![f32::MAX; n];
    let mut heap: std::collections::BinaryHeap<std::cmp::Reverse<(u32, u32)>> = std::collections::BinaryHeap::new();
    // distances as f32 bits are ordered for non-negative values
    for &s in seeds {
        d[s as usize] = 0.0;
        heap.push(std::cmp::Reverse((0f32.to_bits(), s)));
    }
    while let Some(std::cmp::Reverse((db, v))) = heap.pop() {
        let dv = f32::from_bits(db);
        if dv > d[v as usize] || dv > cap {
            continue;
        }
        for &o in &nb[off[v as usize] as usize..off[v as usize + 1] as usize] {
            let nd = dv + length(sub(pos[o as usize], pos[v as usize]));
            if nd < d[o as usize] && nd <= cap {
                d[o as usize] = nd;
                heap.push(std::cmp::Reverse((nd.to_bits(), o)));
            }
        }
    }
    d
}

/// The collar rule ([`TransferOptions::neck_collar`], design §21.3), all
/// of it derived from the skeleton and the geometry: the neck joint is the
/// rig's (the upper spine's child towards the head), the zone a distance
/// from it scaled by the source's height.
#[allow(clippy::too_many_arguments)]
fn neck_collar(
    source: &Source,
    c: &CuffCap,
    rig: &Rig,
    pos: &[Point3],
    tris: &[[u32; 3]],
    rigid: &[bool],
    stiffness: &super::sparse::SymCsc,
    weights: &mut SkinWeights,
    band: Option<&Option<Vec<f32>>>,
    rounds: usize,
    v5: bool,
    glue5: bool,
    drop_above: bool,
    skin_cap: bool,
    fold_parent: u8,
    tr: &mut Tracer,
) {
    let Some(neck) = rig.shoulders.first().and_then(|s| s.neck) else { return };
    let skel = &c.skeleton;
    // joints above the neck: its descendants
    let nj = skel.len();
    let mut above = vec![false; nj];
    for j in 0..nj {
        let mut p = skel.bones[j].parent;
        while let Some(q) = p {
            if q == neck {
                above[j] = true;
                break;
            }
            p = skel.bones[q as usize].parent;
        }
    }
    // the neck group: the neck and its descendants (the collar's own share)
    let mut neck_group = above.clone();
    if (neck as usize) < nj {
        neck_group[neck as usize] = true;
    }
    // v5 (rule 3): only the head and above fold, into the joint under the
    // head; the head is the eyes' parent (their roles), else nothing folds
    let mut into = neck;
    if v5 {
        let roles = c.joint_roles.clone().unwrap_or_else(|| default_roles(skel));
        let head = (0..nj).find(|&j| roles[j] == super::api::JointRole::Eye).and_then(|e| skel.bones[e].parent);
        let mut keep = vec![false; nj];
        if let Some(h) = head {
            into = skel.bones[h as usize].parent.unwrap_or(neck);
            for j in 0..nj {
                let mut p = Some(j as u16);
                while let Some(q) = p {
                    if q == h {
                        keep[j] = true;
                        break;
                    }
                    p = skel.bones[q as usize].parent;
                }
            }
        }
        above = keep;
    }
    // design §21.14: with `fold_parent`, the above-neck share goes to the
    // neck joint's parent (1: everywhere; 2: only ahead of the neck joint's
    // coronal plane, the front read off the feet: toes stand ahead of the shins)
    let parent = skel.bones.get(neck as usize).and_then(|b| b.parent).unwrap_or(neck);
    let n0 = weights.len().min(pos.len());
    let to_parent: Vec<bool> = match fold_parent {
        0 => vec![false; n0],
        1 => vec![true; n0],
        _ => {
            let side = rig.shoulders.get(1).map_or([1.0, 0.0, 0.0], |s1| sub(rig.pos[rig.shoulders[0].arm as usize], rig.pos[s1.arm as usize]));
            let up = sub(rig.pos[neck as usize], rig.pos[parent as usize]);
            let f = cross(side, up);
            let fl = length(f).max(1e-12);
            let mut fwd = f.map(|x| x / fl);
            // the sign: the lowest 3% of the body (the feet) against the band above them
            let (lo, hi) = source.positions.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[1]), h.max(p[1])));
            let h = hi - lo;
            let mean_at = |a: f32, b: f32| -> f32 {
                let (mut s_, mut c) = (0.0f32, 0.0f32);
                for p in source.positions.iter().filter(|p| p[1] >= lo + a * h && p[1] < lo + b * h) {
                    s_ += dot(*p, fwd);
                    c += 1.0;
                }
                if c > 0.0 { s_ / c } else { 0.0 }
            };
            if mean_at(0.0, 0.03) < mean_at(0.08, 0.14) {
                fwd = fwd.map(|x| -x);
            }
            let np0 = rig.pos[neck as usize];
            (0..n0).map(|v| dot(sub(pos[v], np0), fwd) > 0.0).collect()
        }
    };
    let fold_v = |row: &[Influence], v: Option<usize>| -> Vec<Influence> {
        let into = if v.is_some_and(|v| to_parent.get(v).copied().unwrap_or(false)) { parent } else { into };
        let mut out: Vec<Influence> = Vec::with_capacity(row.len());
        if drop_above {
            // design §21.9: the joints above the neck leave the garment and
            // the row is renormalised over the joints it keeps (a row with
            // nothing else left keeps the neck)
            let kept: f32 = row.iter().filter(|x| !((x.bone as usize) < nj && above[x.bone as usize])).map(|x| x.weight).sum();
            let total: f32 = row.iter().map(|x| x.weight).sum();
            if kept > 1e-6 {
                for x in row.iter().filter(|x| !((x.bone as usize) < nj && above[x.bone as usize])) {
                    out.push(Influence { bone: x.bone, weight: x.weight * total / kept });
                }
                return out;
            }
        }
        for x in row {
            let b = if (x.bone as usize) < nj && above[x.bone as usize] { into } else { x.bone };
            match out.iter_mut().find(|o| o.bone == b) {
                Some(o) => o.weight += x.weight,
                None => out.push(Influence { bone: b, weight: x.weight }),
            }
        }
        out
    };
    let n = weights.len().min(pos.len());
    // the source's height and the neck joint
    let (lo, hi) = source.positions.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[1]), h.max(p[1])));
    let k = ((hi - lo) / 1.75).clamp(0.3, 3.0);
    let np = rig.pos[neck as usize];
    let (reach, inner) = (0.15 * k, 0.6 * 0.15 * k);
    let (glue_reach, glue_inner) = (0.19 * k, 0.7 * 0.19 * k);
    let (off0, off1) = (0.008 * k, 0.022 * k);
    let ss = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    // 1. fold everywhere
    for v in 0..n {
        if rigid[v] {
            continue;
        }
        let r = fold_v(weights.get(v), Some(v));
        super::heat::set_row(weights, v, &r);
    }
    tr.rec("collar 1 fold (value: 1 = into the neck's parent)", weights, |v| to_parent.get(v).copied().unwrap_or(false) as u8 as f32);
    // 2. the collar zone, blended toward its mean: the band from the neck
    // opening when given (no opening = no collar rule), else a sphere round
    // the neck joint
    let zone: Vec<f32> = match band {
        Some(Some(b)) => (0..n).map(|v| if rigid[v] { 0.0 } else { b[v] }).collect(),
        Some(None) => {
            tr.rec("collar: no neck opening, rule stops", weights, |_| 0.0);
            return;
        }
        None => (0..n).map(|v| if rigid[v] { 0.0 } else { 1.0 - ss((length(sub(pos[v], np)) - inner) / (reach - inner)) }).collect(),
    };
    let mut mean: Vec<(u16, f32)> = Vec::new();
    let mut cnt = 0.0f32;
    for v in 0..n {
        if zone[v] >= 1.0 {
            let row = weights.get(v);
            let s: f32 = row.iter().map(|x| x.weight).sum::<f32>().max(1e-9);
            for x in row {
                match mean.iter_mut().find(|m| m.0 == x.bone) {
                    Some(m) => m.1 += x.weight / s,
                    None => mean.push((x.bone, x.weight / s)),
                }
            }
            cnt += 1.0;
        }
    }
    if cnt > 0.0 {
        for v in 0..n {
            let t = zone[v];
            if t <= 0.0 {
                continue;
            }
            let row = weights.get(v);
            let s: f32 = row.iter().map(|x| x.weight).sum::<f32>().max(1e-9);
            let mut out: Vec<Influence> = row.iter().map(|x| Influence { bone: x.bone, weight: (1.0 - t) * x.weight / s }).collect();
            for &(b, m) in &mean {
                let add = t * m / cnt;
                match out.iter_mut().find(|o| o.bone == b) {
                    Some(o) => o.weight += add,
                    None => out.push(Influence { bone: b, weight: add }),
                }
            }
            out.sort_by(|a, b| b.weight.total_cmp(&a.weight).then(a.bone.cmp(&b.bone)));
            out.truncate(MAX_INFLUENCES);
            super::heat::set_row(weights, v, &out);
        }
        tr.rec("collar 2 blend (value: zone)", weights, |v| zone[v]);
        // smoothed over the zone, as one piece
        let mask: Vec<bool> = zone.iter().map(|&t| t > 0.0).collect();
        smooth(weights, stiffness, rounds, 0.5, Some(&mask));
        tr.rec("collar 3 zone smoothing (value: zone)", weights, |v| zone[v]);
    }
    // 3. the glue: cloth close to the skin near the neck takes the skin's row
    let mut gl = vec![0.0f32; n];
    for v in 0..n {
        if rigid[v] {
            continue;
        }
        let dn = length(sub(pos[v], np));
        let mut zg = 1.0 - ss((dn - glue_inner) / (glue_reach - glue_inner));
        if !glue5 {
            if let Some(Some(_)) = band {
                // with the band, only cloth in the collar zone is glued
                zg = zg.min(zone[v]);
            }
        }
        if zg <= 0.0 {
            continue;
        }
        let Some(hit) = source.bvh.closest_point(pos[v], off1 * off1) else { continue };
        let d = hit.dist2.sqrt();
        gl[v] = zg * (1.0 - ss((d - off0) / (off1 - off0)));
    }
    if glue5 {
        // the glue share evened over the mesh (6 rounds, rigid rows fixed)
        let (off, nb) = adjacency(n, tris);
        for _ in 0..6 {
            let prev = gl.clone();
            for v in 0..n {
                let ns = &nb[off[v] as usize..off[v + 1] as usize];
                if rigid[v] || ns.is_empty() {
                    continue;
                }
                gl[v] = 0.5 * prev[v] + 0.5 * ns.iter().map(|&o| prev[o as usize]).sum::<f32>() / ns.len() as f32;
            }
        }
    }
    let mut b = Blend::default();
    for v in 0..n {
        let g = gl[v];
        if rigid[v] || g <= 0.0 {
            continue;
        }
        let skin = fold_v(&source.closest_copy(pos[v], &mut b).as_influences(), Some(v));
        let row = weights.get(v);
        let s: f32 = row.iter().map(|x| x.weight).sum::<f32>().max(1e-9);
        let ss_: f32 = skin.iter().map(|x| x.weight).sum::<f32>().max(1e-9);
        let mut out: Vec<Influence> = row.iter().map(|x| Influence { bone: x.bone, weight: (1.0 - g) * x.weight / s }).collect();
        // the target: the skin's row, or with the v5 glue the collar's own neck share
        // plus the skin's trunk share scaled to the rest
        let target: Vec<Influence> = if glue5 {
            let own_neck: f32 = row.iter().filter(|x| neck_group.get(x.bone as usize).copied().unwrap_or(false)).map(|x| x.weight / s).sum();
            let skin_trunk: f32 = skin.iter().filter(|x| !neck_group.get(x.bone as usize).copied().unwrap_or(false)).map(|x| x.weight / ss_).sum();
            let mut t: Vec<Influence> = row.iter().filter(|x| neck_group.get(x.bone as usize).copied().unwrap_or(false)).map(|x| Influence { bone: x.bone, weight: x.weight / s }).collect();
            if skin_trunk > 1e-6 {
                for x in skin.iter().filter(|x| !neck_group.get(x.bone as usize).copied().unwrap_or(false)) {
                    t.push(Influence { bone: x.bone, weight: x.weight / ss_ / skin_trunk * (1.0 - own_neck) });
                }
            } else {
                t = skin.iter().map(|x| Influence { bone: x.bone, weight: x.weight / ss_ }).collect();
            }
            t
        } else {
            // (kept as `g * w / sum` below: W2's recorded hashes)
            skin.clone()
        };
        for x in &target {
            let add = if glue5 { g * x.weight } else { g * x.weight / ss_ };
            match out.iter_mut().find(|o| o.bone == x.bone) {
                Some(o) => o.weight += add,
                None => out.push(Influence { bone: x.bone, weight: add }),
            }
        }
        out.sort_by(|a, b| b.weight.total_cmp(&a.weight).then(a.bone.cmp(&b.bone)));
        out.truncate(MAX_INFLUENCES);
        super::heat::set_row(weights, v, &out);
    }
    // 4. (design §21.12) in the collar zone, no row carries more of the neck
    // joint than the skin under it does, the skin's joints above the neck
    // dropped and its row renormalised; the excess goes to the row's other
    // joints in proportion. After the smoothing and the glue.
    tr.rec("collar 4 glue (value: glue share)", weights, |v| gl[v]);
    if skin_cap {
        let is_above = |b: u16| (b as usize) < nj && neck_group[b as usize] && b != neck;
        for v in 0..n {
            if rigid[v] || zone[v] <= 0.0 {
                continue;
            }
            let skin = source.closest_copy(pos[v], &mut b).as_influences();
            let kept: f32 = skin.iter().filter(|x| !is_above(x.bone)).map(|x| x.weight).sum();
            if kept <= 1e-6 {
                continue;
            }
            let cap = skin.iter().filter(|x| x.bone == neck).map(|x| x.weight).sum::<f32>() / kept;
            let row = weights.get(v);
            let s: f32 = row.iter().map(|x| x.weight).sum::<f32>().max(1e-9);
            let wn = row.iter().filter(|x| x.bone == neck).map(|x| x.weight).sum::<f32>() / s;
            if wn <= cap || 1.0 - wn <= 1e-6 {
                continue;
            }
            let scale = (1.0 - cap) / (1.0 - wn);
            let mut out: Vec<Influence> = row.iter().map(|x| Influence { bone: x.bone, weight: if x.bone == neck { cap } else { x.weight / s * scale } }).filter(|x| x.weight > 0.0).collect();
            out.sort_by(|a, b| b.weight.total_cmp(&a.weight).then(a.bone.cmp(&b.bone)));
            super::heat::set_row(weights, v, &out);
        }
        tr.rec("collar 5 cap", weights, |v| zone[v]);
    }
}

/// Welded vertices of the shells chosen by `sel`.
fn select_shells(sel: &ShellSelector, w: &Weld, shells: &Shells, keep: &mut [bool]) {
    let mut chosen = vec![false; shells.count()];
    match sel {
        ShellSelector::Index(i) => {
            if let Some(c) = chosen.get_mut(*i as usize) {
                *c = true;
            }
        }
        ShellSelector::ContainsVertex(v) => {
            if let Some(&m) = w.vert_map.get(*v as usize) {
                if m != UNMAPPED {
                    let s = shells.vert_shell[m as usize];
                    if s != u32::MAX {
                        chosen[s as usize] = true;
                    }
                }
            }
        }
        ShellSelector::TriangleRange(r) => {
            // Every shell with a (surviving) input triangle in the range.
            for (t, src) in w.tri_src.iter().enumerate() {
                if r.contains(src) {
                    chosen[shells.tri_shell[t] as usize] = true;
                }
            }
        }
    }
    for (v, &s) in shells.vert_shell.iter().enumerate() {
        if s != u32::MAX && chosen[s as usize] {
            keep[v] = true;
        }
    }
}

/// Welded vertices selected by a part selector.
fn select(sel: &PartSelector, w: &Weld, shells: &Shells) -> Vec<bool> {
    let mut keep = vec![false; w.num_vertices()];
    match sel {
        PartSelector::All => keep.iter_mut().for_each(|k| *k = true),
        PartSelector::Shell(s) => select_shells(s, w, shells, &mut keep),
        PartSelector::VertexRange(r) => {
            for v in r.clone() {
                match w.vert_map.get(v as usize) {
                    Some(&m) if m != UNMAPPED => keep[m as usize] = true,
                    Some(_) => {}
                    None => break,
                }
            }
        }
    }
    keep
}

/// Welded vertex adjacency (CSR) from triangles.
pub(crate) fn adjacency(n: usize, tris: &[[u32; 3]]) -> (Vec<u32>, Vec<u32>) {
    let mut deg = vec![0u32; n + 1];
    for t in tris {
        for k in 0..3 {
            deg[t[k] as usize] += 2;
        }
    }
    let mut off = vec![0u32; n + 1];
    for v in 0..n {
        off[v + 1] = off[v] + deg[v];
    }
    let mut fill = off.clone();
    let mut nb = vec![0u32; off[n] as usize];
    for t in tris {
        for k in 0..3 {
            let v = t[k] as usize;
            for o in [t[(k + 1) % 3], t[(k + 2) % 3]] {
                nb[fill[v] as usize] = o;
                fill[v] += 1;
            }
        }
    }
    // Dedupe each list.
    let mut out_off = vec![0u32; n + 1];
    let mut out = Vec::with_capacity(nb.len() / 2);
    for v in 0..n {
        let s = &mut nb[off[v] as usize..off[v + 1] as usize];
        s.sort_unstable();
        let mut last = u32::MAX;
        for &x in s.iter() {
            if x != last {
                out.push(x);
                last = x;
            }
        }
        out_off[v + 1] = out.len() as u32;
    }
    (out_off, out)
}

/// Full transfer with report and errors (design §7).
///
/// Errors: bad indices, non-finite positions, mismatched normal or weight
/// counts, or a solver failure. A source without vertices is not an error:
/// every row binds to joint 0 and the report says so.
pub fn transfer_weights_with(
    src: &SkinnedMeshRef,
    dst: &TriMeshRef,
    opts: &TransferOptions,
) -> Result<WeightsOutput, WeightsError> {
    transfer_weights_detailed(src, dst, opts).map(|(o, _)| o)
}

/// As [`transfer_weights_with`], plus per-shell match counts and the
/// distances used ([`TransferStats`]).
pub fn transfer_weights_detailed(
    src: &SkinnedMeshRef,
    dst: &TriMeshRef,
    opts: &TransferOptions,
) -> Result<(WeightsOutput, TransferStats), WeightsError> {
    let prepared = TransferSource::new(src)?;
    transfer_weights_prepared(&prepared, dst, opts)
}

/// As [`transfer_weights_detailed`] with a source prepared once by
/// [`TransferSource::new`] (use it for many destinations of one body).
pub fn transfer_weights_prepared(
    src: &TransferSource,
    dst: &TriMeshRef,
    opts: &TransferOptions,
) -> Result<(WeightsOutput, TransferStats), WeightsError> {
    dst.validate()?;
    let cuff_rig = opts.cuff_cap.as_ref().map(cuff_rig).transpose()?;
    let mut report = WeightsReport::default();
    let mut stats = TransferStats::default();
    let mut tr = Tracer { ids: Vec::new(), rows: Vec::new() };
    if src.positions.is_empty() {
        report
            .warnings
            .push("the source has no vertices: every row bound to joint 0".into());
        report.fallback_used = true;
        let out = WeightsOutput {
            weights: vec![([0; 4], [1.0, 0.0, 0.0, 0.0]); dst.positions.len()],
            weights8: (opts.max_influences >= 8).then(|| {
                vec![([0; 8], [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]); dst.positions.len()]
            }),
            report,
        };
        return Ok((out, stats));
    }
    let mut clock = Clock::start();
    let k_out = if opts.max_influences >= 8 { 8 } else { 4 };

    let source = Source {
        positions: src.positions,
        indices: src.indices,
        bvh: &src.bvh,
        normals: &src.normals,
        weights: src.weights,
        excluded: &opts.exclude_joints,
        diag: src.diag,
    };
    if source.bvh.num_triangles() == 0 {
        report
            .warnings
            .push("source has no triangles: nearest source vertex copy".into());
    }

    // --- Destination: weld, shells, normals.
    let w = weld(dst, opts.weld_epsilon_rel);
    let n = w.num_vertices();
    let shells = Shells::new(&w.positions, &w.tris);
    let normals: Vec<Vec3> = match dst.normals {
        Some(nr) => {
            let mut acc = vec![[0f32; 3]; n];
            for (i, &m) in w.vert_map.iter().enumerate() {
                if m != UNMAPPED {
                    acc[m as usize] = add(acc[m as usize], unit_or_zero(nr[i]));
                }
            }
            acc.into_iter().map(unit_or_zero).collect()
        }
        None => vertex_normals(&w.positions, &w.tris),
    };
    clock.lap("weld", &mut report.timings_ms);
    tr.ids = opts.trace_vertices.iter().filter_map(|&i| w.vert_map.get(i as usize).filter(|&&m| m != UNMAPPED).map(|&m| (i, m))).collect();

    // --- Match.
    let exact = opts
        .exact_distance
        .unwrap_or_else(|| AUTO_EXACT_MAX.min(0.01 * source.diag))
        .max(0.0);
    let d_max = (opts.max_distance_rel.max(0.0) * source.diag).max(exact);
    let mp = MatchParams {
        max_d2: d_max * d_max,
        exact,
        cos_max: libm::cosf(opts.max_normal_angle_deg.clamp(0.0, 180.0).to_radians()),
        flipped: opts.allow_flipped_normals,
    };
    let (mut status, mut rows): (Vec<Status>, Vec<Row8>) = if source.bvh.num_triangles() == 0 {
        w.positions
            .iter()
            .map(|&p| {
                let r = source.nearest_vertex_copy(p);
                let st = if r.n > 0 {
                    Status::Matched
                } else {
                    Status::Unmatched
                };
                (st, r)
            })
            .unzip()
    } else {
        run_matches(&source, &w.positions, &normals, &mp)
    };
    drop(normals);
    if opts.loose_blend > 0.0 && source.bvh.num_triangles() > 0 {
        loose_blend(
            &source,
            &w.positions,
            &status,
            &mut rows,
            exact,
            opts.loose_blend,
        );
    }
    clock.lap("match", &mut report.timings_ms);

    // --- Shells with no match: closest point, no thresholds.
    let ns = shells.count();
    let mut shell_matched = vec![0usize; ns];
    let mut shell_exact = vec![0usize; ns];
    for v in 0..n {
        let s = shells.vert_shell[v];
        if s == u32::MAX {
            continue;
        }
        match status[v] {
            Status::Matched => shell_matched[s as usize] += 1,
            Status::Exact => {
                shell_matched[s as usize] += 1;
                shell_exact[s as usize] += 1;
            }
            Status::Unmatched => {}
        }
    }
    let mut fallback_vertex = vec![false; n];
    {
        let mut b = Blend::default();
        for v in 0..n {
            let s = shells.vert_shell[v];
            let no_match = s == u32::MAX || shell_matched[s as usize] == 0;
            if no_match {
                rows[v] = source.closest_copy(w.positions[v], &mut b);
                fallback_vertex[v] = true;
                report.unattached_vertices += 1;
            }
        }
    }
    let fallback_shells = (0..ns).filter(|&s| shell_matched[s] == 0).count();
    if fallback_shells > 0 {
        report.fallback_used = true;
        report.warnings.push(format!(
            "{fallback_shells} shell(s) had no match within {d_max:.4}: closest-point copy"
        ));
    }

    // --- Inpaint the unmatched vertices of matched shells.
    let unknown: Vec<bool> = (0..n)
        .map(|v| status[v] == Status::Unmatched && !fallback_vertex[v])
        .collect();
    let n_unknown = unknown.iter().filter(|&&u| u).count();
    let need_smoothing = opts.boundary_smoothing_iters > 0 && n_unknown > 0
        || opts.fallback_smoothing_iters > 0 && fallback_shells > 0
        || !opts.parts.is_empty()
        || !opts.rigid_shells.is_empty();
    let mut weights = SkinWeights::default();
    for r in &rows {
        weights
            .push(&r.as_influences())
            .map_err(|_| WeightsError::NonFinitePosition(0))?;
    }
    drop(rows);
    if !tr.ids.is_empty() {
        // value: match status (2 exact, 1 matched, 0 unmatched); then the distance to the skin
        tr.rec("match (value: 2 exact, 1 matched, 0 unmatched)", &weights, |v| match status[v] { Status::Exact => 2.0, Status::Matched => 1.0, Status::Unmatched => 0.0 });
        let d: Vec<f32> = tr.ids.iter().map(|&(_, m)| source.bvh.closest_point(w.positions[m as usize], f32::MAX).map_or(f32::MAX, |h| h.dist2.sqrt())).collect();
        let ids = tr.ids.clone();
        tr.rec("distance to the skin (value, model units)", &weights, |v| ids.iter().position(|x| x.1 as usize == v).map_or(0.0, |k| d[k]));
    }
    let lap: Option<Laplacian> = (n_unknown > 0 || need_smoothing)
        .then(|| robust_laplacian(&w.positions, &w.tris, &LaplacianOptions::default()));
    clock.lap("laplacian", &mut report.timings_ms);
    if n_unknown > 0 {
        let lap = lap.as_ref().expect("built when there are unknowns");
        let st = inpaint::inpaint(lap, &unknown, opts.energy, &mut weights)?;
        report.negative_clamped += st.negative_clamped;
        if st.pcg {
            report
                .warnings
                .push("inpainting used PCG (factor too large)".into());
        }
        for v in 0..n {
            if unknown[v] {
                status[v] = Status::Unmatched;
            }
        }
    }
    clock.lap("inpaint", &mut report.timings_ms);

    // --- Smoothing: boundary band of matched shells, whole fallback shells.
    if let Some(lap) = lap.as_ref() {
        let (off, nb) = adjacency(n, &w.tris);
        if opts.boundary_smoothing_iters > 0 && n_unknown > 0 {
            // Ring 0: vertices on an edge between known and unknown.
            let mut ring = vec![u8::MAX; n];
            let mut front = Vec::new();
            for v in 0..n {
                if fallback_vertex[v] {
                    continue;
                }
                let nbrs = &nb[off[v] as usize..off[v + 1] as usize];
                if nbrs.iter().any(|&o| unknown[o as usize] != unknown[v]) {
                    ring[v] = 0;
                    front.push(v as u32);
                }
            }
            for r in 1..=2u8 {
                let mut next = Vec::new();
                for &v in &front {
                    for &o in &nb[off[v as usize] as usize..off[v as usize + 1] as usize] {
                        if ring[o as usize] == u8::MAX && !fallback_vertex[o as usize] {
                            ring[o as usize] = r;
                            next.push(o);
                        }
                    }
                }
                front = next;
            }
            // Only the inpainted side of the band moves: a matched vertex
            // already carries the weights of the body under it, and
            // smoothing it towards an inpainted neighbour makes it follow
            // other joints than that body (W5: sleeves poking 17–23 mm into
            // the shoulder with arms overhead). Matched vertices act as the
            // fixed boundary of the smoothing.
            let mask: Vec<bool> = (0..n).map(|v| ring[v] != u8::MAX && unknown[v]).collect();
            if mask.iter().any(|&m| m) {
                smooth(
                    &mut weights,
                    &lap.stiffness,
                    opts.boundary_smoothing_iters as usize,
                    0.5,
                    Some(&mask),
                );
            }
        }
        if opts.fallback_smoothing_iters > 0 && fallback_shells > 0 {
            smooth(
                &mut weights,
                &lap.stiffness,
                opts.fallback_smoothing_iters as usize,
                0.5,
                Some(&fallback_vertex),
            );
        }
    }
    clock.lap("smooth", &mut report.timings_ms);
    tr.rec("inpaint + boundary smoothing", &weights, |_| 0.0);

    // --- Part rules.
    let mut rigid_vertex = vec![false; n];
    let mut rules: Vec<PartRule> = opts
        .rigid_shells
        .iter()
        .map(|s| PartRule {
            select: PartSelector::Shell(s.clone()),
            mode: PartMode::Rigid,
        })
        .collect();
    rules.extend(opts.parts.iter().cloned());
    for rule in &rules {
        let sel = select(&rule.select, &w, &shells);
        if !sel.iter().any(|&s| s) {
            report
                .warnings
                .push(format!("part rule {:?} selects no vertex", rule.select));
            continue;
        }
        let rigid = parts::apply(&rule.mode, &sel, &shells, lap.as_ref(), &mut weights);
        if rigid {
            for v in 0..n {
                rigid_vertex[v] |= sel[v];
            }
        }
    }
    clock.lap("parts", &mut report.timings_ms);

    // --- Sleeve cuffs (design §15): the combined call's cap, opt-in here.
    if let (Some(cc), Some(rig)) = (opts.cuff_cap.as_ref(), cuff_rig.as_ref()) {
        cap_cuffs(cc, rig, &w.positions, &rigid_vertex, &mut weights);
        clock.lap("cuff cap", &mut report.timings_ms);
        tr.rec("part rules + cuff cap (value: part-rigid)", &weights, |v| rigid_vertex[v] as u8 as f32);
    }

    // --- Garment rules (design §21.3, §21.4), opt-in: the sleeves, the
    // smoothing over the garment (exact band, sleeves and held arm rows
    // fixed), the armpits, then the collar.
    if opts.garment_smoothing > 0 || opts.neck_collar || opts.sleeve_rule {
        let lap_owned;
        let lap_ref = match lap.as_ref() {
            Some(l) => l,
            None => {
                lap_owned = robust_laplacian(&w.positions, &w.tris, &LaplacianOptions::default());
                &lap_owned
            }
        };
        let g = GarmentCtx::new(&source, opts, cuff_rig.as_ref(), &w.positions, &w.tris);
        let mut held: Vec<bool> = (0..n).map(|v| status[v] == Status::Exact || rigid_vertex[v]).collect();
        if let (true, Some(gc)) = (opts.sleeve_rule, g.as_ref()) {
            gc.sleeves(&source, &w.positions, &rigid_vertex, &mut weights, &mut held);
        }
        if opts.hold_arm_rows {
            if let Some(gc) = g.as_ref() {
                gc.hold_arm(&source, &w.positions, &weights, &mut held);
            }
        }
        if opts.garment_smoothing > 0 {
            let rounds = g.as_ref().map_or(opts.garment_smoothing as usize, |gc| gc.rounds(opts.garment_smoothing, opts.garment_band));
            let mask: Vec<bool> = held.iter().map(|&h| !h).collect();
            smooth(&mut weights, &lap_ref.stiffness, rounds, 0.5, Some(&mask));
        }
        tr.rec("garment smoothing (value: held)", &weights, |v| held[v] as u8 as f32);
        if let (true, Some(gc)) = (opts.sleeve_rule, g.as_ref()) {
            let zone = gc.armpits(&w.positions);
            let mask: Vec<bool> = (0..n).map(|v| zone[v] && !held[v]).collect();
            if mask.iter().any(|&m| m) {
                smooth(&mut weights, &lap_ref.stiffness, gc.rounds(80, true), 0.5, Some(&mask));
            }
        }
        if opts.neck_collar {
            if let (Some(cc), Some(rig)) = (opts.cuff_cap.as_ref(), cuff_rig.as_ref()) {
                let band = if opts.garment_band { g.as_ref().map(|gc| gc.collar_band(&source, &w.positions, &w.tris, opts.collar_v5 || opts.collar_sphere, opts.collar_standoff)) } else { None };
                if let Some(Some(b)) = &band {
                    stats.collar_vertices = b.iter().filter(|&&x| x > 0.0).count();
                }
                let rounds = g.as_ref().map_or(40, |gc| gc.rounds(40, opts.garment_band));
                neck_collar(&source, cc, rig, &w.positions, &w.tris, &rigid_vertex, &lap_ref.stiffness, &mut weights, band.as_ref(), rounds, opts.collar_v5, opts.collar_v5 || opts.glue_trunk, opts.neck_drop, opts.collar_skin_cap, opts.neck_fold_parent, &mut tr);
            }
        }
        clock.lap("garment rules", &mut report.timings_ms);
    }

    // --- Report per shell.
    let mut inpainted = vec![0usize; ns];
    let mut shell_rigid = vec![false; ns];
    for v in 0..n {
        let s = shells.vert_shell[v];
        if s != u32::MAX {
            inpainted[s as usize] += unknown[v] as usize;
            shell_rigid[s as usize] |= rigid_vertex[v];
        }
    }
    for s in 0..ns {
        let rigid = shell_rigid[s];
        report.shells.push(ShellReport {
            role: ShellRole::Other,
            vertices: shells.vertex_count[s] as usize,
            triangles: shells.shell_tris(s).len(),
            method: if rigid {
                ShellMethod::Rigid
            } else if shell_matched[s] == 0 {
                ShellMethod::ClosestPoint
            } else {
                ShellMethod::Transfer
            },
        });
        stats.shells.push(ShellTransferStats {
            matched: shell_matched[s],
            exact: shell_exact[s],
            inpainted: inpainted[s],
        });
    }
    stats.trace = std::mem::take(&mut tr.rows);
    stats.exact_distance = exact;
    stats.max_distance = d_max;

    // --- Finalise and scatter back to the input vertices.
    let fo = FinalizeOptions {
        max_influences: k_out,
        min_weight: opts.min_weight,
    };
    let (w4, _) = finalize4(
        &weights,
        &FinalizeOptions {
            max_influences: 4,
            ..fo
        },
    );
    let empty4: Influences4 = ([0; 4], [0.0; 4]);
    let mut out4 = w.scatter(&w4, empty4);
    let mut out8 = (k_out == 8).then(|| {
        let (w8, _) = finalize8(&weights, &fo);
        w.scatter(&w8, ([0; 8], [0.0; 8]))
    });
    // Input vertices no triangle uses: closest-point copy.
    let mut b = Blend::default();
    for (i, &m) in w.vert_map.iter().enumerate() {
        if m != UNMAPPED {
            continue;
        }
        let r = source.closest_copy(dst.positions[i], &mut b);
        let mut sw = SkinWeights::default();
        sw.push(&r.as_influences()).ok();
        out4[i] = finalize4(
            &sw,
            &FinalizeOptions {
                max_influences: 4,
                ..fo
            },
        )
        .0[0];
        if let Some(o8) = out8.as_mut() {
            o8[i] = finalize8(&sw, &fo).0[0];
        }
    }
    // Rows that are still empty (all source weight excluded, empty source rows).
    let empty = out4.iter().filter(|r| r.1[0] <= 0.0).count();
    if empty > 0 {
        report.warnings.push(format!(
            "{empty} vertices got no weight (source rows empty or all joints excluded): bound to joint 0"
        ));
        for r in &mut out4 {
            if r.1[0] <= 0.0 {
                *r = ([0; 4], [1.0, 0.0, 0.0, 0.0]);
            }
        }
        if let Some(o8) = out8.as_mut() {
            for r in o8 {
                if r.1[0] <= 0.0 {
                    *r = ([0; 8], [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
                }
            }
        }
    }
    clock.lap("finalize", &mut report.timings_ms);

    Ok((
        WeightsOutput {
            weights: out4,
            weights8: out8,
            report,
        },
        stats,
    ))
}

#[cfg(test)]
mod tests;
