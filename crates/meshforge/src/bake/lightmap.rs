//! Lightmaps: diffuse lighting (direct + indirect) of a whole scene baked
//! into each object's lightmap UV set (`uv1`, from `uv::lightmap_pack`).
//!
//! The stored value is the lighting a white diffuse surface would reflect:
//! irradiance / π, linear RGB, without the surface's own albedo (Blender's
//! Diffuse bake with Direct + Indirect and Color off; multiply by the base
//! colour at render time). Per texel, `samples` points spread over the
//! texel's footprint (the first at its centre, as Cycles' bake jitters),
//! each with direct light from every light by a shadow ray (next-event
//! estimation) and a cosine-weighted path of up to `bounces` diffuse
//! bounces; at each path vertex the hit surface
//! adds its emission and its albedo times the direct light there: from every
//! light when the bake has at most [`ALL_LIGHTS_AT_BOUNCES_MAX`] lights,
//! otherwise from one light picked with probability proportional to its
//! unshadowed irradiance there and divided by that probability (one shadow
//! ray; unbiased), and the
//! path continues with throughput times albedo (Kajiya 1986; Pharr, Jakob
//! and Humphreys, "Physically Based Rendering", ch. 13–14). Light units
//! follow Cycles: a sun of strength `S` gives irradiance `S` on a surface
//! facing it; a point light of power `P` has intensity `P / 4π` per steradian
//! (Cycles `scene/light.cpp`, Apache-2.0, read as a reference). Surfaces are
//! two-sided; rays that escape see a black world. Sampling is the per-texel
//! scrambled Sobol sequence: the footprint takes the plain 2D sequence and
//! each bounce its own dimension pair (the index shuffled per bounce key,
//! [`super::sample::sobol2_pair`]), so a path's bounces are independent and
//! the estimate converges; the result does not depend on the thread count.

use super::raster::bary_grad;
use super::sample::{cosine_dir, footprint_bary, mix64, onb, sobol2_pair, texel_key};
use super::{bake_bands, check_memory, check_size, BYTES_PER_TEXEL_LIGHTMAP, dilate, is_unit, BakeError, BakeImage, BakeSurface, MAX_BAKE_MARGIN, MAX_BAKE_SAMPLES};
use crate::math::{cross, dot, normalize, sub, Point3, Vec3};
use super::bvh4::Bvh4 as Bvh;

/// A light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Light {
    /// Parallel light travelling along `direction` (need not be unit);
    /// `irradiance` (RGB, W/m²) on a surface facing it.
    Sun {
        /// Direction the light travels.
        direction: Vec3,
        /// Irradiance per channel.
        irradiance: [f32; 3],
    },
    /// Point light at `position` with `intensity` (RGB, W/sr).
    Point {
        /// Position.
        position: Point3,
        /// Radiant intensity per channel.
        intensity: [f32; 3],
    },
}

/// One object of a lightmap bake.
#[derive(Clone, Debug)]
pub struct LightmapObject<'a> {
    /// The surface; its `uvs` are the lightmap UVs.
    pub surface: &'a BakeSurface,
    /// Diffuse albedo per triangle (linear RGB, 0..1).
    pub albedo: Vec<[f32; 3]>,
    /// Emitted radiance per triangle (linear RGB).
    pub emission: Vec<[f32; 3]>,
    /// Whether this object gets a lightmap (false: it only casts and bounces light).
    pub bake: bool,
    /// Its lightmap size in texels.
    pub width: u32,
    /// Its lightmap height in texels.
    pub height: u32,
}

/// Lightmap bake settings.
#[derive(Clone, Debug, PartialEq)]
pub struct LightmapBakeOptions {
    /// Samples per texel: footprint points, each with direct light and one path.
    pub samples: u32,
    /// Diffuse bounces per path (0 = direct light only).
    pub bounces: u32,
    /// Sampling seed.
    pub seed: u64,
    /// Edge-padding rings in texels.
    pub margin: u32,
    /// Edge-aware denoise passes (0 = off, up to
    /// [`super::MAX_DENOISE_PASSES`]); see [`super::AoOptions::denoise`].
    pub denoise: u32,
}

impl Default for LightmapBakeOptions {
    fn default() -> Self {
        LightmapBakeOptions { samples: 64, bounces: 3, seed: 0, margin: 4, denoise: 0 }
    }
}

struct Scene<'a> {
    bvh: Bvh,
    /// Global triangle -> (object, local triangle).
    owner: Vec<(u32, u32)>,
    objects: &'a [LightmapObject<'a>],
    lights: &'a [Light],
    eps: f32,
    /// Bounce vertices sample one light ([`Scene::direct_one`]); false
    /// traces every light there too (tests compare the two).
    one_light: bool,
}

