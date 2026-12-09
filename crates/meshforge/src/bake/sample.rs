//! Deterministic sampling: per-texel hashes, a scrambled 2D Sobol
//! sequence, and cosine-weighted hemisphere directions.
//!
//! The first two Sobol dimensions (van der Corput and the Pascal-matrix
//! dimension) form a (0,2)-sequence: every power-of-two prefix is
//! stratified in every elementary interval. Each texel gets its own random
//! digit scramble (XOR with a hashed key), which keeps that property while
//! decorrelating neighbouring texels (Kollig and Keller, "Efficient
//! multidimensional sampling", 2002). Every value depends only on the seed,
//! the texel and the sample index, never on the thread that computes it.

use crate::math::Vec3;

/// SplitMix64 finaliser (Steele, Lea and Flood 2014).
#[inline]
pub(crate) fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The scramble key of texel `texel` for bake seed `seed`.
#[inline]
pub(crate) fn texel_key(seed: u64, texel: u64) -> u64 {
    mix64(seed ^ mix64(texel.wrapping_add(0x632B_E59B_D9B4_E019)))
}

/// Second Sobol dimension (direction numbers of the polynomial x + 1).
#[inline]
fn sobol_dim1(mut i: u32) -> u32 {
    let mut v = 1u32 << 31;
    let mut r = 0u32;
    while i != 0 {
        if i & 1 != 0 {
            r ^= v;
        }
        i >>= 1;
        v ^= v >> 1;
    }
    r
}

/// Sample `i` of the 2D Sobol sequence scrambled by `key`, in `[0, 1)²`.
#[inline]
pub(crate) fn sobol2(i: u32, key: u64) -> [f32; 2] {
    let a = i.reverse_bits() ^ (key as u32);
    let b = sobol_dim1(i) ^ ((key >> 32) as u32);
    // 24 bits keep the value strictly below 1 in f32.
    const S: f32 = 1.0 / (1u32 << 24) as f32;
    [(a >> 8) as f32 * S, (b >> 8) as f32 * S]
}

/// Sample `i`'s index in a dimension pair of its own: a hashed nested
/// uniform scramble of `i` (Burley 2020, "Practical Hash-based Owen
/// Scrambling", after Laine and Karras). Every aligned block of 2^k indices
/// maps onto an aligned block of 2^k, so a power-of-two prefix still reads a
/// stratified (0,2)-net, but each `seed` visits it in its own order. Without
/// it, dimension pairs that share the index and differ only by an XOR
/// scramble are copies of one point set: a path's bounces are correlated and
/// a texel's estimate settles on a seed-dependent value instead of
/// converging.
#[inline]
pub(crate) fn shuffle_index(i: u32, seed: u32) -> u32 {
    let mut x = i.reverse_bits();
    x = x.wrapping_add(seed);
    x ^= x.wrapping_mul(0x6c50_b47c);
    x ^= x.wrapping_mul(0xb82f_1e52);
    x ^= x.wrapping_mul(0xc7af_e638);
    x ^= x.wrapping_mul(0x8d22_f6e6);
    x.reverse_bits()
}

/// Sample `i` of a 2D dimension pair independent of every other pair with a
/// different `key`: [`sobol2`] at the index shuffled by `key`
/// ([`shuffle_index`]). For integrands of more than two dimensions (a
/// path's bounces).
#[inline]
pub(crate) fn sobol2_pair(i: u32, key: u64) -> [f32; 2] {
    sobol2(shuffle_index(i, (key >> 17) as u32 ^ key as u32), key)
}

/// Barycentrics `(w1, w2)` of footprint sample `s` of a texel centred at
/// `c`, where `grad` is the change of the barycentrics per texel step
/// ([`super::raster::bary_grad`]). Sample 0 is the centre; the others are
/// scrambled Sobol points over the texel square, retried (up to three more
/// points) when they fall outside the triangle and the centre if none fits.
#[inline]
pub(crate) fn footprint_bary(c: [f32; 2], grad: Option<[[f32; 2]; 2]>, s: u32, key: u64) -> [f32; 2] {
    let Some(g) = grad else { return c };
    if s == 0 {
        return c;
    }
    for r in 0..4u64 {
        let [jx, jy] = sobol2(s, if r == 0 { key } else { mix64(key ^ r) });
        let (dx, dy) = (jx - 0.5, jy - 0.5);
        let a = c[0] + g[0][0] * dx + g[0][1] * dy;
        let b = c[1] + g[1][0] * dx + g[1][1] * dy;
        if a >= 0.0 && b >= 0.0 && a + b <= 1.0 {
            return [a, b];
        }
    }
    c
}

