//! Vertex patches: filling the hole left at a vertex where bevelled edges meet.
//!
//! A patch boundary is described in patch order (the orientation the new
//! faces need) as `n` **sides**, each a profile of `segments + 1` vertices,
//! and `n` **chains**: `chains[s]` runs from the last vertex of side `s` to
//! the first vertex of side `s + 1` (one vertex when the two sides meet, more
//! when a straight run of the old surface separates them). The chain before
//! side `s` is the patch's corner `s`.
//!
//! Fill patterns (our own, chosen to give clean quad topology):
//!
//! * `n = 1`: one polygon.
//! * `n = 2`: a strip of quads pairing the two profiles point by point (a
//!   triangle where the profiles share an end).
//! * `n >= 3`: concentric rings. Ring `r` has `n` sides of `segments - 2r`
//!   segments; between two rings sit `n` corner quads and `n (t - 2)` side
//!   quads. Even `segments` end in a centre vertex (so the patch is `n`
//!   grids of `m x m` quads), odd ones in a centre `n`-gon. Counts match the
//!   default grid fill of other modellers: a cube corner with 3 segments has
//!   6 quads and a triangle.
//!
//! Interior positions come from a superellipsoid spanned by the corners
//! `N_s` around the centre `O = (sum N_s - V) / (n - 1)` (`V` the original
//! vertex, so the square limit of the patch is the old corner): a point with
//! weights `l` is `O + sum x_s (N_s - O)` with `x = l / (sum l^e)^(1/e)`. On a
//! side this reproduces the profile's own superellipse, so for a cube corner
//! with a circular profile the patch is exactly a sphere octant.
//!
//! The weights of a patch vertex come from its place in the quad grid, not
//! from a flat domain. The patch is `n` corner regions; a vertex in region
//! `s` that is `i` profile steps from `N_s` along side `s` and `r` steps
//! along side `s - 1` gets `l_s = 1`, `l_{s+1} = g_i`, `l_{s-1} = g_r` and
//! `g_i g_r` on every other corner, where `g_k = y_k / x_k` is the slope of
//! profile point `k`. On a side (`r = 0`) this is that side's profile point;
//! on the border of two regions both give the same weights; the centre gets
//! equal weights. On a sphere octant `g_k = tan` of the profile angle, so
//! every vertex is the central (gnomonic) projection of a planar grid through
//! the profile points: grid lines are great circles, the patch's quads are
//! close to squares and the centre polygon is no larger than its neighbours
//! (a flat-domain layout puts the inner ring near the corners, leaving a
//! big flat centre that cuts under the sphere, with a crease around it).
//! Where real profiles differ from that ideal, the boundary difference is
//! blended inwards, fading linearly to zero at the centre.

use super::assemble::Out;
use super::profile::ProfileTable;
use crate::math::{add, dot, scale, sub, Point3};

pub(super) struct Patch {
    pub(super) sides: Vec<Vec<u32>>,
    pub(super) chains: Vec<Vec<u32>>,
    /// The original vertex the patch replaces (its corner control point).
    pub(super) apex: Point3,
    /// Corner frame half-edge for faces nearest corner `s` (its face also
    /// provides the face layers).
    pub(super) corner_frame: Vec<u32>,
    /// Superellipsoid exponent for interior points.
    pub(super) e: f32,
    /// Vertex-bevel cap: the corners do not span an octant around a centre,
    /// so interior points come from the flat corner polygon lifted towards
    /// the old vertex by the profiles' mean bulge.
    pub(super) cap: bool,
}

/// Faces a patch with `n` sides and `seg` segments creates (at most: one
/// with a single side can be one polygon).
#[cfg(any(test, all(feature = "command", feature = "modifiers")))]
pub(crate) fn patch_faces(n: usize, seg: usize) -> usize {
    match n {
        0 => 0,
        1 | 2 => seg,
        _ => {
            let m = seg / 2;
            if seg % 2 == 0 {
                n.saturating_mul(m * m)
            } else {
                n.saturating_mul(m * (m + 1)).saturating_add(1)
            }
        }
    }
}

