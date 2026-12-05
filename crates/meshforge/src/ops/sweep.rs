//! Sweep a closed 2D profile along a 3D path (and its circular case, the
//! pipe / tube).
//!
//! The path is a polyline, optionally smoothed into a centripetal
//! Catmull-Rom curve (Yuksel, Schaefer and Keyser, "Parameterization and
//! applications of Catmull-Rom curves", CAD 43(7), 2011) with `smooth`
//! samples per input segment. The profile is carried along the path by
//! rotation-minimizing frames computed with the double-reflection method of
//! Wang, Juttler, Zheng and Liu, "Computation of rotation minimizing
//! frames", ACM Transactions on Graphics 27(1), 2008. On a closed path the
//! frames' leftover rotation (the holonomy) is spread evenly over the arc
//! length so the last ring meets the first without a seam.
//!
//! Corners are mitred: at each path point the ring lies in the plane that
//! bisects the turn and is stretched by `1 / cos(turn / 2)` across the bend,
//! so a polyline railing keeps its thickness through its corners.
//!
//! Tight turns: when the profile reaches further across a bend than the
//! local turn radius, neighbouring rings would cross and fold the surface.
//! [`TightTurns::Clamp`] (the default) shrinks the profile at those path
//! points just enough to stop the fold; [`TightTurns::Warn`] keeps the size
//! and only reports it. Both report the worst point.
//!
//! Output faces, in order: the side quads (ring by ring), then the start cap,
//! then the end cap ([`SweepResult::side`], `cap_start`, `cap_end`). A solid
//! profile gets one n-gon per cap; a hollow one (`inner`) gets a ring of
//! quads. Trigonometry comes from the `libm` crate, so native and wasm32
//! build the same bits.
//!
//! Closed paths have no caps. The mesh carries a corner `uv0` layer:
//! U around the profile, V along the path; caps are mapped flat.

use crate::attr::{AttrData, AttrDomain, AttrKind, UV0};
use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use crate::mesh::{HalfEdge, Mesh, DEAD, NONE};

/// Most profile points.
pub const MAX_PROFILE_POINTS: usize = 4096;
/// Most path points (before smoothing).
pub const MAX_PATH_POINTS: usize = 65_536;
/// Most samples per path segment.
pub const MAX_SMOOTH: u32 = 64;
/// cos(175 deg): sharper turns are rejected.
const MIN_TURN_COS: f32 = -0.996_194_7;
/// cos(87.5 deg), half the sharpest turn: the largest mitre stretch is 1/this.
const MIN_HALF_COS: f32 = 0.043_619_38;

/// What to do where the profile is wider than the path's turn radius.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TightTurns {
    /// Shrink the profile there until the rings no longer cross (default).
    #[default]
    Clamp,
    /// Keep the size (the surface may fold there) and warn.
    Warn,
}

/// Inputs of [`sweep`].
#[derive(Clone, Debug)]
pub struct SweepOptions<'a> {
    /// Closed outline in the profile plane: `[x, y]`, where x runs along the
    /// frame's side axis and y along its up axis. Either winding.
    pub profile: &'a [[f32; 2]],
    /// Optional hole with the same number of points as `profile`, lying
    /// inside it, point `k` facing outline point `k` (makes a hollow sweep
    /// with ring caps).
    pub inner: Option<&'a [[f32; 2]]>,
    /// Path points.
    pub path: &'a [Point3],
    /// The path is a loop (last point joins the first).
    pub closed: bool,
    /// Samples per path segment of a centripetal Catmull-Rom curve through
    /// the points; 0 or 1 keeps the polyline.
    pub smooth: u32,
    /// Twist about the path from start to end, degrees (closed paths: a
    /// multiple of 360).
    pub twist_deg: f32,
    /// Profile scale at the start and at the end, linear in arc length.
    pub scale: [f32; 2],
    /// Close the ends of an open path.
    pub caps: bool,
    /// Where the profile's +y points at the start (projected across the
    /// path). Default +Y, or +Z when the path starts along Y.
    pub up: Option<Vec3>,
    /// Tight-turn policy.
    pub tight_turns: TightTurns,
}

impl<'a> SweepOptions<'a> {
    /// Defaults for a profile and a path.
    pub fn new(profile: &'a [[f32; 2]], path: &'a [Point3]) -> Self {
        SweepOptions {
            profile,
            inner: None,
            path,
            closed: false,
            smooth: 0,
            twist_deg: 0.0,
            scale: [1.0, 1.0],
            caps: true,
            up: None,
            tight_turns: TightTurns::Clamp,
        }
    }
}

/// A rejected input: which field, why, the accepted values and what to do.
#[derive(Clone, Debug, PartialEq)]
pub struct SweepError {
    /// The offending input (`profile`, `path`, `twist_deg`, ...).
    pub field: &'static str,
    /// What is wrong.
    pub reason: String,
    /// What is accepted.
    pub valid: String,
    /// How to fix it.
    pub hint: String,
}

impl std::fmt::Display for SweepError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} ({})", self.field, self.reason, self.hint)
    }
}

impl std::error::Error for SweepError {}

fn err(field: &'static str, reason: String, valid: &str, hint: &str) -> SweepError {
    SweepError {
        field,
        reason,
        valid: valid.into(),
        hint: hint.into(),
    }
}

/// What [`sweep`] built.
#[derive(Clone, Debug)]
pub struct SweepResult {
    /// The swept surface.
    pub mesh: Mesh,
    /// Side faces: `[first id, count]`.
    pub side: [u32; 2],
    /// Start cap faces: `[first id, count]` (count 0 without caps).
    pub cap_start: [u32; 2],
    /// End cap faces: `[first id, count]`.
    pub cap_end: [u32; 2],
    /// Path points the profile was shrunk at (clamp mode).
    pub clamped_points: usize,
    /// Rings that fold (warn mode), else 0.
    pub folded_points: usize,
    /// The path was treated as closed.
    pub closed: bool,
    /// Non-fatal notes, each saying what to change.
    pub warnings: Vec<String>,
}

/// Faces [`sweep`] builds at most, from the input sizes only (no
/// allocation): `profile_points` per ring segment (twice when hollow), plus
/// the caps.
pub fn predict_sweep_faces(
    profile_points: usize,
    hollow: bool,
    path_points: usize,
    closed: bool,
    smooth: u32,
    caps: bool,
) -> u64 {
    let n = profile_points as u64;
    let p = path_points as u64;
    let spans = if closed { p } else { p.saturating_sub(1) };
    let segs = spans.saturating_mul(smooth.max(1) as u64);
    let loops = if hollow { 2 } else { 1 };
    let side = segs.saturating_mul(n).saturating_mul(loops);
    let cap = if closed || !caps {
        0
    } else if hollow {
        n.saturating_mul(2)
    } else {
        2
    };
    side.saturating_add(cap)
}

fn finite2(p: [f32; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

fn signed_area(p: &[[f32; 2]]) -> f64 {
    let n = p.len();
    (0..n)
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % n]);
            a[0] as f64 * b[1] as f64 - b[0] as f64 * a[1] as f64
        })
        .sum::<f64>()
        * 0.5
}

