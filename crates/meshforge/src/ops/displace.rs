//! Seeded noise displacement (rocks, terrain, foliage clumps).
//!
//! The noise is 3D gradient noise in the style of Perlin's "improved noise"
//! (Perlin 2002: 12 edge gradients, quintic fade), summed over octaves as
//! fractal Brownian motion. Gradient noise of this kind is unencumbered;
//! simplex noise is deliberately not used.
//!
//! **Determinism.** Lattice gradients come from an integer hash of the cell
//! coordinates and the seed (no permutation table, no RNG state), and all
//! arithmetic is `f64` additions, multiplications and `floor`, which IEEE 754
//! defines exactly. There is no `sin`, `exp` or other libm call, and Rust does
//! not fuse multiply-adds on its own, so the same seed gives the same
//! displacement bit-for-bit on every platform, wasm included.

use crate::math::{add, scale, Point3};
use crate::mesh::Mesh;
use crate::VertId;

/// Fractal noise settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoiseParams {
    /// Seed; different seeds give unrelated patterns.
    pub seed: u32,
    /// Peak displacement (world units). Output of [`fbm3`] is in about
    /// `[-1, 1]` and is multiplied by this.
    pub amplitude: f64,
    /// Spatial frequency of the first octave (features per world unit).
    pub frequency: f64,
    /// Octaves (1 = smooth blobs; more = finer detail).
    pub octaves: u32,
    /// Frequency multiplier per octave.
    pub lacunarity: f64,
    /// Amplitude multiplier per octave.
    pub gain: f64,
}

impl Default for NoiseParams {
    fn default() -> Self {
        NoiseParams {
            seed: 0,
            amplitude: 0.1,
            frequency: 1.0,
            octaves: 1,
            lacunarity: 2.0,
            gain: 0.5,
        }
    }
}

#[inline]
fn hash(seed: u32, x: i32, y: i32, z: i32) -> u32 {
    let mut h = seed.wrapping_mul(0x9E37_79B1)
        ^ (x as u32).wrapping_mul(0x85EB_CA77)
        ^ (y as u32).wrapping_mul(0xC2B2_AE3D)
        ^ (z as u32).wrapping_mul(0x27D4_EB2F);
    // murmur3 finaliser.
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    h
}

/// Dot of one of Perlin's 12 edge gradients (picked by `h`) with `(x, y, z)`.
#[inline]
fn grad(h: u32, x: f64, y: f64, z: f64) -> f64 {
    match h % 12 {
        0 => x + y,
        1 => -x + y,
        2 => x - y,
        3 => -x - y,
        4 => x + z,
        5 => -x + z,
        6 => x - z,
        7 => -x - z,
        8 => y + z,
        9 => -y + z,
        10 => y - z,
        _ => -y - z,
    }
}

#[inline]
fn fade(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + t * (b - a)
}

/// Gradient noise at `p`, in about `[-1, 1]`, zero at lattice points.
pub fn noise3(seed: u32, p: [f64; 3]) -> f64 {
    let fx = p[0].floor();
    let fy = p[1].floor();
    let fz = p[2].floor();
    // Wrap far-away coordinates instead of saturating, so huge inputs still vary.
    let (ix, iy, iz) = ((fx as i64) as i32, (fy as i64) as i32, (fz as i64) as i32);
    let (x, y, z) = (p[0] - fx, p[1] - fy, p[2] - fz);
    let (u, v, w) = (fade(x), fade(y), fade(z));
    let g = |dx: i32, dy: i32, dz: i32| {
        let h = hash(
            seed,
            ix.wrapping_add(dx),
            iy.wrapping_add(dy),
            iz.wrapping_add(dz),
        );
        grad(h, x - dx as f64, y - dy as f64, z - dz as f64)
    };
    let x00 = lerp(g(0, 0, 0), g(1, 0, 0), u);
    let x10 = lerp(g(0, 1, 0), g(1, 1, 0), u);
    let x01 = lerp(g(0, 0, 1), g(1, 0, 1), u);
    let x11 = lerp(g(0, 1, 1), g(1, 1, 1), u);
    let y0 = lerp(x00, x10, v);
    let y1 = lerp(x01, x11, v);
    lerp(y0, y1, w)
}

