//! Shape-holding measures for stiff cloth (hats, caps): how far a
//! simulated cloth has rippled, bent or sagged away from its modelled rest
//! shape. Cheap (linear in the vertices), from one frame's positions, so a
//! stiffness sweep can score every setting automatically.
//!
//! - [`smooth_residual`]: ripple height (m). Each vertex's offset from a
//!   smoothed copy of the surface (umbrella Laplacian smoothing, `k`
//!   rounds), along its normal, less the same offset smoothed again (so a
//!   smooth bend, whose offset is nearly uniform, scores near 0), now
//!   minus at rest: a sag or a rigid motion leaves it near 0, a ripple of
//!   wavelength up to about `2·sqrt(k)` edges shows at about its height.
//! - [`curvature_sign_changes`]: along lines of vertices across a panel,
//!   the normal curvature now minus at rest; each change of sign counts
//!   once the difference passes a threshold on both sides (hysteresis), so
//!   a uniform sag counts 0 and every ripple crest and trough counts.
//! - [`rigid_deviation`]: distance of a region from its rest shape after
//!   the best rigid fit of a fit set (Horn's quaternion method).
//! - [`crease_angles`]: how far creases (rest dihedral angles) have opened
//!   or closed.
//!
//! Positions are by vertex slot: `rest` and `now` must have the same
//! length, at least the mesh's vertex slots, and every index in a region,
//! line, fit set or hinge must be below it. Each function panics
//! otherwise (see its `# Panics`).

use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;

/// A line of vertex slots (open, or closed: the last joins the first).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VertexLine {
    /// Vertex slots in order.
    pub verts: Vec<u32>,
    /// The last vertex joins the first.
    pub closed: bool,
}

/// The default ripple threshold of [`curvature_sign_changes`] (1/m): a
/// ripple 1 mm high and 3 cm long has a curvature of about 4.4.
pub const RIPPLE_CURVATURE: f32 = 2.0;
/// The default smoothing rounds of [`smooth_residual`].
pub const RIPPLE_SMOOTHING: u32 = 8;

/// The ripple measures of one region, from [`ripple_report`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct RippleReport {
    /// RMS of the region's smooth residual (m; [`smooth_residual`]).
    pub residual_rms: f32,
    /// Largest smooth residual (m).
    pub residual_max: f32,
    /// Curvature sign changes along the lines ([`curvature_sign_changes`]).
    pub sign_changes: usize,
    /// Largest change of normal curvature along the lines (1/m).
    pub max_curvature_change: f32,
}

/// Area-weighted vertex normals of `mesh`'s faces at positions `x`.
///
/// # Panics
///
/// If `x` is shorter than the mesh's vertex slots.
pub fn vertex_normals_at(mesh: &Mesh, x: &[Point3]) -> Vec<Vec3> {
    assert!(x.len() >= mesh.vertex_slots(), "vertex_normals_at: {} positions for {} vertex slots", x.len(), mesh.vertex_slots());
    let mut n = vec![[0.0f32; 3]; x.len()];
    let mut lv: Vec<usize> = Vec::new();
    for f in mesh.faces() {
        lv.clear();
        lv.extend(mesh.face_vertices(f).map(|v| v.index()));
        for k in 1..lv.len().saturating_sub(1) {
            let (a, b, c) = (lv[0], lv[k], lv[k + 1]);
            let fnm = cross(sub(x[b], x[a]), sub(x[c], x[a]));
            for v in [a, b, c] {
                n[v] = add(n[v], fnm);
            }
        }
    }
    n.iter().map(|&v| normalize(v)).collect()
}

/// One-ring neighbours (compressed rows) of `mesh`'s vertex slots.
fn rings(mesh: &Mesh, n: usize) -> (Vec<u32>, Vec<u32>) {
    let mut pairs: Vec<(u32, u32)> = Vec::with_capacity(mesh.num_edges() * 2);
    for e in mesh.edges() {
        let (a, b) = mesh.edge_vertices(e);
        pairs.push((a.raw(), b.raw()));
        pairs.push((b.raw(), a.raw()));
    }
    pairs.sort_unstable();
    let mut start = vec![0u32; n + 1];
    for &(a, _) in &pairs {
        start[a as usize + 1] += 1;
    }
    for i in 0..n {
        start[i + 1] += start[i];
    }
    (start, pairs.into_iter().map(|p| p.1).collect())
}

