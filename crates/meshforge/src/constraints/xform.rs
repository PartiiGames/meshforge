//! Small `f64` affine transforms for the constraint solver. Everything here
//! uses `+ - * /`, `sqrt` and `libm`, so native and wasm32 give the same
//! bits.

use crate::math::Mat4;

/// A 3-vector.
pub(crate) type V3 = [f64; 3];
/// A 3x3 matrix, column-major.
pub(crate) type M3 = [V3; 3];

pub(crate) const I3: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

#[inline]
pub(crate) fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
pub(crate) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
pub(crate) fn mul(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
pub(crate) fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub(crate) fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
#[inline]
pub(crate) fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}
/// Unit vector, or `None` when `a` is (nearly) zero or not finite.
#[inline]
pub(crate) fn unit(a: V3) -> Option<V3> {
    let l = len(a);
    (l > 1e-150 && l.is_finite()).then(|| mul(a, 1.0 / l))
}
/// The part of `a` across the unit vector `u`.
#[inline]
pub(crate) fn across(a: V3, u: V3) -> V3 {
    sub(a, mul(u, dot(a, u)))
}

/// A unit vector across the unit vector `u`: `prefer`'s part across it, or
/// the coordinate axis furthest from `u` when that vanishes.
pub(crate) fn perpendicular(u: V3, prefer: V3) -> V3 {
    let p = across(prefer, u);
    if dot(p, p) > 1e-12 * dot(prefer, prefer) {
        if let Some(p) = unit(p) {
            return p;
        }
    }
    let mut k = 0;
    for i in 1..3 {
        if u[i].abs() < u[k].abs() {
            k = i;
        }
    }
    unit(across(I3[k], u)).unwrap_or(I3[(k + 1) % 3])
}

#[inline]
pub(crate) fn m3_vec(m: &M3, v: V3) -> V3 {
    std::array::from_fn(|r| m[0][r] * v[0] + m[1][r] * v[1] + m[2][r] * v[2])
}
/// `mᵀ v`.
#[inline]
pub(crate) fn m3_tvec(m: &M3, v: V3) -> V3 {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}
#[inline]
pub(crate) fn m3_mul(a: &M3, b: &M3) -> M3 {
    [m3_vec(a, b[0]), m3_vec(a, b[1]), m3_vec(a, b[2])]
}
#[inline]
pub(crate) fn m3_t(m: &M3) -> M3 {
    std::array::from_fn(|c| std::array::from_fn(|r| m[r][c]))
}
pub(crate) fn m3_det(m: &M3) -> f64 {
    dot(m[0], cross(m[1], m[2]))
}
/// Inverse transpose, or `None` when singular.
fn m3_inv_t(m: &M3) -> Option<M3> {
    let c = [cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1])];
    let d = dot(m[0], c[0]);
    (d.abs() > 1e-280 && d.is_finite()).then(|| c.map(|x| mul(x, 1.0 / d)))
}

/// The matrix with columns `x`, `y`, `x × y` for orthogonal unit `x`, `y`.
pub(crate) fn frame(x: V3, y: V3) -> M3 {
    [x, y, cross(x, y)]
}

/// Rotation by `angle` radians about the unit vector `u`.
pub(crate) fn axis_angle(u: V3, angle: f64) -> M3 {
    let (s, c) = (libm::sin(angle), libm::cos(angle));
    let k = 1.0 - c;
    let [x, y, z] = u;
    [
        [c + x * x * k, y * x * k + z * s, z * x * k - y * s],
        [x * y * k - z * s, c + y * y * k, z * y * k + x * s],
        [x * z * k + y * s, y * z * k - x * s, c + z * z * k],
    ]
}

/// The smallest rotation turning the unit vector `a` onto the unit vector
/// `b`; opposite vectors turn about [`perpendicular`]`(a, prefer)`.
pub(crate) fn swing(a: V3, b: V3, prefer: V3) -> M3 {
    let v = cross(a, b);
    let c = dot(a, b);
    if c > -1.0 + 1e-14 {
        // R = I + [v]× + [v]×² k, k = 1 / (1 + c) = (1 - c) / |v|²: each
        // where it loses no digits.
        let k = if c > 0.0 {
            1.0 / (1.0 + c)
        } else {
            (1.0 - c) / dot(v, v)
        };
        let [x, y, z] = v;
        return [
            [c + x * x * k, x * y * k + z, x * z * k - y],
            [x * y * k - z, c + y * y * k, y * z * k + x],
            [x * z * k + y, y * z * k - x, c + z * z * k],
        ];
    }
    // Half a turn: 2 u uᵀ - I.
    let u = perpendicular(a, prefer);
    std::array::from_fn(|i| {
        std::array::from_fn(|r| 2.0 * u[r] * u[i] - if r == i { 1.0 } else { 0.0 })
    })
}

