//! Curves: Bezier, poly and NURBS splines, sampled into framed paths.
//!
//! A [`Curve`] is a list of [`Spline`]s with one twist mode. [`path`] samples
//! a spline into a [`CurvePath`]: points, a frame at each (tangent, `left`,
//! `up`), radius and arc length. Everything built on curves reads that one
//! path: [`mesh::curve_to_mesh`] (bevel, extrude, fill), the curve deform
//! modifier (`modifiers::curve_deform`) and text on a curve.
//!
//! The conventions follow Blender's curves as its manual describes them and
//! as Blender 5.0.1 shows as a black box (its Python API; never its source):
//!
//! - **Bezier.** `resolution` segments per span; a span between two `vector`
//!   handles is one straight segment. An `auto` handle points along the
//!   bisector `d1/|d1| + d2/|d2|` of the directions from and to the
//!   neighbours, with length `|d| / 2.5614`, where `|d|` counts as at most
//!   5 times the distance to the other neighbour; at an open end it
//!   points at the neighbour with length `|d| / 2.5614`. A `vector` handle
//!   reaches a third of the way to the neighbour. An `aligned` handle keeps
//!   its length and points away from the other one.
//! - **NURBS.** Uniform knots over the curve's domain; `endpoint` clamps the
//!   curve to its first and last point. Open splines get
//!   `(points - 1) * resolution` samples evenly spaced over the domain,
//!   cyclic ones `points * resolution`.
//! - **Tangents** bisect the two segments at a point; at open ends they
//!   follow the end segment (Bezier: the end handle; clamped NURBS: the
//!   control polygon, which Blender also uses for unclamped ones, where it
//!   is not the curve's direction).
//! - **Twist.** `minimum` starts with Z projected across the tangent and
//!   turns each frame by the smallest rotation that takes one tangent to the
//!   next; a cyclic spline spreads the leftover angle evenly over its
//!   points. `z_up` projects Z at every point (`y_up`: Y).
//! - **Tilt** turns the frame about the tangent; tilt and radius are linear
//!   between points (NURBS: weighted like the position).
//! - A cyclic Bezier path starts at the spline's *last* point.
//!
//! All arithmetic is `f64` with `libm` trigonometry, so results are the same
//! bits natively and in wasm.

pub mod mesh;
pub(crate) mod rail;
pub(crate) mod sample;

pub use mesh::{
    curve_to_mesh, predict_curve_faces, profiles_of, CurveMesh, CurveMeshOptions, Fill, Part,
    Profile, TaperMode,
};
pub use sample::{path, paths, CurvePath};

use crate::math::Point3;

/// Most points (all splines together) a curve may have.
pub const MAX_CURVE_POINTS: usize = 1_000_000;
/// Highest `resolution`.
pub const MAX_RESOLUTION: u32 = 1024;
/// Most samples one curve may produce.
pub const MAX_SAMPLES: usize = 1_000_000;
/// NURBS orders allowed (polynomial degree + 1).
pub const NURBS_ORDERS: std::ops::RangeInclusive<u32> = 2..=6;

/// What a spline's points mean.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum SplineType {
    /// Cubic pieces through the points, shaped by two handles per point.
    #[default]
    Bezier,
    /// Straight segments through the points.
    Poly,
    /// A rational B-spline pulled towards the points.
    Nurbs,
}

/// How a Bezier handle is placed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum HandleType {
    /// Smooth through the neighbours; computed.
    #[default]
    Auto,
    /// Straight towards the neighbour; computed.
    Vector,
    /// Given, turned to lie opposite the other handle.
    Aligned,
    /// Given as is.
    Free,
}

/// How frames turn along a curve.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum TwistMode {
    /// The least turning from point to point.
    #[default]
    Minimum,
    /// `up` stays as close to +Z as the tangent allows.
    ZUp,
    /// `up` stays as close to +Y as the tangent allows.
    YUp,
}

/// One control point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurvePoint {
    /// Position.
    pub pos: Point3,
    /// Handle towards the previous point (a position; Bezier only). Computed
    /// for `auto` and `vector` by [`Spline::update_handles`].
    pub left: Point3,
    /// Handle towards the next point.
    pub right: Point3,
    /// Type of `left`.
    pub left_type: HandleType,
    /// Type of `right`.
    pub right_type: HandleType,
    /// Turn of the frame about the tangent, in degrees.
    pub tilt_deg: f32,
    /// Factor on the bevel, extrusion and deform offsets.
    pub radius: f32,
    /// NURBS weight (> 0).
    pub weight: f32,
}

impl CurvePoint {
    /// A point at `pos` with automatic handles, no tilt, radius and weight 1.
    pub fn new(pos: Point3) -> Self {
        CurvePoint {
            pos,
            left: pos,
            right: pos,
            left_type: HandleType::Auto,
            right_type: HandleType::Auto,
            tilt_deg: 0.0,
            radius: 1.0,
            weight: 1.0,
        }
    }
}

/// One spline of a curve.
#[derive(Clone, Debug, PartialEq)]
pub struct Spline {
    /// What the points mean.
    pub kind: SplineType,
    /// The control points.
    pub points: Vec<CurvePoint>,
    /// The end joins the start.
    pub cyclic: bool,
    /// NURBS: polynomial degree + 1 (lowered to the point count).
    pub order: u32,
    /// NURBS, open: the curve reaches its first and last points.
    pub endpoint: bool,
    /// Segments per span between control points (Bezier, NURBS).
    pub resolution: u32,
}

