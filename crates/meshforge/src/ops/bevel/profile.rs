//! The bevel profile: a quarter superellipse sampled at equal arc length.
//!
//! A profile runs from `L` to `R` across a bevel. With the control point
//! `C` (the original corner the bevel cuts off) and the centre
//! `O = L + R - C`, a profile point is `O + (L - O) x + (R - O) y` where
//! `(x, y)` lies on the unit superellipse `x^e + y^e = 1` in the first
//! quadrant, from `(1, 0)` to `(0, 1)`. The curve is tangent to `L - C`'s
//! plane at `L` and to `R - C`'s at `R`, so it meets both faces smoothly.
//!
//! The user-facing `profile` in `[0, 1]` is the squared position of the
//! midpoint along the diagonal: the midpoint is `O + (C - O) sqrt(profile)`.
//! That gives the exponent `e = 2 ln 2 / -ln(profile)`:
//!
//! | profile | exponent | shape |
//! |---|---|---|
//! | 0.5 | 2 | circular arc (for a right angle) |
//! | 0.25 | 1 | straight chamfer |
//! | -> 1 | -> inf | square: through the corner `C` |
//! | -> 0 | -> 0 | inverted: through the centre `O` |

use std::f32::consts::FRAC_PI_2;

/// Exponent of the superellipse for a user profile value.
pub(crate) fn exponent(profile: f32) -> f32 {
    let p = profile.clamp(1e-4, 1.0 - 1e-4);
    2.0 * std::f32::consts::LN_2 / -p.ln()
}

/// Radius of the unit superellipse with exponent `e` in direction `theta`
/// (first quadrant). Written so that huge or tiny exponents do not overflow.
fn radius(e: f32, theta: f32) -> f32 {
    let (s, c) = theta.sin_cos();
    let (c, s) = (c.max(0.0), s.max(0.0));
    let m = c.max(s);
    if m <= 0.0 {
        return 0.0;
    }
    let sum = (c / m).powf(e) + (s / m).powf(e);
    1.0 / (m * sum.powf(1.0 / e))
}

/// Sample table for one bevel call: `segments + 1` points `(x, y)` from
/// `(1, 0)` to `(0, 1)`, equally spaced by arc length in the unit frame, plus
/// the "flat" parameter `u = y / (x + y)` of each (where the point's ray from
/// the centre crosses the chord), used to lay out vertex patches.
#[derive(Clone, Debug)]
pub(crate) struct ProfileTable {
    pub(crate) e: f32,
    pub(crate) xy: Vec<[f32; 2]>,
    pub(crate) u: Vec<f32>,
}

impl ProfileTable {
    pub(crate) fn new(profile: f32, segments: u32) -> Self {
        let e = exponent(profile);
        let seg = segments.max(1) as usize;
        let n = (64 * seg).max(512);
        // Dense polyline by angle, then resample at equal arc length.
        let pts: Vec<[f32; 2]> = (0..=n)
            .map(|i| {
                let t = FRAC_PI_2 * i as f32 / n as f32;
                let r = radius(e, t);
                let (s, c) = t.sin_cos();
                [r * c, r * s]
            })
            .collect();
        let mut cum = vec![0.0f32; n + 1];
        for i in 1..=n {
            let (a, b) = (pts[i - 1], pts[i]);
            cum[i] = cum[i - 1] + ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        }
        let total = cum[n];
        let mut xy = Vec::with_capacity(seg + 1);
        let mut k = 0usize;
        for j in 0..=seg {
            if j == 0 {
                xy.push([1.0, 0.0]);
                continue;
            }
            if j == seg {
                xy.push([0.0, 1.0]);
                continue;
            }
            let target = total * j as f32 / seg as f32;
            while k + 1 < n && cum[k + 1] < target {
                k += 1;
            }
            let span = (cum[k + 1] - cum[k]).max(1e-12);
            let t = ((target - cum[k]) / span).clamp(0.0, 1.0);
            let (a, b) = (pts[k], pts[k + 1]);
            xy.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        }
        // Symmetrise (the curve is symmetric about the diagonal).
        for j in 0..=seg / 2 {
            let (a, b) = (xy[j], xy[seg - j]);
            let x = 0.5 * (a[0] + b[1]);
            let y = 0.5 * (a[1] + b[0]);
            xy[j] = [x, y];
            xy[seg - j] = [y, x];
        }
        let u = xy
            .iter()
            .enumerate()
            .map(|(j, p)| {
                let s = p[0] + p[1];
                if s > 1e-9 {
                    p[1] / s
                } else {
                    j as f32 / seg as f32
                }
            })
            .collect();
        ProfileTable { e, xy, u }
    }

    pub(crate) fn segments(&self) -> usize {
        self.xy.len() - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponents() {
        assert!((exponent(0.5) - 2.0).abs() < 1e-5);
        assert!((exponent(0.25) - 1.0).abs() < 1e-5);
        assert!(exponent(1.0) > 1000.0);
        assert!(exponent(0.0) < 0.2);
    }

    #[test]
    fn circle_is_equal_arc() {
        let t = ProfileTable::new(0.5, 6);
        for (j, p) in t.xy.iter().enumerate() {
            assert!((p[0].hypot(p[1]) - 1.0).abs() < 1e-3, "{p:?}");
            let ang = p[1].atan2(p[0]);
            assert!((ang - FRAC_PI_2 * j as f32 / 6.0).abs() < 2e-3);
        }
        assert!((t.u[3] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn chamfer_is_straight_and_square_hits_corner() {
        let t = ProfileTable::new(0.25, 4);
        for p in &t.xy {
            assert!((p[0] + p[1] - 1.0).abs() < 1e-3);
        }
        let t = ProfileTable::new(1.0, 2);
        assert!((t.xy[1][0] - 1.0).abs() < 1e-2 && (t.xy[1][1] - 1.0).abs() < 1e-2);
    }
}
