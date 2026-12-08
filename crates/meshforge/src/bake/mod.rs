//! Texture baking on the CPU into a mesh's UV layout: ambient occlusion,
//! normal and height maps from a detailed source (tangent or object
//! space), curvature and thickness, with edge padding, a PNG encoder and
//! masked image metrics.
//!
//! A bake rasterises the mesh's UV triangles at texel centres
//! ([`raster`]), evaluates each covered texel's surface point and shading
//! normal, and computes the map value there. Ray-traced maps use the
//! crate's BVH and deterministic per-texel quasi-random sampling
//! ([`sample`]), so the image is bit-identical for a given seed whatever the
//! thread count (with the `rayon` feature, bands of rows run in parallel).
//! Texels outside the layout are then filled by [`dilate`] (the margin).
//!
//! | Item | What it does |
//! |---|---|
//! | [`BakeSurface`] | positions, shading normals, UVs, triangles to bake onto |
//! | [`bake_ao`] | ambient occlusion: cosine-weighted rays, distance-limited |
//! | [`bake_normal`] | normal (MikkTSpace tangent or object space) + height, high to low |
//! | [`bake_vertex_curvature`], [`bake_thickness`] | curvature and thickness masks |
//! | [`bake_memory_bytes`] | working memory of a bake, checked against [`MAX_BAKE_MEMORY`] |
//! | [`BakeImage`] | the float map + coverage mask; [`BakeImage::to_png`] |
//! | [`dilate()`] | "extend" margin: ring-by-ring edge padding |
//! | [`psnr_masked`], [`ssim_masked`] | quality against a reference, inside a mask |
//!
//! Image layout: row 0 is the top row; texel `(x, y)` samples UV
//! `((x + 0.5) / w, (y + 0.5) / h)` in glTF's convention (v down), the
//! convention `uv0` uses, so the PNG lines up with the exported model.

mod ao;
pub mod bvh4;
mod curvature;
mod denoise;
mod lightmap;
mod normal;
pub(crate) mod tangent;
pub mod dilate;
pub mod metrics;
pub mod png;
pub(crate) mod raster;
pub(crate) mod sample;

pub use ao::{bake_ao, AoOptions, MAX_DENOISE_PASSES};
pub use lightmap::{bake_lightmaps, bake_lightmaps_each, Light, LightmapBakeOptions, LightmapObject, BYTES_PER_TEXEL_LIGHTMAP_KEPT, MAX_LIGHTS};
pub use curvature::{bake_thickness, bake_vertex_curvature, vertex_mean_curvature, CurvatureMode, ThicknessOptions};
pub use normal::{bake_normal, NormalBake, NormalOptions, NormalSpace};
pub use dilate::{dilate, MASK_BAKED, MASK_EMPTY, MASK_MARGIN};
pub use metrics::{psnr_masked, ssim_masked};
pub use png::{encode_png, png_worst_case_bytes};

use crate::attr::{AttrData, AttrDomain, NORMAL};
use crate::math::{Point3, Vec3};
use crate::mesh::flatten::flatten;
use crate::ops::NormalMode;
use crate::Mesh;

/// Largest image side a bake accepts.
pub const MAX_BAKE_SIZE: u32 = 16384;
/// Largest sample count per texel.
pub const MAX_BAKE_SAMPLES: u32 = 65536;
/// Largest margin, texels.
pub const MAX_BAKE_MARGIN: u32 = 1024;

/// Why a bake could not run.
#[derive(Clone, Debug, PartialEq)]
pub enum BakeError {
    /// The mesh has no UV layer of that name (corner domain, 2 floats).
    MissingUv(String),
    /// The mesh has no triangles to bake.
    Empty,
    /// An option is out of range: field name and reason.
    Invalid(&'static str, String),
}

impl std::fmt::Display for BakeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BakeError::MissingUv(n) => write!(f, "the mesh has no corner UV layer \"{n}\""),
            BakeError::Empty => write!(f, "the mesh has no faces to bake"),
            BakeError::Invalid(k, r) => write!(f, "{k}: {r}"),
        }
    }
}

impl std::error::Error for BakeError {}

