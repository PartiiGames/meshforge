//! Opt-in edge-aware denoise for baked maps.
//!
//! An à-trous wavelet filter (Dammertz et al. 2010, "Edge-Avoiding À-Trous
//! Wavelet Transform for fast Global Illumination Filtering"): a 5x5 B3
//! spline kernel applied in passes with holes (steps 1, 2, 4, ...), each tap
//! weighted by how alike the two texels are:
//!
//! - geometry: the tap's distance from the centre texel's tangent plane,
//!   and the angle between their normals, so creases and contact edges stay
//!   sharp;
//! - islands: taps farther away in world space than the texel step allows
//!   are another UV island (or the other side of a seam) and get no weight;
//! - value: the difference in value against the local noise level (a 3x3
//!   spatial standard deviation, as in SVGF), so real detail survives.
//!
//! The value weight drops outliers, and in a path-traced map the outliers
//! are mostly bright (rare paths that found a light), so the filtered map
//! comes out darker than its input on average. Energy correction undoes
//! that: the same à-trous passes with the geometry weights only (a linear
//! filter, so it keeps the mean) blur the input's and the result's luma,
//! and each texel is scaled by the ratio of the two blurs. That restores
//! the local mean at the filter's reach while keeping the edge-aware
//! detail. The result stays within the input's range per channel.
//!
//! Only baked texels are read and written. The result is a pure function of
//! the input: rows are filtered in parallel, but every texel sums its taps
//! in a fixed order, so it is identical for any thread count.

use crate::math::{dot, sub, Point3, Vec3};

/// A cheap, exact-arithmetic stand-in for `exp(-x)` (x >= 0): the
/// reciprocal of exp's cubic Taylor polynomial. Positive, 1 at 0, falling.
#[inline]
fn fall(x: f32) -> f32 {
    1.0 / (1.0 + x * (1.0 + x * (0.5 + x * (1.0 / 6.0))))
}

/// B3 spline weights for offsets -2..=2.
const B3: [f32; 5] = [1.0 / 16.0, 1.0 / 4.0, 3.0 / 8.0, 1.0 / 4.0, 1.0 / 16.0];

