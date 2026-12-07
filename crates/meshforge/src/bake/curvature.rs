//! Curvature and thickness maps.
//!
//! **Curvature** is the discrete mean curvature per vertex of the welded
//! mesh (the cotangent Laplace–Beltrami operator: `Δx = −2H·n`, with
//! mixed Voronoi vertex areas; Meyer, Desbrun, Schröder and Barr, "Discrete
//! differential-geometry operators for triangulated 2-manifolds", 2003),
//! positive where the surface bulges out (convex), negative in cavities.
//! Boundary vertices, where the operator is one-sided, take the mean of
//! their interior neighbours. Texels interpolate the vertex values and map
//! them to `0.5 + H · scale` (0.5 = flat; like Blender's Pointiness,
//! lighter = convex), or keep only the convex (`convexity`) or concave
//! (`cavity`) part.
//!
//! **Thickness** sends `samples` cosine-weighted rays into the surface
//! (around the inward normal, from just inside it) and averages the
//! distance to the first hit, capped at `distance`, over `distance`: 1 =
//! at least `distance` thick (or open), towards 0 = thin. Deterministic
//! per texel like the AO bake.

use super::sample::{cosine_dir, onb, sobol2, texel_key};
use super::{bake_bands, check_memory, check_size, BYTES_PER_TEXEL_1CH, dilate, is_unit, BakeError, BakeImage, BakeSurface, MAX_BAKE_MARGIN, MAX_BAKE_SAMPLES};
use crate::math::{cross, dot, normalize, sub};
use super::bvh4::Bvh4 as Bvh;
use crate::Mesh;

/// Mean curvature `H` per vertex slot of `mesh` (1 / radius on a sphere;
/// 0 for dead or isolated vertices).
pub fn vertex_mean_curvature(mesh: &Mesh) -> Vec<f32> {
    let nv = mesh.vertex_slots();
    let normals = mesh.vertex_normals();
    let mut lap = vec![[0.0f64; 3]; nv];
    let mut area = vec![0.0f64; nv];
    let tris: Vec<[usize; 3]> = mesh
        .triangulate()
        .iter()
        .map(|t| t.map(|h| mesh.from_vertex(h).index()))
        .collect();
    let p = |i: usize| mesh.positions()[i].map(|c| c as f64);
    let sub64 = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot64 = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross64 = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    for t in &tris {
        let q = t.map(p);
        let a2 = {
            let c = cross64(sub64(q[1], q[0]), sub64(q[2], q[0]));
            dot64(c, c).sqrt()
        };
        if !a2.is_finite() || a2 <= 0.0 {
            continue;
        }
        // Cotangent at each corner.
        let cot: [f64; 3] = std::array::from_fn(|o| {
            let (a, b) = (sub64(q[(o + 1) % 3], q[o]), sub64(q[(o + 2) % 3], q[o]));
            dot64(a, b) / dot64(cross64(a, b), cross64(a, b)).sqrt().max(1e-300)
        });
        for o in 0..3 {
            // Edge (i, j) opposite corner o.
            let (i, j) = ((o + 1) % 3, (o + 2) % 3);
            let d = sub64(q[j], q[i]);
            for c in 0..3 {
                lap[t[i]][c] += cot[o] * d[c];
                lap[t[j]][c] -= cot[o] * d[c];
            }
        }
        // Mixed Voronoi areas (Meyer et al. 2003, Fig. 4).
        let area_t = a2 / 2.0;
        if let Some(obtuse) = (0..3).find(|&k| cot[k] < 0.0) {
            for k in 0..3 {
                area[t[k]] += if k == obtuse { area_t / 2.0 } else { area_t / 4.0 };
            }
        } else {
            for k in 0..3 {
                let (j, l) = ((k + 1) % 3, (k + 2) % 3);
                let (ej, el) = (sub64(q[j], q[k]), sub64(q[l], q[k]));
                // |e_kj|² cot(angle at l) + |e_kl|² cot(angle at j).
                area[t[k]] += (dot64(ej, ej) * cot[l] + dot64(el, el) * cot[j]) / 8.0;
            }
        }
    }
    let mut h = vec![0.0f32; nv];
    let mut boundary = vec![false; nv];
    for v in mesh.vertices() {
        let i = v.index();
        boundary[i] = mesh.is_boundary_vertex(v);
        if area[i] > 0.0 {
            let n = normals[i].map(|c| c as f64);
            // Δx = lap / (2A) = −2H n.
            h[i] = (-dot64(lap[i], n) / (4.0 * area[i])) as f32;
        }
    }
    // Boundary vertices: mean of interior neighbours (one pass).
    let mut acc = vec![(0.0f64, 0u32); nv];
    for t in &tris {
        for k in 0..3 {
            for l in 0..3 {
                if k != l && boundary[t[k]] && !boundary[t[l]] {
                    acc[t[k]].0 += h[t[l]] as f64;
                    acc[t[k]].1 += 1;
                }
            }
        }
    }
    for i in 0..nv {
        if boundary[i] {
            h[i] = if acc[i].1 > 0 { (acc[i].0 / acc[i].1 as f64) as f32 } else { 0.0 };
        }
    }
    h
}

