//! `bake_ao` and `bake_normal`: bake maps of an object into session images
//! (PNG) over one of its UV sets, for a material's occlusion or normal map.
//!
//! Like `load_image`, the images are session state outside undo: baking is
//! not an undo step, and undo/restore never remove an image. The objects
//! themselves are not changed.

#[cfg(feature = "bake")]
use super::texture_cmd::{ImageInfo, SessionImage};
#[cfg(feature = "bake")]
use super::{CommandError, CommandResult, Session};
use serde::{Deserialize, Serialize};

/// Normals a bake shades with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BakeNormalsArg {
    /// The mesh's own normals (an import's, else smooth), as export shows it.
    #[default]
    Mesh,
    /// Smooth everywhere.
    Smooth,
    /// One normal per face.
    Flat,
}

/// Space of a baked normal map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NormalSpaceArg {
    /// MikkTSpace tangent space (glTF's normal map).
    #[default]
    Tangent,
    /// Object (world) space.
    Object,
}

/// What a bake produced.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BakeInfo {
    /// Map kind (`ao`, `normal`, `curvature`, `thickness`).
    pub map: String,
    /// Image width, texels.
    pub width: u32,
    /// Image height, texels.
    pub height: u32,
    /// Samples per texel (rays for AO, footprint samples for normals).
    pub samples: u32,
    /// Texels whose centre lies in a UV triangle.
    pub baked_texels: usize,
    /// Texels filled by the margin.
    pub margin_texels: usize,
    /// `baked_texels` / all texels.
    pub coverage: f32,
    /// AO / thickness: mean value over the baked texels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean: Option<f32>,
    /// Triangles traced against (the object's and the occluders' for AO,
    /// the sources' for normals).
    pub occluder_triangles: usize,
    /// Normals: baked texels whose rays found no source surface (they keep
    /// the object's own normal).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub misses: Option<usize>,
    /// Normals: the height image's name, when one was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height_image: Option<String>,
    /// Normals: the height that maps to 0 and 1 in the height image
    /// (`0.5 ± h / (2 · height_range)`), scene units.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height_range: Option<f32>,
    /// Curvature: the scale used (`0.5 + H · scale`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
}

#[cfg(feature = "bake")]
/// Rays one bake may trace (texels × samples): about a minute on 16
/// threads, and a bound for single-threaded wasm.
pub const MAX_BAKE_RAYS: u64 = 1 << 34;

/// Arguments every bake shares (after serde).
#[cfg_attr(not(feature = "bake"), allow(dead_code))]
pub(super) struct BakeCommon {
    pub object: String,
    pub image: Option<String>,
    pub size: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub samples: Option<u32>,
    pub seed: Option<u64>,
    pub margin: Option<u32>,
    pub uv: Option<u32>,
    pub normals: Option<BakeNormalsArg>,
    pub bit_depth: Option<u8>,
    pub apply_modifiers: Option<bool>,
}

/// `bake_ao`'s own arguments.
#[cfg_attr(not(feature = "bake"), allow(dead_code))]
pub(super) struct BakeAoArgs {
    pub distance: Option<f32>,
    pub occluders: Option<Vec<String>>,
    pub denoise: Option<u32>,
}

/// `bake_normal`'s own arguments.
#[cfg_attr(not(feature = "bake"), allow(dead_code))]
pub(super) struct BakeNormalArgs {
    pub source: Vec<String>,
    pub space: Option<NormalSpaceArg>,
    pub extrusion: Option<f32>,
    pub max_distance: Option<f32>,
    pub height_image: Option<String>,
    pub height_range: Option<f32>,
}

/// Curvature map mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurvatureModeArg {
    /// 0.5 = flat, lighter = convex, darker = concave.
    #[default]
    Signed,
    /// Convex parts only (edges, ridges bright).
    Convexity,
    /// Concave parts only (crevices bright).
    Cavity,
}

/// A light for `bake_lightmap` (Cycles / Blender units).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LightArg {
    /// Parallel light (Blender's Sun).
    Sun {
        /// Direction the light travels, e.g. `[0, 0, -1]` straight down.
        direction: [f32; 3],
        /// Irradiance in W/m² on a surface facing it (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strength: Option<f32>,
        /// Linear RGB colour (default white).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<[f32; 3]>,
    },
    /// Point light (Blender's Point, radius 0).
    Point {
        /// Position.
        position: [f32; 3],
        /// Power in watts (default 100).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        power: Option<f32>,
        /// Linear RGB colour (default white).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<[f32; 3]>,
    },
}

/// `bake_lightmap` arguments (after serde).
#[cfg_attr(not(feature = "bake"), allow(dead_code))]
pub(super) struct BakeLightmapArgs {
    pub objects: Option<Vec<String>>,
    pub lights: Vec<LightArg>,
    pub size: Option<u32>,
    pub samples: Option<u32>,
    pub bounces: Option<u32>,
    pub denoise: Option<u32>,
    pub seed: Option<u64>,
    pub margin: Option<u32>,
    pub uv: Option<u32>,
    pub exposure: Option<f32>,
    pub bit_depth: Option<u8>,
    pub apply_modifiers: Option<bool>,
}

/// What `bake_lightmap` produced.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LightmapInfo {
    /// Images stored, one per baked object (`<object>_lightmap`).
    pub images: Vec<String>,
    /// Objects baked, in the same order.
    pub objects: Vec<String>,
    /// Image size in texels (square).
    pub size: u32,
    /// Samples per texel.
    pub samples: u32,
    /// Diffuse bounces.
    pub bounces: u32,
    /// Triangles in the scene (all objects take part in the lighting).
    pub scene_triangles: usize,
    /// Brightest baked texel before exposure (irradiance / π), to pick an exposure.
    pub max_value: f32,
}

/// Checked common arguments.
#[cfg(feature = "bake")]
struct Checked {
    idx: usize,
    width: u32,
    height: u32,
    samples: u32,
    depth: u8,
    name: String,
    surface: crate::bake::BakeSurface,
}