impl Scene<'_> {
    /// Point, shading normal and geometric normal (both towards `toward`,
    /// when given) of local triangle `t` of object `o` at barycentrics.
    fn shade(&self, o: usize, t: usize, b: [f32; 3], toward: Option<Vec3>) -> Option<(Point3, Vec3, Vec3)> {
        let s = self.objects[o].surface;
        let tv = s.tris[t];
        let v = tv.map(|k| s.positions[k as usize]);
        let p = [0, 1, 2].map(|c| b[0] * v[0][c] + b[1] * v[1][c] + b[2] * v[2][c]);
        let nv = tv.map(|k| s.normals[k as usize]);
        let mut g = normalize(cross(sub(v[1], v[0]), sub(v[2], v[0])));
        let mut n = normalize([0, 1, 2].map(|c| b[0] * nv[0][c] + b[1] * nv[1][c] + b[2] * nv[2][c]));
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
        if let Some(d) = toward {
            // Two-sided: face the side the ray came from.
            if dot(g, d) < 0.0 {
                g = g.map(|x| -x);
                n = n.map(|x| -x);
            }
        }
        Some((p, n, g))
    }

    /// Light `l`'s unshadowed irradiance (RGB) at a point with normal `n`
    /// and geometric normal `g`, seen from the shadow-ray origin `o`, and
    /// its shadow ray (direction, t_max); `None` when the light is behind
    /// the surface.
    fn unshadowed(l: &Light, o: Point3, n: Vec3, g: Vec3) -> Option<([f32; 3], Vec3, f32)> {
        match *l {
            Light::Sun { direction, irradiance } => {
                let d = normalize(direction).map(|x| -x);
                let c = dot(n, d);
                if c <= 0.0 || dot(g, d) <= 0.0 {
                    return None;
                }
                Some((irradiance.map(|x| x * c), d, f32::INFINITY))
            }
            Light::Point { position, intensity } => {
                let d = sub(position, o);
                let r2 = dot(d, d);
                if !r2.is_finite() || r2 <= 0.0 {
                    return None;
                }
                let r = r2.sqrt();
                let dn = d.map(|x| x / r);
                let c = dot(n, dn);
                if c <= 0.0 || dot(g, dn) <= 0.0 {
                    return None;
                }
                // Segment test to the light (t in units of d).
                Some((intensity.map(|x| x * c / r2), d, 1.0 - 1e-4))
            }
        }
    }

    /// Direct irradiance (RGB) at `p` with normal `n`, geometric `g`: one
    /// shadow ray to every light (used at the bake point).
    fn direct(&self, p: Point3, n: Vec3, g: Vec3) -> [f32; 3] {
        let o = [0, 1, 2].map(|c| p[c] + g[c] * self.eps);
        let mut e = [0.0f32; 3];
        for l in self.lights {
            if let Some((c, d, t)) = Self::unshadowed(l, o, n, g) {
                if !self.bvh.intersect_any(o, d, 0.0, t) {
                    for k in 0..3 {
                        e[k] += c[k];
                    }
                }
            }
        }
        e
    }

    /// Direct irradiance at a bounce vertex from ONE light: light `i` is
    /// picked with probability `p_i = w_i / W` using `u` in [0, 1), where
    /// `w_i` is the sum of its unshadowed RGB irradiance there (power x
    /// cos / r², or a sun's irradiance x cos) and `W` the sum over the
    /// lights; one shadow ray is traced and the light's irradiance is
    /// divided by `p_i`. Unbiased: every light that can light the point
    /// has `w_i > 0`, so the expectation over `u` is [`Self::direct`].
    ///
    /// Two passes over the lights in f64 (the same order, so the running
    /// sum ends exactly at `W`): the first sums `W`, the second finds the
    /// interval `[a_{i-1}, a_i)` of the cumulative sums that holds `u W`
    /// and divides by that interval's real width, `(a_i - a_{i-1}) / W`, so
    /// the scale matches the pick under rounding. A light whose
    /// contribution is not finite (an f32 overflow very close to a point
    /// light) is left out, where [`Self::direct`] would add it. A light
    /// picked with `w_i < W` x f32::EPSILON gives 0 instead of a huge
    /// scale (no inf or NaN; what it drops is below f32 rounding of `W`).
    fn direct_one(&self, p: Point3, n: Vec3, g: Vec3, u: f32) -> [f32; 3] {
        let o = [0, 1, 2].map(|c| p[c] + g[c] * self.eps);
        let weight = |c: &[f32; 3]| -> Option<f64> {
            let w = c[0] as f64 + c[1] as f64 + c[2] as f64;
            (c.iter().all(|x| x.is_finite()) && w > 0.0).then_some(w)
        };
        let mut total = 0f64;
        for l in self.lights {
            if let Some(w) = Self::unshadowed(l, o, n, g).and_then(|(c, _, _)| weight(&c)) {
                total += w;
            }
        }
        if !(total > 0.0 && total.is_finite()) {
            return [0.0; 3];
        }
        let target = u as f64 * total;
        let mut acc = 0f64;
        let mut pick = None;
        for l in self.lights {
            let Some((c, d, t)) = Self::unshadowed(l, o, n, g) else { continue };
            let Some(w) = weight(&c) else { continue };
            let lo = acc;
            acc += w;
            // The last light with weight takes any rounding remainder.
            pick = Some((c, d, t, w, acc - lo));
            if target < acc {
                break;
            }
        }
        let Some((c, d, t, w, width)) = pick else { return [0.0; 3] };
        if w < total * f32::EPSILON as f64 || width <= 0.0 {
            return [0.0; 3];
        }
        if self.bvh.intersect_any(o, d, 0.0, t) {
            return [0.0; 3];
        }
        let s = total / width;
        c.map(|x| (x as f64 * s) as f32)
    }
}

