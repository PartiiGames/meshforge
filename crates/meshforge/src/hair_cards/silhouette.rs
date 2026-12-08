//! Silhouette match of cards against the strands they replace.
//!
//! Both are drawn as binary masks in orthographic views (along X, Y, Z and
//! the (1, 1, 1) diagonal) over one shared square frame: strands as lines
//! as thick as their diameter (at least one pixel), cards as filled
//! triangles (fully opaque; alpha textures are not applied). Reports the
//! intersection over union per view and the share of strand pixels the
//! cards cover.

use super::bake::CardTextures;
use super::{CardLod, StrandsRef};
use crate::math::{cross, dot, normalize, Point3, Vec3};

/// Result of [`compare`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Silhouette {
    /// Intersection over union per view.
    pub iou: Vec<f32>,
    /// Strand pixels covered by cards / strand pixels, per view.
    pub coverage: Vec<f32>,
    /// Mean of `iou`.
    pub mean_iou: f32,
    /// Mean of `coverage`.
    pub mean_coverage: f32,
}

/// View directions.
pub const VIEWS: [[f32; 3]; 4] = [
    [1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, 1.0],
    [1.0, 1.0, 1.0],
];

struct Frame {
    e1: Vec3,
    e2: Vec3,
    o: [f32; 2],
    px: f32,
    res: usize,
}

impl Frame {
    fn to_px(&self, p: Point3) -> [f32; 2] {
        [
            (dot(p, self.e1) - self.o[0]) / self.px,
            (dot(p, self.e2) - self.o[1]) / self.px,
        ]
    }
}

fn frame(dir: [f32; 3], pts: &[Point3], res: usize) -> Frame {
    let d = normalize(dir);
    let up = if d[1].abs() > 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let e1 = normalize(cross(up, d));
    let e2 = cross(d, e1);
    let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for &p in pts {
        let q = [dot(p, e1), dot(p, e2)];
        for k in 0..2 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-12) * 1.04;
    let c = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
    Frame {
        e1,
        e2,
        o: [c[0] - span * 0.5, c[1] - span * 0.5],
        px: span / res as f32,
        res,
    }
}

fn disc(mask: &mut [bool], res: usize, c: [f32; 2], r: f32) {
    let r = r.max(0.5);
    let (x0, x1) = (
        (c[0] - r).floor().max(0.0) as usize,
        ((c[0] + r).ceil() as isize).min(res as isize - 1),
    );
    let (y0, y1) = (
        (c[1] - r).floor().max(0.0) as usize,
        ((c[1] + r).ceil() as isize).min(res as isize - 1),
    );
    for y in y0 as isize..=y1 {
        for x in x0 as isize..=x1 {
            let (dx, dy) = (x as f32 + 0.5 - c[0], y as f32 + 0.5 - c[1]);
            if dx * dx + dy * dy <= r * r {
                mask[y as usize * res + x as usize] = true;
            }
        }
    }
}

fn fill_tri(mask: &mut [bool], res: usize, a: [f32; 2], b: [f32; 2], c: [f32; 2]) {
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area.abs() < 1e-12 {
        return;
    }
    let lo_x = a[0].min(b[0]).min(c[0]).floor().max(0.0) as usize;
    let hi_x = (a[0].max(b[0]).max(c[0]).ceil() as isize).min(res as isize - 1);
    let lo_y = a[1].min(b[1]).min(c[1]).floor().max(0.0) as usize;
    let hi_y = (a[1].max(b[1]).max(c[1]).ceil() as isize).min(res as isize - 1);
    let edge = |p: [f32; 2], q: [f32; 2], x: f32, y: f32| {
        (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])
    };
    for y in lo_y as isize..=hi_y {
        for x in lo_x as isize..=hi_x {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let (w0, w1, w2) = (edge(b, c, fx, fy), edge(c, a, fx, fy), edge(a, b, fx, fy));
            if (w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0) || (w0 <= 0.0 && w1 <= 0.0 && w2 <= 0.0) {
                mask[y as usize * res + x as usize] = true;
            }
        }
    }
}