#[cfg(feature = "bake")]
impl Session {
    fn bake_mesh(&self, i: usize, apply: bool) -> std::sync::Arc<crate::Mesh> {
        let o = &self.objects[i];
        if apply {
            o.evaluated()
        } else {
            std::sync::Arc::new(o.mesh.clone())
        }
    }

    /// Checks the shared arguments and builds the object's bake surface.
    fn bake_common(
        &self,
        c: &BakeCommon,
        default_samples: u32,
        max_samples: u32,
        suffix: &str,
        channels: usize,
        bytes_per_texel: u64,
    ) -> Result<Checked, CommandError> {
        use crate::bake::{bake_memory_bytes, BakeError, BakeSurface, MAX_BAKE_MEMORY, MAX_BAKE_SIZE};
        let idx = self.require(&c.object)?;
        let opt_size = |k: &str, v: Option<u32>| -> Result<Option<u32>, CommandError> {
            match v {
                Some(x) if !(1..=MAX_BAKE_SIZE).contains(&x) => Err(CommandError::invalid_with(
                    k,
                    format!("must be in 1..={MAX_BAKE_SIZE}, got {x}"),
                    format!("1..={MAX_BAKE_SIZE}"),
                    "1024 or 2048 suit most props",
                )),
                v => Ok(v),
            }
        };
        let size = opt_size("size", c.size)?.unwrap_or(1024);
        let width = opt_size("width", c.width)?.unwrap_or(size);
        let height = opt_size("height", c.height)?.unwrap_or(size);
        let samples = c.samples.unwrap_or(default_samples);
        if !(1..=max_samples).contains(&samples) {
            return Err(CommandError::invalid_with(
                "samples",
                format!("must be in 1..={max_samples}, got {samples}"),
                format!("1..={max_samples}"),
                "",
            ));
        }
        let rays = width as u64 * height as u64 * samples as u64;
        if rays > MAX_BAKE_RAYS {
            return Err(CommandError::invalid_with(
                "samples",
                format!("width x height x samples = {rays}, above the limit {MAX_BAKE_RAYS}"),
                format!("width x height x samples <= {MAX_BAKE_RAYS}"),
                "lower samples or the image size",
            ));
        }
        if let Some(m) = c.margin {
            if m > crate::bake::MAX_BAKE_MARGIN {
                return Err(CommandError::invalid_with(
                    "margin",
                    format!("must be in 0..={}, got {m}", crate::bake::MAX_BAKE_MARGIN),
                    format!("0..={}", crate::bake::MAX_BAKE_MARGIN),
                    "",
                ));
            }
        }
        let uv = c.uv.unwrap_or(0);
        if uv > 7 {
            return Err(CommandError::invalid_with("uv", format!("must be 0..=7, got {uv}"), "0..=7", ""));
        }
        let depth = c.bit_depth.unwrap_or(8);
        if depth != 8 && depth != 16 {
            return Err(CommandError::invalid_with(
                "bit_depth",
                format!("must be 8 or 16, got {depth}"),
                "8 or 16",
                "",
            ));
        }
        // Memory and the stored PNG's size are checked before anything is baked.
        let need = bake_memory_bytes(width, height, bytes_per_texel);
        if need > MAX_BAKE_MEMORY {
            return Err(CommandError::invalid_with(
                "size",
                format!("a {width} x {height} bake needs about {} MB of memory, above the {} MB limit", need >> 20, MAX_BAKE_MEMORY >> 20),
                format!("width x height x {bytes_per_texel} bytes <= {} MB", MAX_BAKE_MEMORY >> 20),
                "bake a smaller size",
            ));
        }
        check_png_size("size", width, height, channels, depth)?;
        let name = match &c.image {
            Some(n) if n.trim().is_empty() => return Err(CommandError::invalid("image", "must not be empty")),
            Some(n) => n.clone(),
            None => format!("{}_{suffix}", c.object),
        };
        let target = self.bake_mesh(idx, c.apply_modifiers.unwrap_or(true));
        let layer = crate::attr::uv_name(uv as usize);
        let surface = BakeSurface::from_mesh(&target, &layer, normal_mode(c.normals)).map_err(|e| match e {
            BakeError::MissingUv(_) => CommandError::invalid_with(
                "uv",
                format!("object '{}' has no UV set {uv} ({layer})", c.object),
                "a UV set the object has",
                "run uv_unwrap on the object first (or bake uv 0)",
            ),
            e => CommandError::invalid("object", e.to_string()),
        })?;
        Ok(Checked {
            idx,
            width,
            height,
            samples,
            depth,
            name,
            surface,
        })
    }