/// Proper crossing of segments ab and cd (shared endpoints excluded).
fn segments_cross(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> bool {
    let o = |p: [f32; 2], q: [f32; 2], r: [f32; 2]| {
        (q[0] as f64 - p[0] as f64) * (r[1] as f64 - p[1] as f64)
            - (q[1] as f64 - p[1] as f64) * (r[0] as f64 - p[0] as f64)
    };
    let (d1, d2, d3, d4) = (o(a, b, c), o(a, b, d), o(c, d, a), o(c, d, b));
    (d1 > 0.0) != (d2 > 0.0) && (d3 > 0.0) != (d4 > 0.0) && d1 != 0.0 && d2 != 0.0 && d3 != 0.0 && d4 != 0.0
}

/// Most points for which the O(n^2) self-crossing check runs.
const MAX_CROSSING_CHECK: usize = 1024;

/// A checked profile: counter-clockwise, without repeated points.
struct Profile {
    points: Vec<[f32; 2]>,
    /// The input was clockwise (and was reversed).
    reversed: bool,
    /// Input index of each kept point (before reversing).
    kept: Vec<usize>,
}

/// Checks a profile and returns it counter-clockwise without repeated
/// points.
fn clean_profile(
    field: &'static str,
    p: &[[f32; 2]],
    warnings: &mut Vec<String>,
) -> Result<Profile, SweepError> {
    if p.len() > MAX_PROFILE_POINTS {
        return Err(err(
            field,
            format!("has {} points", p.len()),
            &format!("3..={MAX_PROFILE_POINTS} points"),
            "use fewer profile points",
        ));
    }
    if let Some(i) = p.iter().position(|&q| !finite2(q)) {
        return Err(err(
            field,
            format!("point {i} is not a finite number"),
            "finite [x, y] pairs",
            "replace NaN/inf coordinates",
        ));
    }
    let ext = p
        .iter()
        .fold(0.0f32, |m, q| m.max(q[0].abs()).max(q[1].abs()));
    let eps = 1e-6 * ext.max(1e-12);
    let mut out: Vec<[f32; 2]> = Vec::with_capacity(p.len());
    let mut kept: Vec<usize> = Vec::with_capacity(p.len());
    for (i, &q) in p.iter().enumerate() {
        if out
            .last()
            .is_some_and(|l: &[f32; 2]| (l[0] - q[0]).abs() <= eps && (l[1] - q[1]).abs() <= eps)
        {
            continue;
        }
        out.push(q);
        kept.push(i);
    }
    while out.len() > 1 {
        let (f, l) = (out[0], out[out.len() - 1]);
        if (f[0] - l[0]).abs() <= eps && (f[1] - l[1]).abs() <= eps {
            out.pop();
            kept.pop();
        } else {
            break;
        }
    }
    if out.len() < p.len() && p.len() >= 3 {
        warnings.push(format!(
            "{field}: dropped {} repeated point(s) (the outline closes itself; do not repeat the first point at the end)",
            p.len() - out.len()
        ));
    }
    if out.len() < 3 {
        return Err(err(
            field,
            format!("has {} distinct point(s)", out.len()),
            "at least 3 distinct [x, y] points forming a closed outline",
            "give the outline's corners in order, e.g. a square [[-0.5,-0.5],[0.5,-0.5],[0.5,0.5],[-0.5,0.5]]",
        ));
    }
    let area = signed_area(&out);
    if area.abs() <= (ext as f64 * ext as f64) * 1e-9 {
        return Err(err(
            field,
            "encloses no area (its points lie on one line)".into(),
            "a closed outline with non-zero area",
            "spread the points out in both x and y",
        ));
    }
    let n = out.len();
    if n > MAX_CROSSING_CHECK {
        warnings.push(format!(
            "{field}: has {n} points, so it was not checked for self-crossing edges (only outlines up to {MAX_CROSSING_CHECK} points are); make sure it goes around once"
        ));
    } else {
        for i in 0..n {
            for j in i + 2..n {
                if i == 0 && j == n - 1 {
                    continue;
                }
                if segments_cross(out[i], out[(i + 1) % n], out[j], out[(j + 1) % n]) {
                    return Err(err(
                        field,
                        format!("edges {i}-{} and {j}-{} cross", (i + 1) % n, (j + 1) % n),
                        "a simple outline (it goes around once without crossing itself)",
                        "reorder the points so the outline goes around its shape once",
                    ));
                }
            }
        }
    }
    let reversed = area < 0.0;
    if reversed {
        out.reverse();
    }
    Ok(Profile {
        points: out,
        reversed,
        kept,
    })
}

/// Even-odd point-in-polygon test.
fn inside(poly: &[[f32; 2]], q: [f32; 2]) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > q[1]) != (b[1] > q[1]) {
            let x = a[0] as f64
                + (q[1] as f64 - a[1] as f64) * (b[0] as f64 - a[0] as f64)
                    / (b[1] as f64 - a[1] as f64);
            if (q[0] as f64) < x {
                c = !c;
            }
        }
    }
    c
}

/// Centripetal Catmull-Rom point between `p1` and `p2` at `u` in [0, 1]
/// (Barry-Goldman pyramid).
fn catmull_rom(p0: Point3, p1: Point3, p2: Point3, p3: Point3, u: f32) -> Point3 {
    let knot = |a: Point3, b: Point3| length(sub(b, a)).sqrt().max(1e-12);
    let t0 = 0.0f32;
    let t1 = t0 + knot(p0, p1);
    let t2 = t1 + knot(p1, p2);
    let t3 = t2 + knot(p2, p3);
    let t = t1 + (t2 - t1) * u;
    let lerp = |a: Point3, b: Point3, ta: f32, tb: f32| {
        let w = (t - ta) / (tb - ta);
        add(scale(a, 1.0 - w), scale(b, w))
    };
    let a1 = lerp(p0, p1, t0, t1);
    let a2 = lerp(p1, p2, t1, t2);
    let a3 = lerp(p2, p3, t2, t3);
    let b1 = lerp(a1, a2, t0, t2);
    let b2 = lerp(a2, a3, t1, t3);
    lerp(b1, b2, t1, t2)
}

/// Rotates `v` about unit axis `k` by `a` radians (Rodrigues).
fn rotate(v: Vec3, k: Vec3, a: f32) -> Vec3 {
    let (s, c) = (libm::sinf(a), libm::cosf(a));
    add(
        add(scale(v, c), scale(cross(k, v), s)),
        scale(k, dot(k, v) * (1.0 - c)),
    )
}

/// Reflects `v` in the plane normal to `n` (`c = n.n`).
fn reflect(v: Vec3, n: Vec3, c: f32) -> Vec3 {
    sub(v, scale(n, 2.0 / c * dot(n, v)))
}

/// Sweeps `o.profile` along `o.path`.
///
/// This library call has no face limit: the output has about
/// [`predict_sweep_faces`] faces, so callers that take untrusted sizes
/// should check that first (the command API does, against its budget).
pub fn sweep(o: &SweepOptions) -> Result<SweepResult, SweepError> {
    sweep_with(o, false)
}

