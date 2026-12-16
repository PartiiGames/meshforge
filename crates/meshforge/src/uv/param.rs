//! Flattening one disk-shaped chart.
//!
//! 1. **LSCM**: least squares conformal maps, B. Lévy, S. Petitjean, N. Ray,
//!    J. Maillot, "Least Squares Conformal Maps for Automatic Texture Atlas
//!    Generation", SIGGRAPH 2002. Per triangle with local coordinates and
//!    complex edge vectors `ε_k` (the edge opposite corner `k`), the conformal
//!    energy is `|Σ ε_k U_k|² / (4A)` with `U = u + i v`. The energy is a
//!    complex Hermitian form in one unknown per wedge, so it is solved as an
//!    `n × n` complex system (rather than the equivalent real `2n × 2n` one)
//!    with two boundary wedges pinned.
//! 2. **ARAP** (optional, default): the local/global as-rigid-as-possible
//!    parameterisation of L. Liu, L. Zhang, Y. Xu, C. Gotsman, S. Gortler,
//!    "A Local/Global Approach to Mesh Parameterization", SGP 2008, started
//!    from the LSCM result. The global matrix is the cotangent Laplacian,
//!    factored once. It has the LSCM system's sparsity pattern, so the
//!    fill-reducing ordering and symbolic factor are computed once per chart
//!    and shared by both factorizations (`solve.rs`). Every global step is followed by a line search that
//!    stops short of the first triangle inversion (the maximal step from
//!    J. Smith, S. Schaefer, "Bijective Parameterization with Free
//!    Boundaries", SIGGRAPH 2015), so a flip-free start stays flip-free.
//!
//! The result is rejected (and the caller splits the chart) if any
//! non-degenerate triangle is flipped or the boundary crosses itself. A
//! flip-free map with a simple boundary is injective.

use super::chart::ChartMesh;
use super::geom::*;
use super::solve::{Chol, Factor};
use faer::c64;

/// Why a chart could not be flattened as is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParamFail {
    /// Some triangles have reversed orientation.
    Flipped,
    /// The chart's boundary crosses itself in UV.
    Overlap,
    /// The linear solve failed.
    Solver,
}

/// Parameterisation settings.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ParamOpts {
    pub arap_iterations: u32,
    /// Run ARAP only on charts whose LSCM result has a normalised `L∞`
    /// stretch above this; `None`: always (when `arap_iterations > 0`).
    pub arap_above: Option<f64>,
    /// Refine with SLIM (`slim.rs`) after ARAP when the chart's normalised
    /// `L∞` stretch is still above this; `None`: never.
    pub slim_above: Option<f64>,
}

/// The LSCM solve and what the refinements reuse.
struct Lscm {
    frames: Vec<Option<[V2; 3]>>,
    chol: Chol,
    slots: Vec<[u32; 6]>,
    vars: Vars,
    uv: Vec<V2>,
}

enum Stage {
    /// No solve needed (no triangle with area, or one triangle).
    Done(Vec<V2>),
    Lscm(Box<Lscm>),
}