/// Most lights one lightmap bake takes: the bake point traces one shadow
/// ray per light (each bounce vertex one, to a light picked by its
/// unshadowed contribution, when there are more than
/// [`ALL_LIGHTS_AT_BOUNCES_MAX`]).
pub const MAX_LIGHTS: usize = 64;

/// With at most this many lights, bounce vertices trace every light, as
/// the bake point does (output bit-identical to the bake before light
/// sampling); with more, one light picked by its unshadowed contribution.
/// Measured (boat xlarge, 4 threads, against Blender's 16384-path
/// references): with 2 lights (room 1k) picking one saved no time and
/// lost 0.2-0.3 dB at equal paths; with 8 (classroom 1k) it halved the
/// time per path for 0.04-0.4 dB. The bounce ray and the shadow rays cost
/// about the same, so with 2 lights a vertex saves one ray of four
/// (closest hit + 2 shadows) and the added variance eats it.
pub const ALL_LIGHTS_AT_BOUNCES_MAX: usize = 2;

/// Bytes per texel a finished lightmap keeps while [`bake_lightmaps`]
/// holds every image until the end: 3 floats and the mask.
pub const BYTES_PER_TEXEL_LIGHTMAP_KEPT: u64 = 13;

/// Bakes lightmaps for every object with `bake` set (in order; `None`
/// for the others). Images have 3 channels (linear irradiance / π).
///
/// Every image is kept until the end, so their sum is checked against
/// [`super::MAX_BAKE_MEMORY`]; [`bake_lightmaps_each`] hands each image
/// over as soon as it is done and holds only one at a time.
pub fn bake_lightmaps(
    objects: &[LightmapObject],
    lights: &[Light],
    opts: &LightmapBakeOptions,
) -> Result<Vec<Option<BakeImage>>, BakeError> {
    validate(objects, lights, opts)?;
    let den = if opts.denoise > 0 { super::BYTES_PER_TEXEL_DENOISE } else { 0 };
    let baked = || objects.iter().filter(|o| o.bake);
    let kept: u64 = baked().map(|o| super::bake_memory_bytes(o.width, o.height, BYTES_PER_TEXEL_LIGHTMAP_KEPT)).sum();
    let peak = baked().map(|o| super::bake_memory_bytes(o.width, o.height, BYTES_PER_TEXEL_LIGHTMAP + den)).max().unwrap_or(0);
    if kept + peak > super::MAX_BAKE_MEMORY {
        return Err(BakeError::Invalid(
            "size",
            format!(
                "these lightmaps need about {} MB of memory together, above the {} MB limit; bake fewer or smaller maps per call",
                (kept + peak) >> 20,
                super::MAX_BAKE_MEMORY >> 20
            ),
        ));
    }
    let mut out: Vec<Option<BakeImage>> = (0..objects.len()).map(|_| None).collect();
    run(objects, lights, opts, |i, img| {
        out[i] = Some(img);
        true
    })?;
    Ok(out)
}

/// Like [`bake_lightmaps`], but bakes one object at a time and hands each
/// finished image to `each` (object index, image) before starting the
/// next, so only one image's working memory is held. `each` returns false
/// to stop: the remaining objects are not baked. The scene is checked and
/// its BVH built once, before the first object.
pub fn bake_lightmaps_each(
    objects: &[LightmapObject],
    lights: &[Light],
    opts: &LightmapBakeOptions,
    each: impl FnMut(usize, BakeImage) -> bool,
) -> Result<(), BakeError> {
    validate(objects, lights, opts)?;
    run(objects, lights, opts, each)
}

fn validate(objects: &[LightmapObject], lights: &[Light], opts: &LightmapBakeOptions) -> Result<(), BakeError> {
    if !(1..=MAX_BAKE_SAMPLES).contains(&opts.samples) {
        return Err(BakeError::Invalid("samples", format!("must be in 1..={MAX_BAKE_SAMPLES}, got {}", opts.samples)));
    }
    if opts.bounces > 64 {
        return Err(BakeError::Invalid("bounces", format!("must be in 0..=64, got {}", opts.bounces)));
    }
    if opts.margin > MAX_BAKE_MARGIN {
        return Err(BakeError::Invalid("margin", format!("must be in 0..={MAX_BAKE_MARGIN}, got {}", opts.margin)));
    }
    if opts.denoise > super::MAX_DENOISE_PASSES {
        return Err(BakeError::Invalid("denoise", format!("must be in 0..={}, got {}", super::MAX_DENOISE_PASSES, opts.denoise)));
    }
    if lights.len() > MAX_LIGHTS {
        return Err(BakeError::Invalid("lights", format!("at most {MAX_LIGHTS} lights, got {}", lights.len())));
    }
    let den = opts.denoise > 0;
    let finite3 = |v: &[f32; 3]| v.iter().all(|x| x.is_finite() && *x >= 0.0);
    for l in lights {
        let ok = match l {
            Light::Sun { direction, irradiance } => is_unit(normalize(*direction)) && finite3(irradiance),
            Light::Point { position, intensity } => {
                position.iter().all(|c| c.is_finite() && c.abs() <= crate::MAX_COORDINATE) && finite3(intensity)
            }
        };
        if !ok {
            return Err(BakeError::Invalid("lights", "light directions must be non-zero and values finite and >= 0".into()));
        }
    }
    for o in objects {
        o.surface.validate(o.bake)?;
        if o.albedo.len() != o.surface.tris.len() || o.emission.len() != o.surface.tris.len() {
            return Err(BakeError::Invalid("albedo", "need one albedo and emission per triangle".into()));
        }
        if !o.albedo.iter().all(finite3) || !o.emission.iter().all(finite3) {
            return Err(BakeError::Invalid("albedo", "albedo and emission must be finite and >= 0".into()));
        }
        if o.bake {
            check_size(o.width, o.height)?;
            check_memory(o.width, o.height, BYTES_PER_TEXEL_LIGHTMAP + if den { super::BYTES_PER_TEXEL_DENOISE } else { 0 })?;
        }
    }
    Ok(())
}

