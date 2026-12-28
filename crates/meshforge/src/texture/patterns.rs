//! Texture patterns: the building blocks of a recipe layer. Each pattern
//! maps a point `(u, v)` of the texture tile ([0, 1) each way) to a scalar,
//! about 0..=1.
//!
//! With `tileable`, cell counts across the tile are rounded to whole
//! numbers and every lattice wraps, so the texture repeats without a seam.

use super::noise::{
    fractal, hash_u32, perlin2, simplex2, simplex4, worley2, Fractal, FractalParams, Metric,
};
use super::TexError;
use serde::{Deserialize, Serialize};

/// Cells across the tile: one number for both axes or `[x, y]`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged, expecting = "a number or an [x, y] pair")]
pub enum Scale {
    /// Same on both axes.
    Uniform(f32),
    /// Per axis.
    Xy([f32; 2]),
}

impl Scale {
    fn xy(self) -> [f32; 2] {
        match self {
            Scale::Uniform(s) => [s, s],
            Scale::Xy(s) => s,
        }
    }
}

/// Gradient-noise basis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// Perlin gradient noise (tiles exactly on its lattice).
    #[default]
    Perlin,
    /// Simplex noise (tiles through a 4D torus mapping).
    Simplex,
}

/// Fractal sum kind (Musgrave).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FractalArg {
    /// Fractional Brownian motion (Blender's "fBM").
    #[default]
    Fbm,
    /// Multifractal.
    Multifractal,
    /// Hybrid multifractal.
    Hybrid,
    /// Ridged multifractal.
    Ridged,
    /// Heterogeneous terrain.
    Hetero,
}

/// Cellular distance metric.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricArg {
    /// Straight-line distance.
    #[default]
    Euclidean,
    /// Sum of axis distances.
    Manhattan,
    /// Largest axis distance.
    Chebyshev,
    /// Minkowski distance with `exponent`.
    Minkowski,
}

/// What a Voronoi pattern outputs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoronoiFeature {
    /// Distance to the nearest point.
    #[default]
    F1,
    /// Distance to the second nearest point.
    F2,
    /// F2 minus F1 (bright cell borders).
    F2F1,
    /// Distance to the nearest cell border (0 on the border).
    Edge,
    /// A random value per cell (flat cells: stones, tiles).
    Cell,
}

/// Wave shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveKind {
    /// Straight bands.
    #[default]
    Bands,
    /// Concentric rings around the tile centre (not tileable).
    Rings,
}

/// Axis of a wave or gradient.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Varies along u.
    #[default]
    X,
    /// Varies along v.
    Y,
    /// Varies along u + v.
    Diagonal,
}

/// Wave profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    /// 0.5 - 0.5 cos(2 pi t).
    #[default]
    Sine,
    /// Rising ramp, fract(t).
    Saw,
    /// Up and down, 1 - |2 fract(t) - 1|.
    Triangle,
}

/// Gradient shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GradientKind {
    /// t.
    #[default]
    Linear,
    /// t squared.
    Quadratic,
    /// Smoothstep of t.
    Easing,
    /// (u + v) / 2.
    Diagonal,
    /// 1 at the tile centre, 0 at distance 0.5.
    Spherical,
    /// Spherical, squared.
    QuadraticSphere,
    /// Angle around the tile centre, 0..1.
    Radial,
}

/// What a brick pattern outputs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrickOutput {
    /// 1 on bricks, 0 in the mortar (soft edges with `mortar_smooth`).
    #[default]
    Mask,
    /// 1 in the mortar, 0 on bricks.
    Mortar,
    /// A random value per brick, 0 in the mortar.
    Value,
}

fn d_scale4() -> Scale {
    Scale::Uniform(4.0)
}
fn d_scale5() -> Scale {
    Scale::Uniform(5.0)
}
fn d_scale8() -> Scale {
    Scale::Uniform(8.0)
}
fn d_detail() -> f32 {
    4.0
}
fn d_half() -> f32 {
    0.5
}
fn d_one() -> f32 {
    1.0
}
fn d_two() -> f32 {
    2.0
}
fn d_cols() -> u32 {
    4
}
fn d_rows() -> u32 {
    8
}
fn d_mortar() -> f32 {
    0.06
}
fn d_freq2() -> u32 {
    2
}

