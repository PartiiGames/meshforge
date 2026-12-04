//! Revolve (lathe): spins a 2D profile of `(r, y)` points around an axis.
//!
//! * Points with `r == 0` lie on the axis and become a single pole vertex
//!   (triangle fans, no degenerate faces). Only the ends of an open profile
//!   may touch the axis; a closed profile may touch it along exactly one
//!   segment (that segment collapses and the rest is revolved).
//! * An open end off the axis gets a flat n-gon cap on a full turn.
//! * The profile's direction does not matter: it is turned counter-clockwise
//!   in the `(r, y)` half-plane (closed along the axis), so a solid profile
//!   gives outward faces.
//! * Faces are tagged (see [`super::shape_tags`]): `side`, `inner` (sides
//!   hidden from outside along the radial direction: the inside of a cup,
//!   bowl or ring), `cap_bottom`, `cap_top`; ids are grouped in that order.
//! * Corner `uv0`: sides `u` around, `v` along the profile's arc length;
//!   caps a disk in the unit square.

use super::shape_tags::{write_face_tags, TagRange};
use crate::attr::{AttrDomain, AttrKind, NORMAL, UV0};
use crate::math::Point3;
use crate::mesh::Mesh;

/// Most points in a profile (the self-crossing and inner checks are O(n²)).
pub const MAX_PROFILE_POINTS: usize = 1024;
/// Most segments around.
pub const MAX_REVOLVE_SEGMENTS: u32 = 4096;
/// Largest coordinate accepted (the other ops use the same bound).
pub const MAX_COORD: f32 = 1e6;
/// Smallest sweep angle in degrees.
pub const MIN_ANGLE_DEG: f32 = 0.01;

/// Why a shape builder rejected its input, with what to do instead.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeError {
    /// The argument at fault (`profile[3]`, `sections[1].points`, ...).
    pub field: String,
    /// What is wrong.
    pub reason: String,
    /// What is accepted.
    pub expected: String,
    /// How to fix it.
    pub hint: String,
}

impl ShapeError {
    pub(crate) fn new(
        field: impl Into<String>,
        reason: impl Into<String>,
        expected: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        ShapeError {
            field: field.into(),
            reason: reason.into(),
            expected: expected.into(),
            hint: hint.into(),
        }
    }
}

impl std::fmt::Display for ShapeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} ({})", self.field, self.reason, self.hint)
    }
}

impl std::error::Error for ShapeError {}

/// The axis a profile turns around; the profile's `y` runs along it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RevolveAxis {
    /// X axis.
    X,
    /// Y axis (default).
    #[default]
    Y,
    /// Z axis.
    Z,
}

/// Options for [`revolve`].
#[derive(Clone, Debug, PartialEq)]
pub struct RevolveOptions {
    /// Steps around (>= 3 on a full turn, >= 1 otherwise).
    pub segments: u32,
    /// Sweep angle in degrees, in (0, 360].
    pub angle_deg: f32,
    /// Axis.
    pub axis: RevolveAxis,
    /// The profile is a closed loop (last point joins the first).
    pub closed: bool,
    /// Cap open ends that are off the axis (full turns only).
    pub caps: bool,
    /// Profile point indices with a hard crease; when `Some`, corner normals
    /// are stored (smooth elsewhere).
    pub sharp: Option<Vec<usize>>,
}

impl Default for RevolveOptions {
    fn default() -> Self {
        RevolveOptions {
            segments: 24,
            angle_deg: 360.0,
            axis: RevolveAxis::Y,
            closed: false,
            caps: true,
            sharp: None,
        }
    }
}

/// A built shape: the mesh, its tag runs and notes.
#[derive(Clone, Debug)]
pub struct ShapeOutput {
    /// The mesh (clean, outward faces).
    pub mesh: Mesh,
    /// Contiguous face-id runs per tag.
    pub tags: Vec<TagRange>,
    /// Non-fatal notes.
    pub warnings: Vec<String>,
    /// Whether the surface is closed (watertight).
    pub closed: bool,
}

/// A validated profile, oriented counter-clockwise, open unless it is a loop
/// that never touches the axis.
struct Profile {
    pts: Vec<[f32; 2]>,
    on_axis: Vec<bool>,
    sharp: Vec<bool>,
    lp: bool,
}

impl Profile {
    fn segments(&self) -> usize {
        if self.lp {
            self.pts.len()
        } else {
            self.pts.len() - 1
        }
    }
    fn seg(&self, k: usize) -> (usize, usize) {
        (k, (k + 1) % self.pts.len())
    }
}

fn polygon_area(p: &[[f32; 2]]) -> f64 {
    let n = p.len();
    (0..n)
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % n]);
            f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1])
        })
        .sum::<f64>()
        * 0.5
}