/// Each vertex's offset from `k` rounds of umbrella smoothing of `x`,
/// along its normal.
fn residuals(mesh: &Mesh, x: &[Point3], k: u32, ring: &(Vec<u32>, Vec<u32>)) -> Vec<f32> {
    let n = x.len();
    let (start, nb) = ring;
    let mut s = x.to_vec();
    let mut t = s.clone();
    for _ in 0..k {
        for v in 0..n {
            let r = &nb[start[v] as usize..start[v + 1] as usize];
            if r.is_empty() {
                t[v] = s[v];
                continue;
            }
            let mut m = [0.0f32; 3];
            for &u in r {
                m = add(m, s[u as usize]);
            }
            t[v] = scale(m, 1.0 / r.len() as f32);
        }
        std::mem::swap(&mut s, &mut t);
    }
    let nrm = vertex_normals_at(mesh, x);
    let r: Vec<f32> = (0..n).map(|v| dot(sub(x[v], s[v]), nrm[v])).collect();
    // The residual of a smooth bend is nearly constant (a quadric's
    // Laplacian is): take away its own smoothed value too, so only what
    // varies faster than the smoothing (ripples) remains.
    let mut a = r.clone();
    let mut b = a.clone();
    for _ in 0..k {
        for v in 0..n {
            let rr = &nb[start[v] as usize..start[v + 1] as usize];
            b[v] = if rr.is_empty() { a[v] } else { rr.iter().map(|&u| a[u as usize]).sum::<f32>() / rr.len() as f32 };
        }
        std::mem::swap(&mut a, &mut b);
    }
    (0..n).map(|v| r[v] - a[v]).collect()
}

/// Ripple height of `region` (vertex slots): RMS and largest |residual
/// now - residual at rest| (m), each vertex's residual being its offset
/// from `k` rounds of umbrella smoothing of the whole surface, along its
/// normal, less that offset's own `k`-round smoothing. Smooth sags and
/// rigid motion score near 0.
///
/// # Panics
///
/// If `rest` and `now` differ in length or are shorter than the mesh's
/// vertex slots, or a `region` slot is out of range.
pub fn smooth_residual(mesh: &Mesh, rest: &[Point3], now: &[Point3], region: &[u32], k: u32) -> (f32, f32) {
    same_len("smooth_residual", rest, now);
    let ring = rings(mesh, rest.len());
    let (r0, r1) = (residuals(mesh, rest, k, &ring), residuals(mesh, now, k, &ring));
    let mut sum = 0.0f64;
    let mut mx = 0.0f32;
    for &v in region {
        let d = (r1[v as usize] - r0[v as usize]).abs();
        sum += (d as f64) * (d as f64);
        mx = mx.max(d);
    }
    (((sum / region.len().max(1) as f64).sqrt()) as f32, mx)
}

fn line_curvature(x: &[Point3], n: &[Vec3], l: &VertexLine) -> Vec<f32> {
    let m = l.verts.len();
    let idx: Vec<usize> = if l.closed { (0..m).collect() } else { (1..m.saturating_sub(1)).collect() };
    idx.into_iter()
        .map(|i| {
            let a = l.verts[(i + m - 1) % m] as usize;
            let b = l.verts[i] as usize;
            let c = l.verts[(i + 1) % m] as usize;
            let d2 = sub(add(x[a], x[c]), scale(x[b], 2.0));
            let h = 0.5 * length(sub(x[c], x[a]));
            if h > 0.0 {
                dot(d2, n[b]) / (h * h)
            } else {
                0.0
            }
        })
        .collect()
}

