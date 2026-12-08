//! CPU hair renderer: strands drawn as camera-facing ribbons with a root to
//! tip width taper, shaded with a physically based fibre model, plus opaque
//! meshes (head, clothing) and alpha-tested hair cards.
//!
//! Shading follows the published fibre models below. The fibre functions
//! (I0 / log I0, M_p, dielectric Fresnel, trimmed logistic, A_p with the
//! residual term, the tilt recurrence, the roughness polynomials and the
//! per-lobe variances) follow pbrt-v3's `src/materials/hair.cpp`
//! (Copyright (c) 1998-2015, Matt Pharr, Greg Humphreys, and Wenzel Jakob;
//! BSD 2-Clause, full notice in NOTICE). Papers:
//! - Kajiya and Kay 1989 ("Rendering fur with three dimensional textures"):
//!   the baseline ([`HairModel::KajiyaKay`]).
//! - Marschner et al. 2003 ("Light scattering from human hair fibers"): the
//!   R, TT and TRT lobes with the cuticle tilt.
//! - d'Eon et al. 2011 ("An energy-conserving hair reflectance model"): the
//!   longitudinal lobe M_p with the modified Bessel function I0.
//! - Chiang et al. 2016 ("A practical and controllable hair and fur model
//!   for production path tracing"): the near-field azimuthal lobe N_p (a
//!   trimmed logistic around Phi(p, h)), the attenuation A_p with a residual
//!   p >= 3 term, the roughness mappings, and absorption from eumelanin and
//!   pheomelanin concentrations ([`sigma_a_from_melanin`]).
//!
//! The ribbon gives the fibre offset h directly: h is the signed distance
//! across the ribbon divided by its half width, so the near-field model is
//! evaluated per pixel without sampling.
//!
//! Shadows: deep opacity maps (Yuksel and Keyser 2008, "Deep opacity maps"):
//! per light, the nearest hair depth per texel and opacity accumulated in a
//! few layers behind it, so hair darkens with depth into the volume and
//! casts soft shadows on skin; opaque meshes shadow by depth. Ambient light
//! uses the same maps from a fixed dome of directions.
//!
//! Multiple scattering, in the dual-scattering family (Zinke, Yuksel,
//! Weber and Keyser 2008, "Dual scattering approximation for fast multiple
//! scattering in hair"): the deep opacity map gives the expected number of
//! fibres n between a point and the light, and the light scattered inside
//! the hair that reaches depth n (travelling inwards, or back out) is read
//! from a per-material table. The table comes from a seeded random walk
//! through a slab of fibres that scatter with the fibre model above, so it
//! carries every order of scattering and the fibre's own colour per
//! channel, and the mean and spread of its direction at each depth.
//!
//! Thin strands: a strand narrower than one sub-sample is drawn one
//! sub-sample wide with its true coverage as alpha; each sample keeps its
//! nearest fragments and composites them front to back. Thin strands are
//! shaded averaged over the fibre width, once per short stretch of segment
//! per tile. The image is rendered in tiles (in parallel with the
//! `parallel` feature); every tile is independent, so the bytes do not
//! depend on thread count.

use meshforge::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use std::f32::consts::PI;

/// A pinhole camera.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub eye: Point3,
    pub target: Point3,
    pub up: Vec3,
    /// Vertical field of view, degrees.
    pub fov_deg: f32,
    pub width: usize,
    pub height: usize,
}

/// A directional light.
#[derive(Clone, Copy, Debug)]
pub struct Light {
    /// Direction towards the light (normalised by the renderer).
    pub dir: Vec3,
    /// Irradiance (linear RGB, W/m^2 style: a white diffuse surface facing
    /// the light reflects `rgb / pi`).
    pub rgb: [f32; 3],
    /// Casts shadows (deep opacity map).
    pub shadow: bool,
}

/// Fibre shading model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HairModel {
    /// Kajiya-Kay diffuse + specular (baseline).
    KajiyaKay,
    /// Marschner/d'Eon/Chiang R, TT, TRT + residual lobes.
    Physical,
}

/// Hair fibre material.
#[derive(Clone, Copy, Debug)]
pub struct HairMaterial {
    /// Absorption coefficient per unit fibre diameter (linear RGB).
    pub sigma_a: [f32; 3],
    /// Longitudinal roughness (0..1), Chiang's beta_m.
    pub roughness: f32,
    /// Azimuthal roughness (0..1), Chiang's beta_n.
    pub radial_roughness: f32,
    /// Index of refraction of the fibre.
    pub ior: f32,
    /// Cuticle scale tilt, degrees.
    pub tilt_deg: f32,
    /// Per-strand absorption variation (0: none; 0.3: +-15 %).
    pub random_color: f32,
    /// Model.
    pub model: HairModel,
}

impl Default for HairMaterial {
    fn default() -> Self {
        HairMaterial {
            sigma_a: sigma_a_from_melanin(1.3, 0.25),
            roughness: 0.3,
            radial_roughness: 0.3,
            ior: 1.55,
            tilt_deg: 2.0,
            random_color: 0.0,
            model: HairModel::Physical,
        }
    }
}

/// Absorption from eumelanin and pheomelanin concentrations (Chiang et al.
/// 2016, eq. 7 coefficients).
pub fn sigma_a_from_melanin(eumelanin: f32, pheomelanin: f32) -> [f32; 3] {
    let e = [0.419, 0.697, 1.37];
    let p = [0.187, 0.4, 1.05];
    [0, 1, 2].map(|i| eumelanin * e[i] + pheomelanin * p[i])
}

/// Absorption from melanin amounts as the strands data model stores them:
/// `melanin` 0..=1 (0 white/blond, 1 black) and `redness` 0..=1 (the
/// pheomelanin share). The same remapping Blender's Principled Hair BSDF
/// uses (Cycles, Apache-2.0, credited to B. Bitterli; reimplemented here):
/// total concentration `-ln(max(1 - melanin, 1e-4))`, split into eumelanin
/// and pheomelanin by `redness`, then [`sigma_a_from_melanin`].
pub fn sigma_a_from_melanin_amount(melanin: f32, redness: f32) -> [f32; 3] {
    let m = melanin.clamp(0.0, 1.0);
    let r = redness.clamp(0.0, 1.0);
    let c = -(1.0 - m).max(1e-4).ln();
    sigma_a_from_melanin(c * (1.0 - r), c * r)
}

/// Absorption that gives roughly `rgb` (linear) as the multiply-scattered
/// colour for azimuthal roughness `radial_roughness` (Chiang et al. 2016,
/// eq. 9). For strands with an explicit colour (the data model's `color`).
#[allow(dead_code)]
pub fn sigma_a_from_color(rgb: [f32; 3], radial_roughness: f32) -> [f32; 3] {
    let b = radial_roughness.clamp(0.0, 1.0);
    let d = 5.969 - 0.215 * b + 2.532 * b.powi(2) - 10.73 * b.powi(3) + 5.574 * b.powi(4) + 0.245 * b.powi(5);
    rgb.map(|c| (c.clamp(1e-4, 1.0).ln() / d).powi(2))
}

/// A set of strands with one material.
pub struct Strands<'a> {
    /// Strand `i` is `positions[offsets[i]..offsets[i + 1]]`, root first.
    pub offsets: &'a [u32],
    pub positions: &'a [Point3],
    /// Radius per point, metres.
    pub radius: &'a [f32],
    /// Per strand absorption (empty: `material.sigma_a`), e.g. from
    /// [`sigma_a_from_melanin_amount`] or [`sigma_a_from_color`].
    pub sigma_a: &'a [[f32; 3]],
    pub material: HairMaterial,
}

/// An opaque mesh shaded with Lambert in `albedo` (linear RGB).
pub struct MeshItem<'a> {
    pub pos: &'a [Point3],
    pub tris: &'a [[u32; 3]],
    pub albedo: [f32; 3],
}

/// A single-channel coverage texture (row 0 at the top, glTF UVs).
#[derive(Clone, Copy)]
pub struct AlphaTex<'a> {
    pub width: usize,
    pub height: usize,
    /// `width * height` coverage bytes.
    pub alpha: &'a [u8],
}

impl AlphaTex<'_> {
    /// Bilinear coverage at `uv` (clamped), 0..1.
    pub fn sample(&self, uv: [f32; 2]) -> f32 {
        let (w, h) = (self.width, self.height);
        if w == 0 || h == 0 || self.alpha.len() < w * h {
            return 1.0;
        }
        let x = (uv[0].clamp(0.0, 1.0) * w as f32 - 0.5).max(0.0);
        let y = (uv[1].clamp(0.0, 1.0) * h as f32 - 0.5).max(0.0);
        let (x0, y0) = ((x as usize).min(w - 1), (y as usize).min(h - 1));
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let px = |xx: usize, yy: usize| self.alpha[yy * w + xx] as f32 / 255.0;
        let a = lerp(px(x0, y0), px(x1, y0), fx);
        let b = lerp(px(x0, y1), px(x1, y1), fx);
        lerp(a, b, fy)
    }
}

/// Hair cards: triangles with UVs whose `v` runs from root to tip (the
/// strand direction) and an alpha texture for coverage, shaded with the
/// same fibre model (averaged over the fibre width: a card stands for many
/// strands) and blended with their coverage.
pub struct CardSet<'a> {
    pub pos: &'a [Point3],
    pub tris: &'a [[u32; 3]],
    pub uvs: &'a [[f32; 2]],
    pub alpha: AlphaTex<'a>,
    pub material: HairMaterial,
}

/// What to draw and how it is lit.
pub struct Scene<'a> {
    pub meshes: Vec<MeshItem<'a>>,
    pub hair: Vec<Strands<'a>>,
    pub cards: Vec<CardSet<'a>>,
    pub lights: Vec<Light>,
    /// Uniform environment radiance (also the background).
    pub ambient: [f32; 3],
}

/// Render settings.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Sub-samples per pixel side (3: 9 samples per pixel).
    pub ss: usize,
    /// Shadow map resolution (texels per side).
    pub shadow_res: usize,
    /// Ambient dome map resolution.
    pub dome_res: usize,
    /// Multiple-scattering strength (0 disables).
    pub multiple_scattering: f32,
    /// Background radiance where no surface is (`None`: the ambient).
    pub background: Option<[f32; 3]>,
}

impl Default for Options {
    fn default() -> Self {
        Options { ss: 3, shadow_res: 1024, dome_res: 256, multiple_scattering: 1.0, background: None }
    }
}

// ---------------------------------------------------------------- fibre model

fn safe_sqrt(x: f32) -> f32 {
    x.max(0.0).sqrt()
}

fn i0(x: f32) -> f32 {
    let mut val = 0.0f32;
    let mut x2i = 1.0f32;
    let mut ifact = 1.0f32;
    let mut i4 = 1.0f32;
    for i in 0..10 {
        if i > 1 {
            ifact *= i as f32;
        }
        val += x2i / (i4 * ifact * ifact);
        x2i *= x * x;
        i4 *= 4.0;
    }
    val
}

fn log_i0(x: f32) -> f32 {
    if x > 12.0 {
        x + 0.5 * (-(2.0 * PI).ln() + (1.0 / x).ln() + 1.0 / (8.0 * x))
    } else {
        i0(x).ln()
    }
}

fn fr_dielectric(cos_i: f32, eta: f32) -> f32 {
    let cos_i = cos_i.clamp(-1.0, 1.0);
    let (ei, et, ci) = if cos_i > 0.0 { (1.0, eta, cos_i) } else { (eta, 1.0, -cos_i) };
    let sin_t = ei / et * safe_sqrt(1.0 - ci * ci);
    if sin_t >= 1.0 {
        return 1.0;
    }
    let ct = safe_sqrt(1.0 - sin_t * sin_t);
    let rpar = (et * ci - ei * ct) / (et * ci + ei * ct);
    let rperp = (ei * ci - et * ct) / (ei * ci + et * ct);
    0.5 * (rpar * rpar + rperp * rperp)
}

fn logistic(x: f32, s: f32) -> f32 {
    let x = x.abs();
    let e = (-x / s).exp();
    e / (s * (1.0 + e) * (1.0 + e))
}

fn logistic_cdf(x: f32, s: f32) -> f32 {
    1.0 / (1.0 + (-x / s).exp())
}

/// What one fibre offset looks like from the camera (see [`Fibre::view`]).
#[derive(Clone, Copy, Debug, Default)]
struct FibreView {
    sin_to: f32,
    cos_to: f32,
    y: Vec3,
    z: Vec3,
    ap: [[f32; 3]; 4],
    gamma_o: f32,
    gamma_t: f32,
    /// Tilted (sin, |cos|) of the view angle for the R, TT and TRT lobes.
    tilt: [(f32, f32); 3],
}

/// Precomputed per-material constants.
#[derive(Clone, Copy, Debug)]
struct Fibre {
    v: [f32; 4],
    inv_v: [f32; 4],
    /// M_p constant: the log-space offset (v <= 0.1) or the normaliser.
    mp_const: [f32; 4],
    /// 1 / (CDF(pi) - CDF(-pi)) of the azimuthal logistic.
    trim_norm: f32,
    s: f32,
    sin2k: [f32; 3],
    cos2k: [f32; 3],
    eta: f32,
    model: HairModel,
    /// Mean fibre albedo (forward lobes), for multiple scattering.
    albedo_ms: [f32; 3],
    /// Shadow opacity per unit coverage.
    kappa: f32,
    /// Scattered light against depth (see [`Slab`]).
    slab: Slab,
    /// Per lobe (R, TT, TRT): the azimuthal scattering N_p averaged over
    /// the fibre's offsets (weighted by A_p at normal incidence), against
    /// |phi_i - phi_o| in 0..pi; integrates to 1 over the circle.
    naz: [[f32; NAZ]; 3],
}

const NAZ: usize = 64;

/// Hasher for the per-tile shading cache (keys are already well spread).
#[derive(Default)]
struct IdHash(u64);