/// Bakes after [`validate`]: one object at a time, each image handed to `each`.
fn run(objects: &[LightmapObject], lights: &[Light], opts: &LightmapBakeOptions, each: impl FnMut(usize, BakeImage) -> bool) -> Result<(), BakeError> {
    run_mode(objects, lights, opts, true, each)
}

/// [`run`], with every light traced at bounce vertices too when
/// `one_light` is false (the estimator before light sampling; tests) or
/// the bake has at most [`ALL_LIGHTS_AT_BOUNCES_MAX`] lights.
fn run_mode(
    objects: &[LightmapObject],
    lights: &[Light],
    opts: &LightmapBakeOptions,
    one_light: bool,
    mut each: impl FnMut(usize, BakeImage) -> bool,
) -> Result<(), BakeError> {
    let den = opts.denoise > 0;
    let mut pos = Vec::new();
    let mut tris = Vec::new();
    let mut owner = Vec::new();
    for (oi, o) in objects.iter().enumerate() {
        let off = pos.len() as u32;
        pos.extend_from_slice(&o.surface.positions);
        for (ti, t) in o.surface.tris.iter().enumerate() {
            tris.push(t.map(|i| i + off));
            owner.push((oi as u32, ti as u32));
        }
    }
    let bb = crate::math::Aabb::from_points(pos.iter().copied());
    let diag = bb.map_or(1.0, |b| {
        let d = sub(b.max, b.min);
        dot(d, d).sqrt()
    });
    let scene = Scene { bvh: Bvh::new(&pos, &tris), owner, objects, lights, eps: (diag * 2e-5).max(1e-6), one_light: one_light && lights.len() > ALL_LIGHTS_AT_BOUNCES_MAX };
    drop((pos, tris));
    let inv_pi = core::f32::consts::FRAC_1_PI;
    for (oi, o) in objects.iter().enumerate() {
        if !o.bake {
            continue;
        }
        // With denoise on, texels also keep the centre's position and
        // normal (channels 3..9) to guide the filter.
        let ch = if den { 9 } else { 3 };
        let (mut data, mut mask) = bake_bands(o.surface, o.width, o.height, ch, |texel, t, [c1, c2], px| {
            let tv = o.surface.tris[t as usize];
            let grad = bary_grad(&o.surface.uvs, tv, o.width, o.height);
            let key = texel_key(opts.seed ^ ((oi as u64) << 40), texel);
            let jkey = mix64(key ^ 0xA076_1D64_78BD_642F);
            let mut acc = [0.0f64; 3];
            let mut n_ok = 0u32;
            for s in 0..opts.samples {
                // Sample 0 at the texel centre, the others spread over its
                // footprint (kept inside the triangle), like Cycles' bake.
                let [w1, w2] = footprint_bary([c1, c2], grad, s, jkey);
                let Some((p, n, g)) = scene.shade(oi, t as usize, [1.0 - w1 - w2, w1, w2], None) else {
                    continue;
                };
                n_ok += 1;
                let dir0 = scene.direct(p, n, g);
                for k in 0..3 {
                    acc[k] += (dir0[k] * inv_pi) as f64;
                }
                let (mut pp, mut nn, mut gg) = (p, n, g);
                let mut thr = [1.0f32; 3];
                for b in 0..opts.bounces {
                    let (tb, bb) = onb(nn);
                    let kb = if b == 0 { key } else { mix64(key ^ (b as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)) };
                    let mut d = cosine_dir(sobol2_pair(s, kb), nn, tb, bb);
                    let dg = dot(d, gg);
                    if dg < 0.0 {
                        d = [0, 1, 2].map(|c| d[c] - 2.0 * dg * gg[c]);
                    }
                    let org = [0, 1, 2].map(|c| pp[c] + gg[c] * scene.eps);
                    let Some(hit) = scene.bvh.intersect_closest(org, d, 0.0, f32::INFINITY) else {
                        break;
                    };
                    let (ho, ht) = scene.owner[hit.tri as usize];
                    let Some((hp, hn, hg)) = scene.shade(ho as usize, ht as usize, hit.bary, Some(d.map(|x| -x))) else {
                        break;
                    };
                    let obj = &objects[ho as usize];
                    let (alb, em) = (obj.albedo[ht as usize], obj.emission[ht as usize]);
                    // One light per bounce vertex (every light at the bake point),
                    // its pick seeded per bounce like the direction.
                    let dir = if scene.one_light {
                        let ul = sobol2_pair(s, mix64(kb ^ 0xD1B5_4A32_D192_ED03))[0];
                        scene.direct_one(hp, hn, hg, ul)
                    } else {
                        scene.direct(hp, hn, hg)
                    };
                    for k in 0..3 {
                        acc[k] += (thr[k] * (em[k] + alb[k] * dir[k] * inv_pi)) as f64;
                        thr[k] *= alb[k];
                    }
                    if thr.iter().all(|&x| x == 0.0) {
                        break;
                    }
                    (pp, nn, gg) = (hp, hn, hg);
                }
            }
            if n_ok == 0 {
                return false;
            }
            for k in 0..3 {
                px[k] = (acc[k] / n_ok as f64) as f32;
            }
            if den {
                let (p, n) = match scene.shade(oi, t as usize, [1.0 - c1 - c2, c1, c2], None) {
                    Some((p, n, _)) => (p, n),
                    None => ([f32::NAN; 3], [0.0; 3]),
                };
                px[3..6].copy_from_slice(&p);
                px[6..9].copy_from_slice(&n);
            }
            true
        });
        if den {
            let g = |k: usize| -> Vec<[f32; 3]> { data.chunks_exact(9).map(|c| [c[k], c[k + 1], c[k + 2]]).collect() };
            let (gp, gn) = (g(3), g(6));
            data = data.chunks_exact(9).flat_map(|c| [c[0], c[1], c[2]]).collect();
            super::denoise::denoise(&mut data, 3, &mask, o.width, o.height, &gp, &gn, opts.denoise);
        }
        dilate(&mut data, &mut mask, o.width, o.height, 3, opts.margin);
        if !each(oi, BakeImage { width: o.width, height: o.height, channels: 3, data, mask }) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(z: f32, size: f32, flip: bool) -> BakeSurface {
        let h = size / 2.0;
        let n = if flip { -1.0 } else { 1.0 };
        BakeSurface {
            positions: vec![[-h, -h, z], [h, -h, z], [h, h, z], [-h, h, z]],
            normals: vec![[0.0, 0.0, n]; 4],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            tris: if flip { vec![[0, 2, 1], [0, 3, 2]] } else { vec![[0, 1, 2], [0, 2, 3]] },
        }
    }

    fn obj(s: &BakeSurface, albedo: f32, emission: f32, bake: bool) -> LightmapObject<'_> {
        LightmapObject { surface: s, albedo: vec![[albedo; 3]; 2], emission: vec![[emission; 3]; 2], bake, width: 8, height: 8 }
    }

    #[test]
    fn sun_on_a_plane_is_cos_over_pi() {
        let floor = quad(0.0, 2.0, false);
        let sun = Light::Sun { direction: [0.0, -0.6, -0.8], irradiance: [3.0, 2.0, 1.0] };
        let r = bake_lightmaps(&[obj(&floor, 0.5, 0.0, true)], &[sun], &LightmapBakeOptions { samples: 4, bounces: 2, margin: 0, ..Default::default() }).unwrap();
        let img = r[0].as_ref().unwrap();
        for px in img.data.chunks(3) {
            for (k, e) in [3.0f32, 2.0, 1.0].iter().enumerate() {
                assert!((px[k] - e * 0.8 / std::f32::consts::PI).abs() < 1e-5, "{px:?}");
            }
        }
    }

    #[test]
    fn point_light_falls_off_and_shadows() {
        let floor = quad(0.0, 2.0, false);
        let light = Light::Point { position: [0.0, 0.0, 1.0], intensity: [1.0; 3] };
        let o = LightmapBakeOptions { samples: 1, bounces: 0, margin: 0, ..Default::default() };
        let r = bake_lightmaps(&[obj(&floor, 0.5, 0.0, true)], &[light], &o).unwrap();
        let img = r[0].as_ref().unwrap();
        // Texel (3, 3) centre: uv (0.4375, 0.4375) -> x = -0.125, y = 0.125.
        let i = (3 * 8 + 3) * 3;
        let (x, y) = (-0.125f32, 0.125f32);
        let r2 = x * x + y * y + 1.0;
        let expect = (1.0 / r2) * (1.0 / r2.sqrt()) / std::f32::consts::PI;
        assert!((img.data[i] - expect).abs() < 1e-4, "{} vs {expect}", img.data[i]);
        // A blocker between: the floor goes dark.
        let blocker = quad(0.5, 3.0, true);
        let r = bake_lightmaps(&[obj(&floor, 0.5, 0.0, true), obj(&blocker, 0.0, 0.0, false)], &[light], &o).unwrap();
        assert!(r[0].as_ref().unwrap().data.iter().all(|&v| v == 0.0));
        assert!(r[1].is_none());
    }

    #[test]
    fn emissive_ceiling_lights_the_floor_indirectly_and_deterministically() {
        // Floor under a large emissive ceiling (facing down) of radiance 1:
        // irradiance / π at the floor centre approaches 1 · (view factor).
        let floor = quad(0.0, 2.0, false);
        let ceil = quad(0.2, 50.0, true);
        let o = LightmapBakeOptions { samples: 256, bounces: 1, margin: 0, ..Default::default() };
        let objs = [obj(&floor, 0.0, 0.0, true), obj(&ceil, 0.0, 1.0, false)];
        let a = bake_lightmaps(&objs, &[], &o).unwrap();
        let img = a[0].as_ref().unwrap();
        let mean = img.data.iter().sum::<f32>() / img.data.len() as f32;
        assert!((mean - 1.0).abs() < 0.02, "{mean}");
        assert_eq!(a[0], bake_lightmaps(&objs, &[], &o).unwrap()[0]);
    }

    #[test]
    fn denoise_brings_few_samples_closer_to_many() {
        // Emissive ceiling of finite size over the floor: smooth indirect
        // light, noisy at few samples.
        let floor = quad(0.0, 2.0, false);
        let ceil = quad(0.5, 1.5, true);
        let mut objs = [obj(&floor, 0.0, 0.0, true), obj(&ceil, 0.0, 1.0, false)];
        objs[0].width = 48;
        objs[0].height = 48;
        let o = LightmapBakeOptions { samples: 4, bounces: 1, margin: 0, ..Default::default() };
        let reference = bake_lightmaps(&objs, &[], &LightmapBakeOptions { samples: 1024, ..o.clone() }).unwrap().remove(0).unwrap();
        let raw = bake_lightmaps(&objs, &[], &o).unwrap().remove(0).unwrap();
        let den = bake_lightmaps(&objs, &[], &LightmapBakeOptions { denoise: 3, ..o.clone() }).unwrap().remove(0).unwrap();
        let mse = |a: &BakeImage| a.data.iter().zip(&reference.data).map(|(x, y)| ((x - y) as f64).powi(2)).sum::<f64>();
        assert!(mse(&den) < 0.5 * mse(&raw), "{} vs {}", mse(&den), mse(&raw));
        assert_eq!(den, bake_lightmaps(&objs, &[], &LightmapBakeOptions { denoise: 3, ..o.clone() }).unwrap().remove(0).unwrap());
        assert!(bake_lightmaps(&objs, &[], &LightmapBakeOptions { denoise: 9, ..o }).is_err());
    }

    #[test]
    fn rejects_bad_options() {
        let floor = quad(0.0, 2.0, false);
        let objs = [obj(&floor, 0.5, 0.0, true)];
        assert!(bake_lightmaps(&objs, &[], &LightmapBakeOptions { samples: 0, ..Default::default() }).is_err());
        assert!(bake_lightmaps(&objs, &[], &LightmapBakeOptions { bounces: 100, ..Default::default() }).is_err());
        let bad = Light::Sun { direction: [0.0; 3], irradiance: [1.0; 3] };
        assert!(bake_lightmaps(&objs, &[bad], &Default::default()).is_err());
        let nan = Light::Point { position: [f32::NAN, 0.0, 0.0], intensity: [1.0; 3] };
        assert!(bake_lightmaps(&objs, &[nan], &Default::default()).is_err());
        let mut o = obj(&floor, 0.5, 0.0, true);
        o.albedo.pop();
        assert!(bake_lightmaps(&[o], &[], &Default::default()).is_err());
    }
}

