//! Scatter: transforms for copies placed on a surface.
//!
//! Points come from [`crate::strands::surface::Surface::sample_roots`]:
//! area-weighted (times an optional weight per vertex, constant over each
//! triangle), and with a minimum distance thinned like Poisson-disk
//! sampling. [`scatter`] turns each point into a [`Trs`]: +Y towards the
//! surface normal, a random spin, tilt and scale. Every random number is a
//! hash of the seed and the copy's index, so results never depend on
//! threads. They are the same bits on every platform when the surface
//! carries its own `normal` layer; computed smooth normals (used otherwise)
//! can differ in the last bit between native and wasm32.

use crate::anim::Trs;
use crate::mesh::Mesh;
use crate::strands::surface::{DistributeOptions, Surface};
use crate::strands::{rand01, StrandsError};

/// How copies are placed (where: [`DistributeOptions`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ScatterOptions {
    /// How far each copy's +Y turns from scene up (0) to the surface
    /// normal (1).
    pub align_normal: f32,
    /// Random turn about the copy's own +Y, degrees.
    pub spin_deg: [f32; 2],
    /// Random tilt of +Y away from that, degrees, in a random direction.
    pub tilt_deg: [f32; 2],
    /// Random uniform scale.
    pub scale: [f32; 2],
    /// Moves each copy along its up direction (before the tilt).
    pub offset: f32,
    /// Relative chance of each variant (empty: one variant).
    pub weights: Vec<f32>,
}

impl Default for ScatterOptions {
    fn default() -> Self {
        ScatterOptions {
            align_normal: 1.0,
            spin_deg: [0.0, 360.0],
            tilt_deg: [0.0, 0.0],
            scale: [1.0, 1.0],
            offset: 0.0,
            weights: Vec::new(),
        }
    }
}

/// One scattered copy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScatterPoint {
    /// Transform of the copy.
    pub trs: Trs,
    /// Which variant (index into [`ScatterOptions::weights`]).
    pub variant: u32,
    /// Surface face it stands on.
    pub face: u32,
}

/// Candidates per square of `min_distance` tried when only a distance is
/// given: enough for the kept points to leave no large gaps.
const FILL: f64 = 4.0;

/// The density at which [`scatter`] fills a surface with copies `r` apart.
pub fn fill_density(r: f32) -> f32 {
    (FILL / (r as f64 * r as f64)) as f32
}

type Q = [f64; 4];