/// [`sweep`]; `reference` builds the mesh with the general polygon builder
/// instead of [`grid_mesh`] (tests compare the two).
fn sweep_with(o: &SweepOptions, reference: bool) -> Result<SweepResult, SweepError> {
    let mut warnings = Vec::new();
    // ---- profile -------------------------------------------------------
    let prof = clean_profile("profile", o.profile, &mut warnings)?;
    let reversed = prof.reversed;
    let outer = prof.points;
    let inner = match o.inner {
        None => None,
        Some(ip) => {
            let mut w = Vec::new();
            let ip_ = clean_profile("inner", ip, &mut w)?;
            let (inn, rev) = (ip_.points, ip_.reversed);
            if ip.len() != o.profile.len() || ip_.kept != prof.kept {
                return Err(err(
                    "inner",
                    format!(
                        "has {} points ({} after dropping repeats), the profile {} ({}), so point k of the hole does not face point k of the outline",
                        ip.len(),
                        inn.len(),
                        o.profile.len(),
                        outer.len()
                    ),
                    "as many points as the profile, repeated at the same places (best: none)",
                    "give the hole the same number of points as the outline, in the same order, without repeats",
                ));
            }
            if rev != reversed {
                return Err(err(
                    "inner",
                    format!(
                        "goes {}, the profile {}",
                        if rev { "clockwise" } else { "counter-clockwise" },
                        if reversed { "clockwise" } else { "counter-clockwise" }
                    ),
                    "the same direction as the profile",
                    "list the hole's points in the same order (direction) as the outline's",
                ));
            }
            // The hole must lie strictly inside the outline.
            let n = outer.len();
            if let Some(k) = (0..n).find(|&k| !inside(&outer, inn[k])) {
                return Err(err(
                    "inner",
                    format!("point {k} lies outside the profile"),
                    "a hole strictly inside the profile",
                    "shrink the hole (e.g. a smaller inner_radius) so it stays inside the outline",
                ));
            }
            if n <= MAX_CROSSING_CHECK {
                for i in 0..n {
                    for j in 0..n {
                        if segments_cross(outer[i], outer[(i + 1) % n], inn[j], inn[(j + 1) % n]) {
                            return Err(err(
                                "inner",
                                format!("hole edge {j}-{} crosses profile edge {i}-{}", (j + 1) % n, (i + 1) % n),
                                "a hole strictly inside the profile",
                                "shrink the hole so its outline does not cross the outer one",
                            ));
                        }
                    }
                }
            }
            Some(inn)
        }
    };
    let n = outer.len();
    // ---- path ----------------------------------------------------------
    if o.path.len() > MAX_PATH_POINTS {
        return Err(err(
            "path",
            format!("has {} points", o.path.len()),
            &format!("2..={MAX_PATH_POINTS} points"),
            "use fewer path points (smooth adds samples between them)",
        ));
    }
    if let Some(i) = o
        .path
        .iter()
        .position(|p| !p.iter().all(|x| x.is_finite()))
    {
        return Err(err(
            "path",
            format!("point {i} is not a finite number"),
            "finite [x, y, z] points",
            "replace NaN/inf coordinates",
        ));
    }
    if o.smooth > MAX_SMOOTH {
        return Err(err(
            "smooth",
            format!("is {}", o.smooth),
            &format!("0..={MAX_SMOOTH} samples per segment"),
            "lower smooth; 8 is plenty for props",
        ));
    }
    for (f, s) in [("scale", o.scale[0]), ("scale", o.scale[1])] {
        if !(s.is_finite() && s > 0.0) {
            return Err(err(
                f,
                format!("{s} is not a positive number"),
                "> 0",
                "use a small positive scale such as 0.01 for a point-like end",
            ));
        }
    }
    if !o.twist_deg.is_finite() {
        return Err(err("twist_deg", "is not finite".into(), "a finite number of degrees", "use e.g. 90"));
    }
    let (lo, hi) = o.path.iter().fold(
        ([f32::MAX; 3], [f32::MIN; 3]),
        |(lo, hi), p| {
            (
                [lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])],
                [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])],
            )
        },
    );
    let diag = if o.path.is_empty() { 0.0 } else { length(sub(hi, lo)) };
    if !diag.is_finite() {
        return Err(err(
            "path",
            "spans more than a 32-bit float can hold".into(),
            "coordinates well below 1e19",
            "use scene units (metres): props are a few units across",
        ));
    }
    let eps = 1e-6 * diag.max(1e-12);
    let mut pts: Vec<Point3> = Vec::with_capacity(o.path.len());
    let mut src: Vec<usize> = Vec::with_capacity(o.path.len());
    for (i, &p) in o.path.iter().enumerate() {
        if pts.last().is_some_and(|&l| length(sub(l, p)) <= eps) {
            continue;
        }
        pts.push(p);
        src.push(i);
    }
    let dropped = o.path.len() - pts.len();
    let mut closed = o.closed;
    // A last point repeating the first closes the loop (when 3+ distinct
    // points remain; otherwise the turn-back check below names it).
    if pts.len() >= 4 && length(sub(pts[0], pts[pts.len() - 1])) <= eps {
        pts.pop();
        let src_last = src.pop().expect("4+ points");
        let turns = o.twist_deg / 360.0;
        let tapered = (o.scale[0] - o.scale[1]).abs() > 1e-6 * o.scale[0].max(o.scale[1]);
        let twisted = (turns - turns.round()).abs() > 1e-4;
        if !closed && (tapered || twisted) {
            // Keep it open: a taper or a part-turn twist cannot meet itself.
            pts.push(o.path[src_last]);
            src.push(src_last);
            warnings.push(format!(
                "path: it ends where it starts but has {}, so it stays open with caps at the shared point; pass \"closed\":true (with one scale and a whole number of turns) for a seamless loop",
                if tapered { "a [start, end] scale" } else { "a twist that is not a multiple of 360" }
            ));
        } else if !closed {
            closed = true;
            warnings.push("path: it ends where it starts, so it was treated as closed (no caps; pass \"closed\":true to say so)".into());
        }
    }
    if dropped > 0 {
        warnings.push(format!(
            "path: dropped {dropped} repeated point(s)"
        ));
    }
    let need = if closed { 3 } else { 2 };
    if pts.len() < need {
        return Err(err(
            "path",
            format!(
                "has {} distinct point(s){}",
                pts.len(),
                if o.path.len() > pts.len() { " after dropping repeats" } else { "" }
            ),
            if closed { "at least 3 distinct points for a closed path" } else { "at least 2 distinct points" },
            "give the path's points in order, e.g. [[0,0,0],[0,1,0]] for a straight run up Y",
        ));
    }
    if closed && (o.scale[0] - o.scale[1]).abs() > 1e-6 * o.scale[0].max(o.scale[1]) {
        return Err(err(
            "scale",
            format!("start {} and end {} differ on a closed path", o.scale[0], o.scale[1]),
            "one number on a closed path",
            "the ends meet, so use one scale, or open the path (closed:false) to taper it",
        ));
    }
    let turns = o.twist_deg / 360.0;
    if closed && (turns - turns.round()).abs() > 1e-4 {
        return Err(err(
            "twist_deg",
            format!("{} is not a whole number of turns on a closed path", o.twist_deg),
            "a multiple of 360 on a closed path",
            "the ends meet, so twist by 0, 360, 720, ...; or open the path (closed:false)",
        ));
    }
    // ---- smoothing -----------------------------------------------------
    let m = pts.len();
    let s = o.smooth.max(1) as usize;
    let (samples, sample_src): (Vec<Point3>, Vec<usize>) = if s == 1 {
        (pts.clone(), src.clone())
    } else {
        let spans = if closed { m } else { m - 1 };
        let at = |i: isize| -> Point3 {
            if closed {
                pts[i.rem_euclid(m as isize) as usize]
            } else if i < 0 {
                sub(scale(pts[0], 2.0), pts[1])
            } else if i as usize >= m {
                sub(scale(pts[m - 1], 2.0), pts[m - 2])
            } else {
                pts[i as usize]
            }
        };
        let mut v = Vec::with_capacity(spans * s + 1);
        let mut vs = Vec::with_capacity(spans * s + 1);
        for i in 0..spans as isize {
            let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
            for k in 0..s {
                v.push(if k == 0 {
                    p1
                } else {
                    catmull_rom(p0, p1, p2, p3, k as f32 / s as f32)
                });
                vs.push(src[i as usize]);
            }
        }
        if !closed {
            v.push(pts[m - 1]);
            vs.push(src[m - 1]);
        }
        (v, vs)
    };
    let r = samples.len();
    let segs = if closed { r } else { r - 1 };
    let next = |i: usize| (i + 1) % r;
    // Segment directions and lengths.
    let mut dir = Vec::with_capacity(segs);
    let mut seg_len = Vec::with_capacity(segs);
    for i in 0..segs {
        let d = sub(samples[next(i)], samples[i]);
        let l = length(d);
        dir.push(scale(d, 1.0 / l.max(1e-30)));
        seg_len.push(l);
    }
    // Ring tangent, mitre cosine (cos of half the turn) and bend direction.
    let mut tan = Vec::with_capacity(r);
    let mut half_cos = Vec::with_capacity(r);
    let mut bend = Vec::with_capacity(r);
    for i in 0..r {
        let (d0, d1) = match (closed, i) {
            (false, 0) => (dir[0], dir[0]),
            (false, i) if i == r - 1 => (dir[segs - 1], dir[segs - 1]),
            (_, i) => (dir[(i + segs - 1) % segs], dir[i % segs]),
        };
        let c = dot(d0, d1);
        if c < MIN_TURN_COS {
            return Err(err(
                "path",
                format!(
                    "turns back on itself (more than 175 degrees) at point {}",
                    sample_src[i]
                ),
                "turns below 175 degrees at every point",
                "remove that point or move it sideways so the path rounds the corner",
            ));
        }
        let t = normalize(add(d0, d1));
        tan.push(t);
        // At most a 175 degree turn (checked above), so cos(turn / 2) >=
        // cos(87.5 deg); the clamp only guards rounding.
        half_cos.push(dot(t, d1).clamp(MIN_HALF_COS, 1.0));
        bend.push(normalize(sub(d1, d0)));
    }
    // ---- rotation-minimizing frames (Wang et al. 2008, double reflection)
    let t0 = tan[0];
    let up0 = match o.up {
        Some(u) if u.iter().all(|x| x.is_finite()) && length(u) > 0.0 => {
            let u = normalize(u);
            if dot(u, t0).abs() > 0.999 {
                return Err(err(
                    "up",
                    "points along the path's start direction".into(),
                    "a direction not parallel to the path's first segment",
                    "pick an up that is across the path, e.g. [0,0,1] for a path along Y",
                ));
            }
            u
        }
        Some(_) => {
            return Err(err("up", "is zero or not finite".into(), "a non-zero direction", "use e.g. [0,1,0]"))
        }
        None if dot(t0, [0.0, 1.0, 0.0]).abs() > 0.99 => [0.0, 0.0, 1.0],
        None => [0.0, 1.0, 0.0],
    };
    let mut ups: Vec<Vec3> = Vec::with_capacity(r);
    ups.push(normalize(sub(up0, scale(t0, dot(up0, t0)))));
    let step = |rr: Vec3, ti: Vec3, xi: Point3, xj: Point3, tj: Vec3| -> Vec3 {
        let v1 = sub(xj, xi);
        let c1 = dot(v1, v1);
        if c1 <= 0.0 {
            return rr;
        }
        let rl = reflect(rr, v1, c1);
        let tl = reflect(ti, v1, c1);
        let v2 = sub(tj, tl);
        let c2 = dot(v2, v2);
        let out = if c2 <= 1e-20 { rl } else { reflect(rl, v2, c2) };
        // Keep it unit and exactly across the tangent against drift.
        normalize(sub(out, scale(tj, dot(out, tj))))
    };
    for i in 0..r - 1 {
        let u = step(ups[i], tan[i], samples[i], samples[i + 1], tan[i + 1]);
        ups.push(u);
    }
    // Arc length at each ring.
    let mut arc = Vec::with_capacity(r + 1);
    arc.push(0.0f32);
    for l in &seg_len {
        arc.push(arc[arc.len() - 1] + l);
    }
    let total = arc[segs].max(1e-30);
    // Holonomy on closed paths: the angle from the carried-around frame back
    // to the first one, spread over the length.
    let mut extra = 0.0f32;
    if closed {
        let back = step(ups[r - 1], tan[r - 1], samples[r - 1], samples[0], tan[0]);
        extra = libm::atan2f(dot(cross(back, ups[0]), tan[0]), dot(back, ups[0]));
    }
    let twist = o.twist_deg * (std::f32::consts::PI / 180.0) + extra;
    // ---- per-ring frame, scale and offsets ------------------------------
    struct Ring {
        side: Vec3,
        up: Vec3,
        s: f32,
    }
    let mut rings: Vec<Ring> = (0..r)
        .map(|i| {
            let f = arc[i] / total;
            let up = if twist != 0.0 { rotate(ups[i], tan[i], twist * f) } else { ups[i] };
            Ring {
                side: cross(up, tan[i]),
                up,
                s: o.scale[0] + (o.scale[1] - o.scale[0]) * f,
            }
        })
        .collect();
    // Tight turns: per segment, rings i and i+1 shorten its inner side by
    // (w . bend) * tan(turn/2) each; they cross when that reaches the length.
    let tan_half = |i: usize| {
        let c = half_cos[i];
        (1.0 - c * c).max(0.0).sqrt() / c
    };
    let tan_halves: Vec<f32> = (0..r).map(tan_half).collect();
    let reach = |rg: &Ring, i: usize, k: usize| -> f32 {
        let w = add(scale(rg.side, outer[k][0]), scale(rg.up, outer[k][1]));
        (dot(w, bend[i]) * rg.s).max(0.0) * tan_halves[i]
    };
    // Each ring's reach per profile point, once (every ring borders two
    // segments).
    let reaches: Vec<f32> = (0..r)
        .flat_map(|i| (0..n).map(move |k| (i, k)))
        .map(|(i, k)| reach(&rings[i], i, k))
        .collect();
    let mut factor = vec![1.0f32; r];
    let mut worst: Option<(f32, usize)> = None;
    let mut folded = 0usize;
    for j in 0..segs {
        let (a, b) = (j, next(j));
        let (ra, rb) = (&reaches[a * n..(a + 1) * n], &reaches[b * n..(b + 1) * n]);
        let need = ra.iter().zip(rb).map(|(x, y)| x + y).fold(0.0f32, f32::max);
        if need >= seg_len[j] * 0.999 {
            let ratio = need / seg_len[j];
            let at = if tan_half(a) >= tan_half(b) { a } else { b };
            if worst.is_none_or(|(w, _)| ratio > w) {
                worst = Some((ratio, sample_src[at]));
            }
            match o.tight_turns {
                TightTurns::Clamp => {
                    let c = 0.9 * seg_len[j] / need;
                    factor[a] = factor[a].min(c);
                    factor[b] = factor[b].min(c);
                }
                TightTurns::Warn => folded += 1,
            }
        }
    }
    // Ease each shrink over its neighbours (EASE rings each side), so a
    // clamped bend tapers in and out instead of leaving a notch.
    const EASE: usize = 3;
    if factor.iter().any(|&f| f < 1.0) {
        let base = factor.clone();
        for (i, f) in factor.iter_mut().enumerate() {
            for d in 1..=EASE {
                for j in [i.checked_sub(d), Some(i + d)].into_iter().flatten() {
                    let j = if closed { j % r } else if j < r { j } else { continue };
                    let ease = base[j] + (1.0 - base[j]) * d as f32 / (EASE + 1) as f32;
                    *f = f.min(ease);
                }
            }
            if closed {
                for d in 1..=EASE {
                    let j = (i + r - d) % r;
                    let ease = base[j] + (1.0 - base[j]) * d as f32 / (EASE + 1) as f32;
                    *f = f.min(ease);
                }
            }
        }
    }
    let clamped = factor.iter().filter(|&&f| f < 1.0).count();
    if let Some((ratio, at)) = worst {
        let fix = "smooth the path (e.g. \"smooth\":8) and space its points further apart around the bend, or make the profile smaller";
        match o.tight_turns {
            TightTurns::Clamp => {
                let minf = factor.iter().fold(1.0f32, |a, &b| a.min(b));
                warnings.push(format!(
                    "tight turn: the profile reaches {ratio:.2}x past the turn radius near path point {at}; it was shrunk at {clamped} ring(s) (down to {:.0}%) so the surface does not fold. To keep the full size, {fix}",
                    minf * 100.0
                ));
            }
            TightTurns::Warn => warnings.push(format!(
                "tight turn: the profile reaches {ratio:.2}x past the turn radius near path point {at}; the surface folds over itself at {folded} segment(s). {fix}, or use \"tight_turns\":\"clamp\""
            )),
        }
    }
    for (rg, f) in rings.iter_mut().zip(&factor) {
        rg.s *= f;
    }
    // ---- build -----------------------------------------------------------
    let loops: Vec<&[[f32; 2]]> = match &inner {
        Some(i) => vec![&outer, i],
        None => vec![&outer],
    };
    // Sizes past the 32-bit half-edge handles are refused before anything
    // is allocated (the general builder's limit).
    {
        let caps = o.caps && !closed;
        let cap_corners = match (caps, &inner) {
            (false, _) => 0,
            (true, None) => 2 * n,
            (true, Some(_)) => 8 * n,
        };
        let nv = r.saturating_mul(n).saturating_mul(loops.len());
        let nc = (4 * loops.len()).saturating_mul(segs).saturating_mul(n).saturating_add(cap_corners);
        if nv >= (DEAD / 4) as usize || nc >= (DEAD / 4) as usize {
            return Err(err(
                "path",
                format!("the swept surface could not be built: {}", crate::mesh::BuildError::TooLarge),
                "fewer than about a billion corners",
                "use fewer path points, smooth samples or profile points",
            ));
        }
    }
    let mut pos: Vec<Point3> = Vec::with_capacity(r * n * loops.len());
    for prof in &loops {
        for (i, rg) in rings.iter().enumerate() {
            let inv = 1.0 / half_cos[i];
            for q in prof.iter() {
                let w = add(scale(rg.side, q[0] * rg.s), scale(rg.up, q[1] * rg.s));
                let b = bend[i];
                let w = add(w, scale(b, dot(w, b) * (inv - 1.0)));
                pos.push(add(samples[i], w));
            }
        }
    }
    let vid = |l: usize, i: usize, k: usize| (l * r * n + (i % r) * n + (k % n)) as u32;
    // Perimeter fractions for U.
    let perim = |p: &[[f32; 2]]| -> Vec<f32> {
        let mut acc = vec![0.0f32];
        for k in 0..n {
            let (a, b) = (p[k], p[(k + 1) % n]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let d = (dx * dx + dy * dy).sqrt();
            acc.push(acc[k] + d);
        }
        let t = acc[n].max(1e-30);
        acc.iter().map(|x| x / t).collect()
    };
    // Faces as flat corner lists (`offsets[f]..offsets[f + 1]`).
    let side_faces = loops.len() * segs * n;
    let mut corners: Vec<u32> = Vec::with_capacity(4 * side_faces + 8 * n);
    let mut offsets: Vec<u32> = Vec::with_capacity(side_faces + 2 * n + 1);
    offsets.push(0);
    let caps = o.caps && !closed;
    let cap_kind = match (caps, &inner) {
        (false, _) => CapKind::None,
        (true, None) => CapKind::Solid,
        (true, Some(_)) => CapKind::Hollow,
    };
    let grid = Grid { n, segs, loops: loops.len(), closed, caps: cap_kind };
    let nc = 4 * side_faces
        + match cap_kind {
            CapKind::None => 0,
            CapKind::Solid => 2 * n,
            CapKind::Hollow => 8 * n,
        };
    let map = (!reference).then(|| CornerMap::new(&grid, nc));
    let mut uvs = UvSink {
        map: map.as_ref().map(|m| &m.c2h[..]),
        data: match &map {
            Some(m) => vec![[0.0; 2]; m.nh],
            None => Vec::with_capacity(nc),
        },
        next: 0,
    };
    let mut face = |corners: &mut Vec<u32>, v: &[u32]| {
        corners.extend_from_slice(v);
        offsets.push(corners.len() as u32);
    };
    for (l, prof) in loops.iter().enumerate() {
        let u = perim(prof);
        for i in 0..segs {
            let (v0, v1) = (arc[i] / total, arc[i + 1] / total);
            for k in 0..n {
                let (a, b, c, d) = (vid(l, i, k), vid(l, i, k + 1), vid(l, i + 1, k + 1), vid(l, i + 1, k));
                let (ua, ub) = (u[k], u[k + 1]);
                if l == 0 {
                    face(&mut corners, &[a, b, c, d]);
                    uvs.extend([[ua, v0], [ub, v0], [ub, v1], [ua, v1]]);
                } else {
                    face(&mut corners, &[a, d, c, b]);
                    uvs.extend([[ua, v0], [ua, v1], [ub, v1], [ub, v0]]);
                }
            }
        }
    }
    let side_count = side_faces as u32;
    let (mut cs, mut ce) = (0u32, 0u32);
    if caps {
        let (mn, mx) = outer.iter().fold(([f32::MAX; 2], [f32::MIN; 2]), |(a, b), q| {
            ([a[0].min(q[0]), a[1].min(q[1])], [b[0].max(q[0]), b[1].max(q[1])])
        });
        let ext = (mx[0] - mn[0]).max(mx[1] - mn[1]).max(1e-30);
        let cap_uv = |q: [f32; 2]| [(q[0] - mn[0]) / ext, 1.0 - (q[1] - mn[1]) / ext];
        let last = r - 1;
        match &inner {
            None => {
                let v: Vec<u32> = (0..n).rev().map(|k| vid(0, 0, k)).collect();
                face(&mut corners, &v);
                uvs.extend((0..n).rev().map(|k| cap_uv(outer[k])));
                let v: Vec<u32> = (0..n).map(|k| vid(0, last, k)).collect();
                face(&mut corners, &v);
                uvs.extend((0..n).map(|k| cap_uv(outer[k])));
                cs = 1;
                ce = 1;
            }
            Some(inn) => {
                for k in 0..n {
                    let k1 = (k + 1) % n;
                    face(&mut corners, &[vid(0, 0, k), vid(1, 0, k), vid(1, 0, k1), vid(0, 0, k1)]);
                    uvs.extend([cap_uv(outer[k]), cap_uv(inn[k]), cap_uv(inn[k1]), cap_uv(outer[k1])]);
                }
                for k in 0..n {
                    let k1 = (k + 1) % n;
                    face(&mut corners, &[vid(0, last, k), vid(0, last, k1), vid(1, last, k1), vid(1, last, k)]);
                    uvs.extend([cap_uv(outer[k]), cap_uv(outer[k1]), cap_uv(inn[k1]), cap_uv(inn[k])]);
                }
                cs = n as u32;
                ce = n as u32;
            }
        }
    }
    if pos.iter().any(|p| !p.iter().all(|x| x.is_finite())) {
        return Err(err(
            "scale",
            "the profile times scale and the mitre stretch overflows 32-bit floats".into(),
            "profile coordinates and scale whose product stays well below 1e19",
            "use scene units (metres): lower scale or the profile's coordinates",
        ));
    }
    debug_assert_eq!(corners.len(), nc);
    debug_assert_eq!(uvs.next, nc);
    let uvs = uvs.data;
    let mesh = match map {
        None => reference_mesh(&pos, &corners, &offsets, &uvs)?,
        Some(map) => grid_mesh(pos, corners, offsets, map, uvs),
    };
    Ok(SweepResult {
        mesh,
        side: [0, side_count],
        cap_start: [side_count, cs],
        cap_end: [side_count + cs, ce],
        clamped_points: clamped,
        folded_points: folded,
        closed,
        warnings,
    })
}

