//! Primitive shapes. All are closed or open 2-manifolds with outward CCW
//! faces, Y-up (except the grid, which lies in XY facing +Z), and carry a
//! corner-domain `uv0` layer (glTF convention: v grows downwards).

use crate::attr::{AttrDomain, AttrKind, UV0};
use crate::math::Point3;
use crate::mesh::Mesh;
use std::f32::consts::PI;

/// Assigns per-corner UVs given in input-corner order (valid for clean
/// builder output, where face `f`'s loop starts at its first input corner).
fn assign_uvs(m: &mut Mesh, uvs: &[[f32; 2]]) {
    let order: Vec<usize> = m
        .faces()
        .flat_map(|f| m.face_halfedges(f).map(|h| h.index()))
        .collect();
    debug_assert_eq!(order.len(), uvs.len());
    let layer = m
        .add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2)
        .as_vec2_mut()
        .expect("vec2");
    for (k, h) in order.into_iter().enumerate() {
        layer[h] = uvs[k];
    }
}

impl Mesh {
    /// Axis-aligned cube of edge length `size` centred at the origin (6 quads).
    pub fn cube(size: f32) -> Mesh {
        let s = size * 0.5;
        let p: Vec<Point3> = (0..8)
            .map(|i| {
                let c = |b: usize| if i & b != 0 { s } else { -s };
                [c(1), c(2), c(4)]
            })
            .collect();
        let faces: [[u32; 4]; 6] = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        let mut m = Mesh::from_polygons(&p, &faces).expect("valid cube");
        let quad = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        let uvs: Vec<[f32; 2]> = (0..6).flat_map(|_| quad).collect();
        assign_uvs(&mut m, &uvs);
        m
    }

    /// Plane in XY facing +Z, `size_x` x `size_y`, centred, with `nx` x `ny`
    /// quads (clamped to >= 1). Faces are row-major from -Y to +Y.
    pub fn grid(nx: u32, ny: u32, size_x: f32, size_y: f32) -> Mesh {
        let (nx, ny) = (nx.max(1), ny.max(1));
        let w = nx + 1;
        let mut p: Vec<Point3> = Vec::with_capacity((w * (ny + 1)) as usize);
        for j in 0..=ny {
            for i in 0..=nx {
                p.push([
                    -0.5 * size_x + size_x * i as f32 / nx as f32,
                    -0.5 * size_y + size_y * j as f32 / ny as f32,
                    0.0,
                ]);
            }
        }
        let mut faces: Vec<[u32; 4]> = Vec::with_capacity((nx * ny) as usize);
        for j in 0..ny {
            for i in 0..nx {
                let a = j * w + i;
                faces.push([a, a + 1, a + 1 + w, a + w]);
            }
        }
        let mut m = Mesh::from_polygons(&p, &faces).expect("valid grid");
        let uv = |v: u32| {
            let (i, j) = (v % w, v / w);
            [i as f32 / nx as f32, 1.0 - j as f32 / ny as f32]
        };
        let uvs: Vec<[f32; 2]> = faces.iter().flat_map(|f| f.map(uv)).collect();
        assign_uvs(&mut m, &uvs);
        m
    }

    /// UV sphere of `radius`, Y-up, with `segments` (>= 3) around and `rings`
    /// (>= 2) from pole to pole. Poles are single vertices with triangle fans.
    pub fn uv_sphere(radius: f32, segments: u32, rings: u32) -> Mesh {
        let (seg, rings) = (segments.max(3), rings.max(2));
        let mut p: Vec<Point3> = vec![[0.0, radius, 0.0]];
        for r in 1..rings {
            let phi = PI * r as f32 / rings as f32;
            let (y, rr) = (radius * phi.cos(), radius * phi.sin());
            for s in 0..seg {
                let t = 2.0 * PI * s as f32 / seg as f32;
                p.push([rr * t.sin(), y, rr * t.cos()]);
            }
        }
        let bottom = p.len() as u32;
        p.push([0.0, -radius, 0.0]);
        let ring = |r: u32, s: u32| 1 + (r - 1) * seg + (s % seg);
        let mut faces: Vec<Vec<u32>> = Vec::new();
        let mut uvs: Vec<[f32; 2]> = Vec::new();
        let u = |s: u32| s as f32 / seg as f32;
        let v = |r: u32| r as f32 / rings as f32;
        for s in 0..seg {
            faces.push(vec![0, ring(1, s), ring(1, s + 1)]);
            uvs.extend([
                [(s as f32 + 0.5) / seg as f32, 0.0],
                [u(s), v(1)],
                [u(s + 1), v(1)],
            ]);
        }
        for r in 1..rings - 1 {
            for s in 0..seg {
                faces.push(vec![
                    ring(r, s),
                    ring(r + 1, s),
                    ring(r + 1, s + 1),
                    ring(r, s + 1),
                ]);
                uvs.extend([
                    [u(s), v(r)],
                    [u(s), v(r + 1)],
                    [u(s + 1), v(r + 1)],
                    [u(s + 1), v(r)],
                ]);
            }
        }
        let l = rings - 1;
        for s in 0..seg {
            faces.push(vec![ring(l, s), bottom, ring(l, s + 1)]);
            uvs.extend([
                [u(s), v(l)],
                [(s as f32 + 0.5) / seg as f32, 1.0],
                [u(s + 1), v(l)],
            ]);
        }
        let mut m = Mesh::from_polygons(&p, &faces).expect("valid sphere");
        assign_uvs(&mut m, &uvs);
        m
    }