pub(super) fn fill(out: &mut Out<'_>, p: &Patch, table: &ProfileTable) {
    let n = p.sides.len();
    let seg = table.segments();
    match n {
        0 => {}
        1 if p.chains[0].len() == 3 && (p.chains[0][1] as usize) < out.nv => {
            // Terminal end whose vertex survives: a triangle fan from it.
            let apex = p.chains[0][1];
            let side = &p.sides[0];
            for j in 0..seg {
                push(out, &[side[j], side[j + 1], apex], p.corner_frame[0]);
            }
        }
        1 => {
            let poly = boundary(p, seg);
            let fr = vec![p.corner_frame[0]; poly.len()];
            let src = face_of(out, p.corner_frame[0]);
            out.push_face(&poly, &fr, src);
        }
        2 => strip_fill(out, p, seg),
        _ if seg == 1 => {
            let poly = boundary(p, seg);
            let fr = vec![p.corner_frame[0]; poly.len()];
            let src = face_of(out, p.corner_frame[0]);
            out.push_face(&poly, &fr, src);
        }
        _ => rings(out, p, table),
    }
}

fn face_of(out: &Out<'_>, h: u32) -> u32 {
    out.m.he[h as usize].face
}

/// The full boundary polygon in patch order.
fn boundary(p: &Patch, seg: usize) -> Vec<u32> {
    let mut poly = Vec::new();
    for s in 0..p.sides.len() {
        poly.extend_from_slice(&p.sides[s][..seg]);
        let c = &p.chains[s];
        poly.extend_from_slice(&c[..c.len() - 1]);
    }
    poly
}

fn push(out: &mut Out<'_>, verts: &[u32], h: u32) {
    let fr = vec![h; verts.len()];
    let src = face_of(out, h);
    out.push_face(verts, &fr, src);
}

fn strip_fill(out: &mut Out<'_>, p: &Patch, seg: usize) {
    let (a, b) = (&p.sides[0], &p.sides[1]);
    let (c1, c2) = (&p.chains[0], &p.chains[1]);
    for j in 0..seg {
        let mut f = vec![a[j], a[j + 1]];
        if j == seg - 1 {
            f.extend_from_slice(c1.get(1..c1.len() - 1).unwrap_or(&[]));
        }
        f.push(b[seg - 1 - j]);
        f.push(b[seg - j]);
        if j == 0 {
            f.extend_from_slice(c2.get(1..c2.len() - 1).unwrap_or(&[]));
        }
        let corner = if 2 * j + 1 < seg { 0 } else { 1 };
        push(out, &f, p.corner_frame[corner]);
    }
}

/// Mean value coordinates (Floater 2003) of `x` inside the convex polygon `d`.
fn mvc(d: &[[f32; 2]], x: [f32; 2]) -> Vec<f32> {
    let n = d.len();
    let s: Vec<[f32; 2]> = d.iter().map(|p| [p[0] - x[0], p[1] - x[1]]).collect();
    let r: Vec<f32> = s.iter().map(|v| v[0].hypot(v[1])).collect();
    if let Some(i) = r.iter().position(|&ri| ri < 1e-7) {
        let mut w = vec![0.0; n];
        w[i] = 1.0;
        return w;
    }
    let tan_half: Vec<f32> = (0..n)
        .map(|i| {
            let (a, b) = (s[i], s[(i + 1) % n]);
            let cr = a[0] * b[1] - a[1] * b[0];
            let dt = a[0] * b[0] + a[1] * b[1];
            cr / (r[i] * r[(i + 1) % n] + dt).max(1e-12)
        })
        .collect();
    let mut w: Vec<f32> = (0..n)
        .map(|i| (tan_half[(i + n - 1) % n] + tan_half[i]) / r[i])
        .collect();
    let sum: f32 = w.iter().sum();
    for x in &mut w {
        *x /= sum;
    }
    w
}