/// Curvature sign changes along `lines`: the normal curvature (1/m) at each
/// inner vertex now minus at rest; a change of sign counts once the
/// difference passes `threshold` on both sides. Returns the count over all
/// lines and the largest |difference|.
///
/// # Panics
///
/// As [`smooth_residual`], for a line's vertex out of range.
pub fn curvature_sign_changes(
    mesh: &Mesh,
    rest: &[Point3],
    now: &[Point3],
    lines: &[VertexLine],
    threshold: f32,
) -> (usize, f32) {
    same_len("curvature_sign_changes", rest, now);
    let (n0, n1) = (vertex_normals_at(mesh, rest), vertex_normals_at(mesh, now));
    let mut changes = 0;
    let mut maxd = 0.0f32;
    for l in lines {
        let (k0, k1) = (line_curvature(rest, &n0, l), line_curvature(now, &n1, l));
        let (mut first, mut last) = (0i8, 0i8);
        for (a, b) in k0.iter().zip(&k1) {
            let d = b - a;
            maxd = maxd.max(d.abs());
            if d.abs() < threshold {
                continue;
            }
            let s = if d > 0.0 { 1 } else { -1 };
            if first == 0 {
                first = s;
            }
            if last != 0 && s != last {
                changes += 1;
            }
            last = s;
        }
        if l.closed && first != 0 && last != first {
            changes += 1;
        }
    }
    (changes, maxd)
}

/// [`smooth_residual`] over `region` and [`curvature_sign_changes`] along
/// `lines`, with the default smoothing and threshold.
///
/// # Panics
///
/// As [`smooth_residual`] and [`curvature_sign_changes`].
pub fn ripple_report(mesh: &Mesh, rest: &[Point3], now: &[Point3], region: &[u32], lines: &[VertexLine]) -> RippleReport {
    let (residual_rms, residual_max) = smooth_residual(mesh, rest, now, region, RIPPLE_SMOOTHING);
    let (sign_changes, max_curvature_change) = curvature_sign_changes(mesh, rest, now, lines, RIPPLE_CURVATURE);
    RippleReport { residual_rms, residual_max, sign_changes, max_curvature_change }
}

/// Best rotation and translation (Horn's quaternion method, f64) taking
/// the `fit` vertices of `rest` onto `now`; returns the RMS and largest
/// distance (m) of the `report` vertices from the fitted rest shape. A
/// planar fit set is fine; a collinear one leaves the turn about its line
/// undetermined, a fit set with no spread (one point, or all at one
/// point) fits the translation alone (no turn), and an empty one fits
/// nothing (the rest shape as it is).
///
/// # Panics
///
/// If `rest` and `now` differ in length, or a `fit` or `report` slot is
/// out of range.
pub fn rigid_deviation(rest: &[Point3], now: &[Point3], fit: &[u32], report: &[u32]) -> (f32, f32) {
    same_len("rigid_deviation", rest, now);
    let cen = |x: &[Point3]| {
        let mut c = [0.0f64; 3];
        for &v in fit {
            for (ci, &xi) in c.iter_mut().zip(&x[v as usize]) {
                *ci += xi as f64;
            }
        }
        c.map(|a| a / fit.len().max(1) as f64)
    };
    let (cr, cn) = (cen(rest), cen(now));
    let mut s = [[0.0f64; 3]; 3];
    for &v in fit {
        let a: [f64; 3] = std::array::from_fn(|i| rest[v as usize][i] as f64 - cr[i]);
        let b: [f64; 3] = std::array::from_fn(|i| now[v as usize][i] as f64 - cn[i]);
        for i in 0..3 {
            for j in 0..3 {
                s[i][j] += a[i] * b[j];
            }
        }
    }
    let [[sxx, sxy, sxz], [syx, syy, syz], [szx, szy, szz]] = s;
    let mut k = [
        [sxx + syy + szz, syz - szy, szx - sxz, sxy - syx],
        [syz - szy, sxx - syy - szz, sxy + syx, szx + sxz],
        [szx - sxz, sxy + syx, -sxx + syy - szz, syz + szy],
        [sxy - syx, szx + sxz, syz + szy, -sxx - syy + szz],
    ];
    let mut vec = [[0.0f64; 4]; 4];
    for (i, r) in vec.iter_mut().enumerate() {
        r[i] = 1.0;
    }
    // Cyclic Jacobi on the symmetric 4x4.
    for _ in 0..64 {
        let off: f64 = (0..4).flat_map(|i| (i + 1..4).map(move |j| (i, j))).map(|(i, j)| k[i][j] * k[i][j]).sum();
        let diag: f64 = (0..4).map(|i| k[i][i] * k[i][i]).sum();
        if off <= 1e-24 * diag.max(1e-300) {
            break;
        }
        for p in 0..4 {
            for q in p + 1..4 {
                if k[p][q] == 0.0 {
                    continue;
                }
                let th = (k[q][q] - k[p][p]) / (2.0 * k[p][q]);
                let t = if th == 0.0 { 1.0 } else { th.signum() / (th.abs() + (th * th + 1.0).sqrt()) };
                let c = 1.0 / (t * t + 1.0).sqrt();
                let sn = t * c;
                for row in k.iter_mut() {
                    let (a, b) = (row[p], row[q]);
                    row[p] = c * a - sn * b;
                    row[q] = sn * a + c * b;
                }
                for r in 0..4 {
                    let (a, b) = (k[p][r], k[q][r]);
                    k[p][r] = c * a - sn * b;
                    k[q][r] = sn * a + c * b;
                }
                for row in vec.iter_mut() {
                    let (a, b) = (row[p], row[q]);
                    row[p] = c * a - sn * b;
                    row[q] = sn * a + c * b;
                }
            }
        }
    }
    // The largest eigenvalue's vector, the first on ties: with no spread
    // (S = 0, every eigenvalue 0) that is the identity, not a half turn.
    let mut best = 0;
    for i in 1..4 {
        if k[i][i] > k[best][best] {
            best = i;
        }
    }
    let (w, x, y, z) = (vec[0][best], vec[1][best], vec[2][best], vec[3][best]);
    let r = [
        [w * w + x * x - y * y - z * z, 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
        [2.0 * (x * y + w * z), w * w - x * x + y * y - z * z, 2.0 * (y * z - w * x)],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), w * w - x * x - y * y + z * z],
    ];
    let mut sum = 0.0f64;
    let mut mx = 0.0f64;
    for &v in report {
        let a: [f64; 3] = std::array::from_fn(|i| rest[v as usize][i] as f64 - cr[i]);
        let mut d2 = 0.0;
        for i in 0..3 {
            let p = r[i][0] * a[0] + r[i][1] * a[1] + r[i][2] * a[2] + cn[i];
            d2 += (p - now[v as usize][i] as f64).powi(2);
        }
        sum += d2;
        mx = mx.max(d2.sqrt());
    }
    (((sum / report.len().max(1) as f64).sqrt()) as f32, mx as f32)
}