/// LSCM of a disk chart, before any check.
fn lscm_stage(cm: &ChartMesh) -> Result<Stage, ParamFail> {
    let frames: Vec<Option<[V2; 3]>> = cm
        .tris
        .iter()
        .map(|t| local_frame(t.map(|i| cm.pos[i as usize])))
        .collect();
    let n = cm.pos.len();
    let good = frames.iter().filter(|f| f.is_some()).count();
    if good == 0 {
        return Ok(Stage::Done(project_flat(&cm.pos)));
    }
    if cm.tris.len() == 1 {
        let f = frames[0].expect("good == 1");
        let mut uv = vec![[0.0; 2]; n];
        for k in 0..3 {
            uv[cm.tris[0][k] as usize] = f[k];
        }
        return Ok(Stage::Done(uv));
    }
    // One pattern for both solves: the wedge adjacency, wedge `pa` removed
    // (it is pinned at the origin in both), analysed once.
    let (pa, pb) = pick_pins(cm);
    let vars = Vars { pin: pa as usize };
    let mut pairs: Vec<(u32, u32)> = Vec::with_capacity(3 * cm.tris.len());
    for t in &cm.tris {
        for k in 0..3 {
            if let (Some(a), Some(b)) = (vars.of(t[k] as usize), vars.of(t[(k + 1) % 3] as usize)) {
                pairs.push((a as u32, b as u32));
            }
        }
    }
    let chol = Chol::analyse(n - 1, &pairs).ok_or(ParamFail::Solver)?;
    drop(pairs);
    let slots = tri_slots(cm, &chol, vars);
    // LSCM first; its factor is freed before the ARAP system is factored
    // (one factor resident per chart), and a chart LSCM rejects never
    // builds the ARAP system.
    let uv = lscm(cm, &frames, &chol, &slots, vars, pb)?;
    Ok(Stage::Lscm(Box::new(Lscm {
        frames,
        chol,
        slots,
        vars,
        uv,
    })))
}

/// The chart's LSCM layout even when it folds (no flip or overlap check);
/// a planar projection if the solve itself fails. For fallbacks that fit
/// it to pins.
pub(crate) fn lscm_unchecked(cm: &ChartMesh) -> Vec<V2> {
    match lscm_stage(cm) {
        Ok(Stage::Done(uv)) => uv,
        Ok(Stage::Lscm(l)) => l.uv,
        Err(_) => project_flat(&cm.pos),
    }
}

/// On a spherical patch stereographic projection gives a conformal map
/// directly. Limit the angular radius to keep the scale 2/(1+cos θ)
/// nearly uniform. Fall back to LSCM for other profiles or folded UVs.
pub(super) fn stereographic(cm: &ChartMesh, center: V3) -> Option<Vec<V2>> {
    let radius = len3(sub3(cm.pos[0], center));
    if !radius.is_finite() || radius <= 0.0 {
        return None;
    }
    let axis = norm3(
        cm.pos
            .iter()
            .fold([0.0; 3], |s, &p| add3(s, sub3(p, center))),
    );
    let reference = if axis[0].abs() < 0.8 {
        [1., 0., 0.]
    } else {
        [0., 1., 0.]
    };
    let x = norm3(cross3(reference, axis));
    let y = cross3(axis, x);
    let mut uv = Vec::with_capacity(cm.pos.len());
    for &p in &cm.pos {
        let d = sub3(p, center);
        let z = dot3(d, axis) / radius;
        if z < 0.8 || (len3(d) - radius).abs() > 1e-6 * radius {
            return None;
        }
        let k = 2.0 / (1.0 + z);
        uv.push([k * dot3(d, x), k * dot3(d, y)]);
    }
    if cm.tris.iter().any(|t| {
        let [a, b, c] = t.map(|i| uv[i as usize]);
        not_gt(orient2(a, b, c), 0.0)
    }) || boundary_self_intersects(cm, &uv)
    {
        return None;
    }
    Some(uv)
}

