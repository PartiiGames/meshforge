//! Open-mouth corner metrics: how round the lip corners are in a posed
//! face, measured the same way on any build (see
//! `docs/face-corner-target.md`).
//!
//! The target: in an open pose each lip edge leaves the commissure with a
//! vertical tangent and follows a quarter ellipse, instead of the two lips
//! meeting in a pinched V. [`corner_metrics`] reports, per corner, the
//! opening angle (pinched V small, round U towards 180 degrees), the
//! deviation from the quarter ellipse, and the mesh quality of the corner
//! patch in the pose.

use super::Mouth;

/// Settings for [`corner_metrics`] (fractions of the mouth width).
#[derive(Clone, Copy, Debug)]
pub struct CornerTarget {
    /// Opening angle samples: lip-line vertices whose rest distance from
    /// the corner is in `[open_min, open_max]` (defaults 0.04, 0.15).
    pub open_min: f32,
    /// See `open_min`.
    pub open_max: f32,
    /// Horizontal reach of the target quarter ellipse (default 0.12).
    pub arc: f32,
    /// Lip-line vertices: within this distance of a contact vertex at rest
    /// (default 0.08).
    pub line: f32,
    /// Corner patch for the quality numbers: triangles with every vertex
    /// within this rest distance of a corner (default 0.25).
    pub patch: f32,
}

impl Default for CornerTarget {
    fn default() -> Self {
        CornerTarget { open_min: 0.04, open_max: 0.15, arc: 0.12, line: 0.08, patch: 0.25 }
    }
}

/// [`corner_metrics`] result. Per-corner arrays are `[left, right]`
/// (character's left first, as [`Mouth::corners`]).
#[derive(Clone, Debug, PartialEq)]
pub struct CornerMetrics {
    /// Upper plus lower arm angle at each corner (degrees), from the mean
    /// angle of the sampled lip-line vertices above and below the corner's
    /// inward axis in the face plane. NaN when a lip has no samples.
    pub opening_deg: [f32; 2],
    /// RMS deviation of the lip line from the target quarter ellipse,
    /// over the half-height `b` (0 = on target; a straight V is about
    /// 0.3-0.4). NaN when the arc height cannot be measured.
    pub ellipse_err: [f32; 2],
    /// Posed corner positions.
    pub corner_pos: [[f32; 3]; 2],
    /// Smallest triangle angle in the corner patch, posed (degrees).
    pub min_angle_deg: f32,
    /// Corner patch triangles whose normal turns over (posed vs rest).
    pub flips: usize,
    /// Corner patch triangle count.
    pub patch_triangles: usize,
}

