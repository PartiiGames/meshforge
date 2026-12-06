//! The recipe format: named scalar fields built from layers of patterns,
//! then PBR outputs (base colour, roughness, metallic, height, normal,
//! ambient occlusion, edge wear) read from those fields through ramps.
//!
//! ```json
//! {
//!   "size": 1024, "seed": 7, "tileable": true,
//!   "fields": [
//!     {"name": "grain", "layers": [
//!       {"pattern": {"type": "noise", "scale": [2, 24], "detail": 5}},
//!       {"pattern": {"type": "wave", "direction": "y", "scale": 6, "distortion": 2},
//!        "blend": "overlay", "opacity": 0.6}
//!     ]}
//!   ],
//!   "base_color": [{"field": "grain", "ramp": [
//!     {"pos": 0.0, "color": "#5a3a1e"}, {"pos": 1.0, "color": "#a8733f"}]}],
//!   "roughness": {"field": "grain", "ramp": [[0, 0.75], [1, 0.55]]},
//!   "height": {"field": "grain", "depth": 0.01},
//!   "normal": {}, "ao": {}
//! }
//! ```

use super::patterns::{Compiled, Pattern};
use super::TexError;
use serde::{Deserialize, Serialize};

/// Most fields in a recipe.
pub const MAX_FIELDS: usize = 32;
/// Most layers in one field or colour stack.
pub const MAX_LAYERS: usize = 32;
/// Most stops in one ramp.
pub const MAX_STOPS: usize = 64;
/// Largest texture side, texels.
pub const MAX_SIZE: u32 = 8192;

/// How a layer combines with what is below it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blend {
    /// Replace (default).
    #[default]
    Mix,
    /// a + b.
    Add,
    /// a - b.
    Subtract,
    /// a * b.
    Multiply,
    /// 1 - (1 - a)(1 - b).
    Screen,
    /// Multiply in the darks, screen in the lights (by a).
    Overlay,
    /// Pegtop soft light.
    SoftLight,
    /// |a - b|.
    Difference,
    /// min(a, b).
    Darken,
    /// max(a, b).
    Lighten,
}

impl Blend {
    #[inline]
    pub(crate) fn apply(self, a: f32, b: f32) -> f32 {
        match self {
            Blend::Mix => b,
            Blend::Add => a + b,
            Blend::Subtract => a - b,
            Blend::Multiply => a * b,
            Blend::Screen => 1.0 - (1.0 - a) * (1.0 - b),
            Blend::Overlay => {
                if a < 0.5 {
                    2.0 * a * b
                } else {
                    1.0 - 2.0 * (1.0 - a) * (1.0 - b)
                }
            }
            Blend::SoftLight => (1.0 - 2.0 * b) * a * a + 2.0 * b * a,
            Blend::Difference => (a - b).abs(),
            Blend::Darken => a.min(b),
            Blend::Lighten => a.max(b),
        }
    }
}

/// A colour: `"#rrggbb"` or `[r, g, b]`, both sRGB (as a colour picker
/// shows them). Ramps interpolate in linear light.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    untagged,
    expecting = "\"#rrggbb\" or an sRGB [r, g, b] with each 0..=1"
)]
pub enum Color {
    /// `"#rrggbb"`.
    Hex(String),
    /// `[r, g, b]`, sRGB, each 0..=1.
    Rgb([f32; 3]),
}

/// sRGB transfer function, encoded 0..1 to linear.
#[inline]
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        libm::powf((c + 0.055) / 1.055, 2.4)
    }
}

/// Linear 0..1 to sRGB-encoded 0..1.
#[inline]
pub fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * libm::powf(c, 1.0 / 2.4) - 0.055
    }
}

