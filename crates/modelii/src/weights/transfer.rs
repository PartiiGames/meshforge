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
//! 6. **Boundary smoothing** of the non-exact vertices within two rings of
//!    the matched/inpainted boundary, as [ARMH23] recommends.
//! 7. **Part rules** ([`PartRule`]): rigid shells, rigid to a joint, capped
//!    joint shares (mantles), blending into a joint (helmets).
//! 8. Top-4 (or 8), min-weight cut, normalise ([`super::post`]), scatter back
//!    to the input vertices.

mod inpaint;
mod parts;

use super::bvh::Bvh;
use super::laplacian::{robust_laplacian, Laplacian, LaplacianOptions};
use super::post::{finalize4, finalize8, smooth, FinalizeOptions, Influences4, Influences8};
use super::weld::{weld, Shells, Weld, UNMAPPED};
use super::{TriMeshRef, WeightsError};
use crate::math::{add, cross, dot, length, scale, sub, Aabb, Point3, Vec3};
use crate::skin::{Influence, SkinWeights, MAX_INFLUENCES};

pub use parts::{PartMode, PartRule};

/// A mesh with skin weights: the source of a transfer.
#[derive(Clone, Copy, Debug)]
pub struct SkinnedMeshRef<'a> {
    /// Geometry.
    pub mesh: TriMeshRef<'a>,
    /// One row per vertex of `mesh` (need not be normalised).
    pub weights: &'a [Influences4],
}

/// Smoothness energy used to inpaint unmatched vertices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InpaintEnergy {
    /// `K M⁻¹ K`: smooth (C¹-like) fill, the [ARMH23] default.
    #[default]
    Biharmonic,
    /// `K`: cheaper and sparser, a more diffuse (harmonic) fill.
    Laplacian,
}

/// Selects vertices of the destination mesh.
///
/// Shells are the connected components of the **welded** mesh, numbered in
/// the order of their first input triangle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellSelector {
    /// Shell number `i`.
    Index(u32),
    /// The vertices of input triangles in this range (a part of a merged mesh).
    TriangleRange(std::ops::Range<u32>),
    /// The shell that contains input vertex `v`.
    ContainsVertex(u32),
    /// The input vertices in this range (hlab's `extras.hlab_parts`
    /// `[first_vertex, count]` ranges).
    VertexRange(std::ops::Range<u32>),
    /// Every vertex (a part passed on its own).
    All,
}

/// Options for [`transfer_weights`] (design §7).
#[derive(Clone, Debug, PartialEq)]
pub struct TransferOptions {
    /// Matches farther than this fraction of the source bounding-box
    /// diagonal are rejected. Default 0.05.
    pub max_distance_rel: f32,
    /// Matches whose normals differ by more than this are rejected. Default 35.
    pub max_normal_angle_deg: f32,
    /// Also accept normals that are flipped (within the angle of the
    /// opposite direction): linings, back faces, inverted shells. Default true.
    pub allow_flipped_normals: bool,
    /// Destination vertices closer than this to the source copy its weights
    /// exactly (no normal test, never smoothed). `None` = auto:
    /// `min(5 mm, 1% of the source diagonal)`, in mesh units (glTF: metres).
    pub exact_distance: Option<f32>,
    /// Inpainting energy. Default biharmonic.
    pub energy: InpaintEnergy,
    /// Explicit smoothing iterations near the matched/inpainted boundary. Default 10.
    pub boundary_smoothing_iters: u32,
    /// Shells made rigid: every vertex gets the area-weighted mean of the
    /// shell's transferred weights. Same as [`PartMode::Rigid`] rules.
    pub rigid_shells: Vec<ShellSelector>,
    /// Joints that must not receive weight (e.g. hair joints for a shirt).
    /// Their source weight is dropped and the rest renormalised.
    pub exclude_joints: Vec<u16>,
    /// 4, or 8 to also fill [`WeightsOutput::weights8`].
    pub max_influences: u8,
    /// Influences below this are dropped. Default 0.01.
    pub min_weight: f32,
    /// Per-part handling (hlab picks per part): rigid, rigid to a joint,
    /// capped share, blend into a joint. Applied in order after the transfer.
    pub parts: Vec<PartRule>,
    /// Weld tolerance relative to the destination bbox diagonal. Default 1e-5.
    pub weld_epsilon_rel: f32,
    /// Smoothing iterations for shells that had no match. Default 10.
    pub fallback_smoothing_iters: u32,
}

impl Default for TransferOptions {
    fn default() -> Self {
        TransferOptions {
            max_distance_rel: 0.05,
            max_normal_angle_deg: 35.0,
            allow_flipped_normals: true,
            exact_distance: None,
            energy: InpaintEnergy::Biharmonic,
            boundary_smoothing_iters: 10,
            rigid_shells: Vec::new(),
            exclude_joints: Vec::new(),
            max_influences: 4,
            min_weight: 0.01,
            parts: Vec::new(),
            weld_epsilon_rel: 1e-5,
            fallback_smoothing_iters: 10,
        }
    }
}

