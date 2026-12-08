//! Up-front cost of a texture generation: peak working memory and work,
//! computed from the recipe (and the surface, for triplanar) before
//! anything is allocated, so a caller can refuse a request that would run
//! out of memory (a wasm32 trap ends the session) or run for minutes.

use super::recipe::CompiledRecipe;
use super::{Recipe, Surface, SurfaceOptions, TexError};

/// Work units per pattern-layer evaluation at one texel (a noise octave
/// stack or a voronoi search). Cheaper steps (one AO tap, one blur tap, one
/// rasterizer test, one dilation read) count 1.
pub const LAYER_WORK: u64 = 8;

/// Peak memory and work of one `generate` / `generate_triplanar` call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cost {
    /// Peak working memory, bytes (float maps alive together, plus the
    /// largest PNG encoding buffer).
    pub bytes: u64,
    /// Work units (see [`LAYER_WORK`]).
    pub work: u64,
}

/// Separable box blur radius of the wear mask, texels (as `maps` uses it).
fn wear_blur_radius(c: &CompiledRecipe) -> Option<u64> {
    c.wear
        .as_ref()
        .map(|wr| ((wr.radius * c.width as f32).round() as u64).clamp(1, 256))
}

/// Texels the rasterizer tests: the sum of each triangle's UV bounding box,
/// clamped to the image.
fn raster_texels(s: &Surface, w: u64, h: u64) -> u64 {
    let mut sum = 0u64;
    for t in s.indices.chunks_exact(3) {
        let uv = |i: u32| s.uvs.get(i as usize).copied().unwrap_or([0.0, 0.0]);
        let (a, b, c) = (uv(t[0]), uv(t[1]), uv(t[2]));
        let span = |lo: f32, hi: f32, n: u64| -> u64 {
            let n = n as f32;
            let lo = (lo * n).floor().clamp(0.0, n);
            let hi = (hi * n).ceil().clamp(0.0, n);
            if hi > lo {
                (hi - lo) as u64
            } else {
                0
            }
        };
        let bx = span(a[0].min(b[0]).min(c[0]), a[0].max(b[0]).max(c[0]), w);
        let by = span(a[1].min(b[1]).min(c[1]), a[1].max(b[1]).max(c[1]), h);
        sum = sum.saturating_add(bx * by);
    }
    sum
}

/// Cost of evaluating `recipe` as a tile (`surface` None) or baked onto a
/// surface with triplanar projection.
pub fn cost(
    recipe: &Recipe,
    surface: Option<(&Surface, &SurfaceOptions)>,
) -> Result<Cost, TexError> {
    let c = recipe.compile()?;
    let (w, h) = (c.width as u64, c.height as u64);
    let wh = w * h;
    let nf = c.fields.len() as u64;
    let nf1 = nf.max(1);
    let has_h = c.height_field.is_some();

    // Memory, in two phases (the larger is the peak):
    // - maps: the field buffer and every float map alive together in
    //   `finish` (plus triplanar's raster buffers, below);
    // - PNG: the float maps (the fields are gone), every PNG made so far
    //   at its worst-case (incompressible) size, and one encode in flight
    //   (8-bit pixels, filtered rows + deflate output, the output copy).
    //   Storing each PNG as a session image copies it once more, which
    //   the in-flight encode's room covers.
    let mut maps_texel = 3 * 4 // base colour
        + 2 * 4; // roughness, metallic
    let mut pngs = 2u64; // base colour, ORM
    if has_h {
        maps_texel += 4; // height
        if c.normal.is_some() {
            maps_texel += 3 * 4;
            pngs += 1;
        }
        if c.ao.is_some() {
            maps_texel += 4;
        }
        if c.wear.is_some() {
            maps_texel += 3 * 4; // mask + blur's two buffers
        }
    }
    let mut fields_texel = nf1 * 4;
    let layers: u64 =
        c.fields.iter().map(|f| f.len() as u64).sum::<u64>() + c.color.len() as u64 + 4;
    let mut work = wh.saturating_mul(layers.max(1)).saturating_mul(LAYER_WORK);
    if has_h {
        if let Some((_, _, dirs, steps)) = c.ao {
            work = work.saturating_add(wh.saturating_mul(dirs as u64 * steps as u64));
        }
        if let Some(r) = wear_blur_radius(&c) {
            work = work.saturating_add(wh.saturating_mul(2 * (2 * r + 1)));
        }
        if c.normal.is_some() {
            work = work.saturating_add(wh.saturating_mul(9));
        }
    }
    if let Some((s, o)) = surface {
        // Three plane evaluations per texel at most (only the layer part).
        let lw = wh.saturating_mul(layers.max(1)).saturating_mul(LAYER_WORK);
        work = work.saturating_add(lw.saturating_mul(2));
        work = work.saturating_add(raster_texels(s, w, h));
        // Dilation: 9 neighbours x every field, per pass.
        work = work.saturating_add(wh.saturating_mul(9 * nf1).saturating_mul(o.margin as u64));
        // Rasterized position + normal, valid flags (two copies), and the
        // dilation's scratch (one field vector + index per texel, reserved
        // once).
        fields_texel += 12 + 12 + 2 + (nf1 * 4 + 8);
    }
    let rgb_worst = crate::io::png_encode::worst_case_bytes(c.width, c.height, 3, 8);
    let maps_phase = wh.saturating_mul(fields_texel + maps_texel);
    let png_phase = wh
        .saturating_mul(maps_texel + 3) // float maps + the 8-bit pixels
        .saturating_add(rgb_worst.saturating_mul(pngs + 2)); // PNGs + in flight
    Ok(Cost {
        bytes: maps_phase.max(png_phase),
        work,
    })
}

impl Recipe {
    /// Whether the maps tile seamlessly: the recipe is `tileable` and no
    /// layer uses a pattern that cannot repeat (wave rings, gradients).
    pub fn seamless(&self) -> Result<bool, TexError> {
        let c = self.compile()?;
        Ok(c.tile && c.fields.iter().flatten().all(|l| l.pattern.periodic()))
    }
}
