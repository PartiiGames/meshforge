//! Procedural textures: seeded, deterministic, seamless PBR image maps
//! (base colour, roughness, metallic, height, normal, ambient occlusion,
//! edge wear) from a small JSON recipe of pattern layers.
//!
//! - [`noise`]: Perlin, simplex, Worley and Musgrave fractal primitives.
//! - [`Pattern`]: noise, voronoi, wave, gradient, brick, checker.
//! - [`Recipe`]: named fields of blended layers, colour ramps and maps.
//! - [`presets`]: wood, stone, brick, metal, fabric, grass, dirt, rust, ...
//! - [`generate`]: evaluates a recipe into [`PbrTextures`] (multithreaded
//!   with the `rayon` feature; the texels do not depend on the thread count).
//! - [`cost`]: peak memory and work of a call, before it runs.
//! - [`prop_maps`], [`foliage`]: small tintable maps for the `asset` props.
//! - [`png`]: PNG output of the maps (over `io::png_encode`).
//!
//! ```
//! use meshforge::texture::{generate, presets};
//! let mut r = presets::get("wood").unwrap();
//! r.size = 64;
//! let t = generate(&r).unwrap();
//! assert_eq!(t.base_color.data.len(), 64 * 64 * 3);
//! ```

mod cost;
mod foliage;
pub use foliage::foliage;
pub use cost::{cost, Cost, LAYER_WORK};
pub mod maps;
pub mod noise;
mod patterns;
pub mod png;
pub mod presets;
mod props;
pub use props::{is_prop_map, prop_maps, quantize, PropMap, NEUTRAL};
mod recipe;
mod surface;
pub use surface::{generate_triplanar, Surface, SurfaceOptions, SurfaceTextures};

pub use patterns::{
    Basis, BrickOutput, Direction, FractalArg, GradientKind, MetricArg, Pattern, Profile, Scale,
    VoronoiFeature, WaveKind,
};
pub use recipe::{
    linear_to_srgb, srgb_to_linear, AoOut, Blend, Color, ColorLayer, ColorStop, Field, HeightOut,
    Layer, NormalOut, Recipe, Remap, ScalarOut, WearOut, MAX_FIELDS, MAX_LAYERS, MAX_SIZE,
    MAX_STOPS,
};

/// A recipe or texture error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TexError(pub String);

impl std::fmt::Display for TexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TexError {}

/// A float image, row-major from the top row, channels interleaved.
#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    /// Width, texels.
    pub width: u32,
    /// Height, texels.
    pub height: u32,
    /// Channels per texel (1 or 3).
    pub channels: u32,
    /// `width * height * channels` values.
    pub data: Vec<f32>,
}

impl Texture {
    fn new(width: u32, height: u32, channels: u32) -> Texture {
        Texture {
            width,
            height,
            channels,
            data: vec![0.0; (width as usize) * (height as usize) * channels as usize],
        }
    }
}

/// The maps a recipe makes. Colours are linear light; `normal` holds unit
/// tangent-space vectors (glTF convention: +X right, +Y up, +Z out).
#[derive(Clone, Debug)]
pub struct PbrTextures {
    /// Linear RGB.
    pub base_color: Texture,
    /// 0..=1.
    pub roughness: Texture,
    /// 0..=1.
    pub metallic: Texture,
    /// 0..=1 (with a `height` output).
    pub height: Option<Texture>,
    /// Unit vectors (with a `normal` output).
    pub normal: Option<Texture>,
    /// 1 = open, 0 = occluded (with an `ao` output).
    pub ao: Option<Texture>,
    /// Wear mask 0..=1 (with a `wear` output).
    pub wear: Option<Texture>,
}

/// Runs `f(row, row_slice)` for every row of a `w x h x c` buffer, in
/// parallel with the `rayon` feature. Each row is written by one call, so
/// the result does not depend on the thread count.
pub(crate) fn for_rows(
    data: &mut [f32],
    row_len: usize,
    f: impl Fn(usize, &mut [f32]) + Sync + Send,
) {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        data.par_chunks_mut(row_len)
            .enumerate()
            .for_each(|(y, r)| f(y, r));
    }
    #[cfg(not(feature = "rayon"))]
    {
        for (y, r) in data.chunks_mut(row_len).enumerate() {
            f(y, r);
        }
    }
}

