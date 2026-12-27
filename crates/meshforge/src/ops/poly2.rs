//! Small 2D polygon helpers shared by the knife, slides and other edit ops
//! that work in a face's (or a view's) plane, in `f64`.

use super::util::blend_weights;
use crate::attr::AttrData;
use crate::mesh::Mesh;

pub(crate) type P2 = [f64; 2];

#[inline]
pub(crate) fn sub2(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}
#[inline]
pub(crate) fn cross2(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
#[inline]
pub(crate) fn dot2(a: P2, b: P2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
#[inline]
pub(crate) fn len2(a: P2) -> f64 {
    dot2(a, a).sqrt()
}
#[inline]
pub(crate) fn lerp2(a: P2, b: P2, t: f64) -> P2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Even-odd point-in-polygon test (points on the outline: either way).
pub(crate) fn point_in_polygon(poly: &[P2], q: P2) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > q[1]) != (b[1] > q[1]) {
            let x = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if q[0] < x {
                c = !c;
            }
        }
    }
    c
}

/// Twice the signed area of `p`.
pub(crate) fn area2(p: &[P2]) -> f64 {
    let n = p.len();
    (0..n)
        .map(|k| cross2(sub2(p[k], p[0]), sub2(p[(k + 1) % n], p[0])))
        .sum()
}

