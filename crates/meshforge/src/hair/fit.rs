//! Fitting a groom grown on a template head to another head: an affine
//! map of the head (least-squares affine ICP between the two head
//! surfaces), applied to the guides and the scalp, with the scalp snapped
//! onto the target head so card roots sit on its skin.

use super::geom::{bbox, dist, Grid, Surface};
use super::{Guides, Scalp, TriSurface};
use crate::math::{add, mat4_inverse, scale, sub, Point3};

/// A 3D affine map `p -> m * p + t` (row-major 3x3 plus translation).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    /// Linear part, rows.
    pub m: [[f32; 3]; 3],
    /// Translation.
    pub t: [f32; 3],
}

impl Affine {
    /// The identity.
    pub const IDENTITY: Affine = Affine {
        m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        t: [0.0; 3],
    };

    /// Applies the map to a point.
    pub fn apply(&self, p: Point3) -> Point3 {
        let m = &self.m;
        [
            m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + self.t[0],
            m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + self.t[1],
            m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + self.t[2],
        ]
    }

    /// Determinant of the linear part.
    pub fn det(&self) -> f32 {
        let m = &self.m;
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }

    /// Uniform scale equivalent (cube root of the determinant).
    pub fn mean_scale(&self) -> f32 {
        self.det().abs().cbrt()
    }
}

/// Least-squares affine map taking `src[i]` to `dst[i]` (weights `w`).
fn solve(src: &[Point3], dst: &[Point3], w: &[f32]) -> Option<Affine> {
    // Normal equations: (X^T W X) A = X^T W D with X rows [x y z 1].
    let mut xtx = [0.0f64; 16];
    let mut xtd = [[0.0f64; 3]; 4];
    for i in 0..src.len() {
        let x = [src[i][0] as f64, src[i][1] as f64, src[i][2] as f64, 1.0];
        let wi = w[i] as f64;
        for r in 0..4 {
            for c in 0..4 {
                xtx[r * 4 + c] += wi * x[r] * x[c];
            }
            for k in 0..3 {
                xtd[r][k] += wi * x[r] * dst[i][k] as f64;
            }
        }
    }
    let m32: [f32; 16] = xtx.map(|v| v as f32);
    // Centre for conditioning: solve in f64 by Gauss-Jordan instead of the
    // f32 inverse when it is ill conditioned.
    let inv = gauss_inverse(&xtx).or_else(|| mat4_inverse(&m32).map(|m| m.map(|v| v as f64)))?;
    let mut a = [[0.0f64; 3]; 4];
    for r in 0..4 {
        for k in 0..3 {
            a[r][k] = (0..4).map(|c| inv[r * 4 + c] * xtd[c][k]).sum();
        }
    }
    Some(Affine {
        m: [
            [a[0][0] as f32, a[1][0] as f32, a[2][0] as f32],
            [a[0][1] as f32, a[1][1] as f32, a[2][1] as f32],
            [a[0][2] as f32, a[1][2] as f32, a[2][2] as f32],
        ],
        t: [a[3][0] as f32, a[3][1] as f32, a[3][2] as f32],
    })
}

fn gauss_inverse(m: &[f64; 16]) -> Option<[f64; 16]> {
    let mut a = *m;
    let mut inv = [0.0f64; 16];
    for i in 0..4 {
        inv[i * 4 + i] = 1.0;
    }
    for col in 0..4 {
        let piv = (col..4).max_by(|&x, &y| a[x * 4 + col].abs().partial_cmp(&a[y * 4 + col].abs()).unwrap_or(std::cmp::Ordering::Equal))?;
        if a[piv * 4 + col].abs() < 1e-18 {
            return None;
        }
        for k in 0..4 {
            a.swap(col * 4 + k, piv * 4 + k);
            inv.swap(col * 4 + k, piv * 4 + k);
        }
        let d = a[col * 4 + col];
        for k in 0..4 {
            a[col * 4 + k] /= d;
            inv[col * 4 + k] /= d;
        }
        for r in 0..4 {
            if r != col {
                let f = a[r * 4 + col];
                for k in 0..4 {
                    a[r * 4 + k] -= f * a[col * 4 + k];
                    inv[r * 4 + k] -= f * inv[col * 4 + k];
                }
            }
        }
    }
    Some(inv)
}