/// Evaluates a recipe into texture maps.
pub fn generate(recipe: &Recipe) -> Result<PbrTextures, TexError> {
    let c = recipe.compile()?;
    let (w, h) = (c.width as usize, c.height as usize);
    let nf = c.fields.len();
    // Every field at every texel, field-major per texel: [y][x][field].
    let mut fields = vec![0.0f32; w * h * nf.max(1)];
    if nf > 0 {
        for_rows(&mut fields, w * nf, |y, row| {
            let v = (y as f32 + 0.5) / h as f32;
            let mut cache = vec![0.0f32; c.slots];
            for x in 0..w {
                let u = (x as f32 + 0.5) / w as f32;
                c.eval_fields(u, v, &mut row[x * nf..(x + 1) * nf], &mut cache);
            }
        });
    }
    Ok(finish(&c, &fields, c.tile))
}

/// Colour, scalar and height-derived maps from per-texel field values
/// (`[y][x][field]`, `max(1, fields)` values per texel). `tile` makes the
/// height-derived maps wrap.
pub(crate) fn finish(c: &recipe::CompiledRecipe, fields: &[f32], tile: bool) -> PbrTextures {
    let (w, h) = (c.width as usize, c.height as usize);
    let nf = c.fields.len();
    let nf1 = nf.max(1);
    let mut base = Texture::new(w as u32, h as u32, 3);
    for_rows(&mut base.data, w * 3, |y, row| {
        for x in 0..w {
            let f = &fields[(y * w + x) * nf1..(y * w + x) * nf1 + nf];
            row[x * 3..x * 3 + 3].copy_from_slice(&c.eval_color(f));
        }
    });
    let scalar = |s: &recipe::CScalar| {
        let mut t = Texture::new(w as u32, h as u32, 1);
        for_rows(&mut t.data, w, |y, row| {
            for (x, o) in row.iter_mut().enumerate() {
                let i = (y * w + x) * nf1;
                *o = s.eval(&fields[i..i + nf]);
            }
        });
        t
    };
    let mut roughness = scalar(&c.roughness);
    let mut metallic = scalar(&c.metallic);
    let mut out = PbrTextures {
        base_color: base,
        roughness: Texture::new(0, 0, 1),
        metallic: Texture::new(0, 0, 1),
        height: None,
        normal: None,
        ao: None,
        wear: None,
    };
    if let Some((fi, depth)) = c.height_field {
        let mut ht = Texture::new(w as u32, h as u32, 1);
        for_rows(&mut ht.data, w, |y, row| {
            for (x, o) in row.iter_mut().enumerate() {
                *o = fields[(y * w + x) * nf1 + fi].clamp(0.0, 1.0);
            }
        });
        if let Some(s) = c.normal {
            out.normal = Some(maps::normal_from_height(&ht, depth * s, tile));
        }
        if let Some((radius, strength, dirs, steps)) = c.ao {
            out.ao = Some(maps::ao_from_height(
                &ht, depth, radius, strength, dirs, steps, tile,
            ));
        }
        if let Some(wr) = &c.wear {
            let mut mask = maps::convexity_mask(&ht, wr.radius, wr.amount, tile);
            if let Some(m) = wr.mask {
                for (i, x) in mask.data.iter_mut().enumerate() {
                    *x *= fields[i * nf1 + m].clamp(0.0, 1.0);
                }
            }
            for (i, &m) in mask.data.iter().enumerate() {
                if m <= 0.0 {
                    continue;
                }
                let bc = &mut out.base_color.data[i * 3..i * 3 + 3];
                let worn = wr.color.unwrap_or([
                    (bc[0] * 1.6 + 0.08).min(1.0),
                    (bc[1] * 1.6 + 0.08).min(1.0),
                    (bc[2] * 1.6 + 0.08).min(1.0),
                ]);
                for k in 0..3 {
                    bc[k] += (worn[k] - bc[k]) * m;
                }
                if let Some(r) = wr.roughness {
                    roughness.data[i] += (r - roughness.data[i]) * m;
                }
                if let Some(mt) = wr.metallic {
                    metallic.data[i] += (mt - metallic.data[i]) * m;
                }
            }
            out.wear = Some(mask);
        }
        out.height = Some(ht);
    }
    out.roughness = roughness;
    out.metallic = metallic;
    out
}

