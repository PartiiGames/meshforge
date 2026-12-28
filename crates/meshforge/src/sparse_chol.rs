//! Sparse simplicial Cholesky for the weights and UV solvers, put together
//! from faer's own parts: the AMD ordering, the elimination tree, the
//! simplicial factor and its triangular solves.
//!
//! faer's one-call entry points (`factorize_symbolic_cholesky` and the
//! methods of its result) also link the supernodal path with every dense
//! kernel it can reach, about 3 MB of a program that never runs it: we
//! always force the simplicial path, whose bits are the same on every
//! target. The steps, their order and so every bit of the result are the
//! ones those entry points take on that path (`matches_faer` below):
//! [`Simplicial::analyse`], [`Simplicial::factor`] and
//! [`Simplicial::factor_scratch`] restate the bodies of faer 0.24's
//! `factorize_symbolic_cholesky`, `factorize_numeric_llt` and
//! `factorize_numeric_llt_scratch` (MIT, see NOTICE).

use faer::dyn_stack::{MemBuffer, MemStack, StackReq};
use faer::linalg::cholesky::llt::factor::{LltError, LltRegularization};
use faer::linalg::temp_mat_scratch;
use faer::perm::PermRef;
use faer::reborrow::IntoConst;
use faer::sparse::linalg::amd;
use faer::sparse::linalg::cholesky::simplicial::{
    factorize_simplicial_numeric_llt, factorize_simplicial_numeric_llt_scratch,
    factorize_simplicial_symbolic_cholesky, factorize_simplicial_symbolic_cholesky_scratch,
    prefactorize_symbolic_cholesky, prefactorize_symbolic_cholesky_scratch, SimplicialLltRef,
    SymbolicSimplicialCholesky,
};
use faer::sparse::utils::{permute_self_adjoint_scratch, permute_self_adjoint_to_unsorted};
use faer::sparse::{FaerError, SparseColMatRef, SymbolicSparseColMatRef};
use faer::traits::{ComplexField, Symbolic};
use faer::{Conj, MatMut, Par, Side};

/// The fill-reducing order and the structure of the factor `L`.
pub(crate) struct Simplicial {
    l: SymbolicSimplicialCholesky<u32>,
    fwd: Vec<u32>,
    inv: Vec<u32>,
    a_nnz: usize,
}

/// `n` zeros, or an error where a plain `vec!` would end the program.
fn zeroed<T: Clone>(n: usize, zero: T) -> Result<Vec<T>, FaerError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| FaerError::OutOfMemory)?;
    v.resize(n, zero);
    Ok(v)
}

fn buffer(req: StackReq) -> Result<MemBuffer, FaerError> {
    MemBuffer::try_new(req).map_err(|_| FaerError::OutOfMemory)
}

impl Simplicial {
    /// AMD order and symbolic factor of a symmetric matrix given by its
    /// lower triangle.
    pub fn analyse(a: SymbolicSparseColMatRef<'_, u32>) -> Result<Self, FaerError> {
        let n = a.nrows();
        let a_nnz = a.compute_nnz();
        let mut fwd = zeroed(n, 0u32)?;
        let mut inv = zeroed(n, 0u32)?;
        {
            let mut mem = buffer(amd::order_maybe_unsorted_scratch::<u32>(n, a_nnz))?;
            amd::order_maybe_unsorted(
                &mut fwd,
                &mut inv,
                a,
                amd::Control::default(),
                MemStack::new(&mut mem),
            )?;
        }
        let mut mem = buffer(StackReq::any_of(&[
            permute_self_adjoint_scratch::<u32>(n),
            prefactorize_symbolic_cholesky_scratch::<u32>(n, a_nnz),
            factorize_simplicial_symbolic_cholesky_scratch::<u32>(n),
        ]))?;
        let stack = MemStack::new(&mut mem);
        // The simplicial code reads the upper triangle.
        let mut col_ptr = zeroed(n + 1, 0u32)?;
        let mut row_idx = zeroed(a_nnz, 0u32)?;
        let upper = permute_self_adjoint_to_unsorted(
            Symbolic::materialize(a_nnz),
            &mut col_ptr,
            &mut row_idx,
            SparseColMatRef::new(a, &*Symbolic::materialize(a.row_idx().len())),
            PermRef::new_checked(&fwd, &inv, n),
            Side::Lower,
            Side::Upper,
            stack,
        )
        .into_const();
        let mut etree = zeroed(n, 0i32)?;
        let mut col_counts = zeroed(n, 0u32)?;
        let etree =
            prefactorize_symbolic_cholesky(&mut etree, &mut col_counts, upper.symbolic(), stack);
        if col_counts.iter().map(|&c| c as u64).sum::<u64>() > i32::MAX as u64 {
            return Err(FaerError::IndexOverflow);
        }
        let l =
            factorize_simplicial_symbolic_cholesky(upper.symbolic(), etree, &col_counts, stack)?;
        Ok(Simplicial { l, fwd, inv, a_nnz })
    }