/// Measures the open-mouth corners of `posed` (same vertex order as
/// `rest`). `mouth` comes from [`super::detect_mouth`] on the rest mesh.
/// Deterministic.
pub fn corner_metrics(
    rest: &[[f32; 3]],
    triangles: &[[u32; 3]],
    posed: &[[f32; 3]],
    mouth: &Mouth,
    t: &CornerTarget,
) -> CornerMetrics {
    let w = mouth.width;
    let lat = sub(mouth.corner_pos[0], mouth.corner_pos[1]);
    let up = norm(cross(mouth.forward, lat));
    let near_line = |p: [f32; 3]| mouth.contact_pos.iter().any(|&c| len(sub(p, c)) < t.line * w);
    let mut opening = [f32::NAN; 2];
    let mut ell = [f32::NAN; 2];
    let mut cpos = [[0f32; 3]; 2];
    for (ci, &cp) in mouth.corner_pos.iter().enumerate() {
        let c = mouth.corners[ci] as usize;
        let mut inw = sub(mouth.corner_pos[1 - ci], cp);
        inw = norm(sub(inw, scale(up, dot(inw, up))));
        let cd = posed[c];
        cpos[ci] = cd;
        let (mut su, mut nu, mut sl, mut nl) = (0f32, 0usize, 0f32, 0usize);
        // (x, |y|, upper?) of every lip-line vertex inward of the corner.
        let mut arm: Vec<(f32, f32, bool)> = Vec::new();
        for (i, &p) in rest.iter().enumerate() {
            let dr = len(sub(p, cp));
            if dr == 0.0 || dr > 0.3 * w || !near_line(p) {
                continue;
            }
            let r = sub(posed[i], cd);
            let (x, y) = (dot(r, inw), dot(r, up));
            if x <= 0.02 * w {
                continue;
            }
            // Which lip: the side the pose moves it to, relative to the corner.
            let upper = dot(sub(sub(posed[i], p), sub(cd, rest[c])), up) >= 0.0;
            arm.push((x, y.abs(), upper));
            if dr >= t.open_min * w && dr <= t.open_max * w {
                let phi = y.abs().atan2(x).to_degrees();
                if y >= 0.0 {
                    su += phi;
                    nu += 1;
                } else {
                    sl += phi;
                    nl += 1;
                }
            }
        }
        if nu > 0 && nl > 0 {
            opening[ci] = su / nu as f32 + sl / nl as f32;
        }
        let a = t.arc * w;
        let mut errs = Vec::new();
        for lip in [true, false] {
            let ends: Vec<f32> =
                arm.iter().filter(|q| q.2 == lip && q.0 > 0.8 * a && q.0 < 1.25 * a).map(|q| q.1).collect();
            if ends.is_empty() {
                continue;
            }
            let b = ends.iter().sum::<f32>() / ends.len() as f32;
            if b <= 0.0 {
                continue;
            }
            let (mut s, mut n) = (0f32, 0usize);
            for q in arm.iter().filter(|q| q.2 == lip && q.0 < a) {
                let u = 1.0 - q.0 / a;
                let yt = b * (1.0 - u * u).max(0.0).sqrt();
                s += ((q.1 - yt) / b).powi(2);
                n += 1;
            }
            if n > 0 {
                errs.push((s / n as f32).sqrt());
            }
        }
        if !errs.is_empty() {
            ell[ci] = errs.iter().sum::<f32>() / errs.len() as f32;
        }
    }
    let mut min_ang = f32::INFINITY;
    let mut flips = 0;
    let mut np = 0;
    for tri in triangles {
        let near = mouth
            .corner_pos
            .iter()
            .any(|&c| tri.iter().all(|&i| len(sub(rest[i as usize], c)) < t.patch * w));
        if !near {
            continue;
        }
        np += 1;
        let [a, b, c] = tri.map(|i| posed[i as usize]);
        for (p, q, r) in [(a, b, c), (b, c, a), (c, a, b)] {
            let (u, v) = (sub(q, p), sub(r, p));
            let den = len(u) * len(v);
            if den > 0.0 {
                min_ang = min_ang.min((dot(u, v) / den).clamp(-1.0, 1.0).acos().to_degrees());
            } else {
                min_ang = 0.0;
            }
        }
        let [ra, rb, rc] = tri.map(|i| rest[i as usize]);
        if dot(cross(sub(rb, ra), sub(rc, ra)), cross(sub(b, a), sub(c, a))) < 0.0 {
            flips += 1;
        }
    }
    CornerMetrics {
        opening_deg: opening,
        ellipse_err: ell,
        corner_pos: cpos,
        min_angle_deg: if np == 0 { f32::NAN } else { min_ang },
        flips,
        patch_triangles: np,
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}
fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = len(a).max(1e-12);
    scale(a, 1.0 / l)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two lip lines from corner 0 (x = 0) to corner 1 (x = w), touching
    /// at rest; posed with `f(x)` as each lip's height near corner 0.
    fn mouth_and_pose(f: impl Fn(f32) -> f32) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Mouth) {
        let w = 0.05f32;
        let n = 101;
        let mut rest = vec![[0.0, 0.0, 0.0], [w, 0.0, 0.0]];
        let mut posed = rest.clone();
        for lip in [1.0f32, -1.0] {
            for i in 1..n - 1 {
                let x = w * i as f32 / (n - 1) as f32;
                rest.push([x, 0.0, 0.0]);
                let h = f(x.min(w - x));
                posed.push([x, lip * h, 0.0]);
            }
        }
        let contact: Vec<u32> = (0..rest.len() as u32).collect();
        let m = Mouth {
            contact_pos: rest.clone(),
            contact,
            corners: [0, 1],
            corner_pos: [rest[0], rest[1]],
            width: w,
            center: [w / 2.0, 0.0, 0.0],
            forward: [0.0, 0.0, 1.0],
        };
        (rest, posed, m)
    }

    #[test]
    fn round_corner_scores_better_than_a_v() {
        let w = 0.05f32;
        let a = 0.12 * w;
        let b = 0.01f32;
        let (r, pv, m) = mouth_and_pose(|x| b * (x / a).min(1.5));
        let v = corner_metrics(&r, &[], &pv, &m, &CornerTarget::default());
        let (r, pr, m) = mouth_and_pose(|x| {
            let u = 1.0 - (x / a).min(1.0);
            b * (1.0 - u * u).sqrt() * if x > a { (x / a).min(1.5) } else { 1.0 }
        });
        let o = corner_metrics(&r, &[], &pr, &m, &CornerTarget::default());
        for c in 0..2 {
            assert!(o.opening_deg[c] > v.opening_deg[c] + 10.0, "{o:?} vs {v:?}");
            assert!(o.ellipse_err[c] < 0.1 && v.ellipse_err[c] > 0.25, "{o:?} vs {v:?}");
        }
        assert_eq!(o.flips, 0);
    }
}