/// The surface a map is baked onto: a triangle list whose vertices carry a
/// position, a unit shading normal and a UV (vertices are split where
/// UVs or normals differ).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BakeSurface {
    /// Vertex positions.
    pub positions: Vec<Point3>,
    /// Unit shading normals, one per vertex.
    pub normals: Vec<Vec3>,
    /// UVs, one per vertex (glTF convention, v down).
    pub uvs: Vec<[f32; 2]>,
    /// Triangles (counter-clockwise = front).
    pub tris: Vec<[u32; 3]>,
}

impl BakeSurface {
    /// The surface of `mesh` with UV layer `uv_layer` (e.g. `"uv0"`).
    /// `normals`: `None` uses the mesh's own normals (its corner `normal`
    /// layer, else its vertex `normal` layer, else smooth), as an export
    /// would shade it; `Some(mode)` computes them with [`crate::ops::corner_normals`].
    pub fn from_mesh(mesh: &Mesh, uv_layer: &str, normals: Option<NormalMode>) -> Result<Self, BakeError> {
        Self::from_mesh_with_sources(mesh, uv_layer, normals).map(|(s, _)| s)
    }

    /// [`BakeSurface::from_mesh`], plus the mesh vertex slot of every
    /// surface vertex (to carry per-vertex values such as curvature).
    pub fn from_mesh_with_sources(
        mesh: &Mesh,
        uv_layer: &str,
        normals: Option<NormalMode>,
    ) -> Result<(Self, Vec<u32>), BakeError> {
        Self::from_mesh_with_faces(mesh, uv_layer, normals).map(|(s, v, _)| (s, v))
    }

    /// [`BakeSurface::from_mesh_with_sources`], plus the mesh face slot of
    /// every triangle (to carry per-face values such as materials).
    pub fn from_mesh_with_faces(
        mesh: &Mesh,
        uv_layer: &str,
        normals: Option<NormalMode>,
    ) -> Result<(Self, Vec<u32>, Vec<u32>), BakeError> {
        let uv = mesh
            .attr(AttrDomain::Corner, uv_layer)
            .filter(|a| a.as_vec2().is_some())
            .ok_or_else(|| BakeError::MissingUv(uv_layer.to_string()))?;
        let corner_n: Vec<Vec3> = match normals {
            Some(mode) => crate::ops::corner_normals(mesh, mode),
            None => {
                if let Some(cn) = mesh.attr(AttrDomain::Corner, NORMAL).and_then(|a| a.as_vec3()) {
                    cn.to_vec()
                } else if let Some(vn) = mesh.attr(AttrDomain::Vertex, NORMAL).and_then(|a| a.as_vec3()) {
                    (0..mesh.he.len()).map(|h| vn.get(mesh.he[h].from as usize).copied().unwrap_or([0.0; 3])).collect()
                } else {
                    crate::ops::corner_normals(mesh, NormalMode::Smooth)
                }
            }
        };
        let n_attr = AttrData::Vec3(corner_n);
        let flat = flatten(mesh, &[uv, &n_attr]);
        let uvv = uv.as_vec2().expect("checked");
        let cn = n_attr.as_vec3().expect("vec3");
        let mut s = BakeSurface {
            positions: flat.vert_src.iter().map(|&v| mesh.pos[v as usize]).collect(),
            normals: Vec::with_capacity(flat.corner_src.len()),
            uvs: Vec::with_capacity(flat.corner_src.len()),
            tris: flat.tris,
        };
        for &c in &flat.corner_src {
            if c == u32::MAX {
                s.normals.push([0.0; 3]);
                s.uvs.push([f32::NAN; 2]);
            } else {
                s.normals.push(crate::math::normalize(cn[c as usize]));
                s.uvs.push(uvv[c as usize]);
            }
        }
        if s.tris.is_empty() {
            return Err(BakeError::Empty);
        }
        Ok((s, flat.vert_src, flat.tri_face))
    }
}

