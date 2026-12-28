//! Sparse symmetric positive definite solvers (design §3.4).
//!
//! [`SpdSolver`] is the one interface the weights code uses, so that faer's
//! API (which changes between minor versions) stays in this file.
//!
//! - [`FaerLlt`]: sparse Cholesky `A = L·Lᵀ` from faer, with faer's AMD
//!   fill-reducing ordering, simplicial everywhere in this crate. Factor once,
//!   then solve many right-hand sides (one per bone) cheaply.
//! - [`Pcg`]: conjugate gradients with an IC(0) or Jacobi preconditioner.
//!   Memory is a few vectors plus a copy of `A`, so it is the fallback when
//!   the Cholesky factor would exceed `max_factor_bytes`. Each right-hand side
//!   costs a full iteration run, so it is much slower for many bones.
//! - [`Solver`] picks between them from a symbolic analysis.
//!
//! Right-hand sides are column-major `n × ncols` slices. They are processed in
//! fixed batches of [`RHS_BATCH`] columns, so scratch memory stays bounded and
//! results are bitwise identical with and without the `rayon` feature (with
//! `rayon`, batches run in parallel; faer itself always runs sequentially).

use super::sparse::SymCsc;
use crate::sparse_chol::{FactorError, Simplicial};
use faer::linalg::cholesky::llt::factor::LltError;
use faer::mat::MatMut;
use faer::sparse::{SparseColMatRef, SymbolicSparseColMatRef};
use std::fmt;

/// Right-hand sides are solved in batches of this many columns.
pub const RHS_BATCH: usize = 16;

/// Solver failures.
#[derive(Clone, Debug, PartialEq)]
pub enum SolverError {
    /// The matrix is not numerically positive definite (pivot `index` failed).
    NotPositiveDefinite {
        /// Pivot (in the permuted order) where the factorization failed.
        index: usize,
    },
    /// An allocation inside the factorization failed.
    OutOfMemory,
    /// The matrix structure is invalid for faer (should not happen with [`SymCsc`]).
    BadStructure,
}

impl fmt::Display for SolverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SolverError::NotPositiveDefinite { index } => {
                write!(f, "matrix is not positive definite (pivot {index})")
            }
            SolverError::OutOfMemory => write!(f, "out of memory in the factorization"),
            SolverError::BadStructure => write!(f, "invalid sparse structure"),
        }
    }
}

impl std::error::Error for SolverError {}

/// A factored (or prepared) SPD system that solves `A x = b` for many `b`.
pub trait SpdSolver {
    /// Prepares the solver for `a` (symmetric positive definite).
    fn factor(a: &SymCsc) -> Result<Self, SolverError>
    where
        Self: Sized;
    /// Dimension of the system.
    fn n(&self) -> usize;
    /// Overwrites the column-major `n × ncols` right-hand sides with solutions.
    fn solve_in_place(&self, rhs: &mut [f64], ncols: usize);
    /// Heap bytes held by the prepared solver (factor or preconditioner).
    fn memory_bytes(&self) -> usize;
}

fn symbolic_view(a: &SymCsc) -> Result<SymbolicSparseColMatRef<'_, u32>, SolverError> {
    // SymCsc guarantees sorted, in-range, duplicate-free columns, which is
    // what `new_checked` asserts.
    Ok(SymbolicSparseColMatRef::new_checked(
        a.n(),
        a.n(),
        a.col_ptr(),
        None,
        a.row_idx(),
    ))
}

/// Symbolic Cholesky analysis: ordering and factor structure, no values.
/// Use it to know the factor size before committing memory to it.
pub struct LltAnalysis {
    symbolic: Symbolic,
}

/// The analysis in use. The program only makes `Simplicial`; faer's own
/// choice sits behind a trait object that [`LltAnalysis::new`] alone makes,
/// so a program that does not call it does not carry the supernodal path
/// (about 3 MB of dense kernels).
enum Symbolic {
    Simplicial(Simplicial),
    Auto(Box<dyn auto::Analysis>),
}

impl Symbolic {
    fn n(&self) -> usize {
        match self {
            Symbolic::Simplicial(s) => s.n(),
            Symbolic::Auto(s) => s.n(),
        }
    }

