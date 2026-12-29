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

/// One triangle edge in canonical form: its endpoints sorted (by x, then
/// y), so both triangles sharing the edge evaluate the same function bit
/// for bit, with opposite signs (`flip`).
#[derive(Clone, Copy)]
struct Edge {
    px: f32,
    py: f32,
    dx: f32,
    dy: f32,
    /// -1 when the endpoints were swapped to sort them.
    flip: f32,
}

impl Edge {
    fn new(p: Sv, q: Sv) -> Edge {
        let (p, q, flip) = if (p.x, p.y) <= (q.x, q.y) {
            (p, q, 1.0)
        } else {
            (q, p, -1.0)
        };
        Edge {
            px: p.x,
            py: p.y,
            dx: q.x - p.x,
            dy: q.y - p.y,
            flip,
        }
    }

    /// Twice the signed area of (p, q, (x, y)) for the sorted endpoints.
    #[inline]
    fn eval(&self, x: f32, y: f32) -> f32 {
        self.dx * (y - self.py) - self.dy * (x - self.px)
    }
}

/// Twice the signed area of (p, q, (x, y)); `edge(p, q) == -edge(q, p)`
/// exactly.
#[cfg(test)]
fn edge(p: Sv, q: Sv, x: f32, y: f32) -> f32 {
    let e = Edge::new(p, q);
    e.flip * e.eval(x, y)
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
        zoff: impl FnMut(f32, f32, f32) -> f32,
        mut shade: impl FnMut(f32, f32, f32) -> Rgb,
    ) {
        self.raster(v, id, zoff, |a, b, c| Some((shade(a, b, c), 1.0)), false);
    }

    /// [`Canvas::triangle_zoff`] whose `shade` may cut a pixel out (`None`:
    /// nothing drawn there, no depth or id written), for alpha masks.
    pub fn triangle_cut(
        &mut self,
        v: [Sv; 3],
        id: u32,
        zoff: impl FnMut(f32, f32, f32) -> f32,
        mut shade: impl FnMut(f32, f32, f32) -> Option<Rgb>,
    ) {
        self.raster(v, id, zoff, |a, b, c| shade(a, b, c).map(|c| (c, 1.0)), false);
    }

    /// A see-through triangle: blended over the canvas with the opacity
    /// (0..=1) `shade` gives each pixel, where it is more than `bias` in
    /// front of what is drawn (so glass resting on a surface does not
    /// speckle along the contact), leaving the depth and id buffers alone
    /// (draw these after every opaque triangle, back to front).
    pub fn triangle_blend(
        &mut self,
        v: [Sv; 3],
        bias: f32,
        shade: impl FnMut(f32, f32, f32) -> Option<(Rgb, f32)>,
    ) {
        self.raster(v, NO_ID, |_, _, _| -bias, shade, true);
    }

    fn raster(
        &mut self,
        v: [Sv; 3],
        id: u32,
        mut zoff: impl FnMut(f32, f32, f32) -> f32,
        mut shade: impl FnMut(f32, f32, f32) -> Option<(Rgb, f32)>,
        blend: bool,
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
        // Edges opposite a, b, c. A pixel centre on an edge (value exactly
        // 0) goes to the triangle on the edge's positive side only (`own`):
        // the same as nudging the sample by (-0, +0) towards +y, so every
        // pixel of a closed fan of triangles is drawn exactly once, and the
        // ids do not depend on the drawing order.
        let edges = [Edge::new(b, c), Edge::new(c, a), Edge::new(a, b)];
        let sgn = area.signum();
        let own = edges.map(|e| e.flip * sgn > 0.0);
        let inv_k = edges.map(|e| e.flip * inv);
        for py in miny..=maxy {
            let fy = py as f32 + 0.5;
            for px in minx..=maxx {
                let fx = px as f32 + 0.5;
                // Edge functions evaluated the same way (bit for bit) by
                // both triangles sharing an edge, with opposite signs, so a
                // pixel centre on a shared edge belongs to exactly one of
                // them: no cracks for the background or a back face to
                // show through (the old `1 - w0 - w1` rounded both ways).
                let mut w = [0.0f32; 3];
                let mut inside = true;
                for k in 0..3 {
                    let e = edges[k].eval(fx, fy);
                    w[k] = e * inv_k[k];
                    if !(w[k] > 0.0 || (e == 0.0 && own[k])) {
                        inside = false;
                        break;
                    }
                }
                if !inside {
                    continue;
                }
                let [w0, w1, w2] = w;
                let z = w0 * a.z + w1 * b.z + w2 * c.z + zoff(w0, w1, w2);
                let i = py as usize * self.w + px as usize;
                if blend {
                    if z > self.z[i] {
                        let Some((col, a)) = shade(w0, w1, w2) else {
                            continue;
                        };
                        let j = i * 3;
                        for (px, &c) in self.rgb[j..j + 3].iter_mut().zip(&col) {
                            let dst = *px as f32 / 255.0;
                            *px = to_u8(c * a + dst * (1.0 - a));
                        }
                    }
                } else if z > self.z[i] {
                    let Some((col, _)) = shade(w0, w1, w2) else {
                        continue;
                    };
                    self.z[i] = z;
                    if let Some(slot) = self.id.get_mut(i) {
                        *slot = id;
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_edges_leave_no_cracks() {
        // Quads split along diagonals of many slopes: every pixel centre
        // inside the quad is covered (the old rasteriser missed pixel
        // centres lying exactly on some diagonals).
        for (w, h) in [
            (5.0f32, 3.0f32),
            (7.0, 2.0),
            (3.3, 4.7),
            (1.0, 1.0),
            (9.0, 6.0),
        ] {
            let mut cv = Canvas::new(200, 200, [0, 0, 0]).with_ids();
            let s = 160.0 / w.max(h);
            let (x0, y0) = (100.0 - w * s / 2.0, 100.0 - h * s / 2.0);
            let p = |x: f32, y: f32| Sv {
                x: x0 + x * s,
                y: y0 + y * s,
                z: 0.0,
            };
            let (a, b, c, d) = (p(0.0, 0.0), p(w, 0.0), p(w, h), p(0.0, h));
            cv.triangle_id([a, b, c], 1, |_, _, _| [1.0; 3]);
            cv.triangle_id([a, c, d], 2, |_, _, _| [1.0; 3]);
            for y in 0..200 {
                for x in 0..200 {
                    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let inside = fx > a.x && fx < c.x && fy > a.y && fy < c.y;
                    if inside {
                        assert_ne!(cv.id[y * 200 + x], NO_ID, "{w}x{h}: crack at {x},{y}");
                    }
                }
            }
        }
        assert_eq!(
            edge(
                Sv {
                    x: 0.3,
                    y: 0.1,
                    z: 0.0
                },
                Sv {
                    x: 7.7,
                    y: 3.9,
                    z: 0.0
                },
                2.5,
                1.5
            ),
            -edge(
                Sv {
                    x: 7.7,
                    y: 3.9,
                    z: 0.0
                },
                Sv {
                    x: 0.3,
                    y: 0.1,
                    z: 0.0
                },
                2.5,
                1.5
            )
        );
    }

    #[test]
    fn shared_edge_pixels_are_drawn_once() {
        // A fan of 8 triangles around a vertex on a pixel centre, edges
        // through many pixel centres (axis-aligned and diagonal): every
        // pixel is covered by exactly one triangle, so ids do not depend
        // on the drawing order.
        let c = Sv {
            x: 50.5,
            y: 50.5,
            z: 0.0,
        };
        let ring: Vec<Sv> = [
            (90.5, 50.5),
            (90.5, 90.5),
            (50.5, 90.5),
            (10.5, 90.5),
            (10.5, 50.5),
            (10.5, 10.5),
            (50.5, 10.5),
            (90.5, 10.5),
        ]
        .iter()
        .map(|&(x, y)| Sv { x, y, z: 0.0 })
        .collect();
        let mut count = vec![0u32; 100 * 100];
        for k in 0..8 {
            let mut cv = Canvas::new(100, 100, [0, 0, 0]).with_ids();
            // Alternate the winding: the rule must not depend on it.
            let t = if k % 2 == 0 {
                [c, ring[k], ring[(k + 1) % 8]]
            } else {
                [c, ring[(k + 1) % 8], ring[k]]
            };
            cv.triangle_id(t, k as u32, |_, _, _| [1.0; 3]);
            for (n, &id) in count.iter_mut().zip(&cv.id) {
                *n += (id != NO_ID) as u32;
            }
        }
        for y in 0..100 {
            for x in 0..100 {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let inside = fx > 10.5 && fx < 90.5 && fy > 10.5 && fy < 90.5;
                let n = count[y * 100 + x];
                assert!(n <= 1, "pixel {x},{y} drawn {n} times");
                if inside {
                    assert_eq!(n, 1, "pixel {x},{y} not drawn");
                }
            }
        }
    }
}