/// Strand mask in one view.
fn strand_mask(s: &StrandsRef, fr: &Frame) -> Vec<bool> {
    let res = fr.res;
    let mut m = vec![false; res * res];
    for i in 0..s.len() {
        let pts = &s.positions[s.offsets[i] as usize..s.offsets[i + 1] as usize];
        let r = s.radius_of(i);
        let n = pts.len();
        for (j, w) in pts.windows(2).enumerate() {
            let (a, b) = (fr.to_px(w[0]), fr.to_px(w[1]));
            let f0 = j as f32 / (n - 1).max(1) as f32;
            let rad = (r[0] + (r[1] - r[0]) * f0) / fr.px;
            let steps = (((b[0] - a[0]).abs().max((b[1] - a[1]).abs())) * 2.0)
                .ceil()
                .max(1.0) as usize;
            for k in 0..=steps {
                let t = k as f32 / steps as f32;
                disc(
                    &mut m,
                    res,
                    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
                    rad,
                );
            }
        }
    }
    m
}

fn card_mask(c: &CardLod, fr: &Frame) -> Vec<bool> {
    let res = fr.res;
    let mut m = vec![false; res * res];
    for t in &c.triangles {
        let [a, b, d] = t.map(|v| fr.to_px(c.positions[v as usize]));
        fill_tri(&mut m, res, a, b, d);
    }
    m
}

/// Compares `cards` with `strands` at `res` x `res` pixels per view.
pub fn compare(strands: &StrandsRef, cards: &CardLod, res: u32) -> Silhouette {
    let res = res.clamp(16, 4096) as usize;
    let all: Vec<Point3> = strands
        .positions
        .iter()
        .chain(cards.positions.iter())
        .copied()
        .collect();
    let mut out = Silhouette::default();
    if all.is_empty() {
        return out;
    }
    for dir in VIEWS {
        let fr = frame(dir, &all, res);
        let a = strand_mask(strands, &fr);
        let b = card_mask(cards, &fr);
        let (mut inter, mut uni, mut na) = (0usize, 0usize, 0usize);
        for (x, y) in a.iter().zip(&b) {
            inter += (*x && *y) as usize;
            uni += (*x || *y) as usize;
            na += *x as usize;
        }
        out.iou.push(if uni > 0 {
            inter as f32 / uni as f32
        } else {
            1.0
        });
        out.coverage.push(if na > 0 {
            inter as f32 / na as f32
        } else {
            1.0
        });
    }
    let nv = out.iou.len() as f32;
    out.mean_iou = out.iou.iter().sum::<f32>() / nv;
    out.mean_coverage = out.coverage.iter().sum::<f32>() / nv;
    out
}

/// Card mask with the alpha texture applied: a pixel is covered where the
/// interpolated UV's alpha is at least `cutoff` (glTF alpha mask).
fn card_mask_textured(c: &CardLod, tex: &CardTextures, cutoff: f32, fr: &Frame) -> Vec<bool> {
    let res = fr.res;
    let mut m = vec![false; res * res];
    for t in &c.triangles {
        let [a, b, d] = t.map(|v| fr.to_px(c.positions[v as usize]));
        let [ua, ub, ud] = t.map(|v| c.uvs[v as usize]);
        let area = (b[0] - a[0]) * (d[1] - a[1]) - (b[1] - a[1]) * (d[0] - a[0]);
        if area.abs() < 1e-12 {
            continue;
        }
        let lo_x = a[0].min(b[0]).min(d[0]).floor().max(0.0) as usize;
        let hi_x = (a[0].max(b[0]).max(d[0]).ceil() as isize).min(res as isize - 1);
        let lo_y = a[1].min(b[1]).min(d[1]).floor().max(0.0) as usize;
        let hi_y = (a[1].max(b[1]).max(d[1]).ceil() as isize).min(res as isize - 1);
        let edge = |p: [f32; 2], q: [f32; 2], x: f32, y: f32| {
            (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])
        };
        for y in lo_y as isize..=hi_y {
            for x in lo_x as isize..=hi_x {
                let k = y as usize * res + x as usize;
                if m[k] {
                    continue;
                }
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let (w0, w1, w2) = (
                    edge(b, d, fx, fy) / area,
                    edge(d, a, fx, fy) / area,
                    edge(a, b, fx, fy) / area,
                );
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let uv = [
                    w0 * ua[0] + w1 * ub[0] + w2 * ud[0],
                    w0 * ua[1] + w1 * ub[1] + w2 * ud[1],
                ];
                if tex.alpha_at(uv) >= cutoff {
                    m[k] = true;
                }
            }
        }
    }
    m
}