crate::wire::tagged_enum! {
tag = "type", remote = "Pattern", cfg(feature = "texgen");
/// One pattern. Serialized with a `"type"` tag, e.g.
/// `{"type":"noise","scale":6,"detail":5}`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Pattern {
    /// Fractal gradient noise (Blender's Noise / Musgrave textures).
    Noise {
        /// Cells across the tile (default 4).
        #[serde(default = "d_scale4")]
        scale: Scale,
        /// `perlin` (default) or `simplex`.
        #[serde(default)]
        basis: Basis,
        /// `fbm` (default), `multifractal`, `hybrid`, `ridged`, `hetero`.
        #[serde(default)]
        fractal: FractalArg,
        /// Octaves, 1..=16, fractional allowed (default 4).
        #[serde(default = "d_detail")]
        detail: f32,
        /// Amplitude kept per octave, 0..=1 (default 0.5).
        #[serde(default = "d_half")]
        roughness: f32,
        /// Frequency multiplier per octave, 1..=8 (default 2).
        #[serde(default = "d_two")]
        lacunarity: f32,
        /// Multifractal offset (default 1).
        #[serde(default = "d_one")]
        offset: f32,
        /// Ridged/hybrid feedback gain (default 2).
        #[serde(default = "d_two")]
        gain: f32,
        /// Domain warp strength in cells (default 0).
        #[serde(default)]
        distortion: f32,
        /// Added to the recipe seed.
        #[serde(default)]
        seed: u32,
    },
    /// Worley / Voronoi cellular noise.
    Voronoi {
        /// Cells across the tile (default 5).
        #[serde(default = "d_scale5")]
        scale: Scale,
        /// Feature point jitter, 0 = grid, 1 = random (default 1).
        #[serde(default = "d_one")]
        randomness: f32,
        /// Distance metric (default euclidean).
        #[serde(default)]
        metric: MetricArg,
        /// Minkowski exponent, 0.1..=10 (default 0.5).
        #[serde(default = "d_half")]
        exponent: f32,
        /// Output (default `f1`).
        #[serde(default)]
        feature: VoronoiFeature,
        /// Added to the recipe seed.
        #[serde(default)]
        seed: u32,
    },
    /// Bands or rings, optionally distorted by noise.
    Wave {
        /// `bands` (default) or `rings`.
        #[serde(default)]
        kind: WaveKind,
        /// Band direction (default `x`).
        #[serde(default)]
        direction: Direction,
        /// `sine` (default), `saw`, `triangle`.
        #[serde(default)]
        profile: Profile,
        /// Waves across the tile (default 5).
        #[serde(default = "d_scale5")]
        scale: Scale,
        /// Phase offset in waves (default 0).
        #[serde(default)]
        phase: f32,
        /// Noise distortion of the wave position, in waves (default 0).
        #[serde(default)]
        distortion: f32,
        /// Distortion noise octaves (default 2).
        #[serde(default = "d_two")]
        detail: f32,
        /// Distortion noise cells per wave (default 1).
        #[serde(default = "d_one")]
        detail_scale: f32,
        /// Distortion noise roughness (default 0.5).
        #[serde(default = "d_half")]
        detail_roughness: f32,
        /// Added to the recipe seed.
        #[serde(default)]
        seed: u32,
    },
    /// A ramp across the tile (not tileable, except as a pattern input).
    Gradient {
        /// Shape (default `linear`).
        #[serde(default)]
        kind: GradientKind,
        /// Axis for linear/quadratic/easing (default `x`).
        #[serde(default)]
        direction: Direction,
    },
    /// Running-bond bricks.
    Brick {
        /// Bricks per row across the tile (default 4).
        #[serde(default = "d_cols")]
        columns: u32,
        /// Rows across the tile (default 8; rounded up to even when the
        /// offset repeats every 2 rows and the texture tiles).
        #[serde(default = "d_rows")]
        rows: u32,
        /// Mortar width as a fraction of the row height (default 0.06).
        #[serde(default = "d_mortar")]
        mortar: f32,
        /// Soft mortar edge, 0..=1 (default 0).
        #[serde(default)]
        mortar_smooth: f32,
        /// Row shift as a fraction of a brick (default 0.5).
        #[serde(default = "d_half")]
        offset: f32,
        /// Shift every Nth row (default 2).
        #[serde(default = "d_freq2")]
        offset_frequency: u32,
        /// Output (default `mask`).
        #[serde(default)]
        output: BrickOutput,
        /// Added to the recipe seed.
        #[serde(default)]
        seed: u32,
    },
    /// Two-colour checker: 1 on even squares, 0 on odd.
    Checker {
        /// Squares across the tile (default 8).
        #[serde(default = "d_scale8")]
        scale: Scale,
    },
    /// The value of an earlier field of the recipe.
    Field {
        /// Field name.
        name: String,
    },
    /// A constant.
    Constant {
        /// The value.
        value: f32,
    },
}
}

