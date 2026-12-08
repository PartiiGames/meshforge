//! Maps derived from a height map: tangent-space normals, ambient
//! occlusion (horizon search) and a convexity mask for edge wear; plus a
//! seam metric for tileability checks.
//!
//! Every function reads the height at texel centres; with `tile` the
//! lookups wrap around the edges (seamless), otherwise they clamp.

use super::{for_rows, Texture};

#[inline]
fn at(t: &Texture, x: i64, y: i64, tile: bool) -> f32 {
    let (w, h) = (t.width as i64, t.height as i64);
    let wrap = |i: i64, n: i64| {
        if (0..n).contains(&i) {
            i
        } else if i < 0 && i >= -n {
            i + n
        } else if i >= n && i < 2 * n {
            i - n
        } else {
            i.rem_euclid(n)
        }
    };
    let (x, y) = if tile {
        (wrap(x, w), wrap(y, h))
    } else {
        (x.clamp(0, w - 1), y.clamp(0, h - 1))
    };
    t.data[(y * w + x) as usize]
}

/// Normal map from a height map (Sobel gradient). `depth` is the relief of
/// height 0..1 as a fraction of the tile width, so the result does not
/// depend on the resolution. 3 channels, unit vectors, glTF convention
/// (+X right, +Y up = toward the top row, +Z out of the surface).
pub fn normal_from_height(height: &Texture, depth: f32, tile: bool) -> Texture {
    let (w, h) = (height.width as usize, height.height as usize);
    let mut out = Texture::new(w as u32, h as u32, 3);
    // Sobel sums 8 x the per-texel slope; texel size is 1/w of the tile.
    let kx = depth * w as f32 / 8.0;
    let ky = depth * h as f32 / 8.0;
    for_rows(&mut out.data, w * 3, |y, row| {
        let yi = y as i64;
        for x in 0..w {
            let xi = x as i64;
            let p = |dx: i64, dy: i64| at(height, xi + dx, yi + dy, tile);
            let gx = (p(1, -1) + 2.0 * p(1, 0) + p(1, 1)) - (p(-1, -1) + 2.0 * p(-1, 0) + p(-1, 1));
            // Rows go down; +Y (up) is toward row - 1.
            let gdown =
                (p(-1, 1) + 2.0 * p(0, 1) + p(1, 1)) - (p(-1, -1) + 2.0 * p(0, -1) + p(1, -1));
            let nx = -gx * kx;
            let ny = gdown * ky;
            let l = (nx * nx + ny * ny + 1.0).sqrt();
            row[x * 3] = nx / l;
            row[x * 3 + 1] = ny / l;
            row[x * 3 + 2] = 1.0 / l;
        }
    });
    out
}