const AXIS_HINT: &str = "only the first and last point of an open profile may have r = 0; move other points off the axis (r = 0.001), or split the shape into two revolves and join them";

fn normalize(
    profile: &[[f32; 2]],
    closed: bool,
    sharp: Option<&[usize]>,
) -> Result<Profile, ShapeError> {
    let n = profile.len();
    let min = if closed { 3 } else { 2 };
    if n < min || n > MAX_PROFILE_POINTS {
        return Err(ShapeError::new(
            "profile",
            format!("has {n} points"),
            format!("{min}..={MAX_PROFILE_POINTS} [r, y] points"),
            "list the outline from bottom to top, e.g. [[0,0],[0.4,0],[0.3,0.6],[0.15,1],[0,1]] (r = distance from the axis, y = height)",
        ));
    }
    let mut scale = 0.0f32;
    for (i, p) in profile.iter().enumerate() {
        if !p[0].is_finite() || !p[1].is_finite() {
            return Err(ShapeError::new(
                format!("profile[{i}]"),
                "is not finite",
                "finite [r, y]",
                "use plain numbers",
            ));
        }
        if p[0].abs() > MAX_COORD || p[1].abs() > MAX_COORD {
            return Err(ShapeError::new(
                format!("profile[{i}]"),
                format!("is ({}, {}), too far from the origin", p[0], p[1]),
                format!("|r|, |y| <= {MAX_COORD}"),
                "model in metres near the origin; move it afterwards with transform",
            ));
        }
        if p[0] < 0.0 {
            return Err(ShapeError::new(
                format!("profile[{i}]"),
                format!("has r = {} < 0", p[0]),
                "r >= 0 (distance from the axis)",
                "r is a radius: mirror the point to the positive side (use its absolute value)",
            ));
        }
        scale = scale.max(p[0].abs()).max(p[1].abs());
    }
    let eps = scale * 1e-6;
    let mut pts: Vec<[f32; 2]> = profile.to_vec();
    let mut on_axis: Vec<bool> = pts.iter().map(|p| p[0] <= eps).collect();
    for (p, &a) in pts.iter_mut().zip(&on_axis) {
        if a {
            p[0] = 0.0;
        }
    }
    let pairs = if closed { n } else { n - 1 };
    for i in 0..pairs {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        if (a[0] - b[0]).abs() <= eps && (a[1] - b[1]).abs() <= eps {
            return Err(ShapeError::new(
                format!("profile[{}]", (i + 1) % n),
                format!("repeats point {i} ({}, {})", a[0], a[1]),
                "consecutive points differ",
                if closed && i + 1 == n {
                    "a closed profile joins its last point to the first by itself: drop the repeated last point"
                } else {
                    "remove the duplicate point"
                },
            ));
        }
    }
    let mut sh = vec![false; n];
    if let Some(list) = sharp {
        for &i in list {
            if i >= n {
                return Err(ShapeError::new(
                    "sharp",
                    format!("index {i} is past the profile's {n} points"),
                    format!("indices 0..={}", n - 1),
                    "sharp lists profile point indices (0 = the first point)",
                ));
            }
            sh[i] = true;
        }
    }
    let mut lp = closed;
    if closed {
        let axis: Vec<usize> = (0..n).filter(|&i| on_axis[i]).collect();
        match axis.as_slice() {
            [] => {}
            &[a, b] if b == a + 1 || (a == 0 && b == n - 1) => {
                // Open the loop along its axis segment: start just after it.
                let to = if b == a + 1 { b } else { a };
                let order: Vec<usize> = (0..n).map(|k| (to + k) % n).collect();
                pts = order.iter().map(|&i| pts[i]).collect();
                on_axis = order.iter().map(|&i| on_axis[i]).collect();
                sh = order.iter().map(|&i| sh[i]).collect();
                lp = false;
            }
            _ => {
                return Err(ShapeError::new(
                    "profile",
                    format!(
                        "is closed and has {} points on the axis (r = 0) at {:?}",
                        axis.len(),
                        axis
                    ),
                    "a closed profile touches the axis along at most one segment (two consecutive points)",
                    "for a solid, list an open profile from the axis back to the axis (closed: false); for a ring, keep every r > 0",
                ));
            }
        }
    }
    let n = pts.len();
    if !lp {
        for i in 1..n - 1 {
            if on_axis[i] {
                return Err(ShapeError::new(
                    format!("profile[{i}]"),
                    format!("lies on the axis (r = {})", profile[i][0]),
                    "r > 0 for every point but the first and last",
                    AXIS_HINT,
                ));
            }
        }
        if n == 2 && on_axis[0] && on_axis[1] {
            return Err(ShapeError::new(
                "profile",
                "lies on the axis",
                "at least one point with r > 0",
                "give the points a radius, e.g. [[0,0],[0.5,0],[0.5,1],[0,1]]",
            ));
        }
    }
    if !lp {
        let (f, l) = (pts[0], pts[n - 1]);
        if (f[0] - l[0]).abs() <= eps && (f[1] - l[1]).abs() <= eps {
            return Err(ShapeError::new(
                format!("profile[{}]", n - 1),
                "is the same point as profile[0]",
                "an open profile whose ends differ",
                "the outline returns to its start: drop the last point and set closed: true (a closed profile keeps every r > 0, or touches the axis along one segment)",
            ));
        }
    }
    let mut poly = pts.clone();
    if !lp {
        let (f, l) = (pts[0], pts[n - 1]);
        if !on_axis[n - 1] {
            poly.push([0.0, l[1]]);
        }
        if !on_axis[0] {
            poly.push([0.0, f[1]]);
        }
    }
    let area = polygon_area(&poly);
    if area.abs() <= f64::from(scale) * f64::from(scale) * 1e-9 {
        return Err(ShapeError::new(
            "profile",
            "encloses no area (it is a flat or straight line that folds back on itself)",
            "an outline that encloses area with the axis",
            "a revolve of a flat profile has no volume: give the outline a height and a width, e.g. a disk of thickness 0.05 is [[0,0],[0.5,0],[0.5,0.05],[0,0.05]]; for a flat disk use create_primitive cylinder with a small height",
        ));
    }
    if area < 0.0 {
        if lp {
            // Reverse keeping point 0 first.
            let order: Vec<usize> = std::iter::once(0).chain((1..n).rev()).collect();
            pts = order.iter().map(|&i| pts[i]).collect();
            on_axis = order.iter().map(|&i| on_axis[i]).collect();
            sh = order.iter().map(|&i| sh[i]).collect();
        } else {
            pts.reverse();
            on_axis.reverse();
            sh.reverse();
        }
    }
    Ok(Profile {
        pts,
        on_axis,
        sharp: sh,
        lp,
    })
}

