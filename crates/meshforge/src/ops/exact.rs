//! Exact geometric predicates on snapped integer coordinates.
//!
//! Input vertices are snapped to integers with `|x| <= 2^28` (see
//! [`COORD_BITS`]). Every predicate on input vertices is then evaluated
//! exactly in `i128`:
//!
//! * plane normals `(b-a)×(c-a)` fit in `i64` (< 2^60),
//! * plane offsets and `orient3d` fit in `i128` (< 2^92).
//!
//! Intersection points are kept as exact homogeneous points `(X, W)` with
//! `X: [i128; 3]`, `W > 0` ([`HPoint`]): a segment/plane intersection has
//! `|X| < 2^120`, `W < 2^91`; a coplanar edge/edge crossing is smaller.
//! Predicates on such points (2D orientation, side of a plane, coordinate
//! comparison) first try a floating-point filter with a rigorous error bound
//! and fall back to exact 512-bit integer arithmetic ([`I512`]) only when the
//! filter cannot decide. The whole scheme is plain integer arithmetic in the
//! spirit of Shewchuk's adaptive predicates (filter, then exact), with
//! intersection points represented implicitly by their homogeneous
//! coordinates as in Attene's indirect predicates (2020).

use std::cmp::Ordering;

/// Bits of a snapped coordinate: `|x| <= 2^COORD_BITS`.
pub(crate) const COORD_BITS: i32 = 28;

/// A snapped input point.
pub(crate) type P3 = [i64; 3];

/// Sign of an `i128` as -1, 0 or 1.
#[inline]
pub(crate) fn sgn(x: i128) -> i32 {
    (x > 0) as i32 - (x < 0) as i32
}

/// `(b - a) × (c - a)` (each component < 2^60 for snapped input).
#[inline]
pub(crate) fn normal(a: &P3, b: &P3, c: &P3) -> [i64; 3] {
    let u = [
        (b[0] - a[0]) as i128,
        (b[1] - a[1]) as i128,
        (b[2] - a[2]) as i128,
    ];
    let v = [
        (c[0] - a[0]) as i128,
        (c[1] - a[1]) as i128,
        (c[2] - a[2]) as i128,
    ];
    [
        (u[1] * v[2] - u[2] * v[1]) as i64,
        (u[2] * v[0] - u[0] * v[2]) as i64,
        (u[0] * v[1] - u[1] * v[0]) as i64,
    ]
}

/// Sign of `((b-a)×(c-a))·(d-a)`: positive when `d` is on the side the
/// normal of the counter-clockwise triangle `abc` points to.
#[inline]
pub(crate) fn orient3d(a: &P3, b: &P3, c: &P3, d: &P3) -> i32 {
    let n = normal(a, b, c);
    let w = [
        (d[0] - a[0]) as i128,
        (d[1] - a[1]) as i128,
        (d[2] - a[2]) as i128,
    ];
    sgn(n[0] as i128 * w[0] + n[1] as i128 * w[1] + n[2] as i128 * w[2])
}

/// The supporting plane of a triangle: `n·x = d`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Plane {
    pub n: [i64; 3],
    pub d: i128,
}

impl Plane {
    pub(crate) fn new(a: &P3, b: &P3, c: &P3) -> Plane {
        let n = normal(a, b, c);
        let d =
            n[0] as i128 * a[0] as i128 + n[1] as i128 * a[1] as i128 + n[2] as i128 * a[2] as i128;
        Plane { n, d }
    }
    /// True if the triangle had zero area (no plane).
    #[inline]
    pub(crate) fn is_degenerate(&self) -> bool {
        self.n == [0, 0, 0]
    }
    /// `n·p - d` for an input point (exact).
    #[inline]
    pub(crate) fn eval(&self, p: &P3) -> i128 {
        self.n[0] as i128 * p[0] as i128
            + self.n[1] as i128 * p[1] as i128
            + self.n[2] as i128 * p[2] as i128
            - self.d
    }
    /// Projection used for 2D predicates in this plane: drop the dominant
    /// normal axis, order the other two so the triangle is counter-clockwise.
    pub(crate) fn projection(&self) -> Proj {
        let a = self.n.map(|x| x.unsigned_abs());
        let k = if a[0] >= a[1] && a[0] >= a[2] {
            0
        } else if a[1] >= a[2] {
            1
        } else {
            2
        };
        let (i, j) = ((k + 1) % 3, (k + 2) % 3);
        if self.n[k] < 0 {
            Proj { i: j, j: i, k }
        } else {
            Proj { i, j, k }
        }
    }
}

