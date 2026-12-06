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

use super::raster::{Bins, EMPTY};
use super::sample::{cosine_dir, onb, sobol2, texel_key};
use super::{check_size, dilate, BakeError, BakeImage, BakeSurface, MASK_BAKED, MASK_EMPTY};
use super::{MAX_BAKE_MARGIN, MAX_BAKE_SAMPLES};
use crate::math::{cross, dot, normalize, sub, Point3};
use crate::weights::bvh::Bvh;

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
}

impl Default for AoOptions {
    fn default() -> Self {
        AoOptions {
            width: 1024,
            height: 1024,
            samples: 64,
            distance: 1.0,
            seed: 0,
            margin: 16,
        }
    }
}

/// True for a (nearly) unit vector; false for zero or NaN.
#[inline]
fn is_unit(v: crate::math::Vec3) -> bool {
    dot(v, v) > 0.5
}

/// Rows per band (the unit of parallel work and of raster scratch memory).
const BAND: u32 = 8;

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
    if surface.tris.is_empty() {
        return Err(BakeError::Empty);
    }
    let n = surface.positions.len();
    if surface.normals.len() != n || surface.uvs.len() != n {
        return Err(BakeError::Invalid(
            "surface",
            "normals and uvs must have one entry per position".into(),
        ));
    }
    if let Some(t) = surface.tris.iter().find(|t| t.iter().any(|&i| i as usize >= n)) {
        return Err(BakeError::Invalid("surface", format!("triangle {t:?} indexes past {n} positions")));
    }
    let in_range = |p: &Point3| p.iter().all(|c| c.is_finite() && c.abs() <= crate::MAX_COORDINATE);
    if !surface.positions.iter().all(in_range) || !occluders.iter().all(|(p, _)| p.iter().all(in_range)) {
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
    let bins = Bins::new(&surface.uvs, &surface.tris, w, h, BAND);
    let band = |b: usize| -> (Vec<f32>, Vec<u8>) {
        let (y0, rows) = bins.band_rows(b);
        let len = (rows * w) as usize;
        let mut tri = vec![EMPTY; len];
        let mut bary = vec![[0.0f32; 2]; len];
        bins.raster_band(b, &surface.uvs, &surface.tris, &mut tri, &mut bary);
        let mut val = vec![0.0f32; len];
        let mut mask = vec![MASK_EMPTY; len];
        for i in 0..len {
            let t = tri[i];
            if t == EMPTY {
                continue;
            }
            let tv = surface.tris[t as usize];
            let [w1, w2] = bary[i];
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
                continue;
            }
            if dot(g, n) < 0.0 {
                g = g.map(|x| -x);
            }
            let o = [0, 1, 2].map(|c| p[c] + g[c] * eps);
            let (tb, bb) = onb(n);
            let texel = (y0 as u64 + (i as u64 / w as u64)) * w as u64 + (i as u64 % w as u64);
            let key = texel_key(opts.seed, texel);
            let mut open = 0u32;
            for s in 0..opts.samples {
                let mut d = cosine_dir(sobol2(s, key), n, tb, bb);
                let dg = dot(d, g);
                if dg < 0.0 {
                    d = [0, 1, 2].map(|c| d[c] - 2.0 * dg * g[c]);
                }
                if !bvh.intersect_any(o, d, 0.0, opts.distance) {
                    open += 1;
                }
            }
            val[i] = open as f32 / opts.samples as f32;
            mask[i] = MASK_BAKED;
        }
        (val, mask)
    };
    let nb = bins.num_bands();
    #[cfg(feature = "rayon")]
    let parts: Vec<(Vec<f32>, Vec<u8>)> = {
        use rayon::prelude::*;
        (0..nb).into_par_iter().map(band).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let parts: Vec<(Vec<f32>, Vec<u8>)> = (0..nb).map(band).collect();
    let mut data = Vec::with_capacity((w * h) as usize);
    let mut mask = Vec::with_capacity((w * h) as usize);
    for (v, m) in parts {
        data.extend_from_slice(&v);
        mask.extend_from_slice(&m);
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
