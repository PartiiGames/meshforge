//! Textures and vertex colours in the command API: `load_image`, the
//! texture maps of `set_material`, and `paint_vertex_colors`.
//!
//! Images live in the session by name (like fonts: loading one is not an
//! undo step, and undo/restore never unload one). Materials refer to them
//! by name; `export_glb` embeds the images its materials use, as the bytes
//! that were loaded (PNG, JPEG, WebP, KTX2 are never decoded or
//! re-encoded), so an import/export round trip keeps texture bytes
//! identical.

use super::types::*;
use super::{Saved, Session};
use crate::attr::AttrDomain;
use crate::io::gltf;
use crate::io::image::{sniff, ImageFormat};
use crate::ops::{clear_vertex_colors, paint_vertex_colors, ColorFill, PaintRegion};
use crate::{FaceId, VertId};
use serde::{Deserialize, Serialize};

/// Most images a session holds.
pub const MAX_IMAGES: usize = 256;
/// Largest image, bytes.
pub const MAX_IMAGE_BYTES: usize = 64 << 20;
/// Most image bytes in a session.
pub const MAX_TOTAL_IMAGE_BYTES: usize = 512 << 20;
/// UV sets a texture may use (`uv0`..`uv7`).
const MAX_UV_SET: u32 = 7;

/// Texture wrap mode along one axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WrapArg {
    /// Tile (the glTF default).
    #[default]
    Repeat,
    /// Clamp to the edge texel.
    Clamp,
    /// Tile, mirroring every other copy.
    Mirror,
}

/// Magnification filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterArg {
    /// Blocky (pixel art).
    Nearest,
    /// Smooth.
    Linear,
}

/// Minification filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MinFilterArg {
    /// Nearest texel, no mipmaps.
    Nearest,
    /// Linear, no mipmaps.
    Linear,
    /// Nearest texel of the nearest mipmap.
    NearestMipmapNearest,
    /// Linear within the nearest mipmap.
    LinearMipmapNearest,
    /// Nearest texel, blended between mipmaps.
    NearestMipmapLinear,
    /// Trilinear.
    LinearMipmapLinear,
}

/// A material's texture map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureMap {
    /// `base_color_texture`.
    BaseColor,
    /// `metallic_roughness_texture`.
    MetallicRoughness,
    /// `normal_texture`.
    Normal,
    /// `occlusion_texture`.
    Occlusion,
    /// `emissive_texture`.
    Emissive,
    /// `anisotropy_texture`.
    Anisotropy,
}

impl TextureMap {
    fn field(self) -> &'static str {
        match self {
            TextureMap::BaseColor => "base_color_texture",
            TextureMap::MetallicRoughness => "metallic_roughness_texture",
            TextureMap::Normal => "normal_texture",
            TextureMap::Occlusion => "occlusion_texture",
            TextureMap::Emissive => "emissive_texture",
            TextureMap::Anisotropy => "anisotropy_texture",
        }
    }
}

/// glTF alpha mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlphaModeArg {
    /// Alpha ignored.
    Opaque,
    /// Cut out where alpha < `alpha_cutoff`.
    Mask,
    /// Blended.
    Blend,
}

/// A material's use of an image: which image, which UV set, the UV
/// transform (`KHR_texture_transform`) and sampling.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextureSlot {
    /// Image name (from `load_image` or an import); required.
    #[serde(default)]
    pub image: String,
    /// UV set, 0..=7 (default 0: `uv0`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub uv: u32,
    /// UV offset (applied last).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<[f32; 2]>,
    /// UV scale (applied first): `[4,4]` tiles the image 4 times.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<[f32; 2]>,
    /// UV rotation, degrees counter-clockwise (applied after scale).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_deg: Option<f32>,
    /// UV rotation in radians (glTF's own unit), instead of `rotation_deg`.
    /// Imported textures carry this, so the file's value round-trips
    /// exactly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<f32>,
    /// UV set the transform reads instead of `uv` (rarely needed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform_uv: Option<u32>,
    /// Wrap along U (default `repeat`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap_u: Option<WrapArg>,
    /// Wrap along V (default `repeat`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap_v: Option<WrapArg>,
    /// Magnification filter (default: the viewer's choice).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<FilterArg>,
    /// Minification filter (default: the viewer's choice).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_filter: Option<MinFilterArg>,
    /// Normal map: bump scale; occlusion: strength 0..=1 (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength: Option<f32>,
}

fn is_zero(x: &u32) -> bool {
    *x == 0
}

/// Kind of gradient.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GradientKind {
    /// Along the line `from` -> `to`.
    #[default]
    Linear,
    /// By distance from `center` out to `radius`.
    Radial,
}