    fn len_val(&self) -> usize {
        match self {
            Symbolic::Simplicial(s) => s.len_val(),
            Symbolic::Auto(s) => s.len_val(),
        }
    }

    /// The fill-reducing permutation and its inverse.
    fn perm(&self) -> (&[u32], &[u32]) {
        match self {
            Symbolic::Simplicial(s) => s.perm(),
            Symbolic::Auto(s) => s.perm(),
        }
    }

    fn is_supernodal(&self) -> bool {
        match self {
            Symbolic::Simplicial(_) => false,
            Symbolic::Auto(s) => s.is_supernodal(),
        }
    }
}

/// faer's own choice between the simplicial and the supernodal path.
mod auto {
    use super::*;
    use faer::dyn_stack::{MemBuffer, MemStack};
    use faer::linalg::cholesky::llt::factor::LltRegularization;
    use faer::sparse::linalg::cholesky::simplicial::SimplicialLltRef;
    use faer::sparse::linalg::cholesky::supernodal::SupernodalLltRef;
    use faer::sparse::linalg::cholesky::{
        factorize_symbolic_cholesky, CholeskySymbolicParams, SymbolicCholesky, SymbolicCholeskyRaw,
        SymmetricOrdering,
    };
    use faer::{Conj, Par, Side, Spec};
    use std::panic::{RefUnwindSafe, UnwindSafe};

    pub(super) trait Analysis: Send + Sync + UnwindSafe + RefUnwindSafe {
        fn n(&self) -> usize;
        fn len_val(&self) -> usize;
        fn perm(&self) -> (&[u32], &[u32]);
        fn is_supernodal(&self) -> bool;
        fn factor_scratch_bytes(&self) -> usize;
        fn factor(
            &self,
            l: &mut [f64],
            a: SparseColMatRef<'_, u32, f64>,
        ) -> Result<(), FactorError>;
        fn solve_permuted(&self, l: &[f64], rhs: MatMut<'_, f64>);
    }

    pub(super) fn analyse(
        a: SymbolicSparseColMatRef<'_, u32>,
    ) -> Result<Box<dyn Analysis>, SolverError> {
        let symbolic = factorize_symbolic_cholesky(
            a,
            Side::Lower,
            SymmetricOrdering::Amd,
            CholeskySymbolicParams::default(),
        )
        .map_err(|_| SolverError::OutOfMemory)?;
        Ok(Box::new(symbolic))
    }

    impl Analysis for SymbolicCholesky<u32> {
        fn n(&self) -> usize {
            self.nrows()
        }

        fn len_val(&self) -> usize {
            self.len_val()
        }

        fn perm(&self) -> (&[u32], &[u32]) {
            self.perm().expect("ordered with AMD").arrays()
        }

        fn is_supernodal(&self) -> bool {
            matches!(self.raw(), SymbolicCholeskyRaw::Supernodal(_))
        }

        fn factor_scratch_bytes(&self) -> usize {
            self.factorize_numeric_llt_scratch::<f64>(Par::Seq, Default::default())
                .size_bytes()
        }

        fn factor(
            &self,
            l: &mut [f64],
            a: SparseColMatRef<'_, u32, f64>,
        ) -> Result<(), FactorError> {
            let req = self.factorize_numeric_llt_scratch::<f64>(Par::Seq, Default::default());
            let mut mem = MemBuffer::try_new(req).map_err(|_| FactorError::Memory)?;
            self.factorize_numeric_llt(
                l,
                a,
                Side::Lower,
                LltRegularization::default(),
                Par::Seq,
                MemStack::new(&mut mem),
                Spec::default(),
            )
            .map_err(FactorError::Llt)?;
            Ok(())
        }

