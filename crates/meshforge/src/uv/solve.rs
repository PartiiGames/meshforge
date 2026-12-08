//! Sparse Cholesky for chart flattening, with one symbolic analysis shared
//! by several numeric factorizations of the same pattern.
//!
//! A chart's LSCM system (complex Hermitian, one unknown `u + i v` per
//! wedge) and its ARAP system (the real cotangent Laplacian) have the same
//! sparsity pattern: the wedge adjacency of the chart's triangles. The
//! fill-reducing ordering and the symbolic factor are computed once
//! ([`Chol::analyse`]) and reused for both numeric factors
//! ([`Chol::factor`]), with our own supernodal LLᵀ / LLᴴ ([`super::sparse`]:
//! plain scalar code in a fixed order, the same on every target).
//!
//! Small systems (at most [`DENSE_MAX`] unknowns: most charts of a
//! many-part model) skip the ordering and the symbolic analysis and are
//! factored densely in plain scalar code (the same on every target).

use super::sparse::{self, Symbolic};

/// Systems with at most this many unknowns are factored densely: for them
/// the fill-reducing ordering and the symbolic analysis cost more than the
/// whole dense factorization.
const DENSE_MAX: usize = 32;

/// The symbolic Cholesky factor of a symmetric pattern (full pattern, CSC,
/// sorted rows, diagonal present in every column); `None` for a dense
/// system (at most [`DENSE_MAX`] unknowns).
pub(crate) struct Chol {
    n: usize,
    col_ptr: Vec<u32>,
    row_idx: Vec<u32>,
    sym: Option<Box<Symbolic>>,
}

