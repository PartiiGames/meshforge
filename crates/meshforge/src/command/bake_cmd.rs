//! `bake_ao`: bakes ambient occlusion of an object into a session image
//! (PNG) over one of its UV layouts, for a material's occlusion map.
//!
//! Like `load_image`, the image is session state outside undo: baking is
//! not an undo step, and undo/restore never remove the image. The object
//! itself is not changed.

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

/// What a bake produced.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BakeInfo {
    /// Map kind (`ao`).
    pub map: String,
    /// Image width, texels.
    pub width: u32,
    /// Image height, texels.
    pub height: u32,
    /// Rays per texel.
    pub samples: u32,
    /// Texels whose centre lies in a UV triangle.
    pub baked_texels: usize,
    /// Texels filled by the margin.
    pub margin_texels: usize,
    /// `baked_texels` / all texels.
    pub coverage: f32,
    /// Mean value over the baked texels (AO: 1 = open).
    pub mean: f32,
    /// Triangles that cast occlusion (the object's and the occluders').
    pub occluder_triangles: usize,
}

#[cfg(feature = "bake")]
/// Rays one `bake_ao` may trace (texels × samples): about a minute on 16
/// threads, and a bound for single-threaded wasm.
pub const MAX_BAKE_RAYS: u64 = 1 << 34;

/// `bake_ao` arguments (after serde).
#[cfg_attr(not(feature = "bake"), allow(dead_code))]
pub(super) struct BakeAoArgs {
    pub object: String,
    pub image: Option<String>,
    pub size: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub samples: Option<u32>,
    pub distance: Option<f32>,
    pub seed: Option<u64>,
    pub margin: Option<u32>,
    pub uv: Option<u32>,
    pub normals: Option<BakeNormalsArg>,
    pub occluders: Option<Vec<String>>,
    pub bit_depth: Option<u8>,
    pub apply_modifiers: Option<bool>,
}