impl Color {
    /// The colour in linear light.
    pub fn linear(&self) -> Result<[f32; 3], TexError> {
        let s = match self {
            Color::Hex(h) => {
                let t = h.strip_prefix('#').unwrap_or(h);
                if t.len() != 6 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(TexError(format!("bad colour {h:?}: want \"#rrggbb\"")));
                }
                let v = u32::from_str_radix(t, 16).map_err(|e| TexError(e.to_string()))?;
                [
                    ((v >> 16) & 255) as f32 / 255.0,
                    ((v >> 8) & 255) as f32 / 255.0,
                    (v & 255) as f32 / 255.0,
                ]
            }
            Color::Rgb(c) => {
                for x in c {
                    if !(x.is_finite() && (0.0..=1.0).contains(x)) {
                        return Err(TexError(format!(
                            "colour components must be 0..=1, got {c:?}"
                        )));
                    }
                }
                *c
            }
        };
        Ok(s.map(srgb_to_linear))
    }
}

/// Per-layer value adjustments, applied in this order: `levels`, `power`,
/// `ramp`, `invert`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remap {
    /// `[lo, hi]`: maps lo..hi to 0..1 and clamps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels: Option<[f32; 2]>,
    /// Raises the (clamped) value to this power.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power: Option<f32>,
    /// Scalar ramp `[[pos, value], ...]`, linear between stops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ramp: Option<Vec<[f32; 2]>>,
    /// 1 - value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invert: bool,
}

fn d_one() -> f32 {
    1.0
}

/// One layer of a field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    /// The pattern.
    pub pattern: Pattern,
    /// Value adjustments.
    #[serde(default, flatten)]
    pub remap: Remap,
    /// Blend mode onto the layers below (default `mix`).
    #[serde(default)]
    pub blend: Blend,
    /// 0..=1 (default 1).
    #[serde(default = "d_one")]
    pub opacity: f32,
    /// Name of an earlier field that scales the opacity per texel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<String>,
}

/// A named scalar field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// Unique name.
    pub name: String,
    /// Layers, bottom first (the first layer blends onto 0).
    pub layers: Vec<Layer>,
}

/// A colour-ramp stop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorStop {
    /// Position, usually 0..=1.
    pub pos: f32,
    /// Colour.
    pub color: Color,
}

/// One layer of the base colour stack.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorLayer {
    /// A solid colour (instead of `field` + `ramp`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    /// Field read through `ramp`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// Colour ramp for `field` (default black to white).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ramp: Option<Vec<ColorStop>>,
    /// Blend mode (default `mix`), per channel in linear light.
    #[serde(default)]
    pub blend: Blend,
    /// 0..=1 (default 1).
    #[serde(default = "d_one")]
    pub opacity: f32,
    /// Field that scales the opacity per texel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<String>,
}

/// A scalar output (roughness, metallic): a constant, or a field through
/// an optional ramp.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScalarOut {
    /// Constant value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f32>,
    /// Field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// Scalar ramp `[[pos, value], ...]` for `field`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ramp: Option<Vec<[f32; 2]>>,
}

fn d_depth() -> f32 {
    0.02
}

/// The height map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeightOut {
    /// Field (0 = low, 1 = high).
    pub field: String,
    /// Relief depth of height 0..1, as a fraction of the tile width
    /// (default 0.02). Drives the normal map, AO and wear.
    #[serde(default = "d_depth")]
    pub depth: f32,
}

/// Normal map from the height map (glTF convention: +X right, +Y up).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalOut {
    /// Multiplies the height depth for the normals only (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength: Option<f32>,
}

/// Ambient occlusion from the height map (horizon search).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AoOut {
    /// Search radius as a fraction of the tile width (default 0.03).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    /// 0..=2 (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength: Option<f32>,
    /// Search directions, 4..=32 (default 8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directions: Option<u32>,
    /// Steps per direction, 2..=64 (default 10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
}

/// Edge wear: convex parts of the height map get a worn colour and
/// roughness (paint chipped off metal edges, scuffed stone corners).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WearOut {
    /// How much of the surface wears, 0..=1 (default 0.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<f32>,
    /// Curvature radius as a fraction of the tile width (default 0.005).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    /// Worn colour (default: base colour lightened).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    /// Worn roughness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    /// Worn metallic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic: Option<f32>,
    /// Field that breaks up the wear (multiplies the mask).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<String>,
}

fn d_size() -> u32 {
    512
}
fn d_true() -> bool {
    true
}