/// Ambient occlusion from a height map: for each texel, the horizon angle
/// along `dirs` directions within `radius` (fraction of the tile width),
/// sampled at `steps` points; AO = 1 - strength * mean sin(horizon).
/// Deterministic: the directions are rotated by one of 16 fixed angles
/// picked by the texel's position in a 4x4 pattern (no RNG state), which
/// also lets every sample offset be precomputed.
pub fn ao_from_height(
    height: &Texture,
    depth: f32,
    radius: f32,
    strength: f32,
    dirs: u32,
    steps: u32,
    tile: bool,
) -> Texture {
    let (w, h) = (height.width as usize, height.height as usize);
    let mut out = Texture::new(w as u32, h as u32, 1);
    let r_px = (radius * w as f32).max(1.0);
    // Height units -> texels: height 1 = depth * w texels.
    let hscale = depth * w as f32;
    // 4x4 ordered rotation pattern (Bayer order spreads neighbours apart).
    const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    // Per rotation, per direction, per step: integer offset, bilinear
    // weights, and 1 / distance.
    struct Tap {
        ox: i64,
        oy: i64,
        tx: f32,
        ty: f32,
        inv_d: f32,
    }
    let n_taps = (dirs * steps) as usize;
    let mut taps: Vec<Tap> = Vec::with_capacity(16 * n_taps);
    for rot in 0..16 {
        for k in 0..dirs {
            let a = std::f32::consts::TAU * (k as f32 + rot as f32 / 16.0) / dirs as f32;
            let (dx, dy) = (libm::cosf(a), libm::sinf(a));
            for s in 1..=steps {
                let d = r_px * s as f32 / steps as f32;
                let (px, py) = (dx * d, dy * d);
                let (fx, fy) = (px.floor(), py.floor());
                taps.push(Tap {
                    ox: fx as i64,
                    oy: fy as i64,
                    tx: px - fx,
                    ty: py - fy,
                    inv_d: 1.0 / d,
                });
            }
        }
    }
    let reach = r_px.ceil() as i64 + 2;
    let data = &height.data;
    for_rows(&mut out.data, w, |y, row| {
        let yi = y as i64;
        let y_inside = yi - reach >= 0 && yi + reach < h as i64;
        for (x, o) in row.iter_mut().enumerate() {
            let xi = x as i64;
            let inside = y_inside && xi - reach >= 0 && xi + reach < w as i64;
            let h0 = data[y * w + x] * hscale;
            let rot = BAYER[(y & 3) * 4 + (x & 3)] as usize;
            let tp = &taps[rot * n_taps..(rot + 1) * n_taps];
            let mut occ = 0.0f32;
            for k in 0..dirs as usize {
                let mut best = 0.0f32;
                for t in &tp[k * steps as usize..(k + 1) * steps as usize] {
                    let (sx, sy) = (xi + t.ox, yi + t.oy);
                    let (a, b, c, d) = if inside {
                        let i = (sy as usize) * w + sx as usize;
                        (data[i], data[i + 1], data[i + w], data[i + w + 1])
                    } else {
                        (
                            at(height, sx, sy, tile),
                            at(height, sx + 1, sy, tile),
                            at(height, sx, sy + 1, tile),
                            at(height, sx + 1, sy + 1, tile),
                        )
                    };
                    let top = a + (b - a) * t.tx;
                    let bot = c + (d - c) * t.tx;
                    let hh = (top + (bot - top) * t.ty) * hscale;
                    let tn = (hh - h0) * t.inv_d;
                    if tn > best {
                        best = tn;
                    }
                }
                occ += best / (1.0 + best * best).sqrt();
            }
            *o = (1.0 - strength * occ / dirs as f32).clamp(0.0, 1.0);
        }
    });
    out
}

/// Box blur with wrap (or clamp), separable, radius in texels.
fn blur(t: &Texture, r: usize, tile: bool) -> Texture {
    let (w, h) = (t.width as usize, t.height as usize);
    let n = (2 * r + 1) as f32;
    let mut tmp = Texture::new(w as u32, h as u32, 1);
    for_rows(&mut tmp.data, w, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let mut s = 0.0;
            for k in -(r as i64)..=r as i64 {
                s += at(t, x as i64 + k, y as i64, tile);
            }
            *o = s / n;
        }
    });
    let mut out = Texture::new(w as u32, h as u32, 1);
    for_rows(&mut out.data, w, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let mut s = 0.0;
            for k in -(r as i64)..=r as i64 {
                s += at(&tmp, x as i64, y as i64 + k, tile);
            }
            *o = s / n;
        }
    });
    out
}

/// Convexity mask for edge wear: height minus its local average (radius as
/// a fraction of the tile width), normalised by its mean absolute value,
/// then a soft threshold so about `amount` of the convex texels light up.
pub fn convexity_mask(height: &Texture, radius: f32, amount: f32, tile: bool) -> Texture {
    let w = height.width as usize;
    let r = ((radius * w as f32).round() as usize).clamp(1, 256);
    let b = blur(height, r, tile);
    let mut m = Texture::new(height.width, height.height, 1);
    let mut sum = 0.0f64;
    for (i, o) in m.data.iter_mut().enumerate() {
        *o = height.data[i] - b.data[i];
        sum += o.abs() as f64;
    }
    let mean = (sum / m.data.len().max(1) as f64) as f32;
    if mean <= 1e-9 || amount <= 0.0 {
        m.data.iter_mut().for_each(|x| *x = 0.0);
        return m;
    }
    // amount 0 -> threshold 4 mean abs (almost nothing), 1 -> 0 (all convex).
    let t = (1.0 - amount) * 4.0;
    for x in m.data.iter_mut() {
        let c = *x / mean;
        let s = ((c - t) / 0.75).clamp(0.0, 1.0);
        *x = s * s * (3.0 - 2.0 * s);
    }
    m
}