/// Flattens a disk chart. UVs per wedge, counter-clockwise = front.
pub(crate) fn parameterize(cm: &ChartMesh, o: &ParamOpts) -> Result<Vec<V2>, ParamFail> {
    let Lscm {
        frames,
        chol,
        slots,
        vars,
        mut uv,
    } = match lscm_stage(cm)? {
        Stage::Done(uv) => return Ok(uv),
        Stage::Lscm(l) => *l,
    };
    if count_flips(cm, &frames, &uv) > 0 {
        return Err(ParamFail::Flipped);
    }
    if o.arap_iterations > 0
        && o.arap_above
            .is_none_or(|b| chart_linf(cm, &frames, &uv) > b)
    {
        let sys = arap_system(cm, &frames, &chol, &slots, vars)?;
        arap(cm, &frames, &sys, vars, &mut uv, o.arap_iterations)?;
        // (Without ARAP the LSCM result was checked above.)
        if count_flips(cm, &frames, &uv) > 0 {
            return Err(ParamFail::Flipped);
        }
        if o.slim_above
            .is_some_and(|b| chart_linf(cm, &frames, &uv) > b)
        {
            let mut refined = uv.clone();
            super::slim::refine(cm, &frames, vars.pin, &mut refined, super::slim::ITERATIONS);
            if count_flips(cm, &frames, &refined) == 0 {
                uv = refined;
            }
        }
    }
    if boundary_self_intersects(cm, &uv) {
        return Err(ParamFail::Overlap);
    }
    Ok(uv)
}

/// No slot: the wedge is pinned.
const NO_SLOT: u32 = u32::MAX;

/// Per triangle, the value-array positions its entries add into: the
/// diagonal of corners 0, 1, 2, then the lower-triangle entry of the corner
/// pairs (0, 1), (1, 2), (0, 2); [`NO_SLOT`] where a corner is pinned.
fn tri_slots(cm: &ChartMesh, chol: &Chol, vars: Vars) -> Vec<[u32; 6]> {
    cm.tris
        .iter()
        .map(|t| {
            let v = t.map(|w| vars.of(w as usize));
            let mut s = [NO_SLOT; 6];
            for k in 0..3 {
                if let Some(a) = v[k] {
                    s[k] = chol.at(a as u32, a as u32) as u32;
                }
            }
            for (x, y) in [(0, 1), (1, 2), (0, 2)] {
                if let (Some(a), Some(b)) = (v[x], v[y]) {
                    s[pair_slot(x, y)] = chol.at(a.max(b) as u32, a.min(b) as u32) as u32;
                }
            }
            s
        })
        .collect()
}

/// Index into a [`tri_slots`] entry of the entry between corners `p` and `q`
/// (`p == q`: the diagonal).
#[inline]
fn pair_slot(p: usize, q: usize) -> usize {
    if p == q {
        p
    } else {
        // {0,1} -> 3, {1,2} -> 4, {0,2} -> 5.
        match p + q {
            1 => 3,
            3 => 4,
            _ => 5,
        }
    }
}

/// Largest normalised `L∞` stretch of the chart's triangles (as
/// `metrics::measure`, normalised by the chart's own UV/3D area ratio).
fn chart_linf(cm: &ChartMesh, frames: &[Option<[V2; 3]>], uv: &[V2]) -> f64 {
    let (mut a3, mut auv) = (0.0, 0.0);
    let mut worst: f64 = 0.0;
    for (t, f) in cm.tris.iter().zip(frames) {
        let Some(x) = f else { continue };
        let u = t.map(|i| uv[i as usize]);
        let (ua, ub) = (sub2(u[1], u[0]), sub2(u[2], u[0]));
        let (xa, xb) = (sub2(x[1], x[0]), sub2(x[2], x[0]));
        let du = cross2(ua, ub);
        let dx = cross2(xa, xb);
        if du.abs() <= 0.0 || dx.abs() <= 0.0 {
            continue;
        }
        a3 += 0.5 * dx.abs();
        auv += 0.5 * du.abs();
        // N = X U^-1 (UV -> 3D-local); its largest singular value.
        let inv = 1.0 / du;
        let n00 = (xa[0] * ub[1] - xb[0] * ua[1]) * inv;
        let n01 = (xb[0] * ua[0] - xa[0] * ub[0]) * inv;
        let n10 = (xa[1] * ub[1] - xb[1] * ua[1]) * inv;
        let n11 = (xb[1] * ua[0] - xa[1] * ub[0]) * inv;
        let fro = n00 * n00 + n01 * n01 + n10 * n10 + n11 * n11;
        let det = n00 * n11 - n01 * n10;
        let g = (0.5 * (fro + (fro * fro - 4.0 * det * det).max(0.0).sqrt())).sqrt();
        worst = worst.max(g);
    }
    if a3 <= 0.0 {
        return 0.0;
    }
    worst * (auv / a3).sqrt()
}