/// A procedural material recipe. See the module docs for an example.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// Texture width and height, texels, 1..=8192 (default 512).
    #[serde(default = "d_size")]
    pub size: u32,
    /// Height when it differs from `size`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_px: Option<u32>,
    /// Seed (default 0). Same recipe and seed, same texels.
    #[serde(default)]
    pub seed: u32,
    /// Seamless tiling (default true).
    #[serde(default = "d_true")]
    pub tileable: bool,
    /// Named scalar fields, in order (a field may use earlier fields).
    #[serde(default)]
    pub fields: Vec<Field>,
    /// Base colour stack (default mid grey).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub base_color: Vec<ColorLayer>,
    /// Roughness (default 0.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<ScalarOut>,
    /// Metallic (default 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic: Option<ScalarOut>,
    /// Height map (needed by normal, ao and wear).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<HeightOut>,
    /// Normal map from the height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<NormalOut>,
    /// Ambient occlusion from the height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ao: Option<AoOut>,
    /// Edge wear from the height's curvature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wear: Option<WearOut>,
}

// ---- compiled form -------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct CRemap {
    levels: Option<(f32, f32)>,
    power: Option<f32>,
    ramp: Option<Vec<[f32; 2]>>,
    invert: bool,
}

impl CRemap {
    #[inline]
    fn apply(&self, mut x: f32) -> f32 {
        if let Some((lo, hi)) = self.levels {
            x = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
        }
        if let Some(p) = self.power {
            x = libm::powf(x.clamp(0.0, 1.0), p);
        }
        if let Some(r) = &self.ramp {
            x = ramp1(r, x);
        }
        if self.invert {
            x = 1.0 - x;
        }
        x
    }
}

#[inline]
pub(crate) fn ramp1(r: &[[f32; 2]], x: f32) -> f32 {
    if x <= r[0][0] {
        return r[0][1];
    }
    for w in r.windows(2) {
        if x <= w[1][0] {
            let d = w[1][0] - w[0][0];
            let t = if d > 0.0 { (x - w[0][0]) / d } else { 1.0 };
            return w[0][1] + (w[1][1] - w[0][1]) * t;
        }
    }
    r[r.len() - 1][1]
}

#[inline]
pub(crate) fn ramp3(r: &[(f32, [f32; 3])], x: f32) -> [f32; 3] {
    if x <= r[0].0 {
        return r[0].1;
    }
    for w in r.windows(2) {
        if x <= w[1].0 {
            let d = w[1].0 - w[0].0;
            let t = if d > 0.0 { (x - w[0].0) / d } else { 1.0 };
            let (a, b) = (w[0].1, w[1].1);
            return [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ];
        }
    }
    r[r.len() - 1].1
}

#[derive(Clone, Debug)]
pub(crate) struct CLayer {
    pub(crate) pattern: Compiled,
    /// Cache slot shared by identical patterns (same type, parameters and
    /// seed) in the recipe: evaluated once per texel.
    slot: Option<usize>,
    remap: CRemap,
    blend: Blend,
    opacity: f32,
    mask: Option<usize>,
}

#[derive(Clone, Debug)]
pub(crate) enum CColorSrc {
    Solid([f32; 3]),
    Ramp(usize, Vec<(f32, [f32; 3])>),
}

#[derive(Clone, Debug)]
pub(crate) struct CColorLayer {
    src: CColorSrc,
    blend: Blend,
    opacity: f32,
    mask: Option<usize>,
}

#[derive(Clone, Debug)]
pub(crate) enum CScalar {
    Const(f32),
    Field(usize, Option<Vec<[f32; 2]>>),
}

