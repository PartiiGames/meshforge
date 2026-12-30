//! `generate_texture`: procedural PBR textures (crate::texture) as session
//! images, optionally wired into a material on an object.
//!
//! The maps are encoded as PNG and stored like `load_image` images:
//! `<name>_base_color` (sRGB), `<name>_normal` (when the recipe has a
//! normal map) and `<name>_orm` (R occlusion, G roughness, B metallic: one
//! image for glTF's occlusion and metallic-roughness slots). Generating the
//! same name again replaces those images.

use serde::Serialize;

/// Largest side `generate_texture` makes (the library allows 8192).
#[cfg_attr(not(feature = "texgen"), allow(dead_code))]
pub const MAX_GENERATE_SIZE: u32 = 4096;
/// Most work one call may do, in [`crate::texture::Cost`] units (8 per
/// texel-layer evaluation, 1 per AO tap, blur tap, rasterizer test or
/// dilation read): 2^30 layer evaluations, about 10 s on one core. Keeps
/// an agent from asking for a 4096^2 recipe of 1000 layers or 2048 AO taps
/// per texel.
#[cfg_attr(not(feature = "texgen"), allow(dead_code))]
pub const MAX_TEXGEN_WORK: u64 = 8 << 30;
/// Most working memory one call may use (the float maps and PNG buffers,
/// estimated before anything is allocated): 512 MB on 32-bit targets
/// (wasm32, where running out traps and ends the session), 2 GB elsewhere.
#[cfg_attr(not(feature = "texgen"), allow(dead_code))]
pub const MAX_TEXGEN_MEMORY: u64 = if cfg!(target_pointer_width = "32") {
    512 << 20
} else {
    2 << 30
};

/// One image `generate_texture` made.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GeneratedImage {
    /// Image name (use it in `set_material` texture maps).
    pub name: String,
    /// `base_color`, `normal` or `orm`.
    pub map: String,
    /// PNG bytes.
    pub bytes: usize,
}

/// `generate_texture`'s report.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextureInfo {
    /// Texture width, texels.
    pub width: u32,
    /// Texture height, texels.
    pub height: u32,
    /// Seed used.
    pub seed: u32,
    /// Whether the maps tile seamlessly (false for triplanar bakes).
    pub tileable: bool,
    /// `tile` or `triplanar`.
    pub projection: String,
    /// Triplanar: share of texels inside the object's UV islands.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uv_coverage: Option<f32>,
    /// The images made.
    pub images: Vec<GeneratedImage>,
    /// Generation time, milliseconds (not deterministic; informational).
    pub ms: f64,
}

#[cfg(feature = "texgen")]
pub(super) use imp::GenArgs;

#[cfg(feature = "texgen")]
mod imp {
    use super::super::texture_cmd::{
        SessionImage, TextureSlot, MAX_IMAGES, MAX_IMAGE_BYTES, MAX_TOTAL_IMAGE_BYTES,
    };
    use super::super::types::*;
    use super::super::{Saved, Session};
    use super::{
        GeneratedImage, TextureInfo, MAX_GENERATE_SIZE, MAX_TEXGEN_MEMORY, MAX_TEXGEN_WORK,
    };
    use crate::io::gltf;
    use crate::texture::{self, png, Recipe};

    /// Arguments of `generate_texture` after parsing.
    pub(in crate::command) struct GenArgs {
        pub name: Option<String>,
        pub preset: Option<String>,
        pub recipe: Option<Box<Recipe>>,
        pub size: Option<u32>,
        pub seed: Option<u32>,
        pub tileable: Option<bool>,
        pub object: Option<String>,
        pub material: Option<String>,
        pub uv_scale: Option<[f32; 2]>,
        pub target: Option<Target>,
        pub faces: Option<Vec<u32>>,
        pub projection: ProjectionArg,
        pub scale: Option<f32>,
        pub sharpness: Option<f32>,
    }

    fn tex_err(e: texture::TexError) -> CommandError {
        let field = if e.0.starts_with("unknown preset") {
            "preset"
        } else {
            "recipe"
        };
        CommandError::invalid_with(
            field,
            e.0,
            "a valid recipe (see the generate_texture docs) or a preset name",
            "start from a preset, e.g. {\"op\":\"generate_texture\",\"preset\":\"wood\"}",
        )
    }

    fn png_err(e: crate::io::png_encode::PngEncodeError) -> CommandError {
        CommandError::invalid("size", format!("PNG encoding failed: {}", e.0))
    }

