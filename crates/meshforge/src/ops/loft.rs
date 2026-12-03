//! Loft: skins a series of closed 2D cross-sections placed in 3D.
//!
//! Each section is a polygon of `[x, z]` points in its own plane (local
//! `y = 0`), mapped to 3D by a linear part (scale, rotation) and a
//! translation. Sections with fewer points are resampled to the largest count
//! by splitting their longest edges, so corners stay sharp (a diamond blade
//! stays a diamond). Point 0 of each section joins point 0 of the next; every
//! section is wound the same way first, so a section listed clockwise does
//! not twist the skin inside out.
//!
//! Faces point outwards (checked by the enclosed volume), tagged `side`,
//! `cap_start`, `cap_end` (see [`super::shape_tags`]), in that id order.
//! Corner `uv0`: sides `u` around, `v` along the loft; caps the section's
//! bounding square.

use super::revolve::{ShapeError, ShapeOutput, MAX_COORD};
use super::shape_tags::write_face_tags;
use crate::attr::{AttrDomain, AttrKind, UV0};
use crate::math::Point3;
use crate::mesh::Mesh;

/// Most points per section, and most sections.
pub const MAX_LOFT_POINTS: usize = 4096;

/// One cross-section of a [`loft`].
#[derive(Clone, Debug, PartialEq)]
pub struct LoftSection {
    /// Closed polygon in the section plane, `[x, z]`.
    pub points: Vec<[f32; 2]>,
    /// Linear map (row-major) applied to `(x, 0, z)`: rotation x scale.
    pub linear: [[f32; 3]; 3],
    /// Translation applied after `linear`.
    pub translate: [f32; 3],
}

impl LoftSection {
    /// A section at height `y`, scaled by `scale` in its plane.
    pub fn at_height(points: Vec<[f32; 2]>, y: f32, scale: f32) -> Self {
        LoftSection {
            points,
            linear: [[scale, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, scale]],
            translate: [0.0, y, 0.0],
        }
    }
}

/// Options for [`loft`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoftOptions {
    /// Close both ends with flat polygons (default true).
    pub caps: bool,
}

impl Default for LoftOptions {
    fn default() -> Self {
        LoftOptions { caps: true }
    }
}

/// Faces [`loft`] would make for sections with these point counts, without
/// building anything (`None` when the counts are invalid).
pub fn predict_loft_faces(counts: &[usize], opts: LoftOptions) -> Option<u64> {
    if counts.len() < 2 || counts.iter().any(|&c| c < 3) {
        return None;
    }
    let n = *counts.iter().max()? as u64;
    Some(
        n.saturating_mul(counts.len() as u64 - 1)
            .saturating_add(if opts.caps { 2 } else { 0 }),
    )
}

fn area2(p: &[[f32; 2]]) -> f64 {
    let n = p.len();
    (0..n)
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % n]);
            f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1])
        })
        .sum::<f64>()
}

/// Inserts points along the longest edges until `p` has `n` points
/// (original points kept, in order).
fn resample(p: &[[f32; 2]], n: usize) -> Vec<[f32; 2]> {
    let m = p.len();
    if m >= n {
        return p.to_vec();
    }
    let len: Vec<f64> = (0..m)
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % m]);
            f64::from(b[0] - a[0]).hypot(f64::from(b[1] - a[1]))
        })
        .collect();
    let total: f64 = len.iter().sum();
    let extra = n - m;
    let share: Vec<f64> = len.iter().map(|l| extra as f64 * l / total).collect();
    let mut k: Vec<usize> = share.iter().map(|s| s.floor() as usize).collect();
    let mut left = extra - k.iter().sum::<usize>();
    let mut order: Vec<usize> = (0..m).collect();
    order.sort_by(|&a, &b| {
        let (fa, fb) = (share[a] - share[a].floor(), share[b] - share[b].floor());
        fb.partial_cmp(&fa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.cmp(&b))
    });
    for &i in order.iter().cycle() {
        if left == 0 {
            break;
        }
        k[i] += 1;
        left -= 1;
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..m {
        let (a, b) = (p[i], p[(i + 1) % m]);
        out.push(a);
        for j in 1..=k[i] {
            let t = j as f32 / (k[i] + 1) as f32;
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        }
    }
    out
}