/// What closes the ends of an open sweep.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CapKind {
    None,
    /// One n-gon per end.
    Solid,
    /// A ring of quads per end (hollow profile).
    Hollow,
}

/// The face layout [`sweep`] emits: per loop (outer, then inner) `segs`
/// rows of `n` side quads (outer corners `[a, b, c, d]` = ring i point k,
/// ring i point k+1, ring i+1 point k+1, ring i+1 point k; inner ones in the
/// reverse order `[a, d, c, b]`), then the caps.
struct Grid {
    n: usize,
    segs: usize,
    loops: usize,
    closed: bool,
    caps: CapKind,
}

impl Grid {
    /// Corner of side quad (loop `l`, row `i`, column `k mod n`), corner `j`.
    #[inline]
    fn side(&self, l: usize, i: usize, k: usize, j: usize) -> u32 {
        (4 * (l * self.segs * self.n + i * self.n + k % self.n) + j) as u32
    }

    /// The corner running along the same edge the other way (`NONE` on the
    /// open rims), for every corner of the layout. Equal to what the general
    /// builder's edge pairing finds: every edge here is used once each way.
    fn partners(&self, nc: usize) -> Vec<u32> {
        let (n, segs) = (self.n, self.segs);
        let cb = 4 * self.loops * segs * n;
        let mut p = Vec::with_capacity(nc);
        for l in 0..self.loops {
            for i in 0..segs {
                // The neighbouring rows (wrapping on a closed path).
                let below = if i > 0 { Some(i - 1) } else if self.closed { Some(segs - 1) } else { None };
                let above = if i + 1 < segs { Some(i + 1) } else if self.closed { Some(0) } else { None };
                for k in 0..n {
                    let (kp, kn) = (k + n - 1, k + 1);
                    if l == 0 {
                        // Bottom (ring i, k -> k+1).
                        p.push(match (below, self.caps) {
                            (Some(b), _) => self.side(0, b, k, 2),
                            (None, CapKind::Solid) => (cb + (2 * n - 2 - k) % n) as u32,
                            (None, CapKind::Hollow) => (cb + 4 * k + 3) as u32,
                            (None, CapKind::None) => NONE,
                        });
                        p.push(self.side(0, i, kn, 3));
                        // Top (ring i+1, k+1 -> k).
                        p.push(match (above, self.caps) {
                            (Some(a), _) => self.side(0, a, k, 0),
                            (None, CapKind::Solid) => (cb + n + k) as u32,
                            (None, CapKind::Hollow) => (cb + 4 * n + 4 * k) as u32,
                            (None, CapKind::None) => NONE,
                        });
                        p.push(self.side(0, i, kp, 1));
                    } else {
                        p.push(self.side(1, i, kp, 2));
                        // Top (ring i+1, k -> k+1).
                        p.push(match (above, self.caps) {
                            (Some(a), _) => self.side(1, a, k, 3),
                            (None, CapKind::Hollow) => (cb + 4 * n + 4 * k + 2) as u32,
                            _ => NONE,
                        });
                        p.push(self.side(1, i, kn, 0));
                        // Bottom (ring i, k+1 -> k).
                        p.push(match (below, self.caps) {
                            (Some(b), _) => self.side(1, b, k, 1),
                            (None, CapKind::Hollow) => (cb + 4 * k + 1) as u32,
                            _ => NONE,
                        });
                    }
                }
            }
        }
        let last = segs - 1;
        match self.caps {
            CapKind::None => {}
            CapKind::Solid => {
                // Start cap: ring 0 points n-1 .. 0; end cap: ring last 0 .. n-1.
                for j in 0..n {
                    p.push(self.side(0, 0, (2 * n - 2 - j) % n, 0));
                }
                for k in 0..n {
                    p.push(self.side(0, last, k, 2));
                }
            }
            CapKind::Hollow => {
                let e = cb + 4 * n;
                for k in 0..n {
                    p.push((cb + 4 * ((k + n - 1) % n) + 2) as u32);
                    p.push(self.side(1, 0, k, 3));
                    p.push((cb + 4 * ((k + 1) % n)) as u32);
                    p.push(self.side(0, 0, k, 0));
                }
                for k in 0..n {
                    p.push(self.side(0, last, k, 2));
                    p.push((e + 4 * ((k + 1) % n) + 3) as u32);
                    p.push(self.side(1, last, k, 1));
                    p.push((e + 4 * ((k + n - 1) % n) + 1) as u32);
                }
            }
        }
        debug_assert_eq!(p.len(), nc);
        p
    }
}

