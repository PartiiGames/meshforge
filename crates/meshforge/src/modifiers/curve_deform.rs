//! The curve deform: a mesh laid along a curve.
//!
//! The vertex coordinate along `axis` becomes the arc length on the
//! curve's first spline; the two others become offsets to the left of and
//! up from the curve there, turned by its tilt and scaled by its radius.
//! Conventions as Blender 5.0.1 shows them (black box, its Python API):
//!
//! | axis | along | left | up |
//! |---|---|---|---|
//! | `x` | x | y | z |
//! | `y` | y | z | x |
//! | `z` | z | x | y |
//! | `-x` | -x | -z | -y |
//! | `-y` | -y | -x | -z |
//! | `-z` | -z | -y | -x |
//!
//! The coordinate is taken as it is, from the scene's origin; `bounds`
//! takes it from the mesh's own start (`x - min`, `max - x` on a negative axis).
//! `stretch` multiplies it by the curve's length, so with `bounds` the mesh
//! fills the whole curve. Past an open end the curve goes on straight along
//! its first or last segment; on a cyclic curve the coordinate wraps.
//! Between path points the frame turns at an even rate from one to the
//! next. A cyclic Bezier spline starts at its last point (see
//! [`crate::curve`]).

use super::deform::DeformReport;
use super::moved::{split, Topo};
use crate::curve::rail::Rail;
use crate::curve::sample::f3;
use crate::curve::{self, Curve};
use crate::math::Point3;
use crate::ops::util::fill_chunks;
use crate::Mesh;

/// The mesh axis that follows the curve.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "command", derive(serde::Serialize, serde::Deserialize))]
pub enum CurveAxis {
    /// +X.
    #[default]
    #[cfg_attr(feature = "command", serde(rename = "x"))]
    X,
    /// +Y.
    #[cfg_attr(feature = "command", serde(rename = "y"))]
    Y,
    /// +Z.
    #[cfg_attr(feature = "command", serde(rename = "z"))]
    Z,
    /// -X.
    #[cfg_attr(feature = "command", serde(rename = "-x"))]
    NegX,
    /// -Y.
    #[cfg_attr(feature = "command", serde(rename = "-y"))]
    NegY,
    /// -Z.
    #[cfg_attr(feature = "command", serde(rename = "-z"))]
    NegZ,
}

impl CurveAxis {
    /// Coordinates along, left and up, and their sign.
    fn map(self) -> ([usize; 3], f64) {
        match self {
            CurveAxis::X => ([0, 1, 2], 1.0),
            CurveAxis::Y => ([1, 2, 0], 1.0),
            CurveAxis::Z => ([2, 0, 1], 1.0),
            CurveAxis::NegX => ([0, 2, 1], -1.0),
            CurveAxis::NegY => ([1, 0, 2], -1.0),
            CurveAxis::NegZ => ([2, 1, 0], -1.0),
        }
    }
}

#[cfg(feature = "command")]
fn yes() -> bool {
    true
}
#[cfg(feature = "command")]
fn is_true(b: &bool) -> bool {
    *b
}
#[cfg(feature = "command")]
fn is_false(b: &bool) -> bool {
    !*b
}

/// Parameters of [`super::ModifierKind::CurveDeform`] and [`curve_deform`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct CurveDeformParams {
    /// The curve's name (in a session: a curve object).
    pub curve: String,
    /// The mesh axis that follows the curve (default `x`).
    #[cfg_attr(feature = "command", serde(default))]
    pub axis: CurveAxis,
    /// Multiply the coordinate by the curve's length (default false).
    #[cfg_attr(feature = "command", serde(default, skip_serializing_if = "is_false"))]
    pub stretch: bool,
    /// Measure from the mesh's own start (default false).
    #[cfg_attr(feature = "command", serde(default, skip_serializing_if = "is_false"))]
    pub bounds: bool,
    /// Scale the offsets by the curve's radius (default true).
    #[cfg_attr(
        feature = "command",
        serde(default = "yes", skip_serializing_if = "is_true")
    )]
    pub radius: bool,
}

impl CurveDeformParams {
    /// The defaults (axis `x`, no stretch, no bounds, radius on) for `curve`.
    pub fn new(curve: &str) -> Self {
        CurveDeformParams {
            curve: curve.into(),
            axis: CurveAxis::X,
            stretch: false,
            bounds: false,
            radius: true,
        }
    }
}

