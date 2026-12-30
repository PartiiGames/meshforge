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

    /// Takes pixels of the row `y` off both ends of `lo..=hi` where `eval`
    /// times `side` (1 or -1) is negative: they are outside. Where the edge
    /// crosses the row is only a guess, with a pixel to spare, and the first
    /// pixel left out is tried: along a row `eval` only rises or only falls,
    /// rounding included, so all beyond it are outside too.
    fn narrow(&self, y: f32, side: f32, lo: &mut i64, hi: &mut i64) {
        let out = |x: i64| self.eval(x as f32 + 0.5, y) * side < 0.0;
        let at = self.px + self.dx * (y - self.py) / self.dy - 0.5;
        if self.dy * side < 0.0 {
            let l = (at.floor() as i64).saturating_sub(1).min(*hi + 1);
            if l > *lo && out(l - 1) {
                *lo = l;
            }
        } else {
            let h = (at.ceil() as i64).saturating_add(1).max(*lo - 1);
            if h < *hi && out(h + 1) {
                *hi = h;
            }
        }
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

/// Calls `f(x, y, weights)` for each pixel of a `w` x `h` canvas whose centre
/// is in the triangle `v`, row by row.
fn pixels(w: usize, h: usize, v: [Sv; 3], mut f: impl FnMut(usize, usize, [f32; 3])) {
    let [a, b, c] = v;
    let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    if !area.is_finite() || area.abs() < 1e-12 {
        return;
    }
    let inv = 1.0 / area;
    let minx = a.x.min(b.x).min(c.x).floor().max(0.0) as i64;
    let maxx = (a.x.max(b.x).max(c.x).ceil() as i64).min(w as i64 - 1);
    let miny = a.y.min(b.y).min(c.y).floor().max(0.0) as i64;
    let maxy = (a.y.max(b.y).max(c.y).ceil() as i64).min(h as i64 - 1);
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
        let (mut lo, mut hi) = (minx, maxx);
        for e in &edges {
            e.narrow(fy, e.flip * sgn, &mut lo, &mut hi);
        }
        for px in lo..=hi {
            let fx = px as f32 + 0.5;
            // Edge functions evaluated the same way (bit for bit) by
            // both triangles sharing an edge, with opposite signs, so a
            // pixel centre on a shared edge belongs to exactly one of
            // them: no cracks for the background or a back face to
            // show through (the old `1 - w0 - w1` rounded both ways).
            let mut w = [0.0f32; 3];
            let inside = (0..3).all(|k| {
                let e = edges[k].eval(fx, fy);
                w[k] = e * inv_k[k];
                w[k] > 0.0 || (e == 0.0 && own[k])
            });
            if inside {
                f(px as usize, py as usize, w);
            }
        }
    }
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
        self.raster(
            v,
            id,
            zoff,
            |a, b, c| shade(a, b, c).map(|c| (c, 1.0)),
            false,
        );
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

    /// Colours the pixels where `id`, drawn as `v` before, won the depth
    /// test (`None`: left as it is). Depth and ids stay as they are.
    pub fn paint(
        &mut self,
        v: [Sv; 3],
        id: u32,
        mut shade: impl FnMut(f32, f32, f32) -> Option<Rgb>,
    ) {
        pixels(self.w, self.h, v, |x, y, [w0, w1, w2]| {
            if self.id[y * self.w + x] == id {
                if let Some(c) = shade(w0, w1, w2) {
                    self.put(x, y, c.map(to_u8));
                }
            }
        });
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
        pixels(self.w, self.h, v, |px, py, [w0, w1, w2]| {
            let z = w0 * a.z + w1 * b.z + w2 * c.z + zoff(w0, w1, w2);
            let i = py * self.w + px;
            let front = z > self.z[i];
            let Some((col, a)) = front.then(|| shade(w0, w1, w2)).flatten() else {
                return;
            };
            if blend {
                let j = i * 3;
                for (px, &c) in self.rgb[j..j + 3].iter_mut().zip(&col) {
                    let dst = *px as f32 / 255.0;
                    *px = to_u8(c * a + dst * (1.0 - a));
                }
                return;
            }
            self.z[i] = z;
            if let Some(slot) = self.id.get_mut(i) {
                *slot = id;
            }
            self.put(px, py, col.map(to_u8));
        });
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

    /// What a triangle of the random scenes does with its pixels.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Kind {
        Solid,
        /// Cut out in stripes.
        Cut,
        /// Pushed back by an amount that differs from pixel to pixel.
        Offset,
        Glass,
    }

    fn hole(w: [f32; 3]) -> bool {
        (w[0] * 7.0) as i32 % 2 == 1
    }

    fn colour(id: usize, w: [f32; 3]) -> Rgb {
        [
            w[0],
            w[1] * 0.5 + 0.1 * (id % 5) as f32,
            (id * 37 % 101) as f32 / 100.0,
        ]
    }

    fn offset(k: Kind, w: [f32; 3]) -> f32 {
        if k == Kind::Offset {
            0.25 - 0.5 * w[1]
        } else {
            0.0
        }
    }

    /// The plain way: every pixel of the box tried, every hit coloured at
    /// once.
    fn plain(cv: &mut Canvas, v: [Sv; 3], id: usize, k: Kind) {
        let [a, b, c] = v;
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if !area.is_finite() || area.abs() < 1e-12 {
            return;
        }
        let ends = |f: fn(&Sv) -> f32, n: usize| {
            let (lo, hi) = v
                .iter()
                .map(f)
                .fold((f32::MAX, f32::MIN), |(l, h), x| (l.min(x), h.max(x)));
            lo.floor().max(0.0) as i64..=(hi.ceil() as i64).min(n as i64 - 1)
        };
        for y in ends(|p| p.y, cv.h) {
            for x in ends(|p| p.x, cv.w) {
                let mut w = [0.0f32; 3];
                let mut inside = true;
                for (n, (p, q)) in [(b, c), (c, a), (a, b)].into_iter().enumerate() {
                    let e = Edge::new(p, q);
                    let at = e.eval(x as f32 + 0.5, y as f32 + 0.5);
                    w[n] = at * (e.flip * (1.0 / area));
                    inside &= w[n] > 0.0 || (at == 0.0 && e.flip * area.signum() > 0.0);
                }
                let i = y as usize * cv.w + x as usize;
                let z = w[0] * a.z + w[1] * b.z + w[2] * c.z + offset(k, w);
                if !inside
                    || (k == Kind::Cut && hole(w))
                    || z.partial_cmp(&cv.z[i]) != Some(std::cmp::Ordering::Greater)
                {
                    continue;
                }
                let col = colour(id, w);
                let mut px = col.map(to_u8);
                if k == Kind::Glass {
                    for (n, p) in px.iter_mut().enumerate() {
                        *p = to_u8(col[n] * 0.4 + cv.rgb[i * 3 + n] as f32 / 255.0 * (1.0 - 0.4));
                    }
                } else {
                    (cv.z[i], cv.id[i]) = (z, id as u32);
                }
                cv.put(x as usize, y as usize, px);
            }
        }
    }

    #[test]
    fn colouring_only_what_is_seen_changes_nothing() {
        const N: usize = 48;
        let mut seed = 7u32;
        let mut rnd = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        let (mut ties, mut holes, mut hidden) = (0, 0, 0);
        for scene in 0..3000 {
            // Points on pixel centres and corners (edges and pixels that
            // coincide), anywhere, or far off the canvas; few depths, so
            // that many faces lie in one plane.
            let grid = scene % 3;
            let mut tris: Vec<([Sv; 3], Kind)> = Vec::new();
            for _ in 0..1 + rnd(12) {
                let mut p = |_| {
                    let mut at = || match grid {
                        0 => rnd(2 * N as u32 + 9) as f32 * 0.5 - 2.0,
                        1 => rnd(1 << 20) as f32 / (1 << 20) as f32 * 60.0 - 6.0,
                        _ => rnd(1 << 20) as f32 / 97.0 - 5000.0,
                    };
                    let (x, y) = (at(), at());
                    Sv {
                        x,
                        y,
                        z: rnd(3) as f32,
                    }
                };
                let mut v = [p(0), p(1), p(2)];
                let old = tris.get(rnd(8) as usize).map(|t| t.0);
                match (rnd(6), old) {
                    // The same triangle again, turned round or not.
                    (0, Some(o)) => v = o,
                    (1, Some(o)) => v = [o[1], o[0], o[2]],
                    // Another on one of its edges.
                    (2, Some(o)) => (v[0], v[1]) = (o[1], o[0]),
                    // A sliver.
                    (3, _) => {
                        v[2] = Sv {
                            x: v[1].x + 0.01,
                            ..v[1]
                        }
                    }
                    // Flat to the screen.
                    (4, _) => v.iter_mut().for_each(|p| p.z = 1.0),
                    _ => {}
                }
                tris.push((
                    v,
                    [
                        Kind::Solid,
                        Kind::Solid,
                        Kind::Cut,
                        Kind::Offset,
                        Kind::Glass,
                    ][rnd(5) as usize],
                ));
            }
            // Glass comes last, as in a picture.
            tris.sort_by_key(|t| t.1 == Kind::Glass);
            let new = || Canvas::new(N, N, [9, 9, 9]).with_ids();
            let (mut want, mut got) = (new(), new());
            for (id, &(v, k)) in tris.iter().enumerate() {
                plain(&mut want, v, id, k);
            }
            let solid = tris.iter().enumerate().filter(|t| t.1 .1 != Kind::Glass);
            for (id, &(v, k)) in solid.clone() {
                let zoff = |a, b, c| offset(k, [a, b, c]);
                if k == Kind::Cut {
                    got.triangle_cut(v, id as u32, zoff, |a, b, c| {
                        (!hole([a, b, c])).then_some([0.0; 3])
                    });
                } else {
                    got.triangle_zoff(v, id as u32, zoff, |_, _, _| [0.0; 3]);
                }
            }
            for (id, &(v, _)) in solid {
                got.paint(v, id as u32, |a, b, c| Some(colour(id, [a, b, c])));
                hidden += usize::from(!got.id.contains(&(id as u32)));
            }
            for (id, &(v, _)) in tris.iter().enumerate().filter(|t| t.1 .1 == Kind::Glass) {
                got.triangle_blend(v, 0.0, |a, b, c| Some((colour(id, [a, b, c]), 0.4)));
            }
            assert_eq!(want.id, got.id, "scene {scene}: {tris:?}");
            assert_eq!(want.rgb, got.rgb, "scene {scene}: {tris:?}");
            let bits = |c: &Canvas| c.z.iter().map(|z| z.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&want), bits(&got), "scene {scene}: {tris:?}");
            let same = |a: &[Sv; 3], b: &[Sv; 3]| {
                a.iter()
                    .zip(b)
                    .all(|(p, q)| (p.x, p.y, p.z) == (q.x, q.y, q.z))
            };
            ties += (1..tris.len())
                .filter(|&i| tris[..i].iter().any(|t| same(&t.0, &tris[i].0)))
                .count();
            holes += tris.iter().filter(|t| t.1 == Kind::Cut).count();
        }
        // The scenes hold what they are for.
        assert!(
            ties > 100 && holes > 1000 && hidden > 100,
            "{ties} {holes} {hidden}"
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