/// Fallback for charts with no area: project onto the two widest axes.
fn project_flat(pos: &[V3]) -> Vec<V2> {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in pos {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let mut ax = [0usize, 1, 2];
    ax.sort_by(|&a, &b| (hi[b] - lo[b]).total_cmp(&(hi[a] - lo[a])));
    pos.iter()
        .map(|p| [p[ax[0]] - lo[ax[0]], p[ax[1]] - lo[ax[1]]])
        .collect()
}

/// Triangles that are flipped or nearly collapsed: UV area below
/// [`COLLAPSE`] times the chart's mean UV/3D area ratio (such slivers can
/// flip once UVs are rounded to f32, and stretch enormously anyway).
pub(crate) fn count_flips(cm: &ChartMesh, frames: &[Option<[V2; 3]>], uv: &[V2]) -> usize {
    let area =
        |t: &[u32; 3]| 0.5 * orient2(uv[t[0] as usize], uv[t[1] as usize], uv[t[2] as usize]);
    let (mut a_uv, mut a_3d) = (0.0, 0.0);
    for (t, f) in cm.tris.iter().zip(frames) {
        if let Some(f) = f {
            a_uv += area(t).abs();
            a_3d += 0.5 * orient2(f[0], f[1], f[2]);
        }
    }
    let ratio = if a_3d > 0.0 {
        COLLAPSE * a_uv / a_3d
    } else {
        0.0
    };
    cm.tris
        .iter()
        .zip(frames)
        .filter(|(t, f)| match f {
            Some(f) => not_gt(area(t), ratio * 0.5 * orient2(f[0], f[1], f[2])),
            None => false,
        })
        .count()
}

/// See [`count_flips`].
const COLLAPSE: f64 = 1e-3;

/// Two boundary wedges far apart (two farthest-point sweeps over the loop).
fn pick_pins(cm: &ChartMesh) -> (u32, u32) {
    let lp: &[u32] = cm.loops.first().map(|l| l.as_slice()).unwrap_or(&[]);
    let cand: Vec<u32> = if lp.len() >= 2 {
        lp.to_vec()
    } else {
        (0..cm.pos.len() as u32).collect()
    };
    let far = |from: u32| -> u32 {
        let p = cm.pos[from as usize];
        let mut best = (f64::NEG_INFINITY, from);
        for &w in &cand {
            let d = len3(sub3(cm.pos[w as usize], p));
            if d > best.0 {
                best = (d, w);
            }
        }
        best.1
    };
    let a = far(cand[0]);
    let b = far(a);
    if a != b {
        (a, b)
    } else {
        (
            a,
            cand.iter()
                .copied()
                .find(|&w| w != a)
                .unwrap_or((a + 1) % cm.pos.len() as u32),
        )
    }
}

/// Largest `t` in `(0, 1]`-scaled terms before some triangle's area hits zero
/// along `uv + t·d` (Smith & Schaefer 2015). `f64::INFINITY` if none.
fn max_step(cm: &ChartMesh, frames: &[Option<[V2; 3]>], uv: &[V2], d: &[V2]) -> f64 {
    let mut tmax = f64::INFINITY;
    for (t, f) in cm.tris.iter().zip(frames) {
        if f.is_none() {
            continue;
        }
        let [a, b, c] = t.map(|i| i as usize);
        let p = sub2(uv[b], uv[a]);
        let q = sub2(uv[c], uv[a]);
        let dp = sub2(d[b], d[a]);
        let dq = sub2(d[c], d[a]);
        let c0 = cross2(p, q);
        let c1 = cross2(p, dq) + cross2(dp, q);
        let c2 = cross2(dp, dq);
        if let Some(r) = smallest_positive_root(c2, c1, c0) {
            tmax = tmax.min(r);
        }
    }
    tmax
}

pub(super) fn smallest_positive_root(a: f64, b: f64, c: f64) -> Option<f64> {
    let scale = a.abs().max(b.abs()).max(c.abs());
    if scale == 0.0 {
        return None;
    }
    if a.abs() <= 1e-14 * scale {
        if b.abs() <= 1e-300 {
            return None;
        }
        let r = -c / b;
        return (r > 0.0).then_some(r);
    }
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return None;
    }
    let s = disc.sqrt();
    let q = -0.5 * (b + b.signum() * s);
    let r1 = q / a;
    let r2 = if q != 0.0 { c / q } else { r1 };
    let mut best: Option<f64> = None;
    for r in [r1, r2] {
        if r > 0.0 && best.is_none_or(|x| r < x) {
            best = Some(r);
        }
    }
    best
}