/// A colour gradient for `paint_vertex_colors`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradientArg {
    /// Colour stops (2 to 16), spread evenly, each `[r,g,b]` or `[r,g,b,a]`.
    #[serde(default)]
    pub colors: Vec<Vec<f32>>,
    /// `linear` (default) or `radial`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<GradientKind>,
    /// Linear: where the first colour sits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<[f32; 3]>,
    /// Linear: where the last colour sits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<[f32; 3]>,
    /// Radial: the centre (first colour).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<[f32; 3]>,
    /// Radial: distance of the last colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
}

/// `load_image`'s report.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ImageInfo {
    /// Name to use in texture maps.
    pub name: String,
    /// MIME type.
    pub mime: String,
    /// Width in pixels (0 if unknown: external URIs).
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bytes embedded (0 for an external URI).
    pub bytes: usize,
    /// The external URI, if not embedded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    /// Every image name now loaded.
    pub loaded: Vec<String>,
}

/// An image held by the session.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SessionImage {
    pub name: String,
    pub image: gltf::Image,
    pub width: u32,
    pub height: u32,
}

impl SessionImage {
    pub(super) fn bytes(&self) -> usize {
        self.image.data.as_ref().map_or(0, |d| d.len())
    }
}

fn wrap_code(w: Option<WrapArg>) -> u32 {
    match w.unwrap_or_default() {
        WrapArg::Repeat => gltf::WRAP_REPEAT,
        WrapArg::Clamp => gltf::WRAP_CLAMP,
        WrapArg::Mirror => gltf::WRAP_MIRROR,
    }
}

fn wrap_arg(c: u32) -> Option<WrapArg> {
    match c {
        gltf::WRAP_CLAMP => Some(WrapArg::Clamp),
        gltf::WRAP_MIRROR => Some(WrapArg::Mirror),
        _ => None,
    }
}

fn min_code(f: MinFilterArg) -> u32 {
    match f {
        MinFilterArg::Nearest => 9728,
        MinFilterArg::Linear => 9729,
        MinFilterArg::NearestMipmapNearest => 9984,
        MinFilterArg::LinearMipmapNearest => 9985,
        MinFilterArg::NearestMipmapLinear => 9986,
        MinFilterArg::LinearMipmapLinear => 9987,
    }
}

fn min_arg(c: u32) -> Option<MinFilterArg> {
    Some(match c {
        9728 => MinFilterArg::Nearest,
        9729 => MinFilterArg::Linear,
        9984 => MinFilterArg::NearestMipmapNearest,
        9985 => MinFilterArg::LinearMipmapNearest,
        9986 => MinFilterArg::NearestMipmapLinear,
        9987 => MinFilterArg::LinearMipmapLinear,
        _ => return None,
    })
}

/// A session texture slot as a glTF texture reference to image `image`.
fn slot_to_ref(s: &TextureSlot, image: usize) -> gltf::TextureRef {
    let has_transform = s.offset.is_some()
        || s.scale.is_some()
        || s.rotation_deg.is_some()
        || s.rotation.is_some()
        || s.transform_uv.is_some();
    gltf::TextureRef {
        image,
        sampler: gltf::Sampler {
            mag_filter: s.filter.map(|f| match f {
                FilterArg::Nearest => gltf::FILTER_NEAREST,
                FilterArg::Linear => gltf::FILTER_LINEAR,
            }),
            min_filter: s.min_filter.map(min_code),
            wrap_s: wrap_code(s.wrap_u),
            wrap_t: wrap_code(s.wrap_v),
        },
        tex_coord: s.uv,
        scale: s.strength.unwrap_or(1.0),
        transform: has_transform.then(|| gltf::TextureTransform {
            offset: s.offset.unwrap_or([0.0; 2]),
            rotation: s.rotation.unwrap_or_else(|| {
                s.rotation_deg
                    .map_or(0.0, |d| (d as f64).to_radians() as f32)
            }),
            scale: s.scale.unwrap_or([1.0; 2]),
            tex_coord: s.transform_uv,
        }),
    }
}

/// A glTF texture reference as a session slot naming `image`.
fn ref_to_slot(r: &gltf::TextureRef, image: String) -> TextureSlot {
    let t = r.transform;
    TextureSlot {
        image,
        uv: r.tex_coord,
        offset: t.map(|t| t.offset),
        scale: t.map(|t| t.scale),
        rotation_deg: None,
        rotation: t.map(|t| t.rotation),
        transform_uv: t.and_then(|t| t.tex_coord),
        wrap_u: wrap_arg(r.sampler.wrap_s),
        wrap_v: wrap_arg(r.sampler.wrap_t),
        filter: r.sampler.mag_filter.and_then(|c| match c {
            gltf::FILTER_NEAREST => Some(FilterArg::Nearest),
            gltf::FILTER_LINEAR => Some(FilterArg::Linear),
            _ => None,
        }),
        min_filter: r.sampler.min_filter.and_then(min_arg),
        strength: (r.scale != 1.0).then_some(r.scale),
    }
}

