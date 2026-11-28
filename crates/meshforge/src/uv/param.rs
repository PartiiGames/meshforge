//! Flattening one disk-shaped chart.
//!
//! 1. **LSCM**: least squares conformal maps, B. Lévy, S. Petitjean, N. Ray,
//!    J. Maillot, "Least Squares Conformal Maps for Automatic Texture Atlas
//!    Generation", SIGGRAPH 2002. Per triangle with local coordinates and
//!    complex edge vectors `ε_k` (the edge opposite corner `k`), the conformal
//!    energy is `|Σ ε_k U_k|² / (4A)` with `U = u + i v`; two boundary
//!    vertices are pinned and the sparse normal equations are solved by
//!    Cholesky.
//! 2. **ARAP** (optional, default): the local/global as-rigid-as-possible
//!    parameterisation of L. Liu, L. Zhang, Y. Xu, C. Gotsman, S. Gortler,
//!    "A Local/Global Approach to Mesh Parameterization", SGP 2008, started
//!    from the LSCM result. The global matrix is the cotangent Laplacian,
//!    factored once. Every global step is followed by a line search that
//!    stops short of the first triangle inversion (the maximal step from
//!    J. Smith, S. Schaefer, "Bijective Parameterization with Free
//!    Boundaries", SIGGRAPH 2015), so a flip-free start stays flip-free.
//!
//! The result is rejected (and the caller splits the chart) if any
//! non-degenerate triangle is flipped or the boundary crosses itself. A
//! flip-free map with a simple boundary is injective.

use super::chart::ChartMesh;
use super::geom::*;
use crate::weights::solver::{FaerLlt, SpdSolver};
use crate::weights::sparse::SymCsc;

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
}

