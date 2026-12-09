//! Noise primitives: integer hashing, Perlin gradient noise (Perlin 2002,
//! "Improving Noise", with optional lattice periods so a texture tiles),
//! simplex noise in 2D and 4D (Perlin 2001; layout after Gustavson,
//! "Simplex noise demystified", 2005), Worley cellular noise (Worley 1996,
//! "A Cellular Texture Basis Function") with several distance metrics, and
//! the fractal sums of Musgrave ("Texturing and Modeling: A Procedural
//! Approach", ch. 16: fBm, multifractal, hybrid multifractal, ridged
//! multifractal, heterogeneous terrain).
//!
//! Everything is a pure function of its inputs and a `u32` seed, written
//! with plain IEEE arithmetic (no fused multiply-add) and `libm` for the
//! transcendental calls, so native and wasm32 give the same bits whatever
//! the thread count.

/// 32-bit integer hash (the "lowbias32" mixer by C. Wellons, public domain).
#[inline]
pub fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// Hash of a 2D lattice point and a seed: one mixing round over the
/// coordinates multiplied by large odd constants (distinct points below
/// 2^16 per axis never collide). Callers pass an already mixed seed.
#[inline]
pub fn hash2(x: i32, y: i32, seed: u32) -> u32 {
    hash_u32((x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ seed)
}

/// Uniform float in [0, 1) from a hash.
#[inline]
pub fn unit(h: u32) -> f32 {
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// Wraps lattice coordinate `i` into `0..period` (no wrap when period is
/// 0), without a division when `i` is at most one period out.
#[inline]
fn wrap_fast(i: i32, period: i32) -> i32 {
    if period <= 0 || (0..period).contains(&i) {
        i
    } else if i < 0 && i >= -period {
        i + period
    } else if i >= period && i < 2 * period {
        i - period
    } else {
        i.rem_euclid(period)
    }
}

/// `(wrap_fast(i), wrap_fast(i + 1))` with one division at most.
#[inline]
fn wrap2(i: i32, period: i32) -> (i32, i32) {
    if period > 0 {
        let a = if (0..period).contains(&i) {
            i
        } else {
            i.rem_euclid(period)
        };
        (a, if a + 1 == period { 0 } else { a + 1 })
    } else {
        (i, i.wrapping_add(1))
    }
}

#[inline]
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Gradient dot product for 2D Perlin noise: 8 unit-ish directions.
#[inline]
fn grad2(h: u32, x: f32, y: f32) -> f32 {
    match h & 7 {
        0 => x + y,
        1 => x - y,
        2 => -x + y,
        3 => -x - y,
        4 => x * std::f32::consts::SQRT_2,
        5 => -x * std::f32::consts::SQRT_2,
        6 => y * std::f32::consts::SQRT_2,
        _ => -y * std::f32::consts::SQRT_2,
    }
}

/// 2D Perlin gradient noise, roughly in [-1, 1], 0 at every lattice point.
/// `px`, `py` > 0 make it periodic with that many cells (a tileable texture
/// uses integer cell counts across the tile).
pub fn perlin2(x: f32, y: f32, px: i32, py: i32, seed: u32) -> f32 {
    let fx = x.floor();
    let fy = y.floor();
    let ix = fx as i32;
    let iy = fy as i32;
    let dx = x - fx;
    let dy = y - fy;
    let (x0, x1) = wrap2(ix, px);
    let (y0, y1) = wrap2(iy, py);
    let n00 = grad2(hash2(x0, y0, seed), dx, dy);
    let n10 = grad2(hash2(x1, y0, seed), dx - 1.0, dy);
    let n01 = grad2(hash2(x0, y1, seed), dx, dy - 1.0);
    let n11 = grad2(hash2(x1, y1, seed), dx - 1.0, dy - 1.0);
    let u = fade(dx);
    let v = fade(dy);
    // Max of this sum with these gradients is about 1.0 (sqrt(2)/2 * sqrt 2).
    lerp(lerp(n00, n10, u), lerp(n01, n11, u), v)
}

const F2: f32 = 0.366_025_42; // (sqrt(3) - 1) / 2
const G2: f32 = 0.211_324_87; // (3 - sqrt(3)) / 6

/// 12 gradient directions for 2D simplex noise (edges of a cube, projected).
const GRAD3: [[f32; 2]; 12] = [
    [1.0, 1.0],
    [-1.0, 1.0],
    [1.0, -1.0],
    [-1.0, -1.0],
    [1.0, 0.0],
    [-1.0, 0.0],
    [1.0, 0.0],
    [-1.0, 0.0],
    [0.0, 1.0],
    [0.0, -1.0],
    [0.0, 1.0],
    [0.0, -1.0],
];

/// 2D simplex noise, roughly in [-1, 1] (not periodic).
pub fn simplex2(x: f32, y: f32, seed: u32) -> f32 {
    let s = (x + y) * F2;
    let i = (x + s).floor();
    let j = (y + s).floor();
    let t = (i + j) * G2;
    let x0 = x - (i - t);
    let y0 = y - (j - t);
    let (i1, j1) = if x0 > y0 { (1, 0) } else { (0, 1) };
    let x1 = x0 - i1 as f32 + G2;
    let y1 = y0 - j1 as f32 + G2;
    let x2 = x0 - 1.0 + 2.0 * G2;
    let y2 = y0 - 1.0 + 2.0 * G2;
    let ii = i as i32;
    let jj = j as i32;
    let corner = |dx: f32, dy: f32, ci: i32, cj: i32| -> f32 {
        let t = 0.5 - dx * dx - dy * dy;
        if t <= 0.0 {
            return 0.0;
        }
        let g = GRAD3[(hash2(ci, cj, seed) % 12) as usize];
        let t2 = t * t;
        t2 * t2 * (g[0] * dx + g[1] * dy)
    };
    let n =
        corner(x0, y0, ii, jj) + corner(x1, y1, ii + i1, jj + j1) + corner(x2, y2, ii + 1, jj + 1);
    70.0 * n
}

/// Hash of a 4D lattice point.
#[inline]
fn hash4(x: i32, y: i32, z: i32, w: i32, seed: u32) -> u32 {
    hash_u32(
        (x as u32)
            ^ hash_u32((y as u32) ^ hash_u32((z as u32) ^ hash_u32((w as u32) ^ hash_u32(seed)))),
    )
}

/// 32 gradient directions for 4D simplex noise (edges of a tesseract).
#[inline]
fn grad4(h: u32, x: f32, y: f32, z: f32, w: f32) -> f32 {
    // One axis is zero (bits 3..4), the other three take signs (bits 0..2).
    let h = h & 31;
    let (a, b, c) = match h >> 3 {
        0 => (y, z, w),
        1 => (x, z, w),
        2 => (x, y, w),
        _ => (x, y, z),
    };
    let sa = if h & 4 != 0 { -a } else { a };
    let sb = if h & 2 != 0 { -b } else { b };
    let sc = if h & 1 != 0 { -c } else { c };
    sa + sb + sc
}

/// 4D simplex noise, roughly in [-1, 1]. Used for seamless simplex
/// textures: a tile is mapped onto a torus in 4D.
pub fn simplex4(x: f32, y: f32, z: f32, w: f32, seed: u32) -> f32 {
    const F4: f32 = 0.309_017; // (sqrt(5) - 1) / 4
    const G4: f32 = 0.138_196_6; // (5 - sqrt(5)) / 20
    let s = (x + y + z + w) * F4;
    let i = (x + s).floor();
    let j = (y + s).floor();
    let k = (z + s).floor();
    let l = (w + s).floor();
    let t = (i + j + k + l) * G4;
    let p0 = [x - (i - t), y - (j - t), z - (k - t), w - (l - t)];
    // Rank the coordinates to find the simplex (Gustavson's ranking).
    let mut rank = [0u8; 4];
    for a in 0..4 {
        for b in a + 1..4 {
            if p0[a] > p0[b] {
                rank[a] += 1;
            } else {
                rank[b] += 1;
            }
        }
    }
    let base = [i as i32, j as i32, k as i32, l as i32];
    let mut n = 0.0f32;
    for c in 0..5u8 {
        // Corner c: offsets are 1 where rank >= 4 - c.
        let mut off = [0i32; 4];
        for a in 0..4 {
            off[a] = (c > 0 && rank[a] >= 4 - c) as i32;
        }
        let g = G4 * c as f32;
        let d = [
            p0[0] - off[0] as f32 + g,
            p0[1] - off[1] as f32 + g,
            p0[2] - off[2] as f32 + g,
            p0[3] - off[3] as f32 + g,
        ];
        let tt = 0.6 - d[0] * d[0] - d[1] * d[1] - d[2] * d[2] - d[3] * d[3];
        if tt > 0.0 {
            let h = hash4(
                base[0] + off[0],
                base[1] + off[1],
                base[2] + off[2],
                base[3] + off[3],
                seed,
            );
            let t2 = tt * tt;
            n += t2 * t2 * grad4(h, d[0], d[1], d[2], d[3]);
        }
    }
    27.0 * n
}

/// Distance metric for cellular noise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Metric {
    /// Straight-line distance.
    Euclidean,
    /// Sum of axis distances (diamond cells).
    Manhattan,
    /// Largest axis distance (square cells).
    Chebyshev,
    /// (|dx|^p + |dy|^p)^(1/p).
    Minkowski(f32),
}

impl Metric {
    #[inline]
    fn dist(self, dx: f32, dy: f32) -> f32 {
        match self {
            Metric::Euclidean => (dx * dx + dy * dy).sqrt(),
            Metric::Manhattan => dx.abs() + dy.abs(),
            Metric::Chebyshev => dx.abs().max(dy.abs()),
            Metric::Minkowski(p) => {
                let s = libm::powf(dx.abs(), p) + libm::powf(dy.abs(), p);
                libm::powf(s, 1.0 / p)
            }
        }
    }
}

/// Result of a cellular noise lookup.
#[derive(Clone, Copy, Debug)]
pub struct Cell {
    /// Distance to the nearest feature point.
    pub f1: f32,
    /// Distance to the second nearest feature point.
    pub f2: f32,
    /// Euclidean distance to the nearest cell border (0 without `edge`).
    pub edge: f32,
    /// A uniform random value in [0, 1) for the nearest point's cell.
    pub cell: f32,
}

/// Worley cellular noise in 2D. One jittered feature point per lattice
/// cell (`jitter` 0 = a regular grid, 1 = fully random); `px`, `py` > 0
/// make it periodic. `second` searches 5x5 cells (needed for F2 and the
/// edge distance), otherwise 3x3.
#[allow(clippy::too_many_arguments)]
pub fn worley2(
    x: f32,
    y: f32,
    px: i32,
    py: i32,
    jitter: f32,
    metric: Metric,
    second: bool,
    edge: bool,
    seed: u32,
) -> Cell {
    let fx = x.floor();
    let fy = y.floor();
    let ix = fx as i32;
    let iy = fy as i32;
    let lx = x - fx;
    let ly = y - fy;
    let r = if second || edge { 2 } else { 1 };
    let mut f1 = f32::INFINITY;
    let mut f2 = f32::INFINITY;
    let mut best = (0.0f32, 0.0f32, 0u32);
    let point = |cx: i32, cy: i32| -> (f32, f32, u32) {
        let h = hash2(wrap_fast(ix + cx, px), wrap_fast(iy + cy, py), seed);
        let ox = 0.5 + jitter * (unit(h) - 0.5);
        let oy = 0.5 + jitter * (unit(hash_u32(h ^ 0x68e3_1da4)) - 0.5);
        (cx as f32 + ox - lx, cy as f32 + oy - ly, h)
    };
    let mut pts = [(0.0f32, 0.0f32, 0u32); 25];
    for cy in -r..=r {
        for cx in -r..=r {
            let (dx, dy, h) = point(cx, cy);
            pts[((cy + 2) * 5 + cx + 2) as usize] = (dx, dy, h);
            let d = metric.dist(dx, dy);
            if d < f1 {
                f2 = f1;
                f1 = d;
                best = (dx, dy, h);
            } else if d < f2 {
                f2 = d;
            }
        }
    }
    let mut e = 0.0;
    if edge {
        // Distance to the nearest bisector between the closest point and
        // its neighbours (exact for the Euclidean Voronoi diagram).
        e = f32::INFINITY;
        let (mx, my, mh) = best;
        for &(dx, dy, h) in &pts {
            if h == mh && dx == mx && dy == my {
                continue;
            }
            let ex = dx - mx;
            let ey = dy - my;
            let len2 = ex * ex + ey * ey;
            if len2 < 1e-12 {
                continue;
            }
            let d = ((mx + dx) * 0.5 * ex + (my + dy) * 0.5 * ey) / len2.sqrt();
            e = e.min(d);
        }
        e = e.max(0.0);
    }
    Cell {
        f1,
        f2,
        edge: e,
        cell: unit(hash_u32(best.2 ^ 0x2545_f491)),
    }
}

/// Which fractal sum to use (Musgrave).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fractal {
    /// Fractional Brownian motion: plain sum of octaves.
    Fbm,
    /// Multiplicative cascade.
    Multifractal,
    /// Hybrid multifractal: smooth valleys, rough peaks.
    Hybrid,
    /// Ridged multifractal: sharp ridges.
    Ridged,
    /// Heterogeneous terrain.
    Hetero,
}

