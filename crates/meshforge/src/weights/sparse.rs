//! A symmetric sparse matrix in compressed sparse column form.
//!
//! [`SymCsc`] stores **both** triangles (the full symmetric pattern), with
//! sorted row indices in every column and an explicit diagonal entry in every
//! column (zero if nothing else). Full storage keeps products and
//! submatrices simple; the Cholesky backend reads only the lower triangle.
//! Matrices here are small next to their factors (about 7 entries per row for
//! a mesh Laplacian), so the doubled pattern costs little.

/// Symmetric sparse matrix, full pattern, CSC with `u32` indices, `f64` values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymCsc {
    n: usize,
    col_ptr: Vec<u32>,
    row_idx: Vec<u32>,
    values: Vec<f64>,
    diag_pos: Vec<u32>,
}

impl SymCsc {
    /// Builds an `n × n` symmetric matrix with the given diagonal and
    /// off-diagonal entries `(i, j, v)`. Each off-diagonal entry is added at
    /// both `(i, j)` and `(j, i)`; repeated entries are summed; entries with
    /// `i == j` are added to the diagonal.
    pub fn from_entries(n: usize, diag: &[f64], off: &[(u32, u32, f64)]) -> SymCsc {
        assert_eq!(diag.len(), n);
        let mut count = vec![1u32; n + 1]; // one diagonal slot per column
        count[n] = 0;
        for &(i, j, _) in off {
            if i != j {
                count[i as usize] += 1;
                count[j as usize] += 1;
            }
        }
        let mut col_ptr = vec![0u32; n + 1];
        for c in 0..n {
            col_ptr[c + 1] = col_ptr[c] + count[c];
        }
        let nnz = col_ptr[n] as usize;
        let mut row_idx = vec![0u32; nnz];
        let mut values = vec![0f64; nnz];
        let mut fill: Vec<u32> = col_ptr[..n].to_vec();
        let mut dv = diag.to_vec();
        for c in 0..n {
            row_idx[fill[c] as usize] = c as u32;
            fill[c] += 1;
        }
        for &(i, j, v) in off {
            if i == j {
                dv[i as usize] += v;
                continue;
            }
            for (r, c) in [(i, j), (j, i)] {
                let p = fill[c as usize] as usize;
                row_idx[p] = r;
                values[p] = v;
                fill[c as usize] += 1;
            }
        }
        // Sort each column and merge duplicates.
        let mut out_ptr = vec![0u32; n + 1];
        let mut w = 0usize;
        let mut diag_pos = vec![0u32; n];
        let mut buf: Vec<(u32, f64)> = Vec::new();
        for c in 0..n {
            let (s, e) = (col_ptr[c] as usize, col_ptr[c + 1] as usize);
            buf.clear();
            buf.extend((s..e).map(|p| (row_idx[p], values[p])));
            buf.sort_unstable_by_key(|x| x.0);
            let start = w;
            for &(r, v) in &buf {
                if w > start && row_idx[w - 1] == r {
                    values[w - 1] += v;
                } else {
                    row_idx[w] = r;
                    values[w] = v;
                    w += 1;
                }
            }
            for p in start..w {
                if row_idx[p] == c as u32 {
                    values[p] += dv[c];
                    diag_pos[c] = p as u32;
                }
            }
            out_ptr[c + 1] = w as u32;
        }
        row_idx.truncate(w);
        values.truncate(w);
        SymCsc {
            n,
            col_ptr: out_ptr,
            row_idx,
            values,
            diag_pos,
        }
    }

    /// Dimension.
    pub fn n(&self) -> usize {
        self.n
    }

    /// Stored entries (both triangles).
    pub fn nnz(&self) -> usize {
        self.values.len()
    }

    /// Column pointers (`n + 1`).
    pub fn col_ptr(&self) -> &[u32] {
        &self.col_ptr
    }

    /// Row indices, sorted within each column.
    pub fn row_idx(&self) -> &[u32] {
        &self.row_idx
    }

    /// Values, parallel to [`SymCsc::row_idx`].
    pub fn values(&self) -> &[f64] {
        &self.values
    }

    /// Mutable values. Callers must keep the matrix symmetric.
    pub fn values_mut(&mut self) -> &mut [f64] {
        &mut self.values
    }

