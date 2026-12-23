//! Lattice deform: free-form deformation by a regular grid of control
//! points (Sederberg & Parry, "Free-form deformation of solid geometric
//! models", SIGGRAPH 1986), as Blender's Lattice modifier behaves.
//!
//! The lattice spans `bounds_min..bounds_max` (default: the stage input's
//! bounding box) with `resolution = [u, v, w]` points per axis; point
//! `[i, j, k]` rests at `min + (max - min) * [i/(u-1), j/(v-1), k/(w-1)]`.
//! A vertex's lattice coordinate along an axis is
//! `t = (p - min) / (max - min) * (n - 1)`, clamped to `[-2, n + 1]`
//! (past that every kernel tap folds onto the end point already, so the
//! clamp changes nothing but keeps `t - g` exact when tiny bounds make
//! `t` huge). On an axis with no extent (a flat mesh's default bounds, or
//! equal bounds) `t` is the middle, `(n - 1) / 2`, and every layer rests
//! at that coordinate: Blender cannot scale a lattice object to zero
//! (it then deforms nothing), and a lattice of any thickness centred on
//! the flat mesh gives this result for `offset` points. Two cases have no
//! Blender equivalent: `position` points on a flat axis (Blender measures
//! each layer from its own rest position, so its result depends on the
//! thickness; here every layer rests on the plane), and equal user bounds
//! on a mesh that is not flat (every vertex takes the middle `t`). Each control point carries a displacement (its moved
//! position minus its rest), and a vertex moves by
//! `strength * sum(w_i(t_u) w_j(t_v) w_k(t_w) * displacement[i, j, k])`,
//! so an unmoved lattice leaves the mesh exactly as it was.
//!
//! The per-axis weights are a 1D kernel `K` on the integer grid,
//! `w_i(t) = sum over integers g with clamp(g, 0, n-1) = i of K(t - g)`:
//! indices past either end fold onto the end point. Measured on Blender
//! 5.0.1 as a black box, this is its rule too, for all four interpolations
//! and for vertices outside the lattice (which keep the end layer's
//! displacement: far outside, `w` is 1 on the nearest end point):
//!
//! - `bspline` (Blender's default): the uniform cubic B-spline,
//!   `2/3 - x² + |x|³/2` for `|x| < 1`, `(2 - |x|)³/6` for `1 <= |x| < 2`;
//!   it smooths: a moved point is not reached exactly;
//! - `linear`: `1 - |x|` (trilinear);
//! - `catmull_rom` and `cardinal`: Keys' cubic convolution kernel
//!   `(a+2)|x|³ - (a+3)x² + 1`, `a(|x|³ - 5x² + 8|x| - 4)`, with
//!   `a = -0.5` and `a = -0.71` (fitted to Blender's output); both pass
//!   through the moved points.

use super::moved::{split, Topo};
use crate::math::{Point3, Vec3};
use crate::Mesh;

/// Largest points per lattice axis.
pub const MAX_LATTICE_RESOLUTION: u32 = 64;

/// How control points blend between lattice points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum LatticeInterpolation {
    /// Uniform cubic B-spline (smooth, approximating; Blender's default).
    #[default]
    Bspline,
    /// Trilinear.
    Linear,
    /// Catmull-Rom (interpolating).
    CatmullRom,
    /// Cardinal (interpolating, tension as Blender's).
    Cardinal,
}

/// One moved control point: `offset` from its rest position, or an
/// absolute `position` (exactly one of them).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct LatticePoint {
    /// `[i, j, k]`, each below the resolution on that axis.
    pub index: [u32; 3],
    /// Displacement from the rest position.
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub offset: Option<Vec3>,
    /// Absolute position (the stack's mesh space).
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub position: Option<Vec3>,
}

#[cfg(feature = "command")]
fn default_resolution() -> [u32; 3] {
    [2, 2, 2]
}
#[cfg(feature = "command")]
fn default_strength() -> f32 {
    1.0
}