/// An orthonormal basis `(t, b)` around unit `n` (Duff et al., "Building an
/// orthonormal basis, revisited", JCGT 2017).
#[inline]
pub(crate) fn onb(n: Vec3) -> (Vec3, Vec3) {
    let s = if n[2] >= 0.0 { 1.0f32 } else { -1.0 };
    let a = -1.0 / (s + n[2]);
    let b = n[0] * n[1] * a;
    (
        [1.0 + s * n[0] * n[0] * a, s * b, -s * n[0]],
        [b, s + n[1] * n[1] * a, -n[1]],
    )
}

/// Cosine-weighted direction around `n` (basis `t`, `b`) from `u` in `[0,1)²`
/// (Malley's method: uniform disk, lifted to the hemisphere).
#[inline]
pub(crate) fn cosine_dir(u: [f32; 2], n: Vec3, t: Vec3, b: Vec3) -> Vec3 {
    let r = u[0].sqrt();
    let phi = core::f32::consts::TAU * u[1];
    // libm: the same bits on native and wasm32.
    let (x, y) = (r * libm::cosf(phi), r * libm::sinf(phi));
    let z = (1.0 - u[0]).max(0.0).sqrt();
    [
        t[0] * x + b[0] * y + n[0] * z,
        t[1] * x + b[1] * y + n[1] * z,
        t[2] * x + b[2] * y + n[2] * z,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sobol_prefix_is_stratified() {
        // 16 points of a (0,2)-sequence: one per 4x4 cell, whatever the scramble.
        for key in [0u64, 1, 0xDEAD_BEEF_1234_5678] {
            let mut seen = [false; 16];
            for i in 0..16 {
                let [x, y] = sobol2(i, key);
                assert!((0.0..1.0).contains(&x) && (0.0..1.0).contains(&y));
                let c = (x * 4.0) as usize + 4 * (y * 4.0) as usize;
                assert!(!seen[c], "cell {c} twice (key {key:#x})");
                seen[c] = true;
            }
        }
    }

    #[test]
    fn shuffled_pairs_keep_stratified_prefixes_and_decorrelate() {
        // A power-of-two prefix of a shuffled pair is still one point per cell.
        for key in [0u64, 9, 0xDEAD_BEEF_1234_5678] {
            let mut seen = [false; 64];
            for i in 0..64 {
                let [x, y] = sobol2_pair(i, key);
                let c = (x * 8.0) as usize + 8 * (y * 8.0) as usize;
                assert!(!seen[c], "cell {c} twice (key {key:#x})");
                seen[c] = true;
            }
        }
        // Two pairs with different keys: their first coordinates are
        // uncorrelated (plain XOR scrambles give |r| near 1 here).
        let n = 4096;
        let (a, b): (Vec<f64>, Vec<f64>) = (0..n).map(|i| (sobol2_pair(i, 11)[0] as f64, sobol2_pair(i, 12)[0] as f64)).unzip();
        let m = |v: &[f64]| v.iter().sum::<f64>() / n as f64;
        let (ma, mb) = (m(&a), m(&b));
        let cov = a.iter().zip(&b).map(|(x, y)| (x - ma) * (y - mb)).sum::<f64>() / n as f64;
        let r = cov / (a.iter().map(|x| (x - ma).powi(2)).sum::<f64>() / n as f64).sqrt() / (b.iter().map(|y| (y - mb).powi(2)).sum::<f64>() / n as f64).sqrt();
        assert!(r.abs() < 0.05, "correlation {r}");
    }

    #[test]
    fn onb_is_orthonormal() {
        for n in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [0.6, 0.0, 0.8], [0.0, -1.0, 0.0]] {
            let (t, b) = onb(n);
            let d = |a: Vec3, c: Vec3| a[0] * c[0] + a[1] * c[1] + a[2] * c[2];
            assert!(d(t, n).abs() < 1e-6 && d(b, n).abs() < 1e-6 && d(t, b).abs() < 1e-6);
            assert!((d(t, t) - 1.0).abs() < 1e-5 && (d(b, b) - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn cosine_mean_matches() {
        // E[cos θ] = 2/3 for a cosine-weighted hemisphere.
        let n = [0.0, 0.0, 1.0];
        let (t, b) = onb(n);
        let k = 4096;
        let m: f32 = (0..k).map(|i| cosine_dir(sobol2(i, 7), n, t, b)[2]).sum::<f32>() / k as f32;
        assert!((m - 2.0 / 3.0).abs() < 2e-3, "{m}");
    }
}