#[cfg(test)]
mod convergence_tests {
    use super::*;

    /// Two seeds agree more and more as samples grow: for an unbiased
    /// estimator each 4x samples halves the error (~6 dB), so 64 -> 1024
    /// (16x) should gain ~12 dB; the test asks for more than 9 dB. It prints
    /// both PSNRs (run with --nocapture). With bounces sharing one sample
    /// index (before the per-bounce shuffle) it gained under 1 dB here
    /// (10.58 -> 11.50 dB; now 14.86 -> 25.18 dB).
    #[test]
    fn seeds_converge_with_samples() {
        fn q(z: f32, s: f32, flip: bool) -> BakeSurface {
            let h = s / 2.0;
            let n = if flip { -1.0 } else { 1.0 };
            BakeSurface {
                positions: vec![[-h, -h, z], [h, -h, z], [h, h, z], [-h, h, z]],
                normals: vec![[0.0, 0.0, n]; 4],
                uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
                tris: if flip { vec![[0, 2, 1], [0, 3, 2]] } else { vec![[0, 1, 2], [0, 2, 3]] },
            }
        }
        fn o(s: &BakeSurface) -> LightmapObject<'_> {
            LightmapObject { surface: s, albedo: vec![[0.8; 3]; 2], emission: vec![[0.0; 3]; 2], bake: true, width: 16, height: 16 }
        }
        let (floor, ceil) = (q(0.0, 4.0, false), q(3.0, 4.0, true));
        let objs = [o(&floor), o(&ceil)];
        let lights = [Light::Point { position: [0.3, 0.2, 2.5], intensity: [24.0; 3] }, Light::Sun { direction: [0.2, 0.7, -0.6], irradiance: [3.0; 3] }];
        let psnr = |spp| {
            let run = |seed| bake_lightmaps(&objs, &lights, &LightmapBakeOptions { samples: spp, bounces: 3, seed, margin: 0, denoise: 0 }).unwrap();
            let (a, b) = (run(1), run(2));
            let (mut se, mut n) = (0f64, 0usize);
            for k in 0..2 {
                for (x, y) in a[k].as_ref().unwrap().data.iter().zip(&b[k].as_ref().unwrap().data) {
                    se += ((x - y) as f64).powi(2);
                    n += 1;
                }
            }
            10.0 * (n as f64 / se).log10()
        };
        let (p64, p1024) = (psnr(64), psnr(1024));
        println!("seeds_converge_with_samples: seed 1 vs seed 2 PSNR 64 spp {p64:.2} dB, 1024 spp {p1024:.2} dB, gain {:.2} dB", p1024 - p64);
        assert!(p1024 > p64 + 9.0, "64 spp {p64:.2} dB, 1024 spp {p1024:.2} dB");
    }
}

