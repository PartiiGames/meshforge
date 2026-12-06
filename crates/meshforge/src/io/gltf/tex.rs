//! PBR textures of glTF materials: images, samplers and texture references
//! (with `KHR_texture_transform`), written by the exporter and read back by
//! [`read_material_set`](super::read_material_set).
//!
//! Images keep the file's own bytes (PNG, JPEG, WebP, KTX2): nothing is
//! decoded or re-encoded, so a round trip writes the same bytes it read.
//! WebP and KTX2 images are referenced through `EXT_texture_webp` /
//! `KHR_texture_basisu`, which the exporter then lists as required. On
//! import, a texture that names both a core image and a WebP / KTX2 one
//! keeps the core image (the file's fallback), so a re-export writes only
//! that; AVIF-only textures are dropped (the importer warns).

use super::{base64, get_usize, GltfError};
use crate::io::image::{sniff, ImageFormat};
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// `wrapS`/`wrapT` value: repeat (the glTF default).
pub const WRAP_REPEAT: u32 = 10497;
/// `wrapS`/`wrapT` value: clamp to edge.
pub const WRAP_CLAMP: u32 = 33071;
/// `wrapS`/`wrapT` value: mirrored repeat.
pub const WRAP_MIRROR: u32 = 33648;
/// Filter value: nearest.
pub const FILTER_NEAREST: u32 = 9728;
/// Filter value: linear.
pub const FILTER_LINEAR: u32 = 9729;

/// A texture image: embedded bytes, or an external URI the exporter writes
/// as is (the library never reads files).
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    /// Name (glTF `image.name`).
    pub name: String,
    /// MIME type (`image/png`, `image/jpeg`, `image/webp`, `image/ktx2`).
    pub mime_type: String,
    /// The image file's bytes, if embedded.
    pub data: Option<Arc<[u8]>>,
    /// External URI, when there are no bytes.
    pub uri: Option<String>,
}

impl Image {
    /// An embedded image; the MIME type comes from the bytes' header
    /// (`image/png` if unknown).
    pub fn embedded(name: &str, bytes: impl Into<Arc<[u8]>>) -> Self {
        let data: Arc<[u8]> = bytes.into();
        let mime = sniff(&data).map_or(ImageFormat::Png, |h| h.format).mime();
        Image {
            name: name.to_string(),
            mime_type: mime.to_string(),
            data: Some(data),
            uri: None,
        }
    }

    /// An external image referenced by URI.
    pub fn external(name: &str, uri: &str, mime_type: &str) -> Self {
        Image {
            name: name.to_string(),
            mime_type: mime_type.to_string(),
            data: None,
            uri: Some(uri.to_string()),
        }
    }
}

/// How a texture is sampled (glTF `sampler`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sampler {
    /// Magnification filter ([`FILTER_NEAREST`] / [`FILTER_LINEAR`]); `None`
    /// leaves it to the viewer.
    pub mag_filter: Option<u32>,
    /// Minification filter (also the mipmap modes 9984..=9987).
    pub min_filter: Option<u32>,
    /// U wrap ([`WRAP_REPEAT`], [`WRAP_CLAMP`], [`WRAP_MIRROR`]).
    pub wrap_s: u32,
    /// V wrap.
    pub wrap_t: u32,
}

impl Default for Sampler {
    fn default() -> Self {
        Sampler {
            mag_filter: None,
            min_filter: None,
            wrap_s: WRAP_REPEAT,
            wrap_t: WRAP_REPEAT,
        }
    }
}

/// `KHR_texture_transform`: UVs are scaled, then rotated, then offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextureTransform {
    /// UV offset.
    pub offset: [f32; 2],
    /// Rotation, radians, counter-clockwise in UV space.
    pub rotation: f32,
    /// UV scale.
    pub scale: [f32; 2],
    /// Overrides the texture's UV set.
    pub tex_coord: Option<u32>,
}

impl Default for TextureTransform {
    fn default() -> Self {
        TextureTransform {
            offset: [0.0; 2],
            rotation: 0.0,
            scale: [1.0; 2],
            tex_coord: None,
        }
    }
}

