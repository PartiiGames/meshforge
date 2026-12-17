//! Flattening with pinned wedges, and the pinned ARAP iteration that
//! [`super::relax`] runs on existing UVs.
//!
//! * [`lscm_pinned`]: LSCM (Lévy et al. 2002) with any number of wedges
//!   held at given UVs. The conformal energy `Uᴴ H U` (see `param.rs`) is
//!   minimised over the free wedges only: `H_ff U_f = -H_fp U_p`, solved as
//!   one complex Hermitian system on the free wedges' adjacency pattern.
//! * [`arap_pinned`]: the local/global ARAP iteration (Liu et al. 2008) with
//!   a set of fixed wedges moved to the right-hand side, the target shape
//!   scaled by a given factor (pins and existing islands fix the UV scale,
//!   which is not the 3D scale), and the inversion-free line search of
//!   Smith and Schaefer 2015 over a chosen set of triangles (those not
//!   already flipped), so a triangle that starts unflipped stays unflipped.

use super::chart::ChartMesh;
use super::geom::*;
use super::param::{cot_weights, local_step, smallest_positive_root, uv_diameter, ParamFail};
use super::solve::Chol;
use faer::c64;

const NONE: u32 = u32::MAX;

/// Isometric local frame per triangle (`None` for degenerate ones).
pub(crate) fn frames(cm: &ChartMesh) -> Vec<Option<[V2; 3]>> {
    cm.tris
        .iter()
        .map(|t| local_frame(t.map(|i| cm.pos[i as usize])))
        .collect()
}

/// Unknown index per wedge (`NONE` for fixed wedges) and the unknown count.
fn numbering(fixed: &[bool]) -> (Vec<u32>, usize) {
    let mut n = 0u32;
    let of = fixed
        .iter()
        .map(|&f| {
            if f {
                NONE
            } else {
                n += 1;
                n - 1
            }
        })
        .collect();
    (of, n as usize)
}

/// The free wedges' adjacency pattern, analysed.
fn pattern(cm: &ChartMesh, of: &[u32], n: usize) -> Result<Chol, ParamFail> {
    let mut pairs: Vec<(u32, u32)> = Vec::with_capacity(3 * cm.tris.len());
    for t in &cm.tris {
        for k in 0..3 {
            let (a, b) = (of[t[k] as usize], of[t[(k + 1) % 3] as usize]);
            if a != NONE && b != NONE {
                pairs.push((a, b));
            }
        }
    }
    Chol::analyse(n, &pairs).ok_or(ParamFail::Solver)
}

/// LSCM with the wedges that have a target held there. The caller makes
/// sure at least two distinct targets exist (otherwise the system is
/// singular up to the regularisation). Returns every wedge's UV.
/// Tests: charts with exactly this many faces fail the pinned solve.
/// Process-wide (not thread-local: the pinned solves run on rayon's pool
/// threads), so every test that runs at the same time sees it: only a test
/// that owns a chart size no other test uses may set it (see
/// `failed_pinned_solve_falls_back_to_the_free_layout_with_a_warning`, 841
/// faces), and it must reset it on exit.
#[cfg(test)]
pub(crate) static FAIL_PINNED_FACES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(usize::MAX);

pub(crate) fn lscm_pinned(
    cm: &ChartMesh,
    frames: &[Option<[V2; 3]>],
    target: &[Option<V2>],
) -> Result<Vec<V2>, ParamFail> {
    #[cfg(test)]
    if cm.faces.len() == FAIL_PINNED_FACES.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(ParamFail::Solver);
    }
    let fixed: Vec<bool> = target.iter().map(|t| t.is_some()).collect();
    let (of, n) = numbering(&fixed);
    let mut uv: Vec<V2> = target.iter().map(|t| t.unwrap_or([0.0; 2])).collect();
    if n == 0 {
        return Ok(uv);
    }
    let chol = pattern(cm, &of, n)?;
    let zero = c64::new(0.0, 0.0);
    let mut vals = vec![zero; chol.nnz()];
    let mut rhs = vec![zero; n];
    let mut dsum = 0.0;
    for (t, fr) in cm.tris.iter().zip(frames) {
        let Some(x) = fr else { continue };
        let w = 1.0 / (2.0 * orient2(x[0], x[1], x[2])); // 1 / (4A)
        let eps: [c64; 3] = std::array::from_fn(|k| {
            let e = sub2(x[(k + 2) % 3], x[(k + 1) % 3]);
            c64::new(e[0], e[1])
        });
        for p in 0..3 {
            let vp = of[t[p] as usize];
            if vp == NONE {
                continue;
            }
            for q in 0..3 {
                let h = eps[p].conj() * eps[q] * w;
                let vq = of[t[q] as usize];
                if vq == NONE {
                    let u = uv[t[q] as usize];
                    rhs[vp as usize] -= h * c64::new(u[0], u[1]);
                } else if vp >= vq {
                    vals[chol.at(vp, vq)] += h;
                    if p == q {
                        dsum += h.re;
                    }
                }
            }
        }
    }
    let mean = (dsum / n as f64).max(1e-300);
    for i in 0..n as u32 {
        vals[chol.at(i, i)].re += 1e-9 * mean;
    }
    let f = chol.factor(&vals).ok_or(ParamFail::Solver)?;
    drop(vals);
    f.solve(&mut rhs, 1);
    if !rhs.iter().all(|z| z.re.is_finite() && z.im.is_finite()) {
        return Err(ParamFail::Solver);
    }
    for (w, &v) in of.iter().enumerate() {
        if v != NONE {
            uv[w] = [rhs[v as usize].re, rhs[v as usize].im];
        }
    }
    Ok(uv)
}