/// The rotation in `m`: its columns scaled to unit length, then the nearest
/// rotation to that (polar decomposition). A mirrored `m` gives the
/// rotation of `-m`; a collapsed axis is rebuilt from the other two.
pub(crate) fn rotation_of(m: &M3) -> M3 {
    let mut c: [Option<V3>; 3] = [unit(m[0]), unit(m[1]), unit(m[2])];
    if c.iter().any(Option::is_none) {
        for i in 0..3 {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            if let (None, Some(a), Some(b)) = (c[i], c[j], c[k]) {
                c[i] = unit(cross(a, b));
            }
        }
        for i in 0..3 {
            if c[i].is_none() {
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                c[i] = Some(match (c[j], c[k]) {
                    (Some(a), Some(b)) => unit(cross(a, b)).unwrap_or(perpendicular(a, I3[i])),
                    (Some(a), None) | (None, Some(a)) => perpendicular(a, I3[i]),
                    (None, None) => I3[i],
                });
            }
        }
    }
    let mut x: M3 = std::array::from_fn(|i| c[i].unwrap_or(I3[i]));
    if m3_det(&x) < 0.0 {
        x = x.map(|v| mul(v, -1.0));
    }
    // Newton's iteration for the orthogonal polar factor (quadratic).
    for _ in 0..24 {
        let Some(it) = m3_inv_t(&x) else {
            return I3;
        };
        let mut change = 0.0f64;
        for i in 0..3 {
            for r in 0..3 {
                let n = 0.5 * (x[i][r] + it[i][r]);
                change = change.max((n - x[i][r]).abs());
                x[i][r] = n;
            }
        }
        if change < 1e-15 {
            break;
        }
    }
    x
}

/// Unit quaternion `[x, y, z, w]`, `w >= 0`, of a rotation matrix.
pub(crate) fn quat_of(m: &M3) -> [f64; 4] {
    let t = m[0][0] + m[1][1] + m[2][2];
    let mut q = if t > 0.0 {
        let s = (t + 1.0).sqrt() * 2.0;
        [
            (m[1][2] - m[2][1]) / s,
            (m[2][0] - m[0][2]) / s,
            (m[0][1] - m[1][0]) / s,
            0.25 * s,
        ]
    } else {
        let mut i = 0;
        if m[1][1] > m[0][0] {
            i = 1;
        }
        if m[2][2] > m[i][i] {
            i = 2;
        }
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        let s = (1.0 + m[i][i] - m[j][j] - m[k][k]).max(0.0).sqrt() * 2.0;
        let mut q = [0.0; 4];
        q[i] = 0.25 * s;
        q[j] = (m[i][j] + m[j][i]) / s;
        q[k] = (m[k][i] + m[i][k]) / s;
        q[3] = (m[j][k] - m[k][j]) / s;
        q
    };
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let s = if q[3] < 0.0 { -1.0 / l } else { 1.0 / l };
    q = q.map(|x| x * s);
    q
}

/// `r` with its angle scaled by `t` (the short way round).
pub(crate) fn rotation_power(r: &M3, t: f64) -> M3 {
    let q = quat_of(r);
    let v = [q[0], q[1], q[2]];
    let s = len(v);
    match unit(v) {
        Some(u) if s > 1e-12 => axis_angle(u, 2.0 * libm::atan2(s, q[3]) * t),
        _ => I3,
    }
}

/// `Rz · Ry · Rx` for angles in radians.
pub(crate) fn from_euler(e: V3) -> M3 {
    let (sx, cx) = (libm::sin(e[0]), libm::cos(e[0]));
    let (sy, cy) = (libm::sin(e[1]), libm::cos(e[1]));
    let (sz, cz) = (libm::sin(e[2]), libm::cos(e[2]));
    [
        [cy * cz, cy * sz, -sy],
        [sx * sy * cz - cx * sz, sx * sy * sz + cx * cz, sx * cy],
        [cx * sy * cz + sx * sz, cx * sy * sz - sx * cz, cx * cy],
    ]
}

/// Angles in radians of `Rz · Ry · Rx`, the one of the two solutions with
/// the smaller sum of magnitudes (in gimbal lock Z is 0).
pub(crate) fn to_euler(m: &M3) -> V3 {
    let cy = (m[0][0] * m[0][0] + m[0][1] * m[0][1]).sqrt();
    if cy <= 1e-9 {
        return [
            libm::atan2(-m[2][1], m[1][1]),
            libm::atan2(-m[0][2], cy),
            0.0,
        ];
    }
    let a = [
        libm::atan2(m[1][2], m[2][2]),
        libm::atan2(-m[0][2], cy),
        libm::atan2(m[0][1], m[0][0]),
    ];
    let b = [
        libm::atan2(-m[1][2], -m[2][2]),
        libm::atan2(-m[0][2], -cy),
        libm::atan2(-m[0][1], -m[0][0]),
    ];
    let mag = |e: V3| e[0].abs() + e[1].abs() + e[2].abs();
    if mag(b) < mag(a) {
        b
    } else {
        a
    }
}

/// An affine transform: `p -> m p + t`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Xf {
    pub(crate) m: M3,
    pub(crate) t: V3,
}

impl Xf {
    pub(crate) const ID: Xf = Xf { m: I3, t: [0.0; 3] };