#[cfg(test)]
mod sun_shadow_tests {
    use super::*;

    #[test]
    fn sun_is_blocked_by_a_roof() {
        let floor = BakeSurface {
            positions: vec![[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            tris: vec![[0, 1, 2], [0, 2, 3]],
        };
        let mut roof = floor.clone();
        for p in &mut roof.positions {
            *p = [p[0] * 5.0, p[1] * 5.0, 1.0];
        }
        fn o(s: &BakeSurface, bake: bool) -> LightmapObject<'_> {
            LightmapObject { surface: s, albedo: vec![[0.0; 3]; 2], emission: vec![[0.0; 3]; 2], bake, width: 4, height: 4 }
        }
        let sun = Light::Sun { direction: [1.0, 0.0, -1.0], irradiance: [1.0; 3] };
        let r = bake_lightmaps(&[o(&floor, true), o(&roof, false)], &[sun], &LightmapBakeOptions { bounces: 0, margin: 0, ..Default::default() }).unwrap();
        assert!(r[0].as_ref().unwrap().data.iter().all(|&v| v == 0.0), "{:?}", r[0].as_ref().unwrap().data);
    }
}

#[cfg(test)]
mod light_sampling_tests {
    use super::*;

    fn q(c: [f32; 3], s: f32, flip: bool) -> BakeSurface {
        let h = s / 2.0;
        let n = if flip { -1.0 } else { 1.0 };
        BakeSurface {
            positions: vec![[c[0] - h, c[1] - h, c[2]], [c[0] + h, c[1] - h, c[2]], [c[0] + h, c[1] + h, c[2]], [c[0] - h, c[1] + h, c[2]]],
            normals: vec![[0.0, 0.0, n]; 4],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            tris: if flip { vec![[0, 2, 1], [0, 3, 2]] } else { vec![[0, 1, 2], [0, 2, 3]] },
        }
    }