/// Most cells across the tile per axis.
pub const MAX_SCALE: f32 = 4096.0;
/// Most noise octaves.
pub const MAX_OCTAVES: usize = 16;

/// A pattern ready to evaluate.
#[derive(Clone, Debug)]
pub(crate) enum Compiled {
    Noise {
        basis: Basis,
        params: FractalParams,
        /// Per-octave frequency (x, y).
        freqs: Vec<[f32; 2]>,
        /// Per-octave lattice period (0 = none).
        periods: Vec<[i32; 2]>,
        distortion: f32,
        tile: bool,
        seed: u32,
    },
    Voronoi {
        s: [f32; 2],
        p: [i32; 2],
        jitter: f32,
        metric: Metric,
        feature: VoronoiFeature,
        seed: u32,
    },
    Wave {
        kind: WaveKind,
        direction: Direction,
        profile: Profile,
        s: [f32; 2],
        phase: f32,
        distortion: f32,
        warp: Option<Box<Compiled>>,
    },
    Gradient {
        kind: GradientKind,
        direction: Direction,
    },
    Brick {
        columns: f32,
        rows: f32,
        mortar: f32,
        smooth: f32,
        offset: f32,
        freq: u32,
        output: BrickOutput,
        seed: u32,
    },
    Checker {
        s: [f32; 2],
    },
    Field(usize),
    Constant(f32),
}

impl Compiled {
    /// Whether the pattern repeats across the tile edges when compiled
    /// tileable (wave rings and gradients do not).
    pub(crate) fn periodic(&self) -> bool {
        match self {
            Compiled::Wave {
                kind: WaveKind::Rings,
                ..
            }
            | Compiled::Gradient { .. } => false,
            Compiled::Wave { warp, .. } => warp.as_ref().is_none_or(|w| w.periodic()),
            _ => true,
        }
    }
}

fn finite(what: &str, x: f32, lo: f32, hi: f32) -> Result<f32, TexError> {
    if x.is_finite() && x >= lo && x <= hi {
        Ok(x)
    } else {
        Err(TexError(format!("{what} must be in {lo}..={hi}, got {x}")))
    }
}

fn cells(what: &str, s: Scale, tile: bool) -> Result<([f32; 2], [i32; 2]), TexError> {
    let [x, y] = s.xy();
    let x = finite(what, x, 1e-3, MAX_SCALE)?;
    let y = finite(what, y, 1e-3, MAX_SCALE)?;
    if tile {
        let rx = x.round().max(1.0);
        let ry = y.round().max(1.0);
        Ok(([rx, ry], [rx as i32, ry as i32]))
    } else {
        Ok(([x, y], [0, 0]))
    }
}