fn rings(out: &mut Out<'_>, p: &Patch, table: &ProfileTable) {
    let n = p.sides.len();
    let seg = table.segments();
    let u = &table.u;
    let e = p.e;
    let corner_pos = |out: &Out<'_>, s: usize| -> Point3 {
        let c = &p.chains[(s + n - 1) % n];
        let mut acc = [0.0; 3];
        for &v in c {
            acc = add(acc, out.pos[v as usize]);
        }
        scale(acc, 1.0 / c.len() as f32)
    };
    let corners: Vec<Point3> = (0..n).map(|s| corner_pos(out, s)).collect();
    // Frame centre: chosen so that O + sum (N_s - O) is the original vertex,
    // i.e. the square-profile limit of the patch is the old corner. For a
    // cube corner this is the exact centre of the rounding sphere.
    let mut sum = [0.0; 3];
    for c in &corners {
        sum = add(sum, *c);
    }
    let cmean = scale(sum, 1.0 / n as f32);
    let o = if p.cap {
        cmean
    } else {
        scale(sub(sum, p.apex), 1.0 / (n - 1) as f32)
    };
    let a: Vec<Point3> = corners.iter().map(|c| sub(*c, o)).collect();
    let dom: Vec<[f32; 2]> = (0..n)
        .map(|s| {
            let t = std::f32::consts::TAU * s as f32 / n as f32;
            [t.cos(), t.sin()]
        })
        .collect();
    // Cap lift: mean fraction of the way from each side's chord midpoint to
    // the old vertex that the side's middle profile point reaches.
    let lift = sub(p.apex, cmean);
    let h = if p.cap && dot(lift, lift) > 1e-20 {
        let mut acc = 0.0;
        for s in 0..n {
            let base = scale(add(corners[s], corners[(s + 1) % n]), 0.5);
            let mid = out.pos[p.sides[s][seg / 2] as usize];
            let d = sub(p.apex, base);
            let dd = dot(d, d);
            if dd > 1e-20 {
                acc += (dot(sub(mid, base), d) / dd).clamp(0.0, 1.0);
            }
        }
        acc / n as f32
    } else {
        0.0
    };
    let surf = |l: &[f32]| -> Point3 {
        if p.cap {
            let tot: f32 = l.iter().map(|x| x.max(0.0)).sum();
            if tot <= 0.0 || tot.is_nan() {
                return o;
            }
            let mut q = [0.0; 3];
            let mut lo = f32::INFINITY;
            for s in 0..n {
                let w = l[s].max(0.0) / tot;
                lo = lo.min(w);
                q = add(q, scale(corners[s], w));
            }
            let k = 1.0 - (1.0 - (n as f32 * lo).min(1.0)).powi(2);
            return add(q, scale(lift, h * k));
        }
        let norm: f32 = l
            .iter()
            .map(|x| x.max(0.0).powf(e))
            .sum::<f32>()
            .powf(1.0 / e);
        let mut q = o;
        if norm > 0.0 && norm.is_finite() {
            for s in 0..n {
                q = add(q, scale(a[s], l[s].max(0.0) / norm));
            }
        }
        q
    };
    // Profile slopes `g_k = y_k / x_k` for the grid weights (first half).
    let g: Vec<f32> = table.xy[..=seg / 2]
        .iter()
        .map(|q| if q[0] > 1e-12 { q[1] / q[0] } else { 1.0 })
        .collect();
    // Boundary residuals: real side points minus the ideal superellipse.
    let res: Vec<Vec<Point3>> = (0..n)
        .map(|s| {
            (0..=seg)
                .map(|j| {
                    let l = if p.cap {
                        let mut l = vec![0.0; n];
                        l[s] = 1.0 - u[j];
                        l[(s + 1) % n] = u[j];
                        l
                    } else {
                        grid_weights(n, seg, &g, s, j, 0)
                    };
                    sub(out.pos[p.sides[s][j] as usize], surf(&l))
                })
                .collect()
        })
        .collect();
    // Corner recipes (mean of each corner chain's recipes).
    let corner_rec: Vec<Vec<(u32, f32)>> = (0..n)
        .map(|s| {
            let c = &p.chains[(s + n - 1) % n];
            let w = 1.0 / c.len() as f32;
            let parts: Vec<(u32, f32)> = c.iter().map(|&v| (v, w)).collect();
            out.blend(&parts)
        })
        .collect();
    let mut ring: Vec<Vec<Vec<u32>>> = vec![p.sides.clone()];
    // Interior vertices are consecutive from `base`; for the relaxation keep
    // each one's weights and its share of the boundary residual.
    let base = out.pos.len();
    let mut wts: Vec<Vec<f32>> = Vec::new();
    let mut offs: Vec<Point3> = Vec::new();
    for r in 1..=seg / 2 {
        let t = seg - 2 * r;
        let sr = t as f32 / seg as f32;
        let mut ids: Vec<Vec<u32>> = vec![Vec::new(); n];
        if t == 0 {
            let l = vec![1.0 / n as f32; n];
            let pos = surf(&l);
            let parts = blend_corners(&corner_rec, &l);
            let c = out.add_vertex(pos, &parts);
            wts.push(l);
            offs.push([0.0; 3]);
            ring.push(vec![vec![c]; n]);
            continue;
        }
        let span = (u[seg - r] - u[r]).max(1e-9);
        for s in 0..n {
            for j in 0..t {
                let v = (u[j + r] - u[r]) / span;
                let d0 = dom[s];
                let d1 = dom[(s + 1) % n];
                let x = [
                    sr * (d0[0] + (d1[0] - d0[0]) * v),
                    sr * (d0[1] + (d1[1] - d0[1]) * v),
                ];
                let l = if p.cap {
                    mvc(&dom, x)
                } else {
                    grid_weights(n, seg, &g, s, j + r, r)
                };
                let rs = if j == 0 {
                    scale(add(res[s][r], res[(s + n - 1) % n][seg - r]), 0.5)
                } else {
                    res[s][j + r]
                };
                let mut pos = add(surf(&l), scale(rs, sr));
                if !pos.iter().all(|c| c.is_finite()) {
                    pos = o;
                }
                let parts = blend_corners(&corner_rec, &l);
                ids[s].push(out.add_vertex(pos, &parts));
                offs.push(scale(rs, sr));
                wts.push(l);
            }
        }
        let full: Vec<Vec<u32>> = (0..n)
            .map(|s| {
                let mut v = ids[s].clone();
                v.push(ids[(s + 1) % n][0]);
                v
            })
            .collect();
        ring.push(full);
    }
    // Faces between consecutive rings (pushed after the relaxation).
    let mut faces: Vec<(Vec<u32>, u32)> = Vec::new();
    for r in 1..=seg / 2 {
        let t = seg - 2 * (r - 1);
        for s in 0..n {
            let s1 = (s + 1) % n;
            let q = &ring[r - 1];
            let inner = &ring[r];
            let mut f = vec![q[s][t - 1]];
            if r == 1 {
                f.extend_from_slice(&p.chains[s]);
            } else {
                f.push(q[s][t]);
            }
            f.push(q[s1][1]);
            f.push(inner[s][t - 2]);
            faces.push((f, p.corner_frame[s1]));
            for j in 1..t.saturating_sub(1) {
                let f = vec![q[s][j], q[s][j + 1], inner[s][j], inner[s][j - 1]];
                let corner = if 2 * j < t { s } else { s1 };
                faces.push((f, p.corner_frame[corner]));
            }
        }
    }
    if seg % 2 == 1 {
        let last = &ring[seg / 2];
        let f: Vec<u32> = (0..n).map(|s| last[s][0]).collect();
        faces.push((f, p.corner_frame[0]));
    }
    if !p.cap && !wts.is_empty() {
        // Boundary weights: corner chains are the unit weight of their
        // corner, side points their grid weights.
        let mut fixed: std::collections::HashMap<u32, Vec<f32>> = Default::default();
        for s in 0..n {
            for j in 0..=seg {
                let mut l = grid_weights(n, seg, &g, s, j, 0);
                e_normalize(&mut l, e);
                fixed.insert(p.sides[s][j], l);
            }
            let mut unit = vec![0.0; n];
            unit[(s + 1) % n] = 1.0;
            for &v in &p.chains[s] {
                fixed.insert(v, unit.clone());
            }
        }
        relax(&mut wts, base, &fixed, &faces, e);
        for (i, l) in wts.iter().enumerate() {
            let mut pos = add(surf(l), offs[i]);
            if !pos.iter().all(|c| c.is_finite()) {
                pos = o;
            }
            out.pos[base + i] = pos;
        }
    }
    for (f, fr) in &faces {
        push(out, f, *fr);
    }
}

