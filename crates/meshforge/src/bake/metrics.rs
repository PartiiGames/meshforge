//! Image-quality measures for bakes, taken only over the texels a mask
//! selects (the UV coverage, without the margin): PSNR and SSIM against a
//! reference image.
//!
//! SSIM follows Wang, Bovik, Sheikh and Simoncelli, "Image quality
//! assessment: from error visibility to structural similarity" (IEEE TIP
//! 2004): an 11 × 11 Gaussian window (σ = 1.5), `K1 = 0.01`, `K2 = 0.03`,
//! dynamic range 1. Window statistics are weighted by the mask too, so
//! texels outside the UV layout never enter a score.

/// PSNR in dB of `a` against `b` (one channel, values in `[0, 1]`) over
/// texels where `mask` is true. Infinite when equal; `None` if the mask is
/// empty or the three lengths differ.
pub fn psnr_masked(a: &[f32], b: &[f32], mask: &[bool]) -> Option<f64> {
    if a.len() != b.len() || a.len() != mask.len() {
        return None;
    }
    let mut se = 0.0f64;
    let mut n = 0usize;
    for i in 0..a.len() {
        if mask[i] {
            let d = a[i] as f64 - b[i] as f64;
            se += d * d;
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    let mse = se / n as f64;
    Some(if mse == 0.0 { f64::INFINITY } else { -10.0 * mse.log10() })
}

/// Mean SSIM of `a` against `b` (one channel, `w × h`, values in `[0, 1]`)
/// over texels where `mask` is true; `None` if the mask is empty or a
/// length is not `w × h`.
pub fn ssim_masked(a: &[f32], b: &[f32], mask: &[bool], w: usize, h: usize) -> Option<f64> {
    let n = w.checked_mul(h)?;
    if a.len() != n || b.len() != n || mask.len() != n {
        return None;
    }
    const R: i64 = 5;
    let g: Vec<f64> = (-R..=R).map(|k| (-(k * k) as f64 / (2.0 * 1.5 * 1.5)).exp()).collect();
    let (c1, c2) = ((0.01f64).powi(2), (0.03f64).powi(2));
    // Separable masked sums of weight, a, b, a², b², ab.
    let fields = 6;
    let mut horiz = vec![0.0f64; w * h * fields];
    for y in 0..h {
        for x in 0..w {
            let mut s = [0.0f64; 6];
            for (k, gk) in g.iter().enumerate() {
                let xx = x as i64 + k as i64 - R;
                if xx < 0 || xx >= w as i64 {
                    continue;
                }
                let i = y * w + xx as usize;
                if !mask[i] {
                    continue;
                }
                let (va, vb) = (a[i] as f64, b[i] as f64);
                s[0] += gk;
                s[1] += gk * va;
                s[2] += gk * vb;
                s[3] += gk * va * va;
                s[4] += gk * vb * vb;
                s[5] += gk * va * vb;
            }
            horiz[(y * w + x) * fields..(y * w + x + 1) * fields].copy_from_slice(&s);
        }
    }
    let mut total = 0.0f64;
    let mut n = 0usize;
    for y in 0..h {
        for x in 0..w {
            if !mask[y * w + x] {
                continue;
            }
            let mut s = [0.0f64; 6];
            for (k, gk) in g.iter().enumerate() {
                let yy = y as i64 + k as i64 - R;
                if yy < 0 || yy >= h as i64 {
                    continue;
                }
                let o = (yy as usize * w + x) * fields;
                for f in 0..fields {
                    s[f] += gk * horiz[o + f];
                }
            }
            let wsum = s[0];
            let (ma, mb) = (s[1] / wsum, s[2] / wsum);
            let va = (s[3] / wsum - ma * ma).max(0.0);
            let vb = (s[4] / wsum - mb * mb).max(0.0);
            let cov = s[5] / wsum - ma * mb;
            total += ((2.0 * ma * mb + c1) * (2.0 * cov + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            n += 1;
        }
    }
    (n > 0).then(|| total / n as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_is_perfect() {
        let (w, h) = (16, 12);
        let a: Vec<f32> = (0..w * h).map(|i| (i % 7) as f32 / 7.0).collect();
        let m = vec![true; w * h];
        assert_eq!(psnr_masked(&a, &a, &m), Some(f64::INFINITY));
        assert!((ssim_masked(&a, &a, &m, w, h).unwrap() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn noise_lowers_scores_and_mask_excludes() {
        let (w, h) = (32, 32);
        let a: Vec<f32> = (0..w * h).map(|i| (i % w) as f32 / w as f32).collect();
        let mut b = a.clone();
        for (i, v) in b.iter_mut().enumerate() {
            *v += if i % 2 == 0 { 0.05 } else { -0.05 };
        }
        let m = vec![true; w * h];
        let p = psnr_masked(&a, &b, &m).unwrap();
        assert!((p - 26.02).abs() < 0.05, "{p}");
        assert!(ssim_masked(&a, &b, &m, w, h).unwrap() < 0.99);
        // Differences only outside the mask do not count.
        let mut c = a.clone();
        c[0] = 1.0;
        let mut m2 = vec![true; w * h];
        m2[0] = false;
        assert_eq!(psnr_masked(&a, &c, &m2), Some(f64::INFINITY));
        // Mismatched lengths: no score, no panic.
        assert_eq!(psnr_masked(&a, &c[1..], &m2), None);
        assert_eq!(ssim_masked(&a, &c, &m2[1..], w, h), None);
        assert_eq!(ssim_masked(&a, &c, &m2, w + 1, h), None);
    }
}