/// Like [`compare`], with the cards' alpha texture applied at `cutoff`.
pub fn compare_textured(
    strands: &StrandsRef,
    cards: &CardLod,
    tex: &CardTextures,
    cutoff: f32,
    res: u32,
) -> Silhouette {
    let res = res.clamp(16, 4096) as usize;
    let all: Vec<Point3> = strands
        .positions
        .iter()
        .chain(cards.positions.iter())
        .copied()
        .collect();
    let mut out = Silhouette::default();
    if all.is_empty() {
        return out;
    }
    for dir in VIEWS {
        let fr = frame(dir, &all, res);
        let a = strand_mask(strands, &fr);
        let b = card_mask_textured(cards, tex, cutoff, &fr);
        let (mut inter, mut uni, mut na) = (0usize, 0usize, 0usize);
        for (x, y) in a.iter().zip(&b) {
            inter += (*x && *y) as usize;
            uni += (*x || *y) as usize;
            na += *x as usize;
        }
        out.iou.push(if uni > 0 {
            inter as f32 / uni as f32
        } else {
            1.0
        });
        out.coverage.push(if na > 0 {
            inter as f32 / na as f32
        } else {
            1.0
        });
    }
    let nv = out.iou.len() as f32;
    out.mean_iou = out.iou.iter().sum::<f32>() / nv;
    out.mean_coverage = out.coverage.iter().sum::<f32>() / nv;
    out
}

/// Result of [`compare_opacity`]: how well alpha-blended cards reproduce
/// the strands' fractional coverage, per view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Opacity {
    /// Mean absolute error of the cards' opacity against the strands'
    /// coverage, per view, over one mask that does not depend on the
    /// texture: pixels the strands or the card geometry touch (so two
    /// textures on the same cards are compared over the same pixels).
    pub mae: Vec<f32>,
    /// Mean of `opacity - coverage` over the same pixels (above zero: the
    /// cards are more opaque than the strands), per view.
    pub bias: Vec<f32>,
    /// Mean of `mae`.
    pub mean_mae: f32,
    /// Mean of `bias`.
    pub mean_bias: f32,
}

/// Strands' fractional coverage of each pixel: each strand contributes its
/// area (length x diameter) per pixel area, in steps of at most a quarter
/// pixel, combined as independent layers (`1 - prod(1 - c)`).
fn strand_fraction(s: &StrandsRef, fr: &Frame) -> Vec<f32> {
    let res = fr.res;
    let mut t = vec![1.0f32; res * res];
    for i in 0..s.len() {
        let pts = &s.positions[s.offsets[i] as usize..s.offsets[i + 1] as usize];
        let r = s.radius_of(i);
        let n = pts.len();
        for (j, w) in pts.windows(2).enumerate() {
            let (a, b) = (fr.to_px(w[0]), fr.to_px(w[1]));
            let f0 = (j as f32 + 0.5) / (n - 1).max(1) as f32;
            let dia = 2.0 * (r[0] + (r[1] - r[0]) * f0) / fr.px;
            let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            let steps = (len * 4.0).ceil().max(1.0) as usize;
            let c = (len / steps as f32 * dia).min(1.0);
            for k in 0..steps {
                let u = (k as f32 + 0.5) / steps as f32;
                let (x, y) = (a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u);
                if x < 0.0 || y < 0.0 || x >= res as f32 || y >= res as f32 {
                    continue;
                }
                let q = y as usize * res + x as usize;
                t[q] *= 1.0 - c;
            }
        }
    }
    t.iter().map(|v| 1.0 - v).collect()
}

