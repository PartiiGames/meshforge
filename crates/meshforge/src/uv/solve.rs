//! Sparse Cholesky for chart flattening, with one symbolic analysis shared
//! by several numeric factorizations of the same pattern.
//!
//! A chart's LSCM system (complex Hermitian, one unknown `u + i v` per
//! wedge) and its ARAP system (the real cotangent Laplacian) have the same
//! sparsity pattern: the wedge adjacency of the chart's triangles. The
//! fill-reducing ordering and the symbolic factor are computed once
//! ([`Chol::analyse`]) and reused for both numeric factors
//! ([`Chol::factor`]), with faer's sparse LLᵀ / LLᴴ.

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

/// The symbolic Cholesky factor of a symmetric pattern (full pattern, CSC,
/// sorted rows, diagonal present in every column).
pub(crate) struct Chol {
    n: usize,
    col_ptr: Vec<u32>,
    row_idx: Vec<u32>,
    sym: SymbolicCholesky<u32>,
}

/// A numeric factor of a [`Chol`] pattern.
pub(crate) struct Factor<'c, T> {
    chol: &'c Chol,
    l: Vec<T>,
}

impl Chol {
    /// Builds the full symmetric pattern of `n` unknowns from the
    /// off-diagonal pairs `(i, j)` (either order; repeats allowed) and
    /// analyses it (AMD ordering).
    pub fn analyse(n: usize, pairs: &[(u32, u32)]) -> Option<Chol> {
        let mut count = vec![1u32; n];
        for &(i, j) in pairs {
            if i != j {
                count[i as usize] += 1;
                count[j as usize] += 1;
            }
        }
        let mut col_ptr = vec![0u32; n + 1];
        for c in 0..n {
            col_ptr[c + 1] = col_ptr[c] + count[c];
        }
        let mut row_idx = vec![0u32; col_ptr[n] as usize];
        let mut fill: Vec<u32> = col_ptr[..n].to_vec();
        for c in 0..n {
            row_idx[fill[c] as usize] = c as u32;
            fill[c] += 1;
        }
        for &(i, j) in pairs {
            if i != j {
                row_idx[fill[j as usize] as usize] = i;
                fill[j as usize] += 1;
                row_idx[fill[i as usize] as usize] = j;
                fill[i as usize] += 1;
            }
        }
        // Sort and dedup each column in place, compacting.
        let mut w = 0usize;
        let mut out_ptr = vec![0u32; n + 1];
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
            out_ptr[c + 1] = w as u32;
        }
        row_idx.truncate(w);
        let view = SymbolicSparseColMatRef::new_checked(n, n, &out_ptr, None, &row_idx);
        let sym = factorize_symbolic_cholesky(
            view,
            Side::Lower,
            SymmetricOrdering::Amd,
            CholeskySymbolicParams {
                supernodal_flop_ratio_threshold: SupernodalThreshold::AUTO,
                ..Default::default()
            },
        )
        .ok()?;
        Some(Chol {
            n,
            col_ptr: out_ptr,
            row_idx,
            sym,
        })
    }

    /// Number of unknowns.
    pub fn n(&self) -> usize {
        self.n
    }

    /// Number of stored entries (both triangles).
    pub fn nnz(&self) -> usize {
        self.row_idx.len()
    }

    /// Position of entry `(row, col)` in the value array. The entry must be
    /// in the pattern.
    #[inline]
    pub fn at(&self, row: u32, col: u32) -> usize {
        let (s, e) = (
            self.col_ptr[col as usize] as usize,
            self.col_ptr[col as usize + 1] as usize,
        );
        s + self.row_idx[s..e]
            .binary_search(&row)
            .expect("entry in the pattern")
    }

    /// Numeric factorization of the matrix with these values (one per
    /// stored entry; only the lower triangle is read, and for a complex
    /// Hermitian matrix entry `(i, j)`, `i > j`, holds `A[i][j]`).
    pub fn factor<T: ComplexField + Copy>(&self, values: &[T]) -> Option<Factor<'_, T>> {
        assert_eq!(values.len(), self.row_idx.len());
        let view = SymbolicSparseColMatRef::new_checked(
            self.n,
            self.n,
            &self.col_ptr,
            None,
            &self.row_idx,
        );
        let a = SparseColMatRef::new(view, values);
        let mut l = vec![T::zero_impl(); self.sym.len_val()];
        let req = self
            .sym
            .factorize_numeric_llt_scratch::<T>(Par::Seq, Default::default());
        let mut mem = MemBuffer::try_new(req).ok()?;
        self.sym
            .factorize_numeric_llt(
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
}

impl<T: ComplexField + Copy> Factor<'_, T> {
    /// Number of unknowns.
    pub fn n(&self) -> usize {
        self.chol.n
    }

    /// Scratch for [`Factor::solve_with`] with `ncols` right-hand sides.
    pub fn scratch(&self, ncols: usize) -> MemBuffer {
        MemBuffer::new(self.chol.sym.solve_in_place_scratch::<T>(ncols, Par::Seq))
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
        let m = MatMut::from_column_major_slice_mut(rhs, n, ncols);
        LltRef::new(&self.chol.sym, &self.l).solve_in_place_with_conj(
            Conj::No,
            m,
            Par::Seq,
            MemStack::new(mem),
        );
    }
}