    #[inline(never)]
    pub(super) fn bake_ao(&mut self, c: BakeCommon, a: BakeAoArgs) -> Result<CommandResult, CommandError> {
        use crate::bake::{bake_ao, AoOptions, BakeError, MAX_BAKE_SAMPLES, MASK_BAKED, MAX_DENOISE_PASSES};
        let denoise = a.denoise.unwrap_or(0);
        if denoise > MAX_DENOISE_PASSES {
            return Err(CommandError::invalid_with(
                "denoise",
                format!("must be in 0..={MAX_DENOISE_PASSES}, got {denoise}"),
                "0 (off) to 8",
                "2-4 passes clean a low-sample bake; 0 keeps the raw estimate",
            ));
        }
        let per_texel = crate::bake::BYTES_PER_TEXEL_1CH + if denoise > 0 { crate::bake::BYTES_PER_TEXEL_DENOISE } else { 0 };
        let ck = self.bake_common(&c, 64, MAX_BAKE_SAMPLES, "ao", 1, per_texel)?;
        let distance = a.distance.unwrap_or(1.0);
        if !(distance.is_finite() && distance > 0.0 && distance <= crate::MAX_COORDINATE) {
            return Err(CommandError::invalid_with(
                "distance",
                format!("must be finite, > 0 and <= {:e}, got {distance}", crate::MAX_COORDINATE),
                "> 0 (scene units)",
                "about the size of the details that should darken each other, e.g. 0.5 for a 2 m object",
            ));
        }
        let apply = c.apply_modifiers.unwrap_or(true);
        let occ_idx: Vec<usize> = match &a.occluders {
            Some(names) => names
                .iter()
                .map(|n| self.require(n))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .filter(|&i| i != ck.idx)
                .collect(),
            None => (0..self.objects.len()).filter(|&i| i != ck.idx && !self.objects[i].is_node_only()).collect(),
        };
        let occ: Vec<crate::TriMesh> = occ_idx.iter().map(|&i| self.bake_mesh(i, apply).to_tri_mesh()).collect();
        let occ_tris: Vec<Vec<[u32; 3]>> = occ.iter().map(|t| tri_list(&t.indices)).collect();
        let occ_refs: Vec<(&[crate::Point3], &[[u32; 3]])> = occ
            .iter()
            .zip(&occ_tris)
            .map(|(t, i)| (t.positions.as_slice(), i.as_slice()))
            .collect();
        let opts = AoOptions {
            width: ck.width,
            height: ck.height,
            samples: ck.samples,
            distance,
            seed: c.seed.unwrap_or(0),
            margin: c.margin.unwrap_or(16),
            denoise,
        };
        let img = bake_ao(&ck.surface, &occ_refs, &opts).map_err(|e| match e {
            BakeError::Invalid(k, r) => CommandError::invalid(k, r),
            e => CommandError::invalid("object", e.to_string()),
        })?;
        let baked = img.baked_texels();
        let mean = img
            .data
            .iter()
            .zip(&img.mask)
            .filter(|(_, &m)| m == MASK_BAKED)
            .map(|(&v, _)| v as f64)
            .sum::<f64>()
            / baked.max(1) as f64;
        let mut warnings = coverage_warning(baked, c.uv.unwrap_or(0));
        let (info, w2) = self.store_generated_image(&ck.name, png_of(&img, ck.depth)?, ck.width, ck.height)?;
        warnings.extend(w2);
        Ok(CommandResult {
            op: "bake_ao".into(),
            object: Some(c.object.clone()),
            image: Some(info),
            bake: Some(BakeInfo {
                map: "ao".into(),
                width: ck.width,
                height: ck.height,
                samples: ck.samples,
                baked_texels: baked,
                margin_texels: img.margin_texels(),
                coverage: baked as f32 / (ck.width as f32 * ck.height as f32),
                mean: Some(mean as f32),
                occluder_triangles: ck.surface.tris.len() + occ_tris.iter().map(Vec::len).sum::<usize>(),
                misses: None,
                height_image: None,
                height_range: None,
                scale: None,
            }),
            warnings,
            ..Default::default()
        })
    }