impl std::hash::Hasher for IdHash {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }
    fn write_u64(&mut self, x: u64) {
        self.0 = (x ^ (x >> 29)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

/// Scattered light inside hair, tabulated per material by a seeded
/// random walk through a slab of aligned fibres that scatter with this
/// very fibre model (see [`Fibre::slab_walk`]): depth bins (in expected
/// fibre crossings, the deep opacity maps' unit), their range and the
/// photon count.
const SLAB_BINS: usize = 48;
const SLAB_DEPTH: f32 = 12.0;
const SLAB_PHOTONS: u32 = 16384;
const SLAB_BATCH: u32 = 256;

/// Density of already-scattered light reaching fibres at each depth, per
/// unit depth and unit incident flux (unscattered light reaches them with
/// density e^-n), split by the direction it travels: on into the hair
/// (forward) or back out towards the light (backward); and where that
/// light comes from: the mean and variance of its longitudinal angle
/// (radians, about the fibre's normal plane), measured from the incident
/// light's for the forward part and from its mirror image for the
/// backward part (`ang` = mean_f, var_f, mean_b, var_b).
#[derive(Clone, Copy, Debug)]
struct Slab {
    fwd: [[f32; 3]; SLAB_BINS],
    back: [[f32; 3]; SLAB_BINS],
    ang: [[f32; 4]; SLAB_BINS],
    /// Per depth bin and arrival azimuth bin (angle about the fibre between
    /// where the scattered light comes from and where the light is, folded
    /// to 0..pi): density per channel, and the longitudinal angle's mean and
    /// variance.
    az: [[[f32; 3]; SLAB_AZ]; SLAB_BINS],
    azth: [[[f32; 2]; SLAB_AZ]; SLAB_BINS],
}

const SLAB_AZ: usize = 4;

impl Slab {
    /// Forward and backward scattered density at depth `n` (linear between
    /// bin centres, zero beyond the table: behind a mesh n is huge).
    fn at(&self, n: f32) -> ([f32; 3], [f32; 3], [f32; 4]) {
        let x = n.max(0.0) / SLAB_DEPTH * SLAB_BINS as f32 - 0.5;
        if x >= (SLAB_BINS - 1) as f32 {
            return ([0.0; 3], [0.0; 3], [0.0; 4]);
        }
        let x = x.max(0.0);
        let (i, t) = (x as usize, x.fract());
        let l = |a: &[[f32; 3]; SLAB_BINS]| [0, 1, 2].map(|c| lerp(a[i][c], a[i + 1][c], t));
        (l(&self.fwd), l(&self.back), [0, 1, 2, 3].map(|k| lerp(self.ang[i][k], self.ang[i + 1][k], t)))
    }

    /// Azimuth-resolved density at depth `n`: per azimuth bin, density per
    /// channel and the longitudinal (mean, variance).
    fn at_az(&self, n: f32) -> [([f32; 3], [f32; 2]); SLAB_AZ] {
        let x = n.max(0.0) / SLAB_DEPTH * SLAB_BINS as f32 - 0.5;
        if x >= (SLAB_BINS - 1) as f32 {
            return [([0.0; 3], [0.0; 2]); SLAB_AZ];
        }
        let x = x.max(0.0);
        let (i, t) = (x as usize, x.fract());
        std::array::from_fn(|k| {
            (
                [0, 1, 2].map(|c| lerp(self.az[i][k][c], self.az[i + 1][k][c], t)),
                [0, 1].map(|j| lerp(self.azth[i][k][j], self.azth[i + 1][k][j], t)),
            )
        })
    }
}

fn gauss1(x: f32, var: f32) -> f32 {
    let v = var.max(1e-4);
    (-x * x / (2.0 * v)).exp() / (2.0 * PI * v).sqrt()
}

impl Fibre {
    fn new(m: &HairMaterial) -> Fibre {
        let bm = m.roughness.clamp(0.02, 1.0);
        let bn = m.radial_roughness.clamp(0.02, 1.0);
        let v0 = (0.726 * bm + 0.812 * bm * bm + 3.7 * bm.powi(20)).powi(2);
        let s = (PI / 8.0).sqrt() * (0.265 * bn + 1.194 * bn * bn + 5.372 * bn.powi(22));
        // The cuticle tilts the scales towards the root: with alpha the
        // user's tilt, R peaks at theta_o + 2 alpha, TT at theta_o - alpha
        // and TRT at theta_o - 4 alpha in our angle convention (checked
        // against Cycles' Principled Hair, which negates alpha the same
        // way, so `tilt_deg` means the same in both).
        let a = -m.tilt_deg.to_radians();
        let mut sin2k = [a.sin(), 0.0, 0.0];
        let mut cos2k = [a.cos(), 0.0, 0.0];
        for i in 1..3 {
            sin2k[i] = 2.0 * cos2k[i - 1] * sin2k[i - 1];
            cos2k[i] = cos2k[i - 1] * cos2k[i - 1] - sin2k[i - 1] * sin2k[i - 1];
        }
        let vv = [v0, 0.25 * v0, 4.0 * v0, 4.0 * v0];
        let mp_const = vv.map(|v| {
            if v <= 0.1 {
                -1.0 / v + std::f32::consts::LN_2 + (1.0 / (2.0 * v)).ln()
            } else {
                1.0 / ((1.0 / v).sinh() * 2.0 * v)
            }
        });
        let mut f = Fibre {
            v: vv,
            inv_v: vv.map(|v| 1.0 / v),
            mp_const,
            trim_norm: 1.0 / (logistic_cdf(PI, s) - logistic_cdf(-PI, s)),
            s,
            sin2k,
            cos2k,
            eta: m.ior.max(1.01),
            model: m.model,
            albedo_ms: [0.0; 3],
            kappa: 1.0,
            slab: Slab { fwd: [[0.0; 3]; SLAB_BINS], back: [[0.0; 3]; SLAB_BINS], ang: [[0.0; 4]; SLAB_BINS], az: [[[0.0; 3]; SLAB_AZ]; SLAB_BINS], azth: [[[0.0; 2]; SLAB_AZ]; SLAB_BINS] },
            naz: [[0.0; NAZ]; 3],
        };
        // Mean transmission lobes over h at normal incidence.
        let mut acc = [0.0f32; 3];
        let n = 16;
        for k in 0..n {
            let h = -1.0 + (2.0 * k as f32 + 1.0) / n as f32;
            let ap = f.ap(m.sigma_a, 0.0, 1.0, h);
            for c in 0..3 {
                acc[c] += (ap[1][c] + ap[2][c] + ap[3][c]) / n as f32;
            }
        }
        f.albedo_ms = acc;
        // Opacity per unit projected fibre coverage (calibrated against
        // Cycles on the hair-look grooms).
        f.kappa = 1.0;
        f.slab = f.slab_walk(m.sigma_a);
        f.naz = f.azimuth_table(m.sigma_a);
        f
    }

    /// Samples a light direction `wi` for the view `wo` (both unit, away
    /// from the fibre) in proportion to the fibre's scattering: lobe p by
    /// its A_p energy, theta exactly from d'Eon's M_p, the azimuth from the
    /// trimmed logistic N_p (the residual lobe uniformly). Returns `wi` and
    /// the scattering over the pdf per channel. The sampling recipe follows
    /// pbrt-v3's hair.cpp (BSD-2, see NOTICE).
    fn sample(&self, sigma_a: [f32; 3], u: Vec3, wo: Vec3, h: f32, r: [f32; 4]) -> (Vec3, [f32; 3]) {
        let v = self.view(sigma_a, u, wo, h);
        let e = v.ap.map(|a| (a[0] + a[1] + a[2]) / 3.0);
        let tot: f32 = e.iter().sum();
        if tot <= 0.0 {
            return (wo, [0.0; 3]);
        }
        let mut p = 3;
        let mut acc = 0.0;
        for (k, &x) in e.iter().enumerate() {
            acc += x / tot;
            if r[0] < acc {
                p = k;
                break;
            }
        }
        let (sp, cp) = if p < 3 { v.tilt[p] } else { (v.sin_to, v.cos_to) };
        let var = self.v[p];
        let u1 = r[1].max(1e-5);
        let cos_t = 1.0 + var * (u1 + (1.0 - u1) * (-2.0 / var).exp()).ln();
        let sin_t = safe_sqrt(1.0 - cos_t * cos_t);
        let cos_ph = (2.0 * PI * r[2]).cos();
        let sin_ti = (-cos_t * sp + sin_t * cos_ph * cp).clamp(-1.0, 1.0);
        let cos_ti = safe_sqrt(1.0 - sin_ti * sin_ti);
        let dphi = if p < 3 {
            let lo = logistic_cdf(-PI, self.s);
            let x = -self.s * (1.0 / (r[3] * (1.0 - 2.0 * lo) + lo) - 1.0).max(1e-12).ln();
            2.0 * p as f32 * v.gamma_t - 2.0 * v.gamma_o + p as f32 * PI + x.clamp(-PI, PI)
        } else {
            2.0 * PI * r[3]
        };
        let wi = add(scale(u, sin_ti), scale(add(scale(v.y, dphi.cos()), scale(v.z, dphi.sin())), cos_ti));
        // pdf: the same lobes weighted by their sampling probabilities.
        let mut pv = v;
        pv.ap = e.map(|x| [x / tot; 3]);
        let pdf = self.eval_view(&pv, sigma_a, u, wi)[0];
        let f = self.eval_view(&v, sigma_a, u, wi);
        if pdf <= 1e-8 {
            return (wi, [0.0; 3]);
        }
        (wi, f.map(|x| x / pdf))
    }

    /// Tabulates [`Slab`]: photons enter a slab of parallel fibres (tangent
    /// x) along its depth axis z, perpendicular to the fibres, and walk:
    /// free paths are exponential in fibre crossings (a direction at angle
    /// theta to the fibres' normal plane crosses cos theta of them per unit
    /// length), and at each fibre (offset h uniform) the photon leaves in
    /// a direction sampled from the fibre's scattering ([`Fibre::sample`],
    /// used reciprocally: A_p at the photon's incoming angle, so each
    /// scattering keeps the fibre's albedo per channel). Encounters
    /// after the first scattering are binned by depth. Deterministic
    /// (hashed random numbers per photon, batches summed in order), so the
    /// table does not depend on the thread count. No fitted constants: the
    /// slab's only scale is the fibre crossing, the deep maps' unit.
    /// See [`Fibre::naz`].
    fn azimuth_table(&self, sigma: [f32; 3]) -> [[f32; NAZ]; 3] {
        const NHS: usize = 64;
        let mut t = [[0.0f32; NAZ]; 3];
        for i in 0..NHS {
            let h = -1.0 + 2.0 * (i as f32 + 0.5) / NHS as f32;
            let ap = self.ap(sigma, 0.0, 1.0, h);
            let gamma_o = h.asin();
            let gamma_t = (h / self.eta).clamp(-1.0, 1.0).asin();
            for p in 0..3 {
                let a = (ap[p][0] + ap[p][1] + ap[p][2]) / 3.0;
                let big_phi = 2.0 * p as f32 * gamma_t - 2.0 * gamma_o + p as f32 * PI;
                for (j, o) in t[p].iter_mut().enumerate() {
                    let x = (j as f32 + 0.5) / NAZ as f32 * PI;
                    for sx in [x, -x] {
                        let mut d = sx - big_phi;
                        while d > PI {
                            d -= 2.0 * PI;
                        }
                        while d < -PI {
                            d += 2.0 * PI;
                        }
                        *o += 0.5 * a * logistic(d, self.s) * self.trim_norm;
                    }
                }
            }
        }
        for row in &mut t {
            let sum: f32 = row.iter().sum::<f32>() * 2.0 * PI / NAZ as f32;
            if sum > 0.0 {
                row.iter_mut().for_each(|x| *x /= sum);
            } else {
                row.iter_mut().for_each(|x| *x = 1.0 / (2.0 * PI));
            }
        }
        t
    }

    /// [`Fibre::naz`] at azimuth difference `d` (any angle).
    fn naz_at(&self, p: usize, d: f32) -> f32 {
        let mut d = d.abs() % (2.0 * PI);
        if d > PI {
            d = 2.0 * PI - d;
        }
        let x = (d / PI * NAZ as f32 - 0.5).clamp(0.0, (NAZ - 1) as f32);
        let (i, t) = (x as usize, x.fract());
        lerp(self.naz[p][i], self.naz[p][(i + 1).min(NAZ - 1)], t)
    }

    fn slab_walk(&self, sigma: [f32; 3]) -> Slab {
        let u = [1.0f32, 0.0, 0.0];
        let batches: Vec<u32> = (0..SLAB_PHOTONS / SLAB_BATCH).collect();
        let parts = par_map(&batches, |&b| {
            let mut fwd = [[0.0f32; 3]; SLAB_BINS];
            let mut back = [[0.0f32; 3]; SLAB_BINS];
            // Per bin: weight, sum and sum of squares of the angle, for
            // the forward and the backward part.
            let mut mom = [[0.0f32; 6]; SLAB_BINS];
            let mut az = [[[0.0f32; 3]; SLAB_AZ]; SLAB_BINS];
            let mut azm = [[[0.0f32; 3]; SLAB_AZ]; SLAB_BINS];
            for k in 0..SLAB_BATCH {
                let id = b * SLAB_BATCH + k;
                let mut rnd = 0u32;
                let mut r = || {
                    rnd += 1;
                    hash01(id, rnd)
                };
                let mut w = [0.0f32, 0.0, 1.0];
                let mut z = 0.0f32;
                let mut wt = [1.0f32; 3];
                // DIAG ONLY (hair-look-diag6): MF_ORDER=k keeps only light
                // scattered at most k times before it reaches the fibre.
                let max_step: usize = std::env::var("MF_ORDER").ok().and_then(|v| v.parse().ok()).unwrap_or(63);
                for step in 0..=max_step.min(63) {
                    let cos_t = safe_sqrt(1.0 - w[0] * w[0]).max(1e-3);
                    let s = -(1.0 - r()).max(1e-7).ln();
                    z += w[2] * s / cos_t;
                    if !(0.0..SLAB_DEPTH).contains(&z) {
                        break;
                    }
                    if step > 0 {
                        let bin = ((z / SLAB_DEPTH * SLAB_BINS as f32) as usize).min(SLAB_BINS - 1);
                        let tgt = if w[2] > 0.0 { &mut fwd[bin] } else { &mut back[bin] };
                        for c in 0..3 {
                            tgt[c] += wt[c];
                        }
                        // The light arrives from -w; incident light (from
                        // -z) has angle 0. Backward light is measured from
                        // the incident light's mirror image, which also
                        // lies at angle 0 here.
                        let th = (-w[0]).clamp(-1.0, 1.0).asin();
                        let m = (wt[0] + wt[1] + wt[2]) / 3.0;
                        let o = if w[2] > 0.0 { 0 } else { 3 };
                        mom[bin][o] += m;
                        mom[bin][o + 1] += m * th;
                        mom[bin][o + 2] += m * th * th;
                        // Arrival azimuth: the light is at -z (where the
                        // photons came from); this photon arrives from -w.
                        let (ay, az_) = (-w[1], -w[2]);
                        let r2 = (ay * ay + az_ * az_).sqrt();
                        if r2 > 1e-6 {
                            let phi = (-az_ / r2).clamp(-1.0, 1.0).acos();
                            let kb = ((phi / PI * SLAB_AZ as f32) as usize).min(SLAB_AZ - 1);
                            for c in 0..3 {
                                az[bin][kb][c] += wt[c];
                            }
                            azm[bin][kb][0] += m;
                            azm[bin][kb][1] += m * th;
                            azm[bin][kb][2] += m * th * th;
                        }
                    }
                    let h = 2.0 * r() - 1.0;
                    let rr = [r(), r(), r(), r()];
                    let (wn, f) = self.sample(sigma, u, scale(w, -1.0), h, rr);
                    for c in 0..3 {
                        wt[c] *= f[c];
                    }
                    w = normalize(wn);
                    // Russian roulette on faint photons (unbiased).
                    let m = wt[0].max(wt[1]).max(wt[2]);
                    if m < 0.05 {
                        let q = m / 0.05;
                        if r() >= q {
                            break;
                        }
                        wt = wt.map(|x| x / q);
                    }
                }
            }
            (fwd, back, mom, az, azm)
        });
        let norm = SLAB_BINS as f32 / SLAB_DEPTH / SLAB_PHOTONS as f32;
        let mut out = Slab { fwd: [[0.0; 3]; SLAB_BINS], back: [[0.0; 3]; SLAB_BINS], ang: [[0.0; 4]; SLAB_BINS], az: [[[0.0; 3]; SLAB_AZ]; SLAB_BINS], azth: [[[0.0; 2]; SLAB_AZ]; SLAB_BINS] };
        let mut mom = [[0.0f32; 6]; SLAB_BINS];
        let mut azm = [[[0.0f32; 3]; SLAB_AZ]; SLAB_BINS];
        for (f, b, mo, a, am) in &parts {
            for i in 0..SLAB_BINS {
                for k in 0..SLAB_AZ {
                    for c in 0..3 {
                        out.az[i][k][c] += a[i][k][c] * norm;
                        azm[i][k][c] += am[i][k][c];
                    }
                }
                for c in 0..3 {
                    out.fwd[i][c] += f[i][c] * norm;
                    out.back[i][c] += b[i][c] * norm;
                }
                for k in 0..6 {
                    mom[i][k] += mo[i][k];
                }
            }
        }
        for (o, m) in out.azth.iter_mut().zip(&azm) {
            for (o, m) in o.iter_mut().zip(m) {
                if m[0] > 0.0 {
                    let mean = m[1] / m[0];
                    *o = [mean, (m[2] / m[0] - mean * mean).max(0.0)];
                }
            }
        }
        for (a, m) in out.ang.iter_mut().zip(&mom) {
            for (j, o) in [0usize, 3].into_iter().enumerate() {
                if m[o] > 0.0 {
                    let mean = m[o + 1] / m[o];
                    a[2 * j] = mean;
                    a[2 * j + 1] = (m[o + 2] / m[o] - mean * mean).max(0.0);
                }
            }
        }
        out
    }

    /// Attenuation A_0..A_3 (A_3: residual p >= 3).
    fn ap(&self, sigma_a: [f32; 3], sin_to: f32, cos_to: f32, h: f32) -> [[f32; 3]; 4] {
        let cos_go = safe_sqrt(1.0 - h * h);
        let f = fr_dielectric(cos_to * cos_go, self.eta);
        let sin_tt = sin_to / self.eta;
        let cos_tt = safe_sqrt(1.0 - sin_tt * sin_tt).max(1e-4);
        let etap = safe_sqrt(self.eta * self.eta - sin_to * sin_to) / cos_to.max(1e-4);
        let sin_gt = (h / etap).clamp(-1.0, 1.0);
        let cos_gt = safe_sqrt(1.0 - sin_gt * sin_gt);
        let t = sigma_a.map(|s| (-s * (2.0 * cos_gt / cos_tt)).exp());
        let mut ap = [[0.0f32; 3]; 4];
        for c in 0..3 {
            ap[0][c] = f;
            ap[1][c] = (1.0 - f) * (1.0 - f) * t[c];
            ap[2][c] = ap[1][c] * t[c] * f;
            ap[3][c] = ap[2][c] * f * t[c] / (1.0 - t[c] * f).max(1e-4);
        }
        ap
    }

    /// Scattering times cosine for light direction `wi` and view `wo`
    /// (both unit, towards light/camera), tangent `u`, offset `h`.
    #[cfg(test)]
    #[allow(clippy::needless_range_loop)]
    fn eval(&self, sigma_a: [f32; 3], u: Vec3, wo: Vec3, wi: Vec3, h: f32) -> [f32; 3] {
        let v = self.view(sigma_a, u, wo, h);
        self.eval_view(&v, sigma_a, u, wi)
    }

    /// Everything of [`Fibre::eval`] that depends only on the view and the
    /// fibre offset (computed once per fragment, reused for every light).
    fn view(&self, sigma_a: [f32; 3], u: Vec3, wo: Vec3, h: f32) -> FibreView {
        let sin_to = dot(wo, u).clamp(-1.0, 1.0);
        let cos_to = safe_sqrt(1.0 - sin_to * sin_to);
        // Normal plane frame with wo at azimuth 0.
        let mut y = sub(wo, scale(u, sin_to));
        if length(y) < 1e-5 {
            y = if u[0].abs() < 0.9 { cross(u, [1.0, 0.0, 0.0]) } else { cross(u, [0.0, 1.0, 0.0]) };
        }
        let y = normalize(y);
        let z = cross(u, y);
        let h = h.clamp(-0.999, 0.999);
        let ap = if self.model == HairModel::Physical { self.ap(sigma_a, sin_to, cos_to, h) } else { [[0.0; 3]; 4] };
        let gamma_o = h.asin();
        let etap = safe_sqrt(self.eta * self.eta - sin_to * sin_to) / cos_to.max(1e-4);
        let gamma_t = (h / etap).clamp(-1.0, 1.0).asin();
        let tilt = [
            (sin_to * self.cos2k[1] - cos_to * self.sin2k[1], (cos_to * self.cos2k[1] + sin_to * self.sin2k[1]).abs()),
            (sin_to * self.cos2k[0] + cos_to * self.sin2k[0], (cos_to * self.cos2k[0] - sin_to * self.sin2k[0]).abs()),
            (sin_to * self.cos2k[2] + cos_to * self.sin2k[2], (cos_to * self.cos2k[2] - sin_to * self.sin2k[2]).abs()),
        ];
        FibreView { sin_to, cos_to, y, z, ap, gamma_o, gamma_t, tilt }
    }

    /// Scattering times cosine towards the light `wi` for a prepared view.
    #[allow(clippy::needless_range_loop)]
    fn eval_view(&self, v: &FibreView, sigma_a: [f32; 3], u: Vec3, wi: Vec3) -> [f32; 3] {
        let sin_ti = dot(wi, u).clamp(-1.0, 1.0);
        let cos_ti = safe_sqrt(1.0 - sin_ti * sin_ti);
        if self.model == HairModel::KajiyaKay {
            // Diffuse ~ sin(T, L); specular around the reflection cone.
            let base = sigma_a.map(|s| (-2.0 * s).exp());
            let diff = cos_ti * 0.25 / PI;
            let spec_cos = (cos_ti * v.cos_to - sin_ti * v.sin_to).max(0.0);
            let spec = 0.06 * spec_cos.powf(60.0) * cos_ti;
            return [0, 1, 2].map(|c| base[c] * diff + spec);
        }
        let phi = dot(wi, v.z).atan2(dot(wi, v.y));
        let mut out = [0.0f32; 3];
        for p in 0..3 {
            let (sp, cp) = v.tilt[p];
            let m = self.mp_lobe(cos_ti, cp, sin_ti, sp, p);
            let big_phi = 2.0 * p as f32 * v.gamma_t - 2.0 * v.gamma_o + p as f32 * PI;
            let mut d = phi - big_phi;
            while d > PI {
                d -= 2.0 * PI;
            }
            while d < -PI {
                d += 2.0 * PI;
            }
            let n = logistic(d, self.s) * self.trim_norm;
            for c in 0..3 {
                out[c] += m * v.ap[p][c] * n;
            }
        }
        let m3 = self.mp_lobe(cos_ti, v.cos_to, sin_ti, v.sin_to, 3);
        for c in 0..3 {
            out[c] += m3 * v.ap[3][c] / (2.0 * PI);
        }
        out
    }

    /// Sum of [`Fibre::eval_view`] over several offsets of one fibre (same
    /// view): M_p and the azimuth do not depend on the offset, so they are
    /// computed once per light and only A_p N_p runs per offset.
    #[allow(clippy::needless_range_loop)]
    fn eval_views(&self, vs: &[FibreView], sigma_a: [f32; 3], u: Vec3, wi: Vec3) -> [f32; 3] {
        let Some(v0) = vs.first() else { return [0.0; 3] };
        if self.model == HairModel::KajiyaKay {
            return vs.iter().fold([0.0; 3], |acc, v| add(acc, self.eval_view(v, sigma_a, u, wi)));
        }
        let sin_ti = dot(wi, u).clamp(-1.0, 1.0);
        let cos_ti = safe_sqrt(1.0 - sin_ti * sin_ti);
        let phi = dot(wi, v0.z).atan2(dot(wi, v0.y));
        let mut m = [0.0f32; 4];
        for p in 0..3 {
            let (sp, cp) = v0.tilt[p];
            m[p] = self.mp_lobe(cos_ti, cp, sin_ti, sp, p);
        }
        m[3] = self.mp_lobe(cos_ti, v0.cos_to, sin_ti, v0.sin_to, 3) / (2.0 * PI);
        let mut out = [0.0f32; 3];
        for v in vs {
            for p in 0..3 {
                let big_phi = 2.0 * p as f32 * v.gamma_t - 2.0 * v.gamma_o + p as f32 * PI;
                let mut d = phi - big_phi;
                while d > PI {
                    d -= 2.0 * PI;
                }
                while d < -PI {
                    d += 2.0 * PI;
                }
                let w = m[p] * logistic(d, self.s) * self.trim_norm;
                for c in 0..3 {
                    out[c] += w * v.ap[p][c];
                }
            }
            for c in 0..3 {
                out[c] += m[3] * v.ap[3][c];
            }
        }
        out
    }

    /// d'Eon's M_p for lobe `p` with its constant factors precomputed.
    fn mp_lobe(&self, cos_ti: f32, cos_to: f32, sin_ti: f32, sin_to: f32, p: usize) -> f32 {
        let iv = self.inv_v[p];
        let a = cos_ti * cos_to * iv;
        let b = sin_ti * sin_to * iv;
        if self.v[p] <= 0.1 {
            (log_i0(a) - b + self.mp_const[p]).exp()
        } else {
            (-b).exp() * i0(a) * self.mp_const[p]
        }
    }

    /// Surface reflection A_0 at `wo` (white), for ambient light.
    fn albedo_r(&self, u: Vec3, wo: Vec3, h: f32) -> f32 {
        if self.model == HairModel::KajiyaKay {
            return 0.04;
        }
        let sin_to = dot(wo, u).clamp(-1.0, 1.0);
        let cos_to = safe_sqrt(1.0 - sin_to * sin_to);
        let cos_go = safe_sqrt(1.0 - h * h);
        fr_dielectric(cos_to * cos_go, self.eta)
    }

}

// ---------------------------------------------------------------- utilities

fn hash32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

fn hash01(a: u32, b: u32) -> f32 {
    (hash32(a ^ hash32(b.wrapping_add(0x9e37_79b9))) >> 8) as f32 / (1u32 << 24) as f32
}

fn srgb8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp3(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

fn mul3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}

/// Smooth vertex normals.
fn smooth_normals(pos: &[Point3], tris: &[[u32; 3]]) -> Vec<Vec3> {
    let mut n = vec![[0.0f32; 3]; pos.len()];
    for t in tris {
        let (a, b, c) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
        let f = cross(sub(b, a), sub(c, a));
        for &v in t {
            n[v as usize] = add(n[v as usize], f);
        }
    }
    n.into_iter().map(normalize).collect()
}

/// Flattened strands of every group.
struct Flat {
    pos: Vec<Point3>,
    radius: Vec<f32>,
    tangent: Vec<Vec3>,
    /// Per point: strand id (global) and group.
    strand: Vec<u32>,
    group: Vec<u16>,
    /// Segment start points (the segment is `i, i + 1`).
    segs: Vec<u32>,
    /// Per strand absorption.
    sigma: Vec<[f32; 3]>,
}

fn flatten(scene: &Scene) -> Flat {
    let mut f = Flat {
        pos: Vec::new(),
        radius: Vec::new(),
        tangent: Vec::new(),
        strand: Vec::new(),
        group: Vec::new(),
        segs: Vec::new(),
        sigma: Vec::new(),
    };
    for (g, s) in scene.hair.iter().enumerate() {
        for k in 0..s.offsets.len().saturating_sub(1) {
            let (a, b) = (s.offsets[k] as usize, s.offsets[k + 1] as usize);
            if b > s.positions.len() || b < a + 2 {
                continue;
            }
            let sid = f.sigma.len() as u32;
            let j = if s.material.random_color > 0.0 {
                1.0 + s.material.random_color * (hash01(sid, 0x51) - 0.5)
            } else {
                1.0
            };
            let base_sigma = s.sigma_a.get(k).copied().unwrap_or(s.material.sigma_a);
            f.sigma.push(base_sigma.map(|x| x * j));
            let base = f.pos.len() as u32;
            for i in a..b {
                let p = s.positions[i];
                let prev = s.positions[if i > a { i - 1 } else { i }];
                let next = s.positions[if i + 1 < b { i + 1 } else { i }];
                f.pos.push(p);
                f.radius.push(s.radius.get(i).copied().unwrap_or(4e-5).max(0.0));
                f.tangent.push(normalize(sub(next, prev)));
                f.strand.push(sid);
                f.group.push(g as u16);
            }
            for i in 0..(b - a - 1) as u32 {
                f.segs.push(base + i);
            }
        }
    }
    f
}

// ---------------------------------------------------------------- deep opacity maps

/// Layer boundaries behind the first hair, metres.
/// Optical depth standing for an opaque blocker.
const OPAQUE_O: f32 = 60.0;

const LAYERS: [f32; NL] = [0.002, 0.006, 0.014, 0.03, 0.06, 0.12, 0.25, 1.0e3];
const NL: usize = 8;

/// An opaque surface facing a dome map's direction, at one texel.
#[derive(Clone, Copy, Debug)]
struct Surf {
    z: f32,
    albedo: [f32; 3],
    n: Vec3,
}

const NO_SURF: Surf = Surf { z: f32::INFINITY, albedo: [0.0; 3], n: [0.0; 3] };

struct DeepMap {
    dir: Vec3,
    right: Vec3,
    up: Vec3,
    center: Point3,
    half: f32,
    res: usize,
    texel: f32,
    z0: Vec<f32>,
    zop: Vec<f32>,
    layers: Vec<[f32; NL]>,
    /// Dome maps only: per texel, the two nearest dome-facing opaque
    /// surfaces' albedo and unit normal (empty for light maps), then their
    /// outgoing radiance (see [`DeepMap::light_bounce`]).
    surf: Vec<[Surf; 2]>,
    bounce: Vec<[[f32; 3]; 2]>,
}

impl DeepMap {
    fn depth(&self, p: Point3) -> f32 {
        -dot(sub(p, self.center), self.dir)
    }
    fn uv(&self, p: Point3) -> (f32, f32) {
        let d = sub(p, self.center);
        let s = self.res as f32 / (2.0 * self.half);
        ((dot(d, self.right) + self.half) * s, (dot(d, self.up) + self.half) * s)
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        dir: Vec3,
        center: Point3,
        half: f32,
        res: usize,
        flat: &Flat,
        fibres: &[Fibre],
        meshes: &[MeshItem],
        cards: &[CardSet],
        with_surf: bool,
    ) -> DeepMap {
        let dir = normalize(dir);
        let a = if dir[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
        let right = normalize(cross(a, dir));
        let up = cross(dir, right);
        let mut m = DeepMap {
            dir,
            right,
            up,
            center,
            half,
            res,
            texel: 2.0 * half / res as f32,
            z0: vec![f32::INFINITY; res * res],
            zop: vec![f32::INFINITY; res * res],
            layers: vec![[0.0; NL]; res * res],
            surf: if with_surf { vec![[NO_SURF; 2]; res * res] } else { Vec::new() },
            bounce: Vec::new(),
        };
        // Opaque depth.
        for it in meshes {
            let sp: Vec<[f32; 3]> = it
                .pos
                .iter()
                .map(|&p| {
                    let (u, v) = m.uv(p);
                    [u, v, m.depth(p)]
                })
                .collect();
            for t in it.tris {
                let (a, b, c) = (sp[t[0] as usize], sp[t[1] as usize], sp[t[2] as usize]);
                // Faces whose outward normal (counter-clockwise winding)
                // points at the dome: the surfaces a point looking that way
                // can see; the two nearest per texel, a few texels apart.
                let (pa, pb, pc) = (it.pos[t[0] as usize], it.pos[t[1] as usize], it.pos[t[2] as usize]);
                let n = normalize(cross(sub(pb, pa), sub(pc, pa)));
                let facing = dot(n, m.dir) > 0.0;
                let gap = 3.0 * m.texel;
                raster_tri(a, b, c, 0, res, 0, res, |x, y, w0, w1, w2| {
                    let z = a[2] * w0 + b[2] * w1 + c[2] * w2;
                    let k = y * res + x;
                    if z < m.zop[k] {
                        m.zop[k] = z;
                    }
                    if with_surf && facing {
                        let new = Surf { z, albedo: it.albedo, n };
                        let l = &mut m.surf[k];
                        if z < l[0].z {
                            if l[0].z - z > gap {
                                l[1] = l[0];
                            }
                            l[0] = new;
                        } else if z - l[0].z > gap && z < l[1].z {
                            l[1] = new;
                        }
                    }
                });
            }
        }
        // Hair samples along every segment (step <= one texel).
        let visit = |m: &mut DeepMap, pass: u8| {
            for &s in &flat.segs {
                let (i, j) = (s as usize, s as usize + 1);
                let (p, q) = (flat.pos[i], flat.pos[j]);
                let (pu, pv) = m.uv(p);
                let (qu, qv) = m.uv(q);
                let len_tx = ((qu - pu).powi(2) + (qv - pv).powi(2)).sqrt();
                let n = len_tx.ceil().max(1.0) as usize;
                let step = len_tx / n as f32;
                let g = flat.group[i] as usize;
                let kappa = fibres[g].kappa;
                let (zp, zq) = (m.depth(p), m.depth(q));
                for k in 0..n {
                    let t = (k as f32 + 0.5) / n as f32;
                    let (u, v) = (lerp(pu, qu, t), lerp(pv, qv, t));
                    if u < 0.0 || v < 0.0 || u >= res as f32 || v >= res as f32 {
                        continue;
                    }
                    let tx = (v as usize) * res + u as usize;
                    let z = lerp(zp, zq, t);
                    if pass == 0 {
                        if z < m.z0[tx] {
                            m.z0[tx] = z;
                        }
                    } else {
                        let r = lerp(flat.radius[i], flat.radius[j], t);
                        let cov = (2.0 * r / m.texel).min(1.0) * step.min(1.0) * kappa;
                        let rel = z - m.z0[tx];
                        let l = &mut m.layers[tx];
                        for (b, &d) in LAYERS.iter().enumerate() {
                            if rel <= d {
                                l[b] += cov;
                            }
                        }
                    }
                }
            }
        };
        // Cards: their triangles with the texture's coverage.
        let card_pass = |m: &mut DeepMap, pass: u8| {
            for cs in cards {
                let sp: Vec<[f32; 3]> = cs
                    .pos
                    .iter()
                    .map(|&p| {
                        let (u, v) = m.uv(p);
                        [u, v, m.depth(p)]
                    })
                    .collect();
                for t in cs.tris {
                    let (i0, i1, i2) = (t[0] as usize, t[1] as usize, t[2] as usize);
                    if i0.max(i1).max(i2) >= sp.len() || i0.max(i1).max(i2) >= cs.uvs.len() {
                        continue;
                    }
                    let (a, b, c) = (sp[i0], sp[i1], sp[i2]);
                    let (ua, ub, uc) = (cs.uvs[i0], cs.uvs[i1], cs.uvs[i2]);
                    raster_tri(a, b, c, 0, res, 0, res, |x, y, w0, w1, w2| {
                        let z = a[2] * w0 + b[2] * w1 + c[2] * w2;
                        let k = y * res + x;
                        let uv = [ua[0] * w0 + ub[0] * w1 + uc[0] * w2, ua[1] * w0 + ub[1] * w1 + uc[1] * w2];
                        let cov = cs.alpha.sample(uv);
                        if cov <= 0.01 {
                            return;
                        }
                        if pass == 0 {
                            if z < m.z0[k] {
                                m.z0[k] = z;
                            }
                        } else {
                            let rel = z - m.z0[k];
                            let l = &mut m.layers[k];
                            for (bi, &d) in LAYERS.iter().enumerate() {
                                if rel <= d {
                                    l[bi] += cov;
                                }
                            }
                        }
                    });
                }
            }
        };
        visit(&mut m, 0);
        card_pass(&mut m, 0);
        visit(&mut m, 1);
        card_pass(&mut m, 1);
        m
    }

    /// Optical depth at texel (x, y) and depth z (opaque: OPAQUE_O).
    fn texel_o(&self, x: usize, y: usize, z: f32, op_bias: f32) -> f32 {
        let k = y * self.res + x;
        if z > self.zop[k] + op_bias {
            return OPAQUE_O;
        }
        self.texel_hair(k, z)
    }

    /// Hair optical depth at texel `k` down to depth `z` (meshes ignored).
    fn texel_hair(&self, k: usize, z: f32) -> f32 {
        let z0 = self.z0[k];
        if !z0.is_finite() || z <= z0 {
            return 0.0;
        }
        let rel = z - z0;
        let l = &self.layers[k];
        let mut prev_d = 0.0;
        let mut prev_o = 0.0;
        let mut o = l[NL - 1];
        for b in 0..NL {
            if rel <= LAYERS[b] {
                let t = (rel - prev_d) / (LAYERS[b] - prev_d);
                o = lerp(prev_o, l[b], t);
                break;
            }
            prev_d = LAYERS[b];
            prev_o = l[b];
        }
        o
    }

    /// Transmittance and optical depth (expected number of fibres crossed)
    /// towards the light at `p`, bilinear over texels.
    fn lookup(&self, p: Point3, op_bias: f32) -> (f32, f32) {
        let (u, v) = self.uv(p);
        let z = self.depth(p);
        let (u, v) = (u - 0.5, v - 0.5);
        if u < 0.0 || v < 0.0 || u >= (self.res - 1) as f32 || v >= (self.res - 1) as f32 {
            return (1.0, 0.0);
        }
        let (x0, y0) = (u as usize, v as usize);
        let (fx, fy) = (u - x0 as f32, v - y0 as f32);
        let o = [
            self.texel_o(x0, y0, z, op_bias),
            self.texel_o(x0 + 1, y0, z, op_bias),
            self.texel_o(x0, y0 + 1, z, op_bias),
            self.texel_o(x0 + 1, y0 + 1, z, op_bias),
        ];
        let t = o.map(|x| (-x).exp());
        (lerp(lerp(t[0], t[1], fx), lerp(t[2], t[3], fx), fy), lerp(lerp(o[0], o[1], fx), lerp(o[2], o[3], fx), fy))
    }

    /// Fills `bounce`: the radiance each texel's first opaque surface sends
    /// back towards the dome side, lit by `lights` (shadowed by their maps)
    /// and by the uniform `ambient`. One diffuse bounce, so hair and meshes
    /// facing a lit surface (shoulders below a ponytail, the head under
    /// the fringe) receive its light like Cycles' path tracing.
    fn light_bounce(&mut self, lights: &[(Light, Vec3)], maps: &[Option<DeepMap>], ambient: [f32; 3], bias: f32) {
        if self.surf.is_empty() {
            return;
        }
        let mut out = vec![[[0.0f32; 3]; 2]; self.res * self.res];
        for (k, o) in out.iter_mut().enumerate() {
            for (layer, sf) in o.iter_mut().zip(self.surf[k]) {
                if !sf.z.is_finite() {
                    continue;
                }
                let (x, y) = (k % self.res, k / self.res);
                let (xw, yw) = ((x as f32 + 0.5) * self.texel - self.half, (y as f32 + 0.5) * self.texel - self.half);
                let q = add(add(self.center, add(scale(self.right, xw), scale(self.up, yw))), scale(self.dir, -sf.z));
                let qo = add(q, scale(sf.n, bias));
                let mut e = ambient;
                for ((l, d), mp) in lights.iter().zip(maps) {
                    let cos = dot(sf.n, *d);
                    if cos <= 0.0 {
                        continue;
                    }
                    let t = mp.as_ref().map_or(1.0, |m| m.transmit(qo, bias));
                    e = add(e, scale(l.rgb, cos * t / PI));
                }
                *layer = mul3(sf.albedo, e);
            }
        }
        self.bounce = out;
    }

    /// Radiance arriving at `p` from this dome direction: the uniform
    /// environment attenuated by the hair in between, or, where an opaque
    /// surface blocks the way, that surface's bounce. The surface `p`
    /// sees faces it, so it comes from the antipodal map `anti` (the first
    /// opaque surface seen from the opposite side, if it lies beyond `p`);
    /// otherwise it is unknown to one depth layer and counts as dark.
    fn env(&self, anti: &DeepMap, p: Point3, op_bias: f32, ambient: [f32; 3]) -> [f32; 3] {
        let (u, v) = self.uv(p);
        let z = self.depth(p);
        let (u, v) = (u - 0.5, v - 0.5);
        if u < 0.0 || v < 0.0 || u >= (self.res - 1) as f32 || v >= (self.res - 1) as f32 {
            return ambient;
        }
        let (x0, y0) = (u as usize, v as usize);
        let (fx, fy) = (u - x0 as f32, v - y0 as f32);
        let mut seen: Option<[f32; 3]> = None;
        let mut one = |x: usize, y: usize| -> [f32; 3] {
            let k = y * self.res + x;
            if z > self.zop[k] + op_bias {
                *seen.get_or_insert_with(|| anti.seen_surface(p, op_bias))
            } else {
                scale(ambient, (-self.texel_o(x, y, z, op_bias)).exp())
            }
        };
        let (a, b, c, d) = (one(x0, y0), one(x0 + 1, y0), one(x0, y0 + 1), one(x0 + 1, y0 + 1));
        lerp3(lerp3(a, b, fx), lerp3(c, d, fx), fy)
    }

    /// Bounce radiance of the first opaque surface seen from this map's
    /// side at `p`'s texel, if it lies beyond `p` (towards the dome),
    /// attenuated by the hair between; dark otherwise.
    fn seen_surface(&self, p: Point3, op_bias: f32) -> [f32; 3] {
        if self.bounce.is_empty() {
            return [0.0; 3];
        }
        let (u, v) = self.uv(p);
        if u < 0.0 || v < 0.0 || u >= self.res as f32 || v >= self.res as f32 {
            return [0.0; 3];
        }
        let (x, y) = (u as usize, v as usize);
        let k = y * self.res + x;
        let z = self.depth(p);
        // Depth grows away from this map's dome, i.e. along the direction
        // `p` looks in: `p` sees the nearest dome-facing surface beyond it
        // (the second layer when the first is behind `p`, e.g. a ponytail
        // under the head looking down at the shoulders).
        for (sf, b) in self.surf[k].iter().zip(&self.bounce[k]) {
            if sf.z.is_finite() && sf.z > z + op_bias {
                let o = (self.texel_hair(k, sf.z) - self.texel_hair(k, z)).clamp(0.0, OPAQUE_O);
                return scale(*b, (-o).exp());
            }
        }
        [0.0; 3]
    }

    /// Transmittance towards the light at `p` (bilinear over texels).
    fn transmit(&self, p: Point3, op_bias: f32) -> f32 {
        let (u, v) = self.uv(p);
        let z = self.depth(p);
        let (u, v) = (u - 0.5, v - 0.5);
        if u < 0.0 || v < 0.0 || u >= (self.res - 1) as f32 || v >= (self.res - 1) as f32 {
            return 1.0;
        }
        let (x0, y0) = (u as usize, v as usize);
        let (fx, fy) = (u - x0 as f32, v - y0 as f32);
        let a = (-self.texel_o(x0, y0, z, op_bias)).exp();
        let b = (-self.texel_o(x0 + 1, y0, z, op_bias)).exp();
        let c = (-self.texel_o(x0, y0 + 1, z, op_bias)).exp();
        let d = (-self.texel_o(x0 + 1, y0 + 1, z, op_bias)).exp();
        lerp(lerp(a, b, fx), lerp(c, d, fx), fy)
    }
}

/// Rasterises a screen triangle (x, y in pixels, any winding) over rows
/// `y0..y1`, calling `f(x, y, w0, w1, w2)` with screen-space barycentrics.
#[allow(clippy::too_many_arguments)]
fn raster_tri(a: [f32; 3], b: [f32; 3], c: [f32; 3], x0: usize, x1: usize, y0: usize, y1: usize, mut f: impl FnMut(usize, usize, f32, f32, f32)) {
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area.abs() < 1e-12 || !area.is_finite() {
        return;
    }
    let minx = a[0].min(b[0]).min(c[0]).floor().max(x0 as f32);
    let maxx = a[0].max(b[0]).max(c[0]).ceil().min(x1 as f32 - 1.0);
    let miny = a[1].min(b[1]).min(c[1]).floor().max(y0 as f32);
    let maxy = a[1].max(b[1]).max(c[1]).ceil().min(y1 as f32 - 1.0);
    if maxx < minx || maxy < miny {
        return;
    }
    let inv = 1.0 / area;
    for py in miny as usize..=maxy as usize {
        let fy = py as f32 + 0.5;
        for px in minx as usize..=maxx as usize {
            let fx = px as f32 + 0.5;
            let w0 = ((b[0] - fx) * (c[1] - fy) - (b[1] - fy) * (c[0] - fx)) * inv;
            let w1 = ((c[0] - fx) * (a[1] - fy) - (c[1] - fy) * (a[0] - fx)) * inv;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            f(px, py, w0, w1, w2);
        }
    }
}

// ---------------------------------------------------------------- main pass

struct Proj {
    r: Vec3,
    u: Vec3,
    f: Vec3,
    eye: Point3,
    focal: f32,
    w: f32,
    h: f32,
}

impl Proj {
    fn new(c: &Camera, ss: usize) -> Proj {
        let f = normalize(sub(c.target, c.eye));
        let r = normalize(cross(f, c.up));
        let u = cross(r, f);
        let h = (c.height * ss) as f32;
        Proj {
            r,
            u,
            f,
            eye: c.eye,
            focal: 0.5 * h / (0.5 * c.fov_deg.to_radians()).tan(),
            w: (c.width * ss) as f32,
            h,
        }
    }
    fn project(&self, p: Point3) -> [f32; 3] {
        let d = sub(p, self.eye);
        let z = dot(d, self.f);
        let zz = z.max(1e-4);
        [0.5 * self.w + self.focal * dot(d, self.r) / zz, 0.5 * self.h - self.focal * dot(d, self.u) / zz, z]
    }
    /// World point at sub-pixel centre (x, y) and view depth z.
    fn unproject(&self, x: f32, y: f32, z: f32) -> Point3 {
        let rx = (x - 0.5 * self.w) / self.focal * z;
        let ry = (0.5 * self.h - y) / self.focal * z;
        add(self.eye, add(scale(self.f, z), add(scale(self.r, rx), scale(self.u, ry))))
    }
}

#[derive(Clone, Copy)]
struct Frag {
    z: f32,
    /// Segment index (hair) or triangle index (mesh).
    prim: u32,
    a: f32,
    b: f32,
    /// Coverage (hair).
    alpha: f32,
    item: u16,
    /// 0 background, 1 hair, 2 mesh, 3 card.
    kind: u8,
}

const EMPTY: Frag = Frag { z: f32::INFINITY, prim: 0, a: 0.0, b: 0.0, alpha: 0.0, item: 0, kind: 0 };

/// Fibre offsets averaged when one sample covers a whole strand (or a
/// card texel stands for many): 12 midpoints of h over [-1, 1].
/// Fewer offsets alias the azimuthal lobes (each offset sends R, TT and TRT
/// to its own narrow azimuth), which shows as broad shading bands against
/// Cycles, which integrates over h.
const FIBRE_HS: [f32; NH] = [
    -11.0 / 12.0, -9.0 / 12.0, -7.0 / 12.0, -5.0 / 12.0, -3.0 / 12.0, -1.0 / 12.0,
    1.0 / 12.0, 3.0 / 12.0, 5.0 / 12.0, 7.0 / 12.0, 9.0 / 12.0, 11.0 / 12.0,
];
const NH: usize = 12;

/// Hair fragments kept per sub-sample (nearest first), composited front
/// to back with their coverage.
const K: usize = 4;

/// One sub-sample's hair fragments: the `K` nearest, plus everything
/// farther folded into one transmittance and its nearest fragment.
#[derive(Clone, Copy)]
struct Px {
    f: [Frag; K],
    rep: Frag,
    rest: f32,
}

const EMPTY_PX: Px = Px { f: [EMPTY; K], rep: EMPTY, rest: 1.0 };

impl Px {
    fn overflow(&mut self, o: Frag) {
        self.rest *= 1.0 - o.alpha;
        if o.z < self.rep.z {
            self.rep = o;
        }
    }
}

const NEAR: f32 = 0.01;

/// Inserts a blended fragment, nearest first; what falls off the end is
/// folded into the sample's remainder.
fn kb_insert(px: &mut Px, fr: Frag) {
    let Some(pos) = px.f.iter().position(|f| fr.z < f.z) else {
        px.overflow(fr);
        return;
    };
    if px.f[K - 1].kind != 0 {
        let out = px.f[K - 1];
        px.overflow(out);
    }
    for i in (pos + 1..K).rev() {
        px.f[i] = px.f[i - 1];
    }
    px.f[pos] = fr;
}

/// Rasterises one tapered capsule (screen space, sub-pixels) into `buf`
/// rows `y0..y1`.
#[allow(clippy::too_many_arguments)]
fn raster_capsule(
    buf: &mut [Px],
    opz: &[f32],
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    a: [f32; 3],
    b: [f32; 3],
    ra: f32,
    rb: f32,
    seg: u32,
    last: bool,
) {
    // Drawn radius at least half a sub-pixel; the rest is coverage.
    let (da, db) = (ra.max(0.5), rb.max(0.5));
    let rmax = da.max(db);
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let len = len2.sqrt();
    let tw = x1 - x0;
    let plot = |x: i64, y: i64, buf: &mut [Px]| {
        if x < x0 as i64 || x >= x1 as i64 || y < y0 as i64 || y >= y1 as i64 {
            return;
        }
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let t_raw = if len2 > 1e-12 { ((px - a[0]) * dx + (py - a[1]) * dy) / len2 } else { 0.0 };
        // Half-open segments (no caps at joints, so a strand never covers
        // a sample twice); the tip keeps its cap.
        if t_raw < 0.0 || (t_raw >= 1.0 && !(last && t_raw <= 1.0 + 1e-3)) {
            return;
        }
        let t = t_raw.clamp(0.0, 1.0);
        let (qx, qy) = (a[0] + dx * t, a[1] + dy * t);
        let (ex, ey) = (px - qx, py - qy);
        let d2 = ex * ex + ey * ey;
        let rd = lerp(da, db, t);
        if d2 > rd * rd {
            return;
        }
        let rt = lerp(ra, rb, t);
        let alpha = (rt / rd).min(1.0);
        // A zero-radius point (a tapered tip) covers nothing.
        if alpha <= 0.0 {
            return;
        }
        let z = lerp(a[2], b[2], t);
        let k = (y as usize - y0) * tw + (x as usize - x0);
        if z >= opz[k] {
            return;
        }
        let side = if len > 1e-6 { (dx * ey - dy * ex).signum() } else { 1.0 };
        let fr = Frag { z, prim: seg, a: t, b: side * d2.sqrt() / rd, alpha, item: 0, kind: 1 };
        kb_insert(&mut buf[k], fr);
    };
    if dx.abs() >= dy.abs() {
        let (xa, xb) = if a[0] <= b[0] { (a, b) } else { (b, a) };
        let x_lo = (xa[0] - rmax).floor() as i64;
        let x_hi = (xb[0] + rmax).ceil() as i64;
        let slope = if dx.abs() > 1e-9 { dy / dx } else { 0.0 };
        // Sample centres sit at +0.5: only rows whose centre can be within
        // the (slanted) radius of the line at this column.
        let half = rmax * (1.0 + slope * slope).sqrt() + 0.5 * slope.abs() + 1e-3;
        for x in x_lo.max(x0 as i64)..=x_hi.min(x1 as i64 - 1) {
            let xc = (x as f32 + 0.5).clamp(xa[0], xb[0]);
            let yc = xa[1] + (xc - xa[0]) * slope;
            let ylo = ((yc - half - 0.5).ceil() as i64).max(y0 as i64);
            let yhi = ((yc + half - 0.5).floor() as i64).min(y1 as i64 - 1);
            for y in ylo..=yhi {
                plot(x, y, buf);
            }
        }
    } else {
        let (ya, yb) = if a[1] <= b[1] { (a, b) } else { (b, a) };
        let y_lo = ((ya[1] - rmax).floor() as i64).max(y0 as i64);
        let y_hi = ((yb[1] + rmax).ceil() as i64).min(y1 as i64 - 1);
        let slope = if dy.abs() > 1e-9 { dx / dy } else { 0.0 };
        let half = rmax * (1.0 + slope * slope).sqrt() + 0.5 * slope.abs() + 1e-3;
        for y in y_lo..=y_hi {
            let yc = (y as f32 + 0.5).clamp(ya[1], yb[1]);
            let xc = ya[0] + (yc - ya[1]) * slope;
            let xlo = ((xc - half - 0.5).ceil() as i64).max(x0 as i64);
            let xhi = ((xc + half - 0.5).floor() as i64).min(x1 as i64 - 1);
            for x in xlo..=xhi {
                plot(x, y, buf);
            }
        }
    }
}

/// Bounding sphere of everything drawn.
fn bounds(scene: &Scene, flat: &Flat) -> (Point3, f32) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    let mut grow = |p: Point3| {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    };
    for m in &scene.meshes {
        m.pos.iter().for_each(|&p| grow(p));
    }
    flat.pos.iter().for_each(|&p| grow(p));
    for c in &scene.cards {
        c.pos.iter().for_each(|&p| grow(p));
    }
    if !lo[0].is_finite() {
        return ([0.0; 3], 1.0);
    }
    let c = scale(add(lo, hi), 0.5);
    (c, (0.5 * length(sub(hi, lo))).max(1e-3) * 1.02)
}

/// Fixed ambient dome: 12 directions over the whole sphere (the
/// environment is uniform, so hair and meshes are lit from below too).
fn dome() -> Vec<Vec3> {
    let mut d = vec![[0.0, 1.0, 0.0]];
    for k in 0..5 {
        let a = k as f32 * 2.0 * PI / 5.0 + 0.3;
        d.push(normalize([a.cos() * 0.9, 0.45, a.sin() * 0.9]));
    }
    d.push([0.0, -1.0, 0.0]);
    for k in 0..5 {
        let a = (k as f32 + 0.5) * 2.0 * PI / 5.0 + 0.3;
        d.push(normalize([a.cos() * 0.9, -0.45, a.sin() * 0.9]));
    }
    d
}

/// Statistics of one render.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// Hair coverage per pixel (0..255, linear), `width * height`.
    pub alpha: Vec<u8>,
    // Read by hair-look's run report (experimental) and the tests; preview
    // in a lean build uses only `alpha`.
    #[cfg_attr(not(feature = "experimental"), allow(dead_code))]
    pub segments: usize,
    #[cfg_attr(not(feature = "experimental"), allow(dead_code))]
    pub strands: usize,
    #[cfg_attr(not(feature = "experimental"), allow(dead_code))]
    pub raster_ms: f64,
}

/// View-independent state: flattened strands, fibre constants and the deep
/// opacity maps (lights are fixed in world space), shared by every view.
pub struct Prepared<'a> {
    scene: &'a Scene<'a>,
    opts: Options,
    flat: Flat,
    fibres: Vec<Fibre>,
    card_fibres: Vec<Fibre>,
    lights: Vec<(Light, Vec3)>,
    maps: Vec<Option<DeepMap>>,
    dome_maps: Vec<DeepMap>,
    /// Index of each dome map's antipodal map.
    dome_anti: Vec<usize>,
    half: f32,
    /// Time to build the maps, ms (hair-look's report; unused by preview).
    #[cfg_attr(not(feature = "experimental"), allow(dead_code))]
    pub shadow_ms: f64,
}

