//! Texture groom maps: an image sampled at each strand root's UV (the
//! surface's face-corner UV layer blended by the root's barycentric
//! weights), like a texture plugged into a Blender hair node group's
//! density, length or selection input.
//!
//! A [`RootTexture`] gives one value per root (a channel or the luma of
//! the image, optionally inverted) for masks, density (seeded rejection in
//! [`super::DistributeOptions::density_texture`]) and length maps; a flow
//! texture ([`RootTexture::flow_direction`]) gives a direction on the
//! surface per root for combing.
//!
//! Sampling is bilinear and repeats outside 0..1. Every value depends only
//! on the root, never on the evaluation order, so results are the same on
//! any thread count.

use super::SurfaceRoot;
use crate::io::image::Raster;
use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;
use std::sync::Arc;

/// Which value of the image a map reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channel {
    /// Red.
    R,
    /// Green.
    G,
    /// Blue.
    B,
    /// Alpha (an image without alpha reads its last channel).
    A,
    /// Rec. 709 luma of the colour channels (grey images: the grey value).
    #[default]
    Luma,
}

/// An image sampled at strand roots through a UV layer of the surface.
#[derive(Clone, Debug, PartialEq)]
pub struct RootTexture {
    /// The image.
    pub image: Arc<Raster>,
    /// The value read.
    pub channel: Channel,
    /// Use `1 - value`.
    pub invert: bool,
    /// Corners of each face slot: `corners[face_start[f]..face_start[f + 1]]`
    /// as `(vertex, uv)`.
    face_start: Arc<[u32]>,
    corners: Arc<[(u32, [f32; 2])]>,
}

/// Why a texture map can't be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextureMapError {
    /// The mesh has no face-corner Vec2 layer of that name.
    NoUvLayer(String),
    /// The image has no texels.
    EmptyImage,
}

impl std::fmt::Display for TextureMapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TextureMapError::NoUvLayer(n) => write!(f, "the surface has no UV layer {n}"),
            TextureMapError::EmptyImage => write!(f, "the image has no texels"),
        }
    }
}

impl std::error::Error for TextureMapError {}

impl RootTexture {
    /// A map of `image` on `mesh` through its face-corner UV layer `uv`
    /// (`uv0`, `uv1`, ...).
    pub fn new(
        mesh: &Mesh,
        uv: &str,
        image: Arc<Raster>,
        channel: Channel,
        invert: bool,
    ) -> Result<RootTexture, TextureMapError> {
        use crate::attr::AttrDomain;
        if image.width == 0
            || image.height == 0
            || image.channels == 0
            || image.data.len() != image.width as usize * image.height as usize * image.channels as usize
        {
            return Err(TextureMapError::EmptyImage);
        }
        let layer = mesh
            .attr(AttrDomain::Corner, uv)
            .and_then(|a| a.as_vec2())
            .filter(|l| l.len() >= mesh.halfedge_slots())
            .ok_or_else(|| TextureMapError::NoUvLayer(uv.to_string()))?;
        let mut face_start = Vec::with_capacity(mesh.face_slots() + 1);
        let mut corners = Vec::with_capacity(mesh.num_halfedges() / 2 + 8);
        for f in 0..mesh.face_slots() {
            face_start.push(corners.len() as u32);
            let f = crate::FaceId::new(f as u32);
            if mesh.is_face_alive(f) {
                for h in mesh.face_halfedges(f) {
                    corners.push((mesh.from_vertex(h).raw(), layer[h.index()]));
                }
            }
        }
        face_start.push(corners.len() as u32);
        Ok(RootTexture {
            image,
            channel,
            invert,
            face_start: face_start.into(),
            corners: corners.into(),
        })
    }

    /// UV of vertex `v` in face `f`.
    fn corner_uv(&self, f: u32, v: u32) -> Option<[f32; 2]> {
        let f = f as usize;
        if f + 1 >= self.face_start.len() {
            return None;
        }
        let (a, b) = (self.face_start[f] as usize, self.face_start[f + 1] as usize);
        self.corners[a..b].iter().find(|c| c.0 == v).map(|c| c.1)
    }

    /// The UVs of a root's triangle corners (`None`: the root's face or
    /// vertices are not on the surface the map was built for).
    fn tri_uvs(&self, r: &SurfaceRoot) -> Option<[[f32; 2]; 3]> {
        let a = self.corner_uv(r.face, r.verts[0])?;
        let b = self.corner_uv(r.face, r.verts[1])?;
        let c = self.corner_uv(r.face, r.verts[2])?;
        Some([a, b, c])
    }

