//! A [`CurvePath`] read at any arc length: the curve deform and text on a
//! curve place things with it.

use super::sample::{add, cross, dot, len, mul, sub, V3};
use super::CurvePath;

/// A frame turning about a fixed axis: at angle `a` a vector is
/// `k + c cos a + s sin a`.
#[derive(Clone, Copy)]
struct Turning {
    k: V3,
    c: V3,
    s: V3,
}

impl Turning {
    fn new(v: V3, axis: V3) -> Turning {
        let k = mul(axis, dot(axis, v));
        Turning {
            k,
            c: sub(v, k),
            s: cross(axis, v),
        }
    }
    #[inline]
    fn at(&self, sin: f64, cos: f64) -> V3 {
        [
            self.k[0] + self.c[0] * cos + self.s[0] * sin,
            self.k[1] + self.c[1] * cos + self.s[1] * sin,
            self.k[2] + self.c[2] * cos + self.s[2] * sin,
        ]
    }
}

/// One path segment ready to evaluate.
struct Seg {
    start: f64,
    inv: f64,
    p: V3,
    /// Along the segment, per unit of its fraction.
    d: V3,
    left: Turning,
    up: Turning,
    /// Half the turn from the segment's first frame to its last (0..=pi/2).
    half: f64,
    r0: f64,
    dr: f64,
}

/// The axis and angle (0..=pi) of the rotation from frame `a` to `b`
/// (tangent, left, up).
fn axis_angle(a: [V3; 3], b: [V3; 3]) -> (V3, f64) {
    // R = sum of b_i a_i^T.
    let m = |r: usize, c: usize| (0..3).map(|i| b[i][r] * a[i][c]).sum::<f64>();
    let v = [m(2, 1) - m(1, 2), m(0, 2) - m(2, 0), m(1, 0) - m(0, 1)];
    let (s2, tr) = (len(v), m(0, 0) + m(1, 1) + m(2, 2));
    if s2 > 1e-7 {
        return (mul(v, 1.0 / s2), libm::atan2(s2, tr - 1.0));
    }
    if tr > 0.0 {
        return ([0.0, 0.0, 1.0], 0.0);
    }
    // Half a turn: R + I = 2 k k^T; its largest column is the axis.
    let mut best = [0.0; 3];
    for c in 0..3 {
        let col = [0, 1, 2].map(|r| m(r, c) + f64::from(r == c));
        if dot(col, col) > dot(best, best) {
            best = col;
        }
    }
    (mul(best, 1.0 / len(best)), std::f64::consts::PI)
}

/// `(sin 2h, cos 2h)` for `0 <= h <= pi/2`, by Taylor series (plain
/// arithmetic: the same bits everywhere, and it vectorizes).
#[inline]
fn sincos2(h: f64) -> (f64, f64) {
    let q = h * h;
    let s = h
        * (1.0
            + q * (-1.0 / 6.0
                + q * (1.0 / 120.0
                    + q * (-1.0 / 5040.0
                        + q * (1.0 / 362_880.0
                            + q * (-1.0 / 39_916_800.0
                                + q * (1.0 / 6_227_020_800.0
                                    + q * (-1.0 / 1_307_674_368_000.0))))))));
    let c = 1.0
        + q * (-0.5
            + q * (1.0 / 24.0
                + q * (-1.0 / 720.0
                    + q * (1.0 / 40_320.0
                        + q * (-1.0 / 3_628_800.0
                            + q * (1.0 / 479_001_600.0
                                + q * (-1.0 / 87_178_291_200.0
                                    + q * (1.0 / 20_922_789_888_000.0))))))));
    (2.0 * s * c, 1.0 - 2.0 * s * s)
}

/// A [`CurvePath`] that can be read at any arc length.
pub(crate) struct Rail {
    segs: Vec<Seg>,
    /// Segment holding the start of each of `cells.len()` even pieces.
    cells: Vec<u32>,
    per_cell: f64,
    /// Total length.
    pub length: f64,
    cyclic: bool,
}

/// The curve at one arc length.
#[derive(Clone, Copy)]
pub(crate) struct Station {
    pub p: V3,
    pub left: V3,
    pub up: V3,
    #[cfg_attr(not(feature = "modifiers"), allow(dead_code))]
    pub radius: f64,
}

