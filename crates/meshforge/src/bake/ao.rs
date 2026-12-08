//! Ambient occlusion bake.
//!
//! For each covered texel: the surface point `p`, its shading normal `n`
//! and geometric normal `g` (turned to `n`'s side). `samples` directions are
//! drawn cosine-weighted around `n` from the texel's scrambled Sobol points;
//! a direction below the geometric plane is mirrored back above it. Each
//! ray starts at `p` nudged off the surface along `g` and is occluded if it
//! hits any triangle (the surface itself or the occluders) within
//! `distance`. The texel value is the unoccluded fraction: 1 = open, 0 =
//! fully occluded. This is the standard Monte Carlo estimator of
//! cosine-weighted, distance-limited ambient occlusion (Zhukov, Iones and
//! Kronin 1998; Landis 2002).

use super::sample::{cosine_dir, onb, sobol2, texel_key};
use super::{bake_bands, check_memory, is_unit, check_size, BYTES_PER_TEXEL_1CH, BYTES_PER_TEXEL_DENOISE, dilate, BakeError, BakeImage, BakeSurface};
use super::{MAX_BAKE_MARGIN, MAX_BAKE_SAMPLES};
use crate::math::{cross, dot, normalize, sub, Point3};
use super::bvh4::{Bvh4 as Bvh, Fan, FAN};

/// Ambient occlusion bake settings.
#[derive(Clone, Debug, PartialEq)]
pub struct AoOptions {
    /// Image width in texels.
    pub width: u32,
    /// Image height in texels.
    pub height: u32,
    /// Rays per texel (default 64).
    pub samples: u32,
    /// Occlusion distance in scene units (default 1.0): hits farther away
    /// do not occlude.
    pub distance: f32,
    /// Sampling seed (default 0): the same seed gives the same image.
    pub seed: u64,
    /// Edge-padding rings in texels (default 16).
    pub margin: u32,
    /// Edge-aware denoise passes (default 0: off). Each pass doubles the
    /// filter's reach (up to [`MAX_DENOISE_PASSES`]); creases, contact
    /// edges and UV islands are kept apart. Deterministic. Brings a
    /// low-sample bake closer to a converged one. It then restores the
    /// brightness the filter dropped, per channel, locally (within its
    /// reach of 2^passes texels) and by at most 2x: on the bench terrain
    /// the mean stays within 0.1%, but sparse bright fireflies on a
    /// near-black background still lose most of their energy (up to ~96%).
    pub denoise: u32,
}

/// Largest `denoise` pass count.
pub const MAX_DENOISE_PASSES: u32 = 8;

impl Default for AoOptions {
    fn default() -> Self {
        AoOptions {
            width: 1024,
            height: 1024,
            samples: 64,
            distance: 1.0,
            seed: 0,
            margin: 16,
            denoise: 0,
        }
    }
}