/// Result of [`fit_heads`].
#[derive(Clone, Debug, PartialEq)]
pub struct HeadFit {
    /// Template -> target.
    pub map: Affine,
    /// RMS distance after the fit (both directions), mm.
    pub rms_mm: f32,
    /// Iterations run.
    pub iterations: u32,
}

/// Fits an affine map from the `src` head to the `dst` head: box alignment,
/// then `iterations` rounds of symmetric closest-point least squares
/// (source vertices to the target surface and target vertices to the
/// source surface), trimming the worst 10 % of pairs.
pub fn fit_heads(src: &TriSurface, dst: &TriSurface, iterations: u32) -> HeadFit {
    let (slo, shi) = bbox(src.positions.iter().copied());
    let (dlo, dhi) = bbox(dst.positions.iter().copied());
    let mut m = [[0.0f32; 3]; 3];
    let mut t = [0.0f32; 3];
    for k in 0..3 {
        let s = (dhi[k] - dlo[k]) / (shi[k] - slo[k]).max(1e-6);
        m[k][k] = s;
        t[k] = 0.5 * (dlo[k] + dhi[k]) - s * 0.5 * (slo[k] + shi[k]);
    }
    let mut a = Affine { m, t };
    let ds = Surface::new(&dst.positions, &dst.triangles);
    let src_step = (src.positions.len() / 4000).max(1);
    let dst_step = (dst.positions.len() / 4000).max(1);
    let mut buf = Vec::new();
    let mut rms = 0.0f32;
    let mut it = 0;
    for _ in 0..iterations {
        it += 1;
        let moved: Vec<Point3> = src.positions.iter().map(|&p| a.apply(p)).collect();
        let ms = Surface::new(&moved, &src.triangles);
        let mut pairs: Vec<(f32, Point3, Point3)> = Vec::new();
        for i in (0..src.positions.len()).step_by(src_step) {
            if let Some(h) = ds.closest(moved[i], &mut buf) {
                pairs.push((h.dist, src.positions[i], h.point));
            }
        }
        for j in (0..dst.positions.len()).step_by(dst_step) {
            if let Some(h) = ms.closest(dst.positions[j], &mut buf) {
                // The source point under the hit: same barycentrics on the
                // unmoved template triangle.
                let tri = src.triangles[h.tri as usize];
                let mut sp = [0.0f32; 3];
                for k in 0..3 {
                    sp = add(sp, scale(src.positions[tri[k] as usize], h.bary[k]));
                }
                pairs.push((h.dist, sp, dst.positions[j]));
            }
        }
        if pairs.len() < 8 {
            break;
        }
        let mut ds_sorted: Vec<f32> = pairs.iter().map(|p| p.0).collect();
        ds_sorted.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        let cut = ds_sorted[(ds_sorted.len() * 9 / 10).min(ds_sorted.len() - 1)];
        let kept: Vec<&(f32, Point3, Point3)> = pairs.iter().filter(|p| p.0 <= cut).collect();
        rms = (kept.iter().map(|p| (p.0 * p.0) as f64).sum::<f64>() / kept.len().max(1) as f64).sqrt() as f32;
        let s: Vec<Point3> = kept.iter().map(|p| p.1).collect();
        let d: Vec<Point3> = kept.iter().map(|p| p.2).collect();
        let w = vec![1.0f32; s.len()];
        match solve(&s, &d, &w) {
            Some(n) => a = n,
            None => break,
        }
    }
    HeadFit {
        map: a,
        rms_mm: rms * 1e3,
        iterations: it,
    }
}

/// The guides under an affine map (widths scaled by its mean scale).
pub fn map_guides(g: &Guides, a: &Affine) -> Guides {
    let s = a.mean_scale();
    Guides {
        strands: g
            .strands
            .iter()
            .map(|st| {
                let mut o = st.clone();
                o.points = st.points.iter().map(|&p| a.apply(p)).collect();
                o.width = st.width.iter().map(|&w| w * s).collect();
                o
            })
            .collect(),
    }
}