/// How corners map to half-edges in [`grid_mesh`]: half-edge `c2h[c]` per
/// corner `c`, the half-edge count, and the corners without a partner (their
/// twin is a boundary half-edge) as bits.
struct CornerMap {
    c2h: Vec<u32>,
    nh: usize,
    lone: Vec<u64>,
}

impl CornerMap {
    /// The map of `nc` corners laid out as `g`: edges numbered in corner
    /// order, as the general builder does.
    fn new(g: &Grid, nc: usize) -> Self {
        let partner = g.partners(nc);
        let mut c2h: Vec<u32> = vec![NONE; nc];
        let mut ne: u32 = 0;
        for c in 0..nc {
            if c2h[c] == NONE {
                c2h[c] = 2 * ne;
                if partner[c] != NONE {
                    c2h[partner[c] as usize] = 2 * ne + 1;
                }
                ne += 1;
            }
        }
        let mut lone: Vec<u64> = vec![0; nc.div_ceil(64)];
        for (c, &p) in partner.iter().enumerate() {
            if p == NONE {
                lone[c / 64] |= 1 << (c % 64);
            }
        }
        CornerMap { c2h, nh: 2 * ne as usize, lone }
    }
}

/// Corner UVs as the faces are listed: in corner order for the reference
/// build, or straight into the UV layer (half-edge order) for [`grid_mesh`],
/// so the layer is never copied.
struct UvSink<'a> {
    map: Option<&'a [u32]>,
    data: Vec<[f32; 2]>,
    next: usize,
}

