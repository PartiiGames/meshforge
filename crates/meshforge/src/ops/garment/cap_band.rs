//! The band's shape for a cap: round (the default), an oval from its half
//! axes, or any closed curve round the head's axis ([`BandShape`]).
//!
//! The cap is shaped as for a round band of the pattern's band length and
//! carried onto the band's shape by a radial map: the point at azimuth θ
//! (towards +X from the front, +Z) and distance ρ from the Y axis goes to
//! ρ · R(θ) / r, `R(θ)` the band curve's distance from the axis at θ and
//! `r` the round band's radius. The head form and the hat block are
//! mapped the same way, so a cap on an oval band is shaped on an oval
//! head and blocked on an oval block. The curve is scaled to the
//! pattern's band length (its shape is what it gives, not its size), and
//! band points are placed at equal lengths along it.

use super::GarmentError;
use std::f64::consts::PI;

/// Azimuth samples of a band curve's radius.
const SAMPLES: usize = 1440;

/// The band's shape (seen from above; X sideways, Z front).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum BandShape {
    /// A circle (the default).
    #[default]
    Round,
    /// An ellipse with these half axes (m): sideways (X), front to back (Z).
    Oval {
        /// Half axis sideways (X).
        half_x: f64,
        /// Half axis front to back (Z).
        half_z: f64,
    },
    /// A closed curve, `[x, z]` points in order round the Y axis (either
    /// way), the axis inside it and every ray from the axis crossing it
    /// once (star-shaped), 8..=10000 points.
    Curve(Vec<[f64; 2]>),
}

/// A band shape scaled to a band length: its radius over azimuth.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Band {
    /// `R(θ)` at `θ = 2π k / SAMPLES` (empty: round).
    radius: Vec<f64>,
    /// The round band's radius: length / 2π.
    pub r: f64,
    /// Arc length along the curve at each sample (and the total last).
    arc: Vec<f64>,
    /// The curve's scale applied to fit the length (1 when round).
    pub scale: f64,
}

/// The first crossing of the ray at azimuth `t` (from +Z towards +X) with
/// the closed polyline `pts`: its distance from the axis.
fn ray_hit(pts: &[[f64; 2]], t: f64) -> Option<f64> {
    let d = [libm::sin(t), libm::cos(t)];
    let mut best: Option<f64> = None;
    for k in 0..pts.len() {
        let (a, b) = (pts[k], pts[(k + 1) % pts.len()]);
        let e = [b[0] - a[0], b[1] - a[1]];
        let den = d[0] * e[1] - d[1] * e[0];
        if den.abs() < 1e-300 {
            continue;
        }
        // a + e u = d s
        let s = (a[0] * e[1] - a[1] * e[0]) / den;
        let u = (a[0] * d[1] - a[1] * d[0]) / den;
        if s > 0.0 && (-1e-12..=1.0 + 1e-12).contains(&u) {
            best = Some(best.map_or(s, |b: f64| b.max(s)));
        }
    }
    best
}

impl BandShape {
    /// Checks the shape: an oval's half axes positive, a curve of
    /// 8..=10000 finite points within 10 m going once round the Y axis
    /// (every ray crossing it once), and in both the largest distance
    /// from the axis at most 4x the smallest. `BadOption("band_shape")`
    /// otherwise.
    pub fn validate(&self) -> Result<(), GarmentError> {
        sample(self).map(|_| ())
    }
}