/// `l` scaled to unit `e`-norm: its point on the superellipsoid.
fn e_normalize(l: &mut [f32], e: f32) {
    let norm = l
        .iter()
        .map(|x| x.max(0.0).powf(e))
        .sum::<f32>()
        .powf(1.0 / e);
    if norm > 0.0 && norm.is_finite() {
        for x in l.iter_mut() {
            *x = x.max(0.0) / norm;
        }
    }
}

/// Discrete harmonic patch: moves every interior vertex (`base + i`) to the
/// mean of its neighbours (in the faces), projected back onto the
/// superellipsoid, until nothing moves (Gauss-Seidel), with the boundary
/// fixed. The surface point is linear in the `e`-normalised weights, so on a
/// sphere octant this is exactly the umbrella-operator relaxation of the 3D
/// points with a radial projection: the patch's quads even out and its
/// faces meet at about equal angles. `wts` comes in as any start (the grid
/// weights) and leaves `e`-normalised.
fn relax(
    wts: &mut [Vec<f32>],
    base: usize,
    fixed: &std::collections::HashMap<u32, Vec<f32>>,
    faces: &[(Vec<u32>, u32)],
    e: f32,
) {
    let ni = wts.len();
    let mut nbr: Vec<Vec<u32>> = vec![Vec::new(); ni];
    for (f, _) in faces {
        for k in 0..f.len() {
            let (a, b) = (f[k], f[(k + 1) % f.len()]);
            if a == b {
                continue;
            }
            for (x, y) in [(a, b), (b, a)] {
                if let Some(i) = (x as usize).checked_sub(base).filter(|&i| i < ni) {
                    if !nbr[i].contains(&y) {
                        nbr[i].push(y);
                    }
                }
            }
        }
    }
    for l in wts.iter_mut() {
        e_normalize(l, e);
    }
    let n = wts[0].len();
    let mut avg = vec![0.0f32; n];
    for _ in 0..500 {
        let mut moved = 0.0f32;
        for i in 0..ni {
            if nbr[i].is_empty() {
                continue;
            }
            avg.iter_mut().for_each(|x| *x = 0.0);
            for &v in &nbr[i] {
                let w = match (v as usize).checked_sub(base).filter(|&j| j < ni) {
                    Some(j) => &wts[j],
                    None => match fixed.get(&v) {
                        Some(w) => w,
                        None => continue,
                    },
                };
                for (a, x) in avg.iter_mut().zip(w) {
                    *a += x;
                }
            }
            e_normalize(&mut avg, e);
            if !avg.iter().all(|x| x.is_finite()) {
                continue;
            }
            for (x, a) in wts[i].iter_mut().zip(&avg) {
                moved = moved.max((*x - a).abs());
                *x = *a;
            }
        }
        if moved < 1e-6 {
            break;
        }
    }
}