impl UvSink<'_> {
    fn extend(&mut self, uvs: impl IntoIterator<Item = [f32; 2]>) {
        for uv in uvs {
            match self.map {
                Some(m) => self.data[m[self.next] as usize] = uv,
                None => self.data.push(uv),
            }
            self.next += 1;
        }
    }
}

/// The half-edge mesh of the sweep's faces with its UV layer, built straight
/// from the known layout. It follows the general builder's steps on a clean
/// soup (edges numbered in corner order, each vertex's fan walked from its
/// first corner) with the edge pairing taken from [`Grid::partners`] instead
/// of a sort, so the result is identical to [`reference_mesh`].
///
/// Peak memory: the corner soup, the corner map and the mesh with its UV
/// layer (written in place by [`UvSink`]); the soup is freed before the
/// mesh is assembled.
fn grid_mesh(pos: Vec<Point3>, corners: Vec<u32>, offsets: Vec<u32>, map: CornerMap, uv_layer: Vec<[f32; 2]>) -> Mesh {
    let nc = corners.len();
    let nv = pos.len();
    let nf = offsets.len() - 1;
    let CornerMap { c2h, nh, lone } = map;
    debug_assert_eq!(c2h.len(), nc);
    debug_assert_eq!(uv_layer.len(), nh);
    let blank = HalfEdge { from: NONE, next: NONE, prev: NONE, face: NONE };
    let mut he: Vec<HalfEdge> = vec![blank; nh];
    let mut first: Vec<u32> = vec![NONE; nv];
    for f in 0..nf {
        let (s, e) = (offsets[f] as usize, offsets[f + 1] as usize);
        for c in s..e {
            let cn = if c + 1 == e { s } else { c + 1 };
            let cp = if c == s { e - 1 } else { c - 1 };
            let v = corners[c];
            he[c2h[c] as usize] = HalfEdge { from: v, next: c2h[cn], prev: c2h[cp], face: f as u32 };
            if lone[c / 64] >> (c % 64) & 1 == 1 {
                he[(c2h[c] ^ 1) as usize].from = corners[cn];
            }
            if first[v as usize] == NONE {
                first[v as usize] = c2h[c];
            }
        }
    }
    drop(lone);
    // Vertex fans: one per vertex (the layout is manifold), from the vertex's
    // first corner.
    let mut v_he: Vec<u32> = vec![NONE; nv];
    for v in 0..nv {
        let h0 = first[v];
        if h0 == NONE {
            continue;
        }
        let mut h = h0;
        let (last, closed) = loop {
            let t = he[h as usize].prev ^ 1;
            if he[t as usize].face == NONE {
                break (h, false);
            }
            if t == h0 {
                break (h, true);
            }
            h = t;
        };
        if closed {
            v_he[v] = h0;
        } else {
            let mut start = h0;
            loop {
                let t = (start ^ 1) as usize;
                if he[t].face == NONE {
                    break;
                }
                start = he[t].next;
            }
            let bo = he[last as usize].prev ^ 1;
            let bi = start ^ 1;
            he[bo as usize].from = v as u32;
            he[bi as usize].next = bo;
            he[bo as usize].prev = bi;
            v_he[v] = bo;
        }
    }
    let f_he: Vec<u32> = (0..nf).map(|f| c2h[offsets[f] as usize]).collect();
    drop((corners, offsets, c2h));
    let mut mesh = Mesh { v_he, pos, he, f_he, ..Mesh::default() };
    mesh.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv_layer)).expect("one UV per half-edge");
    mesh
}

/// The same mesh through the general polygon builder.
fn reference_mesh(
    pos: &[Point3],
    corners: &[u32],
    offsets: &[u32],
    uvs: &[[f32; 2]],
) -> Result<Mesh, SweepError> {
    let (mut mesh, report) = Mesh::from_flat_polygons(pos, corners, offsets).map_err(|e| {
        err(
            "path",
            format!("the swept surface could not be built: {e}"),
            "a path whose rings do not collapse",
            "check the path for repeated or near-coincident points",
        )
    })?;
    if !report.is_clean() {
        // Faces index fresh ring vertices only, so this means a bug.
        return Err(err(
            "path",
            format!(
                "the swept surface came out non-manifold ({} dropped faces, {} split vertices, {} non-manifold edges)",
                report.dropped_faces.len(),
                report.split_vertices,
                report.nonmanifold_edges
            ),
            "a path and profile meshforge can sweep",
            "this is a meshforge bug; please report the command",
        ));
    }
    let order: Vec<usize> = mesh
        .faces()
        .flat_map(|f| mesh.face_halfedges(f).map(|h| h.index()))
        .collect();
    let layer = mesh
        .add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2)
        .as_vec2_mut()
        .expect("vec2");
    for (k, h) in order.into_iter().enumerate() {
        layer[h] = uvs[k];
    }
    Ok(mesh)
}