/// A material's use of a texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextureRef {
    /// Index into the image list ([`super::ExportOptions::images`], or the
    /// file's images on import).
    pub image: usize,
    /// Sampling.
    pub sampler: Sampler,
    /// UV set (`TEXCOORD_n`).
    pub tex_coord: u32,
    /// Normal maps: `scale`; occlusion: `strength`; ignored elsewhere.
    pub scale: f32,
    /// UV transform, if any.
    pub transform: Option<TextureTransform>,
}

impl TextureRef {
    /// Image `image`, default sampler, UV set 0, scale 1, no transform.
    pub fn new(image: usize) -> Self {
        TextureRef {
            image,
            sampler: Sampler::default(),
            tex_coord: 0,
            scale: 1.0,
            transform: None,
        }
    }
}

/// glTF `alphaMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlphaMode {
    /// Alpha ignored.
    Opaque,
    /// Alpha tested against `alpha_cutoff`.
    Mask,
    /// Alpha blended.
    Blend,
}

impl AlphaMode {
    fn name(self) -> &'static str {
        match self {
            AlphaMode::Opaque => "OPAQUE",
            AlphaMode::Mask => "MASK",
            AlphaMode::Blend => "BLEND",
        }
    }
}

/// Builds the `images`, `samplers` and `textures` arrays while materials are
/// written. Only images a material uses are written.
#[derive(Default)]
pub(super) struct TexWriter {
    images: Vec<Value>,
    image_of: Vec<Option<usize>>,
    samplers: Vec<Sampler>,
    textures: Vec<(usize, usize)>,
    pub(super) used: Vec<&'static str>,
    pub(super) required: Vec<&'static str>,
}

impl TexWriter {
    pub(super) fn new(n_images: usize) -> Self {
        TexWriter {
            image_of: vec![None; n_images],
            ..Default::default()
        }
    }

    fn use_ext(&mut self, name: &'static str, required: bool) {
        if !self.used.contains(&name) {
            self.used.push(name);
        }
        if required && !self.required.contains(&name) {
            self.required.push(name);
        }
    }

    /// The `textureInfo` object of `t`. `scale_key`: `"scale"` (normal),
    /// `"strength"` (occlusion) or `None`.
    pub(super) fn info(
        &mut self,
        t: &TextureRef,
        scale_key: Option<&str>,
        images: &[Image],
        bin: &mut dyn FnMut(&[u8]) -> usize,
    ) -> Result<Value, GltfError> {
        let img = images.get(t.image).ok_or_else(|| {
            GltfError::Invalid(format!(
                "texture refers to image {} but there are {}",
                t.image,
                images.len()
            ))
        })?;
        let format = ImageFormat::from_mime(&img.mime_type);
        let ii = match self.image_of[t.image] {
            Some(i) => i,
            None => {
                let mut j = json!({});
                if !img.name.is_empty() {
                    j["name"] = json!(img.name);
                }
                match (&img.data, &img.uri) {
                    (Some(d), _) => {
                        j["bufferView"] = json!(bin(d));
                        j["mimeType"] = json!(img.mime_type);
                    }
                    (None, Some(u)) => {
                        j["uri"] = json!(u);
                        if !img.mime_type.is_empty() {
                            j["mimeType"] = json!(img.mime_type);
                        }
                    }
                    (None, None) => {
                        return Err(GltfError::Invalid(format!(
                            "image {} has neither data nor a uri",
                            t.image
                        )))
                    }
                }
                self.images.push(j);
                self.image_of[t.image] = Some(self.images.len() - 1);
                self.images.len() - 1
            }
        };
        let si = match self.samplers.iter().position(|s| *s == t.sampler) {
            Some(i) => i,
            None => {
                self.samplers.push(t.sampler);
                self.samplers.len() - 1
            }
        };
        let ti = match self.textures.iter().position(|&x| x == (ii, si)) {
            Some(i) => i,
            None => {
                self.textures.push((ii, si));
                self.textures.len() - 1
            }
        };
        // Remember which extension each texture's source needs.
        match format {
            Some(ImageFormat::Webp) => self.use_ext("EXT_texture_webp", true),
            Some(ImageFormat::Ktx2) => self.use_ext("KHR_texture_basisu", true),
            _ => {}
        }
        let mut v = json!({ "index": ti });
        if t.tex_coord != 0 {
            v["texCoord"] = json!(t.tex_coord);
        }
        if let Some(k) = scale_key {
            if t.scale != 1.0 {
                v[k] = json!(t.scale);
            }
        }
        if let Some(tr) = &t.transform {
            let mut x = Map::new();
            if tr.offset != [0.0; 2] {
                x.insert("offset".into(), json!(tr.offset.to_vec()));
            }
            if tr.rotation != 0.0 {
                x.insert("rotation".into(), json!(tr.rotation));
            }
            if tr.scale != [1.0; 2] {
                x.insert("scale".into(), json!(tr.scale.to_vec()));
            }
            if let Some(tc) = tr.tex_coord {
                x.insert("texCoord".into(), json!(tc));
            }
            v["extensions"] = json!({ "KHR_texture_transform": Value::Object(x) });
            self.use_ext("KHR_texture_transform", false);
        }
        Ok(v)
    }