/// The checked shape's distance from the axis at each of [`SAMPLES`]
/// azimuths, unscaled (`None`: round); see [`BandShape::validate`].
fn sample(shape: &BandShape) -> Result<Option<Vec<f64>>, GarmentError> {
    let bad = |why: String| Err(GarmentError::BadOption("band_shape", why));
    let pts: Vec<[f64; 2]> = match shape {
        BandShape::Round => return Ok(None),
        &BandShape::Oval { half_x, half_z } => {
            if !(half_x.is_finite() && half_z.is_finite() && half_x > 0.0 && half_z > 0.0) || half_x.max(half_z) > 4.0 * half_x.min(half_z) {
                return bad(format!("half axes must be positive and within 4x of each other, got {half_x} and {half_z}"));
            }
            (0..SAMPLES)
                .map(|k| {
                    let t = 2.0 * PI * k as f64 / SAMPLES as f64;
                    [half_x * libm::sin(t), half_z * libm::cos(t)]
                })
                .collect()
        }
        BandShape::Curve(p) => {
            if p.len() < 8 || p.len() > 10_000 {
                return bad(format!("a curve needs 8..=10000 points, got {}", p.len()));
            }
            if p.iter().flatten().any(|c| !c.is_finite() || c.abs() > 10.0) {
                return bad("curve points must be finite and within 10 m".into());
            }
            p.clone()
        }
    };
    let mut radius = Vec::with_capacity(SAMPLES);
    for k in 0..SAMPLES {
        let t = 2.0 * PI * k as f64 / SAMPLES as f64;
        match ray_hit(&pts, t) {
            Some(s) if s > 1e-6 => radius.push(s),
            _ => return bad(format!("the curve does not go round the Y axis (no crossing at azimuth {:.1}°)", t.to_degrees())),
        }
    }
    // Star-shaped: the sampled curve's turn is one full turn and it
    // never runs back in azimuth. Checked by every ray crossing once.
    if let BandShape::Curve(p) = shape {
        let n = p.len();
        let mut turn = 0.0;
        for k in 0..n {
            let (a, b) = (p[k], p[(k + 1) % n]);
            let da = libm::atan2(a[0] * b[1] - a[1] * b[0], a[0] * b[0] + a[1] * b[1]);
            turn += da;
            if da.abs() < 1e-15 && (a[0] - b[0]).abs() + (a[1] - b[1]).abs() > 0.0 {
                return bad(format!("curve points {k} and {} are on one ray from the axis", (k + 1) % n));
            }
        }
        if (turn.abs() - 2.0 * PI).abs() > 1e-6 {
            return bad("the curve must go once round the Y axis".into());
        }
        let sgn = turn.signum();
        for k in 0..n {
            let (a, b) = (p[k], p[(k + 1) % n]);
            if libm::atan2(a[0] * b[1] - a[1] * b[0], a[0] * b[0] + a[1] * b[1]) * sgn <= 0.0 {
                return bad(format!("the curve turns back round the axis at point {k}: a ray from the axis must cross it once"));
            }
        }
        // The oval's limit: the radial map stretches the head form and
        // the block by R(θ) / r, so a very uneven band would tear them.
        let (lo, hi) = radius.iter().fold((f64::MAX, 0.0f64), |(l, h), &q| (l.min(q), h.max(q)));
        if hi > 4.0 * lo {
            return bad(format!("the curve's distance from the axis must stay within 4x (it goes from {lo:.4} to {hi:.4} m)"));
        }
    }
    Ok(Some(radius))
}

impl Band {
    /// `shape` scaled to a band `length` long (m).
    pub(crate) fn new(shape: &BandShape, length: f64) -> Result<Band, GarmentError> {
        let r = length / (2.0 * PI);
        let Some(mut radius) = sample(shape)? else {
            return Ok(Band { radius: Vec::new(), r, arc: Vec::new(), scale: 1.0 });
        };
        let at = |k: usize| {
            let t = 2.0 * PI * k as f64 / SAMPLES as f64;
            let q = radius[k % SAMPLES];
            [q * libm::sin(t), q * libm::cos(t)]
        };
        let mut arc = vec![0.0; SAMPLES + 1];
        for k in 0..SAMPLES {
            let (a, b) = (at(k), at(k + 1));
            arc[k + 1] = arc[k] + ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
        }
        let scale = length / arc[SAMPLES];
        for q in &mut radius {
            *q *= scale;
        }
        for a in &mut arc {
            *a *= scale;
        }
        Ok(Band { radius, r, arc, scale })
    }

    /// Round.
    pub(crate) fn round(&self) -> bool {
        self.radius.is_empty()
    }

    /// `R(θ) / r` at azimuth `t` (from +Z towards +X).
    pub(crate) fn k(&self, t: f64) -> f64 {
        if self.round() {
            return 1.0;
        }
        let u = (t / (2.0 * PI)).rem_euclid(1.0) * SAMPLES as f64;
        let i = (u as usize).min(SAMPLES - 1);
        let f = u - i as f64;
        (self.radius[i] * (1.0 - f) + self.radius[(i + 1) % SAMPLES] * f) / self.r
    }

