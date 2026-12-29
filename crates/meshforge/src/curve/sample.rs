//! Splines to framed paths (see the module docs of [`crate::curve`]).

use super::{Curve, HandleType, Spline, SplineType, TwistMode};
use crate::math::Point3;

pub(crate) type V3 = [f64; 3];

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
fn unit(a: V3) -> Option<V3> {
    let l = len(a);
    (l > 0.0 && l.is_finite()).then(|| mul(a, 1.0 / l))
}
#[inline]
pub(crate) fn d3(p: Point3) -> V3 {
    p.map(|c| c as f64)
}
#[inline]
pub(crate) fn f3(p: V3) -> Point3 {
    p.map(|c| c as f32)
}

/// An automatic handle is its side's length over this. Measured, with
/// [`AUTO_REACH`], on the handles Blender 5.0.1's Python API returns
/// (`bench-blender/auto_handle_fit.py` records and fits them): 1,443 handles
/// give 2.561399937 +- 4e-9, all within 2.56139949 to 2.56140044, and in
/// single precision, which Blender's output has, that is 2.5614.
const AUTO_LEN: f64 = 2.5614;
/// ... but no longer than this many times the other side over [`AUTO_LEN`]
/// (the same fit: 5.0000000 within 1e-6). A neighbour in the same place sets
/// no limit.
const AUTO_REACH: f64 = 5.0;

pub(super) fn update_handles(s: &mut Spline) {
    let n = s.points.len();
    let pos: Vec<V3> = s.points.iter().map(|p| d3(p.pos)).collect();
    for i in 0..n {
        let prev = if i > 0 {
            Some(pos[i - 1])
        } else if s.cyclic && n > 1 {
            Some(pos[n - 1])
        } else {
            None
        };
        let next = if i + 1 < n {
            Some(pos[i + 1])
        } else if s.cyclic && n > 1 {
            Some(pos[0])
        } else {
            None
        };
        let p = pos[i];
        // An open end continues its only segment straight.
        let (d1, d2) = match (prev, next) {
            (Some(a), Some(b)) => (sub(p, a), sub(b, p)),
            (Some(a), None) => (sub(p, a), sub(p, a)),
            (None, Some(b)) => (sub(b, p), sub(b, p)),
            (None, None) => ([0.0; 3], [0.0; 3]),
        };
        let (l1, l2) = (len(d1), len(d2));
        let safe = |d: V3, l: f64| if l > 0.0 { mul(d, 1.0 / l) } else { [0.0; 3] };
        let bis = add(safe(d1, l1), safe(d2, l2));
        let bl = len(bis) * AUTO_LEN;
        let auto = |l: f64, other: f64| {
            let reach = if other > 0.0 {
                AUTO_REACH * other
            } else {
                f64::INFINITY
            };
            if bl <= 0.0 {
                [0.0; 3]
            } else if prev.is_some() && next.is_some() {
                mul(bis, l.min(reach) / bl)
            } else {
                // The single neighbour: straight along it.
                mul(safe(d1, l1), l / AUTO_LEN)
            }
        };
        let q = &mut s.points[i];
        match q.left_type {
            HandleType::Auto => q.left = f3(sub(p, auto(l1, l2))),
            HandleType::Vector => q.left = f3(sub(p, mul(d1, 1.0 / 3.0))),
            _ => {}
        }
        match q.right_type {
            HandleType::Auto => q.right = f3(add(p, auto(l2, l1))),
            HandleType::Vector => q.right = f3(add(p, mul(d2, 1.0 / 3.0))),
            _ => {}
        }
        // Aligned: opposite the other handle, keeping its own length. When
        // both are, the right one leads.
        let opposite = |h: Point3, other: Point3| -> Point3 {
            let l = len(sub(d3(h), p));
            match unit(sub(p, d3(other))) {
                Some(u) => f3(add(p, mul(u, l))),
                None => h,
            }
        };
        if q.left_type == HandleType::Aligned {
            q.left = opposite(q.left, q.right);
        } else if q.right_type == HandleType::Aligned {
            q.right = opposite(q.right, q.left);
        }
    }
}

/// True if the span from point `a` to point `b` is one straight segment.
fn straight(s: &Spline, a: usize, b: usize) -> bool {
    s.points[a].right_type == HandleType::Vector && s.points[b].left_type == HandleType::Vector
}

/// The spans of a Bezier spline in path order: a cyclic one starts with the
/// closing span (from its last point).
fn spans(s: &Spline) -> impl Iterator<Item = (usize, usize)> {
    let n = s.points.len();
    let first = (s.cyclic && n > 1).then(|| (n - 1, 0));
    first.into_iter().chain((1..n).map(|i| (i - 1, i)))
}