impl Pattern {
    /// Validates and prepares the pattern. `field` resolves a field name
    /// to its index among the fields defined so far.
    pub(crate) fn compile(
        &self,
        tile: bool,
        seed: u32,
        field: &dyn Fn(&str) -> Option<usize>,
    ) -> Result<Compiled, TexError> {
        Ok(match self {
            Pattern::Noise {
                scale,
                basis,
                fractal,
                detail,
                roughness,
                lacunarity,
                offset,
                gain,
                distortion,
                seed: s,
            } => {
                let (base, _) = cells("noise scale", *scale, tile)?;
                let detail = finite("noise detail", *detail, 1.0, MAX_OCTAVES as f32)?;
                let lac = finite("noise lacunarity", *lacunarity, 1.0, 8.0)?;
                let n = (detail.ceil() as usize).clamp(1, MAX_OCTAVES);
                let mut freqs = Vec::with_capacity(n);
                let mut periods = Vec::with_capacity(n);
                let mut m = 1.0f32;
                for _ in 0..n {
                    let mut f = [base[0] * m, base[1] * m];
                    if tile {
                        f = [f[0].round().max(1.0), f[1].round().max(1.0)];
                        periods.push([f[0] as i32, f[1] as i32]);
                    } else {
                        periods.push([0, 0]);
                    }
                    if f[0] > 1e6 || f[1] > 1e6 {
                        return Err(TexError("noise frequency too high".into()));
                    }
                    freqs.push(f);
                    m *= lac;
                }
                Compiled::Noise {
                    basis: *basis,
                    params: FractalParams {
                        kind: match fractal {
                            FractalArg::Fbm => Fractal::Fbm,
                            FractalArg::Multifractal => Fractal::Multifractal,
                            FractalArg::Hybrid => Fractal::Hybrid,
                            FractalArg::Ridged => Fractal::Ridged,
                            FractalArg::Hetero => Fractal::Hetero,
                        },
                        octaves: detail,
                        gain: finite("noise roughness", *roughness, 0.0, 1.0)?,
                        lacunarity: lac,
                        offset: finite("noise offset", *offset, -4.0, 4.0)?,
                        ridge_gain: finite("noise gain", *gain, 0.0, 16.0)?,
                    },
                    freqs,
                    periods,
                    distortion: finite("noise distortion", *distortion, 0.0, 64.0)?,
                    tile,
                    seed: hash_u32(seed.wrapping_add(*s)),
                }
            }
            Pattern::Voronoi {
                scale,
                randomness,
                metric,
                exponent,
                feature,
                seed: s,
            } => {
                let (sc, p) = cells("voronoi scale", *scale, tile)?;
                let e = finite("voronoi exponent", *exponent, 0.1, 10.0)?;
                Compiled::Voronoi {
                    s: sc,
                    p,
                    jitter: finite("voronoi randomness", *randomness, 0.0, 1.0)?,
                    metric: match metric {
                        MetricArg::Euclidean => Metric::Euclidean,
                        MetricArg::Manhattan => Metric::Manhattan,
                        MetricArg::Chebyshev => Metric::Chebyshev,
                        MetricArg::Minkowski => Metric::Minkowski(e),
                    },
                    feature: *feature,
                    seed: hash_u32(seed.wrapping_add(*s) ^ 0x51ed_270b),
                }
            }
            Pattern::Wave {
                kind,
                direction,
                profile,
                scale,
                phase,
                distortion,
                detail,
                detail_scale,
                detail_roughness,
                seed: s,
            } => {
                let (sc, _) = cells("wave scale", *scale, tile)?;
                let distortion = finite("wave distortion", *distortion, 0.0, 64.0)?;
                let warp = if distortion > 0.0 {
                    let ds = finite("wave detail_scale", *detail_scale, 1e-3, 64.0)?;
                    let n = Pattern::Noise {
                        scale: Scale::Xy([sc[0] * ds, sc[1] * ds]),
                        basis: Basis::Perlin,
                        fractal: FractalArg::Fbm,
                        detail: *detail,
                        roughness: *detail_roughness,
                        lacunarity: 2.0,
                        offset: 1.0,
                        gain: 2.0,
                        distortion: 0.0,
                        seed: s.wrapping_add(0x7a3d),
                    };
                    Some(Box::new(n.compile(tile, seed, field)?))
                } else {
                    None
                };
                Compiled::Wave {
                    kind: *kind,
                    direction: *direction,
                    profile: *profile,
                    s: sc,
                    phase: finite("wave phase", *phase, -1e4, 1e4)?,
                    distortion,
                    warp,
                }
            }
            Pattern::Gradient { kind, direction } => Compiled::Gradient {
                kind: *kind,
                direction: *direction,
            },
            Pattern::Brick {
                columns,
                rows,
                mortar,
                mortar_smooth,
                offset,
                offset_frequency,
                output,
                seed: s,
            } => {
                if *columns == 0 || *columns > 4096 || *rows == 0 || *rows > 4096 {
                    return Err(TexError("brick columns and rows must be 1..=4096".into()));
                }
                if *offset_frequency == 0 || *offset_frequency > 64 {
                    return Err(TexError("brick offset_frequency must be 1..=64".into()));
                }
                let mut r = *rows;
                if tile && r % offset_frequency != 0 {
                    r += offset_frequency - r % offset_frequency;
                }
                Compiled::Brick {
                    columns: *columns as f32,
                    rows: r as f32,
                    mortar: finite("brick mortar", *mortar, 0.0, 0.9)?,
                    smooth: finite("brick mortar_smooth", *mortar_smooth, 0.0, 1.0)?,
                    offset: finite("brick offset", *offset, 0.0, 1.0)?,
                    freq: *offset_frequency,
                    output: *output,
                    seed: hash_u32(seed.wrapping_add(*s) ^ 0x1b87_3593),
                }
            }
            Pattern::Checker { scale } => {
                let (s, _) = cells("checker scale", *scale, tile)?;
                Compiled::Checker { s }
            }
            Pattern::Field { name } => Compiled::Field(field(name).ok_or_else(|| {
                TexError(format!(
                    "unknown field {name:?} (fields can only use earlier fields)"
                ))
            })?),
            Pattern::Constant { value } => {
                Compiled::Constant(finite("constant value", *value, -1e6, 1e6)?)
            }
        })
    }
}