    /// Writes `images`, `samplers` and `textures` into the document.
    pub(super) fn finish(self, doc: &mut Value, images: &[Image]) {
        if self.textures.is_empty() {
            return;
        }
        // Image index -> source image's format (for the texture extension).
        let mut fmt_of = vec![None; self.images.len()];
        for (src, dst) in self.image_of.iter().enumerate() {
            if let Some(d) = dst {
                fmt_of[*d] = ImageFormat::from_mime(&images[src].mime_type);
            }
        }
        doc["images"] = Value::Array(self.images);
        doc["samplers"] = json!(self
            .samplers
            .iter()
            .map(|s| {
                let mut v = json!({});
                if let Some(f) = s.mag_filter {
                    v["magFilter"] = json!(f);
                }
                if let Some(f) = s.min_filter {
                    v["minFilter"] = json!(f);
                }
                if s.wrap_s != WRAP_REPEAT {
                    v["wrapS"] = json!(s.wrap_s);
                }
                if s.wrap_t != WRAP_REPEAT {
                    v["wrapT"] = json!(s.wrap_t);
                }
                v
            })
            .collect::<Vec<_>>());
        doc["textures"] = json!(self
            .textures
            .iter()
            .map(|&(img, s)| match fmt_of[img] {
                Some(ImageFormat::Webp) => {
                    json!({ "sampler": s, "extensions": { "EXT_texture_webp": { "source": img } } })
                }
                Some(ImageFormat::Ktx2) => {
                    json!({ "sampler": s, "extensions": { "KHR_texture_basisu": { "source": img } } })
                }
                _ => json!({ "sampler": s, "source": img }),
            })
            .collect::<Vec<_>>());
    }
}

/// Reads a `textureInfo` object; `None` if it points at no usable image.
pub(super) fn read_info(doc: &Value, v: &Value, scale_key: Option<&str>) -> Option<TextureRef> {
    let ti = get_usize(v, "index")?;
    let tex = doc.get("textures")?.as_array()?.get(ti)?;
    // The core `source` wins when a texture also names a WebP / KTX2 source
    // through an extension (that is the fallback the file offers), so a
    // re-export writes the fallback only. AVIF-only textures are not read:
    // the exporter could not write them back validly.
    let image = get_usize(tex, "source").or_else(|| {
        ["EXT_texture_webp", "KHR_texture_basisu"]
            .iter()
            .find_map(|e| tex.pointer(&format!("/extensions/{e}/source")))
            .and_then(Value::as_u64)
            .map(|x| x as usize)
    })?;
    let mut sampler = Sampler::default();
    if let Some(s) =
        get_usize(tex, "sampler").and_then(|s| doc.get("samplers")?.as_array()?.get(s).cloned())
    {
        let u = |k: &str| s.get(k).and_then(Value::as_u64).map(|x| x as u32);
        sampler.mag_filter = u("magFilter");
        sampler.min_filter = u("minFilter");
        sampler.wrap_s = u("wrapS").unwrap_or(WRAP_REPEAT);
        sampler.wrap_t = u("wrapT").unwrap_or(WRAP_REPEAT);
    }
    let f = |x: &Value| x.as_f64().map(|x| x as f32);
    let pair = |x: Option<&Value>, d: [f32; 2]| -> [f32; 2] {
        x.and_then(Value::as_array)
            .filter(|a| a.len() == 2)
            .map_or(d, |a| [f(&a[0]).unwrap_or(d[0]), f(&a[1]).unwrap_or(d[1])])
    };
    let transform = v
        .pointer("/extensions/KHR_texture_transform")
        .map(|x| TextureTransform {
            offset: pair(x.get("offset"), [0.0; 2]),
            rotation: x.get("rotation").and_then(f).unwrap_or(0.0),
            scale: pair(x.get("scale"), [1.0; 2]),
            tex_coord: x.get("texCoord").and_then(Value::as_u64).map(|t| t as u32),
        });
    Some(TextureRef {
        image,
        sampler,
        tex_coord: v.get("texCoord").and_then(Value::as_u64).unwrap_or(0) as u32,
        scale: scale_key.and_then(|k| v.get(k)).and_then(f).unwrap_or(1.0),
        transform,
    })
}