fn alpha_to_gltf(a: AlphaModeArg) -> gltf::AlphaMode {
    match a {
        AlphaModeArg::Opaque => gltf::AlphaMode::Opaque,
        AlphaModeArg::Mask => gltf::AlphaMode::Mask,
        AlphaModeArg::Blend => gltf::AlphaMode::Blend,
    }
}

fn alpha_from_gltf(a: gltf::AlphaMode) -> AlphaModeArg {
    match a {
        gltf::AlphaMode::Opaque => AlphaModeArg::Opaque,
        gltf::AlphaMode::Mask => AlphaModeArg::Mask,
        gltf::AlphaMode::Blend => AlphaModeArg::Blend,
    }
}

/// A file material as a session material (not yet named or indexed);
/// `image_name` maps the file's image index to a session image name, or
/// `None` when that texture was dropped.
pub(super) fn material_from_gltf(
    m: &gltf::Material,
    image_name: &dyn Fn(usize) -> Option<String>,
) -> MaterialInfo {
    let slot = |r: Option<&gltf::TextureRef>| {
        r.and_then(|r| image_name(r.image).map(|n| ref_to_slot(r, n)))
    };
    MaterialInfo {
        name: m.name.clone(),
        index: 0,
        color: m.base_color,
        metallic: m.metallic,
        roughness: m.roughness,
        base_color_texture: slot(m.base_color_texture.as_ref()),
        metallic_roughness_texture: slot(m.metallic_roughness_texture.as_ref()),
        normal_texture: slot(m.normal_texture.as_ref()),
        occlusion_texture: slot(m.occlusion_texture.as_ref()),
        emissive_texture: slot(m.emissive_texture.as_ref()),
        anisotropy_texture: slot(m.anisotropy_texture.as_ref()),
        anisotropy_strength: {
            let default = if m.anisotropy_texture.is_some() { 1.0 } else { 0.0 };
            (m.anisotropy_strength != default).then_some(m.anisotropy_strength)
        },
        anisotropy_rotation: (m.anisotropy_rotation != 0.0).then_some(m.anisotropy_rotation),
        emissive: (m.emissive != [0.0; 3]).then_some(m.emissive),
        emissive_strength: (m.emissive_strength != 1.0).then_some(m.emissive_strength),
        alpha_mode: m.alpha_mode.map(alpha_from_gltf),
        alpha_cutoff: (m.alpha_cutoff != 0.5).then_some(m.alpha_cutoff),
        double_sided: m.double_sided,
        extensions: (!m.extensions.is_empty()).then(|| m.extensions.clone()),
    }
}

/// A session material as a glTF material; `image_index` maps a session
/// image name to the export's image index (`None`: the map is left out).
pub(super) fn material_to_gltf(
    m: &MaterialInfo,
    image_index: &mut dyn FnMut(&str) -> Option<usize>,
) -> gltf::Material {
    let mut r = |s: &Option<TextureSlot>| {
        s.as_ref()
            .and_then(|s| image_index(&s.image).map(|i| slot_to_ref(s, i)))
    };
    gltf::Material {
        name: m.name.clone(),
        base_color: m.color,
        metallic: m.metallic,
        roughness: m.roughness,
        base_color_texture: r(&m.base_color_texture),
        metallic_roughness_texture: r(&m.metallic_roughness_texture),
        normal_texture: r(&m.normal_texture),
        occlusion_texture: r(&m.occlusion_texture),
        emissive_texture: r(&m.emissive_texture),
        anisotropy_texture: r(&m.anisotropy_texture),
        anisotropy_strength: m
            .anisotropy_strength
            .unwrap_or(if m.anisotropy_texture.is_some() { 1.0 } else { 0.0 }),
        anisotropy_rotation: m.anisotropy_rotation.unwrap_or(0.0),
        emissive: m.emissive.unwrap_or([0.0; 3]),
        emissive_strength: m.emissive_strength.unwrap_or(1.0),
        alpha_mode: m.alpha_mode.map(alpha_to_gltf),
        alpha_cutoff: m.alpha_cutoff.unwrap_or(0.5),
        double_sided: m.double_sided,
        extensions: m.extensions.clone().unwrap_or_default(),
    }
}