/// Corner weights (summing to 1) of the grid vertex `k` profile steps along
/// side `s` and `r` rows in from it, with `g` the profile slopes (see the
/// module notes).
fn grid_weights(n: usize, seg: usize, g: &[f32], s: usize, k: usize, r: usize) -> Vec<f32> {
    // Corner region q, steps a along side q and b along side q - 1.
    let (q, a, b) = if 2 * k <= seg {
        (s, k, r)
    } else {
        ((s + 1) % n, r, seg - k)
    };
    let (ga, gb) = (g[a], g[b]);
    let mut l = vec![ga * gb; n];
    l[q] = 1.0;
    l[(q + 1) % n] = ga;
    l[(q + n - 1) % n] = gb;
    let sum: f32 = l.iter().sum();
    for x in &mut l {
        *x /= sum;
    }
    l
}

fn blend_corners(corner_rec: &[Vec<(u32, f32)>], l: &[f32]) -> Vec<(u32, f32)> {
    let mut parts: Vec<(u32, f32)> = Vec::new();
    for (s, rec) in corner_rec.iter().enumerate() {
        for &(v, w) in rec {
            let x = w * l[s].max(0.0);
            match parts.iter_mut().find(|e| e.0 == v) {
                Some(e) => e.1 += x,
                None => parts.push((v, x)),
            }
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mvc_is_barycentric_on_triangles_and_uniform_at_centre() {
        let d = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
        let w = mvc(&d, [0.25, 0.25]);
        assert!((w[0] - 0.5).abs() < 1e-5 && (w[1] - 0.25).abs() < 1e-5);
        let sq: Vec<[f32; 2]> = (0..4)
            .map(|k| {
                let t = std::f32::consts::TAU * k as f32 / 4.0;
                [t.cos(), t.sin()]
            })
            .collect();
        let w = mvc(&sq, [0.0, 0.0]);
        assert!(w.iter().all(|x| (x - 0.25).abs() < 1e-5));
    }

    #[test]
    fn patch_face_counts() {
        assert_eq!(patch_faces(3, 1), 1);
        assert_eq!(patch_faces(3, 2), 3);
        assert_eq!(patch_faces(3, 3), 7);
        assert_eq!(patch_faces(3, 4), 12);
        assert_eq!(patch_faces(3, 5), 19);
    }
}