/// True if two non-adjacent boundary edges of the chart cross in UV.
pub(crate) fn boundary_self_intersects(cm: &ChartMesh, uv: &[V2]) -> bool {
    let nb = cm.boundary.len();
    if nb < 4 {
        return false;
    }
    let cross = |i: usize, j: usize| -> bool {
        let ei = cm.boundary[i];
        let ej = cm.boundary[j];
        if ei[0] == ej[0] || ei[0] == ej[1] || ei[1] == ej[0] || ei[1] == ej[1] {
            return false;
        }
        let (p1, p2) = (uv[ei[0] as usize], uv[ei[1] as usize]);
        let (p3, p4) = (uv[ej[0] as usize], uv[ej[1] as usize]);
        let d1 = orient2(p3, p4, p1);
        let d2 = orient2(p3, p4, p2);
        let d3 = orient2(p1, p2, p3);
        let d4 = orient2(p1, p2, p4);
        ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
            && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    };
    // Small boundaries: every pair, no buckets to allocate.
    if nb <= 40 {
        return (0..nb).any(|i| (i + 1..nb).any(|j| cross(i, j)));
    }
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for e in &cm.boundary {
        let p = uv[e[0] as usize];
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let g = ((nb as f64).sqrt().ceil() as usize).clamp(1, 1024);
    let sx = (hi[0] - lo[0]).max(1e-300) / g as f64;
    let sy = (hi[1] - lo[1]).max(1e-300) / g as f64;
    let cell = |x: f64, s: f64, l: f64| (((x - l) / s) as isize).clamp(0, g as isize - 1) as usize;
    let mut buckets: Vec<Vec<u32>> = vec![Vec::new(); g * g];
    for (i, e) in cm.boundary.iter().enumerate() {
        let (a, b) = (uv[e[0] as usize], uv[e[1] as usize]);
        let (x0, x1) = (
            cell(a[0].min(b[0]), sx, lo[0]),
            cell(a[0].max(b[0]), sx, lo[0]),
        );
        let (y0, y1) = (
            cell(a[1].min(b[1]), sy, lo[1]),
            cell(a[1].max(b[1]), sy, lo[1]),
        );
        for y in y0..=y1 {
            for x in x0..=x1 {
                buckets[y * g + x].push(i as u32);
            }
        }
    }
    for bk in &buckets {
        for (ii, &i) in bk.iter().enumerate() {
            for &j in &bk[ii + 1..] {
                if cross(i as usize, j as usize) {
                    return true;
                }
            }
        }
    }
    false
}

/// Unknown numbering with one wedge removed (pinned).
#[derive(Clone, Copy)]
struct Vars {
    pin: usize,
}

impl Vars {
    #[inline]
    fn of(self, i: usize) -> Option<usize> {
        use std::cmp::Ordering::*;
        match i.cmp(&self.pin) {
            Less => Some(i),
            Equal => None,
            Greater => Some(i - 1),
        }
    }
}

/// LSCM as a complex Hermitian system: with `U = u + i v` per wedge and the
/// complex edge vectors `ε_k`, a triangle's conformal energy is
/// `|Σ ε_k U_k|² / (4A)`, i.e. `Uᴴ H U` with `H_pq = conj(ε_p) ε_q / (4A)`.
/// Same minimiser as the real `2n` form, on the `n`-unknown pattern of the
/// cotangent Laplacian. Wedge `vars.pin` is pinned at 0; wedge `pb` is held
/// at `(dist, 0)` by a stiff diagonal penalty (which keeps the pattern).
fn lscm(
    cm: &ChartMesh,
    frames: &[Option<[V2; 3]>],
    chol: &Chol,
    slots: &[[u32; 6]],
    vars: Vars,
    pb: u32,
) -> Result<Vec<V2>, ParamFail> {
    let n = cm.pos.len();
    let dist = len3(sub3(cm.pos[vars.pin], cm.pos[pb as usize])).max(1e-12);
    let zero = c64::new(0.0, 0.0);
    let mut vals = vec![zero; chol.nnz()];
    let mut dsum = 0.0;
    for ((t, fr), sl) in cm.tris.iter().zip(frames).zip(slots) {
        let Some(x) = fr else { continue };
        let w = 1.0 / (2.0 * orient2(x[0], x[1], x[2])); // 1 / (4A)
        let eps: [c64; 3] = std::array::from_fn(|k| {
            let e = sub2(x[(k + 2) % 3], x[(k + 1) % 3]);
            c64::new(e[0], e[1])
        });
        for p in 0..3 {
            let Some(vp) = vars.of(t[p] as usize) else {
                continue;
            };
            for q in 0..3 {
                let Some(vq) = vars.of(t[q] as usize) else {
                    continue;
                };
                if vp < vq {
                    continue;
                }
                let h = eps[p].conj() * eps[q] * w;
                vals[sl[pair_slot(p, q)] as usize] += h;
                if p == q {
                    dsum += h.re;
                }
            }
        }
    }
    let nf = chol.n();
    let mean = (dsum / nf.max(1) as f64).max(1e-300);
    for i in 0..nf {
        vals[chol.at(i as u32, i as u32)].re += 1e-9 * mean;
    }
    let mut rhs = vec![zero; nf];
    if let Some(b) = vars.of(pb as usize) {
        let lambda = 1e8 * mean;
        vals[chol.at(b as u32, b as u32)].re += lambda;
        rhs[b] = c64::new(lambda * dist, 0.0);
    }
    let f = chol.factor(&vals).ok_or(ParamFail::Solver)?;
    drop(vals);
    f.solve(&mut rhs, 1);
    if !rhs.iter().all(|z| z.re.is_finite() && z.im.is_finite()) {
        return Err(ParamFail::Solver);
    }
    let mut uv: Vec<V2> = (0..n)
        .map(|i| match vars.of(i) {
            Some(v) => [rhs[v].re, rhs[v].im],
            None => [0.0, 0.0],
        })
        .collect();
    let area: f64 = cm
        .tris
        .iter()
        .map(|t| orient2(uv[t[0] as usize], uv[t[1] as usize], uv[t[2] as usize]))
        .sum();
    if area < 0.0 {
        for p in &mut uv {
            p[1] = -p[1];
        }
    }
    Ok(uv)
}

/// The ARAP global system: cotangent weights per triangle and the factored
/// cotangent Laplacian (`None` if no unknowns).
struct ArapSystem<'c> {
    wts: Vec<[f64; 3]>,
    fac: Option<Factor<'c, f64>>,
}