    fn bake(objs: &[LightmapObject], lights: &[Light], one_light: bool, seed: u64, samples: u32) -> Vec<BakeImage> {
        let o = LightmapBakeOptions { samples, bounces: 3, seed, margin: 0, denoise: 0 };
        validate(objs, lights, &o).unwrap();
        let mut out = Vec::new();
        run_mode(objs, lights, &o, one_light, |_, img| {
            out.push(img);
            true
        })
        .unwrap();
        out
    }

    /// The one-light estimator at bounce vertices is unbiased: averaged
    /// over 32 seeds x 64 samples its image mean matches the all-lights
    /// estimator's within 0.5 % per baked object, in a box with lights of
    /// very different strength, a sun, and a blocker that shadows part of
    /// the room (so the picked light is often occluded). With the same seed
    /// both estimators follow the same paths, so the difference is only the
    /// light pick. It is also deterministic per seed.
    #[test]
    fn one_light_mean_matches_all_lights() {
        let (floor, ceil, block) = (q([0.0; 3], 4.0, false), q([0.0, 0.0, 3.0], 4.0, true), q([0.6, 0.3, 1.4], 1.6, true));
        fn o(s: &BakeSurface, bake: bool, a: f32) -> LightmapObject<'_> {
            LightmapObject { surface: s, albedo: vec![[a, a * 0.9, a * 0.7]; 2], emission: vec![[0.0; 3]; 2], bake, width: 16, height: 16 }
        }
        let objs = [o(&floor, true, 0.8), o(&ceil, true, 0.8), o(&block, false, 0.6)];
        let lights = [
            Light::Point { position: [0.3, 0.2, 2.5], intensity: [24.0, 20.0, 16.0] },
            Light::Point { position: [-1.5, 1.2, 2.0], intensity: [2.0; 3] },
            Light::Point { position: [1.4, -1.1, 0.6], intensity: [6.0, 1.0, 1.0] },
            Light::Sun { direction: [0.2, 0.7, -0.6], irradiance: [3.0; 3] },
        ];
        let (seeds, spp) = (32u64, 64u32);
        let mut sums = [[0f64; 2]; 2];
        for seed in 1..=seeds {
            for (m, one) in [true, false].into_iter().enumerate() {
                for (k, img) in bake(&objs, &lights, one, seed, spp).iter().enumerate() {
                    sums[k][m] += img.data.iter().map(|&x| x as f64).sum::<f64>();
                }
            }
        }
        for (k, [one, all]) in sums.iter().enumerate() {
            let rel = one / all - 1.0;
            println!("one_light_mean_matches_all_lights: object {k} relative mean difference {:+.4}%", 100.0 * rel);
            assert!(rel.abs() < 0.005, "object {k}: one-light {one} vs all-lights {all} ({:+.4}%)", 100.0 * rel);
        }
        let a = bake(&objs, &lights, true, 7, 16);
        assert_eq!(a, bake(&objs, &lights, true, 7, 16));
        assert_ne!(a, bake(&objs, &lights, false, 7, 16));
    }

