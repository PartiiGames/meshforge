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

/// Column computer for `Q`: `K M⁻¹ K` (biharmonic) or `K` (Laplacian).
/// Rows/columns of zero-mass vertices contribute nothing to `K M⁻¹ K`.
struct QColumns<'a> {
    k: &'a SymCsc,
    /// `1 / M` per vertex; `None` for the Laplacian energy.
    inv_m: Option<Vec<f64>>,
    acc: Vec<f64>,
    seen: Vec<bool>,
    touched: Vec<u32>,
}

impl<'a> QColumns<'a> {
    fn new(lap: &'a Laplacian, energy: InpaintEnergy) -> Self {
        let n = lap.stiffness.n();
        let inv_m = (energy == InpaintEnergy::Biharmonic).then(|| {
            lap.mass
                .iter()
                .map(|&m| if m > 0.0 { 1.0 / m } else { 0.0 })
                .collect()
        });
        let big = inv_m.is_some();
        QColumns {
            k: &lap.stiffness,
            inv_m,
            acc: if big { vec![0.0; n] } else { Vec::new() },
            seen: if big { vec![false; n] } else { Vec::new() },
            touched: Vec::new(),
        }
    }

    /// Calls `f(row, value)` for the structurally non-zero entries of column
    /// `j` of `Q`, in a deterministic order.
    fn column(&mut self, j: usize, mut f: impl FnMut(usize, f64)) {
        let k = self.k;
        let Some(inv_m) = &self.inv_m else {
            for (i, v) in k.col(j) {
                f(i, v);
            }
            return;
        };
        self.touched.clear();
        // Column j of Q = Σ_m K[:, m] K[m, j] / M_m.
        for (m, kmj) in k.col(j) {
            let s = kmj * inv_m[m];
            if s == 0.0 {
                continue;
            }
            for (i, kim) in k.col(m) {
                if !self.seen[i] {
                    self.seen[i] = true;
                    self.touched.push(i as u32);
                }
                self.acc[i] += kim * s;
            }
        }
        for &i in &self.touched {
            let i = i as usize;
            f(i, self.acc[i]);
            self.acc[i] = 0.0;
            self.seen[i] = false;
        }
    }
}

/// `K M⁻¹ K` on the whole mesh (tests compare [`restrict`] against it).
#[cfg(test)]
pub(crate) fn biharmonic(lap: &Laplacian) -> SymCsc {
    let n = lap.stiffness.n();
    let mut qc = QColumns::new(lap, InpaintEnergy::Biharmonic);
    let mut diag = vec![0f64; n];
    let mut off: Vec<(u32, u32, f64)> = Vec::new();
    for j in 0..n {
        qc.column(j, |i, v| {
            if i == j {
                diag[j] = v;
            } else if i > j {
                // Lower triangle only; from_entries mirrors it.
                off.push((i as u32, j as u32, v));
            }
        });
    }
    SymCsc::from_entries(n, &diag, &off)
}

/// The parts of `Q` the inpainting reads, built from the columns of the
/// unknown vertices only (the whole `Q` of a hero garment set is ~10 times
/// larger than this when most vertices match):
/// `Q_UU` (lower triangle, mirrored) and, per unknown vertex, its known
/// rows `Q_KU` for the right-hand sides.
pub(crate) struct Restricted {
    /// `Q_UU` on the unknown vertices, numbered in ascending old index.
    pub quu: SymCsc,
    /// New index to old vertex.
    pub old_of: Vec<u32>,
    /// CSR offsets of [`Restricted::coupling`] per unknown vertex.
    pub cpl_ptr: Vec<u32>,
    /// `(known vertex, Q[known, u])`.
    pub coupling: Vec<(u32, f64)>,
}

pub(crate) fn restrict(lap: &Laplacian, energy: InpaintEnergy, unknown: &[bool]) -> Restricted {
    let n = lap.stiffness.n();
    let mut new_of = vec![u32::MAX; n];
    let mut old_of = Vec::new();
    for (i, &u) in unknown.iter().enumerate() {
        if u {
            new_of[i] = old_of.len() as u32;
            old_of.push(i as u32);
        }
    }
    let m = old_of.len();
    let mut qc = QColumns::new(lap, energy);
    let mut diag = vec![0f64; m];
    let mut off: Vec<(u32, u32, f64)> = Vec::new();
    let mut cpl_ptr = Vec::with_capacity(m + 1);
    cpl_ptr.push(0u32);
    let mut coupling: Vec<(u32, f64)> = Vec::new();
    let mut col: Vec<(u32, f64)> = Vec::new();
    for (nj, &j) in old_of.iter().enumerate() {
        let j = j as usize;
        col.clear();
        qc.column(j, |i, v| col.push((i as u32, v)));
        // Known rows ascending, so the right-hand side sums run in a fixed order.
        col.sort_unstable_by_key(|e| e.0);
        for &(i, v) in &col {
            let i = i as usize;
            let ni = new_of[i];
            if ni == u32::MAX {
                coupling.push((i as u32, v));
            } else if i == j {
                diag[nj] = v;
            } else if i > j {
                off.push((ni, nj as u32, v));
            }
        }
        cpl_ptr.push(coupling.len() as u32);
    }
    drop(qc);
    drop(new_of);
    let quu = SymCsc::from_entries(m, &diag, &off);
    Restricted {
        quu,
        old_of,
        cpl_ptr,
        coupling,
    }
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
    let Restricted {
        mut quu,
        old_of,
        cpl_ptr,
        coupling,
    } = restrict(lap, energy, unknown);
    let m = old_of.len();
    if m == 0 {
        return Ok(st);
    }
    let cpl = |li: usize| &coupling[cpl_ptr[li] as usize..cpl_ptr[li + 1] as usize];

    // Joints that appear on known vertices coupled to U.
    let mut joints: Vec<u16> = Vec::new();
    for li in 0..m {
        for &(r, _) in cpl(li) {
            for i in weights.get(r as usize) {
                joints.push(i.bone);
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
        for li in 0..m {
            for &(r, qv) in cpl(li) {
                for i in weights.get(r as usize) {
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