/// Assembles and factors the ARAP system on the shared pattern (wedge
/// `vars.pin` is pinned).
fn arap_system<'c>(
    cm: &ChartMesh,
    frames: &[Option<[V2; 3]>],
    chol: &'c Chol,
    slots: &[[u32; 6]],
    vars: Vars,
) -> Result<ArapSystem<'c>, ParamFail> {
    let nf = chol.n();
    let wts = cot_weights(frames);
    if nf == 0 {
        return Ok(ArapSystem { wts, fac: None });
    }
    let mut vals = vec![0.0f64; chol.nnz()];
    let mut dsum = 0.0;
    for ((t, w), sl) in cm.tris.iter().zip(&wts).zip(slots) {
        for k in 0..3 {
            let (ci, cj) = ((k + 1) % 3, (k + 2) % 3);
            let (i, j) = (t[ci] as usize, t[cj] as usize);
            let wk = w[k];
            let (a, b) = (vars.of(i), vars.of(j));
            for (v, c) in [(a, ci), (b, cj)] {
                if v.is_some() {
                    vals[sl[c] as usize] += wk;
                    dsum += wk.abs();
                }
            }
            if let (Some(_), Some(_)) = (a, b) {
                vals[sl[pair_slot(ci, cj)] as usize] -= wk;
            }
        }
    }
    let mean = (dsum / nf as f64).max(1e-300);
    for i in 0..nf {
        vals[chol.at(i as u32, i as u32)] += 1e-9 * mean;
    }
    let fac = chol.factor(&vals).ok_or(ParamFail::Solver)?;
    drop(vals);
    Ok(ArapSystem {
        wts,
        fac: Some(fac),
    })
}