/// Lays `mesh` along `curve`'s first spline (see the module docs). Stored
/// normals and tangents are dropped when a vertex moves. `Err` says why
/// nothing could be done.
pub fn curve_deform(
    mesh: &mut Mesh,
    curve: &Curve,
    p: &CurveDeformParams,
) -> Result<DeformReport, String> {
    let (t, pos) = split(mesh);
    let r = curve_deform_pos(t, pos, curve, p)?;
    if r.moved {
        super::deform::strip_shading(mesh);
    }
    Ok(r)
}

/// [`curve_deform`] on positions over a topology.
pub(crate) fn curve_deform_pos(
    t: Topo<'_>,
    pos: &mut [Point3],
    c: &Curve,
    p: &CurveDeformParams,
) -> Result<DeformReport, String> {
    let mut rep = DeformReport::default();
    if t.live == 0 {
        rep.warnings
            .push("the mesh has no vertices; nothing to deform".into());
        return Ok(rep);
    }
    let Some(path) = c
        .splines
        .first()
        .and_then(|s| curve::path(s, c.twist, c.flat))
    else {
        return Err(format!(
            "curve: '{}' has no first spline with two distinct points",
            p.curve
        ));
    };
    if c.splines.len() > 1 {
        rep.warnings.push(format!(
            "'{}' has {} splines; only the first is followed",
            p.curve,
            c.splines.len()
        ));
    }
    let rail = Rail::new(&path);
    let ([ia, il, iu], sign) = p.axis.map();
    let live = |v: usize| t.v_he[v] != crate::mesh::DEAD;
    let mut from = 0.0;
    let mut size = 1.0;
    if p.bounds {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for (v, q) in pos.iter().enumerate() {
            if live(v) {
                let x = sign * q[ia] as f64;
                lo = lo.min(x);
                hi = hi.max(x);
            }
        }
        from = lo;
        size = hi - lo;
        if p.stretch && size <= 0.0 {
            rep.warnings.push(
                "the mesh has no length along the axis, so there is nothing to stretch".into(),
            );
            return Ok(rep);
        }
    }
    let k = if p.stretch { rail.length / size } else { 1.0 };
    const RUN: usize = 2048;
    fill_chunks(pos, RUN, |c, run| {
        for (j, q) in run.iter_mut().enumerate() {
            if !live(c * RUN + j) {
                continue;
            }
            let s = rail.at((sign * q[ia] as f64 - from) * k);
            let r = if p.radius { sign * s.radius } else { sign };
            let (a, b) = (q[il] as f64 * r, q[iu] as f64 * r);
            *q = f3([
                s.p[0] + s.left[0] * a + s.up[0] * b,
                s.p[1] + s.left[1] * a + s.up[1] * b,
                s.p[2] + s.left[2] * a + s.up[2] * b,
            ]);
        }
    });
    rep.moved = true;
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::{Spline, SplineType};

    #[test]
    fn a_straight_curve_moves_the_mesh_rigidly() {
        let mut m = crate::Mesh::cube(1.0);
        let c = Curve {
            splines: vec![Spline::new(
                SplineType::Poly,
                &[[1.0, 2.0, 3.0], [9.0, 2.0, 3.0]],
            )],
            ..Curve::default()
        };
        let before = m.pos.clone();
        let r = curve_deform(&mut m, &c, &CurveDeformParams::new("c")).unwrap();
        assert!(r.moved);
        for (a, b) in before.iter().zip(&m.pos) {
            assert_eq!([a[0] + 1.0, a[1] + 2.0, a[2] + 3.0], *b);
        }
    }

    #[test]
    fn stretch_and_bounds_fill_the_curve() {
        let mut m = crate::Mesh::cube(1.0);
        let c = Curve {
            splines: vec![Spline::new(SplineType::Poly, &[[0.0; 3], [0.0, 7.0, 0.0]])],
            ..Curve::default()
        };
        let mut p = CurveDeformParams::new("c");
        (p.stretch, p.bounds) = (true, true);
        curve_deform(&mut m, &c, &p).unwrap();
        let b = m.bounding_box().unwrap();
        assert_eq!((b.min[1], b.max[1]), (0.0, 7.0));
        // An empty curve is an error, a flat mesh a warning.
        assert!(curve_deform(&mut m, &Curve::default(), &p).is_err());
    }
}