    #[inline(never)]
    pub(super) fn bake_normal(&mut self, c: BakeCommon, a: BakeNormalArgs) -> Result<CommandResult, CommandError> {
        use crate::bake::{bake_normal, BakeError, BakeSurface, NormalOptions, NormalSpace};
        if a.source.is_empty() {
            return Err(CommandError::invalid_with(
                "source",
                "must name at least one object",
                "the detailed objects to bake from",
                "e.g. \"source\":[\"statue_high\"]",
            ));
        }
        let ck = self.bake_common(&c, 1, 256, "normal", 3, crate::bake::BYTES_PER_TEXEL_NORMAL)?;
        let apply = c.apply_modifiers.unwrap_or(true);
        let src_idx: Vec<usize> = a.source.iter().map(|n| self.require(n)).collect::<Result<_, _>>()?;
        if src_idx.contains(&ck.idx) {
            return Err(CommandError::invalid_with(
                "source",
                format!("'{}' is the object being baked", c.object),
                "other objects",
                "bake from a separate, more detailed copy",
            ));
        }
        let bb = ck.surface.positions.iter().copied();
        let diag = crate::math::Aabb::from_points(bb).map_or(1.0, |b| {
            let d = crate::math::sub(b.max, b.min);
            crate::math::dot(d, d).sqrt()
        });
        let extrusion = a.extrusion.unwrap_or(0.01 * diag);
        let max_distance = a.max_distance.unwrap_or(0.0);
        for (k, v) in [("extrusion", extrusion), ("max_distance", max_distance)] {
            if !(v.is_finite() && (0.0..=crate::MAX_COORDINATE).contains(&v)) {
                return Err(CommandError::invalid_with(
                    k,
                    format!("must be finite and >= 0, got {v}"),
                    ">= 0 (scene units)",
                    "",
                ));
            }
        }
        if let Some(r) = a.height_range {
            if !(r.is_finite() && r > 0.0) {
                return Err(CommandError::invalid_with(
                    "height_range",
                    format!("must be finite and > 0, got {r}"),
                    "> 0 (scene units)",
                    "omit it to use the largest height found",
                ));
            }
        }
        if let Some(n) = &a.height_image {
            if n.trim().is_empty() || *n == ck.name {
                return Err(CommandError::invalid(
                    "height_image",
                    "must be a non-empty name other than the normal map's",
                ));
            }
            check_png_size("height_image", ck.width, ck.height, 1, 16)?;
        }
        let srcs: Vec<BakeSurface> = src_idx
            .iter()
            .map(|&i| {
                let m = self.bake_mesh(i, apply);
                let t = m.to_tri_mesh();
                BakeSurface {
                    normals: t.normals.clone().unwrap_or_else(|| vec![[0.0; 3]; t.positions.len()]),
                    tris: tri_list(&t.indices),
                    positions: t.positions,
                    uvs: Vec::new(),
                }
            })
            .collect();
        let refs: Vec<&BakeSurface> = srcs.iter().filter(|s| !s.tris.is_empty()).collect();
        if refs.is_empty() {
            return Err(CommandError::invalid("source", "the source objects have no faces"));
        }
        let opts = NormalOptions {
            width: ck.width,
            height: ck.height,
            space: match a.space.unwrap_or_default() {
                NormalSpaceArg::Tangent => NormalSpace::Tangent,
                NormalSpaceArg::Object => NormalSpace::Object,
            },
            extrusion,
            max_distance,
            samples: ck.samples,
            seed: c.seed.unwrap_or(0),
            margin: c.margin.unwrap_or(16),
        };
        let r = bake_normal(&ck.surface, &refs, &opts).map_err(|e| match e {
            BakeError::Invalid(k, r) => CommandError::invalid(k, r),
            e => CommandError::invalid("object", e.to_string()),
        })?;
        let baked = r.normal.baked_texels();
        let mut warnings = coverage_warning(baked, c.uv.unwrap_or(0));
        if baked > 0 && r.misses * 10 > baked {
            warnings.push(format!(
                "bake_normal: {} of {baked} texels found no source surface and keep the object's own normal; raise extrusion (rays start that far outside) or max_distance",
                r.misses
            ));
        }
        // Encode both maps and check both against the image limits before
        // storing either, so a refused height map leaves no half-stored bake.
        let normal_png = png_of(&r.normal, ck.depth)?;
        let mut height_png = None;
        let (mut height_image, mut height_range) = (None, None);
        if let Some(hn) = &a.height_image {
            let hmax = r
                .height
                .data
                .iter()
                .fold(0.0f32, |m, &h| if h.is_finite() { m.max(h.abs()) } else { m });
            let range = a.height_range.unwrap_or(if hmax > 0.0 { hmax } else { 1.0 });
            let mut img = r.height.clone();
            for v in &mut img.data {
                *v = 0.5 + *v / (2.0 * range);
            }
            height_png = Some((hn.clone(), png_of(&img, 16)?));
            height_range = Some(range);
        }
        let mut list = vec![(ck.name.as_str(), normal_png.len())];
        if let Some((hn, png)) = &height_png {
            list.push((hn.as_str(), png.len()));
        }
        self.check_generated_images(&list)?;
        let (info, w2) = self.store_generated_image(&ck.name, normal_png, ck.width, ck.height)?;
        warnings.extend(w2);
        if let Some((hn, png)) = height_png {
            let (_, w3) = self.store_generated_image(&hn, png, ck.width, ck.height)?;
            warnings.extend(w3);
            height_image = Some(hn);
        }
        Ok(CommandResult {
            op: "bake_normal".into(),
            object: Some(c.object.clone()),
            image: Some(info),
            bake: Some(BakeInfo {
                map: "normal".into(),
                width: ck.width,
                height: ck.height,
                samples: ck.samples,
                baked_texels: baked,
                margin_texels: r.normal.margin_texels(),
                coverage: baked as f32 / (ck.width as f32 * ck.height as f32),
                mean: None,
                occluder_triangles: refs.iter().map(|s| s.tris.len()).sum(),
                misses: Some(r.misses),
                height_image,
                height_range,
                scale: None,
            }),
            warnings,
            ..Default::default()
        })
    }

    #[inline(never)]
    pub(super) fn bake_curvature(
        &mut self,
        c: BakeCommon,
        mode: Option<CurvatureModeArg>,
        scale: Option<f32>,
    ) -> Result<CommandResult, CommandError> {
        use crate::bake::{bake_vertex_curvature, vertex_mean_curvature, BakeError, BakeSurface, CurvatureMode};
        let ck = self.bake_common(&c, 1, 1, "curvature", 1, crate::bake::BYTES_PER_TEXEL_1CH)?;
        let scale = scale.unwrap_or(0.0);
        if !(scale.is_finite() && scale >= 0.0) {
            return Err(CommandError::invalid_with(
                "scale",
                format!("must be finite and >= 0, got {scale}"),
                ">= 0 (0 = automatic)",
                "",
            ));
        }
        let mesh = self.bake_mesh(ck.idx, c.apply_modifiers.unwrap_or(true));
        let h = vertex_mean_curvature(&mesh);
        let layer = crate::attr::uv_name(c.uv.unwrap_or(0) as usize);
        let (_, src) = BakeSurface::from_mesh_with_sources(&mesh, &layer, normal_mode(c.normals))
            .map_err(|e| CommandError::invalid("object", e.to_string()))?;
        let values: Vec<f32> = src.iter().map(|&v| h[v as usize]).collect();
        let mode = match mode.unwrap_or_default() {
            CurvatureModeArg::Signed => CurvatureMode::Signed,
            CurvatureModeArg::Convexity => CurvatureMode::Convexity,
            CurvatureModeArg::Cavity => CurvatureMode::Cavity,
        };
        let (img, used) = bake_vertex_curvature(&ck.surface, &values, ck.width, ck.height, mode, scale, c.margin.unwrap_or(16))
            .map_err(|e| match e {
                BakeError::Invalid(k, r) => CommandError::invalid(k, r),
                e => CommandError::invalid("object", e.to_string()),
            })?;
        let baked = img.baked_texels();
        let mut warnings = coverage_warning(baked, c.uv.unwrap_or(0));
        let (info, w2) = self.store_generated_image(&ck.name, png_of(&img, ck.depth)?, ck.width, ck.height)?;
        warnings.extend(w2);
        Ok(CommandResult {
            op: "bake_curvature".into(),
            object: Some(c.object.clone()),
            image: Some(info),
            bake: Some(BakeInfo {
                map: "curvature".into(),
                width: ck.width,
                height: ck.height,
                samples: 1,
                baked_texels: baked,
                margin_texels: img.margin_texels(),
                coverage: baked as f32 / (ck.width as f32 * ck.height as f32),
                mean: None,
                occluder_triangles: ck.surface.tris.len(),
                misses: None,
                height_image: None,
                height_range: None,
                scale: Some(used),
            }),
            warnings,
            ..Default::default()
        })
    }