/// Fractal parameters. `octaves` may be fractional (the last octave is
/// faded in, so detail changes smoothly).
#[derive(Clone, Copy, Debug)]
pub struct FractalParams {
    /// Kind of sum.
    pub kind: Fractal,
    /// Octaves, 1..=16, fractional allowed.
    pub octaves: f32,
    /// Amplitude multiplier per octave (fBm "roughness"/gain), 0..=1.
    pub gain: f32,
    /// Frequency multiplier per octave (>= 1).
    pub lacunarity: f32,
    /// Offset for the multifractal kinds.
    pub offset: f32,
    /// Ridged/hybrid feedback gain.
    pub ridge_gain: f32,
}

/// Evaluates a fractal sum of `base(x * f, y * f, octave, f)` where `f` is
/// the frequency of the octave. Returns roughly [0, 1] for every kind
/// (fBm and multifractal are normalised by their amplitude sum, the
/// multifractal kinds are scaled to a comparable range).
///
/// `freqs` gives each octave's exact frequency (a tileable texture rounds
/// frequencies to integers so every octave tiles).
pub fn fractal(p: &FractalParams, freqs: &[f32], mut base: impl FnMut(usize, f32) -> f32) -> f32 {
    let full = (p.octaves.floor() as usize).clamp(1, freqs.len());
    let frac = if full < freqs.len() {
        (p.octaves - full as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let n = full + (frac > 0.0) as usize;
    match p.kind {
        Fractal::Fbm => {
            let mut sum = 0.0;
            let mut amp = 1.0;
            let mut norm = 0.0;
            for (o, &f) in freqs.iter().enumerate().take(n) {
                let w = if o == full { frac } else { 1.0 };
                sum += amp * w * base(o, f);
                norm += amp * w;
                amp *= p.gain;
            }
            0.5 + 0.5 * sum / norm.max(1e-6)
        }
        Fractal::Multifractal => {
            let mut v = 1.0f32;
            let mut amp = 1.0;
            for (o, &f) in freqs.iter().enumerate().take(n) {
                let w = if o == full { frac } else { 1.0 };
                let term = amp * base(o, f) + p.offset;
                v *= 1.0 + w * (term - 1.0);
                amp *= p.gain;
            }
            // offset 1 keeps v near 1; map to about [0, 1].
            (v * 0.5).clamp(0.0, 4.0)
        }
        Fractal::Hybrid => {
            let mut amp = 1.0;
            let mut result = (base(0, freqs[0]) + p.offset) * amp;
            let mut weight = result;
            let mut norm = (1.0 + p.offset) * amp;
            amp *= p.gain;
            for (o, &f) in freqs.iter().enumerate().take(n).skip(1) {
                let w = if o == full { frac } else { 1.0 };
                weight = weight.min(1.0);
                let signal = (base(o, f) + p.offset) * amp;
                result += w * weight * signal;
                norm += w * (1.0 + p.offset) * amp;
                weight *= p.ridge_gain * signal;
                amp *= p.gain;
            }
            (result / norm.max(1e-6)).clamp(-1.0, 2.0)
        }
        Fractal::Ridged => {
            let mut amp = 1.0;
            let mut signal = p.offset - base(0, freqs[0]).abs();
            signal *= signal;
            let mut result = signal;
            let mut norm = p.offset * p.offset;
            let mut weight;
            for (o, &f) in freqs.iter().enumerate().take(n).skip(1) {
                let w = if o == full { frac } else { 1.0 };
                weight = (signal * p.ridge_gain).clamp(0.0, 1.0);
                amp *= p.gain;
                signal = p.offset - base(o, f).abs();
                signal = signal * signal * weight;
                result += w * signal * amp;
                norm += w * p.offset * p.offset * amp;
            }
            (result / norm.max(1e-6)).clamp(0.0, 2.0)
        }
        Fractal::Hetero => {
            let mut amp = 1.0;
            let mut result = p.offset + base(0, freqs[0]);
            let mut norm = p.offset + 1.0;
            for (o, &f) in freqs.iter().enumerate().take(n).skip(1) {
                let w = if o == full { frac } else { 1.0 };
                amp *= p.gain;
                let inc = (base(o, f) + p.offset) * amp * result;
                result += w * inc;
                norm += w * (1.0 + p.offset) * amp * norm;
            }
            (result / norm.max(1e-6)).clamp(-1.0, 2.0) * 0.5 + 0.25
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perlin_is_zero_on_lattice_and_periodic() {
        for i in 0..8 {
            assert_eq!(perlin2(i as f32, 3.0, 0, 0, 1), 0.0);
        }
        for k in 0..50 {
            let x = k as f32 * 0.137;
            let y = k as f32 * 0.071;
            let a = perlin2(x, y, 4, 3, 7);
            let b = perlin2(x + 4.0, y + 3.0, 4, 3, 7);
            assert!((a - b).abs() < 1e-5, "{a} {b}");
        }
    }

    #[test]
    fn noise_ranges() {
        let mut lo = f32::MAX;
        let mut hi = f32::MIN;
        let mut lo4 = f32::MAX;
        let mut hi4 = f32::MIN;
        for k in 0..20_000 {
            let x = (k % 200) as f32 * 0.0731;
            let y = (k / 200) as f32 * 0.0917;
            for v in [perlin2(x, y, 0, 0, 3), simplex2(x, y, 3)] {
                lo = lo.min(v);
                hi = hi.max(v);
            }
            let v = simplex4(x, y, x * 0.3, y * 0.7, 3);
            lo4 = lo4.min(v);
            hi4 = hi4.max(v);
        }
        assert!(lo > -1.2 && hi < 1.2 && lo < -0.5 && hi > 0.5, "{lo} {hi}");
        assert!(
            lo4 > -1.3 && hi4 < 1.3 && lo4 < -0.4 && hi4 > 0.4,
            "{lo4} {hi4}"
        );
    }

    #[test]
    fn worley_periodic_and_edge() {
        for k in 0..100 {
            let x = k as f32 * 0.093;
            let y = k as f32 * 0.051;
            let a = worley2(x, y, 5, 5, 1.0, Metric::Euclidean, true, true, 9);
            let b = worley2(
                x + 5.0,
                y - 5.0,
                5,
                5,
                1.0,
                Metric::Euclidean,
                true,
                true,
                9,
            );
            assert!((a.f1 - b.f1).abs() < 1e-4 && (a.edge - b.edge).abs() < 1e-4);
            assert_eq!(a.cell, b.cell);
            assert!(a.f1 <= a.f2 && a.edge >= 0.0 && a.edge <= a.f2);
        }
        // Regular grid: F1 at a cell centre is 0.
        let c = worley2(2.5, 3.5, 0, 0, 0.0, Metric::Chebyshev, false, false, 1);
        assert!(c.f1 < 1e-6);
    }
}