fn det3(m: &[[f32; 3]; 3]) -> f64 {
    let m = m.map(|r| r.map(f64::from));
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

fn validate(k: usize, s: &LoftSection) -> Result<Vec<[f32; 2]>, ShapeError> {
    let f = format!("sections[{k}].points");
    let n = s.points.len();
    if !(3..=MAX_LOFT_POINTS).contains(&n) {
        return Err(ShapeError::new(
            f,
            format!("has {n} points"),
            format!("3..={MAX_LOFT_POINTS} [x, z] points of a closed outline"),
            "give a closed outline, e.g. a square [[-0.5,-0.5],[0.5,-0.5],[0.5,0.5],[-0.5,0.5]]; the last point joins the first by itself",
        ));
    }
    let mut scale = 0.0f32;
    for (i, p) in s.points.iter().enumerate() {
        if !(p[0].is_finite() && p[1].is_finite()) {
            return Err(ShapeError::new(
                format!("{f}[{i}]"),
                "is not finite",
                "finite [x, z]",
                "use plain numbers",
            ));
        }
        scale = scale.max(p[0].abs()).max(p[1].abs());
    }
    if scale > MAX_COORD {
        return Err(ShapeError::new(
            f,
            format!("has a point {scale} from the centre"),
            format!("|x|, |z| <= {MAX_COORD}"),
            "model in metres near the origin; move it afterwards with transform",
        ));
    }
    let eps = scale * 1e-6;
    for i in 0..n {
        let (a, b) = (s.points[i], s.points[(i + 1) % n]);
        if (a[0] - b[0]).abs() <= eps && (a[1] - b[1]).abs() <= eps {
            return Err(ShapeError::new(
                format!("{f}[{}]", (i + 1) % n),
                format!("repeats point {i}"),
                "consecutive points differ",
                if i + 1 == n {
                    "the outline closes by itself: drop the repeated last point"
                } else {
                    "remove the duplicate point"
                },
            ));
        }
    }
    let a = area2(&s.points);
    if a.abs() <= f64::from(scale) * f64::from(scale) * 1e-9 {
        return Err(ShapeError::new(
            f,
            "has no area (the points lie on a line)",
            "a closed outline with area",
            "spread the points around the centre, e.g. a thin blade [[-0.05,0],[0,-0.01],[0.05,0],[0,0.01]]",
        ));
    }
    let ok = s
        .linear
        .iter()
        .flatten()
        .chain(&s.translate)
        .all(|x| x.is_finite() && x.abs() <= MAX_COORD)
        && det3(&s.linear).abs() > 1e-18;
    if !ok {
        return Err(ShapeError::new(
            format!("sections[{k}]"),
            "has a degenerate or non-finite transform",
            "finite offset and rotation, scale != 0",
            "a scale of 0 collapses the section; to taper to a point use a small scale such as 0.01",
        ));
    }
    let mut p = s.points.clone();
    if a < 0.0 {
        p[1..].reverse();
    }
    Ok(p)
}

fn newell(p: &[Point3]) -> [f64; 3] {
    let mut nrm = [0.0f64; 3];
    for i in 0..p.len() {
        let (a, b) = (p[i].map(f64::from), p[(i + 1) % p.len()].map(f64::from));
        nrm[0] += (a[1] - b[1]) * (a[2] + b[2]);
        nrm[1] += (a[2] - b[2]) * (a[0] + b[0]);
        nrm[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    nrm
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A mirrored section (negative scale, a half-turn tilt) flips its winding
/// in 3D even though its 2D outline was normalised, which would twist the
/// skin into a bow tie. Reverse such sections (keeping point 0) so each
/// section's Newell normal agrees with its predecessor's (after that one's
/// fix). Neighbours, not the direction of travel, are the reference: a path
/// that folds back (y going up, then down) keeps its sections as they are,
/// where a travel test would flip the returning half into a bow tie.
fn orient_sections(pos: &mut [Point3], polys: &mut [Vec<[f32; 2]>], n: usize) {
    let mut prev = newell(&pos[..n]);
    for k in 1..polys.len() {
        let nk = newell(&pos[k * n..(k + 1) * n]);
        if dot3(nk, prev) < 0.0 {
            pos[k * n + 1..(k + 1) * n].reverse();
            polys[k][1..].reverse();
            prev = nk.map(|x| -x);
        } else {
            prev = nk;
        }
    }
}

/// Skins `sections` (at least 2). See the module docs.
pub fn loft(sections: &[LoftSection], opts: LoftOptions) -> Result<ShapeOutput, ShapeError> {
    let ns = sections.len();
    if !(2..=MAX_LOFT_POINTS).contains(&ns) {
        return Err(ShapeError::new(
            "sections",
            format!("has {ns} sections"),
            format!("2..={MAX_LOFT_POINTS}"),
            "give at least a start and an end section, e.g. [{\"points\":[...],\"y\":0},{\"y\":1,\"scale\":0.5}]",
        ));
    }
    let polys: Vec<Vec<[f32; 2]>> = sections
        .iter()
        .enumerate()
        .map(|(k, s)| validate(k, s))
        .collect::<Result<_, _>>()?;
    let n = polys.iter().map(Vec::len).max().unwrap_or(3);
    let mut polys: Vec<Vec<[f32; 2]>> = polys.iter().map(|p| resample(p, n)).collect();
    let mut pos: Vec<Point3> = Vec::with_capacity(ns * n);
    for (s, p) in sections.iter().zip(&polys) {
        let m = &s.linear;
        for q in p {
            let l = [q[0], 0.0, q[1]];
            pos.push(std::array::from_fn(|i| {
                m[i][0] * l[0] + m[i][1] * l[1] + m[i][2] * l[2] + s.translate[i]
            }));
        }
    }
    if pos.iter().flatten().any(|x| !x.is_finite()) {
        return Err(ShapeError::new(
            "sections",
            "produce non-finite positions",
            "moderate offsets and scales",
            "use smaller values",
        ));
    }
    if pos.iter().flatten().any(|x| x.abs() > MAX_COORD) {
        return Err(ShapeError::new(
            "sections",
            "place points too far from the origin",
            format!("positions within {MAX_COORD}"),
            "use smaller offsets and scales",
        ));
    }
    orient_sections(&mut pos, &mut polys, n);
    let at = |k: usize, j: usize| k * n + j % n;
    // Distance between neighbouring sections (mean over points).
    let mut dist = vec![0.0f32; ns];
    let mut ext = 0.0f32;
    for p in &pos {
        ext = ext.max(p[0].abs()).max(p[1].abs()).max(p[2].abs());
    }
    for k in 1..ns {
        let d: f32 = (0..n)
            .map(|j| {
                let (a, b) = (pos[at(k - 1, j)], pos[at(k, j)]);
                ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt()
            })
            .sum::<f32>()
            / n as f32;
        if d <= ext * 1e-6 {
            return Err(ShapeError::new(
                format!("sections[{k}]"),
                format!("is at the same place as section {}", k - 1),
                "each section moved from the previous one",
                "give each section its own y (or offset)",
            ));
        }
        dist[k] = dist[k - 1] + d;
    }
    let total = dist[ns - 1].max(f32::MIN_POSITIVE);

    let mut faces: Vec<Vec<u32>> = Vec::new();
    let mut uvs: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut tags: Vec<&'static str> = Vec::new();
    for k in 0..ns - 1 {
        let (v0, v1) = (1.0 - dist[k] / total, 1.0 - dist[k + 1] / total);
        for j in 0..n {
            let (u0, u1) = (j as f32 / n as f32, (j + 1) as f32 / n as f32);
            faces.push(
                [at(k, j), at(k, j + 1), at(k + 1, j + 1), at(k + 1, j)]
                    .map(|x| x as u32)
                    .to_vec(),
            );
            uvs.push(vec![[u0, v0], [u1, v0], [u1, v1], [u0, v1]]);
            tags.push("side");
        }
    }
    let cap_uv = |p: &[[f32; 2]]| -> Vec<[f32; 2]> {
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for q in p {
            for i in 0..2 {
                lo[i] = lo[i].min(q[i]);
                hi[i] = hi[i].max(q[i]);
            }
        }
        let s = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(f32::MIN_POSITIVE);
        p.iter()
            .map(|q| [(q[0] - lo[0]) / s, 1.0 - (q[1] - lo[1]) / s])
            .collect()
    };
    let caps = [
        ((0..n).rev().map(|j| at(0, j)).collect::<Vec<_>>(), {
            let mut u = cap_uv(&polys[0]);
            u.reverse();
            u
        }),
        (
            (0..n).map(|j| at(ns - 1, j)).collect::<Vec<_>>(),
            cap_uv(&polys[ns - 1]),
        ),
    ];
    // Enclosed volume of the capped skin decides the winding.
    let vol = |f: &[usize]| -> f64 {
        let p = |i: usize| pos[f[i]].map(f64::from);
        (1..f.len() - 1)
            .map(|i| {
                let (a, b, c) = (p(0), p(i), p(i + 1));
                a[0] * (b[1] * c[2] - b[2] * c[1])
                    + a[1] * (b[2] * c[0] - b[0] * c[2])
                    + a[2] * (b[0] * c[1] - b[1] * c[0])
            })
            .sum::<f64>()
    };
    let mut v: f64 = faces
        .iter()
        .map(|f| vol(&f.iter().map(|&x| x as usize).collect::<Vec<_>>()))
        .sum();
    v += caps.iter().map(|(f, _)| vol(f)).sum::<f64>();
    let e = f64::from(ext.max(f32::MIN_POSITIVE));
    if v.abs() <= e * e * e * 1e-9 {
        return Err(ShapeError::new(
            "sections",
            "enclose no volume (they lie in one plane or fold onto each other)",
            "sections spread along a path",
            "give each section a different y, or an offset along its normal",
        ));
    }
    if opts.caps {
        for (tag, (f, u)) in ["cap_start", "cap_end"].into_iter().zip(caps) {
            faces.push(f.into_iter().map(|x| x as u32).collect());
            uvs.push(u);
            tags.push(tag);
        }
    }
    if v < 0.0 {
        for (f, u) in faces.iter_mut().zip(uvs.iter_mut()) {
            f.reverse();
            u.reverse();
        }
    }
    let mut mesh = Mesh::from_polygons(&pos, &faces).map_err(|e| {
        ShapeError::new(
            "sections",
            format!("built an invalid mesh: {e}"),
            "simple outlines",
            "check for repeated points",
        )
    })?;
    let order: Vec<usize> = mesh
        .faces()
        .flat_map(|f| mesh.face_halfedges(f).map(|h| h.index()))
        .collect();
    let flat: Vec<[f32; 2]> = uvs.into_iter().flatten().collect();
    let uv = mesh
        .add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2)
        .as_vec2_mut()
        .expect("vec2");
    for (k, &h) in order.iter().enumerate() {
        uv[h] = flat[k];
    }
    let tags = write_face_tags(&mut mesh, &tags);
    Ok(ShapeOutput {
        mesh,
        tags,
        warnings: Vec::new(),
        closed: opts.caps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(s: f32) -> Vec<[f32; 2]> {
        vec![[-s, -s], [s, -s], [s, s], [-s, s]]
    }

    fn closed_manifold(m: &Mesh) -> bool {
        m.validate().is_ok() && m.edges().all(|e| !m.is_boundary_edge(e))
    }

    fn volume(m: &Mesh) -> f64 {
        m.faces()
            .map(|f| {
                let v: Vec<[f64; 3]> = m
                    .face_vertices(f)
                    .map(|x| m.position(x).map(f64::from))
                    .collect();
                (1..v.len() - 1)
                    .map(|i| {
                        let (a, b, c) = (v[0], v[i], v[i + 1]);
                        a[0] * (b[1] * c[2] - b[2] * c[1])
                            + a[1] * (b[2] * c[0] - b[0] * c[2])
                            + a[2] * (b[0] * c[1] - b[1] * c[0])
                    })
                    .sum::<f64>()
                    / 6.0
            })
            .sum()
    }

    #[test]
    fn box_loft_is_a_closed_outward_solid() {
        let o = loft(
            &[
                LoftSection::at_height(square(0.5), 0.0, 1.0),
                LoftSection::at_height(square(0.5), 1.0, 1.0),
            ],
            LoftOptions::default(),
        )
        .unwrap();
        assert!(o.closed && closed_manifold(&o.mesh));
        assert!((volume(&o.mesh) - 1.0).abs() < 1e-5);
        assert_eq!(o.mesh.num_faces(), 6);
        assert_eq!(predict_loft_faces(&[4, 4], LoftOptions::default()), Some(6));
        let t: Vec<_> = o.tags.iter().map(|r| (r.tag, r.first, r.last)).collect();
        assert_eq!(t, [("side", 0, 3), ("cap_start", 4, 4), ("cap_end", 5, 5)]);
    }

    #[test]
    fn downward_clockwise_and_resampled_still_outward() {
        let mut cw = square(0.5);
        cw.reverse();
        let diamond = vec![[-0.3, 0.0], [0.0, -0.05], [0.3, 0.0], [0.0, 0.05]];
        let tri = vec![[-0.1, 0.0], [0.1, 0.0], [0.0, 0.02]];
        let o = loft(
            &[
                LoftSection::at_height(cw, 2.0, 1.0),
                LoftSection::at_height(diamond, 1.0, 1.0),
                LoftSection::at_height(tri, 0.0, 1.0),
            ],
            LoftOptions::default(),
        )
        .unwrap();
        assert!(closed_manifold(&o.mesh));
        assert!(volume(&o.mesh) > 0.0);
        assert_eq!(o.mesh.num_faces(), 2 * 4 + 2);
    }

    #[test]
    fn open_loft_and_errors() {
        let o = loft(
            &[
                LoftSection::at_height(square(0.5), 0.0, 1.0),
                LoftSection::at_height(square(0.5), 1.0, 0.5),
            ],
            LoftOptions { caps: false },
        )
        .unwrap();
        assert!(!o.closed && o.mesh.validate().is_ok());
        assert_eq!(o.mesh.num_faces(), 4);
        let e = loft(
            &[LoftSection::at_height(square(0.5), 0.0, 1.0)],
            LoftOptions::default(),
        )
        .unwrap_err();
        assert_eq!(e.field, "sections");
        let e = loft(
            &[
                LoftSection::at_height(square(0.5), 0.0, 1.0),
                LoftSection::at_height(square(0.5), 0.0, 1.0),
            ],
            LoftOptions::default(),
        )
        .unwrap_err();
        assert_eq!(e.field, "sections[1]");
        let e = loft(
            &[
                LoftSection::at_height(vec![[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]], 0.0, 1.0),
                LoftSection::at_height(square(0.5), 1.0, 1.0),
            ],
            LoftOptions::default(),
        )
        .unwrap_err();
        assert_eq!(e.field, "sections[0].points");
        let e = loft(
            &[
                LoftSection::at_height(square(0.5), 0.0, 1.0),
                LoftSection::at_height(square(0.5), 1.0, 0.0),
            ],
            LoftOptions::default(),
        )
        .unwrap_err();
        assert_eq!(e.field, "sections[1]");
        assert!(!e.hint.is_empty());
    }

    #[test]
    fn resample_keeps_corners() {
        let r = resample(&[[0.0, 0.0], [2.0, 0.0], [0.0, 1.0]], 7);
        assert_eq!(r.len(), 7);
        for p in [[0.0, 0.0], [2.0, 0.0], [0.0, 1.0]] {
            assert!(r.contains(&p));
        }
    }

    #[test]
    fn random_lofts_are_closed_manifolds() {
        let mut seed = 0x9e37_79b9_u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32) / (u32::MAX as f32)
        };
        for case in 0..200 {
            let ns = 2 + (rnd() * 5.0) as usize;
            let secs: Vec<LoftSection> = (0..ns)
                .map(|k| {
                    let n = 3 + (rnd() * 9.0) as usize;
                    // Star-shaped outline: angles increase, random radii.
                    let pts: Vec<[f32; 2]> = (0..n)
                        .map(|i| {
                            let a = std::f32::consts::TAU * (i as f32 + 0.5 * rnd()) / n as f32;
                            let r = 0.2 + rnd();
                            [r * a.cos(), r * a.sin()]
                        })
                        .collect();
                    let mut s = LoftSection::at_height(pts, k as f32 * (0.2 + rnd()), 0.5 + rnd());
                    s.translate[0] = rnd() * 0.3;
                    s
                })
                .collect();
            let counts: Vec<usize> = secs.iter().map(|s| s.points.len()).collect();
            let o = loft(&secs, LoftOptions::default()).unwrap();
            assert!(closed_manifold(&o.mesh), "case {case}");
            assert!(volume(&o.mesh) > 0.0, "case {case}");
            assert_eq!(
                predict_loft_faces(&counts, LoftOptions::default()),
                Some(o.mesh.num_faces() as u64)
            );
        }
    }

    #[test]
    fn mirrored_and_flipped_sections_do_not_bow_tie() {
        let mut seed = 0x1234_5679_u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32) / (u32::MAX as f32)
        };
        for case in 0..200 {
            // Outlines symmetric in z, so a z mirror (scale [s,-s]) or a
            // half turn about X gives the same shape with flipped winding.
            let n = 3 + (rnd() * 9.0) as usize;
            let ns = 2 + (rnd() * 4.0) as usize;
            let secs: Vec<LoftSection> = (0..ns)
                .map(|k| {
                    let r = 0.3 + rnd();
                    let pts: Vec<[f32; 2]> = (0..n)
                        .map(|i| {
                            let a = std::f32::consts::TAU * i as f32 / n as f32;
                            [r * a.cos(), r * a.sin()]
                        })
                        .collect();
                    LoftSection::at_height(pts, k as f32 * (0.3 + rnd()), 1.0)
                })
                .collect();
            let plain = loft(&secs, LoftOptions::default()).unwrap();
            let v0 = volume(&plain.mesh);
            let mut flipped = secs.clone();
            for (k, s) in flipped.iter_mut().enumerate() {
                match (k + case) % 3 {
                    0 => s.linear[2][2] = -1.0,
                    1 => {
                        // rotate_deg [180,0,0]: y -> -y, z -> -z.
                        s.linear[1][1] = -1.0;
                        s.linear[2][2] = -1.0;
                    }
                    _ => {}
                }
            }
            let o = loft(&flipped, LoftOptions::default()).unwrap();
            assert!(closed_manifold(&o.mesh), "case {case}");
            let v = volume(&o.mesh);
            assert!(
                (v - v0).abs() <= 1e-4 * v0.abs().max(1e-3),
                "case {case}: {v} vs {v0}"
            );
        }
    }

    #[test]
    fn rotated_sections_tilt_and_stay_outward() {
        // Sections tilted around Z along a bend, one listed clockwise.
        let sq = square(0.2);
        let secs: Vec<LoftSection> = (0..5)
            .map(|k| {
                let a = (k as f32 * 20.0).to_radians();
                let (sn, cs) = a.sin_cos();
                let mut p = sq.clone();
                if k == 2 {
                    p.reverse();
                }
                LoftSection {
                    points: p,
                    linear: [[cs, -sn, 0.0], [sn, cs, 0.0], [0.0, 0.0, 1.0]],
                    translate: [1.0 - cs, sn, 0.0],
                }
            })
            .collect();
        let o = loft(&secs, LoftOptions::default()).unwrap();
        assert!(closed_manifold(&o.mesh));
        assert!(volume(&o.mesh) > 0.0);
    }
}
