//! The foliage atlas of the `asset` trees: leaf shapes drawn by distance to
//! their outline, so the cut-outs have soft one-texel edges.

use super::noise::hash_u32;

type Px = [u8; 4];

struct Rand(u32, u32);

impl Rand {
    fn unit(&mut self) -> f32 {
        self.1 += 1;
        (hash_u32(self.0.wrapping_mul(0x9E37_79B1) ^ self.1) >> 8) as f32 / (1u32 << 24) as f32
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.unit()
    }
}

/// One quadrant of the atlas; coordinates in it run 0..1.
struct Canvas<'a> {
    px: &'a mut [Px],
    n: usize,
    at: [usize; 2],
    side: usize,
    /// Wrap around the quadrant instead of clipping at its edge.
    wrap: bool,
}

impl Canvas<'_> {
    /// A pointed leaf from `p` along `dir` (unit), `len` long and at most
    /// `2 * half` wide, in neutral green of brightness `tone` with a pale
    /// midrib; drawn over what is there.
    fn leaf(&mut self, p: [f32; 2], dir: [f32; 2], len: f32, half: f32, tone: f32, warm: f32) {
        let s = self.side as f32;
        let mid = [p[0] + 0.5 * len * dir[0], p[1] + 0.5 * len * dir[1]];
        let r = 0.5 * len + half + 2.0 / s;
        let lo = [0, 1].map(|k| ((mid[k] - r) * s).floor() as i64);
        let hi = [0, 1].map(|k| ((mid[k] + r) * s).ceil() as i64);
        for y in lo[1]..=hi[1] {
            for x in lo[0]..=hi[0] {
                let q = [(x as f32 + 0.5) / s - p[0], (y as f32 + 0.5) / s - p[1]];
                let t = (q[0] * dir[0] + q[1] * dir[1]) / len;
                let a = q[1] * dir[0] - q[0] * dir[1];
                if !(-0.05..=1.05).contains(&t) {
                    continue;
                }
                let t1 = t.clamp(0.0, 1.0);
                // Widest a third along, pointed at the tip.
                let w = half * 2.6 * t1.sqrt() * (1.0 - t1) * (1.0 + 0.55 * t1);
                let cover = ((w - a.abs()) * s + 0.5).clamp(0.0, 1.0);
                if cover <= 0.0 {
                    continue;
                }
                let side = self.side as i64;
                let (x, y) = if self.wrap {
                    (x.rem_euclid(side), y.rem_euclid(side))
                } else if (1..side - 1).contains(&x) && (1..side - 1).contains(&y) {
                    (x, y)
                } else {
                    continue;
                };
                // One half in light, one in shade, a pale rib between.
                let rib = 1.0 - (a.abs() * s / 1.3).min(1.0);
                let lit = if a > 0.0 { 1.0 } else { 0.86 };
                let v = tone * (lit * (0.82 + 0.18 * t1) + 0.16 * rib);
                let c = [v * (0.86 + 0.2 * warm), v, v * (0.74 - 0.14 * warm)];
                let i = (self.at[1] + y as usize) * self.n + self.at[0] + x as usize;
                let d = &mut self.px[i];
                for k in 0..3 {
                    let under = if d[3] == 0 {
                        c[k]
                    } else {
                        f32::from(d[k]) / 255.0
                    };
                    d[k] = ((under + (c[k] - under) * cover).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                }
                d[3] = d[3].max((cover * 255.0 + 0.5) as u8);
            }
        }
    }
}

fn sincos(t: f32) -> (f32, f32) {
    (libm::sinf(t), libm::cosf(t))
}

