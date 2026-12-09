//! UV-space rasterisation: which triangle covers each texel centre, and
//! where (barycentrics).
//!
//! Texel `(x, y)` of a `w × h` image has its centre at UV
//! `((x + 0.5) / w, (y + 0.5) / h)`; row 0 is the top row of the saved
//! image, matching glTF's UV convention (v grows down), which `uv0` uses.
//! Triangles are binned into horizontal bands of rows so that bands can be
//! rasterised and shaded independently (and in parallel) with a band-sized
//! buffer instead of a whole-image one. Where triangles overlap in UV, the
//! lowest triangle index wins, whatever the band split or thread count.

/// No triangle covers the texel.
pub(crate) const EMPTY: u32 = u32::MAX;

/// Triangles binned per band of rows.
pub(crate) struct Bins {
    pub width: u32,
    pub height: u32,
    pub band: u32,
    /// Triangle indices per band, ascending.
    pub bins: Vec<Vec<u32>>,
}

/// Texel-space corners of triangle `t`, or `None` if it is degenerate or
/// not finite in UV.
#[inline]
fn texel_tri(uvs: &[[f32; 2]], t: [u32; 3], w: u32, h: u32) -> Option<[[f64; 2]; 3]> {
    let p = t.map(|i| {
        let uv = uvs[i as usize];
        [uv[0] as f64 * w as f64, uv[1] as f64 * h as f64]
    });
    if p.iter().flatten().any(|c| !c.is_finite()) {
        return None;
    }
    let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
    if area == 0.0 {
        return None;
    }
    Some(p)
}

/// Change of the barycentrics `(w1, w2)` of triangle `t` per texel step in
/// x and y: `[[dw1/dx, dw1/dy], [dw2/dx, dw2/dy]]` (for jittering samples
/// inside a texel). `None` for a degenerate triangle.
pub(crate) fn bary_grad(uvs: &[[f32; 2]], t: [u32; 3], w: u32, h: u32) -> Option<[[f32; 2]; 2]> {
    let p = texel_tri(uvs, t, w, h)?;
    let d = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
    let inv = 1.0 / d;
    Some([
        [((p[2][1] - p[0][1]) * inv) as f32, (-(p[2][0] - p[0][0]) * inv) as f32],
        [(-(p[1][1] - p[0][1]) * inv) as f32, ((p[1][0] - p[0][0]) * inv) as f32],
    ])
}

/// Inclusive texel range `[lo, hi]` whose centres can fall in `[a, b]`, clamped to `0..n`.
#[inline]
fn centre_range(a: f64, b: f64, n: u32) -> Option<(u32, u32)> {
    let lo = (a - 0.5).ceil().max(0.0);
    let hi = (b - 0.5).floor().min(n as f64 - 1.0);
    if lo > hi {
        None
    } else {
        Some((lo as u32, hi as u32))
    }
}

impl Bins {
    /// Bins the triangles `tris` (over `uvs`) of a `w × h` image into bands of `band` rows.
    pub fn new(uvs: &[[f32; 2]], tris: &[[u32; 3]], w: u32, h: u32, band: u32) -> Bins {
        let band = band.max(1);
        let nb = h.div_ceil(band) as usize;
        let mut bins = vec![Vec::new(); nb];
        for (i, &t) in tris.iter().enumerate() {
            let Some(p) = texel_tri(uvs, t, w, h) else {
                continue;
            };
            let (y0, y1) = (
                p[0][1].min(p[1][1]).min(p[2][1]),
                p[0][1].max(p[1][1]).max(p[2][1]),
            );
            let (x0, x1) = (
                p[0][0].min(p[1][0]).min(p[2][0]),
                p[0][0].max(p[1][0]).max(p[2][0]),
            );
            if centre_range(x0, x1, w).is_none() {
                continue;
            }
            if let Some((r0, r1)) = centre_range(y0, y1, h) {
                for b in (r0 / band)..=(r1 / band) {
                    bins[b as usize].push(i as u32);
                }
            }
        }
        Bins {
            width: w,
            height: h,
            band,
            bins,
        }
    }

    /// Number of bands.
    pub fn num_bands(&self) -> usize {
        self.bins.len()
    }

    /// First row and row count of band `b`.
    pub fn band_rows(&self, b: usize) -> (u32, u32) {
        let y0 = b as u32 * self.band;
        (y0, self.band.min(self.height - y0))
    }