impl Spline {
    /// A spline through (or towards) `points` with the defaults: automatic
    /// handles, open, order 4, `endpoint` on, resolution 12.
    pub fn new(kind: SplineType, points: &[Point3]) -> Self {
        let mut s = Spline {
            kind,
            points: points.iter().map(|&p| CurvePoint::new(p)).collect(),
            cyclic: false,
            order: 4,
            endpoint: true,
            resolution: 12,
        };
        s.update_handles();
        s
    }

    /// Recomputes the automatic, vector and aligned handles from the points
    /// (call after moving points or changing handle types or `cyclic`).
    pub fn update_handles(&mut self) {
        if self.kind == SplineType::Bezier {
            sample::update_handles(self);
        }
    }

    /// Path samples [`path`] makes of this spline (before repeated points
    /// are dropped).
    pub fn samples(&self) -> usize {
        sample::sample_count(self)
    }

    /// The first thing wrong with this spline: field and reason.
    pub fn check(&self) -> Result<(), (&'static str, String)> {
        let n = self.points.len();
        if n == 0 {
            return Err(("points", "is empty".into()));
        }
        if !(1..=MAX_RESOLUTION).contains(&self.resolution) {
            return Err((
                "resolution",
                format!("must be 1..={MAX_RESOLUTION}, got {}", self.resolution),
            ));
        }
        if self.kind == SplineType::Nurbs && !NURBS_ORDERS.contains(&self.order) {
            return Err(("order", format!("must be 2..=6, got {}", self.order)));
        }
        let ok = |p: &Point3| {
            p.iter()
                .all(|c| c.is_finite() && c.abs() <= crate::MAX_COORDINATE)
        };
        for (i, p) in self.points.iter().enumerate() {
            if !ok(&p.pos) {
                return Err(("points", format!("point {i} is not finite or is past 1e9")));
            }
            if self.kind == SplineType::Bezier {
                for (f, t, h) in [
                    ("left", p.left_type, &p.left),
                    ("right", p.right_type, &p.right),
                ] {
                    // The computed ones may reach a little past the points.
                    let given = matches!(t, HandleType::Aligned | HandleType::Free);
                    if given && !ok(h) {
                        return Err((f, format!("handle {i} is not finite or is past 1e9")));
                    }
                }
            }
            if !(p.radius.is_finite() && (0.0..=1e6).contains(&p.radius)) {
                return Err((
                    "radius",
                    format!("point {i}: must be 0..=1e6, got {}", p.radius),
                ));
            }
            if !(p.tilt_deg.is_finite() && p.tilt_deg.abs() <= 1e6) {
                return Err((
                    "tilt_deg",
                    format!("point {i}: must be a finite number of degrees up to 1e6"),
                ));
            }
            if !(p.weight.is_finite() && (1e-6..=1e6).contains(&p.weight)) {
                return Err((
                    "weights",
                    format!("point {i}: must be 1e-6..=1e6, got {}", p.weight),
                ));
            }
        }
        Ok(())
    }
}

/// Splines that share a twist mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Curve {
    /// The splines, in order.
    pub splines: Vec<Spline>,
    /// How frames turn.
    pub twist: TwistMode,
    /// A flat (2D) curve in the XY plane: z is read as 0, frames stand
    /// upright on Z, corners are mitred, and closed splines can be filled.
    pub flat: bool,
}

impl Curve {
    /// Control points of all splines.
    pub fn num_points(&self) -> usize {
        self.splines.iter().map(|s| s.points.len()).sum()
    }

    /// Path samples of all splines.
    pub fn num_samples(&self) -> usize {
        self.splines
            .iter()
            .fold(0usize, |a, s| a.saturating_add(s.samples()))
    }

    /// Bytes on the heap.
    pub fn bytes(&self) -> usize {
        self.splines.len() * std::mem::size_of::<Spline>()
            + self.num_points() * std::mem::size_of::<CurvePoint>()
    }

    /// Feeds everything the curve's shape depends on into `h` (bit
    /// patterns: equal content gives equal hashes).
    #[cfg_attr(not(feature = "modifiers"), allow(dead_code))]
    pub(crate) fn hash_into(&self, h: &mut impl std::hash::Hasher) {
        h.write_u8(self.twist as u8);
        h.write_u8(u8::from(self.flat));
        for s in &self.splines {
            h.write_u8(s.kind as u8);
            h.write_u8(u8::from(s.cyclic));
            h.write_u8(u8::from(s.endpoint));
            h.write_u32(s.order);
            h.write_u32(s.resolution);
            h.write_usize(s.points.len());
            for p in &s.points {
                h.write_u8(p.left_type as u8);
                h.write_u8(p.right_type as u8);
                for c in [p.pos, p.left, p.right] {
                    c.iter().for_each(|x| h.write_u32(x.to_bits()));
                }
                for x in [p.tilt_deg, p.radius, p.weight] {
                    h.write_u32(x.to_bits());
                }
            }
        }
    }

    /// The first thing wrong with the curve: spline index, field, reason.
    pub fn check(&self) -> Result<(), (usize, &'static str, String)> {
        for (i, s) in self.splines.iter().enumerate() {
            s.check().map_err(|(f, r)| (i, f, r))?;
        }
        if self.num_points() > MAX_CURVE_POINTS {
            return Err((
                0,
                "points",
                format!(
                    "{} points in all; at most {MAX_CURVE_POINTS}",
                    self.num_points()
                ),
            ));
        }
        if self.num_samples() > MAX_SAMPLES {
            return Err((
                0,
                "resolution",
                format!(
                    "makes {} path samples; at most {MAX_SAMPLES}",
                    self.num_samples()
                ),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
