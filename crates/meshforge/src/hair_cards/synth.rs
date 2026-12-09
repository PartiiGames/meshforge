//! A seeded test groom: clumped strands on a ball (the parity benchmark's
//! `strands_ball` input; bench-blender/README.md repeats the definition so
//! Blender builds the same strands).
//!
//! Strand `i` of `n` (points `k = 0..p`, `t = k / (p - 1)`):
//! * unit root direction `d_i`: Fibonacci on the sphere,
//!   `y = 1 - 1.2 (i + 0.5) / n`, `r = sqrt(1 - y^2)`, `phi = 2.399963229728653 i`,
//!   `d = (r cos phi, y, r sin phi)`; root `R d` with `R = 0.1`;
//! * guide `g` = the clump guide nearest to the root, where clump guide `j`
//!   of `c` uses the same Fibonacci formula with `n = c` (ties: lowest `j`);
//! * length `L_i = 0.25 (0.8 + 0.2 frac(0.6180339887 i))`;
//! * `shape(d, L, t) = R d + L (0.35 t d + (0, -0.8 t^2, 0))`;
//! * point `= shape(d_g, L_i, t) + (R d_i - R d_g)(1 - 0.75 t) + 0.004 sin(12 t + g) (d_i x (0, 1, 0))`;
//! * radius `[0.00004, 0.00001]`.
//!
//! Computed in f64, stored as f32.

use crate::math::{Point3, Vec3};
use crate::strands::Curves;

fn fib(i: usize, n: usize) -> [f64; 3] {
    let y = 1.0 - 1.2 * (i as f64 + 0.5) / n as f64;
    let r = (1.0 - y * y).max(0.0).sqrt();
    let phi = 2.399963229728653 * i as f64;
    [r * phi.cos(), y, r * phi.sin()]
}

/// `n` strands of `points` points in `clumps` clumps; returns the curves and
/// the root normals.
pub fn clumped_ball(n: usize, points: usize, clumps: usize) -> (Curves, Vec<Vec3>) {
    const R: f64 = 0.1;
    let points = points.max(2);
    let clumps = clumps.max(1);
    let guides: Vec<[f64; 3]> = (0..clumps).map(|j| fib(j, clumps)).collect();
    let mut c = Curves {
        offsets: Vec::with_capacity(n + 1),
        positions: Vec::with_capacity(n * points),
        width: vec![[0.00004, 0.00001]; n],
        ..Default::default()
    };
    c.offsets.push(0);
    let mut normals = Vec::with_capacity(n);
    for i in 0..n {
        let d = fib(i, n);
        let mut g = 0usize;
        let mut best = f64::INFINITY;
        for (j, q) in guides.iter().enumerate() {
            let e = (d[0] - q[0]).powi(2) + (d[1] - q[1]).powi(2) + (d[2] - q[2]).powi(2);
            if e < best {
                best = e;
                g = j;
            }
        }
        let dg = guides[g];
        let l = 0.25 * (0.8 + 0.2 * (0.6180339887 * i as f64).fract());
        // d x (0, 1, 0) = (-d.z, 0, d.x)
        let side = [-d[2], 0.0, d[0]];
        for k in 0..points {
            let t = k as f64 / (points - 1) as f64;
            let w = 0.004 * (12.0 * t + g as f64).sin();
            let mut p: Point3 = [0.0; 3];
            for a in 0..3 {
                let grav = if a == 1 { -0.8 * t * t } else { 0.0 };
                let shape = R * dg[a] + l * (0.35 * t * dg[a] + grav);
                p[a] = (shape + (R * d[a] - R * dg[a]) * (1.0 - 0.75 * t) + w * side[a]) as f32;
            }
            c.positions.push(p);
        }
        c.offsets.push(c.positions.len() as u32);
        normals.push([d[0] as f32, d[1] as f32, d[2] as f32]);
    }
    (c, normals)
}
