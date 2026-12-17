//! Sparse Cholesky for chart flattening, with one symbolic analysis shared
//! by several numeric factorizations of the same pattern.
//!
//! A chart's LSCM system (complex Hermitian, one unknown `u + i v` per
//! wedge) and its ARAP system (the real cotangent Laplacian) have the same
//! sparsity pattern: the wedge adjacency of the chart's triangles. The
//! fill-reducing ordering and the symbolic factor are computed once
//! ([`Chol::analyse`]) and reused for both numeric factors
//! ([`Chol::factor`]), with faer's sparse LLᵀ / LLᴴ.
//!
//! Small systems (at most [`DENSE_MAX`] unknowns: most charts of a
//! many-part model) skip the ordering and the symbolic analysis and are
//! factored densely in plain scalar code (the same on every target).

use faer::dyn_stack::{MemBuffer, MemStack};
use faer::linalg::cholesky::llt::factor::LltRegularization;
use faer::mat::MatMut;
use faer::sparse::linalg::cholesky::{
    factorize_symbolic_cholesky, CholeskySymbolicParams, LltRef, SymbolicCholesky,
    SymmetricOrdering,
};
use faer::sparse::linalg::SupernodalThreshold;
use faer::sparse::{SparseColMatRef, SymbolicSparseColMatRef};
use faer::traits::ComplexField;
use faer::{Conj, Par, Side, Spec};

/// Systems with at most this many unknowns are factored densely: for them
/// the fill-reducing ordering and the symbolic analysis cost more than the
/// whole dense factorization.
const DENSE_MAX: usize = 32;

/// Tests only: let faer choose the supernodal path (its AUTO threshold), to
/// time what forcing the simplicial path costs.
#[cfg(test)]
pub(crate) static AUTO_SUPERNODAL: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// Tests only: symbolic factors that took the supernodal path.
#[cfg(test)]
pub(crate) static SUPERNODAL_USED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Always the simplicial factor: faer's supernodal path uses dense kernels
/// chosen by CPU features (AVX-512 / AVX2+FMA / scalar), so its last bits
/// differ between x86 and wasm32, and its AUTO threshold picks it for the
/// largest charts.
fn threshold() -> SupernodalThreshold {
    #[cfg(test)]
    if AUTO_SUPERNODAL.load(std::sync::atomic::Ordering::Relaxed) {
        return SupernodalThreshold::AUTO;
    }
    SupernodalThreshold::FORCE_SIMPLICIAL
}

/// The symbolic Cholesky factor of a symmetric pattern (lower triangle, CSC,
/// sorted rows, diagonal present in every column); `None` for a dense
/// system (at most [`DENSE_MAX`] unknowns).
pub(crate) struct Chol {
    n: usize,
    col_ptr: Vec<u32>,
    row_idx: Vec<u32>,
    sym: Option<SymbolicCholesky<u32>>,
}

/// The scalar arithmetic of the dense path (real and complex Hermitian).
pub(crate) trait Scalar: ComplexField + Copy {
    fn re(self) -> f64;
    fn abs2(self) -> f64;
    fn conj_(self) -> Self;
    fn mul_(self, o: Self) -> Self;
    fn sub_(self, o: Self) -> Self;
    fn scale_(self, f: f64) -> Self;
    fn zero_() -> Self;
    fn from_re(x: f64) -> Self;
}

impl Scalar for f64 {
    fn re(self) -> f64 {
        self
    }
    fn abs2(self) -> f64 {
        self * self
    }
    fn conj_(self) -> Self {
        self
    }
    fn mul_(self, o: Self) -> Self {
        self * o
    }
    fn sub_(self, o: Self) -> Self {
        self - o
    }
    fn scale_(self, f: f64) -> Self {
        self * f
    }
    fn zero_() -> Self {
        0.0
    }
    fn from_re(x: f64) -> Self {
        x
    }
}