/// Flattens a disk chart. UVs per wedge, counter-clockwise = front.
pub(crate) fn parameterize(cm: &ChartMesh, o: &ParamOpts) -> Result<Vec<V2>, ParamFail> {
    let frames: Vec<Option<[V2; 3]>> = cm
        .tris
        .iter()
        .map(|t| local_frame(t.map(|i| cm.pos[i as usize])))
        .collect();
    let n = cm.pos.len();
    let good = frames.iter().filter(|f| f.is_some()).count();
    if good == 0 {
        return Ok(project_flat(&cm.pos));
    }
    if cm.tris.len() == 1 {
        let f = frames[0].expect("good == 1");
        let mut uv = vec![[0.0; 2]; n];
        for k in 0..3 {
            uv[cm.tris[0][k] as usize] = f[k];
        }
        return Ok(uv);
    }
    let mut uv = lscm(cm, &frames)?;
    if count_flips(cm, &frames, &uv) > 0 {
        return Err(ParamFail::Flipped);
    }
    if o.arap_iterations > 0 {
        arap(cm, &frames, &mut uv, o.arap_iterations)?;
    }
    if count_flips(cm, &frames, &uv) > 0 {
        return Err(ParamFail::Flipped);
    }
    if boundary_self_intersects(cm, &uv) {
        return Err(ParamFail::Overlap);
    }
    Ok(uv)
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

fn solve(a: &SymCsc, rhs: &mut [f64], ncols: usize) -> Result<(), ParamFail> {
    let f = FaerLlt::factor(a).map_err(|_| ParamFail::Solver)?;
    f.solve_in_place(rhs, ncols);
    if rhs.iter().all(|x| x.is_finite()) {
        Ok(())
    } else {
        Err(ParamFail::Solver)
    }
}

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

fn lscm(cm: &ChartMesh, frames: &[Option<[V2; 3]>]) -> Result<Vec<V2>, ParamFail> {
    let n = cm.pos.len();
    let (pa, pb) = pick_pins(cm);
    let dist = len3(sub3(cm.pos[pa as usize], cm.pos[pb as usize])).max(1e-12);
    // Unknown 2i = u_i, 2i+1 = v_i. Pinned unknowns map to u32::MAX.
    let mut var = vec![0u32; 2 * n];
    let mut nf = 0u32;
    for i in 0..n {
        for c in 0..2 {
            if i as u32 == pa || i as u32 == pb {
                var[2 * i + c] = u32::MAX;
            } else {
                var[2 * i + c] = nf;
                nf += 1;
            }
        }
    }
    let mut pinned = vec![0.0f64; 2 * n];
    pinned[2 * pb as usize] = dist;
    let nf = nf as usize;
    let mut diag = vec![0.0f64; nf];
    let mut off: Vec<(u32, u32, f64)> = Vec::with_capacity(cm.tris.len() * 15);
    let mut rhs = vec![0.0f64; nf];
    for (t, fr) in cm.tris.iter().zip(frames) {
        let Some(x) = fr else { continue };
        let a2 = orient2(x[0], x[1], x[2]);
        let w = 1.0 / (2.0 * a2); // 1 / (4A)
        let mut r1 = [0.0f64; 6];
        let mut r2 = [0.0f64; 6];
        let mut idx = [0usize; 6];
        for k in 0..3 {
            let e = sub2(x[(k + 2) % 3], x[(k + 1) % 3]);
            let i = t[k] as usize;
            idx[2 * k] = 2 * i;
            idx[2 * k + 1] = 2 * i + 1;
            r1[2 * k] = e[0];
            r1[2 * k + 1] = -e[1];
            r2[2 * k] = e[1];
            r2[2 * k + 1] = e[0];
        }
        for p in 0..6 {
            let vp = var[idx[p]];
            for q in p..6 {
                let h = w * (r1[p] * r1[q] + r2[p] * r2[q]);
                let vq = var[idx[q]];
                match (vp != u32::MAX, vq != u32::MAX) {
                    (true, true) => {
                        if vp == vq {
                            diag[vp as usize] += if p == q { h } else { 2.0 * h };
                        } else {
                            off.push((vp, vq, h));
                        }
                    }
                    (true, false) => rhs[vp as usize] -= h * pinned[idx[q]],
                    (false, true) => rhs[vq as usize] -= h * pinned[idx[p]],
                    (false, false) => {}
                }
            }
        }
    }
    let mean = diag.iter().sum::<f64>() / nf.max(1) as f64;
    for d in &mut diag {
        *d += 1e-9 * mean.max(1e-300);
    }
    let a = SymCsc::from_entries(nf, &diag, &off);
    solve(&a, &mut rhs, 1)?;
    let mut uv = vec![[0.0; 2]; n];
    for i in 0..n {
        for c in 0..2 {
            let v = var[2 * i + c];
            uv[i][c] = if v == u32::MAX {
                pinned[2 * i + c]
            } else {
                rhs[v as usize]
            };
        }
    }
    // The energy above is the orientation-preserving one, so the area should
    // be positive; mirror defensively if not.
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

fn smallest_positive_root(a: f64, b: f64, c: f64) -> Option<f64> {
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

fn arap(
    cm: &ChartMesh,
    frames: &[Option<[V2; 3]>],
    uv: &mut [V2],
    iters: u32,
) -> Result<(), ParamFail> {
    let n = cm.pos.len();
    // Cotangent weights per triangle side opposite corner k: cot(angle_k) / 2.
    let mut wts: Vec<[f64; 3]> = vec![[0.0; 3]; cm.tris.len()];
    for (w, f) in wts.iter_mut().zip(frames) {
        let Some(x) = f else { continue };
        for k in 0..3 {
            let e1 = sub2(x[(k + 1) % 3], x[k]);
            let e2 = sub2(x[(k + 2) % 3], x[k]);
            let cot = dot2(e1, e2) / cross2(e1, e2).abs().max(1e-300);
            w[k] = 0.5 * cot.clamp(-1e4, 1e4);
        }
    }
    // Laplacian with wedge 0 pinned (translation); var[i] = i - 1 for i > 0.
    let pin = 0usize;
    let var = |i: usize| -> Option<usize> { (i != pin).then(|| if i > pin { i - 1 } else { i }) };
    let nf = n - 1;
    if nf == 0 {
        return Ok(());
    }
    let mut diag = vec![0.0f64; nf];
    let mut off = Vec::with_capacity(cm.tris.len() * 3);
    for (t, w) in cm.tris.iter().zip(&wts) {
        for k in 0..3 {
            let (i, j) = (t[(k + 1) % 3] as usize, t[(k + 2) % 3] as usize);
            let wk = w[k];
            if let Some(a) = var(i) {
                diag[a] += wk;
            }
            if let Some(b) = var(j) {
                diag[b] += wk;
            }
            if let (Some(a), Some(b)) = (var(i), var(j)) {
                off.push((a as u32, b as u32, -wk));
            }
        }
    }
    let mean = diag.iter().map(|d| d.abs()).sum::<f64>() / nf as f64;
    for d in &mut diag {
        *d += 1e-9 * mean.max(1e-300);
    }
    let a = SymCsc::from_entries(nf, &diag, &off);
    let fac = FaerLlt::factor(&a).map_err(|_| ParamFail::Solver)?;
    let diam = {
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for p in uv.iter() {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-300)
    };
    let mut rhs = vec![0.0f64; 2 * nf];
    let mut d = vec![[0.0f64; 2]; n];
    for _ in 0..iters {
        // Local step: best rotation per triangle (closed form in 2D).
        rhs.iter_mut().for_each(|x| *x = 0.0);
        for ((t, fr), w) in cm.tris.iter().zip(frames).zip(&wts) {
            let Some(x) = fr else { continue };
            let mut s = [[0.0f64; 2]; 2];
            for k in 0..3 {
                let (i, j) = ((k + 1) % 3, (k + 2) % 3);
                let du = sub2(uv[t[i] as usize], uv[t[j] as usize]);
                let dx = sub2(x[i], x[j]);
                for r in 0..2 {
                    for c in 0..2 {
                        s[r][c] += w[k] * du[r] * dx[c];
                    }
                }
            }
            let ang = (s[1][0] - s[0][1]).atan2(s[0][0] + s[1][1]);
            let (sn, cs) = ang.sin_cos();
            for k in 0..3 {
                let (i, j) = ((k + 1) % 3, (k + 2) % 3);
                let dx = sub2(x[i], x[j]);
                let r = [cs * dx[0] - sn * dx[1], sn * dx[0] + cs * dx[1]];
                let (vi, vj) = (t[i] as usize, t[j] as usize);
                if let Some(a) = var(vi) {
                    rhs[a] += w[k] * r[0];
                    rhs[nf + a] += w[k] * r[1];
                }
                if let Some(b) = var(vj) {
                    rhs[b] -= w[k] * r[0];
                    rhs[nf + b] -= w[k] * r[1];
                }
            }
        }
        // Pinned wedge keeps its position: move its contribution to the rhs.
        let p0 = uv[pin];
        for (t, w) in cm.tris.iter().zip(&wts) {
            for k in 0..3 {
                let (i, j) = (t[(k + 1) % 3] as usize, t[(k + 2) % 3] as usize);
                for (a, b) in [(i, j), (j, i)] {
                    if b == pin {
                        if let Some(va) = var(a) {
                            rhs[va] += w[k] * p0[0];
                            rhs[nf + va] += w[k] * p0[1];
                        }
                    }
                }
            }
        }
        fac.solve_in_place(&mut rhs, 2);
        if !rhs.iter().all(|x| x.is_finite()) {
            return Err(ParamFail::Solver);
        }
        let mut dmax = 0.0f64;
        for i in 0..n {
            d[i] = match var(i) {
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
        if step * dmax < 1e-5 * diam {
            break;
        }
    }
    Ok(())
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