        fn solve_permuted(&self, l: &[f64], rhs: MatMut<'_, f64>) {
            let k = rhs.ncols();
            match self.raw() {
                SymbolicCholeskyRaw::Simplicial(sym) => {
                    let mut mem = MemBuffer::new(sym.solve_in_place_scratch::<f64>(k));
                    let stack = MemStack::new(&mut mem);
                    SimplicialLltRef::new(sym, l).solve_in_place_with_conj(
                        Conj::No,
                        rhs,
                        Par::Seq,
                        stack,
                    );
                }
                SymbolicCholeskyRaw::Supernodal(sym) => {
                    let mut mem = MemBuffer::new(sym.solve_in_place_scratch::<f64>(k, Par::Seq));
                    let stack = MemStack::new(&mut mem);
                    SupernodalLltRef::new(sym, l).solve_in_place_with_conj(
                        Conj::No,
                        rhs,
                        Par::Seq,
                        stack,
                    );
                }
            }
        }
    }
}

impl LltAnalysis {
    /// Computes the AMD ordering and the symbolic factor of `a`, with
    /// faer's own simplicial/supernodal choice.
    pub fn new(a: &SymCsc) -> Result<Self, SolverError> {
        let symbolic = Symbolic::Auto(auto::analyse(symbolic_view(a)?)?);
        Ok(LltAnalysis { symbolic })
    }

    /// As [`LltAnalysis::new`], always simplicial. The simplicial factor and
    /// its triangular solves are plain scalar loops (one multiply, one
    /// subtract, never fused), so the result has the same bits on every
    /// target and SIMD level. The supernodal path runs faer's dense SIMD
    /// kernels, which fuse multiply-adds where the target has FMA
    /// (aarch64, x86-64 with FMA) and not on wasm32: the last bits would
    /// differ between targets (design §13). On our character test bodies (up to 18.6k
    /// vertices) faer picks simplicial anyway.
    pub fn portable(a: &SymCsc) -> Result<Self, SolverError> {
        let symbolic =
            Simplicial::analyse(symbolic_view(a)?).map_err(|_| SolverError::OutOfMemory)?;
        Ok(LltAnalysis {
            symbolic: Symbolic::Simplicial(symbolic),
        })
    }

    /// Bytes of the numeric factor values (`f64` entries of `L`).
    pub fn factor_value_bytes(&self) -> usize {
        self.symbolic.len_val() * 8
    }

    /// Scratch bytes the numeric factorization needs on top of the factor.
    pub fn factor_scratch_bytes(&self) -> usize {
        match &self.symbolic {
            Symbolic::Simplicial(s) => s.factor_scratch::<f64>().size_bytes(),
            Symbolic::Auto(s) => s.factor_scratch_bytes(),
        }
    }

    /// Estimated peak bytes of factoring: values plus scratch.
    pub fn peak_factor_bytes(&self) -> usize {
        self.factor_value_bytes() + self.factor_scratch_bytes()
    }

    /// True if faer chose the supernodal (dense block) factorization.
    pub fn is_supernodal(&self) -> bool {
        self.symbolic.is_supernodal()
    }

    /// Numeric factorization of `a`, which must have the analysed pattern.
    pub fn factor(self, a: &SymCsc) -> Result<FaerLlt, SolverError> {
        let view = symbolic_view(a)?;
        let mat = SparseColMatRef::new(view, a.values());
        let mut values = Vec::new();
        values
            .try_reserve_exact(self.symbolic.len_val())
            .map_err(|_| SolverError::OutOfMemory)?;
        values.resize(self.symbolic.len_val(), 0.0);
        match &self.symbolic {
            Symbolic::Simplicial(s) => s.factor(&mut values, mat),
            Symbolic::Auto(s) => s.factor(&mut values, mat),
        }
        .map_err(|e| match e {
            FactorError::Llt(LltError::NonPositivePivot { index }) => {
                SolverError::NotPositiveDefinite { index }
            }
            FactorError::Memory => SolverError::OutOfMemory,
        })?;
        Ok(FaerLlt {
            symbolic: self.symbolic,
            values,
        })
    }
}

/// Sparse Cholesky factor from faer (AMD ordering, `f64`).
pub struct FaerLlt {
    symbolic: Symbolic,
    values: Vec<f64>,
}

impl FaerLlt {
    /// Solves one batch. faer's `LltRef::solve_in_place` copies the whole
    /// batch into an `n × k` temporary to apply the fill-reducing permutation;
    /// here each column is permuted in place through one `n`-vector instead,
    /// and the inner (unpermuted) triangular solves run on the batch directly.
    /// That halves the solve's peak memory.
    fn solve_batch(&self, rhs: &mut [f64], ncols: usize, tmp: &mut Vec<f64>) {
        let n = self.symbolic.n();
        let (fwd, inv) = self.symbolic.perm();
        tmp.resize(n, 0.0);
        for col in rhs.chunks_exact_mut(n) {
            for (i, &f) in fwd.iter().enumerate() {
                tmp[i] = col[f as usize];
            }
            col.copy_from_slice(tmp);
        }
        let m = MatMut::from_column_major_slice_mut(rhs, n, ncols);
        match &self.symbolic {
            Symbolic::Simplicial(s) => s.solve_permuted(&self.values, m),
            Symbolic::Auto(s) => s.solve_permuted(&self.values, m),
        }
        for col in rhs.chunks_exact_mut(n) {
            for (i, &v) in inv.iter().enumerate() {
                tmp[i] = col[v as usize];
            }
            col.copy_from_slice(tmp);
        }
    }
}

impl SpdSolver for FaerLlt {
    fn factor(a: &SymCsc) -> Result<Self, SolverError> {
        LltAnalysis::new(a)?.factor(a)
    }