impl Scalar for faer::c64 {
    fn re(self) -> f64 {
        self.re
    }
    fn abs2(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
    fn conj_(self) -> Self {
        faer::c64::new(self.re, -self.im)
    }
    fn mul_(self, o: Self) -> Self {
        faer::c64::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
    fn sub_(self, o: Self) -> Self {
        faer::c64::new(self.re - o.re, self.im - o.im)
    }
    fn scale_(self, f: f64) -> Self {
        faer::c64::new(self.re * f, self.im * f)
    }
    fn zero_() -> Self {
        faer::c64::new(0.0, 0.0)
    }
    fn from_re(x: f64) -> Self {
        faer::c64::new(x, 0.0)
    }
}

/// A numeric factor of a [`Chol`] pattern.
pub(crate) struct Factor<'c, T> {
    chol: &'c Chol,
    l: Vec<T>,
}

impl Chol {
    /// Builds the lower triangular pattern of `n` unknowns from the
    /// off-diagonal pairs `(i, j)` (either order; repeats allowed) and
    /// analyses it (AMD ordering).
    pub fn analyse(n: usize, pairs: &[(u32, u32)]) -> Option<Chol> {
        Self::analyse_as(n, pairs, n <= DENSE_MAX)
    }

    /// [`Chol::analyse`], dense or sparse as asked.
    fn analyse_as(n: usize, pairs: &[(u32, u32)], dense: bool) -> Option<Chol> {
        let mut count = vec![1u32; n];
        for &(i, j) in pairs {
            if i != j {
                count[i.min(j) as usize] += 1;
            }
        }
        let mut col_ptr = vec![0u32; n + 1];
        for c in 0..n {
            col_ptr[c + 1] = col_ptr[c] + count[c];
        }
        let mut row_idx = vec![0u32; col_ptr[n] as usize];
        let mut fill = count;
        fill.copy_from_slice(&col_ptr[..n]);
        for c in 0..n {
            row_idx[fill[c] as usize] = c as u32;
            fill[c] += 1;
        }
        for &(i, j) in pairs {
            if i != j {
                let next = &mut fill[i.min(j) as usize];
                row_idx[*next as usize] = i.max(j);
                *next += 1;
            }
        }
        // Sort and dedup each column in place, compacting.
        let mut w = 0usize;
        drop(fill);
        for c in 0..n {
            let (s, e) = (col_ptr[c] as usize, col_ptr[c + 1] as usize);
            row_idx[s..e].sort_unstable();
            let start = w;
            for p in s..e {
                let r = row_idx[p];
                if w == start || row_idx[w - 1] != r {
                    row_idx[w] = r;
                    w += 1;
                }
            }
            col_ptr[c] = start as u32;
        }
        col_ptr[n] = w as u32;
        row_idx.truncate(w);
        if dense {
            return Some(Chol {
                n,
                col_ptr,
                row_idx,
                sym: None,
            });
        }
        let view = SymbolicSparseColMatRef::new_checked(n, n, &col_ptr, None, &row_idx);
        let sym = factorize_symbolic_cholesky(
            view,
            Side::Lower,
            SymmetricOrdering::Amd,
            CholeskySymbolicParams {
                supernodal_flop_ratio_threshold: threshold(),
                ..Default::default()
            },
        )
        .ok()?;
        #[cfg(test)]
        if let faer::sparse::linalg::cholesky::SymbolicCholeskyRaw::Supernodal(_) = sym.raw() {
            SUPERNODAL_USED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Some(Chol {
            n,
            col_ptr,
            row_idx,
            sym: Some(sym),
        })
    }

    /// Number of unknowns.
    pub fn n(&self) -> usize {
        self.n
    }

    /// Number of stored entries (lower triangle).
    pub fn nnz(&self) -> usize {
        self.row_idx.len()
    }

    /// The sorted lower triangle starts each column with its diagonal.
    #[inline]
    pub fn diagonal(&self, col: usize) -> usize {
        self.col_ptr[col] as usize
    }

    /// Position of entry `(row, col)` in the value array. The entry must be
    /// in the pattern.
    #[inline]
    pub fn at(&self, row: u32, col: u32) -> usize {
        let (s, e) = (
            self.col_ptr[col as usize] as usize,
            self.col_ptr[col as usize + 1] as usize,
        );
        // The diagonal is always first. Most mesh columns have only
        // a few remaining neighbours, but poles can have thousands.
        if row == col {
            return s;
        }
        let rows = &self.row_idx[s + 1..e];
        let offset = if rows.len() <= 8 {
            rows.iter().position(|&r| r == row)
        } else {
            rows.binary_search(&row).ok()
        };
        s + 1 + offset.expect("entry in the pattern")
    }

    /// Numeric factorization of the matrix with these values (one per
    /// stored entry; only the lower triangle is read, and for a complex
    /// Hermitian matrix entry `(i, j)`, `i > j`, holds `A[i][j]`).
    pub fn factor<T: Scalar>(&self, values: &[T]) -> Option<Factor<'_, T>> {
        assert_eq!(values.len(), self.row_idx.len());
        let Some(sym) = &self.sym else {
            return self.factor_dense(values);
        };
        let view = SymbolicSparseColMatRef::new_checked(
            self.n,
            self.n,
            &self.col_ptr,
            None,
            &self.row_idx,
        );
        let a = SparseColMatRef::new(view, values);
        let mut l = vec![T::zero_impl(); sym.len_val()];
        let req = sym.factorize_numeric_llt_scratch::<T>(Par::Seq, Default::default());
        let mut mem = MemBuffer::try_new(req).ok()?;
        sym.factorize_numeric_llt(
            &mut l,
            a,
            Side::Lower,
            LltRegularization::default(),
            Par::Seq,
            MemStack::new(&mut mem),
            Spec::default(),
        )
        .ok()?;
        Some(Factor { chol: self, l })
    }