/// The scalp under an affine map, each vertex snapped to the closest point
/// of `head` (when given) so the scalp lies on that skin. The parting plane
/// moves with the map (its x and from_z at the scalp's centre).
pub fn map_scalp(sc: &Scalp, a: &Affine, head: Option<&TriSurface>) -> Scalp {
    let mut o = sc.clone();
    o.positions = sc.positions.iter().map(|&p| a.apply(p)).collect();
    if let Some(h) = head {
        let hs = Surface::new(&h.positions, &h.triangles);
        let mut buf = Vec::new();
        for p in o.positions.iter_mut() {
            if let Some(hit) = hs.closest(*p, &mut buf) {
                *p = hit.point;
            }
        }
    }
    if let Some(pl) = sc.plane {
        let (lo, hi) = bbox(sc.positions.iter().copied());
        let c = scale(add(lo, hi), 0.5);
        let on_plane = a.apply([pl.x, c[1], c[2]]);
        let at_z = a.apply([c[0], c[1], pl.from_z]);
        o.plane = Some(super::PartingPlane {
            x: on_plane[0],
            from_z: if pl.from_z.is_finite() { at_z[2] } else { pl.from_z },
        });
    }
    o
}

/// What [`rehang`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rehang {
    /// Strands with at least one point moved.
    pub strands: u32,
    /// Points moved.
    pub points: u32,
    /// Deepest penetration met while walking a strand (mm): small when the
    /// walk only ever meets shallow contacts.
    pub max_step_mm: f32,
    /// Largest point displacement (mm).
    pub max_move_mm: f32,
}

/// Hangs mapped guides on a body: each strand is walked from its root and
/// every point is moved by the offset its parent picked up (so the strand
/// keeps its shape), pushed out of `body` to a per-strand clearance in
/// `[clearance, 2 * clearance]`, and put back at its segment length from its
/// parent (follow the leader), on a polyline resampled to steps of
/// `1.5 * clearance` (the original points are read back from it). Walking
/// from the root in small steps means a point is only ever a little inside
/// the body (its parent was outside), so the closest surface is the one the
/// hair met, not the far side of the torso. The root stays where it is.
pub fn rehang(g: &mut Guides, body: &TriSurface, clearance: f32) -> Rehang {
    let bs = Surface::new(&body.positions, &body.triangles);
    let mut buf = Vec::new();
    let mut rep = Rehang::default();
    // Walk in steps of at most this, so a contact is never deeper than a
    // step (a long segment could otherwise cross the shoulder and come out
    // nearer the far side).
    let step = (clearance * 1.5).max(0.002);
    for (si, st) in g.strands.iter_mut().enumerate() {
        let n = st.points.len();
        if n < 2 {
            continue;
        }
        // Fine polyline with the original points at `at[i]`.
        let mut fine = vec![st.points[0]];
        let mut at = vec![0usize];
        for i in 1..n {
            let (a, b) = (st.points[i - 1], st.points[i]);
            let k = ((dist(a, b) / step).ceil() as usize).max(1);
            for j in 1..=k {
                fine.push(add(a, scale(sub(b, a), j as f32 / k as f32)));
            }
            at.push(fine.len() - 1);
        }
        let orig = fine.clone();
        // Layers: a strand-hashed clearance so strands that land on the body
        // do not all stack in one sheet.
        let h = (si as u32).wrapping_mul(2654435761) >> 8;
        let clear = clearance * (1.0 + (h & 0xffff) as f32 / 65535.0);
        let mut off = [0.0f32; 3];
        // A strand rooted inside the body (the nape over the neck's top) is
        // left alone until it comes out: pushing it out there would throw
        // it through to the far side.
        let mut out = bs.signed(fine[0], &mut buf).is_none_or(|x| x.0 >= 0.0);
        for i in 1..fine.len() {
            let len = dist(orig[i], orig[i - 1]);
            let parent = fine[i - 1];
            let mut p = add(orig[i], off);
            if !out {
                out = bs.signed(p, &mut buf).is_none_or(|x| x.0 >= 0.0);
                if !out {
                    fine[i] = p;
                    continue;
                }
            }
            for pass in 0..3 {
                let mut hit = false;
                if bs.near(p, clear) {
                    if let Some((sd, hh)) = bs.signed(p, &mut buf) {
                        if sd < clear {
                            if pass == 0 {
                                rep.max_step_mm = rep.max_step_mm.max((clear - sd) * 1e3);
                            }
                            p = add(hh.point, scale(bs.normal_at(hh.tri, hh.bary), clear));
                            hit = true;
                        }
                    }
                }
                // Back to the segment length from the parent.
                let d = sub(p, parent);
                let l = dist(p, parent);
                if l > 1e-9 {
                    p = add(parent, scale(d, len / l));
                }
                if !hit {
                    break;
                }
            }
            off = sub(p, orig[i]);
            fine[i] = p;
        }
        let mut moved = false;
        for i in 1..n {
            let p = fine[at[i]];
            let m = dist(p, st.points[i]);
            if m > 1e-6 {
                moved = true;
                rep.points += 1;
                rep.max_move_mm = rep.max_move_mm.max(m * 1e3);
            }
            st.points[i] = p;
        }
        if moved {
            rep.strands += 1;
        }
    }
    rep
}