    fn n(&self) -> usize {
        self.symbolic.n()
    }

    fn solve_in_place(&self, rhs: &mut [f64], ncols: usize) {
        let n = self.n();
        assert_eq!(rhs.len(), n * ncols, "rhs must be n × ncols");
        if n == 0 || ncols == 0 {
            return;
        }
        for_each_batch(rhs, n, |chunk, k, scratch: &mut Option<Vec<f64>>| {
            self.solve_batch(chunk, k, scratch.get_or_insert_with(Vec::new));
        });
    }

    fn memory_bytes(&self) -> usize {
        let n = self.symbolic.n();
        // Values, plus the index arrays: one row index per value for the
        // simplicial structure, a few per supernode (bounded by n) otherwise,
        // plus the permutation.
        let idx = if self.symbolic.is_supernodal() {
            n * 16
        } else {
            self.values.len() * 4 + (n + 1) * 4
        };
        self.values.len() * 8 + idx + 2 * n * 4
    }
}

/// Runs `f(batch, ncols, scratch)` over fixed [`RHS_BATCH`]-column batches,
/// in parallel with `rayon`. `scratch` is per worker and starts as `None`.
fn for_each_batch<S: Send>(
    rhs: &mut [f64],
    n: usize,
    f: impl Fn(&mut [f64], usize, &mut Option<S>) + Sync + Send,
) {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        rhs.par_chunks_mut(n * RHS_BATCH)
            .for_each_init(|| None, |s, chunk| f(chunk, chunk.len() / n, s));
    }
    #[cfg(not(feature = "rayon"))]
    {
        let mut s = None;
        for chunk in rhs.chunks_mut(n * RHS_BATCH) {
            f(chunk, chunk.len() / n, &mut s);
        }
    }
}

/// Preconditioner for [`Pcg`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preconditioner {
    /// Inverse diagonal.
    Jacobi,
    /// Incomplete Cholesky with zero fill (falls back to Jacobi if it breaks down).
    Ic0,
}

/// Options for [`Pcg`].
#[derive(Clone, Copy, Debug)]
pub struct PcgOptions {
    /// Preconditioner (default IC(0)).
    pub preconditioner: Preconditioner,
    /// Stop when `‖b − A x‖ ≤ rel_tol · ‖b‖` (default `1e-8`).
    pub rel_tol: f64,
    /// Iteration cap per right-hand side; 0 = `max(200, n)`.
    pub max_iter: usize,
}

impl Default for PcgOptions {
    fn default() -> Self {
        PcgOptions {
            preconditioner: Preconditioner::Ic0,
            rel_tol: 1e-8,
            max_iter: 0,
        }
    }
}

enum Pre {
    Jacobi(Vec<f64>),
    /// Lower factor by rows: row i holds `(k, L_ik)` for k ≤ i, diagonal last.
    Ic0 {
        ptr: Vec<u32>,
        col: Vec<u32>,
        val: Vec<f64>,
    },
}

/// Outcome of one PCG right-hand side.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PcgStats {
    /// Iterations used.
    pub iterations: usize,
    /// Final relative residual `‖b − A x‖ / ‖b‖`.
    pub rel_residual: f64,
    /// True if the tolerance was met.
    pub converged: bool,
}