    /// The UV at a root (barycentric blend of its triangle's corner UVs).
    pub fn uv(&self, r: &SurfaceRoot) -> Option<[f32; 2]> {
        let t = self.tri_uvs(r)?;
        let uv: [f32; 2] = std::array::from_fn(|k| (0..3).map(|i| r.bary[i] * t[i][k]).sum());
        uv.iter().all(|x| x.is_finite()).then_some(uv)
    }

    /// The map's value at a root, in `[0, 1]` (0 where the root has no UV).
    pub fn value(&self, r: &SurfaceRoot) -> f32 {
        let Some(uv) = self.uv(r) else {
            return 0.0;
        };
        let v = match self.channel {
            Channel::R => self.image.sample(uv, 0),
            Channel::G => self.image.sample(uv, 1),
            Channel::B => self.image.sample(uv, 2),
            Channel::A => self.image.sample(uv, 3),
            Channel::Luma => self.image.sample_luma(uv),
        };
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        if self.invert {
            1.0 - v
        } else {
            v
        }
    }

    /// The map's value at every root (thread-count independent).
    pub fn values(&self, roots: &[SurfaceRoot]) -> Vec<f32> {
        crate::ops::util::collect(roots.len(), |i| self.value(&roots[i]))
    }

    /// A flow (direction) map's direction at a root, on the surface:
    /// red is the flow along +u (rightward in the image) and green along
    /// -v (upward in the image), each stored as `0.5 + 0.5 x component`
    /// (the usual flow-map encoding: (0.5, 0.5) is no flow; 8-bit
    /// 127 and 128 both count as 0.5), turned into
    /// 3D with the triangle's UV tangent frame (dP/du, dP/dv) at
    /// `positions`. Unit length, or zero where the map has no flow or the
    /// triangle's UVs are degenerate. `channel` and `invert` are ignored.
    pub fn flow_direction(&self, r: &SurfaceRoot, positions: &[Point3]) -> Vec3 {
        let Some(t) = self.tri_uvs(r) else {
            return [0.0; 3];
        };
        if r.verts.iter().any(|&v| v as usize >= positions.len()) {
            return [0.0; 3];
        }
        let uv: [f32; 2] = std::array::from_fn(|k| (0..3).map(|i| r.bary[i] * t[i][k]).sum());
        if !uv.iter().all(|x| x.is_finite()) {
            return [0.0; 3];
        }
        let fu = self.image.sample(uv, 0) * 2.0 - 1.0;
        let fv = -(self.image.sample(uv, 1) * 2.0 - 1.0);
        // 8-bit maps store "no flow" as 127 or 128 (0.5 falls between
        // texel values): within 1.5 steps of 0.5 on both axes is no flow.
        const DEAD: f32 = 1.5 * 2.0 / 255.0;
        if fu.abs() < DEAD && fv.abs() < DEAD {
            return [0.0; 3];
        }
        let [p0, p1, p2] = r.verts.map(|v| positions[v as usize]);
        let (e1, e2) = (sub(p1, p0), sub(p2, p0));
        let (du1, dv1) = (t[1][0] - t[0][0], t[1][1] - t[0][1]);
        let (du2, dv2) = (t[2][0] - t[0][0], t[2][1] - t[0][1]);
        let det = du1 * dv2 - du2 * dv1;
        if !(det.is_finite() && det.abs() > 1e-20) {
            return [0.0; 3];
        }
        let inv = 1.0 / det;
        let dpdu = scale(sub(scale(e1, dv2), scale(e2, dv1)), inv);
        let dpdv = scale(sub(scale(e2, du1), scale(e1, du2)), inv);
        // Directions only: normalise each axis so a stretched UV layout
        // does not bend the flow toward its long axis.
        let d = add(scale(normalize(dpdu), fu), scale(normalize(dpdv), fv));
        // Lay it on the triangle's plane (the axes already lie in it, up to
        // rounding).
        let n = normalize(cross(e1, e2));
        let d = sub(d, scale(n, dot(d, n)));
        let l = length(d);
        if l.is_nan() || l <= 1e-12 {
            return [0.0; 3];
        }
        let d = normalize(d);
        if d.iter().all(|x| x.is_finite()) {
            d
        } else {
            [0.0; 3]
        }
    }
}