/// The atlas, `n` x `n` RGBA (sRGB), row-major from the top. Quarters: top
/// left a cluster of broad leaves; top right a pine spray, its stem from the
/// bottom middle up; bottom left opaque leaves; bottom right a palm frond,
/// its stem from the left middle to the right. Colours are neutral (see
/// [`super::NEUTRAL`]); texels outside a leaf carry a leaf colour too, so
/// filtering never pulls in a dark fringe.
pub fn foliage(n: u32) -> Vec<Px> {
    const TAU: f32 = std::f32::consts::TAU;
    let n = n.max(8) as usize & !1;
    let side = n / 2;
    let mut px = vec![[168u8, 186, 140, 0]; n * n];
    let mut quarter = |at: [usize; 2], wrap: bool, draw: &mut dyn FnMut(&mut Canvas)| {
        draw(&mut Canvas {
            px: &mut px,
            n,
            at,
            side,
            wrap,
        })
    };
    // Broad leaves: rings from the rim inwards, pointing out.
    quarter([0, 0], false, &mut |c| {
        let mut r = Rand(11, 0);
        for (ring, count) in [(0.27f32, 15u32), (0.18, 12), (0.09, 9), (0.0, 5)] {
            for i in 0..count {
                let a = TAU * (i as f32 + r.range(-0.3, 0.3)) / count as f32 + ring * 7.0;
                let d = ring + r.range(-0.03, 0.03);
                let (s, co) = sincos(a);
                let (s2, c2) = sincos(a + r.range(-0.55, 0.55));
                c.leaf(
                    [0.5 + d * co, 0.5 + d * s],
                    [c2, s2],
                    r.range(0.18, 0.235),
                    r.range(0.05, 0.064),
                    r.range(0.72, 1.0) * (1.0 - 0.5 * ring),
                    r.unit(),
                );
            }
        }
    });
    // A pine spray: twigs off a stem, needles off each.
    quarter([side, 0], false, &mut |c| {
        let mut r = Rand(23, 0);
        let twig = |c: &mut Canvas, r: &mut Rand, p: [f32; 2], a: f32, len: f32, tone: f32| {
            let (s, co) = sincos(a);
            let d = [co, s];
            let m = (len * 46.0) as u32 + 3;
            for i in 0..m {
                let t = i as f32 / m as f32;
                let q = [p[0] + d[0] * len * t, p[1] + d[1] * len * t];
                for h in [-1.0f32, 1.0] {
                    let (s, co) = sincos(a + h * r.range(0.5, 0.75));
                    let k = 0.085 * (1.0 - 0.45 * t);
                    c.leaf(
                        q,
                        [co, s],
                        k,
                        0.0095,
                        tone * r.range(0.72, 1.0),
                        r.unit() * 0.4,
                    );
                }
            }
            c.leaf(
                [p[0] + d[0] * len * 0.85, p[1] + d[1] * len * 0.85],
                d,
                0.09,
                0.012,
                tone,
                0.6,
            );
        };
        let up = -0.25 * TAU;
        let rows = 9;
        for i in 0..rows {
            let t = i as f32 / rows as f32;
            for h in [-1.0f32, 1.0] {
                let len = 0.37 * (1.0 - t * 0.85) * r.range(0.9, 1.05);
                let y = 0.93 - 0.76 * t;
                let a = up + h * r.range(0.85, 1.05);
                twig(c, &mut r, [0.5, y], a, len, 0.72 + 0.2 * t);
            }
        }
        twig(c, &mut r, [0.5, 0.98], up, 0.86, 0.95);
    });
    // Opaque leaves over a dark ground.
    quarter([0, side], true, &mut |c| {
        let mut r = Rand(37, 0);
        for y in 0..c.side {
            for x in 0..c.side {
                c.px[(c.at[1] + y) * c.n + c.at[0] + x] = [92, 108, 76, 255];
            }
        }
        for i in 0..150 {
            let (s, co) = sincos(r.range(0.0, TAU));
            let p = [r.unit(), r.unit()];
            let tone = 0.5 + 0.5 * i as f32 / 150.0;
            c.leaf(
                p,
                [co, s],
                r.range(0.15, 0.2),
                r.range(0.045, 0.058),
                tone * r.range(0.85, 1.0),
                r.unit(),
            );
        }
    });
    // A palm frond: narrow leaflets swept towards the tip.
    quarter([side, side], false, &mut |c| {
        let mut r = Rand(53, 0);
        let m = 30;
        for i in 0..m {
            let t = i as f32 / m as f32;
            for h in [-1.0f32, 1.0] {
                let a = h * (1.05 - 0.6 * t) + r.range(-0.05, 0.05);
                let (s, co) = sincos(a);
                // Long in the middle, short at both ends.
                let len = (0.2 + 1.1 * t.sqrt() * (1.0 - t)).min(0.52) * r.range(0.92, 1.0);
                let x = 0.02 + 0.84 * t;
                let len = len.min(0.47 / s.abs().max(0.2)).min((0.985 - x) / co);
                c.leaf(
                    [x, 0.5],
                    [co, s],
                    len,
                    0.024,
                    r.range(0.74, 1.0),
                    0.5 * r.unit(),
                );
            }
        }
        c.leaf([0.0, 0.5], [1.0, 0.0], 0.98, 0.012, 1.0, 1.0);
        c.leaf([0.72, 0.5], [1.0, 0.0], 0.26, 0.022, 0.95, 0.5);
    });
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarters_are_what_the_tree_expects() {
        let n = 128usize;
        let a = foliage(n as u32);
        assert_eq!(a, foliage(n as u32));
        let cover = |x0: usize, y0: usize| {
            let h = n / 2;
            let s: usize = (0..h * h)
                .filter(|i| a[(y0 + i / h) * n + x0 + i % h][3] > 127)
                .count();
            s as f32 / (h * h) as f32
        };
        assert_eq!(cover(0, n / 2), 1.0, "opaque leaves");
        for (x, y) in [(0, 0), (n / 2, 0), (n / 2, n / 2)] {
            let c = cover(x, y);
            assert!((0.25..0.85).contains(&c), "({x}, {y}): {c}");
        }
        // Nothing touches the border of a cut-out quarter: no bleeding.
        assert!((0..n / 2).all(|x| a[x][3] == 0 && a[x * n][3] == 0));
    }
}
