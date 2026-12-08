//! Small f64 vector helpers for the UV code.

pub(crate) type V3 = [f64; 3];
pub(crate) type V2 = [f64; 2];

#[inline]
pub(crate) fn v3(p: [f32; 3]) -> V3 {
    [p[0] as f64, p[1] as f64, p[2] as f64]
}
#[inline]
pub(crate) fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
pub(crate) fn add3(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
pub(crate) fn scale3(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
pub(crate) fn dot3(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub(crate) fn cross3(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
#[inline]
pub(crate) fn len3(a: V3) -> f64 {
    dot3(a, a).sqrt()
}
#[inline]
pub(crate) fn norm3(a: V3) -> V3 {
    let l = len3(a);
    if l > 0.0 && l.is_finite() {
        scale3(a, 1.0 / l)
    } else {
        [0.0; 3]
    }
}
#[inline]
pub(crate) fn sub2(a: V2, b: V2) -> V2 {
    [a[0] - b[0], a[1] - b[1]]
}
#[inline]
pub(crate) fn cross2(a: V2, b: V2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
#[inline]
pub(crate) fn dot2(a: V2, b: V2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
/// Twice the signed area of the 2D triangle `a b c` (positive if counter-clockwise).
#[inline]
pub(crate) fn orient2(a: V2, b: V2, c: V2) -> f64 {
    cross2(sub2(b, a), sub2(c, a))
}

/// Principal square root of the unit complex number `(x, y)` (angle
/// halved into (-90, 90] degrees), with `sqrt` only.
pub(crate) fn unit_sqrt((x, y): (f64, f64)) -> (f64, f64) {
    // The larger of the two halves from its own formula, the other from
    // 2 c s = y (no cancellation in 1 ± x).
    if x >= 0.0 {
        let c = (0.5 * (1.0 + x)).sqrt();
        (c, y / (2.0 * c))
    } else {
        let s = (0.5 * (1.0 - x)).sqrt();
        let c = y.abs() / (2.0 * s);
        (c, if y < 0.0 { -s } else { s })
    }
}

/// `!(a > b)`, true when either is NaN.
pub(crate) fn not_gt(a: f64, b: f64) -> bool {
    a.partial_cmp(&b) != Some(std::cmp::Ordering::Greater)
}

/// The triangle `p0 p1 p2` laid out isometrically in its own plane:
/// `p0` at the origin, `p1` on +x, `p2` in the upper half plane.
/// Returns `None` for (near) degenerate triangles.
pub(crate) fn local_frame(p: [V3; 3]) -> Option<[V2; 3]> {
    let e1 = sub3(p[1], p[0]);
    let e2 = sub3(p[2], p[0]);
    let l1 = len3(e1);
    let n = cross3(e1, e2);
    let ln = len3(n);
    let scale = dot3(e1, e1).max(dot3(e2, e2));
    if not_gt(l1, 0.0) || not_gt(ln, 1e-12 * scale) {
        return None;
    }
    let x = scale3(e1, 1.0 / l1);
    let y = cross3(scale3(n, 1.0 / ln), x);
    Some([[0.0, 0.0], [l1, 0.0], [dot3(e2, x), dot3(e2, y)]])
}

/// Smallest eigenvalue and its unit eigenvector of a symmetric 3x3 matrix
/// `[[a00,a01,a02],[a01,a11,a12],[a02,a12,a22]]` (closed form for the
/// eigenvalues, then the eigenvector from cross products of the rows of
/// `A - λI`).
pub(crate) fn sym3_min_eigen(m: [[f64; 3]; 3]) -> (f64, V3) {
    let (a00, a01, a02, a11, a12, a22) = (m[0][0], m[0][1], m[0][2], m[1][1], m[1][2], m[2][2]);
    let p1 = a01 * a01 + a02 * a02 + a12 * a12;
    let q = (a00 + a11 + a22) / 3.0;
    let lam = if p1 <= 1e-30 * (a00 * a00 + a11 * a11 + a22 * a22).max(1e-300) {
        a00.min(a11).min(a22)
    } else {
        let p2 = (a00 - q).powi(2) + (a11 - q).powi(2) + (a22 - q).powi(2) + 2.0 * p1;
        let p = (p2 / 6.0).sqrt();
        let b = |i: usize, j: usize| (m[i][j] - if i == j { q } else { 0.0 }) / p;
        let det = b(0, 0) * (b(1, 1) * b(2, 2) - b(1, 2) * b(2, 1))
            - b(0, 1) * (b(1, 0) * b(2, 2) - b(1, 2) * b(2, 0))
            + b(0, 2) * (b(1, 0) * b(2, 1) - b(1, 1) * b(2, 0));
        let r = (det / 2.0).clamp(-1.0, 1.0);
        let phi = libm::acos(r) / 3.0;
        // Eigenvalues q + 2p cos(phi + 2πk/3); the smallest is k = 1.
        q + 2.0 * p * libm::cos(phi + 2.0 * std::f64::consts::PI / 3.0)
    };
    let r0 = [a00 - lam, a01, a02];
    let r1 = [a01, a11 - lam, a12];
    let r2 = [a02, a12, a22 - lam];
    let c = [cross3(r0, r1), cross3(r0, r2), cross3(r1, r2)];
    let mut best = c[0];
    for x in &c[1..] {
        if dot3(*x, *x) > dot3(best, best) {
            best = *x;
        }
    }
    let v = if dot3(best, best) > 1e-30 {
        norm3(best)
    } else {
        // Two or three equal small eigenvalues: any vector orthogonal to the
        // largest-norm row works.
        let rows = [r0, r1, r2];
        let mut r = rows[0];
        for x in &rows[1..] {
            if dot3(*x, *x) > dot3(r, r) {
                r = *x;
            }
        }
        if dot3(r, r) < 1e-30 {
            [0.0, 0.0, 1.0]
        } else {
            let t = if r[0].abs() < 0.9 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            norm3(cross3(r, t))
        }
    };
    (lam.max(0.0), v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_eigen() {
        let (l, v) = sym3_min_eigen([[3.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 2.0]]);
        assert!((l - 1.0).abs() < 1e-12);
        assert!((v[1].abs() - 1.0).abs() < 1e-9);
        // Rotated diag(1, 4, 9).
        let c = std::f64::consts::FRAC_1_SQRT_2;
        let q = [[c, -c, 0.0], [c, c, 0.0], [0.0, 0.0, 1.0]];
        let d = [1.0, 4.0, 9.0];
        let mut m = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] = (0..3).map(|k| q[i][k] * d[k] * q[j][k]).sum();
            }
        }
        let (l, v) = sym3_min_eigen(m);
        assert!((l - 1.0).abs() < 1e-9, "{l}");
        assert!((v[0].abs() - c).abs() < 1e-6 && (v[1].abs() - c).abs() < 1e-6);
        let (l, _) = sym3_min_eigen([[0.0; 3]; 3]);
        assert_eq!(l, 0.0);
    }

    #[test]
    fn frame() {
        let f = local_frame([[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 0.0, 1.0]]).unwrap();
        assert!((f[1][0] - 2.0).abs() < 1e-12);
        assert!(orient2(f[0], f[1], f[2]) > 0.0);
        assert!(local_frame([[0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]]).is_none());
    }
}