    /// Dense LLᴴ of a small system: `l` is the row-major `n × n` lower
    /// factor. Fails (like the sparse factorization without
    /// regularization) on a pivot that is not positive and finite.
    fn factor_dense<T: Scalar>(&self, values: &[T]) -> Option<Factor<'_, T>> {
        let n = self.n;
        let mut l = vec![T::zero_(); n * n];
        for c in 0..n {
            for p in self.col_ptr[c] as usize..self.col_ptr[c + 1] as usize {
                let r = self.row_idx[p] as usize;
                if r >= c {
                    l[r * n + c] = values[p];
                }
            }
        }
        for j in 0..n {
            let mut d = l[j * n + j].re();
            for k in 0..j {
                d -= l[j * n + k].abs2();
            }
            // (Also rejects NaN.)
            if !(d > 0.0 && d.is_finite()) {
                return None;
            }
            let djj = d.sqrt();
            let inv = 1.0 / djj;
            l[j * n + j] = T::from_re(djj);
            for i in j + 1..n {
                let mut s = l[i * n + j];
                for k in 0..j {
                    s = s.sub_(l[i * n + k].mul_(l[j * n + k].conj_()));
                }
                l[i * n + j] = s.scale_(inv);
            }
        }
        Some(Factor { chol: self, l })
    }
}