/// A 2D projection: coordinates `(x[i], x[j])`; `k` is the dropped axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Proj {
    pub i: usize,
    pub j: usize,
    pub k: usize,
}

/// Exact 2D orientation of three input points in a projection.
#[inline]
pub(crate) fn orient2d_p3(pr: Proj, a: &P3, b: &P3, c: &P3) -> i32 {
    let (i, j) = (pr.i, pr.j);
    let ux = (b[i] - a[i]) as i128;
    let uy = (b[j] - a[j]) as i128;
    let vx = (c[i] - a[i]) as i128;
    let vy = (c[j] - a[j]) as i128;
    sgn(ux * vy - uy * vx)
}

/// Exact `orient2d` value (not just sign) of three input points.
#[inline]
pub(crate) fn orient2d_val(pr: Proj, a: &P3, b: &P3, c: &P3) -> i128 {
    let (i, j) = (pr.i, pr.j);
    let ux = (b[i] - a[i]) as i128;
    let uy = (b[j] - a[j]) as i128;
    let vx = (c[i] - a[i]) as i128;
    let vy = (c[j] - a[j]) as i128;
    ux * vy - uy * vx
}

// ---------------------------------------------------------------------------
// Homogeneous points
// ---------------------------------------------------------------------------

/// An exact point `X / W` (`W > 0`) with a floating-point approximation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HPoint {
    pub x: [i128; 3],
    pub w: i128,
    /// `x / w` rounded.
    pub approx: [f64; 3],
    /// Bound on `|approx[k] - x[k]/w|` for every k.
    pub err: f64,
}

const EPS: f64 = f64::EPSILON * 0.5; // unit roundoff, 2^-53

impl HPoint {
    /// An input point (exact in `f64`).
    pub(crate) fn explicit(p: &P3) -> HPoint {
        HPoint {
            x: [p[0] as i128, p[1] as i128, p[2] as i128],
            w: 1,
            approx: [p[0] as f64, p[1] as f64, p[2] as f64],
            err: 0.0,
        }
    }

    fn from_hom(mut x: [i128; 3], mut w: i128) -> HPoint {
        debug_assert!(w != 0);
        if w < 0 {
            w = -w;
            x = x.map(|v| -v);
        }
        if w == 1 {
            return HPoint {
                x,
                w,
                approx: x.map(|v| v as f64),
                err: 0.0,
            };
        }
        let wf = w as f64;
        let approx = x.map(|v| v as f64 / wf);
        let m = approx[0].abs().max(approx[1].abs()).max(approx[2].abs());
        // Three roundings (X, W, division): relative error < 3.01 u.
        HPoint {
            x,
            w,
            approx,
            err: m * (4.0 * EPS) + f64::MIN_POSITIVE,
        }
    }

    /// True if this is an input point (`W == 1`).
    #[inline]
    pub(crate) fn is_explicit(&self) -> bool {
        self.w == 1
    }

    /// The integer coordinates of an explicit point.
    #[inline]
    pub(crate) fn p3(&self) -> P3 {
        [self.x[0] as i64, self.x[1] as i64, self.x[2] as i64]
    }
}

/// The point where segment `pq` crosses plane `pl`, given `sp = pl.eval(p)`,
/// `sq = pl.eval(q)` of strictly opposite signs.
pub(crate) fn lpi(p: &P3, q: &P3, sp: i128, sq: i128) -> HPoint {
    // p + t (q - p), t = sp / (sp - sq).
    let w = sp - sq;
    let x = std::array::from_fn(|k| p[k] as i128 * w + (q[k] - p[k]) as i128 * sp);
    HPoint::from_hom(x, w)
}

/// `p + (num / den) (q - p)`, `den != 0`.
pub(crate) fn lerp_point(p: &P3, q: &P3, num: i128, den: i128) -> HPoint {
    let x = std::array::from_fn(|k| p[k] as i128 * den + (q[k] - p[k]) as i128 * num);
    HPoint::from_hom(x, den)
}