/// Upper bound of the automatic exact distance (5 mm in glTF metres).
pub const AUTO_EXACT_MAX: f32 = 0.005;

/// What a shell is (design §3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellRole {
    /// The body (auto_weights).
    Body,
    /// Eyes, teeth, lashes and other small attached shells.
    Attached,
    /// Garments, hair, accessories: every transfer destination.
    Garment,
}

/// How a shell's weights were made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellMethod {
    /// Heat diffusion (auto_weights).
    Heat,
    /// Inpainting (unattached vertices of a heat solve).
    Inpaint,
    /// Matched and inpainted transfer.
    Transfer,
    /// Made rigid by a part rule.
    Rigid,
    /// No vertex matched: closest point without thresholds, smoothed.
    ClosestPoint,
}

/// One shell of the output.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellReport {
    /// Role.
    pub role: ShellRole,
    /// Welded vertex count.
    pub vertices: usize,
    /// Method used.
    pub method: ShellMethod,
    /// Vertices matched to the source (exact ones included).
    pub matched: usize,
    /// Vertices in the exact band.
    pub exact: usize,
    /// Vertices filled by inpainting.
    pub inpainted: usize,
}

/// Diagnostics of a weights call (design §7).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeightsReport {
    /// One entry per welded shell.
    pub shells: Vec<ShellReport>,
    /// Vertices that got no weight from the main method (transfer: vertices
    /// of shells with no match, filled by the closest-point fallback).
    pub unattached_vertices: usize,
    /// True if any shell used the closest-point fallback.
    pub fallback_used: bool,
    /// Negative solver values clamped to zero.
    pub negative_clamped: usize,
    /// Wall time per step (empty on `wasm32-unknown-unknown`, which has no clock).
    pub timings_ms: Vec<(&'static str, f32)>,
    /// Human-readable notes.
    pub warnings: Vec<String>,
}

/// Weights plus diagnostics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeightsOutput {
    /// Four influences per input vertex.
    pub weights: Vec<Influences4>,
    /// Eight influences per input vertex, when `max_influences == 8`.
    pub weights8: Option<Vec<Influences8>>,
    /// Diagnostics.
    pub report: WeightsReport,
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

/// The source prepared for queries.
struct Source<'a> {
    positions: &'a [Point3],
    indices: &'a [u32],
    bvh: Bvh,
    /// Unit normal per source vertex (zero where unknown).
    normals: Vec<Vec3>,
    /// Source weights with excluded joints removed; `(joint, weight)` up to 4.
    weights: &'a [Influences4],
    excluded: &'a [u16],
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
) -> Vec<(Status, f32, Row8)> {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        positions
            .par_iter()
            .zip(normals.par_iter())
            .map_init(Blend::default, |b, (&p, &n)| match_vertex(src, p, n, mp, b))
            .collect()
    }
    #[cfg(not(feature = "rayon"))]
    {
        let mut b = Blend::default();
        positions
            .iter()
            .zip(normals)
            .map(|(&p, &n)| match_vertex(src, p, n, mp, &mut b))
            .collect()
    }
}