pub(super) fn sample_count(s: &Spline) -> usize {
    let n = s.points.len();
    let res = s.resolution.max(1) as usize;
    if n < 2 {
        return n;
    }
    match s.kind {
        SplineType::Poly => n,
        SplineType::Bezier => {
            let k: usize = spans(s)
                .map(|(a, b)| if straight(s, a, b) { 1 } else { res })
                .sum();
            k + usize::from(!s.cyclic)
        }
        SplineType::Nurbs if s.cyclic => n * res,
        SplineType::Nurbs => ((n - 1) * res).max(2),
    }
}

/// One path sample before framing.
#[derive(Clone, Copy)]
struct Raw {
    p: V3,
    tilt: f64,
    radius: f64,
}

fn raw_samples(s: &Spline, flat: bool) -> Vec<Raw> {
    let n = s.points.len();
    let at = |p: Point3| {
        let mut q = d3(p);
        if flat {
            q[2] = 0.0;
        }
        q
    };
    let ctl = |i: usize| {
        let c = &s.points[i];
        Raw {
            p: at(c.pos),
            tilt: (c.tilt_deg as f64).to_radians(),
            radius: c.radius as f64,
        }
    };
    if n < 2 || s.kind == SplineType::Poly {
        return (0..n).map(ctl).collect();
    }
    let mut out = Vec::with_capacity(sample_count(s));
    match s.kind {
        SplineType::Bezier => {
            let res = s.resolution.max(1) as usize;
            for (a, b) in spans(s) {
                let (ra, rb) = (ctl(a), ctl(b));
                out.push(ra);
                if straight(s, a, b) {
                    continue;
                }
                let (h0, h1) = (at(s.points[a].right), at(s.points[b].left));
                for k in 1..res {
                    let t = k as f64 / res as f64;
                    let u = 1.0 - t;
                    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                    let p = add(
                        add(mul(ra.p, w[0]), mul(h0, w[1])),
                        add(mul(h1, w[2]), mul(rb.p, w[3])),
                    );
                    out.push(Raw {
                        p,
                        tilt: ra.tilt + (rb.tilt - ra.tilt) * t,
                        radius: ra.radius + (rb.radius - ra.radius) * t,
                    });
                }
            }
            if !s.cyclic {
                out.push(ctl(n - 1));
            }
        }
        SplineType::Nurbs => {
            let order = (s.order as usize).clamp(2, n.max(2));
            let deg = order - 1;
            // Uniform knots; the domain is knots[deg]..knots[count].
            let count = if s.cyclic { n + deg } else { n };
            let clamped = s.endpoint && !s.cyclic;
            let knots: Vec<f64> = (0..count + order)
                .map(|k| {
                    if clamped {
                        k.clamp(deg, count) as f64
                    } else {
                        k as f64
                    }
                })
                .collect();
            let (lo, hi) = (knots[deg], knots[count]);
            let m = sample_count(s);
            let steps = if s.cyclic { m } else { m - 1 };
            for k in 0..m {
                let u = lo + (hi - lo) * k as f64 / steps as f64;
                // The knot span holding u (the last one at the domain's end).
                let j = (lo as usize + (u - lo) as usize).clamp(deg, count - 1);
                let basis = basis(&knots, deg, j, u);
                let mut acc = Raw {
                    p: [0.0; 3],
                    tilt: 0.0,
                    radius: 0.0,
                };
                let mut den = 0.0;
                for (e, b) in basis[..order].iter().enumerate() {
                    let i = (j - deg + e) % n;
                    let c = ctl(i);
                    let w = b * s.points[i].weight as f64;
                    den += w;
                    acc.p = add(acc.p, mul(c.p, w));
                    acc.tilt += c.tilt * w;
                    acc.radius += c.radius * w;
                }
                let inv = 1.0 / den;
                out.push(Raw {
                    p: mul(acc.p, inv),
                    tilt: acc.tilt * inv,
                    radius: acc.radius * inv,
                });
            }
        }
        SplineType::Poly => unreachable!("handled above"),
    }
    out
}

/// The `deg + 1` B-spline basis functions that are non-zero on knot span
/// `j` at `u` (Cox-de Boor), those of control points `j - deg ..= j`.
fn basis(knots: &[f64], deg: usize, j: usize, u: f64) -> [f64; 6] {
    let mut n = [0.0f64; 6];
    n[0] = 1.0;
    for d in 1..=deg {
        let mut saved = 0.0;
        for r in 0..d {
            let (a, b) = (knots[j + 1 + r], knots[j + 1 + r - d]);
            let t = if a > b { n[r] / (a - b) } else { 0.0 };
            n[r] = saved + (a - u) * t;
            saved = (u - b) * t;
        }
        n[d] = saved;
    }
    n
}