fn par_map_mut<T: Send>(items: Vec<T>, f: impl Fn(T) + Sync + Send) {
    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        items.into_par_iter().for_each(f);
    }
    #[cfg(not(feature = "parallel"))]
    {
        items.into_iter().for_each(f);
    }
}

fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync + Send) -> Vec<R> {
    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        items.par_iter().map(f).collect()
    }
    #[cfg(not(feature = "parallel"))]
    {
        items.iter().map(f).collect()
    }
}

impl<'a> Prepared<'a> {
    /// Builds the shared state.
    pub fn new(scene: &'a Scene<'a>, opts: &Options) -> Prepared<'a> {
        let t0 = std::time::Instant::now();
        let flat = flatten(scene);
        let fibres: Vec<Fibre> = scene.hair.iter().map(|s| Fibre::new(&s.material)).collect();
        let card_fibres: Vec<Fibre> = scene.cards.iter().map(|c| Fibre::new(&c.material)).collect();
        let (center, half) = bounds(scene, &flat);
        let lights: Vec<(Light, Vec3)> = scene.lights.iter().map(|l| (*l, normalize(l.dir))).collect();
        // Every map in one parallel batch: the brightest light at full
        // resolution, the other lights at half (softer fill and rim), the
        // ambient dome at `dome_res`.
        let key = lights
            .iter()
            .enumerate()
            .max_by(|a, b| {
                let (la, lb) = (a.1 .0.rgb.iter().sum::<f32>(), b.1 .0.rgb.iter().sum::<f32>());
                la.partial_cmp(&lb).unwrap_or(std::cmp::Ordering::Equal).then(b.0.cmp(&a.0))
            })
            .map(|(i, _)| i);
        let full = opts.shadow_res.max(16);
        let mut specs: Vec<(Vec3, usize, bool)> = lights
            .iter()
            .enumerate()
            .map(|(i, (l, d))| (*d, if Some(i) == key { full } else { (full / 2).max(16) }, l.shadow))
            .collect();
        // The dome also carries one bounce off the meshes, so it is needed
        // whenever lit meshes can bounce light onto the hair.
        let with_dome = scene.ambient.iter().any(|&a| a > 0.0) || (!scene.meshes.is_empty() && !scene.lights.is_empty());
        if with_dome {
            specs.extend(dome().into_iter().map(|d| (d, opts.dome_res.max(16), true)));
        }
        let nl = lights.len();
        let specs: Vec<(usize, Vec3, usize, bool)> = specs.into_iter().enumerate().map(|(i, (d, r, on))| (i, d, r, on)).collect();
        let mut built = par_map(&specs, |&(i, d, res, on)| on.then(|| DeepMap::build(d, center, half, res, &flat, &fibres, &scene.meshes, &scene.cards, i >= nl)));
        let mut dome_maps: Vec<DeepMap> = built.split_off(nl).into_iter().flatten().collect();
        let maps = built;
        let bias = 2.0 * 2.0 * half / (opts.shadow_res.max(32) / 2) as f32;
        let ambient = scene.ambient;
        {
            let lm: Vec<&mut DeepMap> = dome_maps.iter_mut().collect();
            par_map_mut(lm, |m| m.light_bounce(&lights, &maps, ambient, bias));
        }
        let dome_anti: Vec<usize> = dome_maps
            .iter()
            .map(|m| {
                (0..dome_maps.len())
                    .min_by(|&a, &b| dot(dome_maps[a].dir, m.dir).partial_cmp(&dot(dome_maps[b].dir, m.dir)).unwrap_or(std::cmp::Ordering::Equal))
                    .unwrap_or(0)
            })
            .collect();
        Prepared { scene, opts: *opts, flat, fibres, card_fibres, lights, maps, dome_maps, dome_anti, half, shadow_ms: t0.elapsed().as_secs_f64() * 1e3 }
    }

    /// Renders one view; returns `width * height * 3` sRGB bytes.
    pub fn render(&self, cam: &Camera) -> (Vec<u8>, Stats) {
        render_prepared(self, cam)
    }
}