#[inline]
fn fract(x: f32) -> f32 {
    x - x.floor()
}

impl Compiled {
    /// Evaluates at tile point `(u, v)`; `fields` holds the values of the
    /// fields defined before this one at the same texel.
    #[inline]
    pub(crate) fn eval(&self, u: f32, v: f32, fields: &[f32]) -> f32 {
        match self {
            Compiled::Noise {
                basis,
                params,
                freqs,
                periods,
                distortion,
                tile,
                seed,
            } => {
                let (mut u, mut v) = (u, v);
                if *distortion > 0.0 {
                    // Warp by two decorrelated single-octave noises at the
                    // base frequency (periodic when tiling).
                    let f = freqs[0];
                    let p = periods[0];
                    let wx = perlin2(u * f[0], v * f[1], p[0], p[1], seed ^ 0xa5a5_1234);
                    let wy = perlin2(u * f[0], v * f[1], p[0], p[1], seed ^ 0x3c3c_9876);
                    u += distortion * wx / f[0];
                    v += distortion * wy / f[1];
                }
                noise_sum(*basis, params, freqs, periods, *tile, *seed, u, v)
            }
            Compiled::Voronoi {
                s,
                p,
                jitter,
                metric,
                feature,
                seed,
            } => {
                let second = matches!(feature, VoronoiFeature::F2 | VoronoiFeature::F2F1);
                let edge = matches!(feature, VoronoiFeature::Edge);
                let c = worley2(
                    u * s[0],
                    v * s[1],
                    p[0],
                    p[1],
                    *jitter,
                    *metric,
                    second,
                    edge,
                    *seed,
                );
                match feature {
                    VoronoiFeature::F1 => c.f1,
                    VoronoiFeature::F2 => c.f2,
                    VoronoiFeature::F2F1 => c.f2 - c.f1,
                    VoronoiFeature::Edge => c.edge,
                    VoronoiFeature::Cell => c.cell,
                }
            }
            Compiled::Wave {
                kind,
                direction,
                profile,
                s,
                phase,
                distortion,
                warp,
            } => {
                let mut t = match kind {
                    WaveKind::Bands => match direction {
                        Direction::X => u * s[0],
                        Direction::Y => v * s[1],
                        Direction::Diagonal => u * s[0] + v * s[1],
                    },
                    WaveKind::Rings => {
                        let dx = (u - 0.5) * s[0];
                        let dy = (v - 0.5) * s[1];
                        (dx * dx + dy * dy).sqrt()
                    }
                };
                if let Some(w) = warp {
                    t += distortion * (w.eval(u, v, fields) - 0.5) * 2.0;
                }
                let t = t + phase;
                match profile {
                    Profile::Sine => 0.5 - 0.5 * libm::cosf(std::f32::consts::TAU * fract(t)),
                    Profile::Saw => fract(t),
                    Profile::Triangle => 1.0 - (2.0 * fract(t) - 1.0).abs(),
                }
            }
            Compiled::Gradient { kind, direction } => {
                let t = match direction {
                    Direction::X => u,
                    Direction::Y => v,
                    Direction::Diagonal => (u + v) * 0.5,
                };
                let dx = u - 0.5;
                let dy = v - 0.5;
                let r = (dx * dx + dy * dy).sqrt();
                match kind {
                    GradientKind::Linear => t,
                    GradientKind::Quadratic => t.max(0.0) * t.max(0.0),
                    GradientKind::Easing => {
                        let t = t.clamp(0.0, 1.0);
                        t * t * (3.0 - 2.0 * t)
                    }
                    GradientKind::Diagonal => (u + v) * 0.5,
                    GradientKind::Spherical => (1.0 - r * 2.0).max(0.0),
                    GradientKind::QuadraticSphere => {
                        let s = (1.0 - r * 2.0).max(0.0);
                        s * s
                    }
                    GradientKind::Radial => {
                        fract(libm::atan2f(dy, dx) * (0.5 / std::f32::consts::PI) + 0.5)
                    }
                }
            }
            Compiled::Brick {
                columns,
                rows,
                mortar,
                smooth,
                offset,
                freq,
                output,
                seed,
            } => {
                // Half a row and half a brick in, so the tile seams run
                // through bricks, not along mortar lines.
                let y = v * rows + 0.5;
                let row = y.floor();
                let ri = row as i32;
                let shift = if ri.rem_euclid(*freq as i32) != 0 {
                    offset * (ri.rem_euclid(*freq as i32)) as f32
                } else {
                    0.0
                };
                let x = u * columns + 0.5 + shift;
                let col = x.floor();
                let ci = (col as i32).rem_euclid(*columns as i32);
                let fx = x - col;
                let fy = y - row;
                // Distance to the nearest brick border in row-height units
                // (brick width is (rows / columns) row heights).
                let bw = rows / columns;
                let dx = fx.min(1.0 - fx) * bw;
                let dy = fy.min(1.0 - fy);
                let d = dx.min(dy);
                let half = mortar * 0.5;
                let m = if *smooth > 0.0 {
                    let w = (smooth * half).max(1e-6);
                    let t = ((d - half) / w).clamp(0.0, 1.0);
                    t * t * (3.0 - 2.0 * t)
                } else {
                    (d >= half) as u8 as f32
                };
                match output {
                    BrickOutput::Mask => m,
                    BrickOutput::Mortar => 1.0 - m,
                    BrickOutput::Value => {
                        let rr = (ri.rem_euclid(*rows as i32)) as u32;
                        let h = hash_u32((ci as u32) ^ hash_u32(rr ^ seed));
                        m * super::noise::unit(h)
                    }
                }
            }
            Compiled::Checker { s } => {
                let a = (u * s[0]).floor() as i64 + (v * s[1]).floor() as i64;
                (a.rem_euclid(2) == 0) as u8 as f32
            }
            Compiled::Field(i) => fields[*i],
            Compiled::Constant(c) => *c,
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn noise_sum(
    basis: Basis,
    params: &FractalParams,
    freqs: &[[f32; 2]],
    periods: &[[i32; 2]],
    tile: bool,
    seed: u32,
    u: f32,
    v: f32,
) -> f32 {
    // `fractal` takes one frequency per octave for its bookkeeping; the
    // real (x, y) frequencies are looked up by octave index.
    let mut fl = [0.0f32; MAX_OCTAVES];
    for (o, f) in freqs.iter().enumerate() {
        fl[o] = f[0];
    }
    fractal(params, &fl[..freqs.len()], |o, _| {
        let f = freqs[o];
        let s = seed.wrapping_add((o as u32).wrapping_mul(0x9e37_79b9));
        match basis {
            Basis::Perlin => perlin2(u * f[0], v * f[1], periods[o][0], periods[o][1], s),
            Basis::Simplex => {
                if tile {
                    // Torus mapping: a circle per axis with circumference
                    // equal to the frequency keeps the feature size.
                    let r0 = f[0] / std::f32::consts::TAU;
                    let r1 = f[1] / std::f32::consts::TAU;
                    let a = u * std::f32::consts::TAU;
                    let b = v * std::f32::consts::TAU;
                    simplex4(
                        r0 * libm::cosf(a),
                        r0 * libm::sinf(a),
                        r1 * libm::cosf(b),
                        r1 * libm::sinf(b),
                        s,
                    ) * 1.25
                } else {
                    simplex2(u * f[0], v * f[1], s)
                }
            }
        }
    })
}
