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
//! vertex, so the square limit of the patch is the old corner): a ring point's place in a regular
//! `n`-gon domain gives mean value coordinates `l`, normalised to
//! `x = l / (sum l^e)^(1/e)`, and the point is `O + sum x_s (N_s - O)`. On a
//! side this reproduces the profile's own superellipse, so for a cube corner
//! with a circular profile the patch is exactly a sphere octant. Where real
//! profiles differ from that ideal, the boundary difference is blended
//! inwards, fading linearly to zero at the centre.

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

/// Faces a patch with `n` sides and `seg` segments creates.
#[cfg(test)]
pub(crate) fn patch_faces(n: usize, seg: usize) -> usize {
    match n {
        0 => 0,
        1 => seg,
        2 => seg,
        _ => {
            let m = seg / 2;
            if seg % 2 == 0 {
                n * m * m
            } else {
                n * m * (m + 1) + 1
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
    // Boundary residuals: real side points minus the ideal superellipse.
    let res: Vec<Vec<Point3>> = (0..n)
        .map(|s| {
            (0..=seg)
                .map(|j| {
                    let mut l = vec![0.0; n];
                    l[s] = 1.0 - u[j];
                    l[(s + 1) % n] = u[j];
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
    for r in 1..=seg / 2 {
        let t = seg - 2 * r;
        let sr = t as f32 / seg as f32;
        let mut ids: Vec<Vec<u32>> = vec![Vec::new(); n];
        if t == 0 {
            let l = vec![1.0 / n as f32; n];
            let pos = surf(&l);
            let parts = blend_corners(&corner_rec, &l);
            let c = out.add_vertex(pos, &parts);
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
                let l = mvc(&dom, x);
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
    // Faces between consecutive rings.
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
            push(out, &f, p.corner_frame[s1]);
            for j in 1..t.saturating_sub(1) {
                let f = [q[s][j], q[s][j + 1], inner[s][j], inner[s][j - 1]];
                let corner = if 2 * j < t { s } else { s1 };
                push(out, &f, p.corner_frame[corner]);
            }
        }
    }
    if seg % 2 == 1 {
        let last = &ring[seg / 2];
        let f: Vec<u32> = (0..n).map(|s| last[s][0]).collect();
        push(out, &f, p.corner_frame[0]);
    }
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