/// Parses `[r,g,b]` / `[r,g,b,a]` in 0..=1.
pub(super) fn parse_color(field: &str, c: &[f32]) -> Result<[f32; 4], CommandError> {
    if !(c.len() == 3 || c.len() == 4) {
        return Err(CommandError::invalid_with(
            field,
            format!("needs 3 or 4 numbers, got {}", c.len()),
            "[r,g,b] or [r,g,b,a], each 0..=1",
            "e.g. [0.2,0.55,0.2] for leaf green",
        ));
    }
    if let Some(x) = c
        .iter()
        .find(|x| !x.is_finite() || !(0.0..=1.0).contains(*x))
    {
        return Err(CommandError::invalid_with(
            field,
            format!("components must be in 0..=1, got {x}"),
            "0..=1 (linear, not 0..255)",
            "divide 0..255 values by 255",
        ));
    }
    Ok([c[0], c[1], c[2], c.get(3).copied().unwrap_or(1.0)])
}

fn finite_in(field: &str, x: f32, lo: f32, hi: f32) -> Result<f32, CommandError> {
    if x.is_finite() && (lo..=hi).contains(&x) {
        Ok(x)
    } else {
        Err(CommandError::invalid_with(
            field,
            format!("must be in {lo}..={hi}, got {x}"),
            format!("{lo}..={hi}"),
            "",
        ))
    }
}

/// The settings of `set_material` beyond colour, metallic and roughness.
#[derive(Clone, Debug, Default)]
pub(super) struct MaterialExtras {
    pub textures: [Option<TextureSlot>; 6],
    pub anisotropy_strength: Option<f32>,
    pub anisotropy_rotation: Option<f32>,
    pub clear: Vec<TextureMap>,
    pub emissive: Option<Vec<f32>>,
    pub emissive_strength: Option<f32>,
    pub alpha_mode: Option<AlphaModeArg>,
    pub alpha_cutoff: Option<f32>,
    pub double_sided: Option<bool>,
}

const MAPS: [TextureMap; 6] = [
    TextureMap::BaseColor,
    TextureMap::MetallicRoughness,
    TextureMap::Normal,
    TextureMap::Occlusion,
    TextureMap::Emissive,
    TextureMap::Anisotropy,
];

fn slot_mut(m: &mut MaterialInfo, k: TextureMap) -> &mut Option<TextureSlot> {
    match k {
        TextureMap::BaseColor => &mut m.base_color_texture,
        TextureMap::MetallicRoughness => &mut m.metallic_roughness_texture,
        TextureMap::Normal => &mut m.normal_texture,
        TextureMap::Occlusion => &mut m.occlusion_texture,
        TextureMap::Emissive => &mut m.emissive_texture,
        TextureMap::Anisotropy => &mut m.anisotropy_texture,
    }
}

impl Session {
    pub(super) fn image_index(&self, name: &str) -> Option<usize> {
        self.images.iter().position(|i| i.name == name)
    }

    /// The loaded image `name` (what a material's texture maps refer to):
    /// its bytes, or its URI when it is external.
    pub fn image(&self, name: &str) -> Option<&gltf::Image> {
        self.image_index(name).map(|i| &self.images[i].image)
    }

    pub(super) fn image_names(&self) -> Vec<String> {
        self.images.iter().map(|i| i.name.clone()).collect()
    }

    pub(super) fn total_image_bytes(&self) -> usize {
        self.images.iter().map(SessionImage::bytes).sum()
    }

    /// Checks a texture slot given to `set_material`.
    fn check_slot(&self, map: TextureMap, s: &TextureSlot) -> Result<(), CommandError> {
        let field = map.field();
        if s.image.is_empty() {
            return Err(CommandError::invalid_with(
                &format!("{field}.image"),
                "missing",
                "the name of a loaded image",
                "load it first with load_image, then give its name",
            ));
        }
        if self.image_index(&s.image).is_none() {
            let loaded = self.image_names();
            return Err(CommandError::invalid_with(
                &format!("{field}.image"),
                format!("no image named '{}' is loaded", s.image),
                if loaded.is_empty() {
                    "the name of a loaded image".to_string()
                } else {
                    format!("one of: {}", loaded.join(", "))
                },
                "load it first with load_image (or import a glTF that has it)",
            ));
        }
        for (k, uv) in [("uv", Some(s.uv)), ("transform_uv", s.transform_uv)] {
            if let Some(uv) = uv {
                if uv > MAX_UV_SET {
                    return Err(CommandError::invalid_with(
                        &format!("{field}.{k}"),
                        format!("must be in 0..={MAX_UV_SET}, got {uv}"),
                        format!("0..={MAX_UV_SET}"),
                        "0 is the object's first UV set (uv0)",
                    ));
                }
            }
        }
        let lim = crate::MAX_COORDINATE;
        for (k, v) in [("offset", s.offset), ("scale", s.scale)] {
            if let Some(v) = v {
                for x in v {
                    finite_in(&format!("{field}.{k}"), x, -lim, lim)?;
                }
            }
        }
        if let Some(r) = s.rotation_deg {
            finite_in(&format!("{field}.rotation_deg"), r, -360.0, 360.0)?;
        }
        if let Some(r) = s.rotation {
            if s.rotation_deg.is_some() {
                return Err(CommandError::invalid(
                    &format!("{field}.rotation"),
                    "give rotation (radians) or rotation_deg, not both",
                ));
            }
            finite_in(&format!("{field}.rotation"), r, -7.0, 7.0)?;
        }
        if let Some(x) = s.strength {
            match map {
                TextureMap::Normal => {
                    finite_in(&format!("{field}.strength"), x, -100.0, 100.0)?;
                }
                TextureMap::Occlusion => {
                    finite_in(&format!("{field}.strength"), x, 0.0, 1.0)?;
                }
                _ => {
                    return Err(CommandError::invalid_with(
                        &format!("{field}.strength"),
                        "only normal_texture and occlusion_texture have a strength",
                        "leave it out",
                        "",
                    ))
                }
            }
        }
        Ok(())
    }