    /// Dimension of the system.
    pub fn n(&self) -> usize {
        self.fwd.len()
    }

    /// Entries of `L`.
    pub fn len_val(&self) -> usize {
        self.l.len_val()
    }

    /// The fill-reducing permutation and its inverse.
    pub fn perm(&self) -> (&[u32], &[u32]) {
        (&self.fwd, &self.inv)
    }

    /// Bytes [`Simplicial::factor`] needs on top of `L`: the permuted copy
    /// of the matrix and the working vectors. faer's own figure, which
    /// decides between Cholesky and conjugate gradients.
    pub fn factor_scratch<T: ComplexField>(&self) -> StackReq {
        let n = self.fwd.len();
        StackReq::all_of(&[
            temp_mat_scratch::<T>(self.a_nnz, 1),
            StackReq::new::<u32>(n + 1),
            StackReq::new::<u32>(self.a_nnz),
            StackReq::or(
                permute_self_adjoint_scratch::<u32>(n),
                factorize_simplicial_numeric_llt_scratch::<u32, T>(n),
            ),
        ])
    }

    /// Numeric `L` of `a` (lower triangle, the analysed pattern) into
    /// `values` ([`Simplicial::len_val`] long).
    pub fn factor<T: ComplexField + Copy>(
        &self,
        values: &mut [T],
        a: SparseColMatRef<'_, u32, T>,
    ) -> Result<(), FactorError> {
        let n = self.fwd.len();
        let mut mem = buffer(StackReq::or(
            permute_self_adjoint_scratch::<u32>(n),
            factorize_simplicial_numeric_llt_scratch::<u32, T>(n),
        ))?;
        let stack = MemStack::new(&mut mem);
        let mut new_values = zeroed(self.a_nnz, T::zero_impl())?;
        let mut col_ptr = zeroed(n + 1, 0u32)?;
        let mut row_idx = zeroed(self.a_nnz, 0u32)?;
        let upper = permute_self_adjoint_to_unsorted(
            &mut new_values,
            &mut col_ptr,
            &mut row_idx,
            a,
            PermRef::new_checked(&self.fwd, &self.inv, n),
            Side::Lower,
            Side::Upper,
            stack,
        )
        .into_const();
        factorize_simplicial_numeric_llt(
            values,
            upper,
            LltRegularization::default(),
            &self.l,
            stack,
        )
        .map_err(FactorError::Llt)?;
        Ok(())
    }

    /// Solves `L Lᴴ x = rhs` in place, both sides in the permuted order.
    pub fn solve_permuted<T: ComplexField>(&self, values: &[T], rhs: MatMut<'_, T>) {
        SimplicialLltRef::new(&self.l, values).solve_in_place_with_conj(
            Conj::No,
            rhs,
            Par::Seq,
            MemStack::new(&mut MemBuffer::new(StackReq::EMPTY)),
        );
    }