impl Rail {
    pub fn new(p: &CurvePath) -> Rail {
        let n = p.len();
        let m = p.segments();
        let segs: Vec<Seg> = (0..m)
            .map(|i| {
                let j = (i + 1) % n;
                let fr = |k: usize| [p.tangents[k], p.left[k], p.up[k]];
                let (axis, angle) = axis_angle(fr(i), fr(j));
                Seg {
                    start: p.arc[i],
                    inv: 1.0 / (p.arc[i + 1] - p.arc[i]),
                    p: p.points[i],
                    d: sub(p.points[j], p.points[i]),
                    left: Turning::new(p.left[i], axis),
                    up: Turning::new(p.up[i], axis),
                    half: angle * 0.5,
                    r0: p.radius[i],
                    dr: p.radius[j] - p.radius[i],
                }
            })
            .collect();
        let length = p.length();
        let nc = (2 * m).max(1);
        let mut cells = Vec::with_capacity(nc);
        let mut s = 0usize;
        for c in 0..nc {
            let t = length * c as f64 / nc as f64;
            while s + 1 < m && segs[s + 1].start <= t {
                s += 1;
            }
            cells.push(s as u32);
        }
        Rail {
            segs,
            cells,
            per_cell: nc as f64 / length,
            length,
            cyclic: p.cyclic,
        }
    }

    /// The curve at arc length `t` (wrapped on a cyclic curve, straight on
    /// past an open one's ends). Its frame is orthonormal; `left` x `up` is
    /// the direction.
    #[inline]
    pub fn at(&self, t: f64) -> Station {
        let mut t = t;
        if self.cyclic {
            t -= (t / self.length).floor() * self.length;
        }
        // `as` saturates: below 0 (and NaN) is cell 0.
        let c = ((t * self.per_cell) as usize).min(self.cells.len() - 1);
        let mut i = self.cells[c] as usize;
        while i > 0 && self.segs[i].start > t {
            i -= 1;
        }
        // Nearly always the first or second; many short segments can share a
        // cell, though.
        let end = self.segs.len().min(i + 9);
        while i + 1 < end && self.segs[i + 1].start <= t {
            i += 1;
        }
        if i + 1 == end {
            i += self.segs[i + 1..].partition_point(|s| s.start <= t);
        }
        let s = &self.segs[i];
        let f = (t - s.start) * s.inv;
        let g = f.clamp(0.0, 1.0);
        let (sn, cs) = sincos2(s.half * g);
        Station {
            p: add(s.p, mul(s.d, f)),
            left: s.left.at(sn, cs),
            up: s.up.at(sn, cs),
            radius: s.r0 + s.dr * g,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::{self, Spline, SplineType};

    #[test]
    fn sincos_matches_libm() {
        for i in 0..=1000 {
            let h = std::f64::consts::FRAC_PI_2 * i as f64 / 1000.0;
            let (s, c) = sincos2(h);
            assert!((s - libm::sin(2.0 * h)).abs() < 1e-10, "{h}");
            assert!((c - libm::cos(2.0 * h)).abs() < 1e-10, "{h}");
        }
    }

    #[test]
    fn rail_meets_its_path_and_stays_orthonormal() {
        let pts = [
            [0.0, 0.0, 0.0],
            [2.0, 1.0, 0.5],
            [3.0, -1.0, 2.0],
            [0.5, 0.5, 4.0],
        ];
        for cyclic in [false, true] {
            let mut s = Spline::new(SplineType::Bezier, &pts);
            s.cyclic = cyclic;
            s.points[2].tilt_deg = 200.0;
            s.update_handles();
            let p = curve::path(&s, curve::TwistMode::Minimum, false).unwrap();
            let r = Rail::new(&p);
            for i in 0..p.len() {
                let q = r.at(p.arc[i]);
                assert!(len(sub(q.p, p.points[i])) < 1e-9);
                assert!(len(sub(q.up, p.up[i])) < 1e-6, "{i}");
                assert!(len(sub(q.left, p.left[i])) < 1e-6);
            }
            for i in 0..500 {
                let q = r.at((i as f64 / 400.0 - 0.1) * r.length);
                assert!((len(q.up) - 1.0).abs() < 1e-8);
                assert!((len(q.left) - 1.0).abs() < 1e-8);
                assert!(dot(q.up, q.left).abs() < 1e-8);
            }
        }
    }
}