/// Dihedral angle (radians, 0 = flat) at the edge `a`-`b` between the
/// triangles with apexes `c` and `d`.
fn hinge_angle(x: &[Point3], a: u32, b: u32, c: u32, d: u32) -> f32 {
    let p = |v: u32| x[v as usize];
    let e = sub(p(b), p(a));
    let n1 = normalize(cross(e, sub(p(c), p(a))));
    let n2 = normalize(cross(sub(p(d), p(a)), e));
    let s = dot(cross(n1, n2), normalize(e));
    libm::atan2f(s, dot(n1, n2))
}

/// How far creases have opened or closed: for each `(a, b, c, d)` (edge
/// `a`-`b`, apexes `c` and `d` of the two faces beside it), the dihedral
/// angle now minus at rest (radians). Returns the mean and the largest
/// |change|, and the mean rest angle.
///
/// # Panics
///
/// If `rest` and `now` differ in length, or a hinge's vertex is out of
/// range.
pub fn crease_angles(rest: &[Point3], now: &[Point3], hinges: &[[u32; 4]]) -> (f32, f32, f32) {
    same_len("crease_angles", rest, now);
    let (mut sum, mut mx, mut r0) = (0.0f32, 0.0f32, 0.0f32);
    for h in hinges {
        let a0 = hinge_angle(rest, h[0], h[1], h[2], h[3]);
        let a1 = hinge_angle(now, h[0], h[1], h[2], h[3]);
        let d = (a1 - a0).abs();
        sum += d;
        mx = mx.max(d);
        r0 += a0.abs();
    }
    let n = hinges.len().max(1) as f32;
    (sum / n, mx, r0 / n)
}