/// Cards' opacity per pixel with alpha blending (`1 - prod(1 - alpha)`
/// over the card layers), area-averaged over `ss x ss` samples per pixel;
/// `tex` `None`: opaque cards.
fn card_opacity(c: &CardLod, tex: Option<&CardTextures>, fr: &Frame, ss: usize) -> Vec<f32> {
    let res = fr.res;
    let fine = res * ss;
    let mut t = vec![1.0f32; fine * fine];
    let s = ss as f32;
    for tri in &c.triangles {
        let [a, b, d] = tri.map(|v| {
            let p = fr.to_px(c.positions[v as usize]);
            [p[0] * s, p[1] * s]
        });
        let [ua, ub, ud] = tri.map(|v| c.uvs[v as usize]);
        let area = (b[0] - a[0]) * (d[1] - a[1]) - (b[1] - a[1]) * (d[0] - a[0]);
        if area.abs() < 1e-12 {
            continue;
        }
        let lo_x = a[0].min(b[0]).min(d[0]).floor().max(0.0) as usize;
        let hi_x = (a[0].max(b[0]).max(d[0]).ceil() as isize).min(fine as isize - 1);
        let lo_y = a[1].min(b[1]).min(d[1]).floor().max(0.0) as usize;
        let hi_y = (a[1].max(b[1]).max(d[1]).ceil() as isize).min(fine as isize - 1);
        let edge = |p: [f32; 2], q: [f32; 2], x: f32, y: f32| {
            (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])
        };
        for y in lo_y as isize..=hi_y {
            for x in lo_x as isize..=hi_x {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let (w0, w1, w2) = (
                    edge(b, d, fx, fy) / area,
                    edge(d, a, fx, fy) / area,
                    edge(a, b, fx, fy) / area,
                );
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let al = match tex {
                    None => 1.0,
                    Some(tx) => tx.alpha_at([
                        w0 * ua[0] + w1 * ub[0] + w2 * ud[0],
                        w0 * ua[1] + w1 * ub[1] + w2 * ud[1],
                    ]),
                };
                t[y as usize * fine + x as usize] *= 1.0 - al;
            }
        }
    }
    let mut out = vec![0.0f32; res * res];
    for y in 0..fine {
        for x in 0..fine {
            out[(y / ss) * res + x / ss] += (1.0 - t[y * fine + x]) / (ss * ss) as f32;
        }
    }
    out
}

/// Coverage accuracy: the cards' alpha-blended opacity (`tex`; `None`:
/// opaque cards) against the strands' fractional coverage, per pixel, at
/// `res` x `res` per view (cards area-sampled 4 x 4 per pixel), over the
/// pixels the strands or the card geometry touch. A flat texture can score
/// well on it: compare against flat and opaque controls.
pub fn compare_opacity(strands: &StrandsRef, cards: &CardLod, tex: Option<&CardTextures>, res: u32) -> Opacity {
    let res = res.clamp(16, 2048) as usize;
    let all: Vec<Point3> = strands
        .positions
        .iter()
        .chain(cards.positions.iter())
        .copied()
        .collect();
    let mut out = Opacity::default();
    if all.is_empty() {
        return out;
    }
    for dir in VIEWS {
        let fr = frame(dir, &all, res);
        let a = strand_fraction(strands, &fr);
        let b = card_opacity(cards, tex, &fr, 4);
        // The mask: strands or card geometry (opaque cards), whatever the
        // texture.
        let g = if tex.is_some() { card_opacity(cards, None, &fr, 4) } else { b.clone() };
        let (mut n, mut e, mut bias) = (0usize, 0.0f64, 0.0f64);
        for ((x, y), gm) in a.iter().zip(&b).zip(&g) {
            if *x > 0.0 || *gm > 0.0 {
                n += 1;
                e += (y - x).abs() as f64;
                bias += (y - x) as f64;
            }
        }
        let n = n.max(1) as f64;
        out.mae.push((e / n) as f32);
        out.bias.push((bias / n) as f32);
    }
    let nv = out.mae.len() as f32;
    out.mean_mae = out.mae.iter().sum::<f32>() / nv;
    out.mean_bias = out.bias.iter().sum::<f32>() / nv;
    out
}

/// One alpha-tested surface for [`compare_layers`]: triangles with UVs and
/// an alpha texture (`width x height`, row-major, top row first), drawn
/// where the sampled alpha is at least `cutoff`; `repeat` tiles the
/// texture (UVs outside 0..1 wrap), else they clamp.
#[derive(Clone, Copy, Debug)]
pub struct AlphaLayer<'a> {
    /// Vertex positions.
    pub positions: &'a [Point3],
    /// Triangles.
    pub triangles: &'a [[u32; 3]],
    /// UV per vertex.
    pub uvs: &'a [[f32; 2]],
    /// Alpha texels.
    pub alpha: &'a [u8],
    /// Texture width.
    pub width: u32,
    /// Texture height.
    pub height: u32,
    /// Alpha cutoff 0..=1.
    pub cutoff: f32,
    /// Tile the texture.
    pub repeat: bool,
}

