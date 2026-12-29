//! Text on a curve: every glyph set as a whole, with the middle of its
//! width on the curve, turned to the curve's direction there.

use super::{build_placed, Align, Font, TextBuild, TextError, TextOptions};
use crate::curve::rail::Rail;
use crate::curve::sample::f3;
use crate::curve::{self, Curve};
use crate::math::Point3;

/// Output of [`build_text_on_curve`].
#[derive(Clone, Debug)]
pub struct CurveText {
    /// The text, as [`super::build_text`] returns it (`width` and `height`
    /// are those of the text before it was laid along the curve).
    pub build: TextBuild,
    /// The curve's length.
    pub curve_length: f32,
    /// How far the text reaches past an open curve's ends, both ends
    /// together (0: it fits).
    pub overhang: f32,
}

/// [`super::build_text`] along `curve`'s first spline: letters read in the
/// curve's direction and stand to its left, their front towards its `up`
/// (on a curve in the XY plane: +Z). `align` places each line at the
/// curve's start, middle or end, moved on by `offset`; `valign` moves the
/// text across the curve (`Baseline` stands on it). Glyphs keep their
/// shape; past an open curve's ends they go on straight, on a cyclic curve
/// they wrap. `None` when the spline has fewer than two distinct points.
pub fn build_text_on_curve(
    text: &str,
    font: &Font,
    o: &TextOptions,
    curve: &Curve,
    offset: f32,
) -> Option<Result<CurveText, TextError>> {
    let path = curve::path(curve.splines.first()?, curve.twist, curve.flat)?;
    let rail = Rail::new(&path);
    // Where the layout's x = 0 sits on the curve.
    let zero = offset as f64
        + match o.align {
            Align::Left => 0.0,
            Align::Center => rail.length * 0.5,
            Align::Right => rail.length,
        };
    let place = |pts: &mut [Point3], mid: f64| {
        let s = rail.at(zero + mid);
        let (l, u) = (s.left, s.up);
        let t = curve::sample::cross(l, u);
        for p in pts {
            let (x, y, z) = (p[0] as f64 - mid, p[1] as f64, p[2] as f64);
            *p = f3([
                s.p[0] + t[0] * x + l[0] * y + u[0] * z,
                s.p[1] + t[1] * x + l[1] * y + u[1] * z,
                s.p[2] + t[2] * x + l[2] * y + u[2] * z,
            ]);
        }
    };
    let build = match build_placed(text, font, o, Some(&place)) {
        Ok(b) => b,
        Err(e) => return Some(Err(e)),
    };
    let w = build.width as f64;
    let start = zero
        - match o.align {
            Align::Left => 0.0,
            Align::Center => 0.5 * w,
            Align::Right => w,
        };
    let overhang = if path.cyclic {
        (w - rail.length).max(0.0)
    } else {
        (-start).max(0.0) + (start + w - rail.length).max(0.0)
    };
    // Rounding is not an overhang.
    let overhang = if overhang > 1e-6 * rail.length {
        overhang
    } else {
        0.0
    };
    Some(Ok(CurveText {
        build,
        curve_length: rail.length as f32,
        overhang: overhang as f32,
    }))
}