/// Welded vertices selected by `sel`.
pub(crate) fn select(
    sel: &ShellSelector,
    w: &Weld,
    shells: &Shells,
    n_tris_in: usize,
) -> Vec<bool> {
    let n = w.num_vertices();
    let mut keep = vec![false; n];
    let mark_shell = |s: u32, keep: &mut Vec<bool>| {
        for (v, &vs) in shells.vert_shell.iter().enumerate() {
            if vs == s {
                keep[v] = true;
            }
        }
    };
    match sel {
        ShellSelector::All => keep.iter_mut().for_each(|k| *k = true),
        ShellSelector::Index(i) => {
            if (*i as usize) < shells.count() {
                mark_shell(*i, &mut keep);
            }
        }
        ShellSelector::ContainsVertex(v) => {
            if let Some(&m) = w.vert_map.get(*v as usize) {
                if m != UNMAPPED {
                    let s = shells.vert_shell[m as usize];
                    if s != u32::MAX {
                        mark_shell(s, &mut keep);
                    }
                }
            }
        }
        ShellSelector::TriangleRange(r) => {
            let r = r.start.min(n_tris_in as u32)..r.end.min(n_tris_in as u32);
            for (t, &src) in w.tri_src.iter().enumerate() {
                if r.contains(&src) {
                    for &v in &w.tris[t] {
                        keep[v as usize] = true;
                    }
                }
            }
        }
        ShellSelector::VertexRange(r) => {
            for v in r.clone() {
                if let Some(&m) = w.vert_map.get(v as usize) {
                    if m != UNMAPPED {
                        keep[m as usize] = true;
                    }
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
/// counts, an empty source, or a solver failure.
pub fn transfer_weights_with(
    src: &SkinnedMeshRef,
    dst: &TriMeshRef,
    opts: &TransferOptions,
) -> Result<WeightsOutput, WeightsError> {
    src.mesh.validate()?;
    dst.validate()?;
    if src.weights.len() != src.mesh.positions.len() {
        return Err(WeightsError::WeightCount {
            weights: src.weights.len(),
            positions: src.mesh.positions.len(),
        });
    }
    if src.mesh.positions.is_empty() {
        return Err(WeightsError::EmptySource);
    }
    let mut report = WeightsReport::default();
    let mut clock = Clock::start();
    let k_out = if opts.max_influences >= 8 { 8 } else { 4 };

    // --- Source: BVH and normals.
    let src_bb = Aabb::from_points(src.mesh.positions.iter().copied()).expect("non-empty");
    let diag = length(src_bb.size());
    let bvh = Bvh::from_indices(src.mesh.positions, src.mesh.indices);
    let src_normals = match src.mesh.normals {
        Some(nr) => nr.iter().map(|&n| unit_or_zero(n)).collect(),
        None => {
            // Smooth normals across seams: weld, compute, scatter.
            let sw = weld(&src.mesh, 1e-5);
            let wn = vertex_normals(&sw.positions, &sw.tris);
            sw.scatter(&wn, [0.0; 3])
        }
    };
    let source = Source {
        positions: src.mesh.positions,
        indices: src.mesh.indices,
        bvh,
        normals: src_normals,
        weights: src.weights,
        excluded: &opts.exclude_joints,
        diag,
    };
    if source.bvh.num_triangles() == 0 {
        report
            .warnings
            .push("source has no triangles: nearest source vertex copy".into());
    }
    clock.lap("source_bvh", &mut report.timings_ms);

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

    // --- Match.
    let exact = opts
        .exact_distance
        .unwrap_or_else(|| AUTO_EXACT_MAX.min(0.01 * source.diag))
        .max(0.0);
    let d_max = (opts.max_distance_rel.max(0.0) * source.diag).max(exact);
    let mp = MatchParams {
        max_d2: d_max * d_max,
        exact,
        cos_max: opts
            .max_normal_angle_deg
            .clamp(0.0, 180.0)
            .to_radians()
            .cos(),
        flipped: opts.allow_flipped_normals,
    };
    let matches = if source.bvh.num_triangles() == 0 {
        w.positions
            .iter()
            .map(|&p| {
                let r = source.nearest_vertex_copy(p);
                let st = if r.n > 0 {
                    Status::Matched
                } else {
                    Status::Unmatched
                };
                (st, 0.0, r)
            })
            .collect()
    } else {
        run_matches(&source, &w.positions, &normals, &mp)
    };
    let mut status: Vec<Status> = matches.iter().map(|m| m.0).collect();
    let mut rows: Vec<Row8> = matches.iter().map(|m| m.2).collect();
    drop(matches);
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
    let lap: Option<Laplacian> = (n_unknown > 0 || need_smoothing)
        .then(|| robust_laplacian(&w.positions, &w.tris, &LaplacianOptions::default()));
    clock.lap("laplacian", &mut report.timings_ms);

    let mut weights = SkinWeights::default();
    for r in &rows {
        weights
            .push(&r.as_influences())
            .map_err(|_| WeightsError::NonFinitePosition(0))?;
    }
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
            let mask: Vec<bool> = (0..n)
                .map(|v| ring[v] != u8::MAX && status[v] != Status::Exact)
                .collect();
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

    // --- Part rules.
    let mut rigid_vertex = vec![false; n];
    let mut rules: Vec<PartRule> = opts
        .rigid_shells
        .iter()
        .map(|s| PartRule {
            select: s.clone(),
            mode: PartMode::Rigid,
        })
        .collect();
    rules.extend(opts.parts.iter().cloned());
    for rule in &rules {
        let sel = select(&rule.select, &w, &shells, dst.num_triangles());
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

    // --- Report per shell.
    let mut inpainted = vec![0usize; ns];
    for v in 0..n {
        let s = shells.vert_shell[v];
        if s != u32::MAX && unknown[v] {
            inpainted[s as usize] += 1;
        }
    }
    for s in 0..ns {
        let rigid = (0..n).any(|v| shells.vert_shell[v] == s as u32 && rigid_vertex[v]);
        report.shells.push(ShellReport {
            role: ShellRole::Garment,
            vertices: shells.vertex_count[s] as usize,
            method: if rigid {
                ShellMethod::Rigid
            } else if shell_matched[s] == 0 {
                ShellMethod::ClosestPoint
            } else {
                ShellMethod::Transfer
            },
            matched: shell_matched[s],
            exact: shell_exact[s],
            inpainted: inpainted[s],
        });
    }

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

    Ok(WeightsOutput {
        weights: out4,
        weights8: out8,
        report,
    })
}

#[cfg(test)]
mod tests;