impl AlphaLayer<'_> {
    fn alpha_at(&self, uv: [f32; 2]) -> f32 {
        let (w, h) = (self.width.max(1) as i64, self.height.max(1) as i64);
        let (mut x, mut y) = (
            (uv[0] * w as f32).floor() as i64,
            (uv[1] * h as f32).floor() as i64,
        );
        if self.repeat {
            x = x.rem_euclid(w);
            y = y.rem_euclid(h);
        } else {
            x = x.clamp(0, w - 1);
            y = y.clamp(0, h - 1);
        }
        self.alpha
            .get((y * w + x) as usize)
            .map_or(0.0, |&a| a as f32 / 255.0)
    }
}

fn layer_mask(l: &AlphaLayer, fr: &Frame, m: &mut [bool]) {
    let res = fr.res;
    for t in l.triangles {
        let [a, b, d] = t.map(|v| fr.to_px(l.positions[v as usize]));
        let [ua, ub, ud] = t.map(|v| l.uvs[v as usize]);
        let area = (b[0] - a[0]) * (d[1] - a[1]) - (b[1] - a[1]) * (d[0] - a[0]);
        if area.abs() < 1e-12 || !area.is_finite() {
            continue;
        }
        let lo_x = a[0].min(b[0]).min(d[0]).floor().max(0.0) as usize;
        let hi_x = (a[0].max(b[0]).max(d[0]).ceil() as isize).min(res as isize - 1);
        let lo_y = a[1].min(b[1]).min(d[1]).floor().max(0.0) as usize;
        let hi_y = (a[1].max(b[1]).max(d[1]).ceil() as isize).min(res as isize - 1);
        let edge = |p: [f32; 2], q: [f32; 2], x: f32, y: f32| {
            (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])
        };
        for y in lo_y as isize..=hi_y {
            for x in lo_x as isize..=hi_x {
                let k = y as usize * res + x as usize;
                if m[k] {
                    continue;
                }
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let (w0, w1, w2) = (
                    edge(b, d, fx, fy) / area,
                    edge(d, a, fx, fy) / area,
                    edge(a, b, fx, fy) / area,
                );
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let uv = [
                    w0 * ua[0] + w1 * ub[0] + w2 * ud[0],
                    w0 * ua[1] + w1 * ub[1] + w2 * ud[1],
                ];
                if l.alpha_at(uv) >= l.cutoff {
                    m[k] = true;
                }
            }
        }
    }
}

/// Silhouette of several alpha-tested layers together (fur shells and
/// fins, or cards) against the strands.
pub fn compare_layers(strands: &StrandsRef, layers: &[AlphaLayer], res: u32) -> Silhouette {
    let res = res.clamp(16, 4096) as usize;
    let all: Vec<Point3> = strands
        .positions
        .iter()
        .copied()
        .chain(layers.iter().flat_map(|l| l.positions.iter().copied()))
        .collect();
    let mut out = Silhouette::default();
    if all.is_empty() {
        return out;
    }
    for dir in VIEWS {
        let fr = frame(dir, &all, res);
        let a = strand_mask(strands, &fr);
        let mut b = vec![false; res * res];
        for l in layers {
            layer_mask(l, &fr, &mut b);
        }
        let (mut inter, mut uni, mut na) = (0usize, 0usize, 0usize);
        for (x, y) in a.iter().zip(&b) {
            inter += (*x && *y) as usize;
            uni += (*x || *y) as usize;
            na += *x as usize;
        }
        out.iou.push(if uni > 0 {
            inter as f32 / uni as f32
        } else {
            1.0
        });
        out.coverage.push(if na > 0 {
            inter as f32 / na as f32
        } else {
            1.0
        });
    }
    let nv = out.iou.len() as f32;
    out.mean_iou = out.iou.iter().sum::<f32>() / nv;
    out.mean_coverage = out.coverage.iter().sum::<f32>() / nv;
    out
}