/// Parameters of [`super::ModifierKind::Lattice`] (and [`lattice_deform`]).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct LatticeParams {
    /// Points per axis `[u, v, w]`, each 2..=64 (default `[2, 2, 2]`).
    #[cfg_attr(feature = "command", serde(default = "default_resolution"))]
    pub resolution: [u32; 3],
    /// `bspline` (default), `linear`, `catmull_rom` or `cardinal`.
    #[cfg_attr(feature = "command", serde(default))]
    pub interpolation: LatticeInterpolation,
    /// Lattice corner with the smallest coordinates (default: the input's
    /// bounding box minimum).
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub bounds_min: Option<Vec3>,
    /// Lattice corner with the largest coordinates (default: the input's
    /// bounding box maximum).
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub bounds_max: Option<Vec3>,
    /// The moved control points; the rest stay at rest.
    #[cfg_attr(feature = "command", serde(default))]
    pub points: Vec<LatticePoint>,
    /// Scales the displacement (Blender's modifier strength; default 1).
    #[cfg_attr(feature = "command", serde(default = "default_strength"))]
    pub strength: f32,
}

impl Default for LatticeParams {
    fn default() -> Self {
        LatticeParams {
            resolution: [2, 2, 2],
            interpolation: LatticeInterpolation::Bspline,
            bounds_min: None,
            bounds_max: None,
            points: Vec::new(),
            strength: 1.0,
        }
    }
}

fn finite3(v: Vec3) -> bool {
    v.iter().all(|c| c.is_finite())
}

impl LatticeParams {
    /// Checks the parameters, naming the bad field.
    pub fn validate(&self) -> Result<(), (String, String)> {
        let bad = |f: &str, r: String| Err((f.to_string(), r));
        for (a, &n) in self.resolution.iter().enumerate() {
            if !(2..=MAX_LATTICE_RESOLUTION).contains(&n) {
                return bad(
                    "resolution",
                    format!("resolution[{a}] = {n} is outside 2..={MAX_LATTICE_RESOLUTION}"),
                );
            }
        }
        if !self.strength.is_finite() {
            return bad("strength", "must be finite".into());
        }
        if let Some(m) = self.bounds_min {
            if !finite3(m) {
                return bad("bounds_min", "must be finite numbers".into());
            }
        }
        if let Some(m) = self.bounds_max {
            if !finite3(m) {
                return bad("bounds_max", "must be finite numbers".into());
            }
        }
        if let (Some(a), Some(b)) = (self.bounds_min, self.bounds_max) {
            if (0..3).any(|k| a[k] > b[k]) {
                return bad("bounds_max", "must be >= bounds_min on every axis".into());
            }
        }
        let n = self.resolution;
        let mut seen = std::collections::HashMap::new();
        for (pi, p) in self.points.iter().enumerate() {
            let f = format!("points[{pi}]");
            if (0..3).any(|a| p.index[a] >= n[a]) {
                return bad(
                    &format!("{f}.index"),
                    format!(
                        "{:?} is outside the {}x{}x{} lattice (each index below its resolution)",
                        p.index, n[0], n[1], n[2]
                    ),
                );
            }
            match (p.offset, p.position) {
                (Some(_), Some(_)) => return bad(&f, "give offset or position, not both".into()),
                (None, None) => return bad(&f, "give offset or position".into()),
                (Some(v), None) | (None, Some(v)) => {
                    if !finite3(v) {
                        return bad(
                            &format!(
                                "{f}.{}",
                                if p.offset.is_some() {
                                    "offset"
                                } else {
                                    "position"
                                }
                            ),
                            "must be finite numbers".into(),
                        );
                    }
                }
            }
            if let Some(prev) = seen.insert(p.index, pi) {
                return bad(
                    &format!("{f}.index"),
                    format!("{:?} is already moved by points[{prev}]", p.index),
                );
            }
        }
        Ok(())
    }
}

