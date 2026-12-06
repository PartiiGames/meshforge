//! Hair objects in `meshforge preview`: the strands of a session's hair
//! objects drawn with the CPU strand renderer ([`super::strands`]) over a
//! preview tile, in the tile's framing, hidden behind the tile's meshes and
//! shadowed by them. The strand renderer is perspective; a distant camera
//! with a narrow field stands in for the preview's orthographic view.

use super::raster::Canvas;
use super::strands::{self as hs, Camera, HairMaterial, Light, MeshItem, Scene, Strands};
use meshforge::strands::{Curves, DEFAULT_MELANIN, DEFAULT_MELANIN_REDNESS};

/// A mesh drawn in the tile: positions and triangles.
pub type MeshRef<'a> = (&'a [[f32; 3]], &'a [[u32; 3]]);

/// One hair object, flattened for the strand renderer.
pub struct HairItem {
    pub offsets: Vec<u32>,
    pub pos: Vec<[f32; 3]>,
    /// Radius per point ([`Curves::radius_at`]).
    pub radius: Vec<f32>,
    /// Absorption per strand, from its colour or its melanin.
    pub sigma: Vec<[f32; 3]>,
}

impl HairItem {
    pub fn from_curves(c: &Curves) -> HairItem {
        let n = c.offsets.len().saturating_sub(1);
        let mat = HairMaterial::default();
        let mut radius = Vec::with_capacity(c.positions.len());
        let mut sigma = Vec::with_capacity(n);
        for i in 0..n {
            radius.extend(c.radius_at(i).into_iter().map(|r| r.max(0.0)));
            sigma.push(match c.color.get(i) {
                Some(&rgb) => hs::sigma_a_from_color(rgb, mat.radial_roughness),
                None => hs::sigma_a_from_melanin_amount(
                    c.melanin.get(i).copied().unwrap_or(DEFAULT_MELANIN),
                    c.melanin_redness.get(i).copied().unwrap_or(DEFAULT_MELANIN_REDNESS),
                ),
            });
        }
        HairItem { offsets: c.offsets.clone(), pos: c.positions.clone(), radius, sigma }
    }
}

/// The tile's orthographic framing (see `render_view`).
pub struct Frame {
    /// Screen right, up, and towards the viewer.
    pub basis: ([f32; 3], [f32; 3], [f32; 3]),
    /// World coordinates of the tile centre along right / up.
    pub center: [f32; 2],
    /// Pixels per world unit.
    pub scale: f32,
    /// Largest depth (towards the viewer) of everything drawn.
    pub z_front: f32,
    /// Extent of everything drawn (world units).
    pub ext: f32,
}

fn srgb_to_lin(c: u8) -> f32 {
    let v = c as f32 / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn lin_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

/// Draws `hair` over the tile `cv` (output resolution, sRGB): strands the
/// `meshes` hide stay hidden, the meshes shadow the hair, and the result is
/// blended over the tile by the strands' coverage. Lights follow the view
/// like the preview's own (key from the upper left, fill from the camera,
/// a rim from behind, a soft environment).
pub fn overlay(cv: &mut Canvas, hair: &[&HairItem], meshes: &[MeshRef], f: &Frame) {
    if hair.is_empty() || cv.w == 0 {
        return;
    }
    let (r, u, bk) = f.basis;
    let comb = |a: f32, b: f32, c: f32| [a * r[0] + b * u[0] + c * bk[0], a * r[1] + b * u[1] + c * bk[1], a * r[2] + b * u[2] + c * bk[2]];
    // A distant camera: the perspective error across the object stays
    // under ~1 % of its size.
    let dist = 40.0 * f.ext.max(1e-4);
    let c = comb(f.center[0], f.center[1], 0.0);
    let eye = [c[0] + bk[0] * (f.z_front + dist), c[1] + bk[1] * (f.z_front + dist), c[2] + bk[2] * (f.z_front + dist)];
    let target = [eye[0] - bk[0], eye[1] - bk[1], eye[2] - bk[2]];
    let view_h = cv.h as f32 / f.scale.max(1e-9);
    let fov_deg = (2.0 * (0.5 * view_h / dist).atan()).to_degrees();
    let cam = Camera { eye, target, up: u, fov_deg, width: cv.w, height: cv.h };
    let strands: Vec<Strands> = hair
        .iter()
        .map(|h| Strands { offsets: &h.offsets, positions: &h.pos, radius: &h.radius, sigma_a: &h.sigma, material: HairMaterial::default() })
        .collect();
    let scene = Scene {
        // Black occluders: they hide and shadow the hair but add no light
        // of their own to the overlay (the tile already drew them).
        meshes: meshes.iter().map(|&(pos, tris)| MeshItem { pos, tris, albedo: [0.0; 3] }).collect(),
        cards: Vec::new(),
        hair: strands,
        lights: vec![
            Light { dir: comb(-0.45, 0.65, 0.62), rgb: [2.6, 2.5, 2.4], shadow: true },
            Light { dir: bk, rgb: [0.7, 0.72, 0.75], shadow: false },
            Light { dir: comb(0.2, 0.5, -0.85), rgb: [1.2, 1.2, 1.25], shadow: true },
        ],
        ambient: [0.25, 0.26, 0.28],
    };
    let opts = hs::Options { ss: 2, shadow_res: 512, dome_res: 128, background: Some([0.0; 3]), ..Default::default() };
    let (rgb, st) = hs::Prepared::new(&scene, &opts).render(&cam);
    // Premultiplied hair over the tile, in linear light.
    for (i, &a) in st.alpha.iter().enumerate() {
        if a == 0 {
            continue;
        }
        let a = a as f32 / 255.0;
        for k in 0..3 {
            let j = i * 3 + k;
            cv.rgb[j] = lin_to_srgb(srgb_to_lin(cv.rgb[j]) * (1.0 - a) + srgb_to_lin(rgb[j]));
        }
    }
}