fn check_opts(opts: &RevolveOptions) -> Result<bool, ShapeError> {
    let a = opts.angle_deg;
    if !(a.is_finite() && (MIN_ANGLE_DEG..=360.0).contains(&a)) {
        return Err(ShapeError::new(
            "angle_deg",
            format!("is {a}"),
            format!("{MIN_ANGLE_DEG} <= angle_deg <= 360"),
            "360 is a full turn; 180 a half shell",
        ));
    }
    let full = a >= 360.0 - 1e-3;
    let lo = if full { 3 } else { 1 };
    if opts.segments < lo || opts.segments > MAX_REVOLVE_SEGMENTS {
        return Err(ShapeError::new(
            "segments",
            format!("is {}", opts.segments),
            format!("{lo}..={MAX_REVOLVE_SEGMENTS}"),
            "a full turn needs at least 3 segments; 16-32 is round enough for most props",
        ));
    }
    Ok(full)
}

/// Two caps at the same height would overlap (a U-shaped profile with
/// both ends off the axis at one height).
fn check_caps(p: &Profile, full: bool, caps: bool) -> Result<(), ShapeError> {
    let n = p.pts.len();
    if p.lp || !full || !caps || p.on_axis[0] || p.on_axis[n - 1] {
        return Ok(());
    }
    let (f, l) = (p.pts[0], p.pts[n - 1]);
    let scale = p
        .pts
        .iter()
        .fold(0.0f32, |m, q| m.max(q[0].abs()).max(q[1].abs()));
    if (f[1] - l[1]).abs() <= scale * 1e-6 {
        return Err(ShapeError::new(
            "profile",
            format!(
                "has both open ends off the axis at the same height (y = {}), so their caps would overlap",
                f[1]
            ),
            "open ends at different heights, on the axis, or caps: false",
            "for an open-topped channel set caps: false; to close it with a flat ring, set closed: true (the last point joins the first)",
        ));
    }
    Ok(())
}

/// Faces [`revolve`] would make, without building anything (`None` when the
/// input is invalid; [`revolve`] then says why).
pub fn predict_revolve_faces(profile: &[[f32; 2]], opts: &RevolveOptions) -> Option<u64> {
    let full = check_opts(opts).ok()?;
    let p = normalize(profile, opts.closed, None).ok()?;
    check_caps(&p, full, opts.caps).ok()?;
    let mut f = (p.segments() as u64).saturating_mul(u64::from(opts.segments));
    if full && opts.caps && !p.lp {
        f += u64::from(!p.on_axis[0]) + u64::from(!p.on_axis[p.pts.len() - 1]);
    }
    Some(f)
}

