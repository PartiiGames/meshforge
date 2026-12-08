//! The UV solver's sparse Cholesky (`meshforge::uv::fuzz_sparse_solve_*`:
//! our own ordering, symbolic and supernodal numeric factor) on small
//! random symmetric / Hermitian matrices, real or complex, against a dense
//! reference factorization written here. Checks: never a panic; a matrix
//! the reference finds clearly positive definite (finite entries, every
//! pivot above 1e-6 of the largest diagonal) is solved to a small backward
//! error; a clearly indefinite one (a pivot below -1e-3 of the largest
//! diagonal) or one with a non-finite entry is rejected (`None`).
#![no_main]

mod common;

use common::Bytes;
use libfuzzer_sys::fuzz_target;
use meshforge::uv::{fuzz_sparse_solve_c64, fuzz_sparse_solve_f64};

type C = [f64; 2];

fn mul(a: C, b: C) -> C {
    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
}
fn conj(a: C) -> C {
    [a[0], -a[1]]
}
fn abs(a: C) -> f64 {
    (a[0] * a[0] + a[1] * a[1]).sqrt()
}

/// Dense LLᴴ pivots of the row-major Hermitian `a` (`None` past the first
/// non-positive pivot, which is returned as the last entry).
fn pivots(n: usize, a: &[C]) -> Vec<f64> {
    let mut l = a.to_vec();
    let mut out = Vec::with_capacity(n);
    for j in 0..n {
        let mut d = l[j * n + j][0];
        for k in 0..j {
            let z = l[j * n + k];
            d -= z[0] * z[0] + z[1] * z[1];
        }
        out.push(d);
        if !(d > 0.0 && d.is_finite()) {
            return out;
        }
        let ljj = d.sqrt();
        l[j * n + j] = [ljj, 0.0];
        for i in j + 1..n {
            let mut s = l[i * n + j];
            for k in 0..j {
                let t = mul(l[i * n + k], conj(l[j * n + k]));
                s = [s[0] - t[0], s[1] - t[1]];
            }
            l[i * n + j] = [s[0] / ljj, s[1] / ljj];
        }
    }
    out
}

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let flags = b.u8();
    let complex = flags & 1 != 0;
    let dominant = flags & 2 != 0;
    let grid = flags & 4 != 0;
    // Size: a few unknowns up to a 16 x 16 grid.
    let (n, side) = if grid {
        let s = 2 + b.below(15);
        (s * s, s)
    } else {
        (1 + b.below(48), 0)
    };
    let mut off: Vec<(u32, u32, C)> = Vec::new();
    let mut val = |b: &mut Bytes| -> C {
        let re = b.f32_in(-2.0, 2.0) as f64;
        let im = if complex {
            b.f32_in(-2.0, 2.0) as f64
        } else {
            0.0
        };
        [re, im]
    };
    if grid {
        for y in 0..side {
            for x in 0..side {
                let i = (y * side + x) as u32;
                if x + 1 < side {
                    off.push((i + 1, i, val(&mut b)));
                }
                if y + 1 < side {
                    off.push((i + side as u32, i, val(&mut b)));
                }
            }
        }
    }
    let extra = b.below(4 * n + 1);
    for _ in 0..extra {
        let i = b.below(n) as u32;
        let j = b.below(n) as u32;
        let v = val(&mut b);
        off.push((i, j, v));
    }
    // Dense matrix with the same semantics (repeats summed, A[j][i] the
    // conjugate of A[i][j]; diagonal pairs ignored).
    let mut a = vec![[0.0f64; 2]; n * n];
    for &(i, j, v) in &off {
        let (i, j) = (i as usize, j as usize);
        if i == j {
            continue;
        }
        let z = &mut a[i * n + j];
        *z = [z[0] + v[0], z[1] + v[1]];
        let w = conj(v);
        let z = &mut a[j * n + i];
        *z = [z[0] + w[0], z[1] + w[1]];
    }
    let mut diag = vec![0.0f64; n];
    for (i, d) in diag.iter_mut().enumerate() {
        *d = if dominant {
            let row: f64 = (0..n).filter(|&j| j != i).map(|j| abs(a[i * n + j])).sum();
            row + b.f32_in(0.0, 1.0) as f64
        } else {
            b.f32_in(-1.0, 4.0) as f64
        };
        a[i * n + i] = [*d, 0.0];
    }
    let rhs: Vec<C> = (0..n)
        .map(|_| {
            [
                b.f32_in(-1.0, 1.0) as f64,
                if complex {
                    b.f32_in(-1.0, 1.0) as f64
                } else {
                    0.0
                },
            ]
        })
        .collect();

    let x: Option<Vec<C>> = if complex {
        fuzz_sparse_solve_c64(n, &diag, &off, &rhs)
    } else {
        let offr: Vec<(u32, u32, f64)> = off.iter().map(|&(i, j, v)| (i, j, v[0])).collect();
        let r: Vec<f64> = rhs.iter().map(|z| z[0]).collect();
        fuzz_sparse_solve_f64(n, &diag, &offr, &r).map(|x| x.iter().map(|&v| [v, 0.0]).collect())
    };

    let finite = a.iter().all(|z| z[0].is_finite() && z[1].is_finite());
    let scale = diag.iter().fold(0.0f64, |m, d| m.max(d.abs()));
    let piv = pivots(n, &a);
    let last = *piv.last().unwrap();
    if !finite {
        assert!(x.is_none(), "a non-finite entry was accepted");
        return;
    }
    let spd = piv.len() == n && piv.iter().all(|&d| d > 1e-6 * scale);
    if spd {
        let x = x.expect("a clearly positive definite matrix was rejected");
        assert_eq!(x.len(), n);
        let (mut res, mut an, mut xn, mut bn) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for i in 0..n {
            let mut r = rhs[i];
            let mut row = 0.0;
            for j in 0..n {
                let t = mul(a[i * n + j], x[j]);
                r = [r[0] - t[0], r[1] - t[1]];
                row += abs(a[i * n + j]);
            }
            res = res.max(abs(r));
            an = an.max(row);
            xn = xn.max(abs(x[i]));
            bn = bn.max(abs(rhs[i]));
        }
        assert!(
            res <= 1e-8 * (an * xn + bn) + 1e-300,
            "backward error: residual {res}, |A| {an}, |x| {xn}, |b| {bn}"
        );
    } else if last < -1e-3 * scale {
        assert!(x.is_none(), "a clearly indefinite matrix was accepted");
    }
});