    /// Validates `extras` and applies them to material `m`.
    pub(super) fn apply_material_extras(
        &self,
        m: &mut MaterialInfo,
        extras: MaterialExtras,
    ) -> Result<(), CommandError> {
        for (k, s) in MAPS.iter().zip(&extras.textures) {
            if let Some(s) = s {
                self.check_slot(*k, s)?;
                if extras.clear.contains(k) {
                    return Err(CommandError::invalid(
                        "clear_textures",
                        format!("{} is both set and cleared", k.field()),
                    ));
                }
            }
        }
        let emissive = match &extras.emissive {
            None => None,
            Some(c) => {
                if c.len() != 3 {
                    return Err(CommandError::invalid_with(
                        "emissive",
                        format!("needs 3 numbers, got {}", c.len()),
                        "[r,g,b], each 0..=1",
                        "raise emissive_strength for brighter glow",
                    ));
                }
                let c = parse_color("emissive", c)?;
                Some([c[0], c[1], c[2]])
            }
        };
        let strength = extras
            .emissive_strength
            .map(|x| finite_in("emissive_strength", x, 0.0, 1e6))
            .transpose()?;
        let cutoff = extras
            .alpha_cutoff
            .map(|x| finite_in("alpha_cutoff", x, 0.0, 1.0))
            .transpose()?;
        let aniso = extras
            .anisotropy_strength
            .map(|x| finite_in("anisotropy_strength", x, 0.0, 1.0))
            .transpose()?;
        let aniso_rot = extras
            .anisotropy_rotation
            .map(|x| finite_in("anisotropy_rotation", x, -1e3, 1e3))
            .transpose()?;
        for k in &extras.clear {
            *slot_mut(m, *k) = None;
        }
        for (k, s) in MAPS.iter().zip(extras.textures) {
            if let Some(s) = s {
                *slot_mut(m, *k) = Some(s);
            }
        }
        if let Some(e) = emissive {
            m.emissive = (e != [0.0; 3]).then_some(e);
        }
        if let Some(x) = strength {
            m.emissive_strength = (x != 1.0).then_some(x);
        }
        if let Some(a) = extras.alpha_mode {
            m.alpha_mode = Some(a);
        }
        if let Some(x) = cutoff {
            m.alpha_cutoff = (x != 0.5).then_some(x);
        }
        if let Some(d) = extras.double_sided {
            m.double_sided = d;
        }
        if let Some(x) = aniso {
            m.anisotropy_strength = Some(x);
        }
        if let Some(x) = aniso_rot {
            m.anisotropy_rotation = (x != 0.0).then_some(x);
        }
        Ok(())
    }