/// Seeded keep/drop of a root by a density map: kept with probability
/// equal to the map's value (stream 51 of the strand hash).
#[inline]
pub(crate) fn keep_by_density(seed: u32, i: u64, value: f32) -> bool {
    super::rand01(seed, i, 51) < value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strands::{DistributeOptions, Surface};

    fn raster(w: u32, h: u32, channels: u32, texels: &[u8]) -> Arc<Raster> {
        Arc::new(Raster { width: w, height: h, channels, data: texels.iter().map(|&x| x as f32 / 255.0).collect() })
    }

    #[test]
    fn values_follow_the_uv_layout() {
        // Grid in XY: u = x + 0.5, v = 0.5 - y.
        let m = Mesh::grid(8, 8, 1.0, 1.0);
        let s = Surface::new(&m);
        let roots = s.sample_roots(&DistributeOptions { count: Some(500), seed: 1, ..Default::default() }).unwrap();
        // A horizontal ramp, 256 texels wide: value ~ u.
        let ramp: Vec<u8> = (0..=255).collect();
        let t = RootTexture::new(&m, "uv0", raster(256, 1, 1, &ramp), Channel::Luma, false).unwrap();
        for r in &roots {
            let x = s.point(r)[0];
            let u = x + 0.5;
            if (0.01..0.99).contains(&u) {
                assert!((t.value(r) - u).abs() < 0.01, "u {u}: {}", t.value(r));
            }
        }
        let inv = RootTexture { invert: true, ..t.clone() };
        assert!((inv.value(&roots[0]) + t.value(&roots[0]) - 1.0).abs() < 1e-6);
        // Channels of an RGB image.
        let rgb = raster(1, 1, 3, &[255, 0, 51]);
        for (ch, want) in [(Channel::R, 1.0), (Channel::G, 0.0), (Channel::B, 0.2), (Channel::A, 0.2)] {
            let t = RootTexture::new(&m, "uv0", rgb.clone(), ch, false).unwrap();
            assert!((t.value(&roots[3]) - want).abs() < 1e-6, "{ch:?}");
        }
        assert_eq!(RootTexture::new(&m, "uv1", rgb.clone(), Channel::R, false).unwrap_err(), TextureMapError::NoUvLayer("uv1".into()));
        let empty = Arc::new(Raster { width: 0, height: 0, channels: 1, data: Vec::new() });
        assert_eq!(RootTexture::new(&m, "uv0", empty, Channel::R, false).unwrap_err(), TextureMapError::EmptyImage);
        // A root of another surface reads 0.
        let stray = SurfaceRoot { face: 9999, verts: [0, 1, 2], bary: [1.0, 0.0, 0.0] };
        assert_eq!(t.value(&stray), 0.0);
    }

    #[test]
    fn density_texture_rejects_by_value() {
        let m = Mesh::grid(8, 8, 1.0, 1.0);
        let s = Surface::new(&m);
        // Left half black, right half white (2 texels; edges blend).
        let t = RootTexture::new(&m, "uv0", raster(4, 1, 1, &[0, 0, 255, 255]), Channel::Luma, false).unwrap();
        let o = DistributeOptions { count: Some(4000), seed: 3, density_texture: Some(t.clone()), ..Default::default() };
        let roots = s.sample_roots(&o).unwrap();
        assert!((1800..2200).contains(&roots.len()), "{}", roots.len());
        assert!(roots.iter().all(|r| t.value(r) > 0.0));
        assert_eq!(s.sample_roots(&o).unwrap(), roots);
        // All white keeps every root.
        let white = RootTexture::new(&m, "uv0", raster(1, 1, 1, &[255]), Channel::Luma, false).unwrap();
        let all = s.sample_roots(&DistributeOptions { density_texture: Some(white), ..o.clone() }).unwrap();
        assert_eq!(all.len(), 4000);
    }

    #[test]
    fn flow_directions_follow_the_image_axes() {
        let m = Mesh::grid(4, 4, 2.0, 1.0);
        let s = Surface::new(&m);
        let roots = s.sample_roots(&DistributeOptions { count: Some(50), seed: 2, ..Default::default() }).unwrap();
        let dir = |texel: [u8; 3]| {
            let t = RootTexture::new(&m, "uv0", raster(1, 1, 3, &texel), Channel::Luma, false).unwrap();
            roots.iter().map(|r| t.flow_direction(r, &s.positions)).collect::<Vec<_>>()
        };
        let close = |a: Vec3, b: Vec3| (0..3).all(|k| (a[k] - b[k]).abs() < 0.02);
        // Red: rightward in the image = +u = +x.
        assert!(dir([255, 128, 128]).iter().all(|&d| close(d, [1.0, 0.0, 0.0])));
        // Green: upward in the image = -v = +y (stretched UVs do not tilt it).
        assert!(dir([128, 255, 128]).iter().all(|&d| close(d, [0.0, 1.0, 0.0])));
        assert!(dir([0, 128, 128]).iter().all(|&d| close(d, [-1.0, 0.0, 0.0])));
        // Diagonal: equal parts of both unit axes.
        let h = std::f32::consts::FRAC_1_SQRT_2;
        assert!(dir([255, 0, 0]).iter().all(|&d| close(d, [h, -h, 0.0])));
        // Flat grey: no flow.
        assert!(dir([128, 128, 128]).iter().all(|&d| d == [0.0; 3]));
    }
}