    pub(crate) fn from_mat4(a: &Mat4) -> Xf {
        Xf {
            m: std::array::from_fn(|c| std::array::from_fn(|r| a[c * 4 + r] as f64)),
            t: [a[12] as f64, a[13] as f64, a[14] as f64],
        }
    }

    pub(crate) fn to_mat4(self) -> Mat4 {
        let mut o = [0.0f32; 16];
        for c in 0..3 {
            for r in 0..3 {
                o[c * 4 + r] = self.m[c][r] as f32;
            }
            o[12 + c] = self.t[c] as f32;
        }
        o[15] = 1.0;
        o
    }

    pub(crate) fn point(&self, p: V3) -> V3 {
        add(m3_vec(&self.m, p), self.t)
    }

    /// `self · b` (apply `b` first).
    pub(crate) fn then(&self, b: &Xf) -> Xf {
        Xf {
            m: m3_mul(&self.m, &b.m),
            t: self.point(b.t),
        }
    }

    /// The inverse; `None` when singular.
    pub(crate) fn inverse(&self) -> Option<Xf> {
        let m = m3_t(&m3_inv_t(&self.m)?);
        Some(Xf {
            m,
            t: mul(m3_vec(&m, self.t), -1.0),
        })
    }

    /// Column lengths.
    pub(crate) fn size(&self) -> V3 {
        [len(self.m[0]), len(self.m[1]), len(self.m[2])]
    }

    /// From `self` to `b` by `t` in 0..=1: translation and stretch
    /// (`Rᵀ·m`, scale and shear) linearly, rotation along the short arc.
    pub(crate) fn blend(&self, b: &Xf, t: f64) -> Xf {
        let (ra, rb) = (rotation_of(&self.m), rotation_of(&b.m));
        let (sa, sb) = (m3_mul(&m3_t(&ra), &self.m), m3_mul(&m3_t(&rb), &b.m));
        let step = rotation_power(&m3_mul(&m3_t(&ra), &rb), t);
        let s: M3 =
            std::array::from_fn(|c| std::array::from_fn(|r| sa[c][r] + (sb[c][r] - sa[c][r]) * t));
        Xf {
            m: m3_mul(&m3_mul(&ra, &step), &s),
            t: add(self.t, mul(sub(b.t, self.t), t)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: &M3, b: &M3, e: f64) -> bool {
        (0..3).all(|c| (0..3).all(|r| (a[c][r] - b[c][r]).abs() <= e))
    }

    #[test]
    fn euler_round_trip_and_gimbal() {
        for e in [
            [0.3, -0.7, 1.1],
            [-2.0, 0.4, 0.1],
            [0.0, 1.5, -3.0],
            [0.5, std::f64::consts::FRAC_PI_2, 0.2],
            [0.5, -std::f64::consts::FRAC_PI_2, 0.2],
        ] {
            let m = from_euler(e);
            assert!(near(&from_euler(to_euler(&m)), &m, 1e-9), "{e:?}");
        }
    }

    #[test]
    fn rotations_from_scaled_mirrored_and_flat_matrices() {
        let r = from_euler([0.4, 0.2, -1.0]);
        let s = [mul(r[0], 2.0), mul(r[1], 0.5), mul(r[2], 3.0)];
        assert!(near(&rotation_of(&s), &r, 1e-12));
        let n = s.map(|c| mul(c, -1.0));
        assert!(near(&rotation_of(&n), &r, 1e-12));
        let f = [s[0], s[1], [0.0; 3]];
        assert!(near(&rotation_of(&f), &r, 1e-12));
        for m in [
            [[0.0; 3]; 3],
            [r[0], [0.0; 3], [0.0; 3]],
            [r[0], r[0], r[0]],
        ] {
            let q = rotation_of(&m);
            assert!((m3_det(&q) - 1.0).abs() < 1e-9, "{m:?} -> {q:?}");
        }
    }

    #[test]
    fn swing_powers_and_quats() {
        let a = unit([1.0, 2.0, -0.5]).unwrap();
        let b = unit([-0.3, 0.1, 0.9]).unwrap();
        let s = swing(a, b, I3[0]);
        assert!(len(sub(m3_vec(&s, a), b)) < 1e-12);
        let h = swing(a, mul(a, -1.0), I3[0]);
        assert!(len(add(m3_vec(&h, a), a)) < 1e-9);
        assert!((m3_det(&h) - 1.0).abs() < 1e-9);
        // All but half a turn: still a rotation that takes a to b.
        for e in [1e-1, 1e-3, 1e-5, 1e-6, 3e-7] {
            let b = unit(add(mul(a, -1.0), mul(perpendicular(a, I3[1]), e))).unwrap();
            let s = swing(a, b, I3[0]);
            assert!(len(sub(m3_vec(&s, a), b)) < 1e-9, "{e}");
            assert!((m3_det(&s) - 1.0).abs() < 1e-9, "{e}");
        }
        let half = rotation_power(&s, 0.5);
        assert!(near(&m3_mul(&half, &half), &s, 1e-12));
    }
}