/// Which part of the curvature a map keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CurvatureMode {
    /// `0.5 + H · scale`.
    #[default]
    Signed,
    /// `2 · max(0, H) · scale`, so one side spans the full 0..1 at the
    /// scale that maps the signed map to 0..1 (convex edges bright, the rest black).
    Convexity,
    /// `2 · max(0, −H) · scale` (cavities bright, the rest black).
    Cavity,
}

/// Bakes per-vertex values `values` (one per surface vertex) into the
/// surface's UV layout, mapped by `mode` and `scale`, then padded by
/// `margin`. With `scale` 0, the scale is `0.5 / p99(|value|)` (reported),
/// capped at `f32::MAX`, or 1 when every value is 0 or non-finite; the
/// reported scale is always finite and above 0. A non-finite vertex value
/// counts as 0 at that vertex.
pub fn bake_vertex_curvature(
    surface: &BakeSurface,
    values: &[f32],
    width: u32,
    height: u32,
    mode: CurvatureMode,
    scale: f32,
    margin: u32,
) -> Result<(BakeImage, f32), BakeError> {
    check_size(width, height)?;
    check_memory(width, height, BYTES_PER_TEXEL_1CH)?;
    surface.validate(true)?;
    if values.len() != surface.positions.len() {
        return Err(BakeError::Invalid("values", "need one value per surface vertex".into()));
    }
    if !(scale.is_finite() && scale >= 0.0) {
        return Err(BakeError::Invalid("scale", format!("must be finite and >= 0, got {scale}")));
    }
    if margin > MAX_BAKE_MARGIN {
        return Err(BakeError::Invalid("margin", format!("must be in 0..={MAX_BAKE_MARGIN}, got {margin}")));
    }
    let scale = if scale > 0.0 {
        scale
    } else {
        let mut a: Vec<f32> = values.iter().filter(|v| v.is_finite()).map(|v| v.abs()).collect();
        a.sort_by(f32::total_cmp);
        let p99 = a.get(((a.len() as f64 * 0.99) as usize).min(a.len().saturating_sub(1))).copied().unwrap_or(0.0);
        if p99 > 0.0 {
            // A subnormal p99 overflows 0.5 / p99 to infinity: cap it at the
            // largest finite scale (such tiny values then map near 0.5 in
            // Signed mode and near 0 in Convexity / Cavity).
            (0.5 / p99).min(f32::MAX)
        } else {
            1.0
        }
    };
    debug_assert!(scale.is_finite() && scale > 0.0);
    let (mut data, mut mask) = bake_bands(surface, width, height, 1, |_, t, [w1, w2], out| {
        let tv = surface.tris[t as usize];
        let w0 = 1.0 - w1 - w2;
        // A non-finite vertex value reads as 0 (flat) at that vertex only, so
        // the triangle's other vertices still interpolate.
        let at = |i: u32| {
            let x = values[i as usize];
            if x.is_finite() { x } else { 0.0 }
        };
        let v = w0 * at(tv[0]) + w1 * at(tv[1]) + w2 * at(tv[2]);
        let v = if v.is_finite() { v } else { 0.0 };
        out[0] = match mode {
            CurvatureMode::Signed => 0.5 + v * scale,
            CurvatureMode::Convexity => v.max(0.0) * scale * 2.0,
            CurvatureMode::Cavity => (-v).max(0.0) * scale * 2.0,
        }
        .clamp(0.0, 1.0);
        true
    });
    dilate(&mut data, &mut mask, width, height, 1, margin);
    Ok((BakeImage { width, height, channels: 1, data, mask }, scale))
}

/// Thickness bake settings.
#[derive(Clone, Debug, PartialEq)]
pub struct ThicknessOptions {
    /// Image width in texels.
    pub width: u32,
    /// Image height in texels.
    pub height: u32,
    /// Rays per texel.
    pub samples: u32,
    /// Distance that reads as fully thick (1).
    pub distance: f32,
    /// Sampling seed.
    pub seed: u64,
    /// Edge-padding rings in texels.
    pub margin: u32,
}