fn same_len(f: &str, rest: &[Point3], now: &[Point3]) {
    assert_eq!(rest.len(), now.len(), "{f}: rest and now differ in length");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(n: usize, f: impl Fn(f32, f32) -> f32) -> (Mesh, Vec<Point3>) {
        let mut v = Vec::new();
        for j in 0..=n {
            for i in 0..=n {
                let (x, y) = (i as f32 / n as f32 * 0.1, j as f32 / n as f32 * 0.1);
                v.push([x, y, f(x, y)]);
            }
        }
        let mut fc = Vec::new();
        let w = (n + 1) as u32;
        for j in 0..n as u32 {
            for i in 0..n as u32 {
                fc.push(vec![j * w + i, j * w + i + 1, (j + 1) * w + i + 1, (j + 1) * w + i]);
            }
        }
        let m = Mesh::from_polygons(&v, &fc).unwrap();
        (m, v)
    }

    #[test]
    fn ripples_score_ripples_not_sags_or_motion() {
        let n = 20;
        let (m, rest) = grid(n, |_, _| 0.0);
        // A smooth sag (one bump over the whole sheet), a rigid turn, and a
        // ripple 1 mm high with a 2.5 cm wavelength.
        let (_, sag) = grid(n, |x, _| -5.0 * (x - 0.05) * (x - 0.05));
        let turned: Vec<Point3> = rest.iter().map(|p| [p[0] * 0.8 - p[2] * 0.6, p[1], p[0] * 0.6 + p[2] * 0.8 + 0.3]).collect();
        let (_, rip) = grid(n, |x, _| 0.001 * (x * 2.0 * std::f32::consts::PI / 0.025).sin());
        let inner: Vec<u32> = (0..rest.len() as u32)
            .filter(|&v| {
                let (i, j) = (v as usize % (n + 1), v as usize / (n + 1));
                (3..=n - 3).contains(&i) && (3..=n - 3).contains(&j)
            })
            .collect();
        let lines: Vec<VertexLine> =
            (2..n as u32 - 1).map(|j| VertexLine { verts: (0..=n as u32).map(|i| j * (n as u32 + 1) + i).collect(), closed: false }).collect();
        let sc = |now: &[Point3]| ripple_report(&m, &rest, now, &inner, &lines);
        let (a, b, c) = (sc(&sag), sc(&turned), sc(&rip));
        assert_eq!(a.sign_changes, 0, "{a:?}");
        assert_eq!(b.sign_changes, 0, "{b:?}");
        assert!(a.residual_max < 2e-4 && b.residual_max < 1e-5, "{a:?} {b:?}");
        assert!(c.sign_changes >= 3 * lines.len(), "{c:?}");
        assert!(c.residual_max > 5e-4, "{c:?}");
        let all: Vec<u32> = (0..rest.len() as u32).collect();
        // A planar fit set is fine (Horn's method needs no spread out of
        // the plane).
        let (rms, mx) = rigid_deviation(&rest, &turned, &all, &all);
        assert!(rms < 1e-5 && mx < 1e-5, "{rms} {mx}");
        let (_, mx) = rigid_deviation(&sag, &sag, &all, &all);
        assert!(mx < 1e-6);
        // No spread: translation only, no half turn.
        let one = [0u32];
        let shifted: Vec<Point3> = rest.iter().map(|p| [p[0] + 0.01, p[1], p[2]]).collect();
        let (_, mx) = rigid_deviation(&rest, &shifted, &one, &all);
        assert!(mx < 1e-6, "{mx}");
        let (_, mx) = rigid_deviation(&rest, &shifted, &[], &all);
        assert!(mx < 0.02, "{mx}");
    }

    #[test]
    fn rigid_deviation_ignores_rigid_motion() {
        let (_, rest) = grid(6, |x, y| 3.0 * x * y + x * x);
        let moved: Vec<Point3> = rest.iter().map(|p| [p[0] * 0.8 - p[2] * 0.6 + 1.0, p[1], p[0] * 0.6 + p[2] * 0.8]).collect();
        let all: Vec<u32> = (0..rest.len() as u32).collect();
        let (rms, mx) = rigid_deviation(&rest, &moved, &all, &all);
        assert!(rms < 1e-5 && mx < 1e-5, "{rms} {mx}");
    }
}
