//! Texture baking on the CPU: ambient occlusion into a mesh's UV layout
//! (more map types follow), with edge padding and a PNG encoder.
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
//! | [`BakeImage`] | the float map + coverage mask; [`BakeImage::to_png`] |
//! | [`dilate()`] | "extend" margin: ring-by-ring edge padding |
//! | [`psnr_masked`], [`ssim_masked`] | quality against a reference, inside a mask |
//!
//! Image layout: row 0 is the top row; texel `(x, y)` samples UV
//! `((x + 0.5) / w, (y + 0.5) / h)` in glTF's convention (v down), the
//! convention `uv0` uses, so the PNG lines up with the exported model.

mod ao;
pub mod dilate;
pub mod metrics;
pub mod png;
pub(crate) mod raster;
pub(crate) mod sample;

pub use ao::{bake_ao, AoOptions};
pub use dilate::{dilate, MASK_BAKED, MASK_EMPTY, MASK_MARGIN};
pub use metrics::{psnr_masked, ssim_masked};
pub use png::encode_png;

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
        Ok(s)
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
    pub fn to_png(&self, depth: u8) -> Vec<u8> {
        encode_png(&self.data, self.width, self.height, self.channels, depth)
    }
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