    /// `(row, value)` pairs of column `c`.
    pub fn col(&self, c: usize) -> impl Iterator<Item = (usize, f64)> + '_ {
        let (s, e) = (self.col_ptr[c] as usize, self.col_ptr[c + 1] as usize);
        self.row_idx[s..e]
            .iter()
            .zip(&self.values[s..e])
            .map(|(&r, &v)| (r as usize, v))
    }

    /// Diagonal entry of row `i`.
    pub fn diag(&self, i: usize) -> f64 {
        self.values[self.diag_pos[i] as usize]
    }

    /// The diagonal.
    pub fn diagonal(&self) -> Vec<f64> {
        self.diag_pos
            .iter()
            .map(|&p| self.values[p as usize])
            .collect()
    }

    /// Adds `d[i]` to every diagonal entry.
    pub fn add_diag(&mut self, d: &[f64]) {
        assert_eq!(d.len(), self.n);
        for (i, &x) in d.iter().enumerate() {
            self.values[self.diag_pos[i] as usize] += x;
        }
    }

    /// Multiplies every entry by `s`.
    pub fn scale(&mut self, s: f64) {
        for v in &mut self.values {
            *v *= s;
        }
    }

    /// `y = A x`.
    pub fn mul_vec(&self, x: &[f64], y: &mut [f64]) {
        assert!(x.len() == self.n && y.len() == self.n);
        // Symmetric: column c of A is row c, so y[c] = Σ_r A[r, c] x[r].
        for c in 0..self.n {
            let (s, e) = (self.col_ptr[c] as usize, self.col_ptr[c + 1] as usize);
            let mut acc = 0.0;
            for p in s..e {
                acc += self.values[p] * x[self.row_idx[p] as usize];
            }
            y[c] = acc;
        }
    }

    /// The principal submatrix on the rows/columns where `keep` is true, and
    /// the map from new index to old index.
    pub fn submatrix(&self, keep: &[bool]) -> (SymCsc, Vec<u32>) {
        assert_eq!(keep.len(), self.n);
        let mut new_of = vec![u32::MAX; self.n];
        let mut old_of = Vec::new();
        for i in 0..self.n {
            if keep[i] {
                new_of[i] = old_of.len() as u32;
                old_of.push(i as u32);
            }
        }
        let m = old_of.len();
        let mut col_ptr = Vec::with_capacity(m + 1);
        col_ptr.push(0u32);
        let mut row_idx = Vec::new();
        let mut values = Vec::new();
        let mut diag_pos = vec![0u32; m];
        for (nc, &oc) in old_of.iter().enumerate() {
            for (r, v) in self.col(oc as usize) {
                let nr = new_of[r];
                if nr != u32::MAX {
                    if nr as usize == nc {
                        diag_pos[nc] = row_idx.len() as u32;
                    }
                    row_idx.push(nr);
                    values.push(v);
                }
            }
            col_ptr.push(row_idx.len() as u32);
        }
        (
            SymCsc {
                n: m,
                col_ptr,
                row_idx,
                values,
                diag_pos,
            },
            old_of,
        )
    }

    /// Largest `|A[i, j] - A[j, i]|` (0 for an exactly symmetric matrix).
    pub fn asymmetry(&self) -> f64 {
        let mut worst = 0f64;
        for c in 0..self.n {
            for (r, v) in self.col(c) {
                let (s, e) = (self.col_ptr[r] as usize, self.col_ptr[r + 1] as usize);
                let t = match self.row_idx[s..e].binary_search(&(c as u32)) {
                    Ok(p) => self.values[s + p],
                    Err(_) => 0.0,
                };
                worst = worst.max((v - t).abs());
            }
        }
        worst
    }

    /// Heap bytes held.
    pub fn memory_bytes(&self) -> usize {
        self.col_ptr.len() * 4
            + self.row_idx.len() * 4
            + self.values.len() * 8
            + self.diag_pos.len() * 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_mul_sub() {
        // Path graph Laplacian 0-1-2 with duplicate entries summed.
        let a = SymCsc::from_entries(
            3,
            &[1.0, 2.0, 1.0],
            &[(0, 1, -0.5), (1, 0, -0.5), (1, 2, -1.0), (2, 2, 0.5)],
        );
        assert_eq!(a.nnz(), 7);
        assert_eq!(a.diagonal(), vec![1.0, 2.0, 1.5]);
        assert_eq!(a.asymmetry(), 0.0);
        let mut y = [0.0; 3];
        a.mul_vec(&[1.0, 1.0, 1.0], &mut y);
        assert_eq!(y, [0.0, 0.0, 0.5]);
        let (s, map) = a.submatrix(&[true, false, true]);
        assert_eq!(map, vec![0, 2]);
        assert_eq!(s.n(), 2);
        assert_eq!(s.diagonal(), vec![1.0, 1.5]);
        assert_eq!(s.nnz(), 2);
    }
}