/// The 1D kernel value at `x`.
fn kernel(interp: LatticeInterpolation, x: f64) -> f64 {
    let x = x.abs();
    match interp {
        LatticeInterpolation::Linear => (1.0 - x).max(0.0),
        LatticeInterpolation::Bspline => {
            if x < 1.0 {
                2.0 / 3.0 - x * x + 0.5 * x * x * x
            } else if x < 2.0 {
                let y = 2.0 - x;
                y * y * y / 6.0
            } else {
                0.0
            }
        }
        LatticeInterpolation::CatmullRom | LatticeInterpolation::Cardinal => {
            let a = if interp == LatticeInterpolation::CatmullRom {
                -0.5
            } else {
                -0.71
            };
            if x < 1.0 {
                (a + 2.0) * x * x * x - (a + 3.0) * x * x + 1.0
            } else if x < 2.0 {
                a * (x * x * x - 5.0 * x * x + 8.0 * x - 4.0)
            } else {
                0.0
            }
        }
    }
}

/// Up to four `(index, weight)` pairs of an axis with `n` points at
/// lattice coordinate `t` (indices past the ends fold onto them); unused
/// entries have weight 0.
fn axis_weights(interp: LatticeInterpolation, n: usize, t: f64) -> [(usize, f64); 4] {
    let mut out = [(0usize, 0.0f64); 4];
    let mut len = 0;
    // Far outside, all taps fold onto the end point anyway; clamping
    // keeps `t - g` exact (a huge `t` would round every tap to K(0)).
    let t = t.clamp(-2.0, (n + 1) as f64);
    let base = libm::floor(t);
    // Integers within 2 of t: base-1 ..= base+2.
    for d in -1..=2 {
        let g = base + d as f64;
        let w = kernel(interp, t - g);
        if w == 0.0 {
            continue;
        }
        let i = g.clamp(0.0, (n - 1) as f64) as usize;
        if let Some(e) = out[..len].iter_mut().find(|e| e.0 == i) {
            e.1 += w;
        } else {
            out[len] = (i, w);
            len += 1;
        }
    }
    out
}

/// What [`lattice_deform`] reports.
pub type LatticeReport = super::deform::DeformReport;

/// Applies a lattice deform (see the module docs) in place. Stored
/// normals and tangents are removed when vertices move.
pub fn lattice_deform(mesh: &mut Mesh, p: &LatticeParams) -> Result<LatticeReport, String> {
    deform_with(mesh, p, 32)
}

/// [`lattice_deform`], summing over the moved points alone when there are
/// at most `sparse_max` of them (the tests check both paths agree).
pub(crate) fn deform_with(
    mesh: &mut Mesh,
    p: &LatticeParams,
    sparse_max: usize,
) -> Result<LatticeReport, String> {
    let (t, pos) = split(mesh);
    let rep = lattice_pos(t, pos, p, sparse_max)?;
    if rep.moved {
        super::deform::strip_shading(mesh);
    }
    Ok(rep)
}