/// ARAP refinement of `uv` in place on the shared pattern (wedge
/// `vars.pin` keeps its position), `iters` local/global steps with the
/// inversion-free line search.
fn arap(
    cm: &ChartMesh,
    frames: &[Option<[V2; 3]>],
    sys: &ArapSystem<'_>,
    vars: Vars,
    uv: &mut [V2],
    iters: u32,
) -> Result<(), ParamFail> {
    let n = cm.pos.len();
    let Some(fac) = &sys.fac else {
        return Ok(());
    };
    let wts = &sys.wts;
    let nf = fac.n();
    let pin = vars.pin;
    // The pinned wedge keeps its position: its couplings `(unknown, weight)`
    // move to the right-hand side.
    let mut pin_cpl: Vec<(usize, f64)> = Vec::new();
    for (t, w) in cm.tris.iter().zip(wts) {
        for k in 0..3 {
            let (i, j) = (t[(k + 1) % 3] as usize, t[(k + 2) % 3] as usize);
            for (a, b) in [(i, j), (j, i)] {
                if b == pin {
                    if let Some(va) = vars.of(a) {
                        pin_cpl.push((va, w[k]));
                    }
                }
            }
        }
    }
    let diam = uv_diameter(uv);
    let mut rhs = vec![0.0f64; 2 * nf];
    let mut d = vec![[0.0f64; 2]; n];
    let mut mem = fac.scratch(2);
    for _ in 0..iters {
        rhs.iter_mut().for_each(|x| *x = 0.0);
        local_step(cm, frames, wts, uv, |i, r| {
            if let Some(a) = vars.of(i) {
                rhs[a] += r[0];
                rhs[nf + a] += r[1];
            }
        });
        let p0 = uv[pin];
        for &(va, w) in &pin_cpl {
            rhs[va] += w * p0[0];
            rhs[nf + va] += w * p0[1];
        }
        fac.solve_with(&mut rhs, 2, &mut mem);
        if !rhs.iter().all(|x| x.is_finite()) {
            return Err(ParamFail::Solver);
        }
        let mut dmax = 0.0f64;
        for i in 0..n {
            d[i] = match vars.of(i) {
                Some(a) => [rhs[a] - uv[i][0], rhs[nf + a] - uv[i][1]],
                None => [0.0, 0.0],
            };
            dmax = dmax.max(d[i][0].abs()).max(d[i][1].abs());
        }
        let tmax = max_step(cm, frames, uv, &d);
        let step = if tmax > 1.0 / 0.9 { 1.0 } else { 0.9 * tmax };
        for i in 0..n {
            uv[i][0] += step * d[i][0];
            uv[i][1] += step * d[i][1];
        }
        // Converged when the global step proposes no real move (judged on
        // the proposed move, not the flip-guarded step actually taken: a
        // held-back step is not convergence).
        if dmax < ARAP_STOP * diam {
            break;
        }
    }
    Ok(())
}