    #[inline(never)]
    pub(super) fn bake_thickness(&mut self, c: BakeCommon, distance: Option<f32>) -> Result<CommandResult, CommandError> {
        use crate::bake::{bake_thickness, BakeError, ThicknessOptions, MASK_BAKED, MAX_BAKE_SAMPLES};
        let ck = self.bake_common(&c, 64, MAX_BAKE_SAMPLES, "thickness", 1, crate::bake::BYTES_PER_TEXEL_1CH)?;
        let distance = distance.unwrap_or(1.0);
        if !(distance.is_finite() && distance > 0.0 && distance <= crate::MAX_COORDINATE) {
            return Err(CommandError::invalid_with(
                "distance",
                format!("must be finite, > 0 and <= {:e}, got {distance}", crate::MAX_COORDINATE),
                "> 0 (scene units)",
                "the thickness that should read as fully thick (white)",
            ));
        }
        let opts = ThicknessOptions {
            width: ck.width,
            height: ck.height,
            samples: ck.samples,
            distance,
            seed: c.seed.unwrap_or(0),
            margin: c.margin.unwrap_or(16),
        };
        let img = bake_thickness(&ck.surface, &opts).map_err(|e| match e {
            BakeError::Invalid(k, r) => CommandError::invalid(k, r),
            e => CommandError::invalid("object", e.to_string()),
        })?;
        let baked = img.baked_texels();
        let mean = img.data.iter().zip(&img.mask).filter(|(_, &m)| m == MASK_BAKED).map(|(&v, _)| v as f64).sum::<f64>()
            / baked.max(1) as f64;
        let mut warnings = coverage_warning(baked, c.uv.unwrap_or(0));
        let (info, w2) = self.store_generated_image(&ck.name, png_of(&img, ck.depth)?, ck.width, ck.height)?;
        warnings.extend(w2);
        Ok(CommandResult {
            op: "bake_thickness".into(),
            object: Some(c.object.clone()),
            image: Some(info),
            bake: Some(BakeInfo {
                map: "thickness".into(),
                width: ck.width,
                height: ck.height,
                samples: ck.samples,
                baked_texels: baked,
                margin_texels: img.margin_texels(),
                coverage: baked as f32 / (ck.width as f32 * ck.height as f32),
                mean: Some(mean as f32),
                occluder_triangles: ck.surface.tris.len(),
                misses: None,
                height_image: None,
                height_range: None,
                scale: None,
            }),
            warnings,
            ..Default::default()
        })
    }