impl<T: Scalar> Factor<'_, T> {
    /// Number of unknowns.
    pub fn n(&self) -> usize {
        self.chol.n
    }

    /// Scratch for [`Factor::solve_with`] with `ncols` right-hand sides.
    pub fn scratch(&self, ncols: usize) -> MemBuffer {
        match &self.chol.sym {
            Some(sym) => MemBuffer::new(sym.solve_in_place_scratch::<T>(ncols, Par::Seq)),
            None => MemBuffer::new(faer::dyn_stack::StackReq::EMPTY),
        }
    }

    /// Overwrites the column-major `n × ncols` right-hand sides with the
    /// solutions.
    pub fn solve(&self, rhs: &mut [T], ncols: usize) {
        let mut mem = self.scratch(ncols);
        self.solve_with(rhs, ncols, &mut mem);
    }

    /// [`Factor::solve`] with caller-owned scratch from [`Factor::scratch`].
    pub fn solve_with(&self, rhs: &mut [T], ncols: usize, mem: &mut MemBuffer) {
        let n = self.chol.n;
        assert_eq!(rhs.len(), n * ncols);
        let Some(sym) = &self.chol.sym else {
            let l = &self.l;
            for col in rhs.chunks_mut(n.max(1)) {
                // L y = b, then Lᴴ x = y.
                for i in 0..n {
                    let mut s = col[i];
                    for k in 0..i {
                        s = s.sub_(l[i * n + k].mul_(col[k]));
                    }
                    col[i] = s.scale_(1.0 / l[i * n + i].re());
                }
                for i in (0..n).rev() {
                    let mut s = col[i];
                    for k in i + 1..n {
                        s = s.sub_(l[k * n + i].conj_().mul_(col[k]));
                    }
                    col[i] = s.scale_(1.0 / l[i * n + i].re());
                }
            }
            return;
        };
        let m = MatMut::from_column_major_slice_mut(rhs, n, ncols);
        LltRef::new(sym, &self.l).solve_in_place_with_conj(
            Conj::No,
            m,
            Par::Seq,
            MemStack::new(mem),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lower_pattern_coalesces_reversed_edges() {
        let mut pairs = vec![(0, 0), (3, 1), (1, 3)];
        for i in (1..40).rev() {
            pairs.extend([(i, 0), (0, i)]);
        }
        let chol = Chol::analyse(40, &pairs).unwrap();
        assert_eq!(chol.nnz(), 40 + 39 + 1);
        for i in 0..40 {
            assert_eq!(chol.at(i, 0), i as usize);
            assert_eq!(chol.at(i, i), chol.col_ptr[i as usize] as usize);
        }
        assert_eq!(chol.at(3, 1), 41);
    }

    /// A grid Laplacian plus a diagonal shift (SPD), real and complex
    /// Hermitian: the dense and the sparse paths solve it alike.
    #[test]
    fn dense_and_sparse_paths_agree() {
        for side in [3usize, 5, 7] {
            let n = side * side;
            let mut pairs = Vec::new();
            for y in 0..side {
                for x in 0..side {
                    let i = (y * side + x) as u32;
                    if x + 1 < side {
                        pairs.push((i, i + 1));
                    }
                    if y + 1 < side {
                        pairs.push((i, i + side as u32));
                        if x + 1 < side {
                            pairs.push((i + 1, i + side as u32));
                        }
                    }
                }
            }
            let d = Chol::analyse_as(n, &pairs, true).unwrap();
            let s = Chol::analyse_as(n, &pairs, false).unwrap();
            assert_eq!(s.nnz(), n + pairs.len());
            assert!(d.sym.is_none() && s.sym.is_some());
            // Values: -1 (or -1 + 0.3i below the diagonal) off the
            // diagonal, degree + 1 on it.
            let fill = |c: &Chol, im: f64| -> Vec<faer::c64> {
                let mut v = vec![faer::c64::new(0.0, 0.0); c.nnz()];
                let mut degree = vec![0; n];
                for &(a, b) in &pairs {
                    degree[a as usize] += 1;
                    degree[b as usize] += 1;
                }
                for col in 0..n {
                    for p in c.col_ptr[col] as usize..c.col_ptr[col + 1] as usize {
                        let r = c.row_idx[p] as usize;
                        v[p] = if r == col {
                            faer::c64::new(degree[col] as f64 + 1.0, 0.0)
                        } else {
                            faer::c64::new(-1.0, im)
                        };
                    }
                }
                v
            };
            for im in [0.0, 0.3] {
                let rhs: Vec<faer::c64> = (0..2 * n)
                    .map(|i| faer::c64::new((i % 7) as f64 - 3.0, (i % 3) as f64))
                    .collect();
                let (mut a, mut b) = (rhs.clone(), rhs.clone());
                d.factor(&fill(&d, im)).unwrap().solve(&mut a, 2);
                s.factor(&fill(&s, im)).unwrap().solve(&mut b, 2);
                for (x, y) in a.iter().zip(&b) {
                    assert!((x.re - y.re).abs() < 1e-9 && (x.im - y.im).abs() < 1e-9);
                }
                // Real too.
                let re = |v: Vec<faer::c64>| v.iter().map(|z| z.re).collect::<Vec<f64>>();
                let (mut a, mut b) = (re(rhs.clone()), re(rhs.clone()));
                d.factor(&re(fill(&d, 0.0))).unwrap().solve(&mut a, 2);
                s.factor(&re(fill(&s, 0.0))).unwrap().solve(&mut b, 2);
                for (x, y) in a.iter().zip(&b) {
                    assert!((x - y).abs() < 1e-9);
                }
            }
            // Not positive definite: both fail.
            let mut bad = fill(&d, 0.0);
            bad[0] = faer::c64::new(-1.0, 0.0);
            assert!(d.factor(&bad).is_none());
        }
    }
}