/// ARAP stops once a global step proposes moving no wedge by more than this
/// fraction of the chart's UV size. The local/global iteration converges linearly after a
/// large first step. Against the former 1e-5 (which never stopped early),
/// on the `uv_quality` inputs L2 stretch moved by at most 1e-4 and max
/// stretch by at most 0.01, for 2-4x fewer iterations on large charts.
pub(super) const ARAP_STOP: f64 = 1e-3;

/// Cotangent weights per triangle side opposite corner k: cot(angle_k) / 2.
pub(super) fn cot_weights(frames: &[Option<[V2; 3]>]) -> Vec<[f64; 3]> {
    frames
        .iter()
        .map(|f| {
            let mut w = [0.0; 3];
            if let Some(x) = f {
                for k in 0..3 {
                    let e1 = sub2(x[(k + 1) % 3], x[k]);
                    let e2 = sub2(x[(k + 2) % 3], x[k]);
                    let cot = dot2(e1, e2) / cross2(e1, e2).abs().max(1e-300);
                    w[k] = 0.5 * cot.clamp(-1e4, 1e4);
                }
            }
            w
        })
        .collect()
}

pub(super) fn uv_diameter(uv: &[V2]) -> f64 {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in uv {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-300)
}

/// ARAP local step: the best rotation per triangle (closed form in 2D:
/// the rotation part of `S = Σ w du dxᵀ` is `[a -b; b a] / |(a, b)|` with
/// `a = S00 + S11`, `b = S10 - S01`); calls `add(wedge, w·R·dx)` /
/// `add(wedge, -w·R·dx)` for both ends of every side.
pub(super) fn local_step(
    cm: &ChartMesh,
    frames: &[Option<[V2; 3]>],
    wts: &[[f64; 3]],
    uv: &[V2],
    mut add: impl FnMut(usize, V2),
) {
    for ((t, fr), w) in cm.tris.iter().zip(frames).zip(wts) {
        let Some(x) = fr else { continue };
        let mut s = [[0.0f64; 2]; 2];
        let mut du = [[0.0f64; 2]; 3];
        let mut dx = [[0.0f64; 2]; 3];
        for k in 0..3 {
            let (i, j) = ((k + 1) % 3, (k + 2) % 3);
            du[k] = sub2(uv[t[i] as usize], uv[t[j] as usize]);
            dx[k] = sub2(x[i], x[j]);
            for r in 0..2 {
                for c in 0..2 {
                    s[r][c] += w[k] * du[k][r] * dx[k][c];
                }
            }
        }
        let a = s[0][0] + s[1][1];
        let b = s[1][0] - s[0][1];
        // Not `hypot`: |a|, |b| are far from overflow, and `sqrt` is
        // correctly rounded on every target (and several times faster).
        let len = (a * a + b * b).sqrt();
        let (cs, sn) = if len > 0.0 {
            (a / len, b / len)
        } else {
            (1.0, 0.0)
        };
        for k in 0..3 {
            let (i, j) = ((k + 1) % 3, (k + 2) % 3);
            let rx = [cs * dx[k][0] - sn * dx[k][1], sn * dx[k][0] + cs * dx[k][1]];
            let r = [w[k] * rx[0], w[k] * rx[1]];
            add(t[i] as usize, r);
            add(t[j] as usize, [-r[0], -r[1]]);
        }
    }
}