    #[inline(never)]
    pub(super) fn bake_lightmap(&mut self, a: BakeLightmapArgs) -> Result<CommandResult, CommandError> {
        use crate::attr::{AttrDomain, MATERIAL};
        use super::texture_cmd::{MAX_IMAGES, MAX_IMAGE_BYTES, MAX_TOTAL_IMAGE_BYTES};
        use crate::bake::{bake_lightmaps_each, BakeError, BakeSurface, Light, LightmapBakeOptions, LightmapObject, MAX_BAKE_SAMPLES, MAX_BAKE_SIZE, MAX_LIGHTS};
        let size = a.size.unwrap_or(512);
        if !(1..=MAX_BAKE_SIZE).contains(&size) {
            return Err(CommandError::invalid_with("size", format!("must be in 1..={MAX_BAKE_SIZE}, got {size}"), format!("1..={MAX_BAKE_SIZE}"), "256 to 1024 suits most objects"));
        }
        let samples = a.samples.unwrap_or(64);
        if !(1..=MAX_BAKE_SAMPLES).contains(&samples) {
            return Err(CommandError::invalid_with("samples", format!("must be in 1..={MAX_BAKE_SAMPLES}, got {samples}"), format!("1..={MAX_BAKE_SAMPLES}"), ""));
        }
        let bounces = a.bounces.unwrap_or(3);
        if bounces > 16 {
            return Err(CommandError::invalid_with("bounces", format!("must be in 0..=16, got {bounces}"), "0..=16", "3 is usually enough for interiors"));
        }
        let denoise = a.denoise.unwrap_or(0);
        if denoise > crate::bake::MAX_DENOISE_PASSES {
            return Err(CommandError::invalid_with("denoise", format!("must be in 0..={}, got {denoise}", crate::bake::MAX_DENOISE_PASSES), "0 (off) to 8", "2-4 passes clean a low-sample bake; 0 keeps the raw estimate"));
        }
        let margin = a.margin.unwrap_or(4);
        if margin > crate::bake::MAX_BAKE_MARGIN {
            return Err(CommandError::invalid_with("margin", format!("must be in 0..={}, got {margin}", crate::bake::MAX_BAKE_MARGIN), format!("0..={}", crate::bake::MAX_BAKE_MARGIN), ""));
        }
        let uv = a.uv.unwrap_or(1);
        if uv > 7 {
            return Err(CommandError::invalid_with("uv", format!("must be 0..=7, got {uv}"), "0..=7", ""));
        }
        let exposure = a.exposure.unwrap_or(1.0);
        if !(exposure.is_finite() && exposure > 0.0) {
            return Err(CommandError::invalid_with("exposure", format!("must be finite and > 0, got {exposure}"), "> 0", "lower it if the result reports max_value above 1"));
        }
        let depth = a.bit_depth.unwrap_or(16);
        if depth != 8 && depth != 16 {
            return Err(CommandError::invalid_with("bit_depth", format!("must be 8 or 16, got {depth}"), "8 or 16", ""));
        }
        if a.lights.len() > MAX_LIGHTS {
            return Err(CommandError::invalid_with("lights", format!("at most {MAX_LIGHTS} lights, got {}", a.lights.len()), format!("<= {MAX_LIGHTS} lights"), "merge nearby lights, or light the scene with emissive materials"));
        }
        let mut lights = Vec::with_capacity(a.lights.len());
        for (i, l) in a.lights.iter().enumerate() {
            let field = format!("lights[{i}]");
            let col = |c: Option<[f32; 3]>| -> Result<[f32; 3], CommandError> {
                let c = c.unwrap_or([1.0; 3]);
                if c.iter().all(|x| x.is_finite() && *x >= 0.0) { Ok(c) } else { Err(CommandError::invalid(&field, "color must be finite and >= 0")) }
            };
            lights.push(match l {
                LightArg::Sun { direction, strength, color } => {
                    let st = strength.unwrap_or(1.0);
                    let len2 = direction.iter().map(|x| x * x).sum::<f32>();
                    if !(len2.is_finite() && len2 > 0.0) || !(st.is_finite() && st >= 0.0) {
                        return Err(CommandError::invalid_with(&field, "a sun needs a non-zero direction and strength >= 0", "direction [x,y,z] not zero", "e.g. {\"type\":\"sun\",\"direction\":[0.3,0.4,-1],\"strength\":3}"));
                    }
                    let c = col(*color)?;
                    Light::Sun { direction: *direction, irradiance: c.map(|x| x * st) }
                }
                LightArg::Point { position, power, color } => {
                    let pw = power.unwrap_or(100.0);
                    if !(pw.is_finite() && pw >= 0.0) || !position.iter().all(|c| c.is_finite() && c.abs() <= crate::MAX_COORDINATE) {
                        return Err(CommandError::invalid_with(&field, "a point light needs a finite position and power >= 0", "power in watts >= 0", ""));
                    }
                    let c = col(*color)?;
                    // Cycles: radiant intensity = power / 4π (radius 0).
                    Light::Point { position: *position, intensity: c.map(|x| x * pw / (4.0 * std::f32::consts::PI)) }
                }
            });
        }
        let targets: Vec<usize> = match &a.objects {
            Some(n) if n.is_empty() => return Err(CommandError::invalid("objects", "must not be empty; omit it to bake every object")),
            Some(n) => n.iter().map(|x| self.require(x)).collect::<Result<_, _>>()?,
            // What was left out over the budget is said in the warnings.
            None => (0..self.objects.len())
                .filter(|&i| !self.objects[i].is_node_only() && !self.left_out.contains(&self.objects[i].name))
                .collect(),
        };
        if targets.is_empty() {
            return Err(match self.left_out.first() {
                Some(n) => CommandError::invalid_with(
                    "objects",
                    format!("every mesh object is over the face budget ('{n}')"),
                    "objects within max_faces and max_total_faces",
                    "raise max_total_faces with set_limits",
                ),
                None => CommandError::invalid("objects", "the session has no mesh objects"),
            });
        }
        // Every check that needs no mesh runs before any mesh is built.
        check_png_size("size", size, size, 3, depth)?;
        // Per sample: bounces + 1 path vertices, each counted with one
        // shadow ray per light plus the ray that continues the path (an
        // upper bound kept as the limit: bounce vertices trace one shadow
        // ray, to one sampled light).
        let rays = (size as u64 * size as u64)
            .saturating_mul(samples as u64)
            .saturating_mul(bounces as u64 + 1)
            .saturating_mul(1 + lights.len() as u64)
            .saturating_mul(targets.len() as u64);
        if rays > MAX_BAKE_RAYS {
            return Err(CommandError::invalid_with(
                "samples",
                format!("size² x samples x (bounces + 1) x (lights + 1) x objects = {rays}, above the limit {MAX_BAKE_RAYS}"),
                format!("<= {MAX_BAKE_RAYS}"),
                "lower samples, bounces or size, use fewer lights, or bake fewer objects per call",
            ));
        }
        let new_images = targets
            .iter()
            .filter(|&&i| self.image_index(&format!("{}_lightmap", self.objects[i].name)).is_none())
            .count();
        if self.images.len() + new_images > MAX_IMAGES {
            return Err(CommandError::invalid_with(
                "objects",
                format!("{} new lightmaps would take the session past {MAX_IMAGES} images ({} loaded)", new_images, self.images.len()),
                format!("at most {MAX_IMAGES} images in all"),
                "bake fewer objects per call, or replace earlier lightmaps by baking the same objects",
            ));
        }
        let apply = a.apply_modifiers.unwrap_or(true);
        let layer = crate::attr::uv_name(uv as usize);
        let mut warnings = Vec::new();
        // Every object takes part in the lighting; listed ones get a lightmap.
        struct Built {
            surface: BakeSurface,
            albedo: Vec<[f32; 3]>,
            emission: Vec<[f32; 3]>,
            bake: bool,
        }
        let mut built = Vec::with_capacity(self.objects.len());
        // Empties, cameras and lights have no surface.
        for i in (0..self.objects.len()).filter(|&i| !self.objects[i].is_node_only()) {
            let mesh = self.bake_mesh(i, apply);
            let bake = targets.contains(&i);
            let res = if mesh.attr(AttrDomain::Corner, &layer).is_some() {
                BakeSurface::from_mesh_with_faces(&mesh, &layer, None)
            } else if bake {
                return Err(CommandError::invalid_with(
                    "uv",
                    format!("object '{}' has no UV set {uv} ({layer})", self.objects[i].name),
                    "a lightmap UV set the objects have",
                    "run uv_lightmap first (it writes uv1), or name only the objects that have one",
                ));
            } else {
                // Not baked: any UVs will do for lighting; take none.
                let tm = mesh.to_tri_mesh();
                if tm.indices.is_empty() {
                    continue; // nothing to light
                }
                let n = tm.positions.len();
                Ok((
                    BakeSurface { normals: tm.normals.clone().unwrap_or_else(|| vec![[0.0; 3]; n]), tris: tm.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(), positions: tm.positions, uvs: Vec::new() },
                    Vec::new(),
                    Vec::new(),
                ))
            };
            let (surface, _, tri_face) = match res {
                Ok(r) => r,
                Err(BakeError::Empty) => {
                    if bake {
                        warnings.push(format!("bake_lightmap: '{}' has no triangles to bake; no lightmap for it", self.objects[i].name));
                    }
                    continue;
                }
                Err(e) => return Err(CommandError::invalid("objects", e.to_string())),
            };
            let mats = mesh.attr(AttrDomain::Face, MATERIAL).and_then(|a| a.as_i32());
            let mat_of = |t: usize| -> Option<&super::types::MaterialInfo> {
                let f = *tri_face.get(t)? as usize;
                let k = *mats?.get(f)?;
                if k < 0 { None } else { self.materials.get(k as usize) }
            };
            let nt = surface.tris.len();
            let albedo = (0..nt).map(|t| mat_of(t).map_or([0.8; 3], |m| [m.color[0], m.color[1], m.color[2]].map(|x| x.clamp(0.0, 1.0)))).collect();
            let emission = (0..nt)
                .map(|t| mat_of(t).and_then(|m| m.emissive.map(|e| e.map(|x| x.max(0.0) * m.emissive_strength.unwrap_or(1.0).max(0.0)))).unwrap_or([0.0; 3]))
                .collect();
            built.push((i, Built { surface, albedo, emission, bake }));
        }
        let objs: Vec<LightmapObject> = built
            .iter()
            .map(|(_, b)| LightmapObject { surface: &b.surface, albedo: b.albedo.clone(), emission: b.emission.clone(), bake: b.bake, width: size, height: size })
            .collect();
        // Bake, scale and encode one object at a time (one float image
        // alive), keeping the PNGs; store them only once every one fits, so
        // a refusal leaves the session's images as they were.
        let replaced: usize = built
            .iter()
            .filter(|(_, b)| b.bake)
            .filter_map(|(i, _)| self.image_index(&format!("{}_lightmap", self.objects[*i].name)))
            .map(|k| self.images[k].bytes())
            .sum();
        let mut total = self.total_image_bytes() - replaced;
        let mut pngs: Vec<(String, Vec<u8>)> = Vec::new();
        let mut max_value = 0.0f32;
        let mut refused: Option<CommandError> = None;
        let res = bake_lightmaps_each(&objs, &lights, &LightmapBakeOptions { samples, bounces, seed: a.seed.unwrap_or(0), margin, denoise }, |k, mut img| {
            let oname = self.objects[built[k].0].name.clone();
            for (v, m) in img.data.chunks(3).zip(&img.mask) {
                if *m == crate::bake::MASK_BAKED {
                    max_value = v.iter().fold(max_value, |a, &b| a.max(b));
                }
            }
            for v in &mut img.data {
                *v *= exposure;
            }
            if img.baked_texels() == 0 {
                warnings.push(format!("bake_lightmap: '{oname}' covers no texel centre in {layer}; its lightmap is empty"));
            }
            let png = match png_of(&img, depth) {
                Ok(p) => p,
                Err(e) => {
                    refused = Some(e);
                    return false;
                }
            };
            drop(img);
            total += png.len();
            if png.len() > MAX_IMAGE_BYTES {
                refused = Some(CommandError::invalid_with("size", format!("the PNG of '{oname}' would be {} MB", png.len() >> 20), format!("an image of at most {} MB", MAX_IMAGE_BYTES >> 20), "bake a smaller size, or bit_depth 8"));
                return false;
            }
            if total > MAX_TOTAL_IMAGE_BYTES {
                refused = Some(CommandError::invalid_with(
                    "objects",
                    format!("the lightmaps would take the session's images past {} MB", MAX_TOTAL_IMAGE_BYTES >> 20),
                    format!("at most {} MB of images in all", MAX_TOTAL_IMAGE_BYTES >> 20),
                    "bake fewer objects or a smaller size per call, or bit_depth 8",
                ));
                return false;
            }
            pngs.push((oname, png));
            true
        });
        res.map_err(|e| match e {
            BakeError::Invalid(k, r) => CommandError::invalid(k, r),
            e => CommandError::invalid("objects", e.to_string()),
        })?;
        if let Some(e) = refused {
            return Err(e);
        }
        let scene_triangles = built.iter().map(|(_, b)| b.surface.tris.len()).sum();
        drop(objs);
        let (mut names, mut baked_objects) = (Vec::new(), Vec::new());
        let mut info = None;
        for (oname, png) in pngs {
            let name = format!("{oname}_lightmap");
            let (ii, w) = self.store_generated_image(&name, png, size, size)?;
            warnings.extend(w);
            info = Some(ii);
            names.push(name);
            baked_objects.push(oname);
        }
        if max_value * exposure > 1.0 {
            warnings.push(format!("bake_lightmap: the brightest texel is {:.3} after exposure, above 1, so bright areas clip in the PNG; use exposure {:.3} and scale back up in the shader", max_value * exposure, 1.0 / max_value.max(1e-12)));
        }
        Ok(CommandResult {
            op: "bake_lightmap".into(),
            image: info,
            lightmap: Some(LightmapInfo { images: names, objects: baked_objects, size, samples, bounces, scene_triangles, max_value }),
            warnings,
            ..Default::default()
        })
    }