    /// Rasterises band `b`: `tri[i]` / `bary[i]` for texel `i` of the band
    /// (row-major, `width` per row) get the covering triangle (or [`EMPTY`])
    /// and its barycentrics `(w1, w2)` (`w0 = 1 − w1 − w2`).
    pub fn raster_band(
        &self,
        b: usize,
        uvs: &[[f32; 2]],
        tris: &[[u32; 3]],
        tri: &mut [u32],
        bary: &mut [[f32; 2]],
    ) {
        let (y0, rows) = self.band_rows(b);
        let w = self.width;
        tri.fill(EMPTY);
        for &ti in &self.bins[b] {
            let Some(p) = texel_tri(uvs, tris[ti as usize], w, self.height) else {
                continue;
            };
            let (ys, ye) = (
                p[0][1].min(p[1][1]).min(p[2][1]),
                p[0][1].max(p[1][1]).max(p[2][1]),
            );
            let (xs, xe) = (
                p[0][0].min(p[1][0]).min(p[2][0]),
                p[0][0].max(p[1][0]).max(p[2][0]),
            );
            let (Some((r0, r1)), Some((c0, c1))) =
                (centre_range(ys, ye, self.height), centre_range(xs, xe, w))
            else {
                continue;
            };
            let r0 = r0.max(y0);
            let r1 = r1.min(y0 + rows - 1);
            let d = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
            let inv = 1.0 / d;
            if r0 > r1 {
                continue;
            }
            for y in r0..=r1 {
                let cy = y as f64 + 0.5;
                let row = ((y - y0) * w) as usize;
                for x in c0..=c1 {
                    let i = row + x as usize;
                    // Bins are ascending: the first (lowest) triangle keeps the texel.
                    if tri[i] != EMPTY {
                        continue;
                    }
                    let cx = x as f64 + 0.5;
                    // Barycentrics from signed sub-areas.
                    let w1 = ((cx - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (cy - p[0][1])) * inv;
                    let w2 = ((p[1][0] - p[0][0]) * (cy - p[0][1]) - (cx - p[0][0]) * (p[1][1] - p[0][1])) * inv;
                    let w0 = 1.0 - w1 - w2;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    tri[i] = ti;
                    bary[i] = [w1 as f32, w2 as f32];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_quad_covers_every_texel_once() {
        let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let tris = [[0, 1, 2], [0, 2, 3]];
        for band in [1, 3, 7, 64] {
            let bins = Bins::new(&uvs, &tris, 13, 11, band);
            let mut n = 0;
            for b in 0..bins.num_bands() {
                let (_, rows) = bins.band_rows(b);
                let len = (rows * 13) as usize;
                let mut t = vec![0; len];
                let mut ba = vec![[0.0; 2]; len];
                bins.raster_band(b, &uvs, &tris, &mut t, &mut ba);
                assert!(t.iter().all(|&x| x != EMPTY));
                n += len;
            }
            assert_eq!(n, 13 * 11);
        }
    }

    #[test]
    fn barycentrics_reconstruct_uv() {
        let uvs = [[0.1, 0.2], [0.9, 0.3], [0.4, 0.95]];
        let tris = [[0, 1, 2]];
        let (w, h) = (32, 32);
        let bins = Bins::new(&uvs, &tris, w, h, 8);
        for b in 0..bins.num_bands() {
            let (y0, rows) = bins.band_rows(b);
            let len = (rows * w) as usize;
            let mut t = vec![0; len];
            let mut ba = vec![[0.0; 2]; len];
            bins.raster_band(b, &uvs, &tris, &mut t, &mut ba);
            for i in 0..len {
                if t[i] == EMPTY {
                    continue;
                }
                let [w1, w2] = ba[i];
                let w0 = 1.0 - w1 - w2;
                let u = w0 * uvs[0][0] + w1 * uvs[1][0] + w2 * uvs[2][0];
                let v = w0 * uvs[0][1] + w1 * uvs[1][1] + w2 * uvs[2][1];
                let x = (i as u32 % w) as f32 + 0.5;
                let y = (y0 + i as u32 / w) as f32 + 0.5;
                assert!((u * w as f32 - x).abs() < 1e-3 && (v * h as f32 - y).abs() < 1e-3);
            }
        }
    }
}