/// A sampled spline: a polyline with a frame, a radius and an arc length at
/// each point. `left` x `up` = `tangent`.
#[derive(Clone, Debug, PartialEq)]
pub struct CurvePath {
    /// Points.
    pub points: Vec<[f64; 3]>,
    /// Unit tangents.
    pub tangents: Vec<[f64; 3]>,
    /// Unit vectors to the left of the path (tilt applied).
    pub left: Vec<[f64; 3]>,
    /// Unit vectors up from the path (tilt applied).
    pub up: Vec<[f64; 3]>,
    /// Radius at each point.
    pub radius: Vec<f64>,
    /// Arc length at each point, plus the total at the end: one entry per
    /// point (open) or one more (cyclic).
    pub arc: Vec<f64>,
    /// The last point joins the first.
    pub cyclic: bool,
}

/// `up` for tangent `t` in a Z-up frame: Z projected across `t` (for a
/// vertical tangent: -Y going up, +Y going down, as Blender picks).
fn z_up(t: V3) -> V3 {
    let h = t[0] * t[0] + t[1] * t[1];
    if h > 1e-14 {
        let v = [-t[2] * t[0], -t[2] * t[1], h];
        let l = len(v);
        mul(v, 1.0 / l)
    } else {
        [0.0, if t[2] > 0.0 { -1.0 } else { 1.0 }, 0.0]
    }
}

/// `v` turned about the unit axis `k` by `a` radians.
fn turn(v: V3, k: V3, a: f64) -> V3 {
    let (s, c) = (libm::sin(a), libm::cos(a));
    add(
        add(mul(v, c), mul(cross(k, v), s)),
        mul(k, dot(k, v) * (1.0 - c)),
    )
}

/// `v` carried by the smallest rotation that takes the unit vector `a` to
/// `b` (itself when they are parallel or opposite), then made unit and
/// square to `b` again against drift.
fn carry(v: V3, a: V3, b: V3) -> V3 {
    let ax = cross(a, b);
    let (s2, c) = (dot(ax, ax), dot(a, b));
    let r = if s2 < 1e-24 {
        v
    } else {
        // Rodrigues with sin = |ax|: v c + ax x v + ax (ax . v)(1 - c)/s2.
        add(
            add(mul(v, c), cross(ax, v)),
            mul(ax, dot(ax, v) * (1.0 - c) / s2),
        )
    };
    let q = sub(r, mul(b, dot(r, b)));
    unit(q).unwrap_or(r)
}