impl CScalar {
    #[inline]
    pub(crate) fn eval(&self, f: &[f32]) -> f32 {
        match self {
            CScalar::Const(c) => *c,
            CScalar::Field(i, None) => f[*i].clamp(0.0, 1.0),
            CScalar::Field(i, Some(r)) => ramp1(r, f[*i]).clamp(0.0, 1.0),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CWear {
    pub(crate) amount: f32,
    pub(crate) radius: f32,
    pub(crate) color: Option<[f32; 3]>,
    pub(crate) roughness: Option<f32>,
    pub(crate) metallic: Option<f32>,
    pub(crate) mask: Option<usize>,
}

/// A validated recipe.
#[derive(Clone, Debug)]
pub(crate) struct Compiled_ {
    /// Number of shared pattern cache slots.
    pub(crate) slots: usize,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) tile: bool,
    pub(crate) fields: Vec<Vec<CLayer>>,
    pub(crate) color: Vec<CColorLayer>,
    pub(crate) roughness: CScalar,
    pub(crate) metallic: CScalar,
    pub(crate) height_field: Option<(usize, f32)>,
    pub(crate) normal: Option<f32>,
    pub(crate) ao: Option<(f32, f32, u32, u32)>,
    pub(crate) wear: Option<CWear>,
}

pub(crate) type CompiledRecipe = Compiled_;

fn chk(what: &str, x: f32, lo: f32, hi: f32) -> Result<f32, TexError> {
    if x.is_finite() && x >= lo && x <= hi {
        Ok(x)
    } else {
        Err(TexError(format!("{what} must be in {lo}..={hi}, got {x}")))
    }
}

fn sorted_ramp1(what: &str, r: &[[f32; 2]]) -> Result<Vec<[f32; 2]>, TexError> {
    if r.is_empty() || r.len() > MAX_STOPS {
        return Err(TexError(format!(
            "{what}: a ramp needs 1..={MAX_STOPS} stops"
        )));
    }
    let mut v = r.to_vec();
    for s in &v {
        chk(&format!("{what} position"), s[0], -1e3, 1e3)?;
        chk(&format!("{what} value"), s[1], -1e3, 1e3)?;
    }
    // Stable sort: equal positions keep their order (a hard step).
    v.sort_by(|a, b| a[0].total_cmp(&b[0]));
    Ok(v)
}

impl Recipe {
    /// Parses a recipe from JSON.
    pub fn from_json(s: &str) -> Result<Recipe, TexError> {
        serde_json::from_str(s).map_err(|e| TexError(format!("recipe: {e}")))
    }

    /// Texture size `(width, height)`.
    pub fn dims(&self) -> (u32, u32) {
        (self.size, self.height_px.unwrap_or(self.size))
    }

    pub(crate) fn compile(&self) -> Result<CompiledRecipe, TexError> {
        let (w, h) = self.dims();
        if w == 0 || h == 0 || w > MAX_SIZE || h > MAX_SIZE {
            return Err(TexError(format!("size must be 1..={MAX_SIZE}")));
        }
        if self.fields.len() > MAX_FIELDS {
            return Err(TexError(format!("at most {MAX_FIELDS} fields")));
        }
        let mut names: Vec<&str> = Vec::new();
        let mut fields = Vec::with_capacity(self.fields.len());
        // Patterns used more than once (fields excepted: they are free).
        let mut seen: Vec<&Pattern> = Vec::new();
        let mut counts: Vec<usize> = Vec::new();
        for f in &self.fields {
            for l in &f.layers {
                if matches!(l.pattern, Pattern::Field { .. } | Pattern::Constant { .. }) {
                    continue;
                }
                match seen.iter().position(|p| **p == l.pattern) {
                    Some(i) => counts[i] += 1,
                    None => {
                        seen.push(&l.pattern);
                        counts.push(1);
                    }
                }
            }
        }
        let shared: Vec<&Pattern> = seen
            .iter()
            .zip(&counts)
            .filter(|(_, &c)| c > 1)
            .map(|(p, _)| *p)
            .collect();
        for f in &self.fields {
            if f.name.is_empty() || f.name.len() > 64 {
                return Err(TexError("field names must be 1..=64 bytes".into()));
            }
            if names.contains(&f.name.as_str()) {
                return Err(TexError(format!("duplicate field {:?}", f.name)));
            }
            if f.layers.is_empty() || f.layers.len() > MAX_LAYERS {
                return Err(TexError(format!(
                    "field {:?} needs 1..={MAX_LAYERS} layers",
                    f.name
                )));
            }
            let lookup = |n: &str| names.iter().position(|x| *x == n);
            let mut layers = Vec::with_capacity(f.layers.len());
            for l in &f.layers {
                let r = &l.remap;
                let levels = match r.levels {
                    Some([lo, hi]) => {
                        chk("levels", lo, -1e3, 1e3)?;
                        chk("levels", hi, -1e3, 1e3)?;
                        if (hi - lo).abs() < 1e-6 {
                            return Err(TexError("levels lo and hi must differ".into()));
                        }
                        Some((lo, hi))
                    }
                    None => None,
                };
                layers.push(CLayer {
                    pattern: l.pattern.compile(self.tileable, self.seed, &lookup)?,
                    slot: shared.iter().position(|p| **p == l.pattern),
                    remap: CRemap {
                        levels,
                        power: r.power.map(|p| chk("power", p, 0.01, 100.0)).transpose()?,
                        ramp: r
                            .ramp
                            .as_deref()
                            .map(|x| sorted_ramp1("layer ramp", x))
                            .transpose()?,
                        invert: r.invert,
                    },
                    blend: l.blend,
                    opacity: chk("opacity", l.opacity, 0.0, 1.0)?,
                    mask: l
                        .mask
                        .as_deref()
                        .map(|m| {
                            lookup(m).ok_or_else(|| TexError(format!("unknown mask field {m:?}")))
                        })
                        .transpose()?,
                });
            }
            fields.push(layers);
            names.push(&f.name);
        }
        let lookup = |what: &str, n: &str| {
            names
                .iter()
                .position(|x| *x == n)
                .ok_or_else(|| TexError(format!("{what}: unknown field {n:?}")))
        };
        if self.base_color.len() > MAX_LAYERS {
            return Err(TexError(format!("base_color: at most {MAX_LAYERS} layers")));
        }
        let mut color = Vec::new();
        for c in &self.base_color {
            let src = match (&c.color, &c.field) {
                (Some(col), None) => {
                    if c.ramp.is_some() {
                        return Err(TexError("base_color: ramp needs field, not color".into()));
                    }
                    CColorSrc::Solid(col.linear()?)
                }
                (None, Some(f)) => {
                    let i = lookup("base_color", f)?;
                    let stops = match &c.ramp {
                        Some(r) => {
                            if r.is_empty() || r.len() > MAX_STOPS {
                                return Err(TexError(format!(
                                    "base_color: a ramp needs 1..={MAX_STOPS} stops"
                                )));
                            }
                            let mut v = Vec::with_capacity(r.len());
                            for s in r {
                                v.push((
                                    chk("ramp position", s.pos, -1e3, 1e3)?,
                                    s.color.linear()?,
                                ));
                            }
                            v.sort_by(|a, b| a.0.total_cmp(&b.0));
                            v
                        }
                        None => vec![(0.0, [0.0; 3]), (1.0, [1.0; 3])],
                    };
                    CColorSrc::Ramp(i, stops)
                }
                _ => {
                    return Err(TexError(
                        "base_color: each layer needs exactly one of color or field".into(),
                    ))
                }
            };
            color.push(CColorLayer {
                src,
                blend: c.blend,
                opacity: chk("opacity", c.opacity, 0.0, 1.0)?,
                mask: c
                    .mask
                    .as_deref()
                    .map(|m| lookup("base_color mask", m))
                    .transpose()?,
            });
        }
        let scalar = |what: &str, s: &Option<ScalarOut>, d: f32| -> Result<CScalar, TexError> {
            Ok(match s {
                None => CScalar::Const(d),
                Some(ScalarOut {
                    value: Some(v),
                    field: None,
                    ramp: None,
                }) => CScalar::Const(chk(what, *v, 0.0, 1.0)?),
                Some(ScalarOut {
                    value: None,
                    field: Some(f),
                    ramp,
                }) => CScalar::Field(
                    lookup(what, f)?,
                    ramp.as_deref().map(|r| sorted_ramp1(what, r)).transpose()?,
                ),
                _ => {
                    return Err(TexError(format!(
                        "{what}: give value, or field with an optional ramp"
                    )))
                }
            })
        };
        let roughness = scalar("roughness", &self.roughness, 0.5)?;
        let metallic = scalar("metallic", &self.metallic, 0.0)?;
        let height_field = match &self.height {
            Some(hh) => Some((
                lookup("height", &hh.field)?,
                chk("height depth", hh.depth, 0.0, 1.0)?,
            )),
            None => None,
        };
        let need_h = |what: &str| -> Result<(), TexError> {
            if height_field.is_none() {
                Err(TexError(format!("{what} needs height")))
            } else {
                Ok(())
            }
        };
        let normal = match &self.normal {
            Some(n) => {
                need_h("normal")?;
                Some(chk(
                    "normal strength",
                    n.strength.unwrap_or(1.0),
                    0.0,
                    100.0,
                )?)
            }
            None => None,
        };
        let ao = match &self.ao {
            Some(a) => {
                need_h("ao")?;
                let dirs = a.directions.unwrap_or(8);
                let steps = a.steps.unwrap_or(10);
                if !(4..=32).contains(&dirs) || !(2..=64).contains(&steps) {
                    return Err(TexError("ao: directions 4..=32, steps 2..=64".into()));
                }
                Some((
                    chk("ao radius", a.radius.unwrap_or(0.03), 1e-4, 0.25)?,
                    chk("ao strength", a.strength.unwrap_or(1.0), 0.0, 2.0)?,
                    dirs,
                    steps,
                ))
            }
            None => None,
        };
        let wear = match &self.wear {
            Some(wr) => {
                need_h("wear")?;
                Some(CWear {
                    amount: chk("wear amount", wr.amount.unwrap_or(0.3), 0.0, 1.0)?,
                    radius: chk("wear radius", wr.radius.unwrap_or(0.005), 1e-4, 0.1)?,
                    color: wr.color.as_ref().map(|c| c.linear()).transpose()?,
                    roughness: wr
                        .roughness
                        .map(|x| chk("wear roughness", x, 0.0, 1.0))
                        .transpose()?,
                    metallic: wr
                        .metallic
                        .map(|x| chk("wear metallic", x, 0.0, 1.0))
                        .transpose()?,
                    mask: wr
                        .mask
                        .as_deref()
                        .map(|m| lookup("wear mask", m))
                        .transpose()?,
                })
            }
            None => None,
        };
        Ok(Compiled_ {
            slots: shared.len(),
            width: w,
            height: h,
            tile: self.tileable,
            fields,
            color,
            roughness,
            metallic,
            height_field,
            normal,
            ao,
            wear,
        })
    }
}

impl CompiledRecipe {
    /// Evaluates every field at `(u, v)` into `out` (one value per field).
    #[inline]
    /// `cache` needs `slots` entries (scratch; overwritten).
    pub(crate) fn eval_fields(&self, u: f32, v: f32, out: &mut [f32], cache: &mut [f32]) {
        cache.iter_mut().for_each(|c| *c = f32::NAN);
        for (fi, layers) in self.fields.iter().enumerate() {
            let mut acc = 0.0f32;
            for l in layers {
                let raw = match l.slot {
                    Some(k) => {
                        if cache[k].is_nan() {
                            cache[k] = l.pattern.eval(u, v, &out[..fi]);
                        }
                        cache[k]
                    }
                    None => l.pattern.eval(u, v, &out[..fi]),
                };
                let x = l.remap.apply(raw);
                let mut o = l.opacity;
                if let Some(m) = l.mask {
                    o *= out[m].clamp(0.0, 1.0);
                }
                acc += (l.blend.apply(acc, x) - acc) * o;
            }
            out[fi] = acc;
        }
    }

    /// Base colour (linear) from field values.
    #[inline]
    pub(crate) fn eval_color(&self, f: &[f32]) -> [f32; 3] {
        let mut c = [0.18f32; 3];
        for l in &self.color {
            let x = match &l.src {
                CColorSrc::Solid(s) => *s,
                CColorSrc::Ramp(i, r) => ramp3(r, f[*i]),
            };
            let mut o = l.opacity;
            if let Some(m) = l.mask {
                o *= f[m].clamp(0.0, 1.0);
            }
            for k in 0..3 {
                c[k] += (l.blend.apply(c[k], x[k]) - c[k]) * o;
            }
        }
        c.map(|x| x.clamp(0.0, 1.0))
    }
}
