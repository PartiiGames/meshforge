//! MikkTSpace tangents of a [`BakeSurface`], per triangle corner, the
//! tangent frame glTF (and Blender) use to read tangent-space normal maps.
//!
//! UVs are given to MikkTSpace as `(u, 1 − v)`: `uv0` is in glTF's
//! convention (v down), while the tangent frame of a glTF normal map has
//! its bitangent along the image's up direction (OpenGL / Blender: +Y up),
//! which is `(u, 1 − v)` growing in v. The math backend is `libm`, so the
//! tangents are bit-identical on native and wasm32.

use super::BakeSurface;
use bevy_mikktspace::{generate_tangents, Geometry, Ops, TangentSpace};

/// Portable sqrt/acos for MikkTSpace (determinism across platforms).
pub(crate) struct LibmOps;

impl Ops for LibmOps {
    #[inline]
    fn sqrt(x: f32) -> f32 {
        libm::sqrtf(x)
    }
    #[inline]
    fn acos(x: f32) -> f32 {
        libm::acos(x as f64) as f32
    }
}

struct Geo<'a> {
    s: &'a BakeSurface,
    out: Vec<[f32; 4]>,
}

impl Geometry<LibmOps> for Geo<'_> {
    fn num_faces(&self) -> usize {
        self.s.tris.len()
    }
    fn num_vertices_of_face(&self, _face: usize) -> usize {
        3
    }
    fn position(&self, face: usize, vert: usize) -> [f32; 3] {
        self.s.positions[self.s.tris[face][vert] as usize]
    }
    fn normal(&self, face: usize, vert: usize) -> [f32; 3] {
        self.s.normals[self.s.tris[face][vert] as usize]
    }
    fn tex_coord(&self, face: usize, vert: usize) -> [f32; 2] {
        let uv = self.s.uvs[self.s.tris[face][vert] as usize];
        [uv[0], 1.0 - uv[1]]
    }
    fn set_tangent(&mut self, ts: Option<TangentSpace>, face: usize, vert: usize) {
        self.out[face * 3 + vert] = ts.map_or([1.0, 0.0, 0.0, 1.0], |t| t.tangent_encoded());
    }
}

/// Tangent `[x, y, z, sign]` of every triangle corner (`3 * tris.len()`,
/// corner `k` of triangle `t` at `3t + k`); the bitangent is
/// `sign · cross(normal, tangent)`.
pub(crate) fn corner_tangents(s: &BakeSurface) -> Vec<[f32; 4]> {
    let mut g = Geo {
        s,
        out: vec![[1.0, 0.0, 0.0, 1.0]; s.tris.len() * 3],
    };
    // The error type has no variants.
    let _ = generate_tangents(&mut g);
    g.out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planar_quad_tangent_follows_u_and_image_up() {
        // Quad in z = 0, uv0 = (x, 1 - y): u grows with x, glTF v grows
        // with -y, so the image's up direction is +y.
        let s = BakeSurface {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            tris: vec![[0, 1, 2], [0, 2, 3]],
        };
        for t in corner_tangents(&s) {
            assert!((t[0] - 1.0).abs() < 1e-6 && t[1].abs() < 1e-6 && t[2].abs() < 1e-6, "{t:?}");
            // sign · cross(n, t) = sign · (0, 1, 0) must be +y.
            assert_eq!(t[3], 1.0);
        }
    }
}