/// Samples `spline` into a framed path; `None` when it has fewer than two
/// distinct points (or its samples collapse), when [`Spline::check`] refuses
/// it, or past [`super::MAX_SAMPLES`] samples. Samples closer than 1e-7 of
/// the spline's size to the one before are dropped.
pub fn path(spline: &Spline, twist: TwistMode, flat: bool) -> Option<CurvePath> {
    if spline.check().is_err() || sample_count(spline) > super::MAX_SAMPLES {
        return None;
    }
    let raw = raw_samples(spline, flat);
    let mut cyclic = spline.cyclic;
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for r in &raw {
        for k in 0..3 {
            lo[k] = lo[k].min(r.p[k]);
            hi[k] = hi[k].max(r.p[k]);
        }
    }
    let eps = 1e-7 * len(sub(hi, lo));
    // Smaller than f32 can tell apart where it stands: one point.
    let far = lo.iter().chain(&hi).fold(0.0f64, |a, x| a.max(x.abs()));
    if raw.len() < 2 || eps.is_nan() || eps <= 1e-14 * far {
        return None;
    }
    let mut kept: Vec<Raw> = Vec::with_capacity(raw.len());
    for r in raw {
        if kept.last().is_none_or(|l| len(sub(r.p, l.p)) > eps) {
            kept.push(r);
        }
    }
    while cyclic && kept.len() > 1 && len(sub(kept[0].p, kept[kept.len() - 1].p)) <= eps {
        kept.pop();
    }
    if kept.len() < 2 {
        return None;
    }
    if kept.len() < 3 {
        // Two points there and back: no loop to close.
        cyclic = false;
    }
    let n = kept.len();
    let segs = if cyclic { n } else { n - 1 };
    let mut arc = Vec::with_capacity(segs + 1);
    arc.push(0.0);
    let mut dir = Vec::with_capacity(segs);
    for i in 0..segs {
        let d = sub(kept[(i + 1) % n].p, kept[i].p);
        let l = len(d);
        dir.push(mul(d, 1.0 / l));
        arc.push(arc[i] + l);
    }
    // Open Bezier ends follow their handles, clamped NURBS ends the control
    // polygon (the curve's own direction there).
    let (mut t0, mut t1) = (dir[0], dir[segs - 1]);
    if spline.kind == SplineType::Bezier && !spline.cyclic {
        let zero_z = |mut v: V3| {
            if flat {
                v[2] = 0.0;
            }
            v
        };
        let (a, b) = (&spline.points[0], &spline.points[spline.points.len() - 1]);
        let ha = zero_z(sub(d3(a.right), d3(a.pos)));
        let hb = zero_z(sub(d3(b.pos), d3(b.left)));
        if len(ha) > eps {
            t0 = unit(ha).unwrap_or(t0);
        }
        if len(hb) > eps {
            t1 = unit(hb).unwrap_or(t1);
        }
    }
    if spline.kind == SplineType::Nurbs && spline.endpoint && !spline.cyclic {
        let c: Vec<V3> = spline
            .points
            .iter()
            .map(|p| {
                [
                    p.pos[0] as f64,
                    p.pos[1] as f64,
                    if flat { 0.0 } else { p.pos[2] as f64 },
                ]
            })
            .collect();
        let apart = |a: V3, b: V3| len(sub(b, a)) > eps;
        if let Some(q) = c.iter().find(|q| apart(c[0], **q)) {
            t0 = unit(sub(*q, c[0])).unwrap_or(t0);
        }
        let e = c[c.len() - 1];
        if let Some(q) = c.iter().rev().find(|q| apart(e, **q)) {
            t1 = unit(sub(e, *q)).unwrap_or(t1);
        }
    }
    let tangents: Vec<V3> = (0..n)
        .map(|i| {
            if !cyclic && i == 0 {
                t0
            } else if !cyclic && i == n - 1 {
                t1
            } else {
                let (a, b) = (dir[(i + segs - 1) % segs], dir[i % segs]);
                let s = add(a, b);
                // A full reversal has no bisector: keep the way in.
                if dot(s, s) < 1e-12 {
                    a
                } else {
                    unit(s).unwrap_or(a)
                }
            }
        })
        .collect();
    let mode = if flat { TwistMode::ZUp } else { twist };
    let mut up: Vec<V3> = match mode {
        TwistMode::ZUp => tangents.iter().map(|&t| z_up(t)).collect(),
        // The same rule with the axes turned: (x, y, z) -> (z, x, y).
        TwistMode::YUp => tangents
            .iter()
            .map(|t| {
                let u = z_up([t[2], t[0], t[1]]);
                [u[1], u[2], u[0]]
            })
            .collect(),
        TwistMode::Minimum => minimum_twist(&tangents, cyclic),
    };
    for ((u, t), r) in up.iter_mut().zip(&tangents).zip(&kept) {
        if r.tilt != 0.0 {
            *u = turn(*u, *t, r.tilt);
        }
    }
    let left: Vec<V3> = up
        .iter()
        .zip(&tangents)
        .map(|(&u, &t)| cross(u, t))
        .collect();
    Some(CurvePath {
        points: kept.iter().map(|r| r.p).collect(),
        tangents,
        left,
        up,
        radius: kept.iter().map(|r| r.radius).collect(),
        arc,
        cyclic,
    })
}

/// Parallel-transported `up` vectors. A cyclic path starts from its last
/// point and spreads the angle left over after one round evenly: the last
/// point gets one step of it, the first two, and so on (measured on
/// Blender's output).
fn minimum_twist(t: &[V3], cyclic: bool) -> Vec<V3> {
    let n = t.len();
    let mut up = vec![[0.0; 3]; n];
    if !cyclic {
        up[0] = z_up(t[0]);
        for i in 1..n {
            up[i] = carry(up[i - 1], t[i - 1], t[i]);
        }
        return up;
    }
    let start = z_up(t[n - 1]);
    let mut u = start;
    for i in 0..n {
        u = carry(u, t[(i + n - 1) % n], t[i]);
        up[i] = u;
    }
    let back = up[n - 1];
    let h = libm::atan2(dot(cross(start, back), t[n - 1]), dot(start, back));
    for (i, u) in up.iter_mut().enumerate() {
        *u = turn(*u, t[i], -h * (i + 2) as f64 / n as f64);
    }
    up
}

/// [`path`] of every spline, `None` where there is none.
pub fn paths(c: &Curve) -> Vec<Option<CurvePath>> {
    c.splines.iter().map(|s| path(s, c.twist, c.flat)).collect()
}

impl CurvePath {
    /// Number of points.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// Never true for a path from [`path`].
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Total length (a cyclic path's closing segment included).
    pub fn length(&self) -> f64 {
        self.arc[self.arc.len() - 1]
    }

    /// Segments (a cyclic path's closing one included).
    pub fn segments(&self) -> usize {
        self.arc.len() - 1
    }
}