    /// Solves `A x = rhs` in place for column-major `n × ncols` right-hand
    /// sides, with scratch for that many values.
    #[cfg_attr(not(feature = "uv"), allow(dead_code))]
    pub fn solve<T: ComplexField + Copy>(
        &self,
        values: &[T],
        rhs: &mut [T],
        ncols: usize,
        scratch: &mut [T],
    ) {
        let n = self.fwd.len();
        let x = &mut scratch[..n * ncols];
        if n == 0 {
            return;
        }
        for (x, b) in x.chunks_exact_mut(n).zip(rhs.chunks_exact(n)) {
            for (x, &f) in x.iter_mut().zip(&self.fwd) {
                *x = b[f as usize];
            }
        }
        self.solve_permuted(values, MatMut::from_column_major_slice_mut(x, n, ncols));
        for (x, b) in x.chunks_exact(n).zip(rhs.chunks_exact_mut(n)) {
            for (b, &i) in b.iter_mut().zip(&self.inv) {
                *b = x[i as usize];
            }
        }
    }
}

/// Why a numeric factorization failed.
pub(crate) enum FactorError {
    /// A pivot was not positive.
    Llt(LltError),
    /// Out of memory.
    Memory,
}

impl From<FaerError> for FactorError {
    fn from(_: FaerError) -> Self {
        FactorError::Memory
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faer::c64;
    use faer::sparse::linalg::cholesky::{
        factorize_symbolic_cholesky, CholeskySymbolicParams, LltRef, SymmetricOrdering,
    };
    use faer::sparse::linalg::SupernodalThreshold;
    use faer::Spec;

    /// Lower triangle of a mesh-like Hermitian matrix: a `w × h` triangulated
    /// grid with some rows cut and far links added, diagonally dominant.
    fn matrix(w: usize, h: usize, seed: u64) -> (Vec<u32>, Vec<u32>, Vec<c64>) {
        let n = w * h;
        let mut s = seed | 1;
        let mut rnd = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        let mut cols: Vec<Vec<u32>> = (0..n as u32).map(|i| vec![i]).collect();
        for i in 0..n {
            for j in [i + 1, i + w, i + w + 1] {
                if j < n && (j % w != 0 || j != i + 1) && rnd() % 7 != 0 {
                    cols[i].push(j as u32);
                }
            }
            if rnd() % 11 == 0 {
                let j = rnd() as usize % n;
                if j != i {
                    cols[i.min(j)].push(i.max(j) as u32);
                }
            }
        }
        let (mut ptr, mut idx, mut val) = (vec![0u32], Vec::new(), Vec::new());
        for (i, c) in cols.iter_mut().enumerate() {
            c.sort_unstable();
            c.dedup();
            for &r in c.iter() {
                idx.push(r);
                let f = |x: u64| (x % 2000) as f64 / 1000.0 - 1.0;
                val.push(if r as usize == i {
                    c64::new(12.0 + f(rnd()), 0.0)
                } else {
                    c64::new(f(rnd()), f(rnd()))
                });
            }
            ptr.push(idx.len() as u32);
        }
        (ptr, idx, val)
    }

    fn check<T: ComplexField + Copy>(
        ptr: &[u32],
        idx: &[u32],
        val: &[T],
        rhs: &[T],
        k: usize,
        bits: impl Fn(&[T]) -> Vec<u64>,
    ) {
        let n = ptr.len() - 1;
        let a = SymbolicSparseColMatRef::new_checked(n, n, ptr, None, idx);
        let theirs = factorize_symbolic_cholesky(
            a,
            Side::Lower,
            SymmetricOrdering::Amd,
            CholeskySymbolicParams {
                supernodal_flop_ratio_threshold: SupernodalThreshold::FORCE_SIMPLICIAL,
                ..Default::default()
            },
        )
        .unwrap();
        let ours = Simplicial::analyse(a).unwrap();
        assert_eq!(ours.len_val(), theirs.len_val());
        let (fwd, inv) = theirs.perm().unwrap().arrays();
        assert_eq!((fwd, inv), ours.perm());
        let req = theirs.factorize_numeric_llt_scratch::<T>(Par::Seq, Default::default());
        assert_eq!(ours.factor_scratch::<T>().size_bytes(), req.size_bytes());

        let a = SparseColMatRef::new(a, val);
        let mut l0 = vec![T::zero_impl(); theirs.len_val()];
        let mut l1 = l0.clone();
        let r0 = theirs
            .factorize_numeric_llt(
                &mut l0,
                a,
                Side::Lower,
                LltRegularization::default(),
                Par::Seq,
                MemStack::new(&mut MemBuffer::new(req)),
                Spec::default(),
            )
            .map(|_| ());
        match (r0, ours.factor(&mut l1, a)) {
            (Ok(()), Ok(())) => {}
            (Err(e0), Err(FactorError::Llt(e1))) => {
                let LltError::NonPositivePivot { index: i0 } = e0;
                let LltError::NonPositivePivot { index: i1 } = e1;
                assert_eq!(i0, i1);
                return;
            }
            _ => panic!("one fails, the other does not"),
        }
        assert_eq!(bits(&l0), bits(&l1));
        let (mut x0, mut x1) = (rhs.to_vec(), rhs.to_vec());
        LltRef::new(&theirs, &l0).solve_in_place_with_conj(
            Conj::No,
            MatMut::from_column_major_slice_mut(&mut x0, n, k),
            Par::Seq,
            MemStack::new(&mut MemBuffer::new(
                theirs.solve_in_place_scratch::<T>(k, Par::Seq),
            )),
        );
        ours.solve(&l1, &mut x1, k, &mut vec![T::zero_impl(); n * k]);
        assert_eq!(bits(&x0), bits(&x1));
    }

    /// Order, factor, solutions, scratch figure and failures are faer's own,
    /// bit for bit, for real and complex systems.
    #[test]
    fn matches_faer() {
        let cbits = |v: &[c64]| {
            v.iter()
                .flat_map(|z| [z.re.to_bits(), z.im.to_bits()])
                .collect::<Vec<_>>()
        };
        let rbits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        for (w, h) in [(1, 1), (2, 1), (1, 9), (5, 7), (23, 17), (40, 41)] {
            for seed in 1..6u64 {
                let (ptr, idx, val) = matrix(w, h, seed * 0x9E37_79B9);
                let n = w * h;
                for k in 1..=5usize {
                    let rhs: Vec<c64> = (0..n * k)
                        .map(|i| c64::new((i * 7919 % 1013) as f64 / 97.0 - 5.0, (i % 5) as f64))
                        .collect();
                    let re = |v: &[c64]| v.iter().map(|z| z.re).collect::<Vec<f64>>();
                    check(&ptr, &idx, &val, &rhs, k, cbits);
                    check(&ptr, &idx, &re(&val), &re(&rhs), k, rbits);
                }
                // Not positive definite: the same pivot is named.
                let mut bad = val.clone();
                bad[ptr[n / 2] as usize] = c64::new(-3.0, 0.0);
                let one = vec![c64::new(1.0, 0.0); n];
                check(&ptr, &idx, &bad, &one, 1, cbits);
                // Not a number: on the diagonal, off it, in the right-hand side.
                let nan = c64::new(f64::NAN, 0.0);
                for at in [
                    ptr[n / 2] as usize,
                    idx.len() - 1,
                    idx.len() / 2,
                    ptr[1] as usize - 1,
                ] {
                    let mut bad = val.clone();
                    bad[at] = nan;
                    check(&ptr, &idx, &bad, &one, 1, cbits);
                    let re = |v: &[c64]| v.iter().map(|z| z.re).collect::<Vec<f64>>();
                    check(&ptr, &idx, &re(&bad), &re(&one), 1, rbits);
                }
                let mut bad = one.clone();
                bad[n / 2] = nan;
                check(&ptr, &idx, &val, &bad, 1, cbits);
            }
        }
        // No unknowns at all.
        for k in [0, 1, 3] {
            check::<c64>(&[0], &[], &[], &[], k, cbits);
            check::<f64>(&[0], &[], &[], &[], k, rbits);
        }
    }
}
