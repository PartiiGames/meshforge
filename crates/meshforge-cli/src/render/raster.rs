//! Z-buffered triangle and line rasteriser over an RGB canvas.

pub type Rgb = [f32; 3];

pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
    pub z: Vec<f32>,
    /// Id of the triangle that won the depth test per pixel ([`NO_ID`]:
    /// none). Empty unless made with [`Canvas::with_ids`].
    pub id: Vec<u32>,
}

/// No triangle at this pixel.
pub const NO_ID: u32 = u32::MAX;

/// A vertex in screen space: x right, y down (pixels), z larger = nearer.
#[derive(Clone, Copy, Debug)]
pub struct Sv {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

fn to_u8(c: f32) -> u8 {
    (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

impl Canvas {
    pub fn new(w: usize, h: usize, bg: [u8; 3]) -> Self {
        let mut rgb = vec![0u8; w * h * 3];
        for px in rgb.chunks_exact_mut(3) {
            px.copy_from_slice(&bg);
        }
        Canvas {
            w,
            h,
            rgb,
            z: vec![f32::NEG_INFINITY; w * h],
            id: Vec::new(),
        }
    }

    /// Also records which triangle covers each pixel (see [`Canvas::id`]).
    pub fn with_ids(mut self) -> Self {
        self.id = vec![NO_ID; self.w * self.h];
        self
    }

    #[inline]
    pub fn put(&mut self, x: usize, y: usize, c: [u8; 3]) {
        let i = (y * self.w + x) * 3;
        self.rgb[i..i + 3].copy_from_slice(&c);
    }

    /// Fills a triangle; `shade(b0, b1, b2)` returns the colour at the given
    /// barycentric weights (of v0, v1, v2).
    pub fn triangle(&mut self, v: [Sv; 3], shade: impl FnMut(f32, f32, f32) -> Rgb) {
        self.triangle_id(v, NO_ID, shade);
    }

    /// [`Canvas::triangle`] that records `id` where it wins the depth test
    /// (when the canvas keeps ids).
    pub fn triangle_id(&mut self, v: [Sv; 3], id: u32, shade: impl FnMut(f32, f32, f32) -> Rgb) {
        self.triangle_zoff(v, id, |_, _, _| 0.0, shade);
    }

    /// [`Canvas::triangle_id`] with a per-pixel depth offset `zoff(b0, b1,
    /// b2)` added before the depth test (and stored in the z-buffer).
    pub fn triangle_zoff(
        &mut self,
        v: [Sv; 3],
        id: u32,
        mut zoff: impl FnMut(f32, f32, f32) -> f32,
        mut shade: impl FnMut(f32, f32, f32) -> Rgb,
    ) {
        let [a, b, c] = v;
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if !area.is_finite() || area.abs() < 1e-12 {
            return;
        }
        let inv = 1.0 / area;
        let minx = a.x.min(b.x).min(c.x).floor().max(0.0) as i64;
        let maxx = (a.x.max(b.x).max(c.x).ceil() as i64).min(self.w as i64 - 1);
        let miny = a.y.min(b.y).min(c.y).floor().max(0.0) as i64;
        let maxy = (a.y.max(b.y).max(c.y).ceil() as i64).min(self.h as i64 - 1);
        if minx > maxx || miny > maxy {
            return;
        }
        for py in miny..=maxy {
            let fy = py as f32 + 0.5;
            for px in minx..=maxx {
                let fx = px as f32 + 0.5;
                let w0 = ((c.x - b.x) * (fy - b.y) - (c.y - b.y) * (fx - b.x)) * inv;
                let w1 = ((a.x - c.x) * (fy - c.y) - (a.y - c.y) * (fx - c.x)) * inv;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let z = w0 * a.z + w1 * b.z + w2 * c.z + zoff(w0, w1, w2);
                let i = py as usize * self.w + px as usize;
                if z > self.z[i] {
                    self.z[i] = z;
                    if let Some(slot) = self.id.get_mut(i) {
                        *slot = id;
                    }
                    let col = shade(w0, w1, w2);
                    self.put(
                        px as usize,
                        py as usize,
                        [to_u8(col[0]), to_u8(col[1]), to_u8(col[2])],
                    );
                }
            }
        }
    }

    /// Draws a line, depth-tested with `bias` (lines in front of or on the
    /// surface show; hidden ones do not). `bias = INFINITY` disables the test.
    pub fn line(&mut self, a: Sv, b: Sv, bias: f32, col: [u8; 3]) {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let steps = dx.abs().max(dy.abs()).ceil().max(1.0);
        if !steps.is_finite() || steps > 1e5 {
            return;
        }
        let n = steps as usize;
        for k in 0..=n {
            let t = k as f32 / steps;
            let x = a.x + dx * t;
            let y = a.y + dy * t;
            if x < 0.0 || y < 0.0 {
                continue;
            }
            let (xi, yi) = (x as usize, y as usize);
            if xi >= self.w || yi >= self.h {
                continue;
            }
            let z = a.z + (b.z - a.z) * t;
            let i = yi * self.w + xi;
            if z + bias >= self.z[i] {
                self.put(xi, yi, col);
            }
        }
    }

    /// A filled square of side `2r+1` centred on `p`, depth-tested.
    pub fn dot(&mut self, p: Sv, r: i64, bias: f32, col: [u8; 3]) {
        let (cx, cy) = (p.x as i64, p.y as i64);
        let ci = (cy.clamp(0, self.h as i64 - 1) as usize) * self.w
            + cx.clamp(0, self.w as i64 - 1) as usize;
        if p.z + bias < self.z[ci] {
            return;
        }
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
                    self.put(x as usize, y as usize, col);
                }
            }
        }
    }

    pub fn text(&mut self, x0: usize, y0: usize, scale: usize, s: &str, col: [u8; 3]) {
        let mut x = x0;
        for ch in s.chars() {
            let g = super::font::glyph(ch);
            for (r, bits) in g.iter().enumerate() {
                for cidx in 0..5 {
                    if bits & (1 << (4 - cidx)) != 0 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                let (px, py) = (x + cidx * scale + sx, y0 + r * scale + sy);
                                if px < self.w && py < self.h {
                                    self.put(px, py, col);
                                }
                            }
                        }
                    }
                }
            }
            x += 6 * scale;
        }
    }
}
