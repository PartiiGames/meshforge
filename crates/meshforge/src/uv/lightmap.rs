//! Lightmap UVs: a second UV layer (default `uv1`) whose charts never
//! overlap and keep a stated padding in texels at a stated lightmap
//! resolution, so a baker can write each texel once and filtering does not
//! bleed between charts (Blender's Lightmap Pack, as a solver).
//!
//! The charts come from [`super::unwrap`] (automatic low-stretch charts by
//! default; one chart per face as Blender's Lightmap Pack makes them; or
//! only the marked seams), packed with the margin `padding / resolution`.
//! The packer keeps that gap between every pair of charts and to the
//! border on its raster, so the layout has no overlap. When the gap cannot
//! be kept for that many charts it is narrowed and the report (and a
//! warning) give the padding actually kept.

use super::{
    unwrap, ChartMode, Flatten, PackRotation, UnwrapOptions, UnwrapReport, UvError, UvQuality,
};
use crate::handles::EdgeId;
use crate::mesh::Mesh;

/// Where lightmap charts come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LightmapIslands {
    /// Automatic low-stretch charts (fewest seams, best texel use).
    #[default]
    Auto,
    /// One chart per face (Blender's Lightmap Pack): no stretch, many seams.
    Faces,
    /// Only the mesh's marked seams (and boundaries) cut.
    Seams,
}

/// Options for [`lightmap_pack`].
#[derive(Clone, Debug, PartialEq)]
pub struct LightmapOptions {
    /// Corner layer to write (`Vec2`; created or replaced). Default `uv1`.
    pub layer: String,
    /// Lightmap resolution in texels (square), 16 ..= 16384. Default 1024.
    pub resolution: u32,
    /// Gap between charts, and to the border, in texels at `resolution`
    /// (0 ..= 64). Default 2.
    pub padding_px: f32,
    /// Chart source. Default [`LightmapIslands::Auto`].
    pub islands: LightmapIslands,
    /// Speed/quality preset of the auto and seam charts. Default standard.
    pub quality: UvQuality,
}

impl Default for LightmapOptions {
    fn default() -> Self {
        LightmapOptions {
            layer: "uv1".into(),
            resolution: 1024,
            padding_px: 2.0,
            islands: LightmapIslands::Auto,
            quality: UvQuality::Standard,
        }
    }
}

/// What [`lightmap_pack`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightmapReport {
    /// The unwrap's report (charts, seams, pack efficiency, warnings).
    pub unwrap: UnwrapReport,
    /// Padding kept between charts and to the border, in texels at the
    /// requested resolution (less than asked only with a warning).
    pub padding_px: f64,
}

/// Writes non-overlapping lightmap UVs with padding into `opts.layer`. See
/// the module docs. The mesh is unchanged on error; other UV layers are
/// never touched.
pub fn lightmap_pack(mesh: &mut Mesh, opts: &LightmapOptions) -> Result<LightmapReport, UvError> {
    if !(16..=16384).contains(&opts.resolution) {
        return Err(UvError::InvalidOption(
            "resolution must be in 16 ..= 16384".into(),
        ));
    }
    if !(opts.padding_px.is_finite() && (0.0..=64.0).contains(&opts.padding_px)) {
        return Err(UvError::InvalidOption(
            "padding_px must be in 0 ..= 64".into(),
        ));
    }
    let margin = opts.padding_px / opts.resolution as f32;
    if margin > 0.2 {
        return Err(UvError::InvalidOption(format!(
            "padding_px {} at resolution {} is more than 20% of the map; use a higher resolution",
            opts.padding_px, opts.resolution
        )));
    }
    let (charts, seams): (ChartMode, Vec<EdgeId>) = match opts.islands {
        LightmapIslands::Auto => (ChartMode::Auto, Vec::new()),
        LightmapIslands::Seams => (ChartMode::Seams, Vec::new()),
        LightmapIslands::Faces => (
            ChartMode::Seams,
            mesh.edges()
                .filter(|&e| !mesh.is_boundary_edge(e))
                .collect(),
        ),
    };
    let u = UnwrapOptions {
        layer: opts.layer.clone(),
        charts,
        seams,
        flatten: Flatten::Isometric,
        margin,
        rotation: PackRotation::Arbitrary,
        quality: opts.quality,
        // A lightmap layer is generated, never hand-pinned.
        use_pins: false,
        ..Default::default()
    };
    let r = unwrap(mesh, &u)?;
    let padding_px = r.margin * opts.resolution as f64;
    Ok(LightmapReport {
        unwrap: r,
        padding_px,
    })
}