/// Parameter (0..=1) of the point of segment `a-b` nearest to `q`, and its
/// distance.
pub(crate) fn nearest_on_seg(a: P2, b: P2, q: P2) -> (f64, f64) {
    let d = sub2(b, a);
    let l = dot2(d, d);
    let t = if l > 0.0 {
        (dot2(sub2(q, a), d) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (t, len2(sub2(q, lerp2(a, b, t))))
}

/// Crossing of segments `a-b` and `c-d` as parameters along each, both in
/// `0..=1`; `None` if they miss or are (nearly) parallel.
pub(crate) fn seg_cross(a: P2, b: P2, c: P2, d: P2) -> Option<(f64, f64)> {
    let (r, s) = (sub2(b, a), sub2(d, c));
    let den = cross2(r, s);
    let mag = (r[0].abs() + r[1].abs()) * (s[0].abs() + s[1].abs());
    if den.abs() <= 1e-12 * mag || mag == 0.0 {
        return None;
    }
    let w = sub2(c, a);
    let (t, u) = (cross2(w, s) / den, cross2(w, r) / den);
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some((t, u))
}

/// A point strictly inside polygon `p`: its corner mean if that is inside,
/// else the middle of the widest inside stretch of a few scan lines.
pub(crate) fn interior_point(p: &[P2]) -> Option<P2> {
    let n = p.len();
    let mut c = [0.0; 2];
    for q in p {
        c[0] += q[0] / n as f64;
        c[1] += q[1] / n as f64;
    }
    // A convex corner turn everywhere means the mean is inside.
    let ar = area2(p);
    if (0..n).all(|i| {
        cross2(
            sub2(p[(i + 1) % n], p[i]),
            sub2(p[(i + 2) % n], p[(i + 1) % n]),
        ) * ar
            >= 0.0
    }) || point_in_polygon(p, c)
    {
        return Some(c);
    }
    let mut ys: Vec<f64> = p.iter().map(|q| q[1]).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup();
    let mut best: Option<(f64, P2)> = None;
    let step = (ys.len() / 16).max(1);
    for w in (0..ys.len().saturating_sub(1)).step_by(step) {
        let y = 0.5 * (ys[w] + ys[w + 1]);
        let mut xs: Vec<f64> = (0..n)
            .filter_map(|i| {
                let (a, b) = (p[i], p[(i + 1) % n]);
                ((a[1] > y) != (b[1] > y))
                    .then(|| a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
            })
            .collect();
        xs.sort_by(f64::total_cmp);
        for x in xs.chunks_exact(2) {
            // Prefer stretches that are wide in both directions.
            let s = (x[1] - x[0]).min(ys[w + 1] - ys[w]);
            if s > 0.0 && best.is_none_or(|b| s > b.0) {
                best = Some((s, [0.5 * (x[0] + x[1]), y]));
            }
        }
    }
    best.map(|b| b.1)
}

/// Mean value coordinates of `q` in polygon `p`, summing to 1 (a vertex or
/// edge hit gets that vertex / edge's weights). They reproduce linear
/// functions exactly; in a concave polygon some can be negative.
pub(crate) fn mean_value(p: &[P2], q: P2) -> Vec<f64> {
    let n = p.len();
    let d: Vec<P2> = p.iter().map(|&x| sub2(x, q)).collect();
    let r: Vec<f64> = d.iter().map(|&x| len2(x)).collect();
    let size = r.iter().fold(0.0f64, |a, &b| a.max(b));
    let mut w = vec![0.0; n];
    for i in 0..n {
        if r[i] <= 1e-12 * size {
            w[i] = 1.0;
            return w;
        }
    }
    let mut tan = vec![0.0; n];
    for i in 0..n {
        let j = (i + 1) % n;
        let c = cross2(d[i], d[j]);
        let dt = dot2(d[i], d[j]);
        if c.abs() < 1e-14 * r[i] * r[j] && dt < 0.0 {
            // On edge i-j.
            let t = r[i] / (r[i] + r[j]);
            w[i] = 1.0 - t;
            w[j] = t;
            return w;
        }
        // tan(angle / 2) of the angle at q between d[i] and d[j].
        let (rr, sum) = (r[i] * r[j], r[i] * r[j] + dt);
        // (Beside an edge the sum cancels to rounding noise; the same value
        // the other way round does not.)
        tan[i] = if sum > 1e-6 * rr {
            c / sum
        } else {
            (rr - dt) / c
        };
    }
    for i in 0..n {
        let im = (i + n - 1) % n;
        w[i] = (tan[im] + tan[i]) / r[i];
    }
    // (Clockwise polygons give a negative sum.)
    let s: f64 = w.iter().sum();
    let big = w.iter().fold(0.0f64, |a, x| a.max(x.abs()));
    if s.is_finite() && s.abs() > 1e-9 * big && big > 0.0 {
        w.iter_mut().for_each(|x| *x /= s);
    } else {
        w.iter_mut().for_each(|x| *x = 1.0 / n as f64);
    }
    w
}

/// `d[dst] = sum w_i d[src_i]` (weights summing to 1), each component kept
/// within the sources' range; integer layers take the value of the source
/// with the largest weight.
pub(crate) fn blend_into(d: &mut AttrData, src: &[u32], wts: &[f64], dst: usize) {
    macro_rules! vecs {
        ($v:ident, $n:literal) => {{
            let mut out = [0.0f32; $n];
            for (k, o) in out.iter_mut().enumerate() {
                let (mut s, mut lo, mut hi) = (0.0f64, f64::INFINITY, f64::NEG_INFINITY);
                for (&i, &w) in src.iter().zip(wts) {
                    if w != 0.0 {
                        let x = $v[i as usize][k] as f64;
                        s += w * x;
                        lo = lo.min(x);
                        hi = hi.max(x);
                    }
                }
                *o = if lo <= hi {
                    s.clamp(lo, hi) as f32
                } else {
                    0.0
                };
            }
            $v[dst] = out;
        }};
    }
    match d {
        AttrData::F32(v) => {
            let (mut s, mut lo, mut hi) = (0.0f64, f64::INFINITY, f64::NEG_INFINITY);
            for (&i, &w) in src.iter().zip(wts).filter(|x| *x.1 != 0.0) {
                let x = v[i as usize] as f64;
                s += w * x;
                lo = lo.min(x);
                hi = hi.max(x);
            }
            v[dst] = if lo <= hi {
                s.clamp(lo, hi) as f32
            } else {
                0.0
            };
        }
        AttrData::Vec2(v) => vecs!(v, 2),
        AttrData::Vec3(v) => vecs!(v, 3),
        AttrData::Vec4(v) => vecs!(v, 4),
        AttrData::I32(v) => {
            let mut best = 0;
            for (i, w) in wts.iter().enumerate() {
                if *w > wts[best] {
                    best = i;
                }
            }
            v[dst] = v[src[best] as usize];
        }
    }
}

/// Vertex layers and skin weights of `m` blended from vertices `verts`
/// with weights `wts`. `m` may not be one of `verts`.
pub(crate) fn blend_vertex(mesh: &mut Mesh, m: u32, verts: &[u32], wts: &[f64]) {
    for (_, d) in &mut mesh.vattrs.layers {
        blend_into(d, verts, wts, m as usize);
    }
    if let Some(sw) = &mut mesh.weights {
        let sum: f64 = wts.iter().map(|w| w.max(0.0)).sum();
        let srcs: Vec<(u32, f32)> = verts
            .iter()
            .zip(wts)
            .filter(|(_, &w)| w > 0.0)
            .map(|(&v, &w)| (v, (w / sum) as f32))
            .collect();
        let (buf, n) = blend_weights(sw, &srcs);
        sw.set(m as usize, &buf[..n as usize]).expect("valid blend");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const U: [P2; 8] = [
        [0.0, 0.0],
        [3.0, 0.0],
        [3.0, 3.0],
        [2.0, 3.0],
        [2.0, 1.0],
        [1.0, 1.0],
        [1.0, 3.0],
        [0.0, 3.0],
    ];

    #[test]
    fn interior_point_of_a_u_is_inside_it() {
        assert_eq!(area2(&U), 14.0);
        assert!(!point_in_polygon(&U, [1.5, 2.0]));
        let q = interior_point(&U).unwrap();
        assert!(point_in_polygon(&U, q), "{q:?}");
        let mut r = U;
        r.reverse();
        assert!(point_in_polygon(&U, interior_point(&r).unwrap()));
    }

    #[test]
    fn mean_value_reproduces_linear_functions() {
        let q = [0.4, 1.7];
        let sq = [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        let mut rev = U;
        rev.reverse();
        for poly in [&sq[..], &U, &rev] {
            // (Some of them a hair beside an edge.)
            let hair = (3..15).map(|k| [0.7, 0.3 * 10f64.powi(-k)]);
            let at = [q, [0.5, 0.5], [1.0, 0.0], [0.0, 2.0], [2.0, 2.0]];
            for p in at.into_iter().chain(hair) {
                let w = mean_value(poly, p);
                assert!((w.iter().sum::<f64>() - 1.0).abs() < 1e-12);
                for k in 0..2 {
                    let x: f64 = w.iter().zip(poly).map(|(w, s)| w * s[k]).sum();
                    assert!((x - p[k]).abs() < 1e-9, "{p:?}: {w:?}");
                }
            }
        }
    }
}