/// `segments` points on a circle of `radius` in the profile plane,
/// counter-clockwise from +x.
pub fn circle_profile(radius: f32, segments: u32) -> Vec<[f32; 2]> {
    (0..segments)
        .map(|k| {
            let a = std::f32::consts::TAU * k as f32 / segments as f32;
            [radius * libm::cosf(a), radius * libm::sinf(a)]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The direct grid build gives exactly the general builder's mesh (half-edge
    /// arrays, vertex/face links, UVs) on every layout sweep emits.
    #[test]
    fn grid_build_matches_general_builder() {
        let tri = vec![[0.0, 0.0], [0.2, 0.0], [0.1, 0.15]];
        let sq = square();
        let mut sq_cw = square();
        sq_cw.reverse();
        let circ = circle_profile(0.1, 7);
        let hole = circle_profile(0.05, 7);
        let sq_hole: Vec<[f32; 2]> = sq.iter().map(|p| [p[0] * 0.5, p[1] * 0.5]).collect();
        let paths: Vec<(Vec<Point3>, bool)> = vec![
            (vec![[0.0, 0.0, 0.0], [0.0, 0.0, 1.0]], false),
            // Closed with exactly 3 points, and 3 points plus the first again.
            (vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.2]], true),
            (vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.2], [0.0, 0.0, 0.0]], true),
            (vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.3]], false),
            (vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]], true),
            (vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.0]], false),
            (
                (0..37)
                    .map(|i| {
                        let t = i as f32 * 0.37;
                        [libm::cosf(t), 0.2 * t, libm::sinf(t)]
                    })
                    .collect(),
                false,
            ),
            (
                (0..29)
                    .map(|i| {
                        let t = std::f32::consts::TAU * i as f32 / 29.0;
                        let r = 1.0 + 0.4 * libm::cosf(3.0 * t);
                        [r * libm::cosf(2.0 * t), r * libm::sinf(2.0 * t), 0.4 * libm::sinf(3.0 * t)]
                    })
                    .collect(),
                true,
            ),
        ];
        type Outline<'a> = &'a [[f32; 2]];
        let profiles: Vec<(Outline, Option<Outline>)> = vec![
            (&tri, None),
            (&sq, None),
            (&sq_cw, None),
            (&circ, None),
            (&circ, Some(&hole)),
            (&sq, Some(&sq_hole)),
        ];
        let mut checked = 0;
        for (path, closed) in &paths {
            for &(prof, inner) in &profiles {
                // (twist, [start, end] scale): open paths try a part-turn
                // twist with a taper, a half turn (a path ending where it
                // starts stays open), and a near-zero end scale (the tri
                // profile has a point at [0, 0]).
                let shapes: &[(f32, [f32; 2])] = if *closed {
                    &[(0.0, [1.0, 1.0]), (360.0, [1.0, 1.0])]
                } else {
                    &[(90.0, [1.0, 0.5]), (180.0, [1.0, 1.0]), (0.0, [1.0, 1e-6])]
                };
                for smooth in [0, 1, 3] {
                    for caps in [true, false] {
                        for tight in [TightTurns::Clamp, TightTurns::Warn] {
                            for &(twist, sc) in shapes {
                                let mut o = SweepOptions::new(prof, path);
                                o.inner = inner;
                                o.closed = *closed;
                                o.smooth = smooth;
                                o.caps = caps;
                                o.tight_turns = tight;
                                o.twist_deg = twist;
                                o.scale = sc;
                                let (a, b) = (sweep_with(&o, false), sweep_with(&o, true));
                                match (a, b) {
                                    (Ok(a), Ok(b)) => {
                                        assert!(
                                            a.mesh == b.mesh,
                                            "mesh differs: {path:?} {prof:?} {inner:?} smooth {smooth} caps {caps} twist {twist} scale {sc:?}"
                                        );
                                        assert_eq!((a.side, a.cap_start, a.cap_end), (b.side, b.cap_start, b.cap_end));
                                        assert_eq!(a.warnings, b.warnings);
                                        assert!(a.mesh.validate().is_ok());
                                        assert!(b.mesh.validate().is_ok());
                                        checked += 1;
                                    }
                                    (Err(a), Err(b)) => assert_eq!(a, b),
                                    (a, b) => panic!("one failed: {:?} / {:?}", a.err(), b.err()),
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(checked >= 600, "{checked}");
        // The benchmark's size: a 1024-point knot, 48-point tube.
        let knot: Vec<Point3> = (0..1024)
            .map(|i| {
                let t = std::f32::consts::TAU * i as f32 / 1024.0;
                let r = 1.0 + 0.4 * libm::cosf(3.0 * t);
                [r * libm::cosf(2.0 * t), r * libm::sinf(2.0 * t), 0.4 * libm::sinf(3.0 * t)]
            })
            .collect();
        let prof = circle_profile(0.05, 48);
        let mut o = SweepOptions::new(&prof, &knot);
        o.closed = true;
        o.caps = false;
        let (a, b) = (sweep_with(&o, false).unwrap(), sweep_with(&o, true).unwrap());
        assert!(a.mesh == b.mesh);
    }

    fn volume(m: &Mesh) -> f64 {
        let mut v = 0.0f64;
        for f in m.faces() {
            let vs: Vec<_> = m.face_vertices(f).map(|x| m.position(x)).collect();
            for k in 1..vs.len() - 1 {
                let (a, b, c) = (vs[0], vs[k], vs[k + 1]);
                v += dot(a, cross(b, c)) as f64 / 6.0;
            }
        }
        v
    }

    fn square() -> Vec<[f32; 2]> {
        vec![[-0.1, -0.1], [0.1, -0.1], [0.1, 0.1], [-0.1, 0.1]]
    }

    #[test]
    fn straight_square_bar_is_a_closed_box() {
        let prof = square();
        let path = [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let r = sweep(&SweepOptions::new(&prof, &path)).unwrap();
        assert_eq!(r.mesh.num_faces(), 6);
        assert!(r.mesh.validate().is_ok());
        assert_eq!(r.mesh.boundary_loops().len(), 0);
        assert!((volume(&r.mesh) - 0.04).abs() < 1e-5, "{}", volume(&r.mesh));
        assert_eq!(r.side, [0, 4]);
        assert_eq!(r.cap_start, [4, 1]);
        assert_eq!(r.cap_end, [5, 1]);
    }

    #[test]
    fn clockwise_profile_is_still_outward() {
        let mut prof = square();
        prof.reverse();
        let path = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
        let r = sweep(&SweepOptions::new(&prof, &path)).unwrap();
        assert!(volume(&r.mesh) > 0.0);
    }

    #[test]
    fn closed_ring_meets_itself() {
        let prof = circle_profile(0.1, 8);
        let path: Vec<Point3> = circle_profile(1.0, 24).iter().map(|p| [p[0], 0.3 * p[1], p[1]]).collect();
        let mut o = SweepOptions::new(&prof, &path);
        o.closed = true;
        let r = sweep(&o).unwrap();
        assert_eq!(r.mesh.num_faces(), 24 * 8);
        assert!(r.mesh.validate().is_ok());
        assert_eq!(r.mesh.boundary_loops().len(), 0);
        assert!(volume(&r.mesh) > 0.0);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    }

    #[test]
    fn rmf_does_not_twist_a_planar_bend() {
        // A planar L: the up vector stays the plane normal on both legs.
        let prof = square();
        let path = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0]];
        let mut o = SweepOptions::new(&prof, &path);
        o.up = Some([0.0, 1.0, 0.0]);
        let r = sweep(&o).unwrap();
        for v in r.mesh.vertices() {
            let y = r.mesh.position(v)[1];
            assert!((y.abs() - 0.1).abs() < 1e-5, "{y}");
        }
        assert!(r.warnings.is_empty());
    }

    #[test]
    fn hollow_pipe_has_ring_caps_and_less_volume() {
        let o_ = circle_profile(0.2, 16);
        let i_ = circle_profile(0.1, 16);
        let path = [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 2.0, 0.0]];
        let mut o = SweepOptions::new(&o_, &path);
        o.inner = Some(&i_);
        o.smooth = 6;
        let r = sweep(&o).unwrap();
        assert!(r.mesh.validate().is_ok());
        assert_eq!(r.mesh.boundary_loops().len(), 0);
        assert_eq!(r.cap_start[1], 16);
        let f = predict_sweep_faces(16, true, 3, false, 6, true);
        assert_eq!(f, r.mesh.num_faces() as u64);
        assert!(volume(&r.mesh) > 0.0);
    }

    #[test]
    fn hollow_straight_tube_volume_is_the_annulus_times_length() {
        let (n, rr, ri, l) = (16usize, 0.2f64, 0.1f64, 1.5f64);
        let o_ = circle_profile(rr as f32, n as u32);
        let i_ = circle_profile(ri as f32, n as u32);
        let path = [[0.0, 0.0, 0.0], [0.0, 0.0, l as f32]];
        let mut o = SweepOptions::new(&o_, &path);
        o.inner = Some(&i_);
        let r = sweep(&o).unwrap();
        // Polygon area of a regular n-gon: n/2 R^2 sin(2 pi / n).
        let k = n as f64 / 2.0 * (std::f64::consts::TAU / n as f64).sin();
        let want = k * (rr * rr - ri * ri) * l;
        let got = volume(&r.mesh);
        assert!((got - want).abs() < 1e-5 * want.max(1.0), "{got} vs {want}");
    }

    #[test]
    fn inner_must_pair_up_and_stay_inside() {
        let sq = |h: f32| vec![[-h, -h], [h, -h], [h, h], [-h, h]];
        let path = [[0.0; 3], [0.0, 0.0, 1.0]];
        // Each outline drops a different repeated point: same count, wrong pairing.
        let outer = vec![[-0.5, -0.5], [0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]];
        let inner = vec![[-0.2, -0.2], [0.2, -0.2], [0.2, 0.2], [0.2, 0.2], [-0.2, 0.2]];
        let mut o = SweepOptions::new(&outer, &path);
        o.inner = Some(&inner);
        let e = sweep(&o).unwrap_err();
        assert_eq!(e.field, "inner");
        assert!(e.reason.contains("does not face"), "{e}");
        // The same repeats in both are fine.
        let inner2 = vec![[-0.2, -0.2], [0.2, -0.2], [0.2, -0.2], [0.2, 0.2], [-0.2, 0.2]];
        o.inner = Some(&inner2);
        assert!(sweep(&o).is_ok());
        // Outside, or crossing the outline.
        let (out, big) = (sq(0.5), sq(0.7));
        let mut o = SweepOptions::new(&out, &path);
        o.inner = Some(&big);
        assert!(sweep(&o).unwrap_err().reason.contains("outside"));
        let cross = vec![[-0.2, -0.2], [0.9, -0.2], [0.2, 0.2], [-0.2, 0.2]];
        o.inner = Some(&cross);
        assert_eq!(sweep(&o).unwrap_err().field, "inner");
    }

    #[test]
    fn a_tapered_path_back_to_its_start_stays_open() {
        let prof = square();
        let path = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]];
        let mut o = SweepOptions::new(&prof, &path);
        o.scale = [1.0, 0.5];
        let r = sweep(&o).unwrap();
        assert!(!r.closed);
        assert_eq!(r.cap_start[1], 1);
        assert!(r.warnings.iter().any(|w| w.contains("stays open")), "{:?}", r.warnings);
        let r = sweep(&SweepOptions::new(&prof, &path)).unwrap();
        assert!(r.closed);
    }

    #[test]
    fn clamp_eases_over_neighbouring_rings() {
        let prof = circle_profile(0.3, 8);
        let path: Vec<Point3> = (0..12).map(|i| [i as f32 * 0.2, 0.0, 0.0]).chain([[2.2, 0.0, 0.2], [2.2, 0.0, 2.0]]).collect();
        let r = sweep(&SweepOptions::new(&prof, &path)).unwrap();
        assert!(r.clamped_points >= 3, "{}", r.clamped_points);
        assert!(r.mesh.validate().is_ok());
    }

    #[test]
    fn tight_turn_clamps_and_warns() {
        let prof = circle_profile(0.5, 12);
        let path = [[0.0, 0.0, 0.0], [0.2, 0.0, 0.0], [0.2, 0.0, 0.2], [0.0, 0.0, 0.2]];
        let r = sweep(&SweepOptions::new(&prof, &path)).unwrap();
        assert!(r.clamped_points > 0);
        assert!(r.warnings.iter().any(|w| w.contains("tight turn")));
        let mut o = SweepOptions::new(&prof, &path);
        o.tight_turns = TightTurns::Warn;
        let r = sweep(&o).unwrap();
        assert!(r.folded_points > 0);
    }

    #[test]
    fn degenerate_paths_say_what_to_do() {
        let prof = square();
        let e = sweep(&SweepOptions::new(&prof, &[[0.0; 3], [0.0; 3]])).unwrap_err();
        assert_eq!(e.field, "path");
        assert!(e.hint.contains("e.g."));
        let e = sweep(&SweepOptions::new(&prof, &[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 0.0]])).unwrap_err();
        assert!(e.reason.contains("turns back") || e.reason.contains("distinct"), "{e}");
        let e = sweep(&SweepOptions::new(&[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]], &[[0.0; 3], [1.0, 0.0, 0.0]])).unwrap_err();
        assert_eq!(e.field, "profile");
        let bow = [[0.0, 0.0], [2.0, 2.0], [2.0, 0.0], [0.0, 1.0]];
        let e = sweep(&SweepOptions::new(&bow, &[[0.0; 3], [1.0, 0.0, 0.0]])).unwrap_err();
        assert!(e.reason.contains("cross"), "{e}");
        let mut o = SweepOptions::new(&prof, &[[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]]);
        o.closed = true;
        o.twist_deg = 90.0;
        assert_eq!(sweep(&o).unwrap_err().field, "twist_deg");
    }

    #[test]
    fn twist_and_taper() {
        let prof = square();
        let path = [[0.0, 0.0, 0.0], [0.0, 0.0, 2.0]];
        let mut o = SweepOptions::new(&prof, &path);
        o.twist_deg = 90.0;
        o.scale = [1.0, 0.5];
        o.smooth = 4;
        let r = sweep(&o).unwrap();
        assert!(r.mesh.validate().is_ok());
        let end: Vec<_> = r.mesh.vertices().map(|v| r.mesh.position(v)).filter(|p| p[2] > 1.99).collect();
        for p in end {
            assert!((p[0].abs() - 0.05).abs() < 1e-4 && (p[1].abs() - 0.05).abs() < 1e-4, "{p:?}");
        }
    }

    #[test]
    fn predict_is_an_upper_bound() {
        assert_eq!(predict_sweep_faces(4, false, 2, false, 0, true), 6);
        assert_eq!(predict_sweep_faces(8, false, 24, true, 1, true), 192);
        assert_eq!(predict_sweep_faces(usize::MAX, true, usize::MAX, true, 64, true), u64::MAX);
    }

    mod fuzz {
        use super::*;
        use proptest::prelude::*;

        fn pt() -> impl Strategy<Value = Point3> {
            prop::array::uniform3(-2.0f32..2.0)
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(512))]
            /// Random paths: every success is closed (capped or closed
            /// path), valid and NaN-free; every failure names a field.
            #[test]
            fn random_paths_are_closed_and_finite(
                path in prop::collection::vec(pt(), 1..12),
                closed in any::<bool>(),
                smooth in 0u32..6,
                twist in prop_oneof![Just(0.0f32), Just(360.0), -200.0f32..200.0],
                radius in 0.01f32..0.6,
                segs in 3u32..10,
                hollow in any::<bool>(),
                warn in any::<bool>(),
                taper in 0.1f32..2.0,
            ) {
                let outer = circle_profile(radius, segs);
                let inner = circle_profile(radius * 0.5, segs);
                let mut o = SweepOptions::new(&outer, &path);
                o.closed = closed;
                o.smooth = smooth;
                o.twist_deg = twist;
                if !closed { o.scale = [1.0, taper]; }
                if hollow { o.inner = Some(&inner); }
                if warn { o.tight_turns = TightTurns::Warn; }
                match sweep(&o) {
                    Ok(r) => {
                        let m = &r.mesh;
                        prop_assert!(m.validate().is_ok());
                        prop_assert_eq!(m.boundary_loops().len(), 0);
                        for v in m.vertices() {
                            prop_assert!(m.position(v).iter().all(|x| x.is_finite()));
                        }
                        prop_assert!(predict_sweep_faces(segs as usize, hollow, path.len(), closed, smooth, true) >= m.num_faces() as u64);
                        prop_assert_eq!(r.side[1] + r.cap_start[1] + r.cap_end[1], m.num_faces() as u32);
                    }
                    Err(e) => {
                        prop_assert!(!e.hint.is_empty());
                        prop_assert!(["path", "twist_deg", "scale"].contains(&e.field), "{}", e);
                    }
                }
            }
        }
    }
}
