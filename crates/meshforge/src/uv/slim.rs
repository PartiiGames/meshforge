//! Symmetric Dirichlet refinement of a flip-free chart layout, after
//! M. Rabinovich, R. Poranne, D. Panozzo, O. Sorkine-Hornung, "Scalable
//! Locally Injective Mappings" (SLIM), ACM TOG 2017.
//!
//! ARAP (`param.rs`) leaves the worst triangles of spiky charts strongly
//! compressed: its energy grows only quadratically as a triangle shrinks.
//! The symmetric Dirichlet energy `Σ A (σ1² + σ2² + σ1⁻² + σ2⁻²)` grows
//! without bound, so minimising it spreads that compression out. SLIM
//! minimises it by reweighted local/global steps: per triangle, the
//! closest rotation `R` of its Jacobian `J = U Σ Vᵀ` and the weight
//! `W = U diag(w) Uᵀ` with `w = sqrt((σ - σ⁻³) / (σ - 1))` (2 at σ = 1);
//! globally, the least-squares layout of `Σ A |W (J - R)|²`, a 2n x 2n
//! sparse system (u and v couple through `W`), factored every step on one
//! symbolic analysis. Every step is followed by the inversion-free line
//! search (Smith and Schaefer 2015) and accepted only if the energy drops,
//! so a flip-free start stays flip-free.

use super::chart::ChartMesh;
use super::geom::*;
use super::param::{smallest_positive_root, Frame};
use super::solve::Chol;

/// Most SLIM iterations per chart; it stops earlier once an iteration
/// lowers the energy by less than [`STOP`] of it.
pub(crate) const ITERATIONS: u32 = 8;
/// Relative energy decrease below which SLIM stops.
const STOP: f64 = 1e-3;

/// Symmetric Dirichlet energy of the layout (triangles with a frame);
/// infinite if one is flipped or collapsed.
fn energy(cm: &ChartMesh, frames: &[Frame], uv: &[V2]) -> f64 {
    let mut e = 0.0;
    for (t, f) in cm.tris.iter().zip(frames) {
        let Some(x) = f.points() else { continue };
        let Some((j, a)) = jacobian(&x, t.map(|i| uv[i as usize])) else {
            return f64::INFINITY;
        };
        let fro = j[0] * j[0] + j[1] * j[1] + j[2] * j[2] + j[3] * j[3];
        let det = j[0] * j[3] - j[1] * j[2];
        e += a * (fro + fro / (det * det));
    }
    e
}

/// Jacobian `[j00, j01, j10, j11]` of frame -> UV and the frame area;
/// `None` if the UV triangle is not positively oriented.
fn jacobian(x: &[V2; 3], u: [V2; 3]) -> Option<([f64; 4], f64)> {
    let (xa, xb) = (sub2(x[1], x[0]), sub2(x[2], x[0]));
    let dx = cross2(xa, xb);
    let (ua, ub) = (sub2(u[1], u[0]), sub2(u[2], u[0]));
    if not_gt(cross2(ua, ub), 0.0) || not_gt(dx, 0.0) {
        return None;
    }
    let inv = 1.0 / dx;
    Some((
        [
            (ua[0] * xb[1] - ub[0] * xa[1]) * inv,
            (ub[0] * xa[0] - ua[0] * xb[0]) * inv,
            (ua[1] * xb[1] - ub[1] * xa[1]) * inv,
            (ub[1] * xa[0] - ua[1] * xb[0]) * inv,
        ],
        0.5 * dx,
    ))
}

/// SVD of a 2x2 matrix `[a b; c d]`: `(U, σ1, σ2, V)` with rotations
/// `U`, `V` as `(cos, sin)` and `σ1 >= σ2` (σ2 negative for a reflection).
fn svd2(m: [f64; 4]) -> ([f64; 2], f64, f64, [f64; 2]) {
    let (a, b, c, d) = (m[0], m[1], m[2], m[3]);
    let e = 0.5 * (a + d);
    let f = 0.5 * (a - d);
    let g = 0.5 * (c + b);
    let h = 0.5 * (c - b);
    let q = (e * e + h * h).sqrt();
    let r = (f * f + g * g).sqrt();
    let (s1, s2) = (q + r, q - r);
    // Angles as unit complex numbers (no platform trig, so the result is
    // bit-identical on every target): conformal part a2 = arg(e + ih),
    // anti-conformal a1 = arg(f + ig); phi = (a2 + a1) / 2 and
    // theta = a2 - phi (a root of the other sign flips both U and V,
    // which leaves M unchanged).
    let unit = |x: f64, y: f64, l: f64| if l > 0.0 { (x / l, y / l) } else { (1.0, 0.0) };
    let (c2, s2a) = unit(e, h, q);
    let (c1, s1a) = unit(f, g, r);
    let u = unit_sqrt((c2 * c1 - s2a * s1a, c2 * s1a + s2a * c1));
    // R(theta) = R(a2) R(-phi).
    let (ct, st) = (c2 * u.0 + s2a * u.1, s2a * u.0 - c2 * u.1);
    // M = R(phi) diag(s1, s2) R(theta), so V = R(-theta).
    ([u.0, u.1], s1, s2, [ct, -st])
}