impl BakeSurface {
    /// Checks lengths, indices and the coordinate limit. `uvs` may be empty
    /// when `need_uv` is false (a surface that is only sampled, never baked into).
    pub fn validate(&self, need_uv: bool) -> Result<(), BakeError> {
        if self.tris.is_empty() {
            return Err(BakeError::Empty);
        }
        let n = self.positions.len();
        if self.normals.len() != n || (self.uvs.len() != n && (need_uv || !self.uvs.is_empty())) {
            return Err(BakeError::Invalid(
                "surface",
                "normals and uvs must have one entry per position".into(),
            ));
        }
        if let Some(t) = self.tris.iter().find(|t| t.iter().any(|&i| i as usize >= n)) {
            return Err(BakeError::Invalid("surface", format!("triangle {t:?} indexes past {n} positions")));
        }
        if !self
            .positions
            .iter()
            .all(|p| p.iter().all(|c| c.is_finite() && c.abs() <= crate::MAX_COORDINATE))
        {
            return Err(BakeError::Invalid(
                "positions",
                format!("every coordinate must be finite and within ±{:e}", crate::MAX_COORDINATE),
            ));
        }
        Ok(())
    }
}

/// A baked map: `channels` floats per texel, row-major, row 0 at the top,
/// plus a coverage mask ([`MASK_EMPTY`], [`MASK_BAKED`], [`MASK_MARGIN`]).
#[derive(Clone, Debug, PartialEq)]
pub struct BakeImage {
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
    /// Floats per texel.
    pub channels: usize,
    /// Texel values.
    pub data: Vec<f32>,
    /// Coverage per texel.
    pub mask: Vec<u8>,
}

impl BakeImage {
    /// Texels whose centre lies in a UV triangle.
    pub fn baked_texels(&self) -> usize {
        self.mask.iter().filter(|&&m| m == MASK_BAKED).count()
    }

    /// Texels filled by the margin.
    pub fn margin_texels(&self) -> usize {
        self.mask.iter().filter(|&&m| m == MASK_MARGIN).count()
    }

    /// PNG bytes (`depth` 8 or 16 bits per channel; empty texels are 0).
    pub fn to_png(&self, depth: u8) -> Result<Vec<u8>, BakeError> {
        encode_png(&self.data, self.width, self.height, self.channels, depth)
    }
}

/// True for a (nearly) unit vector; false for zero or NaN.
#[inline]
pub(crate) fn is_unit(v: Vec3) -> bool {
    crate::math::dot(v, v) > 0.5
}

/// Rows per band (the unit of parallel work and of raster scratch memory).
const BAND: u32 = 8;

/// Rasterises `surface`'s UV layout into a `w × h` image of `channels`
/// floats per texel and calls `f(texel, triangle, (w1, w2), out)` for every
/// covered texel (`texel` = `y · w + x`; `out` = its `channels` floats).
/// `f` returns false to leave the texel unbaked. Bands of rows run in
/// parallel with `rayon`; the result does not depend on it. Returns the
/// data and the coverage mask ([`MASK_BAKED`] where `f` returned true).
pub(crate) fn bake_bands<F>(surface: &BakeSurface, w: u32, h: u32, channels: usize, f: F) -> (Vec<f32>, Vec<u8>)
where
    F: Fn(u64, u32, [f32; 2], &mut [f32]) -> bool + Sync,
{
    bake_bands_batch(surface, w, h, channels, |y0, tri, bary, val, mask| {
        for i in 0..tri.len() {
            if tri[i] == raster::EMPTY {
                continue;
            }
            let texel = y0 as u64 * w as u64 + i as u64;
            if f(texel, tri[i], bary[i], &mut val[i * channels..(i + 1) * channels]) {
                mask[i] = MASK_BAKED;
            } else {
                val[i * channels..(i + 1) * channels].fill(0.0);
            }
        }
    })
}