/// Preconditioned conjugate gradients.
pub struct Pcg {
    a: SymCsc,
    pre: Pre,
    opts: PcgOptions,
}

impl Pcg {
    /// Prepares PCG for `a` with the given options.
    pub fn new(a: &SymCsc, opts: PcgOptions) -> Pcg {
        let pre = match opts.preconditioner {
            Preconditioner::Ic0 => ic0(a).unwrap_or_else(|| jacobi(a)),
            Preconditioner::Jacobi => jacobi(a),
        };
        Pcg {
            a: a.clone(),
            pre,
            opts,
        }
    }

    /// The preconditioner in use (IC(0) may have fallen back to Jacobi).
    pub fn preconditioner(&self) -> Preconditioner {
        match self.pre {
            Pre::Jacobi(_) => Preconditioner::Jacobi,
            Pre::Ic0 { .. } => Preconditioner::Ic0,
        }
    }

    fn apply_pre(&self, r: &[f64], z: &mut [f64]) {
        match &self.pre {
            Pre::Jacobi(d) => {
                for i in 0..r.len() {
                    z[i] = r[i] * d[i];
                }
            }
            Pre::Ic0 { ptr, col, val } => {
                let n = r.len();
                // L y = r (forward), then Lᵀ z = y (backward, column sweep).
                for i in 0..n {
                    let (s, e) = (ptr[i] as usize, ptr[i + 1] as usize);
                    let mut acc = r[i];
                    for p in s..e - 1 {
                        acc -= val[p] * z[col[p] as usize];
                    }
                    z[i] = acc / val[e - 1];
                }
                for i in (0..n).rev() {
                    let (s, e) = (ptr[i] as usize, ptr[i + 1] as usize);
                    let zi = z[i] / val[e - 1];
                    z[i] = zi;
                    for p in s..e - 1 {
                        z[col[p] as usize] -= val[p] * zi;
                    }
                }
            }
        }
    }

    /// Solves one right-hand side in place (`x0 = 0`) and reports convergence.
    pub fn solve_one(&self, b: &mut [f64]) -> PcgStats {
        let n = self.a.n();
        let bnorm = b.iter().map(|x| x * x).sum::<f64>().sqrt();
        if bnorm == 0.0 {
            return PcgStats {
                converged: true,
                ..Default::default()
            };
        }
        let max_iter = if self.opts.max_iter == 0 {
            n.max(200)
        } else {
            self.opts.max_iter
        };
        let mut r = b.to_vec();
        let x = b;
        x.fill(0.0);
        let mut z = vec![0.0; n];
        let mut ap = vec![0.0; n];
        self.apply_pre(&r, &mut z);
        let mut p = z.clone();
        let mut rz: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
        let tol = self.opts.rel_tol * bnorm;
        let mut stats = PcgStats::default();
        let mut rnorm = bnorm;
        for it in 1..=max_iter {
            self.a.mul_vec(&p, &mut ap);
            let pap: f64 = p.iter().zip(&ap).map(|(a, b)| a * b).sum();
            if pap <= 0.0 || !pap.is_finite() {
                break;
            }
            let alpha = rz / pap;
            let mut rr = 0.0;
            for i in 0..n {
                x[i] += alpha * p[i];
                r[i] -= alpha * ap[i];
                rr += r[i] * r[i];
            }
            rnorm = rr.sqrt();
            stats.iterations = it;
            if rnorm <= tol {
                stats.converged = true;
                break;
            }
            self.apply_pre(&r, &mut z);
            let rz_new: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
            let beta = rz_new / rz;
            rz = rz_new;
            for i in 0..n {
                p[i] = z[i] + beta * p[i];
            }
        }
        stats.rel_residual = rnorm / bnorm;
        stats
    }