/// Reads image `i` of the document. `view` gives a bufferView's bytes;
/// `resolver` external URIs (kept as URIs when it has none).
pub(super) fn read_image(
    i: usize,
    img: &Value,
    view: &dyn Fn(usize) -> Result<Vec<u8>, GltfError>,
    resolver: Option<super::Resolver<'_>>,
) -> Result<Image, GltfError> {
    let declared = img.get("mimeType").and_then(Value::as_str);
    let uri = img.get("uri").and_then(Value::as_str);
    let mut name = img
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_default();
    if name.is_empty() {
        name = match uri {
            Some(u) if !u.starts_with("data:") => {
                let file = u.rsplit('/').next().unwrap_or(u);
                file.rsplit_once('.').map_or(file, |(s, _)| s).to_string()
            }
            _ => format!("image{i}"),
        };
    }
    let finish = |bytes: Vec<u8>, hint: Option<&str>| -> Image {
        let mime = sniff(&bytes)
            .map(|h| h.format.mime().to_string())
            .or_else(|| hint.map(str::to_string))
            .unwrap_or_else(|| "image/png".into());
        Image {
            name: name.clone(),
            mime_type: mime,
            data: Some(bytes.into()),
            uri: None,
        }
    };
    if let Some(bv) = get_usize(img, "bufferView") {
        return Ok(finish(view(bv)?, declared));
    }
    match uri {
        Some(u) if u.starts_with("data:") => {
            let comma = u
                .find(',')
                .ok_or_else(|| GltfError::Invalid(format!("image {i}: bad data URI")))?;
            let head = &u[5..comma];
            if !head.ends_with(";base64") {
                return Err(GltfError::Unsupported(format!(
                    "image {i}: non-base64 data URI"
                )));
            }
            let bytes = base64::decode(&u[comma + 1..])
                .ok_or_else(|| GltfError::Invalid(format!("image {i}: bad base64")))?;
            let hint = head.trim_end_matches(";base64");
            let hint = declared.or((!hint.is_empty()).then_some(hint));
            Ok(finish(bytes, hint))
        }
        Some(u) => match resolver.and_then(|r| r(u)) {
            Some(bytes) => Ok(finish(bytes, declared)),
            None => {
                let ext_mime = u
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_ascii_lowercase())
                    .and_then(|e| match e.as_str() {
                        "png" => Some("image/png"),
                        "jpg" | "jpeg" => Some("image/jpeg"),
                        "webp" => Some("image/webp"),
                        "ktx2" => Some("image/ktx2"),
                        _ => None,
                    });
                Ok(Image::external(
                    &name,
                    u,
                    declared.or(ext_mime).unwrap_or(""),
                ))
            }
        },
        None => Err(GltfError::Invalid(format!(
            "image {i} has neither bufferView nor uri"
        ))),
    }
}

/// True if a JSON value contains a texture reference (an `index` key
/// anywhere), so it cannot be copied without remapping.
pub(super) fn has_texture_ref(v: &Value) -> bool {
    match v {
        Value::Object(m) => m.contains_key("index") || m.values().any(has_texture_ref),
        Value::Array(a) => a.iter().any(has_texture_ref),
        _ => false,
    }
}

impl AlphaMode {
    pub(super) fn parse(s: &str) -> Option<Self> {
        match s {
            "OPAQUE" => Some(AlphaMode::Opaque),
            "MASK" => Some(AlphaMode::Mask),
            "BLEND" => Some(AlphaMode::Blend),
            _ => None,
        }
    }
    pub(super) fn json(self) -> Value {
        json!(self.name())
    }
}