#[cfg(feature = "bake")]
impl Session {
    pub(super) fn bake_ao(&mut self, a: BakeAoArgs) -> Result<CommandResult, CommandError> {
        use crate::bake::{bake_ao, AoOptions, BakeError, BakeSurface, MAX_BAKE_SIZE, MASK_BAKED};
        let idx = self.require(&a.object)?;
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
        let size = opt_size("size", a.size)?.unwrap_or(1024);
        let width = opt_size("width", a.width)?.unwrap_or(size);
        let height = opt_size("height", a.height)?.unwrap_or(size);
        let samples = a.samples.unwrap_or(64);
        let distance = a.distance.unwrap_or(1.0);
        if !(distance.is_finite() && distance > 0.0 && distance <= crate::MAX_COORDINATE) {
            return Err(CommandError::invalid_with(
                "distance",
                format!("must be finite, > 0 and <= {:e}, got {distance}", crate::MAX_COORDINATE),
                "> 0 (scene units)",
                "about the size of the details that should darken each other, e.g. 0.5 for a 2 m object",
            ));
        }
        let rays = width as u64 * height as u64 * samples as u64;
        if rays > MAX_BAKE_RAYS {
            return Err(CommandError::invalid_with(
                "samples",
                format!("width x height x samples = {rays} rays, above the limit {MAX_BAKE_RAYS}"),
                format!("width x height x samples <= {MAX_BAKE_RAYS}"),
                "lower samples (64 is usually clean) or the image size",
            ));
        }
        let uv = a.uv.unwrap_or(0);
        if uv > 7 {
            return Err(CommandError::invalid_with("uv", format!("must be 0..=7, got {uv}"), "0..=7", ""));
        }
        let depth = a.bit_depth.unwrap_or(8);
        if depth != 8 && depth != 16 {
            return Err(CommandError::invalid_with(
                "bit_depth",
                format!("must be 8 or 16, got {depth}"),
                "8 or 16",
                "",
            ));
        }
        let name = match &a.image {
            Some(n) if n.trim().is_empty() => return Err(CommandError::invalid("image", "must not be empty")),
            Some(n) => n.clone(),
            None => format!("{}_ao", a.object),
        };
        let apply = a.apply_modifiers.unwrap_or(true);
        let mesh_of = |i: usize| {
            let o = &self.objects[i];
            if apply {
                o.evaluated()
            } else {
                std::sync::Arc::new(o.mesh.clone())
            }
        };
        let occ_idx: Vec<usize> = match &a.occluders {
            Some(names) => names
                .iter()
                .map(|n| self.require(n))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .filter(|&i| i != idx)
                .collect(),
            None => (0..self.objects.len()).filter(|&i| i != idx).collect(),
        };
        let target = mesh_of(idx);
        let layer = crate::attr::uv_name(uv as usize);
        let normals = match a.normals.unwrap_or_default() {
            BakeNormalsArg::Mesh => None,
            BakeNormalsArg::Smooth => Some(crate::ops::NormalMode::Smooth),
            BakeNormalsArg::Flat => Some(crate::ops::NormalMode::Flat),
        };
        let surface = BakeSurface::from_mesh(&target, &layer, normals).map_err(|e| match e {
            BakeError::MissingUv(_) => CommandError::invalid_with(
                "uv",
                format!("object '{}' has no UV set {uv} ({layer})", a.object),
                "a UV set the object has",
                "run uv_unwrap on the object first (or bake uv 0)",
            ),
            e => CommandError::invalid("object", e.to_string()),
        })?;
        let occ: Vec<crate::TriMesh> = occ_idx.iter().map(|&i| mesh_of(i).to_tri_mesh()).collect();
        let occ_tris: Vec<Vec<[u32; 3]>> = occ
            .iter()
            .map(|t| t.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
            .collect();
        let occ_refs: Vec<(&[crate::Point3], &[[u32; 3]])> = occ
            .iter()
            .zip(&occ_tris)
            .map(|(t, i)| (t.positions.as_slice(), i.as_slice()))
            .collect();
        let opts = AoOptions {
            width,
            height,
            samples,
            distance,
            seed: a.seed.unwrap_or(0),
            margin: a.margin.unwrap_or(16),
        };
        let img = bake_ao(&surface, &occ_refs, &opts).map_err(|e| match e {
            BakeError::Invalid(k, r) => CommandError::invalid(k, r),
            e => CommandError::invalid("object", e.to_string()),
        })?;
        let baked = img.baked_texels();
        let mut warnings = Vec::new();
        if baked == 0 {
            warnings.push(format!(
                "bake_ao: no texel centre falls inside a UV triangle of {layer} (UVs outside 0..1, or degenerate); the image is empty. Run uv_unwrap, or bake a larger size"
            ));
        }
        let mean = img
            .data
            .iter()
            .zip(&img.mask)
            .filter(|(_, &m)| m == MASK_BAKED)
            .map(|(&v, _)| v as f64)
            .sum::<f64>()
            / baked.max(1) as f64;
        let png = img.to_png(depth);
        let (info, w2) = self.store_generated_image(&name, png, width, height)?;
        warnings.extend(w2);
        Ok(CommandResult {
            op: "bake_ao".into(),
            object: Some(a.object.clone()),
            image: Some(info),
            bake: Some(BakeInfo {
                map: "ao".into(),
                width,
                height,
                samples,
                baked_texels: baked,
                margin_texels: img.margin_texels(),
                coverage: baked as f32 / (width as f32 * height as f32),
                mean: mean as f32,
                occluder_triangles: surface.tris.len() + occ_tris.iter().map(Vec::len).sum::<usize>(),
            }),
            warnings,
            ..Default::default()
        })
    }

    /// Adds (or replaces, by name) a generated PNG in the session images,
    /// within the image limits.
    fn store_generated_image(
        &mut self,
        name: &str,
        png: Vec<u8>,
        width: u32,
        height: u32,
    ) -> Result<(ImageInfo, Vec<String>), CommandError> {
        use super::texture_cmd::{MAX_IMAGES, MAX_IMAGE_BYTES, MAX_TOTAL_IMAGE_BYTES};
        let mut warnings = Vec::new();
        let bytes = png.len();
        if bytes > MAX_IMAGE_BYTES {
            return Err(CommandError::invalid_with(
                "size",
                format!("the PNG would be {} MB", bytes >> 20),
                format!("an image of at most {} MB", MAX_IMAGE_BYTES >> 20),
                "bake a smaller size, or bit_depth 8",
            ));
        }
        let replace = self.image_index(name);
        let old = replace.map_or(0, |i| self.images[i].bytes());
        if replace.is_none() && self.images.len() >= MAX_IMAGES {
            return Err(CommandError::invalid_with(
                "image",
                format!("{MAX_IMAGES} images are loaded already"),
                "the name of a loaded image, to replace it",
                "reuse a name to replace that image",
            ));
        }
        if self.total_image_bytes() - old + bytes > MAX_TOTAL_IMAGE_BYTES {
            return Err(CommandError::invalid_with(
                "image",
                format!("the session would hold more than {} MB of images", MAX_TOTAL_IMAGE_BYTES >> 20),
                format!("at most {} MB of images in all", MAX_TOTAL_IMAGE_BYTES >> 20),
                "replace an earlier bake by reusing its name",
            ));
        }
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
                warnings.push(format!(
                    "replaced the image '{name}'; materials using it now show the new bake"
                ));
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