    /// Triplanar input: the object's mesh as a triangle soup with uv0.
    struct Soup {
        positions: Vec<crate::math::Point3>,
        normals: Vec<crate::math::Vec3>,
        uvs: Vec<[f32; 2]>,
        indices: Vec<u32>,
    }

    impl Session {
        /// `generate_texture`.
        pub(in crate::command) fn generate_texture(
            &mut self,
            tx: &mut Vec<Saved>,
            op: &str,
            a: GenArgs,
        ) -> Result<CommandResult, CommandError> {
            let own = a.recipe.is_some();
            let mut r = match (a.preset.as_deref(), a.recipe) {
                (Some(p), None) => texture::presets::get(p).map_err(tex_err)?,
                (None, Some(r)) => *r,
                (Some(_), Some(_)) => {
                    return Err(CommandError::invalid(
                        "recipe",
                        "give preset or recipe, not both",
                    ))
                }
                (None, None) => {
                    return Err(CommandError::invalid_with(
                        "preset",
                        "missing",
                        format!(
                            "one of: {}, or a recipe object",
                            texture::presets::NAMES.join(", ")
                        ),
                        "e.g. {\"op\":\"generate_texture\",\"preset\":\"stone\",\"size\":1024}",
                    ))
                }
            };
            if let Some(s) = a.size {
                r.size = s;
                r.height_px = None;
            }
            if let Some(s) = a.seed {
                r.seed = s;
            }
            if let Some(t) = a.tileable {
                r.tileable = t;
            }
            let (w, h) = r.dims();
            if w == 0 || h == 0 || w > MAX_GENERATE_SIZE || h > MAX_GENERATE_SIZE {
                return Err(CommandError::invalid_with(
                "size",
                format!("{w} x {h}"),
                format!("1..={MAX_GENERATE_SIZE} texels per side"),
                "1024 or 2048 suits most game assets; tile the texture with the slot's uv scale",
            ));
            }
            let name = a
                .name
                .or_else(|| a.preset.clone())
                .unwrap_or_else(|| "texture".into());
            if name.trim().is_empty() || name.len() > 64 {
                return Err(CommandError::invalid(
                    "name",
                    "must be 1..=64 bytes and not blank",
                ));
            }
            if a.object.is_none()
                && (a.material.is_some()
                    || a.uv_scale.is_some()
                    || a.target.is_some()
                    || a.faces.is_some())
            {
                return Err(CommandError::invalid(
                    "object",
                    "material, uv_scale, target and faces need object",
                ));
            }
            if let Some(o) = &a.object {
                self.require(o)?;
            }
            if let Some(s) = a.uv_scale {
                if !s.iter().all(|x| x.is_finite() && *x > 0.0 && *x <= 1e4) {
                    return Err(CommandError::invalid(
                        "uv_scale",
                        "each must be in (0, 10000]",
                    ));
                }
            }
            let tri = a.projection == ProjectionArg::Triplanar;
            if !tri && (a.scale.is_some() || a.sharpness.is_some()) {
                return Err(CommandError::invalid(
                    "scale",
                    "scale and sharpness apply to projection triplanar only",
                ));
            }
            if tri && a.uv_scale.is_some() {
                return Err(CommandError::invalid(
                    "uv_scale",
                    "a triplanar bake follows the object's UVs; use scale (world units per tile) instead",
                ));
            }
            // The material step's arguments, checked before anything is
            // made or stored (a failure after the images are stored would
            // leave them behind).
            if let Some(o) = &a.object {
                let idx = self.require(o)?;
                match (&a.faces, a.target) {
                    (Some(_), Some(_)) => {
                        return Err(CommandError::invalid(
                            "target",
                            "give faces or target, not both",
                        ))
                    }
                    (Some(f), None) => {
                        self.resolve_faces(idx, Some(f.clone()))?;
                    }
                    (None, Some(Target::Selection)) => {
                        self.resolve_faces(idx, None)?;
                    }
                    (None, _) => {}
                }
                if a.material.as_deref().is_some_and(|m| m.trim().is_empty()) {
                    return Err(CommandError::invalid("material", "must not be empty"));
                }
            }
            let soup = if tri {
                let Some(o) = &a.object else {
                    return Err(CommandError::invalid_with(
                        "object",
                        "missing",
                        "the object whose uv0 layout the triplanar bake fills",
                        "give object, or use projection tile",
                    ));
                };
                let idx = self.require(o)?;
                let mesh = &self.objects[idx].mesh;
                let Some(uv) = mesh
                    .attr(crate::attr::AttrDomain::Corner, crate::attr::UV0)
                    .filter(|l| l.as_vec2().is_some())
                else {
                    return Err(CommandError::invalid_with(
                        "object",
                        format!("object '{o}' has no uv0"),
                        "an object with UVs",
                        "run uv_unwrap first",
                    ));
                };
                let flat = crate::mesh::flatten::flatten(mesh, &[uv]);
                let uvl = uv.as_vec2().expect("checked");
                let vn = mesh.vertex_normals();
                Some(Soup {
                    positions: flat
                        .vert_src
                        .iter()
                        .map(|&v| mesh.pos[v as usize])
                        .collect(),
                    normals: flat.vert_src.iter().map(|&v| vn[v as usize]).collect(),
                    uvs: flat
                        .corner_src
                        .iter()
                        .map(|&c| {
                            if c == u32::MAX {
                                [0.0, 0.0]
                            } else {
                                uvl[c as usize]
                            }
                        })
                        .collect(),
                    indices: flat.tris.iter().flatten().copied().collect(),
                })
            } else {
                None
            };
            let opts = texture::SurfaceOptions {
                scale: a.scale.unwrap_or(1.0),
                sharpness: a.sharpness.unwrap_or(4.0),
                margin: 8,
            };
            let surf = soup.as_ref().map(|s| texture::Surface {
                positions: &s.positions,
                normals: &s.normals,
                uvs: &s.uvs,
                indices: &s.indices,
            });
            // Memory and work, estimated before anything is allocated.
            let cost = texture::cost(&r, surf.as_ref().map(|s| (s, &opts))).map_err(tex_err)?;
            if cost.bytes > MAX_TEXGEN_MEMORY {
                return Err(CommandError::invalid_with(
                    "size",
                    format!(
                        "{w} x {h} with this recipe needs about {} MB of memory, above the {} MB limit",
                        cost.bytes >> 20,
                        MAX_TEXGEN_MEMORY >> 20
                    ),
                    format!("working memory <= {} MB", MAX_TEXGEN_MEMORY >> 20),
                    "lower size (tile the texture with uv_scale), or use fewer fields",
                ));
            }
            if cost.work > MAX_TEXGEN_WORK {
                return Err(CommandError::invalid_with(
                    "size",
                    format!(
                        "{w} x {h} with this recipe is too much work for one call ({} units)",
                        cost.work
                    ),
                    format!(
                        "at most {MAX_TEXGEN_WORK} units: 8 per texel and layer, 1 per AO tap (directions x steps), wear blur tap or triplanar raster test"
                    ),
                    "lower size, use fewer layers, or fewer ao directions/steps",
                ));
            }
            let seamless = !tri && r.seamless().map_err(tex_err)?;
            // Browsers' wasm has no clock in std: `now` traps there.
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            let t0 = std::time::Instant::now();
            let mut coverage = None;
            let pngs = |maps: &texture::PbrTextures| -> Result<super::super::Painted, CommandError> {
                let mut out = vec![(
                    "base_color",
                    png::encode8(&maps.base_color, true).map_err(png_err)?,
                )];
                if let Some(n) = &maps.normal {
                    out.push(("normal", png::encode_normal(n).map_err(png_err)?));
                }
                out.push(("orm", png::encode_orm(maps).map_err(png_err)?));
                Ok(out.into_iter().map(|(m, png)| (m, w, h, png.into())).collect())
            };
            let pngs = if let Some(surf) = &surf {
                let t = texture::generate_triplanar(&r, surf, &opts).map_err(|e| {
                    let f = if e.0.starts_with("scale") {
                        "scale"
                    } else if e.0.starts_with("sharpness") {
                        "sharpness"
                    } else if e.0.starts_with("surface") {
                        "object"
                    } else {
                        "recipe"
                    };
                    CommandError::invalid(f, e.0)
                })?;
                coverage = Some(t.coverage);
                pngs(&t.maps)?
            } else {
                let paint = || pngs(&texture::generate(&r).map_err(tex_err)?);
                match a.preset.as_deref().filter(|_| !own) {
                    Some(p) => {
                        let key = || format!("texture {p} {w} {h} {} {}", r.seed, r.tileable);
                        self.painted(key, paint)?
                    }
                    None => paint()?,
                }
            };
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            let ms = 0.0;

            // Image limits, checked before anything is stored.
            let names: Vec<String> = pngs.iter().map(|(m, ..)| format!("{name}_{m}")).collect();
            let replaced: Vec<Option<usize>> = names
                .iter()
                .map(|n| self.images.iter().position(|i| &i.name == n))
                .collect();
            let new_count = replaced.iter().filter(|x| x.is_none()).count();
            let old_bytes: usize = replaced
                .iter()
                .flatten()
                .map(|&i| self.images[i].image.data.as_ref().map_or(0, |d| d.len()))
                .sum();
            let add_bytes: usize = pngs.iter().map(|(.., b)| b.len()).sum();
            let total: usize = self
                .images
                .iter()
                .map(|i| i.image.data.as_ref().map_or(0, |d| d.len()))
                .sum();
            if self.images.len() + new_count > MAX_IMAGES {
                return Err(CommandError::invalid_with(
                    "name",
                    format!("{MAX_IMAGES} images are loaded already"),
                    "the name of an earlier generate_texture, to replace its images",
                    "reuse a name to replace those images",
                ));
            }
            if pngs.iter().any(|(.., b)| b.len() > MAX_IMAGE_BYTES)
                || total - old_bytes + add_bytes > MAX_TOTAL_IMAGE_BYTES
            {
                return Err(CommandError::invalid_with(
                    "size",
                    "the images would exceed the session's image limits",
                    format!(
                        "{} MB per image, {} MB in all",
                        MAX_IMAGE_BYTES >> 20,
                        MAX_TOTAL_IMAGE_BYTES >> 20
                    ),
                    "lower size, or replace earlier images by reusing a name",
                ));
            }
            let mut warnings = Vec::new();
            if r.tileable && !tri && !seamless {
                warnings.push(
                    "tileable was asked for, but the recipe uses wave rings or a gradient, which do not repeat across the tile edges: the maps are not seamless".to_string(),
                );
            }
            // What the images were, to put back if the material step fails.
            let images_before = self.images.len();
            let mut overwritten: Vec<(usize, SessionImage)> = Vec::new();
            let mut images = Vec::new();
            for (((map, _, _, bytes), n), rep) in pngs.into_iter().zip(names).zip(replaced) {
                let len = bytes.len();
                let img = SessionImage {
                    name: n.clone(),
                    image: gltf::Image {
                        name: n.clone(),
                        mime_type: "image/png".into(),
                        data: Some(bytes),
                        uri: None,
                    },
                    width: w,
                    height: h,
                };
                match rep {
                    Some(i) => {
                        warnings.push(format!(
                            "replaced image '{n}'; materials using it now show the new one"
                        ));
                        overwritten.push((i, std::mem::replace(&mut self.images[i], img)));
                    }
                    None => self.images.push(img),
                }
                images.push(GeneratedImage {
                    name: n,
                    map: map.into(),
                    bytes: len,
                });
            }
            let info = TextureInfo {
                width: w,
                height: h,
                seed: r.seed,
                tileable: seamless,
                projection: if tri { "triplanar" } else { "tile" }.into(),
                uv_coverage: coverage,
                images,
                ms,
            };
            let Some(object) = a.object else {
                return Ok(CommandResult {
                    op: op.into(),
                    texture: Some(info),
                    warnings,
                    ..Default::default()
                });
            };
            let slot = |n: &str, strength: Option<f32>| TextureSlot {
                image: n.to_string(),
                scale: a.uv_scale,
                strength,
                ..Default::default()
            };
            let find = |m: &str| {
                info.images
                    .iter()
                    .find(|g| g.map == m)
                    .map(|g| g.name.clone())
            };
            let orm = find("orm").expect("always made");
            let extras = super::super::texture_cmd::MaterialExtras {
                textures: [
                    find("base_color").map(|n| slot(&n, None)),
                    Some(slot(&orm, None)),
                    find("normal").map(|n| slot(&n, None)),
                    r.ao.is_some().then(|| slot(&orm, None)),
                    None,
                    None,
                ],
                ..Default::default()
            };
            let idx = self.require(&object)?;
            let has_uv = self.objects[idx]
                .mesh
                .attr(crate::attr::AttrDomain::Corner, crate::attr::UV0)
                .is_some();
            if !has_uv {
                warnings.push(format!(
                    "object '{object}' has no uv0: the textures need UVs (run uv_unwrap first)"
                ));
            }
            // Factors 1: the maps carry the values.
            let res = self.set_material(
                tx,
                op,
                object,
                Some(a.material.unwrap_or_else(|| name.clone())),
                Some(vec![1.0, 1.0, 1.0, 1.0]),
                Some(1.0),
                Some(1.0),
                a.target,
                a.faces,
                extras,
            );
            let mut res = match res {
                Ok(r) => r,
                Err(e) => {
                    // Leave the images as they were.
                    self.images.truncate(images_before);
                    for (i, old) in overwritten {
                        self.images[i] = old;
                    }
                    return Err(e);
                }
            };
            res.texture = Some(info);
            res.warnings.extend(warnings);
            Ok(res)
        }
    }
}