fn qmul(a: Q, b: Q) -> Q {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// Half-angle sine and cosine of `deg`.
fn half(deg: f64) -> (f64, f64) {
    let a = deg * (std::f64::consts::PI / 360.0);
    (libm::sin(a), libm::cos(a))
}

/// The shortest rotation from +Y to unit `u`.
fn from_up(u: [f64; 3]) -> Q {
    let w = 1.0 + u[1];
    if w < 1e-9 {
        return [1.0, 0.0, 0.0, 0.0];
    }
    let l = (u[2] * u[2] + u[0] * u[0] + w * w).sqrt();
    [u[2] / l, 0.0, -u[0] / l, w / l]
}

/// Places copies on `surface`.
pub fn scatter(
    surface: &Mesh,
    place: &DistributeOptions,
    o: &ScatterOptions,
) -> Result<Vec<ScatterPoint>, StrandsError> {
    let s = Surface::new(surface);
    let roots = s.sample_roots(place)?;
    let seed = place.seed;
    let total: f64 = o.weights.iter().map(|&w| w.max(0.0) as f64).sum();
    let k = o.align_normal.clamp(0.0, 1.0) as f64;
    Ok(crate::ops::util::collect(roots.len(), |i| {
        let r = &roots[i];
        let rnd = |stream: u32| rand01(seed, i as u64, stream) as f64;
        let range = |v: [f32; 2], stream| v[0] as f64 + (v[1] as f64 - v[0] as f64) * rnd(stream);
        let n = s.normal(r).map(f64::from);
        let mix = [n[0] * k, n[1] * k + (1.0 - k), n[2] * k];
        let l = (mix[0] * mix[0] + mix[1] * mix[1] + mix[2] * mix[2]).sqrt();
        let up = if l > 1e-9 { mix.map(|x| x / l) } else { [0.0, 1.0, 0.0] };
        let mut q = from_up(up);
        if o.tilt_deg != [0.0; 2] {
            let (ds, dc) = half(rnd(23) * 720.0);
            let (ts, tc) = half(range(o.tilt_deg, 22));
            q = qmul(q, [dc * ts, 0.0, ds * ts, tc]);
        }
        let (ys, yc) = half(range(o.spin_deg, 21));
        q = qmul(q, [0.0, ys, 0.0, yc]);
        let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
        let p = s.point(r);
        let mut variant = 0;
        if total > 0.0 {
            let mut x = rnd(25) * total;
            for (v, &w) in o.weights.iter().enumerate() {
                if w > 0.0 {
                    variant = v as u32;
                    x -= w as f64;
                    if x < 0.0 {
                        break;
                    }
                }
            }
        }
        ScatterPoint {
            trs: Trs {
                translation: std::array::from_fn(|a| {
                    (p[a] as f64 + up[a] * o.offset as f64) as f32
                }),
                rotation: q.map(|x| (x / l) as f32),
                scale: [range(o.scale, 24) as f32; 3],
            },
            variant,
            face: r.face,
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::quat_rotate;

    fn plane() -> Mesh {
        Mesh::grid(8, 8, 10.0, 10.0)
    }

    #[test]
    fn counts_spacing_and_ranges() {
        let m = plane();
        let d = DistributeOptions { count: Some(500), seed: 3, ..Default::default() };
        let o = ScatterOptions { scale: [0.5, 2.0], weights: vec![1.0, 0.0, 3.0], ..Default::default() };
        let a = scatter(&m, &d, &o).unwrap();
        assert_eq!(a.len(), 500);
        assert_eq!(a, scatter(&m, &d, &o).unwrap());
        assert_ne!(a, scatter(&m, &DistributeOptions { seed: 4, ..d.clone() }, &o).unwrap());
        assert!(a.iter().all(|p| (0.5..=2.0).contains(&p.trs.scale[0])));
        let two = a.iter().filter(|p| p.variant == 2).count();
        assert!((330..420).contains(&two), "{two}");
        assert!(a.iter().all(|p| p.variant != 1));
        // Poisson: spacing holds and the plane is well filled.
        let r = 0.5;
        let d = DistributeOptions { density: fill_density(r), min_distance: r, ..Default::default() };
        let a = scatter(&m, &d, &o).unwrap();
        for i in 0..a.len() {
            for j in 0..i {
                let (p, q) = (a[i].trs.translation, a[j].trs.translation);
                let d2: f32 = (0..3).map(|k| (p[k] - q[k]).powi(2)).sum();
                assert!(d2 >= r * r * 0.999);
            }
        }
        let per = a.len() as f32 * r * r / 100.0;
        assert!((0.5..1.16).contains(&per), "{per}");
    }

    #[test]
    fn copies_stand_on_the_normal() {
        let m = Mesh::uv_sphere(1.0, 32, 16);
        let d = DistributeOptions { count: Some(200), ..Default::default() };
        for p in scatter(&m, &d, &Default::default()).unwrap() {
            let y = quat_rotate(p.trs.rotation, [0.0, 1.0, 0.0]);
            let n = crate::math::normalize(p.trs.translation);
            assert!(crate::math::dot(y, n) > 0.98);
        }
        let o = ScatterOptions { align_normal: 0.0, tilt_deg: [10.0, 10.0], ..Default::default() };
        for p in scatter(&m, &d, &o).unwrap() {
            let y = quat_rotate(p.trs.rotation, [0.0, 1.0, 0.0]);
            assert!((y[1] - 10f32.to_radians().cos()).abs() < 1e-5);
        }
    }
}