/// Filters `data` (`channels` floats per texel, `w` x `h`) in place where
/// `mask` is [`super::MASK_BAKED`], guided by the surface position and
/// normal of each texel. `passes` (1..=8) sets the reach (2^passes texels);
/// 0 leaves the map as it is. At most 4 channels (the value weight uses
/// their mean).
#[allow(clippy::too_many_arguments)]
pub(crate) fn denoise(
    data: &mut [f32],
    channels: usize,
    mask: &[u8],
    w: u32,
    h: u32,
    pos: &[Point3],
    nrm: &[Vec3],
    passes: u32,
) {
    let (w, h) = (w as usize, h as usize);
    let n = w * h;
    debug_assert!(data.len() == n * channels && mask.len() == n && pos.len() == n && nrm.len() == n);
    debug_assert!(channels <= 4, "denoise filters at most 4 channels, got {channels}");
    if passes == 0 || n == 0 || channels == 0 {
        return;
    }
    let baked = |i: usize| mask[i] == super::MASK_BAKED;
    let luma = |d: &[f32], i: usize| d[i * channels..(i + 1) * channels].iter().sum::<f32>() / channels as f32;
    let dist = |a: Point3, b: Point3| {
        let d = sub(a, b);
        dot(d, d).sqrt()
    };
    // World size of one texel: the median distance to the right-hand
    // baked neighbour (exact, so independent of threads).
    let mut steps: Vec<f32> = (0..n)
        .filter(|&i| i % w + 1 < w && baked(i) && baked(i + 1))
        .map(|i| dist(pos[i], pos[i + 1]))
        .filter(|d| d.is_finite())
        .collect();
    if steps.is_empty() {
        return;
    }
    let mid = steps.len() / 2;
    let ts = *steps.select_nth_unstable_by(mid, f32::total_cmp).1;
    drop(steps);
    if ts.is_nan() || ts <= 0.0 {
        return;
    }
    // Same surface: close in world space for the texel offset, near the
    // tangent plane, normals alike. Returns the geometric weight.
    let geo = |i: usize, j: usize, reach: f32| -> f32 {
        let d = sub(pos[j], pos[i]);
        let dd = dot(d, d);
        let lim = 1.5 * reach * ts;
        if dd.is_nan() || dd > lim * lim {
            return 0.0;
        }
        let plane = dot(nrm[i], d).abs() / (reach * ts);
        let c = dot(nrm[i], nrm[j]).max(0.0);
        // c^64 by squaring.
        let mut c64 = c;
        for _ in 0..6 {
            c64 *= c64;
        }
        c64 * fall(plane * plane * 4.0)
    };
    // Noise level: the smallest standard deviation of the luma over the
    // four 3x3 windows that have the texel as a corner (Kuwahara), over the
    // same surface: a window on one side of a real step sees only noise.
    let sigma_of = |i: usize| -> f32 {
        if !baked(i) {
            return 0.0;
        }
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        let mut best = f32::INFINITY;
        for (qx, qy) in [(-2i64, -2i64), (0, -2), (-2, 0), (0, 0)] {
            let (mut s, mut s2, mut k) = (0f64, 0f64, 0u32);
            for dy in 0..3 {
                for dx in 0..3 {
                    let (nx, ny) = (x + qx + dx, y + qy + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if !baked(j) || (j != i && geo(i, j, 3.0) == 0.0) {
                        continue;
                    }
                    let v = luma(data, j) as f64;
                    s += v;
                    s2 += v * v;
                    k += 1;
                }
            }
            if k >= 4 {
                let m = s / k as f64;
                best = best.min(((s2 / k as f64 - m * m).max(0.0)).sqrt() as f32);
            }
        }
        if best.is_finite() { best } else { 0.0 }
    };
    #[cfg(feature = "rayon")]
    let sigma: Vec<f32> = {
        use rayon::prelude::*;
        (0..n).into_par_iter().map(sigma_of).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let sigma: Vec<f32> = (0..n).map(sigma_of).collect();
    let sigma_v = 4.0f32;
    // Input luma and range per channel, for the energy correction.
    let orig_luma: Vec<f32> = (0..n).map(|i| if baked(i) { luma(data, i) } else { 0.0 }).collect();
    let mut range = [(f32::INFINITY, f32::NEG_INFINITY); 4];
    for i in (0..n).filter(|&i| baked(i)) {
        for (c, r) in range.iter_mut().enumerate().take(channels.min(4)) {
            let v = data[i * channels + c];
            if v.is_finite() {
                *r = (r.0.min(v), r.1.max(v));
            }
        }
    }
    let mut src = data.to_vec();
    let filter_row = |src: &[f32], y: usize, step: usize, out: &mut [f32]| {
        for x in 0..w {
            let i = y * w + x;
            if !baked(i) {
                continue;
            }
            let li = luma(src, i);
            let tol = sigma_v * sigma[i] + 1e-4;
            let mut acc = [0f32; 4];
            let mut wsum = 0f32;
            // The result is a convex combination of the taps: clamp it to
            // their range so rounding cannot step outside (an AO of 1.0 stays
            // 1.0, never 1.0000001).
            let mut lo = [f32::INFINITY; 4];
            let mut hi = [f32::NEG_INFINITY; 4];
            for (ky, hy) in B3.iter().enumerate() {
                let ny = y as i64 + (ky as i64 - 2) * step as i64;
                if ny < 0 || ny >= h as i64 {
                    continue;
                }
                for (kx, hx) in B3.iter().enumerate() {
                    let nx = x as i64 + (kx as i64 - 2) * step as i64;
                    if nx < 0 || nx >= w as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if !baked(j) {
                        continue;
                    }
                    let off = ((kx as f32 - 2.0).powi(2) + (ky as f32 - 2.0).powi(2)).sqrt() * step as f32;
                    let g = if j == i { 1.0 } else { geo(i, j, off.max(1.0)) };
                    if g == 0.0 {
                        continue;
                    }
                    let wv = fall((luma(src, j) - li).abs() / tol);
                    let wt = hx * hy * g * wv;
                    for c in 0..channels.min(4) {
                        let v = src[j * channels + c];
                        acc[c] += wt * v;
                        lo[c] = lo[c].min(v);
                        hi[c] = hi[c].max(v);
                    }
                    wsum += wt;
                }
            }
            if wsum > 0.0 {
                for c in 0..channels.min(4) {
                    out[x * channels + c] = (acc[c] / wsum).clamp(lo[c], hi[c]);
                }
            }
        }
    };
    let row = w * channels;
    for p in 0..passes.min(8) {
        let step = 1usize << p;
        let mut dst = src.clone();
        #[cfg(feature = "rayon")]
        {
            use rayon::prelude::*;
            dst.par_chunks_mut(row).enumerate().for_each(|(y, out)| filter_row(&src, y, step, out));
        }
        #[cfg(not(feature = "rayon"))]
        for (y, out) in dst.chunks_mut(row).enumerate() {
            filter_row(&src, y, step, out);
        }
        src = dst;
    }
    // Energy correction: geometry-only (linear) blur of the input's and the
    // result's luma over the same passes, then scale by their ratio.
    let mut pair: Vec<[f32; 2]> = (0..n).map(|i| [orig_luma[i], if baked(i) { luma(&src, i) } else { 0.0 }]).collect();
    drop(orig_luma);
    let blur_row = |pair: &[[f32; 2]], y: usize, step: usize, out: &mut [[f32; 2]]| {
        for x in 0..w {
            let i = y * w + x;
            if !baked(i) {
                continue;
            }
            let mut acc = [0f64; 2];
            let mut wsum = 0f64;
            for (ky, hy) in B3.iter().enumerate() {
                let ny = y as i64 + (ky as i64 - 2) * step as i64;
                if ny < 0 || ny >= h as i64 {
                    continue;
                }
                for (kx, hx) in B3.iter().enumerate() {
                    let nx = x as i64 + (kx as i64 - 2) * step as i64;
                    if nx < 0 || nx >= w as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if !baked(j) {
                        continue;
                    }
                    let off = ((kx as f32 - 2.0).powi(2) + (ky as f32 - 2.0).powi(2)).sqrt() * step as f32;
                    let g = if j == i { 1.0 } else { geo(i, j, off.max(1.0)) };
                    if g == 0.0 {
                        continue;
                    }
                    let wt = (hx * hy * g) as f64;
                    acc[0] += wt * pair[j][0] as f64;
                    acc[1] += wt * pair[j][1] as f64;
                    wsum += wt;
                }
            }
            if wsum > 0.0 {
                out[x] = [(acc[0] / wsum) as f32, (acc[1] / wsum) as f32];
            }
        }
    };
    for p in 0..passes.min(8) {
        let step = 1usize << p;
        let mut dst = pair.clone();
        #[cfg(feature = "rayon")]
        {
            use rayon::prelude::*;
            dst.par_chunks_mut(w).enumerate().for_each(|(y, out)| blur_row(&pair, y, step, out));
        }
        #[cfg(not(feature = "rayon"))]
        for (y, out) in dst.chunks_mut(w).enumerate() {
            blur_row(&pair, y, step, out);
        }
        pair = dst;
    }
    for i in (0..n).filter(|&i| baked(i)) {
        let [a, b] = pair[i];
        // A ratio from a near-black or non-finite blur would only add noise.
        let r = if b > 1e-6 && a.is_finite() && a >= 0.0 { (a / b).clamp(0.5, 2.0) } else { 1.0 };
        for (c, &(lo, hi)) in range.iter().enumerate().take(channels.min(4)) {
            let v = &mut src[i * channels + c];
            if v.is_finite() && lo <= hi {
                *v = (*v * r).clamp(lo, hi);
            }
        }
    }
    data.copy_from_slice(&src);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bake::{MASK_BAKED, MASK_EMPTY};

    fn plane(w: usize, h: usize) -> (Vec<Point3>, Vec<Vec3>) {
        let pos = (0..w * h).map(|i| [(i % w) as f32, (i / w) as f32, 0.0]).collect();
        (pos, vec![[0.0, 0.0, 1.0]; w * h])
    }

    fn noise(i: usize) -> f32 {
        let x = crate::bake::sample::mix64(i as u64);
        (x >> 40) as f32 / (1u64 << 24) as f32 - 0.5
    }

    #[test]
    fn smooths_noise_and_keeps_a_step() {
        let (w, h) = (64usize, 32usize);
        let (pos, nrm) = plane(w, h);
        // Left half 0.2, right half 0.8, plus noise of +-0.05.
        let clean: Vec<f32> = (0..w * h).map(|i| if i % w < w / 2 { 0.2 } else { 0.8 }).collect();
        let mut d: Vec<f32> = clean.iter().enumerate().map(|(i, v)| v + 0.1 * noise(i)).collect();
        let mask = vec![MASK_BAKED; w * h];
        let err = |d: &[f32]| d.iter().zip(&clean).map(|(a, b)| (a - b).powi(2)).sum::<f32>();
        let before = err(&d);
        denoise(&mut d, 1, &mask, w as u32, h as u32, &pos, &nrm, 4);
        assert!(err(&d) < before * 0.25, "{} vs {}", err(&d), before);
        // The step stays sharp: the texels either side of it keep their side.
        for y in 0..h {
            assert!(d[y * w + w / 2 - 1] < 0.35 && d[y * w + w / 2] > 0.65);
        }
    }

    /// Path-traced style noise: mostly dim samples with rare bright ones.
    /// The value weight drops the bright ones; the energy correction must
    /// bring the mean back.
    #[test]
    fn keeps_the_mean_of_firefly_noise() {
        let (w, h) = (96usize, 64usize);
        let (pos, nrm) = plane(w, h);
        let src: Vec<f32> = (0..w * h).map(|i| if noise(i) > 0.4 { 3.0 } else { 0.3 }).collect();
        let mask = vec![MASK_BAKED; w * h];
        let mean = |d: &[f32]| d.iter().map(|&v| v as f64).sum::<f64>() / d.len() as f64;
        let mut d = src.clone();
        denoise(&mut d, 1, &mask, w as u32, h as u32, &pos, &nrm, 3);
        let bias = mean(&d) / mean(&src) - 1.0;
        assert!(bias.abs() < 0.01, "mean bias {:.2}%", bias * 100.0);
        // Still a denoise: the spread drops.
        let var = |d: &[f32]| {
            let m = mean(d);
            d.iter().map(|&v| (v as f64 - m).powi(2)).sum::<f64>() / d.len() as f64
        };
        assert!(var(&d) < 0.5 * var(&src), "{} vs {}", var(&d), var(&src));
    }

    #[test]
    fn stays_within_the_input_range() {
        // Many weights summing a constant: rounding must not leave [lo, hi].
        let (w, h) = (37usize, 23usize);
        let (mut pos, nrm) = plane(w, h);
        for (i, p) in pos.iter_mut().enumerate() {
            p[2] = 0.3 * noise(i * 7);
        }
        for v0 in [1.0f32, 0.1, 0.7, 1e-3] {
            let mut d: Vec<f32> = (0..w * h).map(|i| if noise(i) > 0.3 { v0 * 0.999 } else { v0 }).collect();
            let mask = vec![MASK_BAKED; w * h];
            denoise(&mut d, 1, &mask, w as u32, h as u32, &pos, &nrm, 5);
            assert!(d.iter().all(|&x| x <= v0 && x >= v0 * 0.999), "{v0}");
        }
    }

    #[test]
    fn islands_and_creases_do_not_bleed() {
        let (w, h) = (32usize, 16usize);
        let (mut pos, mut nrm) = plane(w, h);
        // Right half is another island far away, facing another way.
        for i in 0..w * h {
            if i % w >= w / 2 {
                pos[i][2] = 100.0;
                nrm[i] = [1.0, 0.0, 0.0];
            }
        }
        let mut d: Vec<f32> = (0..w * h).map(|i| if i % w < w / 2 { 0.0 } else { 1.0 }).collect();
        let mut mask = vec![MASK_BAKED; w * h];
        mask[0] = MASK_EMPTY;
        let keep = d.clone();
        denoise(&mut d, 1, &mask, w as u32, h as u32, &pos, &nrm, 5);
        assert_eq!(d, keep);
    }

    #[test]
    fn off_and_deterministic() {
        let (w, h) = (40usize, 24usize);
        let (pos, nrm) = plane(w, h);
        let src: Vec<f32> = (0..w * h * 3).map(|i| 0.5 + 0.2 * noise(i)).collect();
        let mask = vec![MASK_BAKED; w * h];
        let mut a = src.clone();
        denoise(&mut a, 3, &mask, w as u32, h as u32, &pos, &nrm, 0);
        assert_eq!(a, src);
        denoise(&mut a, 3, &mask, w as u32, h as u32, &pos, &nrm, 3);
        let mut b = src.clone();
        #[cfg(feature = "rayon")]
        rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap().install(|| {
            denoise(&mut b, 3, &mask, w as u32, h as u32, &pos, &nrm, 3)
        });
        #[cfg(not(feature = "rayon"))]
        denoise(&mut b, 3, &mask, w as u32, h as u32, &pos, &nrm, 3);
        assert_eq!(a, b);
        assert_ne!(a, src);
    }
}