impl Default for ThicknessOptions {
    fn default() -> Self {
        ThicknessOptions { width: 1024, height: 1024, samples: 64, distance: 1.0, seed: 0, margin: 16 }
    }
}

/// Bakes thickness of `surface` (rays into it, against the surface itself).
pub fn bake_thickness(surface: &BakeSurface, opts: &ThicknessOptions) -> Result<BakeImage, BakeError> {
    check_size(opts.width, opts.height)?;
    check_memory(opts.width, opts.height, BYTES_PER_TEXEL_1CH)?;
    surface.validate(true)?;
    if !(1..=MAX_BAKE_SAMPLES).contains(&opts.samples) {
        return Err(BakeError::Invalid("samples", format!("must be in 1..={MAX_BAKE_SAMPLES}, got {}", opts.samples)));
    }
    if !(opts.distance.is_finite() && opts.distance > 0.0) {
        return Err(BakeError::Invalid("distance", format!("must be finite and > 0, got {}", opts.distance)));
    }
    if opts.margin > MAX_BAKE_MARGIN {
        return Err(BakeError::Invalid("margin", format!("must be in 0..={MAX_BAKE_MARGIN}, got {}", opts.margin)));
    }
    let bvh = Bvh::new(&surface.positions, &surface.tris);
    let bb = crate::math::Aabb::from_points(surface.positions.iter().copied());
    let diag = bb.map_or(1.0, |b| {
        let d = sub(b.max, b.min);
        dot(d, d).sqrt()
    });
    let eps = (diag * 2e-5).max(1e-6);
    let (mut data, mut mask) = bake_bands(surface, opts.width, opts.height, 1, |texel, t, [w1, w2], out| {
        let tv = surface.tris[t as usize];
        let w0 = 1.0 - w1 - w2;
        let v = tv.map(|k| surface.positions[k as usize]);
        let p = [0, 1, 2].map(|c| w0 * v[0][c] + w1 * v[1][c] + w2 * v[2][c]);
        let nv = tv.map(|k| surface.normals[k as usize]);
        let mut g = normalize(cross(sub(v[1], v[0]), sub(v[2], v[0])));
        let mut n = normalize([0, 1, 2].map(|c| w0 * nv[0][c] + w1 * nv[1][c] + w2 * nv[2][c]));
        if !is_unit(n) {
            n = g;
        }
        if !is_unit(g) {
            g = n;
        }
        if !is_unit(n) {
            return false;
        }
        if dot(g, n) < 0.0 {
            g = g.map(|x| -x);
        }
        // Inward: around −n, from just below the surface.
        let (ni, gi) = (n.map(|x| -x), g.map(|x| -x));
        let o = [0, 1, 2].map(|c| p[c] + gi[c] * eps);
        let (tb, bb) = onb(ni);
        let key = texel_key(opts.seed, texel);
        let mut sum = 0.0f64;
        for s in 0..opts.samples {
            let mut d = cosine_dir(sobol2(s, key), ni, tb, bb);
            let dg = dot(d, gi);
            if dg < 0.0 {
                d = [0, 1, 2].map(|c| d[c] - 2.0 * dg * gi[c]);
            }
            let hit = bvh.intersect_closest(o, d, 0.0, opts.distance).map_or(opts.distance, |h| h.t);
            sum += hit as f64;
        }
        out[0] = (sum / (opts.samples as f64 * opts.distance as f64)).clamp(0.0, 1.0) as f32;
        true
    });
    dilate(&mut data, &mut mask, opts.width, opts.height, 1, opts.margin);
    Ok(BakeImage { width: opts.width, height: opts.height, channels: 1, data, mask })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A NaN at one vertex reads as 0 there; the other two still interpolate.
    #[test]
    fn nan_vertex_value_reads_as_zero_at_that_vertex_only() {
        let tri = BakeSurface {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            tris: vec![[0, 1, 2]],
        };
        let (img, _) = bake_vertex_curvature(&tri, &[f32::NAN, 1.0, 1.0], 16, 16, CurvatureMode::Signed, 0.25, 0).unwrap();
        let (clean, _) = bake_vertex_curvature(&tri, &[0.0, 1.0, 1.0], 16, 16, CurvatureMode::Signed, 0.25, 0).unwrap();
        assert_eq!(img, clean);
        assert!(img.data.iter().zip(&img.mask).any(|(&v, &m)| m == super::super::MASK_BAKED && v > 0.6), "{:?}", img.data);
    }

    /// Fuzz crashes (bake target, artifacts crash-072ccd71 and crash-af6f8ce2):
    /// a subnormal value made the automatic scale 0.5 / p99 infinite.
    #[test]
    fn auto_scale_stays_finite_for_subnormal_values() {
        let artifact = BakeSurface {
            positions: vec![[0.25, -0.75, -0.375], [0.25, -0.75, -0.375], [-0.75, -1.0, -0.875]],
            normals: vec![[-1.0, -1.0, -1.0]; 3],
            uvs: vec![[-0.5, -0.5]; 3],
            tris: vec![[0, 0, 0]],
        };
        let tri = BakeSurface {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            tris: vec![[0, 1, 2]],
        };
        let artifact2 = BakeSurface {
            positions: vec![[0.125, 0.25, -1.0], [-1.0, -1.0, -1.0], [0.875, -0.375, -1.0]],
            normals: vec![[-1.0, -1.0, 0.875], [1.0, -0.375, -1.0], [-0.875, -1.0, 0.875]],
            uvs: vec![[-0.375, -0.5], [-0.5, 0.5], [1.375, 1.375]],
            tris: vec![[0, 2, 2]],
        };
        let tiny = f32::from_bits(0xff); // 3.57e-43, subnormal (crash-072ccd71)
        let tiny2 = f32::from_bits(0x12); // 2.52e-44, subnormal (crash-af6f8ce2)
        for (s, w, h, margin) in [(&artifact, 1, 16, 3), (&artifact2, 15, 17, 3), (&tri, 8, 8, 0)] {
            for values in [
                vec![f32::NAN, f32::NAN, tiny],
                vec![f32::NAN, f32::NAN, tiny2],
                vec![tiny, -tiny, f32::MIN_POSITIVE / 4.0],
            ] {
                for mode in [CurvatureMode::Signed, CurvatureMode::Convexity, CurvatureMode::Cavity] {
                    let (img, scale) = bake_vertex_curvature(s, &values, w, h, mode, 0.0, margin).unwrap();
                    assert!(scale.is_finite() && scale > 0.0, "scale {scale}");
                    assert!(img.data.iter().all(|v| (0.0..=1.0).contains(v)), "{:?}", img.data);
                }
            }
        }
    }

    #[test]
    fn sphere_curvature_is_one_over_radius() {
        let r = 2.0f32;
        let m = Mesh::uv_sphere(r, 64, 32);
        let h = vertex_mean_curvature(&m);
        let mut errs: Vec<f32> = m.vertices().map(|v| (h[v.index()] - 1.0 / r).abs()).collect();
        errs.sort_by(f32::total_cmp);
        let med = errs[errs.len() / 2];
        assert!(med < 0.02, "median |H - 1/r| = {med}");
    }

    #[test]
    fn flat_grid_is_zero() {
        let m = Mesh::grid(8, 8, 2.0, 2.0);
        let h = vertex_mean_curvature(&m);
        assert!(h.iter().all(|v| v.abs() < 1e-5), "{h:?}");
    }

    #[test]
    fn thickness_of_a_slab_reads_its_thickness() {
        // Closed box 4 x 4 x t: from the top face's centre, rays into the
        // slab hit the bottom at distance >= t (cosine-weighted mean of
        // t / cos θ, capped), so the value lies in [t/d, 1].
        let t = 0.2f32;
        let mut m = Mesh::cube(1.0);
        for p in m.positions_mut() {
            *p = [p[0] * 4.0, p[1] * 4.0, p[2] * t];
        }
        let s = BakeSurface::from_mesh(&m, crate::attr::UV0, Some(crate::ops::NormalMode::Flat)).unwrap();
        let o = ThicknessOptions { width: 64, height: 64, samples: 64, distance: 1.0, margin: 0, ..Default::default() };
        let img = bake_thickness(&s, &o).unwrap();
        let vals: Vec<f32> = img.data.iter().zip(&img.mask).filter(|(_, &k)| k == super::super::MASK_BAKED).map(|(&v, _)| v).collect();
        assert!(!vals.is_empty());
        let min = vals.iter().cloned().fold(1.0f32, f32::min);
        assert!(min >= 0.15, "thinnest {min}");
        // A large face of the slab is thin: its texels average well below 1.
        let mean = vals.iter().sum::<f32>() / vals.len() as f32;
        assert!(mean < 0.8, "mean {mean}");
    }
}