    /// Checks that storing these generated PNGs (name, encoded bytes), in
    /// order, stays within the per-image, image-count and total limits,
    /// without storing anything. A later entry with an earlier entry's name
    /// replaces it.
    fn check_generated_images(&self, list: &[(&str, usize)]) -> Result<(), CommandError> {
        use super::texture_cmd::{MAX_IMAGES, MAX_IMAGE_BYTES, MAX_TOTAL_IMAGE_BYTES};
        let mut total = self.total_image_bytes();
        let mut count = self.images.len();
        let mut added: Vec<(&str, usize)> = Vec::new();
        for &(name, bytes) in list {
            if bytes > MAX_IMAGE_BYTES {
                return Err(CommandError::invalid_with(
                    "size",
                    format!("the PNG would be {} MB", bytes >> 20),
                    format!("an image of at most {} MB", MAX_IMAGE_BYTES >> 20),
                    "bake a smaller size, or bit_depth 8",
                ));
            }
            let old = if let Some(k) = added.iter().position(|(n, _)| *n == name) {
                let o = added[k].1;
                added[k].1 = bytes;
                Some(o)
            } else {
                added.push((name, bytes));
                self.image_index(name).map(|i| self.images[i].bytes())
            };
            if old.is_none() && count >= MAX_IMAGES {
                return Err(CommandError::invalid_with(
                    "image",
                    format!("{MAX_IMAGES} images are loaded already"),
                    "the name of a loaded image, to replace it",
                    "reuse a name to replace that image",
                ));
            }
            if old.is_none() {
                count += 1;
            }
            total = total - old.unwrap_or(0) + bytes;
            if total > MAX_TOTAL_IMAGE_BYTES {
                return Err(CommandError::invalid_with(
                    "image",
                    format!("the session would hold more than {} MB of images", MAX_TOTAL_IMAGE_BYTES >> 20),
                    format!("at most {} MB of images in all", MAX_TOTAL_IMAGE_BYTES >> 20),
                    "replace an earlier bake by reusing its name",
                ));
            }
        }
        Ok(())
    }

