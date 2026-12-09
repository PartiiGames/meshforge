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
use super::{bake_bands_batch, check_memory, is_unit, check_size, BYTES_PER_TEXEL_1CH, BYTES_PER_TEXEL_DENOISE, dilate, BakeError, BakeImage, BakeSurface};
use super::{MAX_BAKE_MARGIN, MAX_BAKE_SAMPLES};
use crate::math::{cross, dot, normalize, sub, Point3, Vec3};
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
    bake_ao_with(surface, occluders, opts, true)
}

/// [`bake_ao`]; `dispatch` false forces the baseline-compiled band loop
/// (tests compare it with the dispatched one bit for bit).
fn bake_ao_with(
    surface: &BakeSurface,
    occluders: &[(&[Point3], &[[u32; 3]])],
    opts: &AoOptions,
    dispatch: bool,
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
    let band = AoBand {
        surface,
        bvh: &bvh,
        eps,
        seed: opts.seed,
        samples: opts.samples,
        distance: opts.distance,
        w,
        ch,
    };
    let (mut data, mut mask) =
        bake_bands_batch(surface, w, h, ch, |y0, tris_b, bary_b, val, mask| {
            if dispatch {
                ao_band_dispatch(&band, y0, tris_b, bary_b, val, mask);
            } else {
                ao_band(&band, y0, tris_b, bary_b, val, mask);
            }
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

/// What every band of one AO bake shares.
struct AoBand<'a> {
    surface: &'a BakeSurface,
    bvh: &'a Bvh,
    eps: f32,
    seed: u64,
    samples: u32,
    distance: f32,
    w: u32,
    /// Channels per texel: 1, or 7 with the denoise guides.
    ch: usize,
}

/// [`ao_band`] compiled twice, for baseline x86-64 and for AVX2, with the
/// copy picked by a run-time CPU check (multiversion; one plain copy on
/// other targets). AVX2 only widens the vectorised lane loops: no FMA is
/// enabled, and Rust never contracts `a * b + c`, so both copies give the
/// same bits.
#[multiversion::multiversion(targets("x86_64+avx+avx2"))]
fn ao_band_dispatch(
    c: &AoBand,
    y0: u32,
    tris_b: &[u32],
    bary_b: &[[f32; 2]],
    val: &mut [f32],
    mask: &mut [u8],
) {
    ao_band(c, y0, tris_b, bary_b, val, mask);
}

/// One band of texels: AO in channel 0, and with denoise on the position
/// and normal guides in channels 1..7. Always inlined, so the whole ray
/// traversal is compiled into each [`ao_band_dispatch`] copy.
#[inline(always)]
fn ao_band(
    c: &AoBand,
    y0: u32,
    tris_b: &[u32],
    bary_b: &[[f32; 2]],
    val: &mut [f32],
    mask: &mut [u8],
) {
    let ch = c.ch;
    // One fan per band, refilled per texel: `clear` keeps the old lanes'
    // values, but the traversal only reads lanes below `len` (its masks).
    let mut fan = Fan::default();
    for (i, (&t, &[w1, w2])) in tris_b.iter().zip(bary_b).enumerate() {
        if t == super::raster::EMPTY {
            continue;
        }
        let Some(tx) = texel_frame(c.surface, t, w1, w2, c.eps) else {
            // Degenerate triangle without normals: nothing to bake.
            continue;
        };
        let key = texel_key(c.seed, y0 as u64 * c.w as u64 + i as u64);
        let out = &mut val[i * ch..(i + 1) * ch];
        out[0] = open_fraction(c.bvh, &tx, key, c.samples, c.distance, &mut fan);
        if ch == 7 {
            out[1..4].copy_from_slice(&tx.p);
            out[4..7].copy_from_slice(&tx.n);
        }
        mask[i] = super::MASK_BAKED;
    }
}

/// Where a texel's AO rays start: the surface point `p`, the origin `o`
/// (`p` nudged `eps` along the face normal), the shading normal `n` and the
/// face normal `g` on `n`'s side.
struct TexelFrame {
    p: Point3,
    o: Point3,
    n: Vec3,
    g: Vec3,
}

/// The ray frame of the texel at barycentrics `(w1, w2)` of triangle `t`;
/// None for a degenerate triangle without normals.
#[inline(always)]
fn texel_frame(surface: &BakeSurface, t: u32, w1: f32, w2: f32, eps: f32) -> Option<TexelFrame> {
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
        return None;
    }
    if dot(g, n) < 0.0 {
        g = g.map(|x| -x);
    }
    let o = [0, 1, 2].map(|c| p[c] + g[c] * eps);
    Some(TexelFrame { p, o, n, g })
}

/// Sample `s` of a texel: cosine-weighted around `n`, mirrored into the
/// face's side when it points below it.
#[inline(always)]
fn sample_dir(tx: &TexelFrame, tb: Vec3, bb: Vec3, s: u32, key: u64) -> Vec3 {
    let d = cosine_dir(sobol2(s, key), tx.n, tb, bb);
    let dg = dot(d, tx.g);
    if dg < 0.0 {
        [0, 1, 2].map(|c| d[c] - 2.0 * dg * tx.g[c])
    } else {
        d
    }
}

/// Fraction of the texel's `samples` rays that reach `distance` unblocked,
/// traced as fans of up to [`FAN`] sharing the origin (the same answers as
/// one ray at a time).
#[inline(always)]
fn open_fraction(bvh: &Bvh, tx: &TexelFrame, key: u64, samples: u32, distance: f32, fan: &mut Fan) -> f32 {
    let (tb, bb) = onb(tx.n);
    let mut open = 0u32;
    let mut s = 0;
    while s < samples {
        fan.clear();
        while s < samples && fan.len() < FAN {
            fan.push(sample_dir(tx, tb, bb, s, key));
            s += 1;
        }
        let hit = bvh.intersect_any_fan(tx.o, fan, 0.0, distance);
        open += fan.len() as u32 - hit.count_ones();
    }
    open as f32 / samples as f32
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

    /// The fan traversal gives the same image,
    /// bit for bit, as tracing each sample alone.
    #[test]
    fn fans_bake_the_same_bits_as_single_rays() {
        let m = crate::Mesh::torus(1.0, 0.4, 48, 24);
        let s = BakeSurface::from_mesh(&m, crate::attr::UV0, None).unwrap();
        let opts = AoOptions { width: 96, height: 96, samples: 80, distance: 0.6, margin: 0, ..Default::default() };
        let img = bake_ao(&s, &[], &opts).unwrap();
        let bvh = Bvh::new(&s.positions, &s.tris);
        let bb = crate::math::Aabb::from_points(s.positions.iter().copied()).unwrap();
        let d = sub(bb.max, bb.min);
        let eps = (dot(d, d).sqrt() * 2e-5).max(1e-6);
        // The same texels and frames, one ray at a time.
        let (data, _) = super::super::bake_bands(&s, 96, 96, 1, |texel, t, [w1, w2], out| {
            let Some(tx) = texel_frame(&s, t, w1, w2, eps) else { return false };
            let (tb, bb) = onb(tx.n);
            let key = texel_key(opts.seed, texel);
            let open = (0..opts.samples).filter(|&k| !bvh.intersect_any(tx.o, sample_dir(&tx, tb, bb, k, key), 0.0, opts.distance)).count();
            out[0] = open as f32 / opts.samples as f32;
            true
        });
        let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&img.data), bits(&data));
        assert!(data.iter().any(|&x| x > 0.0 && x < 1.0));
    }

    /// FNV-1a over an AO bake's value bits and mask.
    fn ao_hash(img: &BakeImage) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for b in img
            .data
            .iter()
            .flat_map(|x| x.to_bits().to_le_bytes())
            .chain(img.mask.iter().copied())
        {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    /// A small hilly terrain (bench-like) with UVs over the unit square.
    fn hills(n: u32) -> BakeSurface {
        let mut m = crate::Mesh::grid(n, n, 2.0, 2.0);
        for v in m.positions_mut() {
            // libm, not std: the same bits on every platform, so the pin
            // below holds on native and wasm32.
            let (x, y) = (v[0], v[1]);
            v[2] = 0.3 * libm::sinf(3.0 * x) * libm::cosf(2.5 * y)
                + 0.05 * libm::sinf(17.0 * x) * libm::cosf(13.0 * y);
        }
        BakeSurface::from_mesh(&m, crate::attr::UV0, None).unwrap()
    }

    /// The run-time dispatched band loop (AVX2 where the CPU has it) and
    /// the baseline-compiled one give the same bits, with and without the
    /// denoise guides.
    #[test]
    fn dispatched_and_baseline_bands_agree() {
        #[cfg(target_arch = "x86_64")]
        eprintln!(
            "AO_DISPATCH avx2 detected: {}",
            std::arch::is_x86_feature_detected!("avx2")
        );
        let torus = BakeSurface::from_mesh(
            &crate::Mesh::torus(1.0, 0.4, 48, 24),
            crate::attr::UV0,
            None,
        )
        .unwrap();
        let cases = [
            (
                torus,
                AoOptions {
                    width: 96,
                    height: 96,
                    samples: 80,
                    distance: 0.6,
                    margin: 2,
                    ..Default::default()
                },
            ),
            (
                hills(48),
                AoOptions {
                    width: 128,
                    height: 128,
                    samples: 64,
                    distance: 0.5,
                    margin: 4,
                    seed: 7,
                    denoise: 2,
                },
            ),
        ];
        for (s, opts) in &cases {
            let a = bake_ao_with(s, &[], opts, true).unwrap();
            let b = bake_ao_with(s, &[], opts, false).unwrap();
            assert_eq!(ao_hash(&a), ao_hash(&b));
            assert!(a.data.iter().any(|&x| x > 0.0 && x < 1.0));
        }
    }

    /// AO bits are pinned, so every build (baseline or AVX2 dispatch,
    /// native or wasm32) must give this exact image.
    #[test]
    fn ao_bits_are_pinned() {
        let opts = AoOptions {
            width: 128,
            height: 128,
            samples: 64,
            distance: 0.5,
            margin: 4,
            seed: 3,
            ..Default::default()
        };
        let img = bake_ao(&hills(48), &[], &opts).unwrap();
        assert_eq!(ao_hash(&img), 0xbe68_32f0_798f_06e5, "{:#x}", ao_hash(&img));
    }

    /// Where an AO bake's time goes (bench-like terrain, 1024², 64 samples):
    /// `cargo test --release -p meshforge --lib bake::ao::tests::perf -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn perf_split() {
        use crate::bake::sample::{cosine_dir, onb, sobol2, texel_key};
        let n = 256u32;
        let w = n + 1;
        let z = |x: f32, y: f32| 0.3 * (3.0 * x).sin() * (2.5 * y).cos() + 0.05 * (17.0 * x).sin() * (13.0 * y).cos();
        let mut positions = Vec::new();
        let mut uvs = Vec::new();
        for j in 0..w {
            for i in 0..w {
                let (x, y) = (i as f32 / n as f32 * 2.0 - 1.0, j as f32 / n as f32 * 2.0 - 1.0);
                positions.push([x, y, z(x, y)]);
                uvs.push([i as f32 / n as f32, j as f32 / n as f32]);
            }
        }
        let mut tris = Vec::new();
        for j in 0..n {
            for i in 0..n {
                let v = j * w + i;
                tris.push([v, v + 1, v + 1 + w]);
                tris.push([v, v + 1 + w, v + w]);
            }
        }
        let mesh_n: Vec<crate::math::Vec3> = positions
            .iter()
            .map(|p| {
                let e = 1e-3;
                let (dx, dy) = ((z(p[0] + e, p[1]) - z(p[0] - e, p[1])) / (2.0 * e), (z(p[0], p[1] + e) - z(p[0], p[1] - e)) / (2.0 * e));
                normalize([-dx, -dy, 1.0])
            })
            .collect();
        let surf = BakeSurface { positions: positions.clone(), normals: mesh_n.clone(), uvs, tris: tris.clone() };
        let bvh = Bvh::new(&positions, &tris);
        let texels = 100_000usize;
        let pick = |t: usize| (t * 7919) % positions.len();
        let t0 = std::time::Instant::now();
        let mut acc = 0.0f32;
        for t in 0..texels {
            let nn = mesh_n[pick(t)];
            let (tb, bb) = onb(nn);
            let key = texel_key(0, t as u64);
            for s in 0..64 {
                acc += cosine_dir(sobol2(s, key), nn, tb, bb)[2];
            }
        }
        let td = t0.elapsed();
        let mut fan = Fan::default();
        let t0 = std::time::Instant::now();
        let mut hf = 0u32;
        for t in 0..texels {
            let (p, nn) = (positions[pick(t)], mesh_n[pick(t)]);
            let o = [p[0] + nn[0] * 4e-5, p[1] + nn[1] * 4e-5, p[2] + nn[2] * 4e-5];
            let (tb, bb) = onb(nn);
            let key = texel_key(0, t as u64);
            fan.clear();
            for s in 0..64 {
                fan.push(cosine_dir(sobol2(s, key), nn, tb, bb));
            }
            hf += bvh.intersect_any_fan(o, &fan, 0.0, 0.5).count_ones();
        }
        let tf = t0.elapsed();
        let t0 = std::time::Instant::now();
        let mut hs = 0u32;
        for t in 0..texels {
            let (p, nn) = (positions[pick(t)], mesh_n[pick(t)]);
            let o = [p[0] + nn[0] * 4e-5, p[1] + nn[1] * 4e-5, p[2] + nn[2] * 4e-5];
            let (tb, bb) = onb(nn);
            let key = texel_key(0, t as u64);
            for s in 0..64 {
                hs += bvh.intersect_any(o, cosine_dir(sobol2(s, key), nn, tb, bb), 0.0, 0.5) as u32;
            }
        }
        let ts = t0.elapsed();
        eprintln!("1 thread, {texels} texels x 64: directions {td:?} ({acc:.0}); fans {tf:?} ({hf} hits); single rays {ts:?} ({hs} hits)");
        let whole = || {
            for _ in 0..2 {
                let t0 = std::time::Instant::now();
                let img = bake_ao(&surf, &[], &AoOptions { width: 1024, height: 1024, samples: 64, distance: 0.5, margin: 16, ..Default::default() }).unwrap();
                eprintln!("whole bake 1024² x 64: {:?} (mean {:.4})", t0.elapsed(), img.data.iter().sum::<f32>() / img.data.len() as f32);
            }
        };
        #[cfg(feature = "rayon")]
        rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap().install(whole);
        #[cfg(not(feature = "rayon"))]
        whole();
    }
}
