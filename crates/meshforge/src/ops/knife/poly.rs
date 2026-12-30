//! 2D helpers for work in the plane of a view, in `f64`.

pub(super) use super::super::bisect::point_in_polygon;

pub(super) type P2 = [f64; 2];

#[inline]
pub(super) fn sub2(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}
#[inline]
pub(super) fn cross2(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
#[inline]
pub(super) fn dot2(a: P2, b: P2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
#[inline]
pub(super) fn len2(a: P2) -> f64 {
    dot2(a, a).sqrt()
}
#[inline]
pub(super) fn lerp2(a: P2, b: P2, t: f64) -> P2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Parameter (0..=1) of the point of segment `a-b` nearest to `q`, and its
/// distance.
pub(super) fn nearest_on_seg(a: P2, b: P2, q: P2) -> (f64, f64) {
    let d = sub2(b, a);
    let l = dot2(d, d);
    let t = if l > 0.0 {
        (dot2(sub2(q, a), d) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (t, len2(sub2(q, lerp2(a, b, t))))
}