/// Vertices of `s` above `y` (and the triangles wholly among them).
pub fn above(s: &TriSurface, y: f32) -> TriSurface {
    let mut map = vec![u32::MAX; s.positions.len()];
    let mut out = TriSurface::default();
    for (i, p) in s.positions.iter().enumerate() {
        if p[1] > y {
            map[i] = out.positions.len() as u32;
            out.positions.push(*p);
        }
    }
    for t in &s.triangles {
        let m = t.map(|v| map[v as usize]);
        if m.iter().all(|&v| v != u32::MAX) {
            out.triangles.push(m);
        }
    }
    out
}

/// Mean distance (mm) from each point of `a` to the nearest point of `b`
/// (a grid search), with its 95th percentile: how closely two card sets
/// agree in space.
pub fn point_distance_mm(a: &[Point3], b: &[Point3]) -> (f32, f32) {
    if a.is_empty() || b.is_empty() {
        return (f32::NAN, f32::NAN);
    }
    let boxes: Vec<(Point3, Point3)> = b.iter().map(|p| (*p, *p)).collect();
    let grid = Grid::build(&boxes, 0.004);
    let mut buf = Vec::new();
    let mut d: Vec<f32> = Vec::with_capacity(a.len());
    for &p in a {
        let mut r = 0.004f32;
        let mut best = f32::INFINITY;
        for _ in 0..12 {
            grid.query(sub(p, [r; 3]), add(p, [r; 3]), &mut buf);
            for &j in buf.iter() {
                best = best.min(dist(p, b[j as usize]));
            }
            if best <= r {
                break;
            }
            r *= 2.0;
        }
        d.push(best);
    }
    let mean = d.iter().map(|&x| x as f64).sum::<f64>() / d.len() as f64;
    d.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    (mean as f32 * 1e3, d[(d.len() * 95 / 100).min(d.len() - 1)] * 1e3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;

    #[test]
    fn recovers_a_known_affine() {
        let t = Mesh::uv_sphere(0.1, 24, 12).to_tri_mesh();
        // Two bumps break the sphere's symmetry.
        let bump = |p: Point3| {
            let n = crate::math::normalize(p);
            let a = crate::math::dot(n, crate::math::normalize([0.3, 0.8, 0.5])).max(0.0);
            let b = crate::math::dot(n, crate::math::normalize([-0.7, 0.1, -0.7])).max(0.0);
            scale(p, 1.0 + 0.35 * a * a * a + 0.2 * b * b)
        };
        let src = TriSurface {
            positions: t.positions.iter().map(|&p| bump(p)).collect(),
            triangles: t.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
        };
        let truth = Affine {
            m: [[0.9, 0.02, 0.0], [0.0, 0.88, 0.03], [0.01, 0.0, 0.95]],
            t: [0.01, -0.2, 0.03],
        };
        let dst = TriSurface {
            positions: src.positions.iter().map(|&p| truth.apply(p)).collect(),
            triangles: src.triangles.clone(),
        };
        let f = fit_heads(&src, &dst, 30);
        assert!(f.rms_mm < 0.5, "{f:?}");
        for p in &src.positions {
            assert!(dist(f.map.apply(*p), truth.apply(*p)) < 0.002, "{f:?}");
        }
    }
}