/// Seam error of a texture tiled next to itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeamError {
    /// Mean absolute difference across the wrap seams (last column to
    /// first, last row to first), per channel value.
    pub seam: f32,
    /// Mean absolute difference between the neighbours on either side of
    /// the seams (column 0 to 1, w-2 to w-1, and the same for rows): what
    /// the seam difference would be if the texture were continuous there.
    pub interior: f32,
    /// `seam / interior` (about 1 for a seamless texture, much larger for a
    /// visible seam).
    pub ratio: f32,
}

/// Measures how visible the wrap seams are.
pub fn seam_error(t: &Texture) -> SeamError {
    let (w, h, c) = (t.width as usize, t.height as usize, t.channels as usize);
    if w < 3 || h < 3 {
        return SeamError {
            seam: 0.0,
            interior: 0.0,
            ratio: 1.0,
        };
    }
    let px = |x: usize, y: usize, k: usize| t.data[(y * w + x) * c + k];
    let (mut seam, mut inner) = (0.0f64, 0.0f64);
    for y in 0..h {
        for k in 0..c {
            seam += (px(w - 1, y, k) - px(0, y, k)).abs() as f64;
            inner += 0.5
                * ((px(1, y, k) - px(0, y, k)).abs() + (px(w - 1, y, k) - px(w - 2, y, k)).abs())
                    as f64;
        }
    }
    for x in 0..w {
        for k in 0..c {
            seam += (px(x, h - 1, k) - px(x, 0, k)).abs() as f64;
            inner += 0.5
                * ((px(x, 1, k) - px(x, 0, k)).abs() + (px(x, h - 1, k) - px(x, h - 2, k)).abs())
                    as f64;
        }
    }
    let n = ((w + h) * c) as f64;
    let s = (seam / n) as f32;
    let i = (inner / n) as f32;
    SeamError {
        seam: s,
        interior: i,
        ratio: if i > 0.0 {
            s / i
        } else if s > 0.0 {
            f32::INFINITY
        } else {
            1.0
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tex(w: u32, h: u32, f: impl Fn(usize, usize) -> f32) -> Texture {
        let mut t = Texture::new(w, h, 1);
        for y in 0..h as usize {
            for x in 0..w as usize {
                t.data[y * w as usize + x] = f(x, y);
            }
        }
        t
    }

    #[test]
    fn flat_height_gives_up_normals_and_open_ao() {
        let t = tex(16, 16, |_, _| 0.5);
        let n = normal_from_height(&t, 0.05, true);
        assert!(n
            .data
            .chunks(3)
            .all(|v| v[0] == 0.0 && v[1] == 0.0 && v[2] == 1.0));
        let a = ao_from_height(&t, 0.05, 0.1, 1.0, 8, 8, true);
        assert!(a.data.iter().all(|&x| x == 1.0));
    }

    #[test]
    fn slope_normals_point_downhill() {
        // Height rises to the right and toward the bottom row: the surface
        // faces left (-X) and up the image (+Y).
        let t = tex(32, 32, |x, y| (x + y) as f32 / 64.0);
        let n = normal_from_height(&t, 0.5, false);
        let v = &n.data[(16 * 32 + 16) * 3..(16 * 32 + 16) * 3 + 3];
        assert!(v[0] < 0.0 && v[1] > 0.0 && v[2] > 0.0, "{v:?}");
    }

    #[test]
    fn pit_is_occluded() {
        let t = tex(32, 32, |x, y| {
            let d = ((x as f32 - 16.0).powi(2) + (y as f32 - 16.0).powi(2)).sqrt();
            (d / 8.0).min(1.0)
        });
        let a = ao_from_height(&t, 0.2, 0.25, 1.0, 8, 8, true);
        assert!(a.data[16 * 32 + 16] < 0.7 && a.data[0] > a.data[16 * 32 + 16]);
    }

    #[test]
    fn seam_metric() {
        let ramp = tex(32, 32, |x, _| x as f32 / 31.0);
        assert!(seam_error(&ramp).ratio > 10.0);
        let sine = tex(32, 32, |x, _| {
            (x as f32 / 32.0 * std::f32::consts::TAU).sin()
        });
        assert!(seam_error(&sine).ratio < 1.5);
    }
}