/// Bakes ambient occlusion of `surface` into its UV layout. `occluders`
/// are extra triangle lists `(positions, triangles)` that cast occlusion
/// but are not baked (other objects of the scene). Returns a one-channel
/// image.
pub fn bake_ao(
    surface: &BakeSurface,
    occluders: &[(&[Point3], &[[u32; 3]])],
    opts: &AoOptions,
) -> Result<BakeImage, BakeError> {
    check_size(opts.width, opts.height)?;
    let den = opts.denoise > 0;
    check_memory(opts.width, opts.height, BYTES_PER_TEXEL_1CH + if den { BYTES_PER_TEXEL_DENOISE } else { 0 })?;
    if opts.denoise > MAX_DENOISE_PASSES {
        return Err(BakeError::Invalid(
            "denoise",
            format!("must be in 0..={MAX_DENOISE_PASSES}, got {}", opts.denoise),
        ));
    }
    if !(1..=MAX_BAKE_SAMPLES).contains(&opts.samples) {
        return Err(BakeError::Invalid(
            "samples",
            format!("must be in 1..={MAX_BAKE_SAMPLES}, got {}", opts.samples),
        ));
    }
    if !(opts.distance.is_finite() && opts.distance > 0.0) {
        return Err(BakeError::Invalid(
            "distance",
            format!("must be finite and > 0, got {}", opts.distance),
        ));
    }
    if opts.margin > MAX_BAKE_MARGIN {
        return Err(BakeError::Invalid(
            "margin",
            format!("must be in 0..={MAX_BAKE_MARGIN}, got {}", opts.margin),
        ));
    }
    surface.validate(true)?;
    let in_range = |p: &Point3| p.iter().all(|c| c.is_finite() && c.abs() <= crate::MAX_COORDINATE);
    if !occluders.iter().all(|(p, _)| p.iter().all(in_range)) {
        return Err(BakeError::Invalid(
            "positions",
            format!("every coordinate must be finite and within ±{:e}", crate::MAX_COORDINATE),
        ));
    }
    // One BVH over the surface and every occluder.
    let mut pos: Vec<Point3> = surface.positions.clone();
    let mut tris: Vec<[u32; 3]> = surface.tris.clone();
    for (p, t) in occluders {
        let off = pos.len() as u32;
        pos.extend_from_slice(p);
        tris.extend(t.iter().map(|t| t.map(|i| if (i as usize) < p.len() { i + off } else { u32::MAX })));
    }
    let bvh = Bvh::new(&pos, &tris);
    drop((pos, tris));
    // Ray offset: relative to the scene size.
    let bb = crate::math::Aabb::from_points(surface.positions.iter().copied());
    let diag = bb.map_or(1.0, |b| {
        let d = sub(b.max, b.min);
        dot(d, d).sqrt()
    });
    let eps = (diag * 2e-5).max(1e-6);

    let (w, h) = (opts.width, opts.height);
    // With denoise on, each texel also keeps its position and normal
    // (channels 1..7) to guide the filter.
    let ch = if den { 7 } else { 1 };
    let (mut data, mut mask) = bake_bands(surface, w, h, ch, |texel, t, [w1, w2], out| {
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
            // Degenerate triangle without normals: nothing to bake.
            return false;
        }
        if dot(g, n) < 0.0 {
            g = g.map(|x| -x);
        }
        let o = [0, 1, 2].map(|c| p[c] + g[c] * eps);
        let (tb, bb) = onb(n);
        let key = texel_key(opts.seed, texel);
        // The texel's rays share their origin: trace them as fans of up to
        // 64 (same answers as one ray at a time).
        let mut open = 0u32;
        let mut fan = Fan::default();
        let mut s = 0;
        while s < opts.samples {
            fan.clear();
            while s < opts.samples && fan.len() < FAN {
                let mut d = cosine_dir(sobol2(s, key), n, tb, bb);
                let dg = dot(d, g);
                if dg < 0.0 {
                    d = [0, 1, 2].map(|c| d[c] - 2.0 * dg * g[c]);
                }
                fan.push(d);
                s += 1;
            }
            let hit = bvh.intersect_any_fan(o, &fan, 0.0, opts.distance);
            open += fan.len() as u32 - hit.count_ones();
        }
        out[0] = open as f32 / opts.samples as f32;
        if den {
            out[1..4].copy_from_slice(&p);
            out[4..7].copy_from_slice(&n);
        }
        true
    });
    if den {
        let g = |k: usize| -> Vec<[f32; 3]> { data.chunks_exact(7).map(|c| [c[k], c[k + 1], c[k + 2]]).collect() };
        let (gp, gn) = (g(1), g(4));
        data = data.chunks_exact(7).map(|c| c[0]).collect();
        super::denoise::denoise(&mut data, 1, &mask, w, h, &gp, &gn, opts.denoise);
    }
    dilate(&mut data, &mut mask, w, h, 1, opts.margin);
    Ok(BakeImage {
        width: w,
        height: h,
        channels: 1,
        data,
        mask,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit quad in the z = 0 plane, UVs covering the image.
    fn quad() -> BakeSurface {
        BakeSurface {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            tris: vec![[0, 1, 2], [0, 2, 3]],
        }
    }

    #[test]
    fn open_plane_is_white() {
        let img = bake_ao(&quad(), &[], &AoOptions { width: 16, height: 16, samples: 32, ..Default::default() }).unwrap();
        assert_eq!(img.baked_texels(), 256);
        assert!(img.data.iter().all(|&v| v == 1.0));
    }

    #[test]
    fn infinite_wall_occludes_half_analytically() {
        // A huge wall standing on the line x = 0.5: right beside it, every
        // direction with dx > 0 is blocked, which by symmetry is half of
        // the cosine-weighted hemisphere, so those texels read 0.5.
        let big = 1000.0f32;
        let wall_p = vec![[0.5, -big, 0.0], [0.5, big, 0.0], [0.5, big, big], [0.5, -big, big]];
        let wall_t = vec![[0u32, 1, 2], [0, 2, 3]];
        let opts = AoOptions { width: 64, height: 4, samples: 1024, distance: 1e5, ..Default::default() };
        let img = bake_ao(&quad(), &[(&wall_p, &wall_t)], &opts).unwrap();
        let row = &img.data[64..128];
        assert!((row[31] - 0.5).abs() < 0.03, "{}", row[31]);
        assert!((row[32] - 0.5).abs() < 0.03, "{}", row[32]);
    }

    #[test]
    fn denoise_brings_few_samples_closer_to_many() {
        let wall_p = [[0.5, -2.0, 0.0], [0.5, 2.0, 0.0], [0.5, 2.0, 1.0], [0.5, -2.0, 1.0]];
        let wall_t = [[0u32, 1, 2], [0, 2, 3]];
        let o = AoOptions { width: 64, height: 64, samples: 8, distance: 2.0, ..Default::default() };
        let occ = [(&wall_p[..], &wall_t[..])];
        let reference = bake_ao(&quad(), &occ, &AoOptions { samples: 2048, ..o.clone() }).unwrap();
        let raw = bake_ao(&quad(), &occ, &o).unwrap();
        let den = bake_ao(&quad(), &occ, &AoOptions { denoise: 3, ..o.clone() }).unwrap();
        let mse = |a: &BakeImage| {
            a.data.iter().zip(&reference.data).map(|(x, y)| ((x - y) as f64).powi(2)).sum::<f64>()
        };
        assert!(mse(&den) < 0.5 * mse(&raw), "{} vs {}", mse(&den), mse(&raw));
        assert_eq!(den.mask, raw.mask);
        assert_eq!(den, bake_ao(&quad(), &occ, &AoOptions { denoise: 3, ..o.clone() }).unwrap());
        assert!(bake_ao(&quad(), &occ, &AoOptions { denoise: 9, ..o }).is_err());
    }

    #[test]
    fn deterministic_and_seed_dependent() {
        let wall_p = vec![[0.5, -2.0, 0.0], [0.5, 2.0, 0.0], [0.5, 2.0, 1.0], [0.5, -2.0, 1.0]];
        let wall_t = vec![[0u32, 1, 2], [0, 2, 3]];
        let o = AoOptions { width: 32, height: 32, samples: 16, distance: 2.0, ..Default::default() };
        let a = bake_ao(&quad(), &[(&wall_p, &wall_t)], &o).unwrap();
        let b = bake_ao(&quad(), &[(&wall_p, &wall_t)], &o).unwrap();
        assert_eq!(a, b);
        let c = bake_ao(&quad(), &[(&wall_p, &wall_t)], &AoOptions { seed: 9, ..o.clone() }).unwrap();
        assert_ne!(a.data, c.data);
    }

    #[test]
    fn rejects_bad_options() {
        let q = quad();
        for o in [
            AoOptions { width: 0, ..Default::default() },
            AoOptions { samples: 0, ..Default::default() },
            AoOptions { distance: f32::NAN, ..Default::default() },
            AoOptions { distance: -1.0, ..Default::default() },
            AoOptions { margin: 5000, ..Default::default() },
        ] {
            assert!(bake_ao(&q, &[], &o).is_err());
        }
    }
}
