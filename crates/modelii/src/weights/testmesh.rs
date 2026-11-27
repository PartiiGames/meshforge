//! Small generated meshes for the weights unit tests.

use crate::math::Point3;
use std::collections::HashMap;

pub type Tris = Vec<[u32; 3]>;

/// Deterministic xorshift in [0, 1).
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Unit icosphere with `subdiv` midpoint subdivisions (outward CCW).
pub fn icosphere(subdiv: u32) -> (Vec<Point3>, Tris) {
    let t = (1.0 + 5f64.sqrt()) / 2.0;
    let mut p: Vec<[f64; 3]> = vec![
        [-1.0, t, 0.0],
        [1.0, t, 0.0],
        [-1.0, -t, 0.0],
        [1.0, -t, 0.0],
        [0.0, -1.0, t],
        [0.0, 1.0, t],
        [0.0, -1.0, -t],
        [0.0, 1.0, -t],
        [t, 0.0, -1.0],
        [t, 0.0, 1.0],
        [-t, 0.0, -1.0],
        [-t, 0.0, 1.0],
    ];
    let mut f: Tris = vec![
        [0, 11, 5],
        [0, 5, 1],
        [0, 1, 7],
        [0, 7, 10],
        [0, 10, 11],
        [1, 5, 9],
        [5, 11, 4],
        [11, 10, 2],
        [10, 7, 6],
        [7, 1, 8],
        [3, 9, 4],
        [3, 4, 2],
        [3, 2, 6],
        [3, 6, 8],
        [3, 8, 9],
        [4, 9, 5],
        [2, 4, 11],
        [6, 2, 10],
        [8, 6, 7],
        [9, 8, 1],
    ];
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        v.map(|x| x / l)
    };
    for v in &mut p {
        *v = norm(*v);
    }
    for _ in 0..subdiv {
        let mut mid: HashMap<(u32, u32), u32> = HashMap::new();
        let mut nf = Vec::with_capacity(f.len() * 4);
        for t in &f {
            let mut m = [0u32; 3];
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let key = (a.min(b), a.max(b));
                m[k] = *mid.entry(key).or_insert_with(|| {
                    let (pa, pb) = (p[a as usize], p[b as usize]);
                    p.push(norm([pa[0] + pb[0], pa[1] + pb[1], pa[2] + pb[2]]));
                    (p.len() - 1) as u32
                });
            }
            nf.push([t[0], m[0], m[2]]);
            nf.push([t[1], m[1], m[0]]);
            nf.push([t[2], m[2], m[1]]);
            nf.push([m[0], m[1], m[2]]);
        }
        f = nf;
    }
    (p.into_iter().map(|v| v.map(|x| x as f32)).collect(), f)
}

/// Flat `nx × ny` grid on z = 0 over [0, 1]², split along alternating
/// diagonals, with in-plane jitter of `jitter` cell sizes.
pub fn grid(nx: u32, ny: u32, jitter: f64, seed: u64) -> (Vec<Point3>, Tris) {
    let mut rng = Rng(seed.max(1));
    let mut p = Vec::new();
    for y in 0..=ny {
        for x in 0..=nx {
            let interior = x > 0 && y > 0 && x < nx && y < ny;
            let (jx, jy) = if interior {
                ((rng.next() - 0.5) * jitter, (rng.next() - 0.5) * jitter)
            } else {
                (0.0, 0.0)
            };
            p.push([
                ((x as f64 + jx) / nx as f64) as f32,
                ((y as f64 + jy) / ny as f64) as f32,
                0.0,
            ]);
        }
    }
    let id = |x: u32, y: u32| y * (nx + 1) + x;
    let mut f = Vec::new();
    for y in 0..ny {
        for x in 0..nx {
            let (a, b, c, d) = (id(x, y), id(x + 1, y), id(x + 1, y + 1), id(x, y + 1));
            if (x + y) % 2 == 0 {
                f.push([a, b, c]);
                f.push([a, c, d]);
            } else {
                f.push([a, b, d]);
                f.push([b, c, d]);
            }
        }
    }
    (p, f)
}

/// An open tube (radius 1, along z from 0 to 1) with a skirt hanging from its
/// bottom ring, sharing the ring edges: every ring edge has three faces
/// (tube, skirt, and an inner lining), like a garment hem.
pub fn hem(seg: u32) -> (Vec<Point3>, Tris) {
    let mut p = Vec::new();
    let ring = |r: f32, z: f32, p: &mut Vec<Point3>| {
        let base = p.len() as u32;
        for s in 0..seg {
            let a = std::f32::consts::TAU * s as f32 / seg as f32;
            p.push([r * a.cos(), r * a.sin(), z]);
        }
        base
    };
    let r0 = ring(1.0, 0.0, &mut p); // hem ring
    let r1 = ring(1.0, 1.0, &mut p); // tube top
    let r2 = ring(1.4, -0.6, &mut p); // skirt bottom
    let r3 = ring(0.9, -0.3, &mut p); // lining bottom
    let mut f = Vec::new();
    let quad = |f: &mut Tris, a: u32, b: u32, c: u32, d: u32| {
        f.push([a, b, c]);
        f.push([a, c, d]);
    };
    for s in 0..seg {
        let n = (s + 1) % seg;
        quad(&mut f, r0 + s, r0 + n, r1 + n, r1 + s);
        quad(&mut f, r2 + s, r2 + n, r0 + n, r0 + s);
        // Lining with flipped winding on purpose.
        quad(&mut f, r3 + s, r0 + s, r0 + n, r3 + n);
    }
    (p, f)
}

/// Area of a triangle list.
pub fn area(p: &[Point3], f: &[[u32; 3]]) -> f64 {
    f.iter()
        .map(|t| {
            let a = p[t[0] as usize].map(|x| x as f64);
            let b = p[t[1] as usize].map(|x| x as f64);
            let c = p[t[2] as usize].map(|x| x as f64);
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            0.5 * (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt()
        })
        .sum()
}