/// The scalar arithmetic of the dense path (real and complex Hermitian).
pub(crate) trait Scalar: Copy + faer::traits::ComplexField {
    fn re(self) -> f64;
    fn abs2(self) -> f64;
    fn conj_(self) -> Self;
    fn mul_(self, o: Self) -> Self;
    fn sub_(self, o: Self) -> Self;
    fn add_(self, o: Self) -> Self;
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
    fn add_(self, o: Self) -> Self {
        self + o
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
    fn add_(self, o: Self) -> Self {
        faer::c64::new(self.re + o.re, self.im + o.im)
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
    /// Builds the full symmetric pattern of `n` unknowns from the
    /// off-diagonal pairs `(i, j)` (either order; repeats allowed) and
    /// analyses it (nested-dissection ordering, [`super::sparse`]).
    pub fn analyse(n: usize, pairs: &[(u32, u32)]) -> Option<Chol> {
        Self::analyse_as(n, pairs, n <= DENSE_MAX)
    }

    /// [`Chol::analyse`], dense or sparse as asked.
    fn analyse_as(n: usize, pairs: &[(u32, u32)], dense: bool) -> Option<Chol> {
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
        if dense {
            return Some(Chol {
                n,
                col_ptr: out_ptr,
                row_idx,
                sym: None,
            });
        }
        let zt = std::time::Instant::now();
        let sym = sparse::analyse(n, &out_ptr, &row_idx)?;
        if n > 1000 && std::env::var_os("ZZ_SP").is_some() {
            let ta = zt.elapsed().as_secs_f64() * 1e3;
            use faer::sparse::linalg::cholesky::*;
            let view = faer::sparse::SymbolicSparseColMatRef::new_checked(n, n, &out_ptr, None, &row_idx);
            let t0 = std::time::Instant::now();
            let fs = factorize_symbolic_cholesky(view, faer::Side::Lower, SymmetricOrdering::Amd, Default::default()).unwrap();
            let tf = t0.elapsed().as_secs_f64() * 1e3;
            eprintln!("ZZSP chart n {n} nnzA {} ours analyse {ta:.2} {} | faer amd {tf:.2} nnzL {}", row_idx.len(), sym.zz_info(), fs.len_val());
        }
        Some(Chol {
            n,
            col_ptr: out_ptr,
            row_idx,
            sym: Some(Box::new(sym)),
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
    pub fn factor<T: Scalar>(&self, values: &[T]) -> Option<Factor<'_, T>> {
        assert_eq!(values.len(), self.row_idx.len());
        let Some(sym) = &self.sym else {
            return self.factor_dense(values);
        };
        let zt = std::time::Instant::now();
        let l = sparse::factor(sym, values)?;
        if self.n > 1000 && std::env::var_os("ZZ_SP").is_some() {
            let tf0 = zt.elapsed().as_secs_f64() * 1e3;
            let tunes = [
                ("nd", sparse::Tune { leaf: 32, ..sparse::Tune::DEFAULT }),
                ("amd", sparse::Tune { leaf: 0, ..sparse::Tune::DEFAULT }),
                ("amd-fund", sparse::Tune { leaf: 0, always: 1, relax: [(0, 0.0); 3] }),
                ("amd-a2", sparse::Tune { leaf: 0, always: 2, relax: [(8, 0.3), (32, 0.1), (usize::MAX, 0.02)] }),
                ("amd-a4s", sparse::Tune { leaf: 0, always: 4, relax: [(16, 0.3), (48, 0.05), (usize::MAX, 0.02)] }),
            ];
            let mut line = format!("ZZSP n {} cur factor {tf0:.2}", self.n);
            {
                use faer::sparse::linalg::cholesky::*;
                let view = faer::sparse::SymbolicSparseColMatRef::new_checked(self.n, self.n, &self.col_ptr, None, &self.row_idx);
                let t0 = std::time::Instant::now();
                let fs = factorize_symbolic_cholesky(view, faer::Side::Lower, SymmetricOrdering::Amd, Default::default()).unwrap();
                let ta = t0.elapsed().as_secs_f64() * 1e3;
                let a = faer::sparse::SparseColMatRef::new(view, values);
                let t1 = std::time::Instant::now();
                let mut l = vec![T::zero_(); fs.len_val()];
                let req = fs.factorize_numeric_llt_scratch::<T>(faer::Par::Seq, Default::default());
                let mut mem = faer::dyn_stack::MemBuffer::new(req);
                let _ = fs.factorize_numeric_llt(&mut l, a, faer::Side::Lower, Default::default(), faer::Par::Seq, faer::dyn_stack::MemStack::new(&mut mem), Default::default());
                let tf = t1.elapsed().as_secs_f64() * 1e3;
                line += &format!(" | faer a {ta:.2} f {tf:.2} L {}", fs.len_val());
            }
            for (name, tune) in tunes {
                let t0 = std::time::Instant::now();
                let sy = sparse::analyse_with(self.n, &self.col_ptr, &self.row_idx, &tune).unwrap();
                let ta = t0.elapsed().as_secs_f64() * 1e3;
                let t1 = std::time::Instant::now();
                let _ = sparse::factor(&sy, values);
                let tf = t1.elapsed().as_secs_f64() * 1e3;
                line += &format!(" | {name} a {ta:.2} f {tf:.2} L {}", sy.len_val());
            }
            eprintln!("{line}");
        }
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

    /// Scratch for [`Factor::solve_with`].
    pub fn scratch(&self, _ncols: usize) -> Vec<T> {
        Vec::new()
    }

    /// Overwrites the column-major `n × ncols` right-hand sides with the
    /// solutions.
    pub fn solve(&self, rhs: &mut [T], ncols: usize) {
        let mut mem = self.scratch(ncols);
        self.solve_with(rhs, ncols, &mut mem);
    }

    /// [`Factor::solve`] with caller-owned scratch from [`Factor::scratch`].
    pub fn solve_with(&self, rhs: &mut [T], ncols: usize, mem: &mut Vec<T>) {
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
        sparse::solve(sym, &self.l, rhs, ncols, mem);
    }
}

/// Builds a matrix from its diagonal and off-diagonal entries (`(i, j, v)`:
/// `A[i][j] = v`, `A[j][i]` its conjugate; repeats summed) on the sparse
/// path whatever its size, factors it and solves for `rhs`. `None` when
/// the pattern is empty or the factorization rejects the matrix.
fn sparse_solve<T: Scalar>(
    n: usize,
    diag: &[f64],
    off: &[(u32, u32, T)],
    rhs: &[T],
) -> Option<Vec<T>> {
    if n == 0 || diag.len() != n || rhs.len() != n {
        return None;
    }
    let pairs: Vec<(u32, u32)> = off
        .iter()
        .filter(|e| (e.0 as usize) < n && (e.1 as usize) < n && e.0 != e.1)
        .map(|e| (e.0, e.1))
        .collect();
    let chol = Chol::analyse_as(n, &pairs, false)?;
    let mut vals = vec![T::zero_(); chol.nnz()];
    for (i, &d) in diag.iter().enumerate() {
        let p = chol.at(i as u32, i as u32);
        vals[p] = vals[p].add_(T::from_re(d));
    }
    for &(i, j, v) in off {
        if (i as usize) >= n || (j as usize) >= n || i == j {
            continue;
        }
        let (p, v) = if i > j {
            (chol.at(i, j), v)
        } else {
            (chol.at(j, i), v.conj_())
        };
        vals[p] = vals[p].add_(v);
    }
    let f = chol.factor(&vals)?;
    let mut x = rhs.to_vec();
    f.solve(&mut x, 1);
    Some(x)
}

/// For the fuzzer: [`sparse_solve`] in real arithmetic.
#[doc(hidden)]
pub fn fuzz_sparse_solve_f64(
    n: usize,
    diag: &[f64],
    off: &[(u32, u32, f64)],
    rhs: &[f64],
) -> Option<Vec<f64>> {
    sparse_solve(n, diag, off, rhs)
}

/// For the fuzzer: [`sparse_solve`] for a complex Hermitian matrix
/// (`[re, im]` pairs).
#[doc(hidden)]
#[allow(clippy::type_complexity)]
pub fn fuzz_sparse_solve_c64(
    n: usize,
    diag: &[f64],
    off: &[(u32, u32, [f64; 2])],
    rhs: &[[f64; 2]],
) -> Option<Vec<[f64; 2]>> {
    let c = |z: [f64; 2]| faer::c64::new(z[0], z[1]);
    let off: Vec<(u32, u32, faer::c64)> = off.iter().map(|&(i, j, v)| (i, j, c(v))).collect();
    let rhs: Vec<faer::c64> = rhs.iter().map(|&z| c(z)).collect();
    sparse_solve(n, diag, &off, &rhs).map(|x| x.iter().map(|z| [z.re, z.im]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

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
            assert!(d.sym.is_none() && s.sym.is_some());
            // Values: -1 (or -1 + 0.3i below the diagonal) off the
            // diagonal, degree + 1 on it.
            let fill = |c: &Chol, im: f64| -> Vec<faer::c64> {
                let mut v = vec![faer::c64::new(0.0, 0.0); c.nnz()];
                for col in 0..n {
                    for p in c.col_ptr[col] as usize..c.col_ptr[col + 1] as usize {
                        let r = c.row_idx[p] as usize;
                        v[p] = if r == col {
                            let deg = c.col_ptr[col + 1] - c.col_ptr[col] - 1;
                            faer::c64::new(deg as f64 + 1.0, 0.0)
                        } else if r > col {
                            faer::c64::new(-1.0, im)
                        } else {
                            faer::c64::new(-1.0, -im)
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

    /// A small deterministic generator for the tests.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn f(&mut self) -> f64 {
            (self.next() % 2_000_001) as f64 / 1_000_000.0 - 1.0
        }
    }

    /// Patterns: a triangulated grid, random extra edges, a vertex joined
    /// to a whole row (a pole fan), and a separate component.
    fn pattern(rng: &mut Lcg, side: usize, extra: usize) -> (usize, Vec<(u32, u32)>) {
        let mut pairs = Vec::new();
        let g = side * side;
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
        let pole = g as u32;
        for x in 0..side {
            pairs.push((pole, x as u32));
        }
        for _ in 0..extra {
            let a = (rng.next() % g as u64) as u32;
            let b = (rng.next() % g as u64) as u32;
            if a != b {
                pairs.push((a, b));
            }
        }
        // A separate path of 40 unknowns.
        let base = g as u32 + 1;
        for k in 0..39u32 {
            pairs.push((base + k, base + k + 1));
        }
        (g + 41, pairs)
    }

    /// Random values on the pattern, made diagonally dominant (positive
    /// definite).
    fn spd_values<T: Scalar>(c: &Chol, rng: &mut Lcg, mk: &dyn Fn(f64, f64) -> T) -> Vec<T> {
        let n = c.n;
        let mut v = vec![T::zero_(); c.nnz()];
        let mut rowsum = vec![0.0f64; n];
        for col in 0..n {
            for p in c.col_ptr[col] as usize..c.col_ptr[col + 1] as usize {
                let r = c.row_idx[p] as usize;
                if r > col {
                    let z = mk(rng.f(), rng.f());
                    v[p] = z;
                    let a = z.abs2().sqrt();
                    rowsum[r] += a;
                    rowsum[col] += a;
                }
            }
        }
        for (i, rs) in rowsum.iter().enumerate() {
            v[c.at(i as u32, i as u32)] = T::from_re(rs + 0.5 + rng.f().abs());
        }
        v
    }

    /// The residual `|A x - b|_inf` (A Hermitian from its lower triangle).
    fn residual<T: Scalar>(c: &Chol, v: &[T], x: &[T], b: &[T]) -> f64 {
        let n = c.n;
        let mut r: Vec<T> = b.to_vec();
        for col in 0..n {
            for p in c.col_ptr[col] as usize..c.col_ptr[col + 1] as usize {
                let row = c.row_idx[p] as usize;
                if row == col {
                    r[row] = r[row].sub_(v[p].mul_(x[col]));
                } else if row > col {
                    r[row] = r[row].sub_(v[p].mul_(x[col]));
                    r[col] = r[col].sub_(v[p].conj_().mul_(x[row]));
                }
            }
        }
        r.iter().map(|z| z.abs2().sqrt()).fold(0.0, f64::max)
    }

    /// The supernodal factor solves random positive definite systems
    /// (real and complex Hermitian; grids, random edges, a fan, a separate
    /// component) to a small residual, and matches the dense path.
    #[test]
    fn sparse_factor_solves_random_spd_systems() {
        let mut rng = Lcg(7);
        for (side, extra) in [(6usize, 0usize), (9, 5), (14, 40), (25, 10), (40, 0)] {
            let (n, pairs) = pattern(&mut rng, side, extra);
            let s = Chol::analyse_as(n, &pairs, false).unwrap();
            let d = Chol::analyse_as(n, &pairs, true).unwrap();
            let vc = spd_values(&s, &mut rng, &|a, b| faer::c64::new(a, b));
            let vr = spd_values(&s, &mut rng, &|a, _| a);
            let bc: Vec<faer::c64> = (0..n).map(|_| faer::c64::new(rng.f(), rng.f())).collect();
            let br: Vec<f64> = (0..n).map(|_| rng.f()).collect();
            let mut xc = bc.clone();
            s.factor(&vc).unwrap().solve(&mut xc, 1);
            assert!(residual(&s, &vc, &xc, &bc) < 1e-10, "complex n {n}");
            let mut xr = br.clone();
            s.factor(&vr).unwrap().solve(&mut xr, 1);
            assert!(residual(&s, &vr, &xr, &br) < 1e-10, "real n {n}");
            // Same pattern storage, so the values carry over to the dense path.
            if n <= 700 {
                let mut yr = br.clone();
                d.factor(&vr).unwrap().solve(&mut yr, 1);
                for (a, b) in xr.iter().zip(&yr) {
                    assert!((a - b).abs() < 1e-9);
                }
            }
            // Two right-hand sides at once agree with one at a time.
            let mut two: Vec<f64> = br.iter().chain(br.iter()).copied().collect();
            s.factor(&vr).unwrap().solve(&mut two, 2);
            assert_eq!(&two[..n], &xr[..]);
            assert_eq!(&two[n..], &xr[..]);
        }
    }

    /// Not positive definite, NaN or infinite: the factor fails, it never
    /// panics.
    #[test]
    fn sparse_factor_rejects_bad_matrices() {
        let mut rng = Lcg(11);
        let (n, pairs) = pattern(&mut rng, 10, 8);
        let s = Chol::analyse_as(n, &pairs, false).unwrap();
        let good = spd_values(&s, &mut rng, &|a, _| a);
        assert!(s.factor(&good).is_some());
        for (k, bad) in [-1.0, 0.0, f64::NAN, f64::INFINITY].into_iter().enumerate() {
            let mut v = good.clone();
            v[s.at(37 + k as u32, 37 + k as u32)] = bad;
            assert!(s.factor(&v).is_none(), "diagonal {bad}");
        }
        // A NaN off the diagonal.
        let mut v = good.clone();
        let p = (s.col_ptr[50] as usize..s.col_ptr[51] as usize)
            .find(|&p| s.row_idx[p] > 50)
            .unwrap();
        v[p] = f64::NAN;
        assert!(s.factor(&v).is_none());
        // Indefinite through the off-diagonal entries.
        let mut v = good.clone();
        let (a, b) = (s.at(51, 50), s.at(50, 50));
        v[a] = 10.0 * v[b];
        assert!(s.factor(&v).is_none());
        // The fuzz entry point: singular (all zero) fails, a 1 x 1 solves.
        assert!(fuzz_sparse_solve_f64(3, &[0.0; 3], &[], &[1.0; 3]).is_none());
        assert_eq!(
            fuzz_sparse_solve_f64(1, &[4.0], &[], &[2.0]),
            Some(vec![0.5])
        );
    }
}

#[cfg(test)]
mod zz_timing {
    use super::*;
    #[test]
    #[ignore]
    fn zz_sparse_timing() {
        for side in [24usize, 48, 80] {
            let n = side * side;
            let mut pairs = Vec::new();
            for y in 0..side {
                for x in 0..side {
                    let i = (y * side + x) as u32;
                    if x + 1 < side { pairs.push((i, i + 1)); }
                    if y + 1 < side { pairs.push((i, i + side as u32)); if x + 1 < side { pairs.push((i + 1, i + side as u32)); } }
                }
            }
            let d = Chol::analyse_as(n, &pairs, true).unwrap();
            let vals: Vec<faer::c64> = (0..d.nnz()).map(|p| {
                let col = d.col_ptr.partition_point(|&q| q as usize <= p) - 1;
                let r = d.row_idx[p] as usize;
                if r == col { faer::c64::new(7.0, 0.0) } else { faer::c64::new(-1.0, if r > col { 0.3 } else { -0.3 }) }
            }).collect();
            let (mut fa, mut ff) = (f64::MAX, f64::MAX);
            for _ in 0..7 {
                use faer::sparse::linalg::cholesky::*;
                let view = faer::sparse::SymbolicSparseColMatRef::new_checked(n, n, &d.col_ptr, None, &d.row_idx);
                let t0 = std::time::Instant::now();
                let fs = factorize_symbolic_cholesky(view, faer::Side::Lower, SymmetricOrdering::Amd, Default::default()).unwrap();
                fa = fa.min(t0.elapsed().as_secs_f64() * 1e3);
                let a = faer::sparse::SparseColMatRef::new(view, &vals);
                let t1 = std::time::Instant::now();
                let mut l = vec![faer::c64::new(0.0, 0.0); fs.len_val()];
                let req = fs.factorize_numeric_llt_scratch::<faer::c64>(faer::Par::Seq, Default::default());
                let mut mem = faer::dyn_stack::MemBuffer::new(req);
                fs.factorize_numeric_llt(&mut l, a, faer::Side::Lower, Default::default(), faer::Par::Seq, faer::dyn_stack::MemStack::new(&mut mem), Default::default()).unwrap();
                ff = ff.min(t1.elapsed().as_secs_f64() * 1e3);
            }
            println!("ZZSP n {n} faer analyse {fa:.3} factor {ff:.3} nnzL ?");
            let tunes = [
                ("default", sparse::Tune::DEFAULT),
                ("fund", sparse::Tune { leaf: 32, always: 1, relax: [(0, 0.0); 3] }),
                ("a2", sparse::Tune { leaf: 32, always: 2, relax: [(8, 0.3), (32, 0.1), (usize::MAX, 0.02)] }),
                ("a4s", sparse::Tune { leaf: 32, always: 4, relax: [(16, 0.3), (48, 0.05), (usize::MAX, 0.02)] }),
                ("a8", sparse::Tune { leaf: 32, always: 8, relax: [(16, 0.8), (48, 0.1), (usize::MAX, 0.05)] }),
                ("leaf16", sparse::Tune { leaf: 16, ..sparse::Tune::DEFAULT }),
                ("leaf64", sparse::Tune { leaf: 64, ..sparse::Tune::DEFAULT }),
                ("amd", sparse::Tune { leaf: 0, ..sparse::Tune::DEFAULT }),
                ("amd-fund", sparse::Tune { leaf: 0, always: 1, relax: [(0, 0.0); 3] }),
                ("amd-a2", sparse::Tune { leaf: 0, always: 2, relax: [(8, 0.3), (32, 0.1), (usize::MAX, 0.02)] }),
                ("amd-a4s", sparse::Tune { leaf: 0, always: 4, relax: [(16, 0.3), (48, 0.05), (usize::MAX, 0.02)] }),
            ];
            for (name, tune) in tunes {
                let (mut ta, mut tf, mut ts) = (f64::MAX, f64::MAX, f64::MAX);
                let mut info = String::new();
                for _ in 0..7 {
                    let t0 = std::time::Instant::now();
                    let sym = sparse::analyse_with(n, &d.col_ptr, &d.row_idx, &tune).unwrap();
                    ta = ta.min(t0.elapsed().as_secs_f64() * 1e3);
                    let t1 = std::time::Instant::now();
                    let l = sparse::factor(&sym, &vals).unwrap();
                    tf = tf.min(t1.elapsed().as_secs_f64() * 1e3);
                    let mut rhs = vec![faer::c64::new(1.0, 0.0); n];
                    let mut y = Vec::new();
                    let t2 = std::time::Instant::now();
                    sparse::solve(&sym, &l, &mut rhs, 1, &mut y);
                    ts = ts.min(t2.elapsed().as_secs_f64() * 1e3);
                    info = sym.zz_info();
                }
                println!("ZZSP n {n} {name} analyse {ta:.3} factor {tf:.3} solve {ts:.3} {info}");
            }
        }
    }
}
