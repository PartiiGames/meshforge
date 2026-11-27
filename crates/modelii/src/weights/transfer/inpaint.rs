//! Weight inpainting [ARMH23]: the unknown vertices U minimise
//! `Σ_j w_jᵀ Q w_j` with the known vertices fixed, i.e. solve
//! `Q_UU x_j = −Q_UK w_K,j` for every joint j that appears next to U.
//! `Q` is the biharmonic `K M⁻¹ K` or the Laplacian `K` of the robust
//! Laplacian. `Q_UU` is SPD on every connected part of U that touches a
//! known vertex (the caller guarantees each shell with unknowns has one).

use crate::skin::{Influence, SkinWeights, MAX_INFLUENCES};
use crate::weights::api::InpaintEnergy;
use crate::weights::laplacian::Laplacian;
use crate::weights::post::TopK;
use crate::weights::solver::{Backend, Solver, SolverError, SolverOptions, SpdSolver, RHS_BATCH};
use crate::weights::sparse::SymCsc;
use crate::weights::WeightsError;

/// Counters from [`inpaint`].
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct InpaintStats {
    pub negative_clamped: usize,
    pub pcg: bool,
}

/// `K M⁻¹ K` (rows/columns of zero-mass vertices contribute nothing).
pub(crate) fn biharmonic(lap: &Laplacian) -> SymCsc {
    let k = &lap.stiffness;
    let n = k.n();
    let inv_m: Vec<f64> = lap
        .mass
        .iter()
        .map(|&m| if m > 0.0 { 1.0 / m } else { 0.0 })
        .collect();
    let mut acc = vec![0f64; n];
    let mut seen = vec![false; n];
    let mut touched: Vec<u32> = Vec::new();
    let mut diag = vec![0f64; n];
    let mut off: Vec<(u32, u32, f64)> = Vec::new();
    for j in 0..n {
        touched.clear();
        // Column j of Q = Σ_m K[:, m] K[m, j] / M_m.
        for (m, kmj) in k.col(j) {
            let s = kmj * inv_m[m];
            if s == 0.0 {
                continue;
            }
            for (i, kim) in k.col(m) {
                if !seen[i] {
                    seen[i] = true;
                    touched.push(i as u32);
                }
                acc[i] += kim * s;
            }
        }
        for &i in &touched {
            let i = i as usize;
            let v = acc[i];
            acc[i] = 0.0;
            seen[i] = false;
            if i == j {
                diag[j] = v;
            } else if i > j {
                // Lower triangle only; from_entries mirrors it.
                off.push((i as u32, j as u32, v));
            }
        }
    }
    SymCsc::from_entries(n, &diag, &off)
}

/// Fills the rows of `weights` where `unknown` is true. Rows of known
/// vertices are read (they must be normalised) and left unchanged. The
/// filled rows are clamped to ≥ 0, cut to 8 and renormalised.
pub(crate) fn inpaint(
    lap: &Laplacian,
    unknown: &[bool],
    energy: InpaintEnergy,
    weights: &mut SkinWeights,
) -> Result<InpaintStats, WeightsError> {
    let mut st = InpaintStats::default();
    let q = match energy {
        InpaintEnergy::Biharmonic => biharmonic(lap),
        InpaintEnergy::Laplacian => lap.stiffness.clone(),
    };
    let (mut quu, old_of) = q.submatrix(unknown);
    let m = old_of.len();
    if m == 0 {
        return Ok(st);
    }

    // Joints that appear on known vertices coupled to U.
    let mut joints: Vec<u16> = Vec::new();
    for &u in &old_of {
        for (r, _) in q.col(u as usize) {
            if !unknown[r] {
                for i in weights.get(r) {
                    joints.push(i.bone);
                }
            }
        }
    }
    joints.sort_unstable();
    joints.dedup();
    if joints.is_empty() {
        return Ok(st);
    }
    let max_j = *joints.last().expect("non-empty") as usize;
    let mut col_of = vec![u32::MAX; max_j + 1];

    let solver = match Solver::new(&quu, &SolverOptions::default()) {
        Ok(s) => s,
        Err(SolverError::NotPositiveDefinite { .. }) => {
            // Rounding on a badly scaled shell: a tiny diagonal shift.
            let d = quu.diagonal();
            let mean = d.iter().sum::<f64>() / m as f64;
            quu.add_diag(&vec![1e-9 * mean.abs().max(1e-300); m]);
            Solver::new(&quu, &SolverOptions::default())?
        }
        Err(e) => return Err(e.into()),
    };
    st.pcg = solver.backend() == Backend::Pcg;
    drop(quu);

    let mut topk = TopK::new(m, MAX_INFLUENCES);
    let mut rhs = vec![0f64; m * RHS_BATCH.min(joints.len())];
    for batch in joints.chunks(RHS_BATCH) {
        let k = batch.len();
        for (c, &j) in batch.iter().enumerate() {
            col_of[j as usize] = c as u32;
        }
        let cols = &mut rhs[..m * k];
        cols.iter_mut().for_each(|x| *x = 0.0);
        for (li, &u) in old_of.iter().enumerate() {
            for (r, qv) in q.col(u as usize) {
                if unknown[r] {
                    continue;
                }
                for i in weights.get(r) {
                    if (i.bone as usize) <= max_j {
                        let c = col_of[i.bone as usize];
                        if c != u32::MAX {
                            cols[c as usize * m + li] -= qv * i.weight as f64;
                        }
                    }
                }
            }
        }
        solver.solve_in_place(cols, k);
        topk.fold_batch(batch, cols, None);
        for &j in batch {
            col_of[j as usize] = u32::MAX;
        }
    }
    st.negative_clamped = topk.negative_clamped;
    let filled = topk.into_skin_weights();
    let mut buf: Vec<Influence> = Vec::with_capacity(MAX_INFLUENCES);
    for (li, &u) in old_of.iter().enumerate() {
        buf.clear();
        buf.extend_from_slice(filled.get(li));
        let s: f32 = buf.iter().map(|i| i.weight).sum();
        if s > 0.0 && s.is_finite() {
            for i in &mut buf {
                i.weight /= s;
            }
        } else {
            buf.clear();
        }
        weights
            .set(u as usize, &buf)
            .map_err(|_| WeightsError::Solver(SolverError::BadStructure))?;
    }
    Ok(st)
}