    /// Cylinder of `radius` and `height` along Y, centred, with `segments`
    /// (>= 3) side quads; `capped` adds two n-gon caps.
    pub fn cylinder(radius: f32, height: f32, segments: u32, capped: bool) -> Mesh {
        let seg = segments.max(3);
        let h = height * 0.5;
        let mut p: Vec<Point3> = Vec::with_capacity(2 * seg as usize);
        for y in [-h, h] {
            for s in 0..seg {
                let t = 2.0 * PI * s as f32 / seg as f32;
                p.push([radius * t.sin(), y, radius * t.cos()]);
            }
        }
        let b = |s: u32| s % seg;
        let t = |s: u32| seg + s % seg;
        let mut faces: Vec<Vec<u32>> = Vec::new();
        let mut uvs: Vec<[f32; 2]> = Vec::new();
        let u = |s: u32| s as f32 / seg as f32;
        for s in 0..seg {
            faces.push(vec![b(s), b(s + 1), t(s + 1), t(s)]);
            uvs.extend([[u(s), 1.0], [u(s + 1), 1.0], [u(s + 1), 0.0], [u(s), 0.0]]);
        }
        if capped {
            let cap_uv = |s: u32| {
                let a = 2.0 * PI * s as f32 / seg as f32;
                [0.5 + 0.5 * a.sin(), 0.5 + 0.5 * a.cos()]
            };
            faces.push((0..seg).map(t).collect());
            uvs.extend((0..seg).map(cap_uv));
            faces.push((0..seg).rev().map(b).collect());
            uvs.extend((0..seg).rev().map(cap_uv));
        }
        let mut m = Mesh::from_polygons(&p, &faces).expect("valid cylinder");
        assign_uvs(&mut m, &uvs);
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{dot, sub};

    fn outward(m: &Mesh) {
        let c = m.bounding_box().unwrap().center();
        for f in m.faces() {
            assert!(
                dot(m.face_normal(f), sub(m.face_centroid(f), c)) > 0.0,
                "face {f:?} points inward"
            );
        }
    }

    #[test]
    fn primitives_validate() {
        for (m, chi, loops) in [
            (Mesh::cube(1.0), 2, 0),
            (Mesh::uv_sphere(1.0, 16, 8), 2, 0),
            (Mesh::cylinder(1.0, 2.0, 12, true), 2, 0),
            (Mesh::cylinder(1.0, 2.0, 12, false), 0, 2),
            (Mesh::grid(4, 3, 2.0, 1.0), 1, 1),
        ] {
            m.validate().unwrap();
            assert_eq!(m.euler_characteristic(), chi);
            assert_eq!(m.boundary_loops().len(), loops);
            assert!(m.attr(AttrDomain::Corner, UV0).is_some());
        }
        outward(&Mesh::cube(1.0));
        outward(&Mesh::uv_sphere(1.0, 16, 8));
        outward(&Mesh::cylinder(1.0, 2.0, 12, true));
        let g = Mesh::grid(4, 3, 2.0, 1.0);
        assert_eq!((g.num_vertices(), g.num_faces()), (20, 12));
        assert!(g.faces().all(|f| g.face_normal(f)[2] > 0.99));
    }
}