/// Renders the scene once (tests); returns `width * height * 3` sRGB bytes.
#[cfg(test)]
pub fn render(cam: &Camera, scene: &Scene, opts: &Options) -> (Vec<u8>, Stats) {
    Prepared::new(scene, opts).render(cam)
}

fn render_prepared(pr: &Prepared, cam: &Camera) -> (Vec<u8>, Stats) {
    let scene = pr.scene;
    let opts = &pr.opts;
    let ss = opts.ss.clamp(1, 8);
    let (flat, fibres, lights, maps, dome_maps, half) = (&pr.flat, &pr.fibres, &pr.lights, &pr.maps, &pr.dome_maps, pr.half);
    let dome_anti = &pr.dome_anti;
    let t1 = std::time::Instant::now();

    let pj = Proj::new(cam, ss);
    let (w, h) = (cam.width * ss, cam.height * ss);
    // Project points and mesh vertices once.
    let sp: Vec<[f32; 3]> = flat.pos.iter().map(|&p| pj.project(p)).collect();
    let rpx: Vec<f32> = flat
        .pos
        .iter()
        .zip(&sp)
        .zip(&flat.radius)
        .map(|((_, s), &r)| r * pj.focal / s[2].max(1e-4))
        .collect();
    let msp: Vec<Vec<[f32; 3]>> = scene.meshes.iter().map(|m| m.pos.iter().map(|&p| pj.project(p)).collect()).collect();
    let mnorm: Vec<Vec<Vec3>> = scene.meshes.iter().map(|m| smooth_normals(m.pos, m.tris)).collect();
    let csp: Vec<Vec<[f32; 3]>> = scene.cards.iter().map(|c| c.pos.iter().map(|&p| pj.project(p)).collect()).collect();
    // Tiles of sub-samples (small enough for the fragment buffers to stay
    // in cache); bin segments and triangles by their screen boxes.
    let (tw, th) = (128usize, 64usize);
    let (ntx, nty) = (w.div_ceil(tw), h.div_ceil(th));
    let nb = ntx * nty;
    let tiles_of = |lo: [f32; 2], hi: [f32; 2]| -> Option<(usize, usize, usize, usize)> {
        if hi[0] < 0.0 || hi[1] < 0.0 || lo[0] > w as f32 - 1.0 || lo[1] > h as f32 - 1.0 || hi[0] < lo[0] || hi[1] < lo[1] {
            return None;
        }
        let tx0 = (lo[0].max(0.0) as usize) / tw;
        let tx1 = (hi[0].min(w as f32 - 1.0) as usize) / tw;
        let ty0 = (lo[1].max(0.0) as usize) / th;
        let ty1 = (hi[1].min(h as f32 - 1.0) as usize) / th;
        Some((tx0, tx1, ty0, ty1))
    };
    let mut seg_bins: Vec<Vec<u32>> = vec![Vec::new(); nb];
    for (si, &s) in flat.segs.iter().enumerate() {
        let (a, b) = (sp[s as usize], sp[s as usize + 1]);
        if a[2] <= NEAR || b[2] <= NEAR {
            continue;
        }
        let r = rpx[s as usize].max(rpx[s as usize + 1]).max(0.5) + 2.0;
        if let Some((tx0, tx1, ty0, ty1)) = tiles_of([a[0].min(b[0]) - r, a[1].min(b[1]) - r], [a[0].max(b[0]) + r, a[1].max(b[1]) + r]) {
            for ty in ty0..=ty1 {
                for tx in tx0..=tx1 {
                    seg_bins[ty * ntx + tx].push(si as u32);
                }
            }
        }
    }
    let tri_box = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| {
        ([a[0].min(b[0]).min(c[0]), a[1].min(b[1]).min(c[1])], [a[0].max(b[0]).max(c[0]), a[1].max(b[1]).max(c[1])])
    };
    let mut tri_bins: Vec<Vec<(u16, u32)>> = vec![Vec::new(); nb];
    for (mi, m) in scene.meshes.iter().enumerate() {
        for (ti, t) in m.tris.iter().enumerate() {
            let (a, b, c) = (msp[mi][t[0] as usize], msp[mi][t[1] as usize], msp[mi][t[2] as usize]);
            if a[2] <= NEAR || b[2] <= NEAR || c[2] <= NEAR {
                continue;
            }
            let (lo, hi) = tri_box(a, b, c);
            if let Some((tx0, tx1, ty0, ty1)) = tiles_of(lo, hi) {
                for ty in ty0..=ty1 {
                    for tx in tx0..=tx1 {
                        tri_bins[ty * ntx + tx].push((mi as u16, ti as u32));
                    }
                }
            }
        }
    }
    let mut card_bins: Vec<Vec<(u16, u32)>> = vec![Vec::new(); nb];
    for (ci, cs) in scene.cards.iter().enumerate() {
        for (ti, t) in cs.tris.iter().enumerate() {
            let (i0, i1, i2) = (t[0] as usize, t[1] as usize, t[2] as usize);
            if i0.max(i1).max(i2) >= csp[ci].len() || i0.max(i1).max(i2) >= cs.uvs.len() {
                continue;
            }
            let (a, b, c) = (csp[ci][i0], csp[ci][i1], csp[ci][i2]);
            if a[2] <= NEAR || b[2] <= NEAR || c[2] <= NEAR {
                continue;
            }
            let (lo, hi) = tri_box(a, b, c);
            if let Some((tx0, tx1, ty0, ty1)) = tiles_of(lo, hi) {
                for ty in ty0..=ty1 {
                    for tx in tx0..=tx1 {
                        card_bins[ty * ntx + tx].push((ci as u16, ti as u32));
                    }
                }
            }
        }
    }
    let ctx = BandCtx {
        scene,
        background: pr.opts.background,
        card_fibres: &pr.card_fibres,
        csp: &csp,
        flat,
        fibres,
        lights,
        maps,
        dome_maps,
        dome_anti,
        pj: &pj,
        sp: &sp,
        rpx: &rpx,
        msp: &msp,
        mnorm: &mnorm,
        w,
        h,
        tile: (tw, th, ntx),
        ms: opts.multiple_scattering,
        texel_world: 2.0 * half / (opts.shadow_res.max(32) / 2) as f32,
        card_bias: 0.0005,
        amb_bias: 0.002,
    };
    let run = |bi: usize| -> Vec<[f32; 4]> { ctx.tile(bi, &seg_bins[bi], &tri_bins[bi], &card_bins[bi]) };
    // Every row of tiles writes into its own band of the sub-sample buffer
    // as its tiles finish; rows and the tiles within them run in parallel
    // (work stealing keeps the threads busy where the hair is dense, which
    // one barrier per row did not). Peak memory: the buffer plus the tiles
    // in flight.
    let mut col = vec![[0.0f32; 4]; w * h];
    let band = |(ty, chunk): (usize, &mut [[f32; 4]])| {
        let ids: Vec<usize> = (ty * ntx..((ty + 1) * ntx).min(nb)).collect();
        let row_tiles = par_map(&ids, |&bi| run(bi));
        for (&bi, t) in ids.iter().zip(row_tiles) {
            let x0 = (bi % ntx) * tw;
            let x1 = (x0 + tw).min(w);
            let rw = x1 - x0;
            for (r, row) in t.chunks_exact(rw).enumerate() {
                chunk[r * w + x0..r * w + x1].copy_from_slice(row);
            }
        }
    };
    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        col.par_chunks_mut(th * w).enumerate().for_each(band);
    }
    #[cfg(not(feature = "parallel"))]
    col.chunks_mut(th * w).enumerate().for_each(band);
    // Downsample with a tent filter of radius one pixel, then encode.
    let mut out = vec![0u8; cam.width * cam.height * 3];
    let mut alpha = vec![0u8; cam.width * cam.height];
    let r = ss as f32;
    // Taps relative to the first sub-sample of the pixel, with weights.
    let lo = -((ss as i64 + 1) / 2);
    let taps: Vec<(i64, f32)> = (lo..lo + 2 * ss as i64 + 1)
        .map(|i| (i, 1.0 - ((i as f32 + 0.5) - 0.5 * r).abs() / r))
        .filter(|&(_, wt)| wt > 0.0)
        .collect();
    for y in 0..cam.height {
        for x in 0..cam.width {
            let mut acc = [0.0f32; 4];
            let mut wsum = 0.0f32;
            for &(dy, wy) in &taps {
                let sy = (y * ss) as i64 + dy;
                if sy < 0 || sy >= h as i64 {
                    continue;
                }
                for &(dx, wx) in &taps {
                    let sx = (x * ss) as i64 + dx;
                    if sx < 0 || sx >= w as i64 {
                        continue;
                    }
                    let wgt = wx * wy;
                    let c = col[sy as usize * w + sx as usize];
                    for k in 0..4 {
                        acc[k] += c[k] * wgt;
                    }
                    wsum += wgt;
                }
            }
            for k in 0..3 {
                out[(y * cam.width + x) * 3 + k] = srgb8(acc[k] / wsum.max(1e-6));
            }
            alpha[y * cam.width + x] = ((acc[3] / wsum.max(1e-6)).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    let stats = Stats {
        segments: flat.segs.len(),
        strands: flat.sigma.len(),
        alpha,
        raster_ms: t1.elapsed().as_secs_f64() * 1e3,
    };
    (out, stats)
}

struct BandCtx<'a> {
    scene: &'a Scene<'a>,
    background: Option<[f32; 3]>,
    card_fibres: &'a [Fibre],
    csp: &'a [Vec<[f32; 3]>],
    flat: &'a Flat,
    fibres: &'a [Fibre],
    lights: &'a [(Light, Vec3)],
    maps: &'a [Option<DeepMap>],
    dome_maps: &'a [DeepMap],
    dome_anti: &'a [usize],
    pj: &'a Proj,
    sp: &'a [[f32; 3]],
    rpx: &'a [f32],
    msp: &'a [Vec<[f32; 3]>],
    mnorm: &'a [Vec<Vec3>],
    w: usize,
    h: usize,
    /// Tile width, height and tiles per row (sub-samples).
    tile: (usize, usize, usize),
    ms: f32,
    texel_world: f32,
    /// Card shadow lookups start this far towards the light, so a card is
    /// not shadowed by itself (hair strands use their own radius).
    card_bias: f32,
    /// The same for the ambient dome lookups (the dome maps are coarser).
    amb_bias: f32,
}

impl BandCtx<'_> {
    fn tile(&self, bi: usize, segs: &[u32], tris: &[(u16, u32)], cards: &[(u16, u32)]) -> Vec<[f32; 4]> {
        let (tw, th, ntx) = self.tile;
        let (x0, y0) = ((bi % ntx) * tw, (bi / ntx) * th);
        let (x1, y1) = ((x0 + tw).min(self.w), (y0 + th).min(self.h));
        let w = x1 - x0;
        let n = (y1 - y0) * w;
        let mut op = vec![EMPTY; n];
        // Meshes first (perspective-correct barycentrics).
        for &(mi, ti) in tris {
            let m = &self.scene.meshes[mi as usize];
            let t = m.tris[ti as usize];
            let sp = &self.msp[mi as usize];
            let (a, b, c) = (sp[t[0] as usize], sp[t[1] as usize], sp[t[2] as usize]);
            raster_tri(a, b, c, x0, x1, y0, y1, |x, y, w0, w1, w2| {
                let (q0, q1, q2) = (w0 / a[2], w1 / b[2], w2 / c[2]);
                let qs = q0 + q1 + q2;
                let z = 1.0 / qs;
                let k = (y - y0) * w + (x - x0);
                if z < op[k].z {
                    op[k] = Frag { z, prim: ti, a: q1 / qs, b: q2 / qs, alpha: 1.0, item: mi, kind: 2 };
                }
            });
        }
        let opz: Vec<f32> = op.iter().map(|f| f.z).collect();
        let mut kb = vec![EMPTY_PX; n];
        for &si in segs {
            let s = self.flat.segs[si as usize] as usize;
            let last = s + 2 >= self.flat.pos.len() || self.flat.strand[s + 2] != self.flat.strand[s];
            raster_capsule(&mut kb, &opz, x0, x1, y0, y1, self.sp[s], self.sp[s + 1], self.rpx[s], self.rpx[s + 1], si, last);
        }
        for &(ci, ti) in cards {
            let cs = &self.scene.cards[ci as usize];
            let t = cs.tris[ti as usize];
            let sp = &self.csp[ci as usize];
            let (a, b, c) = (sp[t[0] as usize], sp[t[1] as usize], sp[t[2] as usize]);
            let (ua, ub, uc) = (cs.uvs[t[0] as usize], cs.uvs[t[1] as usize], cs.uvs[t[2] as usize]);
            raster_tri(a, b, c, x0, x1, y0, y1, |x, y, w0, w1, w2| {
                let (q0, q1, q2) = (w0 / a[2], w1 / b[2], w2 / c[2]);
                let qs = q0 + q1 + q2;
                let z = 1.0 / qs;
                let k = (y - y0) * w + (x - x0);
                if z >= opz[k] {
                    return;
                }
                let (b1, b2) = (q1 / qs, q2 / qs);
                let b0 = 1.0 - b1 - b2;
                let uv = [ua[0] * b0 + ub[0] * b1 + uc[0] * b2, ua[1] * b0 + ub[1] * b1 + uc[1] * b2];
                let alpha = cs.alpha.sample(uv);
                if alpha <= 0.004 {
                    return;
                }
                kb_insert(&mut kb[k], Frag { z, prim: ti, a: b1, b: b2, alpha: alpha.min(1.0), item: ci, kind: 3 });
            });
        }
        let amb = self.background.unwrap_or(self.scene.ambient);
        let fin = |c: [f32; 3]| c.map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
        // Thin strands are shaded fibre-averaged, so their colour depends
        // only on where along the segment the sample is: shade each short
        // stretch (at most ~4 sub-samples long) once per tile and reuse it.
        let mut cache: std::collections::HashMap<u64, [f32; 3], std::hash::BuildHasherDefault<IdHash>> = Default::default();
        let mut shade = |f: &Frag, x: usize, y: usize| -> [f32; 3] {
            match f.kind {
                3 => fin(self.shade_card(f)),
                _ if f.alpha < 0.99 => {
                    let s = self.flat.segs[f.prim as usize] as usize;
                    let (a, b) = (self.sp[s], self.sp[s + 1]);
                    let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
                    let nb = (len * 0.25).ceil().clamp(1.0, 64.0);
                    let bucket = ((f.a * nb) as u64).min(nb as u64 - 1);
                    let key = (u64::from(f.prim) << 6) | bucket;
                    *cache.entry(key).or_insert_with(|| {
                        let mid = Frag { a: (bucket as f32 + 0.5) / nb, ..*f };
                        fin(self.shade_hair_axis(&mid))
                    })
                }
                _ => fin(self.shade_hair(f, x, y)),
            }
        };
        (0..n)
            .map(|k| {
                let (x, y) = (x0 + k % w, y0 + k / w);
                let mut c = [0.0f32; 3];
                let mut tr = 1.0f32;
                let px = &kb[k];
                for f in px.f.iter().take_while(|f| f.kind != 0) {
                    let h = shade(f, x, y);
                    c = add(c, scale(h, tr * f.alpha));
                    tr *= 1.0 - f.alpha;
                    if tr < 0.01 {
                        break;
                    }
                }
                if px.rep.kind != 0 && tr >= 1e-3 {
                    let h = shade(&px.rep, x, y);
                    c = add(c, scale(h, tr * (1.0 - px.rest)));
                    tr *= px.rest;
                }
                let back = if op[k].kind == 2 { fin(self.shade_mesh(&op[k])) } else { amb };
                let o = add(c, scale(back, tr));
                [o[0], o[1], o[2], 1.0 - tr]
            })
            .collect()
    }

    /// Fibre-averaged shading of a thin strand at the segment parameter
    /// `f.a`, on the strand axis.
    fn shade_hair_axis(&self, f: &Frag) -> [f32; 3] {
        let s = self.flat.segs[f.prim as usize] as usize;
        let g = self.flat.group[s] as usize;
        let sigma = self.flat.sigma[self.flat.strand[s] as usize];
        let p = lerp3(self.flat.pos[s], self.flat.pos[s + 1], f.a);
        let u = normalize(lerp3(self.flat.tangent[s], self.flat.tangent[s + 1], f.a));
        let r = lerp(self.flat.radius[s], self.flat.radius[s + 1], f.a);
        self.shade_fibre(&self.fibres[g], sigma, p, u, &FIBRE_HS, r)
    }

    fn shade_hair(&self, f: &Frag, x: usize, y: usize) -> [f32; 3] {
        let s = self.flat.segs[f.prim as usize] as usize;
        let g = self.flat.group[s] as usize;
        let fib = &self.fibres[g];
        let sigma = self.flat.sigma[self.flat.strand[s] as usize];
        let p_axis = lerp3(self.flat.pos[s], self.flat.pos[s + 1], f.a);
        let p = {
            // Depth from the fragment (on the ribbon), axis otherwise.
            let q = self.pj.unproject(x as f32 + 0.5, y as f32 + 0.5, f.z);
            if length(sub(q, p_axis)) < 0.01 { q } else { p_axis }
        };
        let u = normalize(lerp3(self.flat.tangent[s], self.flat.tangent[s + 1], f.a));
        // A strand narrower than the sample covers its whole width: average
        // over the fibre instead of one offset, so thin strands do not glint.
        let hs: &[f32] = if f.alpha < 0.99 { &FIBRE_HS } else { std::slice::from_ref(&f.b) };
        let r = lerp(self.flat.radius[s], self.flat.radius[s + 1], f.a);
        self.shade_fibre(fib, sigma, p, u, hs, r)
    }

    /// Fibre shading at `p` with tangent `u`, averaged over offsets `hs`.
    /// Shadow lookups start `light_bias` towards each light: a strand's
    /// own radius (the side of its fibre facing the light, where a ray
    /// tracer's shadow ray starts), so every other fibre in front of it
    /// shadows it.
    #[allow(clippy::too_many_arguments)]
    fn shade_fibre(&self, fib: &Fibre, sigma: [f32; 3], p: Point3, u: Vec3, hs: &[f32], light_bias: f32) -> [f32; 3] {
        let wo = normalize(sub(self.pj.eye, p));
        let inv_n = 1.0 / hs.len() as f32;
        let mut c = [0.0f32; 3];
        let bias = 2.0 * self.texel_world;
        // Fibre-averaged attenuation at the view angle, for the scattered
        // part of dual scattering (azimuth fully diffused).
        let sin_to = dot(wo, u).clamp(-1.0, 1.0);
        let mut views = [FibreView::default(); NH];
        let nv = hs.len().min(NH);
        for (v, &h) in views.iter_mut().zip(hs) {
            *v = fib.view(sigma, u, wo, h);
        }
        let views = &views[..nv];
        let mut ap_avg = [[0.0f32; 3]; 4];
        for v in views {
            for (q, a) in ap_avg.iter_mut().zip(v.ap) {
                for c in 0..3 {
                    q[c] += a[c] * inv_n;
                }
            }
        }
        // DIAG ONLY (hair-look-diag6): MF_AOV=1 returns the key light's
        // optical depth n / 64 (R), the hair's total depth along the same
        // light ray / 64 (G) and 1 where an opaque mesh is behind (B).
        static AOV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *AOV.get_or_init(|| std::env::var("MF_AOV").is_ok()) {
            if let Some(m) = self.maps.first().and_then(|m| m.as_ref()) {
                let (_, n) = m.lookup(add(p, scale(m.dir, light_bias)), bias);
                let (u, v) = m.uv(p);
                let (x, y) = ((u.max(0.0) as usize).min(m.res - 1), (v.max(0.0) as usize).min(m.res - 1));
                let k = y * m.res + x;
                let tot = m.texel_hair(k, 1e9);
                let backed = if m.zop[k].is_finite() { 1.0 } else { 0.0 };
                return [n / 64.0, tot / 64.0, backed];
            }
            return [0.0; 3];
        }
        for (li, (l, d)) in self.lights.iter().enumerate() {
            let (t, n) = self.maps[li].as_ref().map_or((1.0, 0.0), |m| m.lookup(add(p, scale(m.dir, light_bias)), bias));
            // Dual scattering (Zinke et al. 2008): direct light reaches the
            // fibre with transmittance t; light scattered forward through
            // n fibres on the way is added from the slab table below.
            let sin_ti = dot(*d, u).clamp(-1.0, 1.0);
            let cos_ti = safe_sqrt(1.0 - sin_ti * sin_ti);
            let (th_i, th_o) = (sin_ti.asin(), sin_to.asin());
            let cos_td = (0.5 * (th_o - th_i)).cos().max(0.1);
            if t > 1e-4 {
                let fs = fib.eval_views(views, sigma, u, *d);
                let dir = fs.map(|x| x * inv_n);
                c = add(c, scale(mul3(dir, l.rgb), t));
            }
            static AZ: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if self.ms > 0.0 && *AZ.get_or_init(|| std::env::var("MF_AZ").is_ok()) {
                // DIAG (hair-look-diag6): scattered light arrives from the
                // azimuth bins the walk recorded (angle about the fibre from
                // the light's side), at the light's own longitudinal angle
                // (every lobe keeps the travel along the fibre) shifted and
                // spread as walked. Response per lobe: longitudinal Gaussian
                // widened by that spread, times the fibre's offset-averaged
                // azimuthal N_p averaged over the bin, times A_p.
                let v0 = &views[0];
                let phi_d = dot(*d, v0.z).atan2(dot(*d, v0.y));
                let g0 = cos_ti / (cos_td * cos_td);
                let mut sc = [0.0f32; 3];
                for (k, (wk, th)) in fib.slab.at_az(n).iter().enumerate() {
                    if wk.iter().all(|&x| x <= 1e-6) {
                        continue;
                    }
                    let mut resp = [0.0f32; 3];
                    for p in 0..4 {
                        let g = gauss1(th_i + th[0] + th_o, fib.v[p] + th[1]) * g0;
                        let nb = if p < 3 {
                            let mut acc = 0.0;
                            for sub_ in 0..4 {
                                let ph = (k as f32 + (sub_ as f32 + 0.5) / 4.0) / SLAB_AZ as f32 * PI;
                                acc += fib.naz_at(p, phi_d + ph) + fib.naz_at(p, phi_d - ph);
                            }
                            acc / 8.0
                        } else {
                            1.0 / (2.0 * PI)
                        };
                        for c in 0..3 {
                            resp[c] += g * nb * ap_avg[p][c];
                        }
                    }
                    for c in 0..3 {
                        sc[c] += wk[c] * resp[c];
                    }
                }
                c = add(c, mul3(scale(sc, self.ms), l.rgb));
            } else if self.ms > 0.0 {
                // Light scattered inside the hair before it reaches this
                // fibre (see [`Slab`]): the part still travelling inwards
                // arrives from the light's side, the part coming back out
                // from the opposite side; both spread longitudinally.
                let (sf, sb, ang) = fib.slab.at(n);
                if sf.iter().chain(&sb).any(|&x| x > 1e-4) {
                    // Wide lobes: Marschner's Gaussian in theta_i + theta_o
                    // over cos^2 theta_d stands in for d'Eon's M_p (a tenth
                    // of the cost, within ~15 % at these widths); the
                    // azimuth is fully diffused. The scattered light comes
                    // from the light's angle (forward part) or its mirror
                    // image (backward part), shifted and spread as the
                    // walk found at this depth.
                    let g0 = cos_ti / (cos_td * cos_td);
                    let mut ff = [0.0f32; 3];
                    let mut fb = [0.0f32; 3];
                    for (v, a) in fib.v.iter().zip(&ap_avg) {
                        let mf = gauss1(th_i + ang[0] + th_o, v + ang[1]) * g0;
                        let mb = gauss1(-th_i + ang[2] + th_o, v + ang[3]) * g0;
                        for c in 0..3 {
                            ff[c] += mf * a[c] / (2.0 * PI);
                            fb[c] += mb * a[c] / (2.0 * PI);
                        }
                    }
                    let sc = [0, 1, 2].map(|c| self.ms * (sf[c] * ff[c] + sb[c] * fb[c]));
                    c = add(c, mul3(sc, l.rgb));
                }
            }
        }
        if !self.dome_maps.is_empty() {
            let inv_d = 1.0 / self.dome_maps.len() as f32;
            let env = self.dome_maps.iter().zip(self.dome_anti).fold([0.0f32; 3], |acc, (m, &a)| {
                add(acc, m.env(&self.dome_maps[a], add(p, scale(m.dir, self.amb_bias)), bias, self.scene.ambient))
            });
            let env = scale(env, if std::env::var("MF_NOENV").is_ok() { 0.0 } else { inv_d });
            // Environment light: the white surface reflection (A_0) plus
            // a multiply-scattered colour term (light that went through
            // several fibres before leaving towards the camera).
            // Gains fitted to Cycles world-only renders (hair score).
            let (ka, pa, kr) = (0.9f32, 2.2f32, 0.9f32);
            let mut a0 = 0.0f32;
            for &h in hs {
                a0 += fib.albedo_r(u, wo, h);
            }
            let col = fib.albedo_ms.map(|a| ka * a.powf(pa));
            let alb = col.map(|x| x + kr * a0 * inv_n);
            c = add(c, mul3(alb, env));
        }
        c
    }

    fn shade_card(&self, f: &Frag) -> [f32; 3] {
        let ci = f.item as usize;
        let cs = &self.scene.cards[ci];
        let t = cs.tris[f.prim as usize];
        let (b1, b2) = (f.a, f.b);
        let b0 = 1.0 - b1 - b2;
        let (pa, pb, pc) = (cs.pos[t[0] as usize], cs.pos[t[1] as usize], cs.pos[t[2] as usize]);
        let p = add(add(scale(pa, b0), scale(pb, b1)), scale(pc, b2));
        // Strand direction: where v grows on the triangle.
        let (ua, ub, uc) = (cs.uvs[t[0] as usize], cs.uvs[t[1] as usize], cs.uvs[t[2] as usize]);
        let (e1, e2) = (sub(pb, pa), sub(pc, pa));
        let (d1, d2) = ([ub[0] - ua[0], ub[1] - ua[1]], [uc[0] - ua[0], uc[1] - ua[1]]);
        let det = d1[0] * d2[1] - d2[0] * d1[1];
        let u = if det.abs() > 1e-12 {
            normalize(scale(sub(scale(e2, d1[0]), scale(e1, d2[0])), 1.0 / det))
        } else {
            normalize(e1)
        };
        // A card texel stands for many strands: average over the fibre.
        self.shade_fibre(&self.card_fibres[ci], cs.material.sigma_a, p, u, &FIBRE_HS, self.card_bias)
    }

    fn shade_mesh(&self, f: &Frag) -> [f32; 3] {
        let mi = f.item as usize;
        let m = &self.scene.meshes[mi];
        let t = m.tris[f.prim as usize];
        let (b1, b2) = (f.a, f.b);
        let b0 = 1.0 - b1 - b2;
        let (pa, pb, pc) = (m.pos[t[0] as usize], m.pos[t[1] as usize], m.pos[t[2] as usize]);
        let p = add(add(scale(pa, b0), scale(pb, b1)), scale(pc, b2));
        let nv = &self.mnorm[mi];
        let mut n = normalize(add(add(scale(nv[t[0] as usize], b0), scale(nv[t[1] as usize], b1)), scale(nv[t[2] as usize], b2)));
        let wo = normalize(sub(self.pj.eye, p));
        if dot(n, wo) < 0.0 {
            n = scale(n, -1.0);
        }
        let bias = 2.0 * self.texel_world;
        let po = add(p, scale(n, bias));
        let mut c = [0.0f32; 3];
        for (li, (l, d)) in self.lights.iter().enumerate() {
            let cos = dot(n, *d);
            if cos <= 0.0 {
                continue;
            }
            let t = self.maps[li].as_ref().map_or(1.0, |m| m.transmit(po, bias));
            c = add(c, scale(mul3(m.albedo, l.rgb), cos * t / PI));
        }
        if !self.dome_maps.is_empty() {
            // Cosine-weighted environment (or bounce) over the dome.
            let mut acc = [0.0f32; 3];
            let mut wsum = 0.0;
            for (dm, &a) in self.dome_maps.iter().zip(self.dome_anti) {
                let wgt = dot(n, dm.dir).max(0.0);
                if wgt > 0.0 {
                    acc = add(acc, scale(dm.env(&self.dome_maps[a], po, bias, self.scene.ambient), wgt));
                }
                wsum += wgt;
            }
            if wsum > 0.0 {
                c = add(c, mul3(m.albedo, scale(acc, 1.0 / wsum)));
            }
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white_furnace_albedo(m: &HairMaterial) -> [f32; 3] {
        // Integrate fsum over the sphere for a fixed wo: should equal the
        // sum of A_p at that wo (energy conservation of M_p and N_p).
        let f = Fibre::new(m);
        let u = [1.0, 0.0, 0.0];
        let wo = normalize([0.2, 0.0, 1.0]);
        let h = 0.3;
        let n = 400;
        let mut acc = [0.0f32; 3];
        for i in 0..n {
            let st = -1.0 + (2.0 * i as f32 + 1.0) / n as f32; // sin(theta), uniform
            let ct = safe_sqrt(1.0 - st * st);
            for j in 0..n {
                let ph = (j as f32 + 0.5) / n as f32 * 2.0 * PI;
                let wi = [st, ct * ph.cos(), ct * ph.sin()];
                let v = f.eval(m.sigma_a, u, wo, wi, h);
                // d(omega) = d(sin theta) d(phi); fsum already has cos(theta)
                // folded in against d(theta), so divide it back out.
                let dw = (2.0 / n as f32) * (2.0 * PI / n as f32) / ct.max(1e-3);
                for c in 0..3 {
                    acc[c] += v[c] * dw;
                }
            }
        }
        acc
    }

    #[test]
    fn eval_views_matches_per_offset_eval() {
        let m = HairMaterial { tilt_deg: 3.0, ..Default::default() };
        let f = Fibre::new(&m);
        let u = normalize([0.2, 1.0, 0.1]);
        let wo = normalize([0.3, 0.2, 1.0]);
        for wi in [normalize([1.0, 0.5, 0.2]), normalize([-0.4, 0.3, -1.0]), normalize([0.0, -1.0, 0.3])] {
            let views: Vec<FibreView> = FIBRE_HS.iter().map(|&h| f.view(m.sigma_a, u, wo, h)).collect();
            let fused = f.eval_views(&views, m.sigma_a, u, wi);
            let mut sum = [0.0f32; 3];
            for &h in &FIBRE_HS {
                sum = add(sum, f.eval(m.sigma_a, u, wo, wi, h));
            }
            for c in 0..3 {
                assert!((fused[c] - sum[c]).abs() <= 1e-4 * (1.0 + sum[c].abs()), "{fused:?} {sum:?}");
            }
        }
    }

    #[test]
    fn physical_lobes_conserve_energy() {
        // A white, clear fibre: the scattered energy must not exceed 1.
        let m = HairMaterial { sigma_a: [0.0; 3], ..Default::default() };
        let e = white_furnace_albedo(&m);
        for c in e {
            assert!(c > 0.85 && c < 1.08, "{e:?}");
        }
        // Absorbing fibre: darker in blue than red.
        let m = HairMaterial::default();
        let e = white_furnace_albedo(&m);
        assert!(e[2] < e[1] && e[1] < e[0], "{e:?}");
    }

    #[test]
    fn colour_inversion_orders_channels() {
        let s = sigma_a_from_color([0.6, 0.4, 0.2], 0.3);
        assert!(s[0] < s[1] && s[1] < s[2], "{s:?}");
        assert!(sigma_a_from_color([1.0; 3], 0.3).iter().all(|&x| x < 1e-6));
    }

    #[test]
    fn slab_table_is_deterministic_energy_bounded_and_coloured() {
        let m = HairMaterial { sigma_a: sigma_a_from_melanin_amount(0.8, 0.25), ..Default::default() };
        let a = Fibre::new(&m);
        let b = Fibre::new(&m);
        assert_eq!(a.slab.fwd, b.slab.fwd);
        assert_eq!(a.slab.back, b.slab.back);
        // Nothing has scattered before the first fibre, nothing beyond the
        // table (behind a mesh the optical depth is huge).
        assert_eq!(a.slab.at(1.0e3), ([0.0; 3], [0.0; 3], [0.0; 4]));
        // Scattered light per unit depth never exceeds the light that came
        // in (unit flux), and the total scattered light reaching fibres is
        // finite and below what a lossless fibre would pass on.
        let dz = SLAB_DEPTH / SLAB_BINS as f32;
        for c in 0..3 {
            let tot: f32 = (0..SLAB_BINS).map(|i| (a.slab.fwd[i][c] + a.slab.back[i][c]) * dz).sum();
            assert!(tot > 0.0 && tot.is_finite(), "{c} {tot}");
        }
        // Brown hair absorbs blue most: its scattered light is red.
        let (f, bk, ang) = a.slab.at(1.0);
        assert!(f[0] > f[1] && f[1] > f[2], "{f:?}");
        assert!(bk[0] > bk[2], "{bk:?}");
        // The scattered light spreads: its angle varies, at most like a
        // uniform sphere's (variance below (pi/2)^2).
        assert!(ang[1] > 0.0 && ang[1] < 2.5 && ang[3] > 0.0 && ang[3] < 2.5, "{ang:?}");
        assert_eq!(a.slab.ang, b.slab.ang);
        // Lighter hair scatters more light deeper in.
        let light = Fibre::new(&HairMaterial { sigma_a: sigma_a_from_melanin_amount(0.3, 0.3), ..Default::default() });
        assert!(light.slab.at(3.0).0[2] > a.slab.at(3.0).0[2]);
        // A fibre that absorbs nothing keeps all the light (A_0..A_3 sum
        // to one), so every sampled scattering has weight one: the walk
        // neither creates nor loses energy.
        let white = Fibre::new(&HairMaterial { sigma_a: [0.0; 3], ..Default::default() });
        for k in 0..200u32 {
            let r = [0, 1, 2, 3].map(|j| hash01(k, j));
            let h = 2.0 * hash01(k, 9) - 1.0;
            let wo = normalize([hash01(k, 5) - 0.5, hash01(k, 6) - 0.5, hash01(k, 7) - 0.5]);
            let (wi, f) = white.sample([0.0; 3], [1.0, 0.0, 0.0], wo, h, r);
            assert!((length(wi) - 1.0).abs() < 1e-3);
            assert!(f.iter().all(|&x| (x - 1.0).abs() < 1e-3 || x == 0.0), "{k} {f:?}");
        }
    }

    #[test]
    fn melanin_is_monotone() {
        let a = sigma_a_from_melanin(0.2, 0.0);
        let b = sigma_a_from_melanin(2.0, 0.0);
        assert!(b.iter().zip(a.iter()).all(|(x, y)| x > y));
    }

    fn scene_one() -> (Vec<u32>, Vec<Point3>, Vec<f32>) {
        let mut off = vec![0u32];
        let mut pos = Vec::new();
        let mut rad = Vec::new();
        for i in 0..200 {
            let x = -0.05 + 0.1 * i as f32 / 200.0;
            for k in 0..8 {
                pos.push([x, 0.05 - 0.1 * k as f32 / 7.0, 0.0]);
                rad.push(2e-4 * (1.0 - 0.8 * k as f32 / 7.0));
            }
            off.push(pos.len() as u32);
        }
        (off, pos, rad)
    }

    #[test]
    fn renders_strands_deterministically_and_in_front_of_the_background() {
        let (off, pos, rad) = scene_one();
        let cam = Camera { eye: [0.0, 0.0, 0.4], target: [0.0; 3], up: [0.0, 1.0, 0.0], fov_deg: 30.0, width: 48, height: 48 };
        let mk = || Scene {
            meshes: vec![],
            cards: Vec::new(),
            hair: vec![Strands { offsets: &off, positions: &pos, radius: &rad, sigma_a: &[], material: HairMaterial { sigma_a: sigma_a_from_melanin(0.3, 0.1), ..Default::default() } }],
            lights: vec![Light { dir: [0.3, 0.5, 1.0], rgb: [3.0; 3], shadow: true }],
            ambient: [0.05; 3],
        };
        let o = Options { ss: 2, shadow_res: 128, dome_res: 32, ..Default::default() };
        let (a, st) = render(&cam, &mk(), &o);
        let (b, _) = render(&cam, &mk(), &o);
        assert_eq!(a, b);
        assert_eq!(st.strands, 200);
        let c = (24 * 48 + 24) * 3;
        let bg = srgb8(0.05);
        // Lit hair in front of the background: brighter and warmer.
        assert!(a[c] > bg + 8 && a[c] > a[c + 2], "{:?}", &a[c..c + 3]);
        // Coverage there, none in the corner (background).
        assert!(st.alpha[24 * 48 + 24] > 64, "{}", st.alpha[24 * 48 + 24]);
        assert_eq!(st.alpha[0], 0);
        assert_eq!(a[0], bg);
    }

    #[cfg(feature = "parallel")]
    #[test]
    fn output_does_not_depend_on_the_thread_count() {
        let (off, pos, rad) = scene_one();
        let cam = Camera { eye: [0.05, 0.02, 0.4], target: [0.0; 3], up: [0.0, 1.0, 0.0], fov_deg: 30.0, width: 300, height: 140 };
        let floor = vec![[-0.3, -0.08, -0.3], [0.3, -0.08, -0.3], [0.3, -0.08, 0.3], [-0.3, -0.08, 0.3]];
        let tris = vec![[0u32, 2, 1], [0, 3, 2]];
        let scene = Scene {
            meshes: vec![MeshItem { pos: &floor, tris: &tris, albedo: [0.5; 3] }],
            cards: Vec::new(),
            hair: vec![Strands { offsets: &off, positions: &pos, radius: &rad, sigma_a: &[], material: HairMaterial::default() }],
            lights: vec![Light { dir: [0.3, 1.0, 0.4], rgb: [3.0; 3], shadow: true }, Light { dir: [-0.5, 0.2, 0.6], rgb: [1.0; 3], shadow: true }],
            ambient: [0.1; 3],
        };
        let o = Options { ss: 2, shadow_res: 128, dome_res: 32, ..Default::default() };
        let go = |n: usize| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap();
            pool.install(|| render(&cam, &scene, &o))
        };
        let (a, sa) = go(1);
        let (b, sb) = go(4);
        assert_eq!(a, b);
        assert_eq!(sa.alpha, sb.alpha);
    }

    #[test]
    fn lit_floor_bounces_light_onto_hair() {
        let (off, pos, rad) = scene_one();
        let cam = Camera { eye: [0.0, 0.0, 0.4], target: [0.0; 3], up: [0.0, 1.0, 0.0], fov_deg: 30.0, width: 48, height: 48 };
        let floor = vec![[-0.3, -0.08, -0.3], [0.3, -0.08, -0.3], [0.3, -0.08, 0.3], [-0.3, -0.08, 0.3]];
        let tris = vec![[0u32, 2, 1], [0, 3, 2]];
        let mk = |albedo: f32| Scene {
            meshes: vec![MeshItem { pos: &floor, tris: &tris, albedo: [albedo; 3] }],
            cards: Vec::new(),
            hair: vec![Strands { offsets: &off, positions: &pos, radius: &rad, sigma_a: &[], material: HairMaterial { sigma_a: sigma_a_from_melanin(0.3, 0.1), ..Default::default() } }],
            lights: vec![Light { dir: [0.0, 1.0, 0.3], rgb: [3.0; 3], shadow: true }],
            ambient: [0.0; 3],
        };
        let o = Options { ss: 2, shadow_res: 128, dome_res: 32, ..Default::default() };
        let (dark, _) = render(&cam, &mk(0.0), &o);
        let (lit, _) = render(&cam, &mk(0.9), &o);
        let c = (24 * 48 + 24) * 3;
        let sum = |a: &[u8]| a[c] as u32 + a[c + 1] as u32 + a[c + 2] as u32;
        assert!(sum(&lit) > sum(&dark) + 6, "{:?} {:?}", &lit[c..c + 3], &dark[c..c + 3]);
    }

    #[test]
    fn cards_draw_where_their_alpha_is_and_cast_shadows() {
        // A vertical quad, v down from root (top) to tip; left half of the
        // texture transparent, right half opaque.
        let pos = vec![[-0.05, 0.05, 0.0], [0.05, 0.05, 0.0], [0.05, -0.05, 0.0], [-0.05, -0.05, 0.0]];
        let tris = vec![[0, 2, 1], [0, 3, 2]];
        let uvs = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let tex: Vec<u8> = (0..8 * 8).map(|i| if i % 8 >= 4 { 255 } else { 0 }).collect();
        // A wall behind, to catch the card's shadow.
        let wall = vec![[-0.2, -0.2, -0.05], [0.2, -0.2, -0.05], [0.2, 0.2, -0.05], [-0.2, 0.2, -0.05]];
        let wtris = vec![[0, 1, 2], [0, 2, 3]];
        let mk = || Scene {
            meshes: vec![MeshItem { pos: &wall, tris: &wtris, albedo: [0.5; 3] }],
            hair: vec![],
            cards: vec![CardSet {
                pos: &pos,
                tris: &tris,
                uvs: &uvs,
                alpha: AlphaTex { width: 8, height: 8, alpha: &tex },
                material: HairMaterial { sigma_a: sigma_a_from_melanin(0.4, 0.6), ..Default::default() },
            }],
            lights: vec![Light { dir: [0.0, 0.0, 1.0], rgb: [3.0; 3], shadow: true }],
            ambient: [0.05; 3],
        };
        let cam = Camera { eye: [0.0, 0.0, 0.5], target: [0.0; 3], up: [0.0, 1.0, 0.0], fov_deg: 30.0, width: 64, height: 64 };
        let o = Options { ss: 2, shadow_res: 128, dome_res: 32, ..Default::default() };
        let (img, st) = render(&cam, &mk(), &o);
        assert_eq!(img, render(&cam, &mk(), &o).0);
        let at = |x: usize, y: usize| st.alpha[y * 64 + x];
        // Right half of the card covered, left half not.
        assert!(at(40, 32) > 200, "{}", at(40, 32));
        assert_eq!(at(24, 32), 0);
        // Shadow map: behind the opaque half the wall is shadowed, behind
        // the transparent half it is lit.
        let scene = mk();
        let pr = Prepared::new(&scene, &o);
        let m = pr.maps[0].as_ref().unwrap();
        let behind_opaque = m.transmit([0.025, 0.0, -0.049], 0.0);
        let behind_clear = m.transmit([-0.025, 0.0, -0.049], 0.0);
        assert!(behind_opaque < 0.5 && behind_clear > 0.9, "{behind_opaque} {behind_clear}");
    }
}