    /// The azimuth `s` along the band (0 at the front, towards +X), as a
    /// share of the whole: on a round band `2π s`.
    pub(crate) fn azimuth_at(&self, s: f64) -> f64 {
        if self.round() {
            return 2.0 * PI * s;
        }
        let want = s.rem_euclid(1.0) * self.arc[SAMPLES];
        let i = self.arc.partition_point(|&a| a <= want).clamp(1, SAMPLES) - 1;
        let span = self.arc[i + 1] - self.arc[i];
        let f = if span > 0.0 { (want - self.arc[i]) / span } else { 0.0 };
        2.0 * PI * (i as f64 + f) / SAMPLES as f64 + 2.0 * PI * (s - s.rem_euclid(1.0))
    }

    /// The round space's point `q` (Y up) on the band's shape.
    pub(crate) fn map(&self, q: [f64; 3]) -> [f64; 3] {
        if self.round() {
            return q;
        }
        let k = self.k(libm::atan2(q[0], q[2]));
        [q[0] * k, q[1], q[2] * k]
    }

    /// The inverse of [`Band::map`].
    pub(crate) fn unmap(&self, q: [f64; 3]) -> [f64; 3] {
        if self.round() {
            return q;
        }
        let k = self.k(libm::atan2(q[0], q[2]));
        [q[0] / k, q[1], q[2] / k]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_oval_band_has_the_length_and_the_axes_ratio() {
        // hatlab-like: 95 x 110 mm half axes, perimeter about 0.6449 m.
        let b = Band::new(&BandShape::Oval { half_x: 0.095, half_z: 0.110 }, 0.6449).unwrap();
        assert!((b.scale - 1.0).abs() < 2e-3, "{}", b.scale);
        assert!((b.k(0.0) * b.r - 0.110 * b.scale).abs() < 1e-6);
        assert!((b.k(PI / 2.0) * b.r - 0.095 * b.scale).abs() < 1e-6);
        let q = [0.03, 0.02, -0.07];
        let p = b.unmap(b.map(q));
        assert!(q.iter().zip(&p).all(|(a, b)| (a - b).abs() < 1e-12));
        // Equal lengths along the band.
        let n = 64;
        let pts: Vec<[f64; 2]> = (0..n)
            .map(|k| {
                let t = b.azimuth_at(k as f64 / n as f64);
                let rr = b.k(t) * b.r;
                [rr * libm::sin(t), rr * libm::cos(t)]
            })
            .collect();
        let seg: Vec<f64> = (0..n).map(|k| ((pts[k][0] - pts[(k + 1) % n][0]).powi(2) + (pts[k][1] - pts[(k + 1) % n][1]).powi(2)).sqrt()).collect();
        let (lo, hi) = seg.iter().fold((f64::MAX, 0.0f64), |(l, h), &s| (l.min(s), h.max(s)));
        assert!(hi / lo < 1.002, "{lo} {hi}");
    }

    #[test]
    fn a_curve_must_go_round_the_axis_once() {
        let off: Vec<[f64; 2]> = (0..16).map(|k| {
            let t = 2.0 * PI * k as f64 / 16.0;
            [1.0 + 0.1 * libm::sin(t), 0.1 * libm::cos(t)]
        }).collect();
        assert!(matches!(Band::new(&BandShape::Curve(off), 0.6), Err(GarmentError::BadOption("band_shape", _))));
        let ok: Vec<[f64; 2]> = (0..16).map(|k| {
            let t = -2.0 * PI * k as f64 / 16.0;
            [0.1 * libm::sin(t), 0.12 * libm::cos(t)]
        }).collect();
        let b = Band::new(&BandShape::Curve(ok), 0.6).unwrap();
        assert!(!b.round());
        assert!(Band::new(&BandShape::Oval { half_x: 0.0, half_z: 0.1 }, 0.6).is_err());
        // Within 4x, as an oval: a 10 x 1 ellipse as a curve is refused.
        let thin: Vec<[f64; 2]> = (0..64).map(|k| {
            let t = 2.0 * PI * k as f64 / 64.0;
            [0.2 * libm::sin(t), 0.02 * libm::cos(t)]
        }).collect();
        let e = BandShape::Curve(thin).validate().unwrap_err();
        assert!(matches!(&e, GarmentError::BadOption("band_shape", w) if w.contains("within 4x")), "{e:?}");
        assert!(BandShape::Oval { half_x: 0.095, half_z: 0.110 }.validate().is_ok());
    }
}