/// Sign of the 2D orientation of three homogeneous points in a projection.
pub(crate) fn orient2d(pr: Proj, a: &HPoint, b: &HPoint, c: &HPoint) -> i32 {
    let (i, j) = (pr.i, pr.j);
    if a.w == 1 && b.w == 1 && c.w == 1 {
        let ux = b.x[i] - a.x[i];
        let uy = b.x[j] - a.x[j];
        let vx = c.x[i] - a.x[i];
        let vy = c.x[j] - a.x[j];
        return sgn(ux * vy - uy * vx);
    }
    // Filter.
    let ux = b.approx[i] - a.approx[i];
    let uy = b.approx[j] - a.approx[j];
    let vx = c.approx[i] - a.approx[i];
    let vy = c.approx[j] - a.approx[j];
    let t1 = ux * vy;
    let t2 = uy * vx;
    let det = t1 - t2;
    let eu = a.err + b.err;
    let ev = a.err + c.err;
    let bound = ((ux.abs() + uy.abs()) * ev
        + (vx.abs() + vy.abs()) * eu
        + 2.0 * eu * ev
        + 8.0 * EPS * (t1.abs() + t2.abs()))
        * 1.0625
        + f64::MIN_POSITIVE;
    if det > bound {
        return 1;
    }
    if det < -bound {
        return -1;
    }
    // Exact: det [[xa, ya, wa], [xb, yb, wb], [xc, yc, wc]] (all w > 0).
    let m = |p: i128, q: i128| I512::from(p).mul(&I512::from(q));
    let (xa, ya, wa) = (a.x[i], a.x[j], a.w);
    let (xb, yb, wb) = (b.x[i], b.x[j], b.w);
    let (xc, yc, wc) = (c.x[i], c.x[j], c.w);
    let c1 = m(yb, wc).sub(&m(yc, wb)).mul(&I512::from(xa));
    let c2 = m(xb, wc).sub(&m(xc, wb)).mul(&I512::from(ya));
    let c3 = m(xb, yc).sub(&m(xc, yb)).mul(&I512::from(wa));
    c1.sub(&c2).add(&c3).signum()
}

/// Sign of `n·x - d` at a homogeneous point (which side of the plane).
pub(crate) fn side(pl: &Plane, p: &HPoint) -> i32 {
    if p.w == 1 {
        return sgn(pl.eval(&p.p3()));
    }
    let n = pl.n.map(|v| v as f64);
    let d = pl.d as f64;
    let t = [n[0] * p.approx[0], n[1] * p.approx[1], n[2] * p.approx[2]];
    let val = t[0] + t[1] + t[2] - d;
    let bound = ((n[0].abs() + n[1].abs() + n[2].abs()) * p.err
        + 8.0 * EPS * (t[0].abs() + t[1].abs() + t[2].abs() + d.abs()))
        * 1.0625
        + f64::MIN_POSITIVE;
    if val > bound {
        return 1;
    }
    if val < -bound {
        return -1;
    }
    let mut acc = I512::from(pl.d).mul(&I512::from(p.w)).neg();
    for k in 0..3 {
        acc = acc.add(&I512::from(pl.n[k] as i128).mul(&I512::from(p.x[k])));
    }
    acc.signum()
}

/// Compares coordinate `k` of two homogeneous points exactly.
pub(crate) fn cmp_coord(a: &HPoint, b: &HPoint, k: usize) -> Ordering {
    if a.w == b.w {
        return a.x[k].cmp(&b.x[k]);
    }
    let d = a.approx[k] - b.approx[k];
    let bound = (a.err + b.err + 4.0 * EPS * (a.approx[k].abs() + b.approx[k].abs())) * 1.0625
        + f64::MIN_POSITIVE;
    if d > bound {
        return Ordering::Greater;
    }
    if d < -bound {
        return Ordering::Less;
    }
    let l = I512::from(a.x[k]).mul(&I512::from(b.w));
    let r = I512::from(b.x[k]).mul(&I512::from(a.w));
    l.sub(&r).signum().cmp(&0)
}

/// True if two homogeneous points are the same point.
#[cfg(test)]
pub(crate) fn same_point(a: &HPoint, b: &HPoint) -> bool {
    (0..3).all(|k| cmp_coord(a, b, k) == Ordering::Equal)
}

// ---------------------------------------------------------------------------
// 512-bit two's complement integers (exact fallback only)
// ---------------------------------------------------------------------------