    /// `load_image`.
    #[inline(never)]
    pub(super) fn load_image(
        &mut self,
        name: Option<String>,
        data: Option<String>,
        path: Option<String>,
        uri: Option<String>,
    ) -> Result<CommandResult, CommandError> {
        let mut warnings = Vec::new();
        if let Some(n) = &name {
            if n.trim().is_empty() {
                return Err(CommandError::invalid("name", "must not be empty"));
            }
        }
        let image = match (data, path, uri) {
            (Some(d), None, None) => {
                if d.len() / 4 * 3 > MAX_IMAGE_BYTES + 3 {
                    return Err(CommandError::invalid_with(
                        "data",
                        format!("decodes to about {} MB", (d.len() / 4 * 3) >> 20),
                        format!("at most {} MB", MAX_IMAGE_BYTES >> 20),
                        "downscale the image, or use a compressed format (JPEG, KTX2)",
                    ));
                }
                let bytes = super::decode_b64("data", &d)?;
                if bytes.len() > MAX_IMAGE_BYTES {
                    return Err(CommandError::invalid_with(
                        "data",
                        format!("decodes to {} MB", bytes.len() >> 20),
                        format!("at most {} MB", MAX_IMAGE_BYTES >> 20),
                        "downscale the image, or use a compressed format (JPEG, KTX2)",
                    ));
                }
                let Some(h) = sniff(&bytes) else {
                    return Err(CommandError::invalid_with(
                        "data",
                        "not a PNG, JPEG, WebP or KTX2 image",
                        "PNG, JPEG, WebP or KTX2 bytes",
                        "convert the image to PNG first",
                    ));
                };
                if h.format == ImageFormat::Png && bytes.get(12..16) != Some(&b"IHDR"[..]) {
                    // The PNG specification puts IHDR first; the size read
                    // here and the decoder (groom maps) both rely on it.
                    return Err(CommandError::invalid_with(
                        "data",
                        "PNG whose first chunk is not IHDR (not a valid PNG)",
                        "a valid PNG",
                        "re-save the image as PNG",
                    ));
                }
                let n = name.clone().unwrap_or_else(|| "image".into());
                SessionImage {
                    name: n.clone(),
                    image: gltf::Image {
                        name: n,
                        mime_type: h.format.mime().into(),
                        data: Some(bytes.into()),
                        uri: None,
                    },
                    width: h.width,
                    height: h.height,
                }
            }
            (None, None, Some(u)) => {
                if u.trim().is_empty() || u.starts_with("data:") {
                    return Err(CommandError::invalid_with(
                        "uri",
                        "must be a relative or absolute URI, not empty or a data: URI",
                        "e.g. \"textures/wood.png\"",
                        "give the bytes as \"data\" to embed the image",
                    ));
                }
                let ext = u
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_ascii_lowercase())
                    .unwrap_or_default();
                let format = match ext.as_str() {
                    "png" => ImageFormat::Png,
                    "jpg" | "jpeg" => ImageFormat::Jpeg,
                    "webp" => ImageFormat::Webp,
                    "ktx2" => ImageFormat::Ktx2,
                    _ => {
                        return Err(CommandError::invalid_with(
                            "uri",
                            format!("cannot tell the image type of '{u}'"),
                            "a URI ending in .png, .jpg, .jpeg, .webp or .ktx2",
                            "",
                        ))
                    }
                };
                let n = name.clone().unwrap_or_else(|| "image".into());
                SessionImage {
                    name: n.clone(),
                    image: gltf::Image::external(&n, &u, format.mime()),
                    width: 0,
                    height: 0,
                }
            }
            (None, Some(_), _) => {
                return Err(CommandError::invalid_with(
                    "path",
                    "the library cannot read files",
                    "base64 bytes in \"data\"",
                    "pass the image as \"data\" (base64); the meshforge CLI turns \"path\" into \"data\"",
                ))
            }
            (None, None, None) => {
                return Err(CommandError::invalid_with(
                    "data",
                    "missing",
                    "base64 image bytes, or a \"uri\"",
                    "pass the .png/.jpg file as \"data\" (base64), or \"path\" with the CLI",
                ))
            }
            _ => {
                return Err(CommandError::invalid(
                    "data",
                    "give one of data, path or uri",
                ))
            }
        };
        let replace = name.as_ref().and_then(|n| self.image_index(n));
        let old_bytes = replace.map_or(0, |i| self.images[i].bytes());
        if replace.is_none() && self.images.len() >= MAX_IMAGES {
            return Err(CommandError::invalid_with(
                "name",
                format!("{MAX_IMAGES} images are loaded already"),
                "the name of a loaded image, to replace it",
                "reuse a name to replace that image",
            ));
        }
        if self.total_image_bytes() - old_bytes + image.bytes() > MAX_TOTAL_IMAGE_BYTES {
            return Err(CommandError::invalid_with(
                "data",
                format!(
                    "the session would hold more than {} MB of images",
                    MAX_TOTAL_IMAGE_BYTES >> 20
                ),
                format!(
                    "at most {} MB of images in all",
                    MAX_TOTAL_IMAGE_BYTES >> 20
                ),
                "downscale images, or replace one by reusing its name",
            ));
        }
        let mut image = image;
        let name = match replace {
            Some(i) => {
                warnings.push(format!(
                    "replaced the image loaded earlier as '{}'; materials using it now show the new one",
                    self.images[i].name
                ));
                self.images[i] = image.clone();
                image.name.clone()
            }
            None => {
                let n = self.unique_image_name(&image.name);
                image.name = n.clone();
                image.image.name = n.clone();
                self.images.push(image.clone());
                n
            }
        };
        Ok(CommandResult {
            op: "load_image".into(),
            image: Some(ImageInfo {
                name,
                mime: image.image.mime_type.clone(),
                width: image.width,
                height: image.height,
                bytes: image.bytes(),
                uri: image.image.uri.clone(),
                loaded: self.image_names(),
            }),
            warnings,
            ..Default::default()
        })
    }

    pub(super) fn unique_image_name(&self, base: &str) -> String {
        if self.image_index(base).is_none() {
            return base.to_string();
        }
        (1..)
            .map(|k| format!("{base}.{k}"))
            .find(|n| self.image_index(n).is_none())
            .expect("unbounded")
    }

    /// A session image equal to `img` (same bytes or URI), or a new one
    /// named after it. `None` (with a warning) if the session's image limits
    /// would be exceeded.
    pub(super) fn intern_file_image(
        &mut self,
        img: &gltf::Image,
        warnings: &mut Vec<String>,
    ) -> Option<String> {
        if let Some(i) = self.images.iter().position(|s| {
            s.image.mime_type == img.mime_type
                && match (&s.image.data, &img.data) {
                    (Some(a), Some(b)) => {
                        a.len() == b.len() && (std::sync::Arc::ptr_eq(a, b) || a == b)
                    }
                    (None, None) => s.image.uri == img.uri,
                    _ => false,
                }
        }) {
            return Some(self.images[i].name.clone());
        }
        let bytes = img.data.as_ref().map_or(0, |d| d.len());
        if self.images.len() >= MAX_IMAGES
            || bytes > MAX_IMAGE_BYTES
            || self.total_image_bytes() + bytes > MAX_TOTAL_IMAGE_BYTES
        {
            warnings.push(format!(
                "image '{}' not kept: the session's image limits ({MAX_IMAGES} images, {} MB each, {} MB in all) would be exceeded; its texture maps were dropped",
                img.name,
                MAX_IMAGE_BYTES >> 20,
                MAX_TOTAL_IMAGE_BYTES >> 20
            ));
            return None;
        }
        let base = if img.name.trim().is_empty() {
            "image"
        } else {
            img.name.as_str()
        };
        let name = self.unique_image_name(base);
        let h = img.data.as_deref().and_then(sniff);
        let mut image = img.clone();
        image.name = name.clone();
        self.images.push(SessionImage {
            name: name.clone(),
            image,
            width: h.map_or(0, |h| h.width),
            height: h.map_or(0, |h| h.height),
        });
        Some(name)
    }

    /// The materials and images an export writes: the `used` session
    /// materials (indices into [`Session::materials`](super::Session::materials);
    /// panics past its end) in order, with the images they use renumbered
    /// from 0. Embedded bytes are shared, not copied.
    pub fn export_materials(
        &self,
        used: &[usize],
    ) -> (Vec<gltf::Material>, Vec<gltf::Image>) {
        let mut images: Vec<gltf::Image> = Vec::new();
        let mut map: Vec<Option<usize>> = vec![None; self.images.len()];
        let mats = used
            .iter()
            .map(|&k| {
                material_to_gltf(&self.materials[k], &mut |name| {
                    let i = self.image_index(name)?;
                    Some(*map[i].get_or_insert_with(|| {
                        images.push(self.images[i].image.clone());
                        images.len() - 1
                    }))
                })
            })
            .collect();
        (mats, images)
    }

    /// `paint_vertex_colors`.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn paint_vertex_colors(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        color: Option<Vec<f32>>,
        gradient: Option<GradientArg>,
        target: Option<Target>,
        faces: Option<Vec<u32>>,
        vertices: Option<Vec<u32>>,
        remove: bool,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        if remove {
            if color.is_some() || gradient.is_some() {
                return Err(CommandError::invalid(
                    "remove",
                    "remove takes no color or gradient",
                ));
            }
            let had = {
                let m = &self.objects[idx].mesh;
                m.attr(AttrDomain::Corner, crate::attr::COLOR0).is_some()
                    || m.attr(AttrDomain::Vertex, crate::attr::COLOR0).is_some()
            };
            let mut res;
            if had {
                self.save_object(tx, &object);
                clear_vertex_colors(&mut self.obj_mut(idx).mesh);
                res = self.base_result(op, idx);
                res.changed_objects = vec![object];
            } else {
                res = self.base_result(op, idx);
                res.warnings
                    .push("paint_vertex_colors: the object has no vertex colours".into());
            }
            res.painted_corners = Some(0);
            return Ok(res);
        }
        let fill = match (color, gradient) {
            (Some(c), None) => ColorFill::Solid(parse_color("color", &c)?),
            (None, Some(g)) => self.gradient_fill(g)?,
            (Some(_), Some(_)) => {
                return Err(CommandError::invalid(
                    "gradient",
                    "give color or gradient, not both",
                ))
            }
            (None, None) => {
                return Err(CommandError::invalid_with(
                    "color",
                    "missing",
                    "[r,g,b] or [r,g,b,a], or a gradient",
                    "e.g. \"color\":[1,0,0] for red, or \"remove\":true to clear",
                ))
            }
        };
        enum Ids {
            All,
            Faces(Vec<u32>),
            Verts(Vec<u32>),
        }
        let o = &self.objects[idx];
        let ids = match (faces, vertices, target) {
            (Some(_), Some(_), _) => {
                return Err(CommandError::invalid(
                    "faces",
                    "give faces or vertices, not both",
                ))
            }
            (Some(_), _, Some(_)) | (_, Some(_), Some(_)) => {
                return Err(CommandError::invalid(
                    "target",
                    "give faces/vertices or target, not both",
                ))
            }
            (Some(f), None, None) => Ids::Faces(self.resolve_faces(idx, Some(f))?),
            (None, Some(v), None) => {
                if v.is_empty() {
                    return Err(CommandError::invalid("vertices", "must not be empty"));
                }
                super::select::check_vertices(&o.mesh, &o.name, &v)?;
                Ids::Verts(super::Selection::new(Domain::Vertices, v).ids)
            }
            (None, None, Some(Target::Selection)) => {
                if o.selection.is_empty() {
                    return Err(CommandError::EmptySelection {
                        object: o.name.clone(),
                        needed: Domain::Faces,
                        current: o.selection.domain,
                    });
                }
                match o.selection.domain {
                    Domain::Faces => Ids::Faces(o.selection.ids.clone()),
                    Domain::Vertices => Ids::Verts(o.selection.ids.clone()),
                }
            }
            (None, None, _) => Ids::All,
        };
        self.save_object(tx, &object);
        let mesh = &mut self.obj_mut(idx).mesh;
        let n = match &ids {
            Ids::All => paint_vertex_colors(mesh, PaintRegion::All, &fill),
            Ids::Faces(f) => {
                let f: Vec<FaceId> = f.iter().map(|&x| FaceId::new(x)).collect();
                paint_vertex_colors(mesh, PaintRegion::Faces(&f), &fill)
            }
            Ids::Verts(v) => {
                let v: Vec<VertId> = v.iter().map(|&x| VertId::new(x)).collect();
                paint_vertex_colors(mesh, PaintRegion::Vertices(&v), &fill)
            }
        };
        let mut res = self.base_result(op, idx);
        res.changed_objects = vec![object];
        res.painted_corners = Some(n);
        Ok(res)
    }

    fn gradient_fill(&self, g: GradientArg) -> Result<ColorFill, CommandError> {
        if !(2..=16).contains(&g.colors.len()) {
            return Err(CommandError::invalid_with(
                "gradient.colors",
                format!("needs 2 to 16 colours, got {}", g.colors.len()),
                "2 to 16 colours, each [r,g,b] or [r,g,b,a]",
                "e.g. [[0.1,0.3,0.1],[0.6,0.8,0.3]] dark to light green",
            ));
        }
        let stops = g
            .colors
            .iter()
            .map(|c| parse_color("gradient.colors", c))
            .collect::<Result<Vec<_>, _>>()?;
        let lim = crate::MAX_COORDINATE;
        let point = |field: &str, p: Option<[f32; 3]>| -> Result<[f32; 3], CommandError> {
            let p = p.ok_or_else(|| {
                CommandError::invalid_with(
                    field,
                    "missing",
                    "[x, y, z]",
                    "linear gradients need from and to; radial ones center and radius",
                )
            })?;
            for x in p {
                finite_in(field, x, -lim, lim)?;
            }
            Ok(p)
        };
        match g.kind.unwrap_or_default() {
            GradientKind::Linear => {
                if g.center.is_some() || g.radius.is_some() {
                    return Err(CommandError::invalid(
                        "gradient.center",
                        "center and radius are for kind \"radial\"",
                    ));
                }
                let from = point("gradient.from", g.from)?;
                let to = point("gradient.to", g.to)?;
                if from == to {
                    return Err(CommandError::invalid(
                        "gradient.to",
                        "must differ from gradient.from",
                    ));
                }
                Ok(ColorFill::Linear { from, to, stops })
            }
            GradientKind::Radial => {
                if g.from.is_some() || g.to.is_some() {
                    return Err(CommandError::invalid(
                        "gradient.from",
                        "from and to are for kind \"linear\"",
                    ));
                }
                let center = point("gradient.center", g.center)?;
                let radius = g.radius.ok_or_else(|| {
                    CommandError::invalid_with("gradient.radius", "missing", "> 0", "")
                })?;
                if !(radius.is_finite() && radius > 0.0 && radius <= lim) {
                    return Err(CommandError::invalid_with(
                        "gradient.radius",
                        format!("must be > 0 and <= 1e9, got {radius}"),
                        "> 0",
                        "",
                    ));
                }
                Ok(ColorFill::Radial {
                    center,
                    radius,
                    stops,
                })
            }
        }
    }
}