    /// Solves `ncols` right-hand sides and returns the worst column's stats
    /// (most iterations; largest residual).
    pub fn solve_in_place_stats(&self, rhs: &mut [f64], ncols: usize) -> PcgStats {
        let n = self.a.n();
        assert_eq!(rhs.len(), n * ncols, "rhs must be n × ncols");
        if n == 0 {
            return PcgStats {
                converged: true,
                ..Default::default()
            };
        }
        let worst = std::sync::Mutex::new(PcgStats {
            converged: true,
            ..Default::default()
        });
        for_each_batch(rhs, n, |chunk, k, _: &mut Option<()>| {
            for c in 0..k {
                let s = self.solve_one(&mut chunk[c * n..(c + 1) * n]);
                let mut w = worst.lock().unwrap_or_else(|e| e.into_inner());
                w.iterations = w.iterations.max(s.iterations);
                w.rel_residual = w.rel_residual.max(s.rel_residual);
                w.converged &= s.converged;
            }
        });
        worst.into_inner().unwrap_or_else(|e| e.into_inner())
    }
}

impl SpdSolver for Pcg {
    fn factor(a: &SymCsc) -> Result<Self, SolverError> {
        Ok(Pcg::new(a, PcgOptions::default()))
    }

    fn n(&self) -> usize {
        self.a.n()
    }

    fn solve_in_place(&self, rhs: &mut [f64], ncols: usize) {
        self.solve_in_place_stats(rhs, ncols);
    }

    fn memory_bytes(&self) -> usize {
        self.a.memory_bytes()
            + match &self.pre {
                Pre::Jacobi(d) => d.len() * 8,
                Pre::Ic0 { ptr, col, val } => ptr.len() * 4 + col.len() * 4 + val.len() * 8,
            }
    }
}

fn jacobi(a: &SymCsc) -> Pre {
    Pre::Jacobi(
        a.diagonal()
            .into_iter()
            .map(|d| if d > 0.0 { 1.0 / d } else { 1.0 })
            .collect(),
    )
}

/// IC(0) by rows. Row i of the lower triangle is column i's entries with row
/// ≤ i (symmetry). Returns `None` on breakdown even after diagonal shifts.
fn ic0(a: &SymCsc) -> Option<Pre> {
    let n = a.n();
    let mut ptr = Vec::with_capacity(n + 1);
    ptr.push(0u32);
    let mut col = Vec::new();
    let mut aval = Vec::new();
    for i in 0..n {
        for (r, v) in a.col(i) {
            if r <= i {
                col.push(r as u32);
                aval.push(v);
            }
        }
        ptr.push(col.len() as u32);
    }
    let dmax = a.diagonal().into_iter().fold(0f64, f64::max);
    let mut shift = 0.0;
    for _attempt in 0..6 {
        if let Some(val) = ic0_values(&ptr, &col, &aval, shift) {
            return Some(Pre::Ic0 { ptr, col, val });
        }
        shift = if shift == 0.0 {
            1e-6 * dmax
        } else {
            shift * 10.0
        };
    }
    None
}

fn ic0_values(ptr: &[u32], col: &[u32], aval: &[f64], shift: f64) -> Option<Vec<f64>> {
    let n = ptr.len() - 1;
    let mut val = aval.to_vec();
    for i in 0..n {
        let (s, e) = (ptr[i] as usize, ptr[i + 1] as usize);
        if e == s || col[e - 1] as usize != i {
            return None; // missing diagonal
        }
        for p in s..e - 1 {
            let k = col[p] as usize;
            // dot of row i (entries before p) with row k (off-diagonal part).
            let (ks, ke) = (ptr[k] as usize, ptr[k + 1] as usize - 1);
            let (mut a, mut b) = (s, ks);
            let mut dot = 0.0;
            while a < p && b < ke {
                let (ca, cb) = (col[a], col[b]);
                if ca == cb {
                    dot += val[a] * val[b];
                    a += 1;
                    b += 1;
                } else if ca < cb {
                    a += 1;
                } else {
                    b += 1;
                }
            }
            val[p] = (val[p] - dot) / val[ke];
        }
        let mut d = val[e - 1] + shift;
        for p in s..e - 1 {
            d -= val[p] * val[p];
        }
        if !(d > 0.0) || !d.is_finite() {
            return None;
        }
        val[e - 1] = d.sqrt();
    }
    Some(val)
}

/// Which backend [`Solver`] uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// faer sparse Cholesky.
    Llt,
    /// Preconditioned conjugate gradients.
    Pcg,
}