/// [`bake_bands`] with the whole band at once: `f(y0, tri, bary, val,
/// mask)` gets the band's first row, its texels' triangles
/// ([`raster::EMPTY`] where none) and barycentrics, and fills `val`
/// (`channels` per texel, zeroed) and `mask` ([`MASK_EMPTY`] until set),
/// so a bake can trace a band's rays in packets.
pub(crate) fn bake_bands_batch<F>(surface: &BakeSurface, w: u32, h: u32, channels: usize, f: F) -> (Vec<f32>, Vec<u8>)
where
    F: Fn(u32, &[u32], &[[f32; 2]], &mut [f32], &mut [u8]) + Sync,
{
    let bins = raster::Bins::new(&surface.uvs, &surface.tris, w, h, BAND);
    let band = |b: usize| -> (Vec<f32>, Vec<u8>) {
        let (y0, rows) = bins.band_rows(b);
        let len = (rows * w) as usize;
        let mut tri = vec![raster::EMPTY; len];
        let mut bary = vec![[0.0f32; 2]; len];
        bins.raster_band(b, &surface.uvs, &surface.tris, &mut tri, &mut bary);
        let mut val = vec![0.0f32; len * channels];
        let mut mask = vec![MASK_EMPTY; len];
        f(y0, &tri, &bary, &mut val, &mut mask);
        (val, mask)
    };
    let nb = bins.num_bands();
    #[cfg(feature = "rayon")]
    let parts: Vec<(Vec<f32>, Vec<u8>)> = {
        use rayon::prelude::*;
        (0..nb).into_par_iter().map(band).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let parts: Vec<(Vec<f32>, Vec<u8>)> = (0..nb).map(band).collect();
    let mut data = Vec::with_capacity((w * h) as usize * channels);
    let mut mask = Vec::with_capacity((w * h) as usize);
    for (v, m) in parts {
        data.extend_from_slice(&v);
        mask.extend_from_slice(&m);
    }
    (data, mask)
}

/// Largest working memory a bake may use, bytes: 2 GiB on 64-bit targets,
/// 512 MiB on 32-bit ones (wasm32), checked before any image buffer is
/// allocated.
pub const MAX_BAKE_MEMORY: u64 = if cfg!(target_pointer_width = "32") { 512 << 20 } else { 2 << 30 };

/// Bytes per texel the single-channel bakes (AO, curvature, thickness) hold
/// at their peak: the float value, the mask, the margin's scratch and the
/// PNG's raw rows.
pub const BYTES_PER_TEXEL_1CH: u64 = 16;

/// Bytes per texel the normal bake holds at its peak: 4 floats (normal +
/// height) per texel while baking, then the 3-channel normal and 1-channel
/// height images, their masks and the margin's scratch.
pub const BYTES_PER_TEXEL_NORMAL: u64 = 64;

/// Extra bytes per texel the edge-aware denoise holds: the guide position
/// and normal while baking and as separate buffers (48), then at most 64
/// more: while filtering, the noise level (4) and the filter's two value
/// buffers (2 x 4 per channel, up to 3 channels); for the energy
/// correction, the filtered values (4 per channel) and two blur buffers of
/// the input and filtered values (2 x 8 per channel), 60 at 3 channels.
pub const BYTES_PER_TEXEL_DENOISE: u64 = 112;

/// Bytes per texel a lightmap holds at its peak (objects bake one at a
/// time): 3 floats, the mask, the margin's scratch and the PNG's raw rows.
pub const BYTES_PER_TEXEL_LIGHTMAP: u64 = 40;

/// Working memory of a `width × height` bake at `bytes_per_texel`.
pub fn bake_memory_bytes(width: u32, height: u32, bytes_per_texel: u64) -> u64 {
    width as u64 * height as u64 * bytes_per_texel
}

/// Checks a bake's working memory against [`MAX_BAKE_MEMORY`].
pub(crate) fn check_memory(width: u32, height: u32, bytes_per_texel: u64) -> Result<(), BakeError> {
    let need = bake_memory_bytes(width, height, bytes_per_texel);
    if need > MAX_BAKE_MEMORY {
        return Err(BakeError::Invalid(
            "size",
            format!(
                "a {width} x {height} bake needs about {} MB of memory, above the {} MB limit; bake a smaller size",
                need >> 20,
                MAX_BAKE_MEMORY >> 20
            ),
        ));
    }
    Ok(())
}

/// Checks a bake image size.
pub(crate) fn check_size(width: u32, height: u32) -> Result<(), BakeError> {
    for (k, v) in [("width", width), ("height", height)] {
        if !(1..=MAX_BAKE_SIZE).contains(&v) {
            return Err(BakeError::Invalid(k, format!("must be in 1..={MAX_BAKE_SIZE}, got {v}")));
        }
    }
    Ok(())
}
