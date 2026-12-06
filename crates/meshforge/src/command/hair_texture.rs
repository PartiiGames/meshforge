//! Texture groom maps for the hair ops: a session image (`load_image`)
//! decoded once per command and sampled at each strand root's UV
//! ([`crate::strands::RootTexture`]): `texture` masks, `density_texture`,
//! `length_texture` and the comb's `direction_texture`.

use super::types::*;
use super::Session;
use crate::strands::{Channel, RootTexture};

/// Most texels a groom map may have (4096 x 4096): the decoded map is
/// held as floats while the command runs.
pub const MAX_MAP_TEXELS: u64 = 1 << 24;
/// UV sets a map may read (`uv0`..`uv7`).
const MAX_UV_SET: u32 = 7;

impl Session {
    /// The map `arg` (field `field`) on surface mesh `surf`.
    pub(super) fn root_texture(&self, surf: usize, field: &str, arg: &TextureMaskArg) -> Result<RootTexture, CommandError> {
        let loaded = || -> String {
            let n: Vec<&str> = self.images.iter().map(|i| i.name.as_str()).collect();
            if n.is_empty() {
                "the name of a loaded PNG image".to_string()
            } else {
                format!("one of: {}", n.join(", "))
            }
        };
        if arg.image.is_empty() {
            return Err(CommandError::invalid_with(
                &format!("{field}.image"),
                "missing",
                loaded(),
                "load the map first with load_image, then give its name",
            ));
        }
        let Some(img) = self.images.iter().find(|i| i.name == arg.image) else {
            return Err(CommandError::invalid_with(
                &format!("{field}.image"),
                format!("no image named '{}' is loaded", arg.image),
                loaded(),
                "load it first with load_image (a PNG painted in the surface's UV layout)",
            ));
        };
        let uv = arg.uv.unwrap_or(0);
        if uv > MAX_UV_SET {
            return Err(CommandError::invalid_with(
                &format!("{field}.uv"),
                format!("must be in 0..={MAX_UV_SET}, got {uv}"),
                format!("0..={MAX_UV_SET}"),
                "0 is the surface's first UV set (uv0)",
            ));
        }
        let Some(bytes) = img.image.data.as_deref() else {
            return Err(CommandError::invalid_with(
                &format!("{field}.image"),
                format!("{} is an external URI; groom maps need the image's bytes", arg.image),
                "an image loaded with data or path",
                "load it with load_image data (base64) or path",
            ));
        };
        let is_png = crate::io::image::sniff(bytes).is_some_and(|h| h.format == crate::io::image::ImageFormat::Png);
        if !is_png {
            return Err(CommandError::invalid_with(
                &format!("{field}.image"),
                format!("{} is {}; groom maps read PNG only", arg.image, img.image.mime_type),
                "a PNG image",
                "save the map as PNG (8 or 16 bit, not interlaced)",
            ));
        }
        if img.width as u64 * img.height as u64 > MAX_MAP_TEXELS {
            return Err(CommandError::invalid_with(
                &format!("{field}.image"),
                format!("{} is {} x {}, over the {MAX_MAP_TEXELS} texels a groom map may have", arg.image, img.width, img.height),
                "at most 4096 x 4096 texels",
                "scale the map down; groom maps need little detail",
            ));
        }
        let raster = self.decode_map(field, &arg.image, bytes)?;
        let channel = match arg.channel {
            Some(ChannelArg::R) => Channel::R,
            Some(ChannelArg::G) => Channel::G,
            Some(ChannelArg::B) => Channel::B,
            Some(ChannelArg::A) => Channel::A,
            Some(ChannelArg::Luma) | None => Channel::Luma,
        };
        let o = &self.objects[surf];
        let layer = crate::attr::uv_name(uv as usize);
        RootTexture::new(&o.mesh, &layer, std::sync::Arc::new(raster), channel, arg.invert.unwrap_or(false)).map_err(|e| match e {
            crate::strands::texmap::TextureMapError::NoUvLayer(_) => CommandError::invalid_with(
                &format!("{field}.uv"),
                format!("{} has no UV layer {layer}", o.name),
                "a UV set the surface has",
                "unwrap the surface first (uv_unwrap), or give the uv set the map was painted in",
            ),
            e => CommandError::invalid(&format!("{field}.image"), e.to_string()),
        })
    }

    #[cfg(feature = "png")]
    fn decode_map(&self, field: &str, name: &str, bytes: &[u8]) -> Result<crate::io::image::Raster, CommandError> {
        // The limit is checked against the file's own IHDR before any
        // image data is inflated (load_image's size is only the header).
        crate::io::png::decode_with_limit(bytes, MAX_MAP_TEXELS).map_err(|e| {
            CommandError::invalid_with(
                &format!("{field}.image"),
                format!("{name}: {e}"),
                "a valid PNG",
                "re-save the map as a plain (non-interlaced) PNG",
            )
        })
    }

    #[cfg(not(feature = "png"))]
    fn decode_map(&self, field: &str, _name: &str, _bytes: &[u8]) -> Result<crate::io::image::Raster, CommandError> {
        let _ = field;
        Err(CommandError::unsupported("texture groom maps", "png"))
    }
}