/// [`deform_with`] on positions `pos` over topology `t`; stored normals
/// are the caller's (strip them when `moved`).
pub(crate) fn lattice_pos(
    t: Topo<'_>,
    pos: &mut [Point3],
    p: &LatticeParams,
    sparse_max: usize,
) -> Result<LatticeReport, String> {
    p.validate().map_err(|(f, r)| format!("{f}: {r}"))?;
    let mut rep = LatticeReport::default();
    // The live vertices' bounding box (Mesh::bounding_box).
    let alive = t.alive();
    let live_pos = pos.iter().zip(&alive).filter(|x| *x.1).map(|x| *x.0);
    let Some(bb) = crate::math::Aabb::from_points(live_pos) else {
        rep.warnings
            .push("the mesh has no vertices; nothing to deform".into());
        return Ok(rep);
    };
    let lo = p.bounds_min.unwrap_or(bb.min);
    let hi = p.bounds_max.unwrap_or(bb.max);
    if (0..3).any(|k| lo[k] > hi[k]) {
        return Err(format!(
            "bounds_min {lo:?} is above bounds_max {hi:?} on some axis (one of them defaulted to the input's bounding box)"
        ));
    }
    let n = p.resolution.map(|x| x as usize);
    let strength = p.strength as f64;
    if p.points.is_empty() || strength == 0.0 {
        rep.warnings.push(if p.points.is_empty() {
            "no lattice point is moved; nothing to deform".into()
        } else {
            "strength is 0; nothing to deform".into()
        });
        return Ok(rep);
    }
    let lo64 = lo.map(|c| c as f64);
    let ext: [f64; 3] = std::array::from_fn(|k| hi[k] as f64 - lo64[k]);
    // Displacements, dense, index i + u (j + v k).
    let mut disp = vec![[0.0f64; 3]; n[0] * n[1] * n[2]];
    for pt in &p.points {
        let [i, j, k] = pt.index.map(|x| x as usize);
        let d = match (pt.offset, pt.position) {
            (Some(o), _) => o.map(|c| c as f64),
            (None, Some(q)) => {
                let rest: [f64; 3] = std::array::from_fn(|a| {
                    let idx = [i, j, k][a] as f64;
                    lo64[a] + ext[a] * idx / (n[a] - 1) as f64
                });
                std::array::from_fn(|a| q[a] as f64 - rest[a])
            }
            (None, None) => unreachable!("validated"),
        };
        disp[i + n[0] * (j + n[1] * k)] = d;
    }
    let interp = p.interpolation;
    let coord = |a: usize, x: f32| -> f64 {
        if ext[a] > 0.0 {
            (x as f64 - lo64[a]) / ext[a] * (n[a] - 1) as f64
        } else {
            (n[a] - 1) as f64 / 2.0
        }
    };
    // The moved points in index order. With few of them, each vertex sums
    // over these only: the same nonzero terms in the same order as the
    // dense window loop below (the skipped terms are exact zeros), so both
    // paths give the same bits.
    let moved: Vec<([usize; 3], [f64; 3])> = disp
        .iter()
        .enumerate()
        .filter(|(_, d)| d.iter().any(|&c| c != 0.0))
        .map(|(f, d)| ([f % n[0], (f / n[0]) % n[1], f / (n[0] * n[1])], *d))
        .collect();
    let sparse = moved.len() <= sparse_max;
    let weight_at =
        |w: &[(usize, f64); 4], i: usize| w.iter().find(|e| e.0 == i && e.1 != 0.0).map(|e| e.1);
    let (disp, moved) = (&disp, &moved);
    crate::ops::util::fill_chunks(pos, 1024, |ci, chunk| {
        for (j, pt) in chunk.iter_mut().enumerate() {
            if !alive[ci * 1024 + j] {
                continue;
            }
            let wu = axis_weights(interp, n[0], coord(0, pt[0]));
            let wv = axis_weights(interp, n[1], coord(1, pt[1]));
            let ww = axis_weights(interp, n[2], coord(2, pt[2]));
            let mut acc = [0.0f64; 3];
            if sparse {
                for &([i, jj, k], d) in moved {
                    let (Some(fi), Some(fj), Some(fk)) =
                        (weight_at(&wu, i), weight_at(&wv, jj), weight_at(&ww, k))
                    else {
                        continue;
                    };
                    let f = fi * (fj * fk);
                    acc[0] += f * d[0];
                    acc[1] += f * d[1];
                    acc[2] += f * d[2];
                }
                for c in 0..3 {
                    pt[c] = (pt[c] as f64 + strength * acc[c]) as f32;
                }
                continue;
            }
            for &(k, fk) in &ww {
                if fk == 0.0 {
                    continue;
                }
                for &(jj, fj) in &wv {
                    if fj == 0.0 {
                        continue;
                    }
                    let fjk = fj * fk;
                    let row = n[0] * (jj + n[1] * k);
                    for &(i, fi) in &wu {
                        if fi == 0.0 {
                            continue;
                        }
                        let d = &disp[row + i];
                        let f = fi * fjk;
                        acc[0] += f * d[0];
                        acc[1] += f * d[1];
                        acc[2] += f * d[2];
                    }
                }
            }
            for c in 0..3 {
                pt[c] = (pt[c] as f64 + strength * acc[c]) as f32;
            }
        }
    });
    rep.moved = true;
    Ok(rep)
}