/// SLIM weight of a singular value for the symmetric Dirichlet energy.
fn weight(s: f64) -> f64 {
    if (s - 1.0).abs() < 1e-8 {
        2.0
    } else {
        ((s - s.powi(-3)) / (s - 1.0)).max(0.0).sqrt()
    }
}

/// Refines the flip-free layout `uv` in place (wedge `pin` keeps its
/// position). Returns the iterations taken; `uv` is unchanged if the first
/// step cannot lower the energy.
pub(super) fn refine(
    cm: &ChartMesh,
    frames: &[Frame],
    pin: usize,
    uv: &mut [V2],
    iters: u32,
) -> u32 {
    let n = cm.pos.len();
    if n < 3 || iters == 0 {
        return 0;
    }
    // Unknowns: 2 per wedge (u, v), wedge `pin` removed.
    let var = |w: usize, r: usize| -> Option<u32> {
        use std::cmp::Ordering::*;
        match w.cmp(&pin) {
            Less => Some((2 * w + r) as u32),
            Equal => None,
            Greater => Some((2 * (w - 1) + r) as u32),
        }
    };
    let nv = 2 * (n - 1);
    let mut pairs: Vec<(u32, u32)> = Vec::with_capacity(15 * cm.tris.len());
    for (t, f) in cm.tris.iter().zip(frames) {
        if f.points().is_none() {
            continue;
        }
        let vs: Vec<u32> = t
            .iter()
            .flat_map(|&w| [var(w as usize, 0), var(w as usize, 1)])
            .flatten()
            .collect();
        for i in 0..vs.len() {
            for j in i + 1..vs.len() {
                pairs.push((vs[i], vs[j]));
            }
        }
    }
    let Some(chol) = Chol::analyse(nv, &pairs) else {
        return 0;
    };
    drop(pairs);
    let mut e0 = energy(cm, frames, uv);
    if !e0.is_finite() {
        return 0;
    }
    let mut vals = vec![0.0f64; chol.nnz()];
    let mut rhs = vec![0.0f64; nv];
    let mut d = vec![[0.0f64; 2]; n];
    let mut trial = uv.to_vec();
    let mut taken = 0;
    for _ in 0..iters {
        vals.iter_mut().for_each(|x| *x = 0.0);
        rhs.iter_mut().for_each(|x| *x = 0.0);
        let mut dsum = 0.0;
        for (t, f) in cm.tris.iter().zip(frames) {
            let Some(x) = f.points() else { continue };
            let Some((j, area)) = jacobian(&x, t.map(|i| uv[i as usize])) else {
                continue;
            };
            let (u, s1, s2, v) = svd2(j);
            // R = U Vᵀ; W = U diag(w1, w2) Uᵀ.
            let rot = |c: [f64; 2]| [c[0], -c[1], c[1], c[0]];
            let (um, vm) = (rot(u), rot(v));
            let r = [
                um[0] * vm[0] + um[1] * vm[1],
                um[0] * vm[2] + um[1] * vm[3],
                um[2] * vm[0] + um[3] * vm[1],
                um[2] * vm[2] + um[3] * vm[3],
            ];
            let (w1, w2) = (weight(s1), weight(s2.max(1e-12)));
            let w = [
                um[0] * um[0] * w1 + um[1] * um[1] * w2,
                um[0] * um[2] * w1 + um[1] * um[3] * w2,
                um[2] * um[0] * w1 + um[3] * um[1] * w2,
                um[2] * um[2] * w1 + um[3] * um[3] * w2,
            ];
            // T = W R.
            let tm = [
                w[0] * r[0] + w[1] * r[2],
                w[0] * r[1] + w[1] * r[3],
                w[2] * r[0] + w[3] * r[2],
                w[2] * r[1] + w[3] * r[3],
            ];
            // Gradient coefficients g_k = Dᵀ e_k, D = X⁻¹.
            let (xa, xb) = (sub2(x[1], x[0]), sub2(x[2], x[0]));
            let inv = 1.0 / cross2(xa, xb);
            // D = [[xb1, -xb0], [-xa1, xa0]] * inv (rows: e1, e2 directions).
            let dmat = [xb[1] * inv, -xb[0] * inv, -xa[1] * inv, xa[0] * inv];
            let g1 = [dmat[0], dmat[1]];
            let g2 = [dmat[2], dmat[3]];
            let g = [[-g1[0] - g2[0], -g1[1] - g2[1]], g1, g2];
            // Rows (a, c): coefficients of p_k[r] are W[a][r] g_k[c].
            for a in 0..2 {
                for c in 0..2 {
                    let mut coef = [(0usize, 0usize, 0.0f64); 6];
                    for k in 0..3 {
                        for rr in 0..2 {
                            coef[2 * k + rr] = (t[k] as usize, rr, w[2 * a + rr] * g[k][c]);
                        }
                    }
                    let target = tm[2 * a + c];
                    let mut b = target;
                    for &(wd, rr, cf) in &coef {
                        if var(wd, rr).is_none() {
                            b -= cf * uv[wd][rr];
                        }
                    }
                    for (i, &(wi, ri, ci)) in coef.iter().enumerate() {
                        let Some(vi) = var(wi, ri) else { continue };
                        rhs[vi as usize] += area * ci * b;
                        for &(wj, rj, cj) in &coef[..=i] {
                            let Some(vj) = var(wj, rj) else { continue };
                            let (hi, lo) = (vi.max(vj), vi.min(vj));
                            let add = area * ci * cj;
                            // Lower triangle only: one entry per pair.
                            vals[chol.at(hi, lo)] += add;
                            if vi == vj {
                                dsum += add;
                            }
                        }
                    }
                }
            }
        }
        let mean = (dsum / nv as f64).max(1e-300);
        for i in 0..nv as u32 {
            vals[chol.at(i, i)] += 1e-9 * mean;
        }
        let Some(fac) = chol.factor(&vals) else {
            break;
        };
        fac.solve(&mut rhs, 1);
        if !rhs.iter().all(|x| x.is_finite()) {
            break;
        }
        for w in 0..n {
            d[w] = match (var(w, 0), var(w, 1)) {
                (Some(a), Some(b)) => [rhs[a as usize] - uv[w][0], rhs[b as usize] - uv[w][1]],
                _ => [0.0, 0.0],
            };
        }
        // Inversion-free line search, then energy decrease.
        let mut tmax = f64::INFINITY;
        for (t, f) in cm.tris.iter().zip(frames) {
            if f.points().is_none() {
                continue;
            }
            let [a, b, c] = t.map(|i| i as usize);
            let (p, q) = (sub2(uv[b], uv[a]), sub2(uv[c], uv[a]));
            let (dp, dq) = (sub2(d[b], d[a]), sub2(d[c], d[a]));
            if let Some(r) =
                smallest_positive_root(cross2(dp, dq), cross2(p, dq) + cross2(dp, q), cross2(p, q))
            {
                tmax = tmax.min(r);
            }
        }
        let mut step = if tmax > 1.0 / 0.9 { 1.0 } else { 0.9 * tmax };
        let mut accepted = None;
        for _ in 0..12 {
            for w in 0..n {
                trial[w] = [uv[w][0] + step * d[w][0], uv[w][1] + step * d[w][1]];
            }
            let e = energy(cm, frames, &trial);
            if e < e0 {
                accepted = Some(e);
                break;
            }
            step *= 0.5;
        }
        let Some(e) = accepted else { break };
        uv.copy_from_slice(&trial);
        taken += 1;
        let drop = (e0 - e) / e0;
        e0 = e;
        if drop < STOP {
            break;
        }
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svd_reconstructs() {
        for m in [
            [2.0, 0.3, -0.4, 0.7],
            [1.0, 0.0, 0.0, 1.0],
            [0.1, 2.0, -1.5, 0.2],
            // Reflection, rotation by 180 degrees (the x = -1 root branch),
            // pure anti-conformal, signed zeros, zero.
            [1.0, 0.0, 0.0, -1.0],
            [-1.0, 0.0, 0.0, -1.0],
            [-1.0, 0.0, 1e-300, -1.0],
            [0.5, 1.5, 1.5, -0.5],
            [-0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
            [3.0, -2.0, 2.0, 3.0],
        ] {
            let (u, s1, s2, v) = svd2(m);
            let um = [u[0], -u[1], u[1], u[0]];
            let vm = [v[0], -v[1], v[1], v[0]];
            // U diag(s) Vᵀ
            let a = [um[0] * s1, um[1] * s2, um[2] * s1, um[3] * s2];
            let r = [
                a[0] * vm[0] + a[1] * vm[1],
                a[0] * vm[2] + a[1] * vm[3],
                a[2] * vm[0] + a[3] * vm[1],
                a[2] * vm[2] + a[3] * vm[3],
            ];
            for k in 0..4 {
                assert!((r[k] - m[k]).abs() < 1e-12, "{m:?} -> {r:?}");
            }
            assert!(s1 >= s2.abs() - 1e-12);
            for w in [u, v] {
                assert!((w[0] * w[0] + w[1] * w[1] - 1.0).abs() < 1e-12, "{m:?}");
            }
        }
        assert!((weight(1.0) - 2.0).abs() < 1e-12);
        assert!((weight(1.0 + 1e-6) - 2.0).abs() < 1e-4);
    }
}