/// Options for [`Solver::new`].
#[derive(Clone, Copy, Debug)]
pub struct SolverOptions {
    /// Use PCG when the Cholesky factorization's estimated peak (factor values
    /// plus scratch) exceeds this many bytes. Default 48 MiB.
    pub max_factor_bytes: usize,
    /// Force a backend instead of choosing by size.
    pub force: Option<Backend>,
    /// PCG settings.
    pub pcg: PcgOptions,
}

impl Default for SolverOptions {
    fn default() -> Self {
        SolverOptions {
            max_factor_bytes: 48 << 20,
            force: None,
            pcg: PcgOptions::default(),
        }
    }
}

/// An SPD solver that chooses Cholesky or PCG by factor size.
pub enum Solver {
    /// Cholesky.
    Llt(FaerLlt),
    /// PCG.
    Pcg(Pcg),
}

impl Solver {
    /// Analyses `a` and factors it with Cholesky (always simplicial:
    /// [`LltAnalysis::portable`]) if the factor fits in
    /// `opts.max_factor_bytes`, else prepares PCG. If Cholesky reports the
    /// matrix is not positive definite, that error is returned (PCG would not
    /// converge either).
    pub fn new(a: &SymCsc, opts: &SolverOptions) -> Result<Solver, SolverError> {
        match opts.force {
            Some(Backend::Pcg) => return Ok(Solver::Pcg(Pcg::new(a, opts.pcg))),
            Some(Backend::Llt) => return Ok(Solver::Llt(LltAnalysis::portable(a)?.factor(a)?)),
            None => {}
        }
        let an = LltAnalysis::portable(a)?;
        if an.peak_factor_bytes() > opts.max_factor_bytes {
            return Ok(Solver::Pcg(Pcg::new(a, opts.pcg)));
        }
        match an.factor(a) {
            Ok(f) => Ok(Solver::Llt(f)),
            Err(SolverError::OutOfMemory) => Ok(Solver::Pcg(Pcg::new(a, opts.pcg))),
            Err(e) => Err(e),
        }
    }

    /// The backend in use.
    pub fn backend(&self) -> Backend {
        match self {
            Solver::Llt(_) => Backend::Llt,
            Solver::Pcg(_) => Backend::Pcg,
        }
    }
}

impl SpdSolver for Solver {
    fn factor(a: &SymCsc) -> Result<Self, SolverError> {
        Solver::new(a, &SolverOptions::default())
    }

    fn n(&self) -> usize {
        match self {
            Solver::Llt(s) => s.n(),
            Solver::Pcg(s) => s.n(),
        }
    }

    fn solve_in_place(&self, rhs: &mut [f64], ncols: usize) {
        match self {
            Solver::Llt(s) => s.solve_in_place(rhs, ncols),
            Solver::Pcg(s) => s.solve_in_place(rhs, ncols),
        }
    }