/// Fractal sum of [`noise3`] octaves, normalised by the total octave
/// amplitude so the result stays in about `[-1, 1]`. Octave `k` uses seed
/// `seed + k`.
pub fn fbm3(p: &NoiseParams, x: [f64; 3]) -> f64 {
    let (mut sum, mut norm) = (0.0, 0.0);
    let (mut amp, mut freq) = (1.0, p.frequency);
    for k in 0..p.octaves.max(1) {
        let q = [x[0] * freq, x[1] * freq, x[2] * freq];
        sum += amp * noise3(p.seed.wrapping_add(k), q);
        norm += amp;
        amp *= p.gain;
        freq *= p.lacunarity;
    }
    if norm > 0.0 {
        sum / norm
    } else {
        0.0
    }
}

/// Moves each of `vertices` (all live vertices when `None`) along its vertex
/// normal by `amplitude * fbm3(position)`. Normals and noise are evaluated on
/// the undisplaced mesh. Topology and attributes are untouched. Returns the
/// largest absolute offset applied.
pub fn displace(mesh: &mut Mesh, params: &NoiseParams, vertices: Option<&[VertId]>) -> f64 {
    let normals = mesh.vertex_normals();
    let ids: Vec<u32> = match vertices {
        Some(v) => v.iter().map(|v| v.raw()).collect(),
        None => mesh.vertices().map(|v| v.raw()).collect(),
    };
    let mut max = 0.0f64;
    let offsets: Vec<(u32, Point3)> = ids
        .iter()
        .map(|&v| {
            let p = mesh.pos[v as usize];
            #[allow(clippy::unnecessary_cast)]
            let x = [p[0] as f64, p[1] as f64, p[2] as f64];
            let d = params.amplitude * fbm3(params, x);
            max = max.max(d.abs());
            #[allow(clippy::unnecessary_cast)]
            let off = scale(normals[v as usize], d as crate::Scalar);
            (v, off)
        })
        .collect();
    for (v, off) in offsets {
        let p = &mut mesh.pos[v as usize];
        *p = add(*p, off);
    }
    max
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_bounded_and_seeded() {
        let p = NoiseParams {
            octaves: 3,
            ..Default::default()
        };
        let q = NoiseParams { seed: 7, ..p };
        let mut differ = false;
        for i in 0..2000 {
            let x = [
                i as f64 * 0.137,
                i as f64 * 0.071 - 3.0,
                (i % 17) as f64 * 0.3,
            ];
            let a = fbm3(&p, x);
            assert!(a.abs() <= 1.2, "{a}");
            differ |= (a - fbm3(&q, x)).abs() > 1e-6;
            assert_eq!(a, fbm3(&p, x));
        }
        assert!(differ);
        assert_eq!(noise3(3, [1.0, 2.0, -4.0]), 0.0);
    }

    #[test]
    fn golden_values() {
        // Fixed outputs: any platform or refactor must reproduce these bits.
        let p = NoiseParams {
            seed: 7,
            frequency: 2.0,
            octaves: 3,
            ..Default::default()
        };
        let got: Vec<u64> = [[0.1, 0.2, 0.3], [-1.7, 0.25, 4.5], [10.0, -3.3, 0.01]]
            .iter()
            .map(|&x| fbm3(&p, x).to_bits())
            .collect();
        assert_eq!(got, golden());
    }

    fn golden() -> Vec<u64> {
        GOLDEN.to_vec()
    }

    const GOLDEN: [u64; 3] = [
        4593984091436589490,
        4595651392020155981,
        13806758856233257147,
    ];

    #[test]
    fn displace_moves_along_normals() {
        let mut m = Mesh::uv_sphere(1.0, 16, 8);
        let before = m.positions().to_vec();
        let p = NoiseParams {
            seed: 1,
            amplitude: 0.1,
            frequency: 2.0,
            octaves: 2,
            ..Default::default()
        };
        let max = displace(&mut m, &p, None);
        assert!(max > 0.0 && max <= 0.12);
        for (a, b) in before.iter().zip(m.positions()) {
            let r = crate::math::length(*b);
            assert!((r - crate::math::length(*a)).abs() <= 0.1201);
        }
        m.validate().unwrap();
    }
}