    /// Adds (or replaces, by name) a generated PNG in the session images,
    /// within the image limits.
    pub(super) fn store_generated_image(
        &mut self,
        name: &str,
        png: Vec<u8>,
        width: u32,
        height: u32,
    ) -> Result<(ImageInfo, Vec<String>), CommandError> {
        self.check_generated_images(&[(name, png.len())])?;
        let mut warnings = Vec::new();
        let bytes = png.len();
        let replace = self.image_index(name);
        let img = SessionImage {
            name: name.to_string(),
            image: crate::io::gltf::Image {
                name: name.to_string(),
                mime_type: "image/png".into(),
                data: Some(png.into()),
                uri: None,
            },
            width,
            height,
        };
        match replace {
            Some(i) => {
                warnings.push(format!("replaced the image '{name}'; materials using it now show the new bake"));
                self.images[i] = img;
            }
            None => self.images.push(img),
        }
        Ok((
            ImageInfo {
                name: name.to_string(),
                mime: "image/png".into(),
                width,
                height,
                bytes,
                uri: None,
                loaded: self.image_names(),
            },
            warnings,
        ))
    }
}

/// How many times the per-image limit a bake's raw pixel data may reach
/// before it is refused unbaked. With the `png` feature the encoder
/// compresses, and baked maps usually compress well, so twice the limit is
/// allowed and the encoded size is checked when stored. Without it the
/// encoder writes stored (uncompressed) blocks, a little larger than the
/// pixels, so only 1x can fit.
#[cfg(feature = "bake")]
pub(super) const PNG_PRECHECK_FACTOR: u64 = if cfg!(feature = "png") { 2 } else { 1 };

/// Refuses a bake whose PNG could exceed the session's per-image limit.
#[cfg(feature = "bake")]
pub(super) fn check_png_size(field: &str, width: u32, height: u32, channels: usize, depth: u8) -> Result<(), CommandError> {
    use super::texture_cmd::MAX_IMAGE_BYTES;
    // Before baking, refuse only what cannot fit: pixel data above
    // PNG_PRECHECK_FACTOR times the image limit would need better
    // compression than that. Anything smaller is baked and encoded, and the
    // encoded PNG's real size is checked against the limit when it is stored
    // (baked maps often compress well, so an 8192² 8-bit AO map, 64 MB of
    // pixels, usually fits).
    let raw = width as u64 * height as u64 * channels as u64 * (depth as u64 / 8);
    let cap = PNG_PRECHECK_FACTOR * MAX_IMAGE_BYTES as u64;
    if raw > cap {
        let times = if PNG_PRECHECK_FACTOR == 1 { "more than the".to_string() } else { format!("more than {PNG_PRECHECK_FACTOR} times the") };
        return Err(CommandError::invalid_with(
            field,
            format!(
                "a {width} x {height} PNG of {channels} channel(s) at {depth} bits holds {} MB of pixels, {times} {} MB image limit",
                raw >> 20,
                MAX_IMAGE_BYTES >> 20
            ),
            format!("at most {} MB of pixels (the encoded PNG at most {} MB)", cap >> 20, MAX_IMAGE_BYTES >> 20),
            "bake a smaller size, or bit_depth 8",
        ));
    }
    Ok(())
}

#[cfg(feature = "bake")]
fn png_of(img: &crate::bake::BakeImage, depth: u8) -> Result<Vec<u8>, CommandError> {
    img.to_png(depth).map_err(|e| match e {
        crate::bake::BakeError::Invalid(k, r) => CommandError::invalid(k, r),
        e => CommandError::invalid("size", e.to_string()),
    })
}

#[cfg(feature = "bake")]
fn normal_mode(n: Option<BakeNormalsArg>) -> Option<crate::ops::NormalMode> {
    match n.unwrap_or_default() {
        BakeNormalsArg::Mesh => None,
        BakeNormalsArg::Smooth => Some(crate::ops::NormalMode::Smooth),
        BakeNormalsArg::Flat => Some(crate::ops::NormalMode::Flat),
    }
}

#[cfg(feature = "bake")]
fn tri_list(indices: &[u32]) -> Vec<[u32; 3]> {
    indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()
}

#[cfg(feature = "bake")]
fn coverage_warning(baked: usize, uv: u32) -> Vec<String> {
    if baked == 0 {
        vec![format!(
            "no texel centre falls inside a UV triangle of uv set {uv} (UVs outside 0..1, or degenerate); the image is empty. Run uv_unwrap, or bake a larger size"
        )]
    } else {
        Vec::new()
    }
}