    fn memory_bytes(&self) -> usize {
        match self {
            Solver::Llt(s) => s.memory_bytes(),
            Solver::Pcg(s) => s.memory_bytes(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2D grid Laplacian plus a mass shift: SPD.
    fn grid(nx: usize, shift: f64) -> SymCsc {
        let n = nx * nx;
        let mut off = Vec::new();
        let mut diag = vec![shift; n];
        for y in 0..nx {
            for x in 0..nx {
                let i = (y * nx + x) as u32;
                if x + 1 < nx {
                    off.push((i, i + 1, -1.0));
                    diag[i as usize] += 1.0;
                    diag[i as usize + 1] += 1.0;
                }
                if y + 1 < nx {
                    off.push((i, i + nx as u32, -1.0));
                    diag[i as usize] += 1.0;
                    diag[i as usize + nx] += 1.0;
                }
            }
        }
        SymCsc::from_entries(n, &diag, &off)
    }

    fn residual(a: &SymCsc, x: &[f64], b: &[f64]) -> f64 {
        let mut ax = vec![0.0; a.n()];
        a.mul_vec(x, &mut ax);
        let num: f64 = ax.iter().zip(b).map(|(p, q)| (p - q) * (p - q)).sum();
        let den: f64 = b.iter().map(|q| q * q).sum();
        (num / den).sqrt()
    }

    fn rhs(n: usize, k: usize) -> Vec<f64> {
        (0..n * k)
            .map(|i| ((i * 7919) % 1013) as f64 / 1013.0 - 0.3)
            .collect()
    }

    #[test]
    fn llt_solves_many_rhs() {
        let a = grid(30, 0.01);
        let n = a.n();
        let k = 37; // not a multiple of the batch size
        let b = rhs(n, k);
        let mut x = b.clone();
        let s = FaerLlt::factor(&a).unwrap();
        s.solve_in_place(&mut x, k);
        for c in 0..k {
            let r = residual(&a, &x[c * n..(c + 1) * n], &b[c * n..(c + 1) * n]);
            assert!(r < 1e-10, "col {c}: {r}");
        }
        assert!(s.memory_bytes() > 0);
    }

    #[test]
    fn supernodal_path_solves() {
        // A 3D 7-point grid has enough fill for faer to go supernodal.
        let m = 18usize;
        let n = m * m * m;
        let id = |x: usize, y: usize, z: usize| ((z * m + y) * m + x) as u32;
        let mut off = Vec::new();
        let mut diag = vec![0.01; n];
        for z in 0..m {
            for y in 0..m {
                for x in 0..m {
                    for (dx, dy, dz) in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
                        let (a, b, c) = (x + dx, y + dy, z + dz);
                        if a < m && b < m && c < m {
                            off.push((id(x, y, z), id(a, b, c), -1.0));
                            diag[id(x, y, z) as usize] += 1.0;
                            diag[id(a, b, c) as usize] += 1.0;
                        }
                    }
                }
            }
        }
        let a = SymCsc::from_entries(n, &diag, &off);
        let an = LltAnalysis::new(&a).unwrap();
        assert!(an.is_supernodal());
        let s = an.factor(&a).unwrap();
        let b = rhs(n, 20);
        let mut x = b.clone();
        s.solve_in_place(&mut x, 20);
        for c in 0..20 {
            assert!(residual(&a, &x[c * n..(c + 1) * n], &b[c * n..(c + 1) * n]) < 1e-10);
        }
    }

    #[test]
    fn pcg_matches_llt() {
        let a = grid(25, 0.05);
        let n = a.n();
        let b = rhs(n, 3);
        let mut x1 = b.clone();
        FaerLlt::factor(&a).unwrap().solve_in_place(&mut x1, 3);
        for pre in [Preconditioner::Ic0, Preconditioner::Jacobi] {
            let p = Pcg::new(
                &a,
                PcgOptions {
                    preconditioner: pre,
                    rel_tol: 1e-12,
                    max_iter: 0,
                },
            );
            assert_eq!(p.preconditioner(), pre);
            let mut x2 = b.clone();
            let st = p.solve_in_place_stats(&mut x2, 3);
            assert!(st.converged, "{pre:?}: {st:?}");
            let err = x1
                .iter()
                .zip(&x2)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f64::max);
            assert!(err < 1e-7, "{pre:?}: {err}");
        }
    }

    #[test]
    fn ic0_beats_jacobi() {
        let a = grid(40, 1e-3);
        let b = rhs(a.n(), 1);
        let it = |pre| {
            let p = Pcg::new(
                &a,
                PcgOptions {
                    preconditioner: pre,
                    ..Default::default()
                },
            );
            p.solve_in_place_stats(&mut b.clone(), 1).iterations
        };
        assert!(it(Preconditioner::Ic0) < it(Preconditioner::Jacobi));
    }

    #[test]
    fn auto_picks_pcg_when_factor_too_big() {
        let a = grid(20, 0.1);
        let small = SolverOptions {
            max_factor_bytes: 1,
            ..Default::default()
        };
        assert_eq!(Solver::new(&a, &small).unwrap().backend(), Backend::Pcg);
        let s = Solver::new(&a, &SolverOptions::default()).unwrap();
        assert_eq!(s.backend(), Backend::Llt);
        let an = LltAnalysis::new(&a).unwrap();
        assert!(an.factor_value_bytes() > a.n() * 8);
    }

    #[test]
    fn indefinite_is_an_error() {
        let mut a = grid(5, 0.0); // singular: constants in the null space
        a.add_diag(&[-0.5; 25]);
        assert!(matches!(
            FaerLlt::factor(&a),
            Err(SolverError::NotPositiveDefinite { .. })
        ));
    }
}