/// Largest step along `d` before a guarded triangle's UV area reaches
/// zero (`f64::INFINITY` if none).
fn max_step_guarded(
    cm: &ChartMesh,
    frames: &[Option<[V2; 3]>],
    guard: &[bool],
    uv: &[V2],
    d: &[V2],
) -> f64 {
    let mut tmax = f64::INFINITY;
    for ((t, f), &g) in cm.tris.iter().zip(frames).zip(guard) {
        if f.is_none() || !g {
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

/// ARAP refinement of `uv` in place: wedges with `fixed[w]` keep their
/// UVs, the target shape is the triangles' isometric frames times `scale`,
/// at most `iters` local/global steps, each followed by a line search that
/// stops before any triangle with `guard[t]` inverts. Stops early once a
/// step proposes moving no wedge by more than 0.1% of the UV size. At least
/// one wedge per connected piece must be fixed. Returns the steps taken.
pub(crate) fn arap_pinned(
    cm: &ChartMesh,
    frames: &[Option<[V2; 3]>],
    scale: f64,
    fixed: &[bool],
    guard: &[bool],
    uv: &mut [V2],
    iters: u32,
) -> Result<u32, ParamFail> {
    let (of, nf) = numbering(fixed);
    if nf == 0 || iters == 0 {
        return Ok(0);
    }
    let scaled: Vec<Option<[V2; 3]>> = frames
        .iter()
        .map(|f| f.map(|x| x.map(|p| [p[0] * scale, p[1] * scale])))
        .collect();
    let wts = cot_weights(scaled.iter().copied());
    let chol = pattern(cm, &of, nf)?;
    let mut vals = vec![0.0f64; chol.nnz()];
    let mut dsum = 0.0;
    // Couplings of free wedges to fixed ones: (unknown, fixed wedge, weight).
    let mut cpl: Vec<(u32, u32, f64)> = Vec::new();
    for (t, w) in cm.tris.iter().zip(&wts) {
        for k in 0..3 {
            let (i, j) = (t[(k + 1) % 3], t[(k + 2) % 3]);
            let wk = w[k];
            let (a, b) = (of[i as usize], of[j as usize]);
            for (v, other, ov) in [(a, j, b), (b, i, a)] {
                if v == NONE {
                    continue;
                }
                vals[chol.at(v, v)] += wk;
                dsum += wk.abs();
                if ov == NONE {
                    cpl.push((v, other, wk));
                }
            }
            if a != NONE && b != NONE {
                vals[chol.at(a.max(b), a.min(b))] -= wk;
            }
        }
    }
    let mean = (dsum / nf as f64).max(1e-300);
    for i in 0..nf as u32 {
        vals[chol.at(i, i)] += 1e-9 * mean;
    }
    let fac = chol.factor(&vals).ok_or(ParamFail::Solver)?;
    drop(vals);
    let n = cm.pos.len();
    let diam = uv_diameter(uv);
    let mut rhs = vec![0.0f64; 2 * nf];
    let mut d = vec![[0.0f64; 2]; n];
    let mut mem = fac.scratch(2);
    let mut steps = 0;
    for _ in 0..iters {
        steps += 1;
        rhs.iter_mut().for_each(|x| *x = 0.0);
        local_step(cm, scaled.iter().copied(), &wts, uv, |i, r| {
            let a = of[i];
            if a != NONE {
                rhs[a as usize] += r[0];
                rhs[nf + a as usize] += r[1];
            }
        });
        for &(v, w, wk) in &cpl {
            let p = uv[w as usize];
            rhs[v as usize] += wk * p[0];
            rhs[nf + v as usize] += wk * p[1];
        }
        fac.solve_with(&mut rhs, 2, &mut mem);
        if !rhs.iter().all(|x| x.is_finite()) {
            return Err(ParamFail::Solver);
        }
        let mut dmax = 0.0f64;
        for i in 0..n {
            let a = of[i];
            d[i] = if a == NONE {
                [0.0, 0.0]
            } else {
                [rhs[a as usize] - uv[i][0], rhs[nf + a as usize] - uv[i][1]]
            };
            dmax = dmax.max(d[i][0].abs()).max(d[i][1].abs());
        }
        let tmax = max_step_guarded(cm, frames, guard, uv, &d);
        let mut step = if tmax > 1.0 / 0.9 { 1.0 } else { 0.9 * tmax };
        // Accept only steps that lower the symmetric Dirichlet energy (it
        // grows without bound as a triangle collapses): the line search
        // alone lets ARAP squeeze a triangle a little closer to zero area
        // every iteration when the global step wants to fold it.
        let e0 = sd_energy(cm, &scaled, guard, uv);
        let mut trial = uv.to_vec();
        let mut accepted = false;
        for _ in 0..12 {
            for i in 0..n {
                trial[i] = [uv[i][0] + step * d[i][0], uv[i][1] + step * d[i][1]];
            }
            if sd_energy(cm, &scaled, guard, &trial) <= e0 {
                accepted = true;
                break;
            }
            step *= 0.5;
        }
        if !accepted {
            break;
        }
        uv.copy_from_slice(&trial);
        if dmax < super::param::ARAP_STOP * diam {
            break;
        }
    }
    Ok(steps)
}

/// Symmetric Dirichlet energy `Σ A (σ1² + σ2² + σ1⁻² + σ2⁻²)` of the
/// guarded triangles against their target frames (Smith and Schaefer
/// 2015); infinite if one has no positive UV area (its target orientation).
fn sd_energy(cm: &ChartMesh, frames: &[Option<[V2; 3]>], guard: &[bool], uv: &[V2]) -> f64 {
    let mut e = 0.0;
    for ((t, f), &g) in cm.tris.iter().zip(frames).zip(guard) {
        let Some(x) = f else { continue };
        if !g {
            continue;
        }
        let (xa, xb) = (sub2(x[1], x[0]), sub2(x[2], x[0]));
        let dx = cross2(xa, xb);
        let (ua, ub) = (
            sub2(uv[t[1] as usize], uv[t[0] as usize]),
            sub2(uv[t[2] as usize], uv[t[0] as usize]),
        );
        let du = cross2(ua, ub);
        // Same orientation as the target, else infinite.
        if not_gt(du * dx.signum(), 0.0) || dx == 0.0 {
            return f64::INFINITY;
        }
        // J = U X⁻¹ (frame -> UV); |J|² and det J.
        let inv = 1.0 / dx;
        let j00 = (ua[0] * xb[1] - ub[0] * xa[1]) * inv;
        let j01 = (ub[0] * xa[0] - ua[0] * xb[0]) * inv;
        let j10 = (ua[1] * xb[1] - ub[1] * xa[1]) * inv;
        let j11 = (ub[1] * xa[0] - ua[1] * xb[0]) * inv;
        let fro = j00 * j00 + j01 * j01 + j10 * j10 + j11 * j11;
        let det = j00 * j11 - j01 * j10;
        e += 0.5 * dx.abs() * (fro + fro / (det * det));
    }
    e
}

/// Signed UV area, unsigned UV area and 3D area of a chart's triangles
/// (triangles with a frame only).
pub(crate) fn areas(cm: &ChartMesh, frames: &[Option<[V2; 3]>], uv: &[V2]) -> (f64, f64, f64) {
    let (mut signed, mut auv, mut a3) = (0.0, 0.0, 0.0);
    for (t, f) in cm.tris.iter().zip(frames) {
        let Some(x) = f else { continue };
        let a = 0.5 * orient2(uv[t[0] as usize], uv[t[1] as usize], uv[t[2] as usize]);
        signed += a;
        auv += a.abs();
        a3 += 0.5 * orient2(x[0], x[1], x[2]);
    }
    (signed, auv, a3)
}

/// The similarity transform (rotation, uniform scale, translation; no
/// reflection) that best maps `from` onto `to` in the least-squares sense,
/// as a function. `None` if `from` is degenerate (all points equal).
pub(crate) fn similarity_fit(from: &[V2], to: &[V2]) -> Option<impl Fn(V2) -> V2> {
    let n = from.len().min(to.len());
    if n == 0 {
        return None;
    }
    let mut cf = [0.0; 2];
    let mut ct = [0.0; 2];
    for i in 0..n {
        for k in 0..2 {
            cf[k] += from[i][k];
            ct[k] += to[i][k];
        }
    }
    for k in 0..2 {
        cf[k] /= n as f64;
        ct[k] /= n as f64;
    }
    // Complex least squares: to - ct = z (from - cf), z = Σ conj(a) b / Σ |a|².
    let (mut re, mut im, mut den) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let a = sub2(from[i], cf);
        let b = sub2(to[i], ct);
        re += a[0] * b[0] + a[1] * b[1];
        im += a[0] * b[1] - a[1] * b[0];
        den += a[0] * a[0] + a[1] * a[1];
    }
    if not_gt(den, 0.0) {
        return None;
    }
    let (zr, zi) = (re / den, im / den);
    if ![zr, zi, cf[0], cf[1], ct[0], ct[1]]
        .iter()
        .all(|x| x.is_finite())
    {
        return None;
    }
    Some(move |p: V2| {
        let a = sub2(p, cf);
        [ct[0] + zr * a[0] - zi * a[1], ct[1] + zr * a[1] + zi * a[0]]
    })
}
