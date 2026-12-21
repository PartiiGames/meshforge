//! Primitive shapes. All are closed or open 2-manifolds with outward CCW
//! faces, Y-up (except the grid, which lies in XY facing +Z), and carry a
//! corner-domain `uv0` layer (glTF convention: v grows downwards).

use crate::attr::{AttrDomain, AttrKind, UV0};
use crate::math::Point3;
use crate::mesh::Mesh;
use std::f32::consts::PI;

/// Assigns per-corner UVs given in input-corner order (valid for clean
/// builder output, where face `f`'s loop starts at its first input corner).
pub(crate) fn assign_uvs(m: &mut Mesh, uvs: &[[f32; 2]]) {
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
    /// Cone along Y, centred on its bounding box: base circle of `radius` at
    /// `y = -height/2`, apex at `y = +height/2`, `segments` (>= 3) side
    /// triangles; `capped` closes the base with an n-gon.
    pub fn cone(radius: f32, height: f32, segments: u32, capped: bool) -> Mesh {
        let seg = segments.max(3);
        let h = height * 0.5;
        let mut p: Vec<Point3> = Vec::with_capacity(seg as usize + 1);
        for s in 0..seg {
            let t = 2.0 * PI * s as f32 / seg as f32;
            p.push([radius * t.sin(), -h, radius * t.cos()]);
        }
        let apex = seg;
        p.push([0.0, h, 0.0]);
        let b = |s: u32| s % seg;
        let u = |s: u32| s as f32 / seg as f32;
        let mut faces: Vec<Vec<u32>> = Vec::new();
        let mut uvs: Vec<[f32; 2]> = Vec::new();
        for s in 0..seg {
            faces.push(vec![b(s), b(s + 1), apex]);
            uvs.extend([
                [u(s), 1.0],
                [u(s + 1), 1.0],
                [(s as f32 + 0.5) / seg as f32, 0.0],
            ]);
        }
        if capped {
            let cap_uv = |s: u32| {
                let a = 2.0 * PI * s as f32 / seg as f32;
                [0.5 + 0.5 * a.sin(), 0.5 + 0.5 * a.cos()]
            };
            faces.push((0..seg).rev().map(b).collect());
            uvs.extend((0..seg).rev().map(cap_uv));
        }
        let mut m = Mesh::from_polygons(&p, &faces).expect("valid cone");
        assign_uvs(&mut m, &uvs);
        m
    }

    /// Torus around the Y axis: ring `radius` (centre of the tube) and tube
    /// `minor_radius` (< `radius`), `segments` (>= 3) around Y and `rings`
    /// (>= 3) around the tube. All quads.
    pub fn torus(radius: f32, minor_radius: f32, segments: u32, rings: u32) -> Mesh {
        let (seg, rings) = (segments.max(3), rings.max(3));
        let mut p: Vec<Point3> = Vec::with_capacity((seg * rings) as usize);
        for i in 0..seg {
            let a = 2.0 * PI * i as f32 / seg as f32;
            for j in 0..rings {
                let b = 2.0 * PI * j as f32 / rings as f32;
                let r = radius + minor_radius * b.cos();
                p.push([r * a.sin(), minor_radius * b.sin(), r * a.cos()]);
            }
        }
        let id = |i: u32, j: u32| (i % seg) * rings + (j % rings);
        let mut faces: Vec<[u32; 4]> = Vec::with_capacity((seg * rings) as usize);
        let mut uvs: Vec<[f32; 2]> = Vec::with_capacity((seg * rings * 4) as usize);
        let uv = |i: u32, j: u32| [i as f32 / seg as f32, 1.0 - j as f32 / rings as f32];
        for i in 0..seg {
            for j in 0..rings {
                faces.push([id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1)]);
                uvs.extend([uv(i, j), uv(i + 1, j), uv(i + 1, j + 1), uv(i, j + 1)]);
            }
        }
        let mut m = Mesh::from_polygons(&p, &faces).expect("valid torus");
        assign_uvs(&mut m, &uvs);
        m
    }

    /// Capsule along Y: a cylinder of `radius` with hemispherical ends,
    /// `height` from tip to tip (>= 2 x `radius`; equal gives a sphere),
    /// `segments` (>= 3) around and `rings` (>= 1) per hemisphere. Poles are
    /// triangle fans, the rest quads.
    pub fn capsule(radius: f32, height: f32, segments: u32, rings: u32) -> Mesh {
        let (seg, rings) = (segments.max(3), rings.max(1));
        let hc = (height * 0.5 - radius).max(0.0);
        // Latitude rings from top to bottom: (y, ring radius).
        let mut lat: Vec<(f32, f32)> = Vec::new();
        for k in 1..=rings {
            let phi = 0.5 * PI * k as f32 / rings as f32;
            lat.push((hc + radius * phi.cos(), radius * phi.sin()));
        }
        if hc > 0.0 {
            lat.push((-hc, radius));
        }
        for k in (1..rings).rev() {
            let phi = 0.5 * PI * k as f32 / rings as f32;
            lat.push((-hc - radius * phi.cos(), radius * phi.sin()));
        }
        let nl = lat.len() as u32;
        let mut p: Vec<Point3> = vec![[0.0, hc + radius, 0.0]];
        for &(y, rr) in &lat {
            for s in 0..seg {
                let t = 2.0 * PI * s as f32 / seg as f32;
                p.push([rr * t.sin(), y, rr * t.cos()]);
            }
        }
        let bottom = p.len() as u32;
        p.push([0.0, -hc - radius, 0.0]);
        let ring = |r: u32, s: u32| 1 + r * seg + (s % seg);
        let u = |s: u32| s as f32 / seg as f32;
        let v = |r: u32| r as f32 / (nl + 1) as f32;
        let mut faces: Vec<Vec<u32>> = Vec::new();
        let mut uvs: Vec<[f32; 2]> = Vec::new();
        for s in 0..seg {
            faces.push(vec![0, ring(0, s), ring(0, s + 1)]);
            uvs.extend([
                [(s as f32 + 0.5) / seg as f32, 0.0],
                [u(s), v(1)],
                [u(s + 1), v(1)],
            ]);
        }
        for r in 0..nl - 1 {
            for s in 0..seg {
                faces.push(vec![
                    ring(r, s),
                    ring(r + 1, s),
                    ring(r + 1, s + 1),
                    ring(r, s + 1),
                ]);
                uvs.extend([
                    [u(s), v(r + 1)],
                    [u(s), v(r + 2)],
                    [u(s + 1), v(r + 2)],
                    [u(s + 1), v(r + 1)],
                ]);
            }
        }
        let l = nl - 1;
        for s in 0..seg {
            faces.push(vec![ring(l, s), bottom, ring(l, s + 1)]);
            uvs.extend([
                [u(s), v(nl)],
                [(s as f32 + 0.5) / seg as f32, 1.0],
                [u(s + 1), v(nl)],
            ]);
        }
        let mut m = Mesh::from_polygons(&p, &faces).expect("valid capsule");
        assign_uvs(&mut m, &uvs);
        m
    }

    /// Ico sphere of `radius`, Y-up: a regular icosahedron (vertices at the
    /// poles, rings at heights +-1/sqrt(5)) whose triangles are split into
    /// four `subdivisions - 1` times, new vertices pushed onto the sphere
    /// (Blender's Ico Sphere: `subdivisions` 1 is the icosahedron).
    /// `20 * 4^(subdivisions - 1)` triangles; `subdivisions` is clamped to
    /// 1..=10. Positions are computed in f64 with `sqrt` only, so they are
    /// the same bits on every target. UVs: spherical (longitude, latitude),
    /// with faces across the seam unwrapped and pole corners at their face's
    /// mean longitude.
    pub fn ico_sphere(radius: f32, subdivisions: u32) -> Mesh {
        let s = subdivisions.clamp(1, 10);
        let h = 1.0 / 5f64.sqrt();
        let rr = 2.0 * h;
        // Azimuths of the rings as unit (cos, sin) pairs: the upper ring at
        // 0, 72, ... degrees, the lower ring halfway between, from exact
        // values (cos 72 = (sqrt5 - 1) / 4, cos 36 = (sqrt5 + 1) / 4).
        let s5 = 5f64.sqrt();
        let (c36, c72) = ((s5 + 1.0) / 4.0, (s5 - 1.0) / 4.0);
        let (s36, s72) = ((1.0 - c36 * c36).sqrt(), (1.0 - c72 * c72).sqrt());
        let up = [(1.0, 0.0), (c72, s72), (-c36, s36), (-c36, -s36), (c72, -s72)];
        let lo = [(c36, s36), (-c72, s72), (-1.0, 0.0), (-c72, -s72), (c36, -s36)];
        // Z-up (Blender's frame) to Y-up: (x, y, z) -> (x, z, -y).
        let yup = |x: f64, y: f64, z: f64| [x, z, -y];
        let mut p: Vec<[f64; 3]> = vec![yup(0.0, 0.0, 1.0)];
        p.extend(up.iter().map(|&(c, sn)| yup(rr * c, rr * sn, h)));
        p.extend(lo.iter().map(|&(c, sn)| yup(rr * c, rr * sn, -h)));
        p.push(yup(0.0, 0.0, -1.0));
        let (u, l) = (|k: usize| 1 + (k % 5) as u32, |k: usize| 6 + (k % 5) as u32);
        let mut tris: Vec<[u32; 3]> = Vec::with_capacity(20 << (2 * (s - 1)));
        for k in 0..5 {
            tris.push([0, u(k), u(k + 1)]);
            tris.push([u(k), l(k), u(k + 1)]);
            tris.push([l(k), l(k + 1), u(k + 1)]);
            tris.push([11, l(k + 1), l(k)]);
        }
        let dot3 = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let sub3 = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let cross3 = |a: [f64; 3], b: [f64; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        // Outward winding (each triangle's normal along its centroid).
        for t in &mut tris {
            let (a, b, c) = (p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]);
            let n = cross3(sub3(b, a), sub3(c, a));
            let m = [a[0] + b[0] + c[0], a[1] + b[1] + c[1], a[2] + b[2] + c[2]];
            if dot3(n, m) < 0.0 {
                t.swap(1, 2);
            }
        }
        for _ in 1..s {
            let mut mid: std::collections::HashMap<(u32, u32), u32> =
                std::collections::HashMap::with_capacity(tris.len() * 3 / 2);
            let mut next = Vec::with_capacity(tris.len() * 4);
            let mut midpoint = |a: u32, b: u32, p: &mut Vec<[f64; 3]>| -> u32 {
                let key = (a.min(b), a.max(b));
                *mid.entry(key).or_insert_with(|| {
                    let (x, y) = (p[key.0 as usize], p[key.1 as usize]);
                    let m = [x[0] + y[0], x[1] + y[1], x[2] + y[2]];
                    let n = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
                    p.push([m[0] / n, m[1] / n, m[2] / n]);
                    (p.len() - 1) as u32
                })
            };
            for &[a, b, c] in &tris {
                let ab = midpoint(a, b, &mut p);
                let bc = midpoint(b, c, &mut p);
                let ca = midpoint(c, a, &mut p);
                next.extend([[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]]);
            }
            tris = next;
        }
        let r = radius as f64;
        let pos: Vec<Point3> = p
            .iter()
            .map(|q| [(q[0] * r) as f32, (q[1] * r) as f32, (q[2] * r) as f32])
            .collect();
        let mut m = Mesh::from_polygons(&pos, &tris).expect("valid ico sphere");
        let tau = 2.0 * std::f64::consts::PI;
        let lon = |q: [f64; 3]| 0.5 + libm::atan2(q[0], q[2]) / tau;
        let lat = |q: [f64; 3]| 0.5 - libm::asin(q[1].clamp(-1.0, 1.0)) / std::f64::consts::PI;
        let pole = |q: [f64; 3]| q[0] == 0.0 && q[2] == 0.0;
        let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(tris.len() * 3);
        for t in &tris {
            let q = t.map(|i| p[i as usize]);
            let mut us = q.map(lon);
            let free: Vec<f64> = (0..3).filter(|&k| !pole(q[k])).map(|k| us[k]).collect();
            let (lo_u, hi_u) = free
                .iter()
                .fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)));
            if hi_u - lo_u > 0.5 {
                for k in 0..3 {
                    if !pole(q[k]) && us[k] < 0.5 {
                        us[k] += 1.0;
                    }
                }
            }
            let fu: Vec<f64> = (0..3).filter(|&k| !pole(q[k])).map(|k| us[k]).collect();
            let mean = fu.iter().sum::<f64>() / fu.len().max(1) as f64;
            for k in 0..3 {
                let uu = if pole(q[k]) { mean } else { us[k] };
                uvs.push([uu as f32, lat(q[k]) as f32]);
            }
        }
        assign_uvs(&mut m, &uvs);
        m
    }

    /// Filled circle of `radius` in the XZ plane facing +Y, `vertices`
    /// (>= 3) on the rim starting at +Z (like the cylinder's caps), filled
    /// with one n-gon or, with `triangle_fan`, a centre vertex and a fan of
    /// triangles (Blender's Circle with fill NGON / TRIFAN; a mesh here
    /// always has faces, so there is no unfilled wire circle). Rim
    /// positions use libm, so they are the same bits on every target. UVs:
    /// the rim on a circle in the unit square.
    pub fn circle(radius: f32, vertices: u32, triangle_fan: bool) -> Mesh {
        let n = vertices.max(3);
        let tau = 2.0 * std::f64::consts::PI;
        let mut pos: Vec<Point3> = (0..n)
            .map(|i| {
                let t = tau * i as f64 / n as f64;
                let r = radius as f64;
                [(r * libm::sin(t)) as f32, 0.0, (r * libm::cos(t)) as f32]
            })
            .collect();
        let rim_uv = |i: u32| {
            let t = tau * i as f64 / n as f64;
            [(0.5 + 0.5 * libm::sin(t)) as f32, (0.5 + 0.5 * libm::cos(t)) as f32]
        };
        let (mut m, uvs) = if triangle_fan {
            pos.push([0.0; 3]);
            let tris: Vec<[u32; 3]> = (0..n).map(|i| [n, i, (i + 1) % n]).collect();
            let uvs: Vec<[f32; 2]> = (0..n)
                .flat_map(|i| [[0.5, 0.5], rim_uv(i), rim_uv((i + 1) % n)])
                .collect();
            (Mesh::from_polygons(&pos, &tris).expect("valid fan"), uvs)
        } else {
            let face: Vec<u32> = (0..n).collect();
            let uvs: Vec<[f32; 2]> = (0..n).map(rim_uv).collect();
            (Mesh::from_polygons(&pos, &[face]).expect("valid circle"), uvs)
        };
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
            (Mesh::cone(1.0, 2.0, 8, true), 2, 0),
            (Mesh::cone(1.0, 2.0, 8, false), 1, 1),
            (Mesh::torus(1.0, 0.25, 12, 8), 0, 0),
            (Mesh::capsule(0.5, 2.0, 12, 4), 2, 0),
            (Mesh::capsule(0.5, 1.0, 12, 4), 2, 0),
        ] {
            m.validate().unwrap();
            assert_eq!(m.euler_characteristic(), chi);
            assert_eq!(m.boundary_loops().len(), loops);
            assert!(m.attr(AttrDomain::Corner, UV0).is_some());
        }
        outward(&Mesh::cube(1.0));
        outward(&Mesh::uv_sphere(1.0, 16, 8));
        outward(&Mesh::cylinder(1.0, 2.0, 12, true));
        outward(&Mesh::cone(1.0, 2.0, 12, true));
        outward(&Mesh::capsule(0.5, 2.0, 12, 3));
        // Torus: outward = away from the tube centre line.
        let t = Mesh::torus(1.0, 0.25, 16, 8);
        for f in t.faces() {
            let c = t.face_centroid(f);
            let r = (c[0] * c[0] + c[2] * c[2]).sqrt();
            let tube = [c[0] / r, 0.0, c[2] / r];
            assert!(dot(t.face_normal(f), sub(c, tube)) > 0.0);
        }
        assert_eq!(Mesh::cone(1.0, 1.0, 8, true).num_faces(), 9);
        assert_eq!(Mesh::torus(1.0, 0.2, 8, 6).num_faces(), 48);
        assert_eq!(Mesh::capsule(0.5, 2.0, 8, 3).num_faces(), 8 * 7);
        assert_eq!(Mesh::capsule(0.5, 1.0, 8, 3).num_faces(), 8 * 6);
        let b = Mesh::capsule(0.5, 2.0, 8, 3).bounding_box().unwrap();
        assert!((b.max[1] - 1.0).abs() < 1e-6 && (b.min[1] + 1.0).abs() < 1e-6);
        let g = Mesh::grid(4, 3, 2.0, 1.0);
        assert_eq!((g.num_vertices(), g.num_faces()), (20, 12));
        assert!(g.faces().all(|f| g.face_normal(f)[2] > 0.99));
    }

    #[test]
    fn ico_sphere_counts_and_shape() {
        for (s, v, f) in [(1u32, 12usize, 20usize), (2, 42, 80), (3, 162, 320), (5, 2562, 5120)] {
            let m = Mesh::ico_sphere(2.0, s);
            m.validate().unwrap();
            assert_eq!((m.num_vertices(), m.num_faces()), (v, f), "subdivisions {s}");
            assert!(m.boundary_loops().is_empty());
            assert_eq!(m.euler_characteristic(), 2);
            for v in m.vertices() {
                let p = m.position(v);
                let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
                assert!((r - 2.0).abs() < 1e-5);
            }
            for f in m.faces() {
                let c = m.face_centroid(f);
                let n = m.face_normal(f);
                assert!(c[0] * n[0] + c[1] * n[1] + c[2] * n[2] > 0.0, "outward");
            }
            assert!(m.attr(AttrDomain::Corner, UV0).is_some());
        }
        // Poles on Y; one upper-ring vertex on +X (Blender's ico sphere,
        // Z-up, has it on +X too).
        let m = Mesh::ico_sphere(1.0, 1);
        assert_eq!(m.position(crate::VertId(0)), [0.0, 1.0, 0.0]);
        assert_eq!(m.position(crate::VertId(11)), [0.0, -1.0, 0.0]);
        let p = m.position(crate::VertId(1));
        assert!((p[0] - 0.894_427_2).abs() < 1e-6 && (p[1] - 0.447_213_6).abs() < 1e-6 && p[2] == 0.0);
        assert_eq!(Mesh::ico_sphere(1.0, 0).num_faces(), 20);
        assert_eq!(Mesh::ico_sphere(1.0, 3), Mesh::ico_sphere(1.0, 3));
    }

    #[test]
    fn circle_fills() {
        let m = Mesh::circle(1.0, 32, false);
        m.validate().unwrap();
        assert_eq!((m.num_vertices(), m.num_faces()), (32, 1));
        assert!(m.face_normal(crate::FaceId(0))[1] > 0.99);
        let f = Mesh::circle(1.0, 32, true);
        f.validate().unwrap();
        assert_eq!((f.num_vertices(), f.num_faces()), (33, 32));
        for x in f.faces() {
            assert!(f.face_normal(x)[1] > 0.99);
        }
        let area: f32 = f.faces().map(|x| f.face_area(x)).sum();
        let a1: f32 = m.face_area(crate::FaceId(0));
        assert!((area - a1).abs() < 1e-4, "{area} {a1}");
        assert_eq!(m.position(crate::VertId(0)), [0.0, 0.0, 1.0]);
        assert_eq!(Mesh::circle(1.0, 1, false).num_vertices(), 3);
        assert_eq!(m.boundary_loops().len(), 1);
    }
}