    /// With [`ALL_LIGHTS_AT_BOUNCES_MAX`] lights or fewer, the bake is the
    /// estimator before light sampling, bit for bit: the public entry
    /// equals the every-light mode, and a pinned hash of the 2-light bake
    /// (computed at 1eb7fa5, before light sampling) still matches.
    #[test]
    fn few_lights_keep_every_light_bit_identical() {
        let (floor, ceil, block) = (q([0.0; 3], 4.0, false), q([0.0, 0.0, 3.0], 4.0, true), q([0.6, 0.3, 1.4], 1.6, true));
        fn o(s: &BakeSurface, bake: bool) -> LightmapObject<'_> {
            LightmapObject { surface: s, albedo: vec![[0.8, 0.7, 0.6]; 2], emission: vec![[0.0; 3]; 2], bake, width: 16, height: 16 }
        }
        let objs = [o(&floor, true), o(&ceil, true), o(&block, false)];
        let two = [Light::Point { position: [0.3, 0.2, 2.5], intensity: [24.0, 20.0, 16.0] }, Light::Sun { direction: [0.2, 0.7, -0.6], irradiance: [3.0; 3] }];
        assert_eq!(ALL_LIGHTS_AT_BOUNCES_MAX, 2);
        let opts = LightmapBakeOptions { samples: 16, bounces: 3, seed: 3, margin: 0, denoise: 0 };
        let public: Vec<BakeImage> = bake_lightmaps(&objs, &two, &opts).unwrap().into_iter().flatten().collect();
        assert_eq!(public, bake(&objs, &two, false, 3, 16));
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for img in &public {
            for v in &img.data {
                for b in v.to_bits().to_le_bytes() {
                    h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
        assert_eq!(h, PINNED_TWO_LIGHT_HASH, "{h:#018x}");
        // One more light: bounce vertices sample one light.
        let three = [two[0], two[1], Light::Point { position: [-1.5, 1.2, 2.0], intensity: [2.0; 3] }];
        let public3: Vec<BakeImage> = bake_lightmaps(&objs, &three, &opts).unwrap().into_iter().flatten().collect();
        assert_ne!(public3, bake(&objs, &three, false, 3, 16));
    }

    /// FNV-1a of the f32 bits of `few_lights_keep_every_light_bit_identical`'s
    /// 2-light bake at 1eb7fa5 (before light sampling).
    const PINNED_TWO_LIGHT_HASH: u64 = 0x2860_9239_2830_e5a6;
}

#[cfg(test)]
mod direct_one_tests {
    use super::*;

    fn floor() -> BakeSurface {
        BakeSurface {
            positions: vec![[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            tris: vec![[0, 1, 2], [0, 2, 3]],
        }
    }

    fn with_scene(lights: &[Light], f: impl FnOnce(&Scene)) {
        let s = floor();
        let objs = [LightmapObject { surface: &s, albedo: vec![[0.5; 3]; 2], emission: vec![[0.0; 3]; 2], bake: true, width: 4, height: 4 }];
        let scene = Scene { bvh: Bvh::new(&s.positions, &s.tris), owner: vec![(0, 0), (0, 1)], objects: &objs, lights, eps: 1e-5, one_light: true };
        f(&scene);
    }

    /// A light whose weight is subnormal, picked at u = 0 (it comes first),
    /// gives a finite result (before: total / w = inf, then 0 x inf = NaN).
    #[test]
    fn tiny_weight_pick_is_finite() {
        let lights = [
            Light::Point { position: [0.0, 0.0, 1.0], intensity: [1e-42, 0.0, 0.0] },
            Light::Point { position: [0.3, 0.0, 1.0], intensity: [5.0; 3] },
            Light::Sun { direction: [0.0, 0.0, -1.0], irradiance: [2.0; 3] },
        ];
        with_scene(&lights, |sc| {
            let (p, n) = ([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
            for u in [0.0, 1e-30, 0.5, 0.999_999_9] {
                let e = sc.direct_one(p, n, n, u);
                assert!(e.iter().all(|x| x.is_finite() && *x >= 0.0), "u {u}: {e:?}");
            }
            assert_eq!(sc.direct_one(p, n, n, 0.0), [0.0; 3]);
        });
    }

    /// With no shadowing and grey lights (so each light's RGB is
    /// proportional to its weight), every pick returns the all-lights
    /// irradiance up to f32 rounding: the scale is the picked interval's
    /// real width.
    #[test]
    fn unshadowed_pick_equals_all_lights() {
        let lights = [
            Light::Point { position: [0.0, 0.0, 1.0], intensity: [2.0; 3] },
            Light::Point { position: [0.5, -0.2, 2.0], intensity: [40.0; 3] },
            Light::Sun { direction: [0.2, 0.1, -1.0], irradiance: [0.01; 3] },
        ];
        with_scene(&lights, |sc| {
            let (p, n) = ([0.1, 0.2, 0.0], [0.0, 0.0, 1.0]);
            let all = sc.direct(p, n, n);
            // The sun (last light, ~0.09 % of the weight here: [0.9991, 1))
            // is reached only by the values just below 1.
            let us = (0..64)
                .map(|i| i as f32 / 64.0)
                .chain([0.9995, 1.0 - f32::EPSILON / 2.0]);
            for u in us {
                let e = sc.direct_one(p, n, n, u);
                for k in 0..3 {
                    assert!(
                        (e[k] / all[k] - 1.0).abs() < 1e-5,
                        "u {u}: {e:?} vs {all:?}"
                    );
                }
            }
        });
    }
}