/// A 512-bit two's complement integer. Arithmetic wraps; every use keeps
/// magnitudes far below 2^511 (the largest is about 2^340), so results are exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct I512([u64; 8]);

impl From<i128> for I512 {
    fn from(v: i128) -> I512 {
        let fill = if v < 0 { u64::MAX } else { 0 };
        let mut l = [fill; 8];
        l[0] = v as u64;
        l[1] = (v >> 64) as u64;
        I512(l)
    }
}

impl I512 {
    pub(crate) fn add(&self, o: &I512) -> I512 {
        let mut r = [0u64; 8];
        let mut carry = 0u64;
        for i in 0..8 {
            let (s1, c1) = self.0[i].overflowing_add(o.0[i]);
            let (s2, c2) = s1.overflowing_add(carry);
            r[i] = s2;
            carry = (c1 as u64) + (c2 as u64);
        }
        I512(r)
    }
    pub(crate) fn neg(&self) -> I512 {
        let mut r = [0u64; 8];
        for i in 0..8 {
            r[i] = !self.0[i];
        }
        I512(r).add(&I512::from(1))
    }
    pub(crate) fn sub(&self, o: &I512) -> I512 {
        self.add(&o.neg())
    }
    /// Product modulo 2^512 (exact while the true product fits).
    pub(crate) fn mul(&self, o: &I512) -> I512 {
        let mut r = [0u64; 8];
        for i in 0..8 {
            if self.0[i] == 0 {
                continue;
            }
            let mut carry: u128 = 0;
            for j in 0..8 - i {
                let cur = r[i + j] as u128 + (self.0[i] as u128) * (o.0[j] as u128) + carry;
                r[i + j] = cur as u64;
                carry = cur >> 64;
            }
        }
        I512(r)
    }
    pub(crate) fn signum(&self) -> i32 {
        if (self.0[7] as i64) < 0 {
            -1
        } else if self.0.iter().all(|&x| x == 0) {
            0
        } else {
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i512_matches_i128() {
        let vals: [i128; 7] = [
            0,
            1,
            -1,
            12345678901234567,
            -9876543210987654321,
            i64::MAX as i128,
            i64::MIN as i128,
        ];
        for &a in &vals {
            for &b in &vals {
                let p = I512::from(a).mul(&I512::from(b));
                let s = I512::from(a).sub(&I512::from(b));
                assert_eq!(p.signum(), sgn(a.checked_mul(b).unwrap()));
                assert_eq!(s.signum(), sgn(a - b));
            }
        }
        // Large product: (2^120)^2 * 2^90 > 0, and its negation < 0.
        let big = I512::from(1i128 << 120);
        let p = big.mul(&big).mul(&I512::from(1i128 << 90));
        assert_eq!(p.signum(), 1);
        assert_eq!(p.neg().signum(), -1);
        assert_eq!(p.sub(&p).signum(), 0);
    }

    #[test]
    fn homogeneous_orient_matches_explicit() {
        let pr = Proj { i: 0, j: 1, k: 2 };
        let a = HPoint::explicit(&[0, 0, 0]);
        let b = HPoint::explicit(&[10, 0, 0]);
        // (5, 0, 0) as an implicit point with W = 7.
        let m = HPoint::from_hom([35, 0, 0], 7);
        assert_eq!(orient2d(pr, &a, &b, &m), 0);
        let up = HPoint::from_hom([35, 1, 0], 7);
        assert_eq!(orient2d(pr, &a, &b, &up), 1);
        let dn = HPoint::from_hom([35, -1, 0], -7); // normalised to W > 0: y = 1/7
        assert_eq!(orient2d(pr, &a, &b, &dn), 1);
        assert!(same_point(&m, &HPoint::explicit(&[5, 0, 0])));
    }

    #[test]
    fn lpi_is_on_plane_and_segment() {
        let pl = Plane::new(&[0, 0, 3], &[7, 0, 3], &[0, 5, 3]);
        let p = [1, 2, -4];
        let q = [3, 1, 9];
        let (sp, sq) = (pl.eval(&p), pl.eval(&q));
        assert!(sp < 0 && sq > 0);
        let x = lpi(&p, &q, sp, sq);
        assert_eq!(side(&pl, &x), 0);
        assert!((x.approx[2] - 3.0).abs() < 1e-12);
    }
}