fn seg_cross(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> bool {
    let o = |p: [f32; 2], q: [f32; 2], r: [f32; 2]| {
        f64::from(q[0] - p[0]) * f64::from(r[1] - p[1])
            - f64::from(q[1] - p[1]) * f64::from(r[0] - p[0])
    };
    let (d1, d2) = (o(a, b, c), o(a, b, d));
    let (d3, d4) = (o(c, d, a), o(c, d, b));
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

fn norm2(v: [f32; 2]) -> [f32; 2] {
    let l = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if l > 0.0 {
        [v[0] / l, v[1] / l]
    } else {
        [0.0, 1.0]
    }
}

fn to_axis(axis: RevolveAxis, p: [f32; 3]) -> [f32; 3] {
    match axis {
        RevolveAxis::Y => p,
        RevolveAxis::X => [p[1], p[2], p[0]],
        RevolveAxis::Z => [p[2], p[0], p[1]],
    }
}

/// Spins `profile` (`[r, y]` points) around the axis. See the module docs.
pub fn revolve(profile: &[[f32; 2]], opts: &RevolveOptions) -> Result<ShapeOutput, ShapeError> {
    let full = check_opts(opts)?;
    let p = normalize(profile, opts.closed, opts.sharp.as_deref())?;
    check_caps(&p, full, opts.caps)?;
    let n = p.pts.len();
    let nseg = p.segments();
    let segs = opts.segments as usize;
    let cols = if full { segs } else { segs + 1 };
    let angle = opts.angle_deg.to_radians();
    let theta = |s: f32| angle * s / segs as f32;
    let mut warnings = Vec::new();

    // Self-crossing profile: the surface will intersect itself.
    'outer: for k in 0..nseg {
        for l in k + 1..nseg {
            let (a, b) = p.seg(k);
            let (c, d) = p.seg(l);
            if a == c || a == d || b == c || b == d {
                continue;
            }
            if seg_cross(p.pts[a], p.pts[b], p.pts[c], p.pts[d]) {
                warnings.push(format!(
                    "profile segments {a}-{b} and {c}-{d} cross: the surface intersects itself; reorder the points so the outline does not cross"
                ));
                break 'outer;
            }
        }
    }
    if !full {
        warnings.push(format!(
            "angle_deg {} < 360 leaves the sweep's two ends open (the mesh is not closed)",
            opts.angle_deg
        ));
    }

    // sin/cos of the ring angles (s) and of the half steps (s + 1/2), once.
    let ring_sc: Vec<(f32, f32)> = (0..=segs).map(|s| theta(s as f32).sin_cos()).collect();
    let mid_sc: Vec<(f32, f32)> = (0..segs).map(|s| theta(s as f32 + 0.5).sin_cos()).collect();

    // Vertices.
    let mut pos: Vec<Point3> = Vec::with_capacity(n * cols);
    let mut base = Vec::with_capacity(n);
    for (i, q) in p.pts.iter().enumerate() {
        base.push(pos.len());
        if p.on_axis[i] {
            pos.push(to_axis(opts.axis, [0.0, q[1], 0.0]));
        } else {
            for &(sn, cs) in &ring_sc[..cols] {
                pos.push(to_axis(opts.axis, [q[0] * sn, q[1], q[0] * cs]));
            }
        }
    }
    let vid = |i: usize, s: usize| -> u32 {
        if p.on_axis[i] {
            base[i] as u32
        } else {
            (base[i] + s % cols) as u32
        }
    };

    // Arc-length parameter per profile point (n + 1 entries for loops).
    let mut t = vec![0.0f32; n + 1];
    for k in 0..nseg {
        let (a, b) = p.seg(k);
        let d = [p.pts[b][0] - p.pts[a][0], p.pts[b][1] - p.pts[a][1]];
        t[k + 1] = t[k] + (d[0] * d[0] + d[1] * d[1]).sqrt();
    }
    let total = t[nseg].max(f32::MIN_POSITIVE);
    // Segment normals in (r, y): (dy, -dr), outward for a CCW profile.
    let snorm: Vec<[f32; 2]> = (0..nseg)
        .map(|k| {
            let (a, b) = p.seg(k);
            norm2([p.pts[b][1] - p.pts[a][1], -(p.pts[b][0] - p.pts[a][0])])
        })
        .collect();
    // Normal of point `i` as seen from segment `k`.
    let pnorm = |i: usize, k: usize| -> [f32; 2] {
        if p.sharp[i] {
            return snorm[k];
        }
        let prev = if p.lp {
            Some((i + nseg - 1) % nseg)
        } else {
            i.checked_sub(1)
        };
        let next = if p.lp || i < nseg {
            Some(i % nseg)
        } else {
            None
        };
        if p.on_axis[i] {
            return [0.0, snorm[k][1].signum()];
        }
        match (prev, next) {
            (Some(a), Some(b)) => norm2([snorm[a][0] + snorm[b][0], snorm[a][1] + snorm[b][1]]),
            _ => snorm[k],
        }
    };

    // Which segments are hidden from outside along +r.
    let inner: Vec<bool> = (0..nseg)
        .map(|k| {
            let (a, b) = p.seg(k);
            // Midpoint, nudged off the surface along the outward normal so
            // flat segments do not test exactly through a vertex.
            let d = 1e-4 * total;
            let m = [
                0.5 * (p.pts[a][0] + p.pts[b][0]) + d * snorm[k][0],
                0.5 * (p.pts[a][1] + p.pts[b][1]) + d * snorm[k][1],
            ];
            (0..nseg).filter(|&l| l != k).any(|l| {
                let (c, d) = p.seg(l);
                let (c, d) = (p.pts[c], p.pts[d]);
                if (c[1] > m[1]) == (d[1] > m[1]) {
                    return false;
                }
                let x = c[0] + (m[1] - c[1]) * (d[0] - c[0]) / (d[1] - c[1]);
                x > m[0]
            })
        })
        .collect();

    let want_nrm = opts.sharp.is_some();
    let n3 =
        |n2: [f32; 2], (sn, cs): (f32, f32)| to_axis(opts.axis, [n2[0] * sn, n2[1], n2[0] * cs]);

    // Faces as flat corner lists, side faces first, then inner, then caps.
    #[derive(Default)]
    struct Faces {
        corners: Vec<u32>,
        offsets: Vec<u32>,
        uv: Vec<[f32; 2]>,
        nrm: Vec<[f32; 3]>,
    }
    impl Faces {
        fn push<const N: usize>(&mut self, v: [u32; N], uv: [[f32; 2]; N]) {
            self.corners.extend(v);
            self.offsets.push(self.corners.len() as u32);
            self.uv.extend(uv);
        }
    }
    let quads = nseg * segs;
    let mut side = Faces {
        corners: Vec::with_capacity(4 * quads),
        offsets: Vec::with_capacity(quads + 3),
        uv: Vec::with_capacity(4 * quads),
        nrm: Vec::new(),
    };
    side.offsets.push(0);
    let mut inn = Faces::default();
    for k in 0..nseg {
        let (a, b) = p.seg(k);
        let (va, vb) = (1.0 - t[k] / total, 1.0 - t[k + 1] / total);
        let (na, nb) = (pnorm(a, k), pnorm(b, k));
        let f = if inner[k] { &mut inn } else { &mut side };
        for s in 0..segs {
            let u0 = s as f32 / segs as f32;
            let u1 = (s + 1) as f32 / segs as f32;
            let um = (s as f32 + 0.5) / segs as f32;
            let (t0, t1, tm) = (ring_sc[s], ring_sc[s + 1], mid_sc[s]);
            if p.on_axis[a] {
                f.push(
                    [vid(a, 0), vid(b, s + 1), vid(b, s)],
                    [[um, va], [u1, vb], [u0, vb]],
                );
                if want_nrm {
                    f.nrm.extend([n3(na, tm), n3(nb, t1), n3(nb, t0)]);
                }
            } else if p.on_axis[b] {
                f.push(
                    [vid(a, s), vid(a, s + 1), vid(b, 0)],
                    [[u0, va], [u1, va], [um, vb]],
                );
                if want_nrm {
                    f.nrm.extend([n3(na, t0), n3(na, t1), n3(nb, tm)]);
                }
            } else {
                f.push(
                    [vid(a, s), vid(a, s + 1), vid(b, s + 1), vid(b, s)],
                    [[u0, va], [u1, va], [u1, vb], [u0, vb]],
                );
                if want_nrm {
                    f.nrm
                        .extend([n3(na, t0), n3(na, t1), n3(nb, t1), n3(nb, t0)]);
                }
            }
        }
    }
    let n_side = side.offsets.len() - 1;
    let n_inner = inn.offsets.len();
    // Append the inner faces after the side faces.
    let base = side.corners.len() as u32;
    side.corners.extend_from_slice(&inn.corners);
    side.offsets.extend(inn.offsets.iter().map(|&o| o + base));
    side.uv.extend_from_slice(&inn.uv);
    side.nrm.extend_from_slice(&inn.nrm);
    let mut faces = side;

    let mut tags: Vec<&'static str> = Vec::with_capacity(n_side + n_inner + 2);
    tags.resize(n_side, "side");
    tags.resize(n_side + n_inner, "inner");
    let mut closed = full;
    let mut caps: [Option<usize>; 2] = [None, None]; // profile point of [bottom, top]
    if !p.lp {
        let ends = [(0usize, false), (n - 1, true)];
        for (i, is_last) in ends {
            if p.on_axis[i] {
                continue;
            }
            if !(full && opts.caps) {
                closed = false;
                continue;
            }
            // The tag follows the cap's normal: the last end's cap faces +axis.
            caps[usize::from(is_last)] = Some(i);
        }
    }
    for (is_last, tag) in [(false, "cap_bottom"), (true, "cap_top")] {
        let Some(i) = caps[usize::from(is_last)] else {
            continue;
        };
        let order: Vec<usize> = if is_last {
            (0..segs).collect()
        } else {
            (0..segs).rev().collect()
        };
        let ny = if is_last { 1.0 } else { -1.0 };
        faces.corners.extend(order.iter().map(|&s| vid(i, s)));
        faces.offsets.push(faces.corners.len() as u32);
        faces.uv.extend(order.iter().map(|&s| {
            let (sn, cs) = ring_sc[s];
            [0.5 + 0.5 * sn, 0.5 + 0.5 * cs]
        }));
        if want_nrm {
            faces.nrm.extend(std::iter::repeat_n(
                to_axis(opts.axis, [0.0, ny, 0.0]),
                segs,
            ));
        }
        tags.push(tag);
    }
    let (uvs, nrms) = (faces.uv, faces.nrm);
    let mut mesh = Mesh::from_flat_polygons_no_report(&pos, &faces.corners, &faces.offsets)
        .map_err(|e| {
            ShapeError::new(
                "profile",
                format!("built an invalid mesh: {e}"),
                "a simple outline",
                "check for repeated or crossing points",
            )
        })?;
    let order: Vec<usize> = mesh
        .faces()
        .flat_map(|f| mesh.face_halfedges(f).map(|h| h.index()))
        .collect();
    let uv = mesh
        .add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2)
        .as_vec2_mut()
        .expect("vec2");
    for (k, &h) in order.iter().enumerate() {
        uv[h] = uvs[k];
    }
    if opts.sharp.is_some() {
        let nl = mesh
            .add_attr(AttrDomain::Corner, NORMAL, AttrKind::Vec3)
            .as_vec3_mut()
            .expect("vec3");
        for (k, &h) in order.iter().enumerate() {
            nl[h] = nrms[k];
        }
    }
    let tags = write_face_tags(&mut mesh, &tags);
    Ok(ShapeOutput {
        mesh,
        tags,
        warnings,
        closed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::shape_tags::{shape_tag_bits, TAG_LAYER};

    fn closed_manifold(m: &Mesh) -> bool {
        m.validate().is_ok() && m.edges().all(|e| !m.is_boundary_edge(e))
    }

    fn signed_volume(m: &Mesh) -> f64 {
        let mut v = 0.0f64;
        for f in m.faces() {
            let vs: Vec<Point3> = m.face_vertices(f).map(|x| m.position(x)).collect();
            for i in 1..vs.len() - 1 {
                let (a, b, c) = (vs[0], vs[i], vs[i + 1]);
                let cr = [
                    b[1] * c[2] - b[2] * c[1],
                    b[2] * c[0] - b[0] * c[2],
                    b[0] * c[1] - b[1] * c[0],
                ];
                v += f64::from(a[0] * cr[0] + a[1] * cr[1] + a[2] * cr[2]) / 6.0;
            }
        }
        v
    }

    fn tags_of(m: &Mesh) -> Vec<&'static str> {
        let l = m
            .attr(AttrDomain::Face, TAG_LAYER)
            .unwrap()
            .as_i32()
            .unwrap();
        const NAMES: [&str; 4] = ["side", "inner", "cap_top", "cap_bottom"];
        m.faces()
            .map(|f| {
                *NAMES
                    .iter()
                    .find(|n| shape_tag_bits(n) as i32 == l[f.index()])
                    .expect("a builder tag")
            })
            .collect()
    }

    fn opts(segments: u32) -> RevolveOptions {
        RevolveOptions {
            segments,
            ..Default::default()
        }
    }

    #[test]
    fn cylinder_profile_is_a_closed_capped_solid() {
        let o = revolve(&[[0.5, 0.0], [0.5, 1.0]], &opts(16)).unwrap();
        assert!(o.closed && closed_manifold(&o.mesh));
        assert_eq!(o.mesh.num_faces(), 18);
        let vol = signed_volume(&o.mesh);
        let exact = std::f64::consts::PI * 0.25;
        assert!(vol > 0.95 * exact && vol < exact, "{vol}");
        let t = tags_of(&o.mesh);
        assert_eq!(t.iter().filter(|x| **x == "side").count(), 16);
        assert_eq!(t[16], "cap_bottom");
        assert_eq!(t[17], "cap_top");
        assert_eq!(
            predict_revolve_faces(&[[0.5, 0.0], [0.5, 1.0]], &opts(16)),
            Some(18)
        );
    }

    #[test]
    fn direction_does_not_matter() {
        let a = revolve(&[[0.0, 0.0], [0.4, 0.0], [0.3, 1.0], [0.0, 1.0]], &opts(12)).unwrap();
        let b = revolve(&[[0.0, 1.0], [0.3, 1.0], [0.4, 0.0], [0.0, 0.0]], &opts(12)).unwrap();
        assert!(closed_manifold(&a.mesh) && closed_manifold(&b.mesh));
        assert!(signed_volume(&a.mesh) > 0.0 && signed_volume(&b.mesh) > 0.0);
        // Poles: one vertex each, triangle fans.
        assert_eq!(a.mesh.num_vertices(), 2 + 2 * 12);
    }

    #[test]
    fn mug_has_inner_faces() {
        let prof = [
            [0.0, 0.0],
            [0.4, 0.0],
            [0.4, 1.0],
            [0.35, 1.0],
            [0.35, 0.1],
            [0.0, 0.1],
        ];
        let o = revolve(&prof, &opts(16)).unwrap();
        assert!(o.closed && closed_manifold(&o.mesh));
        assert!(signed_volume(&o.mesh) > 0.0);
        let t = tags_of(&o.mesh);
        // bottom, outer wall, rim: side; inner wall, inner floor: inner.
        assert_eq!(t.iter().filter(|x| **x == "side").count(), 3 * 16);
        assert_eq!(t.iter().filter(|x| **x == "inner").count(), 2 * 16);
        assert_eq!(o.tags.len(), 2);
    }

    #[test]
    fn closed_ring_and_closed_solid() {
        let ring = [[0.3, 0.0], [0.5, 0.0], [0.5, 0.2], [0.3, 0.2]];
        let o = revolve(
            &ring,
            &RevolveOptions {
                closed: true,
                ..opts(8)
            },
        )
        .unwrap();
        assert!(o.closed && closed_manifold(&o.mesh));
        assert!(signed_volume(&o.mesh) > 0.0);
        assert!(tags_of(&o.mesh).contains(&"inner"));
        // Closed with an axis segment: opens along it.
        let solid = [[0.0, 0.0], [0.5, 0.0], [0.5, 1.0], [0.0, 1.0]];
        let o = revolve(
            &solid,
            &RevolveOptions {
                closed: true,
                ..opts(8)
            },
        )
        .unwrap();
        assert!(o.closed && closed_manifold(&o.mesh));
        assert_eq!(o.mesh.num_faces(), 24);
    }

    #[test]
    fn partial_angle_is_open_and_warns() {
        let o = revolve(
            &[[0.0, 0.0], [0.5, 0.0], [0.5, 1.0], [0.0, 1.0]],
            &RevolveOptions {
                angle_deg: 90.0,
                ..opts(4)
            },
        )
        .unwrap();
        assert!(!o.closed && o.mesh.validate().is_ok());
        assert!(!o.warnings.is_empty());
        assert_eq!(o.mesh.num_faces(), 12);
    }

    #[test]
    fn axes_and_sharp_normals() {
        for axis in [RevolveAxis::X, RevolveAxis::Z] {
            let o = revolve(
                &[[0.0, 0.0], [0.5, 0.0], [0.5, 2.0], [0.0, 2.0]],
                &RevolveOptions {
                    axis,
                    sharp: Some(vec![1, 2]),
                    ..opts(8)
                },
            )
            .unwrap();
            assert!(closed_manifold(&o.mesh) && signed_volume(&o.mesh) > 0.0);
            let bb = o.mesh.bounding_box().unwrap();
            let k = if axis == RevolveAxis::X { 0 } else { 2 };
            assert!((bb.max[k] - 2.0).abs() < 1e-5);
            assert!(o.mesh.attr(AttrDomain::Corner, NORMAL).is_some());
        }
    }

    #[test]
    fn rejects_bad_profiles_with_hints() {
        let bad: &[(&[[f32; 2]], &str)] = &[
            (&[[0.5, 0.0]], "profile"),
            (&[[0.5, 0.0], [-0.1, 1.0]], "profile[1]"),
            (&[[0.5, 0.0], [0.5, 0.0], [0.5, 1.0]], "profile[1]"),
            (&[[0.5, 0.0], [0.0, 0.5], [0.5, 1.0]], "profile[1]"),
            (&[[0.0, 0.0], [0.0, 1.0]], "profile"),
            (&[[f32::NAN, 0.0], [0.5, 1.0]], "profile[0]"),
        ];
        for (p, field) in bad {
            let e = revolve(p, &opts(8)).unwrap_err();
            assert_eq!(&e.field, field, "{p:?}: {e}");
            assert!(!e.hint.is_empty());
            assert_eq!(predict_revolve_faces(p, &opts(8)), None);
        }
        let e = revolve(&[[0.5, 0.0], [0.5, 1.0]], &opts(2)).unwrap_err();
        assert_eq!(e.field, "segments");
    }

    #[test]
    fn random_profiles_are_closed_manifolds() {
        let mut seed = 0x2545_f491_u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32) / (u32::MAX as f32)
        };
        for case in 0..600 {
            let kind = case % 3;
            let (prof, closed) = if kind < 2 {
                // Open profile, rising in y; ends on or off the axis.
                let n = 2 + (rnd() * 8.0) as usize;
                let mut prof: Vec<[f32; 2]> = (0..n)
                    .map(|i| [0.05 + rnd(), i as f32 * 0.3 + rnd() * 0.2])
                    .collect();
                if rnd() < 0.5 {
                    prof[0][0] = 0.0;
                }
                if rnd() < 0.5 {
                    prof[n - 1][0] = 0.0;
                }
                if n == 2 && prof[0][0] == 0.0 && prof[1][0] == 0.0 {
                    continue;
                }
                (prof, false)
            } else {
                // Closed star-shaped loop off the axis (a ring).
                let n = 3 + (rnd() * 9.0) as usize;
                let (cr, cy) = (1.0 + rnd(), rnd());
                let prof: Vec<[f32; 2]> = (0..n)
                    .map(|i| {
                        let a = std::f32::consts::TAU * (i as f32 + 0.4 * rnd()) / n as f32;
                        let r = 0.2 + 0.7 * rnd();
                        [cr + r * a.cos(), cy + r * a.sin()]
                    })
                    .collect();
                (prof, true)
            };
            let mut prof = prof;
            if rnd() < 0.5 {
                prof.reverse();
            }
            let partial = rnd() < 0.25;
            let o = RevolveOptions {
                segments: 3 + (rnd() * 20.0) as u32,
                angle_deg: if partial { 10.0 + rnd() * 300.0 } else { 360.0 },
                closed,
                axis: [RevolveAxis::X, RevolveAxis::Y, RevolveAxis::Z][case % 3],
                ..Default::default()
            };
            let out = revolve(&prof, &o).unwrap_or_else(|e| panic!("case {case}: {prof:?}: {e}"));
            let m = &out.mesh;
            assert!(m.validate().is_ok(), "case {case}");
            assert_eq!(out.closed, !partial, "case {case}");
            if out.closed {
                assert!(closed_manifold(m), "case {case}: {prof:?}");
                assert!(signed_volume(m) > 0.0, "case {case}: {prof:?}");
            }
            assert!(m.positions().iter().flatten().all(|x| x.is_finite()));
            assert_eq!(predict_revolve_faces(&prof, &o), Some(m.num_faces() as u64));
            // Cap tags follow the cap normal along the axis.
            let k = match o.axis {
                RevolveAxis::X => 0,
                RevolveAxis::Y => 1,
                RevolveAxis::Z => 2,
            };
            let t = tags_of(m);
            for (f, tag) in m.faces().zip(&t) {
                if tag.starts_with("cap") {
                    let nz = m.face_normal(f)[k];
                    let want = if *tag == "cap_top" { 1.0 } else { -1.0 };
                    assert!(nz * want > 0.9, "case {case}: {tag} normal {nz}");
                }
            }
        }
    }

    #[test]
    fn rejects_flat_coincident_overlapping_and_tiny() {
        let bad: &[(&[[f32; 2]], &str)] = &[
            (&[[0.0, 0.0], [0.5, 0.0]], "profile"),
            (&[[0.5, 0.0], [1.0, 0.0]], "profile"),
            (&[[0.0, 0.0], [0.5, 0.5], [0.0, 0.0]], "profile[2]"),
            (&[[0.3, 1.0], [0.3, 0.0], [0.5, 0.0], [0.5, 1.0]], "profile"),
            (&[[2e6, 0.0], [0.5, 1.0]], "profile[0]"),
        ];
        for (p, field) in bad {
            let e = revolve(p, &opts(8)).unwrap_err();
            assert_eq!(&e.field, field, "{p:?}: {e}");
            assert!(!e.hint.is_empty());
            assert_eq!(predict_revolve_faces(p, &opts(8)), None);
        }
        // The U channel is fine open.
        let u = [[0.3, 1.0], [0.3, 0.0], [0.5, 0.0], [0.5, 1.0]];
        let o = revolve(
            &u,
            &RevolveOptions {
                caps: false,
                ..opts(8)
            },
        )
        .unwrap();
        assert!(!o.closed);
        let e = revolve(
            &[[0.5, 0.0], [0.5, 1.0]],
            &RevolveOptions {
                angle_deg: 0.001,
                ..opts(8)
            },
        )
        .unwrap_err();
        assert_eq!(e.field, "angle_deg");
    }
}