/// Evaluates only the fields of a recipe at arbitrary tile points (for
/// triplanar and UV-space sampling). Returns `points.len() * fields`
/// values, point-major.
pub fn sample_fields(recipe: &Recipe, points: &[[f32; 2]]) -> Result<Vec<f32>, TexError> {
    let c = recipe.compile()?;
    let nf = c.fields.len();
    let mut out = vec![0.0f32; points.len() * nf];
    if nf > 0 {
        let mut cache = vec![0.0f32; c.slots];
        for (p, o) in points.iter().zip(out.chunks_mut(nf)) {
            c.eval_fields(p[0], p[1], o, &mut cache);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny(json: &str) -> PbrTextures {
        generate(&Recipe::from_json(json).unwrap()).unwrap()
    }

    #[test]
    fn checker_exact() {
        let t = tiny(
            r##"{"size":8,"fields":[{"name":"c","layers":[{"pattern":{"type":"checker","scale":2}}]}],
            "base_color":[{"field":"c"}]}"##,
        );
        // Texel (0,0): even square -> white; (4,0): odd -> black.
        assert_eq!(t.base_color.data[0], 1.0);
        assert_eq!(t.base_color.data[4 * 3], 0.0);
        assert_eq!(t.base_color.data[(4 * 8 + 4) * 3], 1.0);
    }

    #[test]
    fn every_preset_generates_and_tiles() {
        for name in presets::NAMES {
            let mut r = presets::get(name).unwrap();
            r.size = 48;
            let t = generate(&r).unwrap_or_else(|e| panic!("{name}: {e}"));
            for x in &t.base_color.data {
                assert!(x.is_finite() && (0.0..=1.0).contains(x), "{name}");
            }
            // Exact tiling: every field repeats with period 1 in u and v.
            let pts: Vec<[f32; 2]> = (0..64)
                .map(|k| [(k % 8) as f32 / 8.0 + 0.031, (k / 8) as f32 / 8.0 + 0.017])
                .collect();
            let shifted = |du: f32, dv: f32| -> Vec<[f32; 2]> {
                pts.iter().map(|p| [p[0] + du, p[1] + dv]).collect()
            };
            let a = sample_fields(&r, &pts).unwrap();
            for (du, dv) in [(1.0, 0.0), (0.0, 1.0), (-1.0, 2.0)] {
                let b = sample_fields(&r, &shifted(du, dv)).unwrap();
                for (x, y) in a.iter().zip(&b) {
                    assert!(
                        (x - y).abs() < 2e-3,
                        "{name}: {x} vs {y} at shift {du},{dv}"
                    );
                }
            }
            assert!(t.normal.is_some() && t.height.is_some(), "{name}");
        }
    }

    #[test]
    fn seed_changes_output_and_is_deterministic() {
        let mut r = presets::get("stone").unwrap();
        r.size = 32;
        let a = generate(&r).unwrap();
        let b = generate(&r).unwrap();
        assert_eq!(a.base_color.data, b.base_color.data);
        r.seed = 99;
        let c = generate(&r).unwrap();
        assert_ne!(a.base_color.data, c.base_color.data);
    }

    #[test]
    fn rejects_bad_recipes() {
        for bad in [
            r#"{"size":0}"#,
            r#"{"size":99999}"#,
            r#"{"fields":[{"name":"a","layers":[{"pattern":{"type":"field","name":"a"}}]}]}"#,
            r#"{"fields":[{"name":"a","layers":[{"pattern":{"type":"noise","scale":1e9}}]}]}"#,
            r#"{"fields":[{"name":"a","layers":[{"pattern":{"type":"noise","bogus":1}}]}]}"#,
            r#"{"normal":{}}"#,
            r##"{"base_color":[{"color":"#zzzzzz"}]}"##,
            r#"{"fields":[{"name":"a","layers":[{"pattern":{"type":"noise","detail":"NaN"}}]}]}"#,
        ] {
            let r = Recipe::from_json(bad).and_then(|r| generate(&r).map(|_| ()));
            assert!(r.is_err(), "accepted {bad}");
        }
    }
}
