//! Alpha-aware hair metrics: scalp coverage as the alpha-tested cards
//! actually draw it (a fragment covers only where the atlas alpha passes
//! the material's cutoff), the parting and hairline bands with their bare
//! "speckles", and stray cards measured against the hair's own mass.
//!
//! These judge any card mesh with atlas UVs and its texture: ours, or
//! another tool's bake, through the same rasteriser.

use super::geom::{bbox, closest_on_tri, dist, Grid};
use super::metrics::card_ids;
use super::raster::{raster, Frame, View, ZBuf};
use super::{Scalp, TriSurface};
use crate::math::{add, scale, sub, Point3};

/// An RGBA8 texture (row 0 at the top, glTF UVs: v down).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Texture {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// RGBA bytes, row-major.
    pub rgba: Vec<u8>,
}

impl Texture {
    /// Bilinear sample of channel `c` (0..=3) at `uv` (clamped), 0..1.
    pub fn sample(&self, uv: [f32; 2], c: usize) -> f32 {
        if self.width == 0 || self.height == 0 {
            return 1.0;
        }
        let (w, h) = (self.width as usize, self.height as usize);
        let x = (uv[0].clamp(0.0, 1.0) * w as f32 - 0.5).max(0.0);
        let y = (uv[1].clamp(0.0, 1.0) * h as f32 - 0.5).max(0.0);
        let (x0, y0) = ((x as usize).min(w - 1), (y as usize).min(h - 1));
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let px = |xx: usize, yy: usize| self.rgba[(yy * w + xx) * 4 + c] as f32 / 255.0;
        let a = px(x0, y0) + (px(x1, y0) - px(x0, y0)) * fx;
        let b = px(x0, y1) + (px(x1, y1) - px(x0, y1)) * fx;
        a + (b - a) * fy
    }

    /// Alpha at `uv`.
    pub fn alpha(&self, uv: [f32; 2]) -> f32 {
        self.sample(uv, 3)
    }
}

/// Cards with UVs and (optionally) their alpha texture.
#[derive(Clone, Copy, Debug)]
pub struct TexturedCards<'a> {
    /// Vertex positions.
    pub positions: &'a [Point3],
    /// Triangles.
    pub triangles: &'a [[u32; 3]],
    /// UVs per vertex.
    pub uvs: &'a [[f32; 2]],
    /// Alpha texture (`None`: opaque cards).
    pub texture: Option<&'a Texture>,
    /// Alpha-test cutoff (glTF `alphaCutoff`, 0.5 by default; hlab 0.33).
    pub cutoff: f32,
}

/// Bare scalp in one band (or a whole view).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BandCoverage {
    /// Scalp pixels that want hair.
    pub wanted_px: u32,
    /// Of those, pixels where no card fragment passes the alpha test.
    pub bare_px: u32,
    /// `bare_px / wanted_px`, %.
    pub bare_pct: f32,
    /// Mean light through the cards to the scalp (product of `1 - alpha`
    /// over the fragments in front), % (blended look).
    pub see_through_pct: f32,
    /// Bare clusters (4-connected) of at least 2 pixels: the speckles.
    pub speckles: u32,
    /// Bare area, mm^2.
    pub bare_mm2: f32,
}

/// Alpha-aware coverage report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlphaCoverage {
    /// Pixels per side.
    pub res: u32,
    /// Pixel size, mm.
    pub mm_per_px: f32,
    /// Per view: (name, coverage).
    pub views: Vec<(&'static str, BandCoverage)>,
    /// All views together.
    pub total: BandCoverage,
    /// Parting band (the scalp's parting mask >= 0.5), top view.
    pub parting: BandCoverage,
    /// Hairline band (wanted coverage >= 0.5 within the band width of its
    /// 0.5 contour), front, side and top views.
    pub hairline: BandCoverage,
    /// Where the hairline band is bare: (view, scalp point), at most
    /// [`HAIRLINE_BARE_KEEP`] (diagnostics).
    pub hairline_bare: Vec<(&'static str, Point3)>,
    /// Where any view is bare: (view, scalp point), at most
    /// [`HAIRLINE_BARE_KEEP`] per view (diagnostics).
    pub bare: Vec<(&'static str, Point3)>,
    /// Per view: hairline band coverage (front, side, top).
    pub hairline_views: Vec<(&'static str, BandCoverage)>,
}

/// How many bare hairline points an [`AlphaCoverage`] keeps.
pub const HAIRLINE_BARE_KEEP: usize = 400;

/// Per-vertex hairline band mask: wanted coverage >= 0.5 and within
/// `width` (metres) of the coverage's 0.5 contour.
pub fn hairline_band(scalp: &Scalp, width: f32) -> Vec<f32> {
    let mut contour: Vec<Point3> = Vec::new();
    for t in &scalp.triangles {
        let p = t.map(|v| scalp.positions[v as usize]);
        let c = t.map(|v| scalp.coverage_at(v as usize));
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            if (c[a] - 0.5) * (c[b] - 0.5) < 0.0 {
                let f = (0.5 - c[a]) / (c[b] - c[a]);
                contour.push(add(p[a], scale(sub(p[b], p[a]), f)));
            }
        }
    }
    if contour.is_empty() {
        return vec![0.0; scalp.positions.len()];
    }
    let boxes: Vec<(Point3, Point3)> = contour.iter().map(|p| (*p, *p)).collect();
    let grid = Grid::build(&boxes, width);
    let mut buf = Vec::new();
    scalp
        .positions
        .iter()
        .enumerate()
        .map(|(v, &p)| {
            if scalp.coverage_at(v) < 0.5 {
                return 0.0;
            }
            grid.query(sub(p, [width; 3]), add(p, [width; 3]), &mut buf);
            if buf.iter().any(|&i| dist(contour[i as usize], p) <= width) {
                1.0
            } else {
                0.0
            }
        })
        .collect()
}

/// Bare 4-connected clusters of at least 2 pixels in `mask` (res x res).
fn clusters(mask: &[bool], res: usize) -> u32 {
    let mut seen = vec![false; mask.len()];
    let mut n = 0;
    let mut stack = Vec::new();
    for s in 0..mask.len() {
        if !mask[s] || seen[s] {
            continue;
        }
        let mut size = 0;
        seen[s] = true;
        stack.push(s);
        while let Some(k) = stack.pop() {
            size += 1;
            let (x, y) = (k % res, k / res);
            let mut nb = [usize::MAX; 4];
            if x > 0 {
                nb[0] = k - 1;
            }
            if x + 1 < res {
                nb[1] = k + 1;
            }
            if y > 0 {
                nb[2] = k - res;
            }
            if y + 1 < res {
                nb[3] = k + res;
            }
            for j in nb {
                if j != usize::MAX && mask[j] && !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        if size >= 2 {
            n += 1;
        }
    }
    n
}

#[derive(Default)]
struct Acc {
    wanted: u32,
    bare: u32,
    see: f64,
    speckles: u32,
    area: f64,
}

impl Acc {
    fn add(&mut self, o: &Acc) {
        self.wanted += o.wanted;
        self.bare += o.bare;
        self.see += o.see;
        self.speckles += o.speckles;
        self.area += o.area;
    }
    fn report(&self) -> BandCoverage {
        BandCoverage {
            wanted_px: self.wanted,
            bare_px: self.bare,
            bare_pct: 100.0 * self.bare as f32 / self.wanted.max(1) as f32,
            see_through_pct: (100.0 * self.see / self.wanted.max(1) as f64) as f32,
            speckles: self.speckles,
            bare_mm2: self.area as f32,
        }
    }
}

/// Alpha-tested scalp coverage in front, side, back and top rasters of
/// `res` pixels framed on the scalp, with the parting and hairline bands
/// (`band_width` metres for the hairline).
pub fn alpha_coverage(scalp: &Scalp, head: Option<&TriSurface>, cards: &TexturedCards, res: usize, band_width: f32) -> AlphaCoverage {
    let (lo, hi) = bbox(scalp.positions.iter().copied());
    let c = scale(add(lo, hi), 0.5);
    let e = sub(hi, lo);
    let half = (0.5 * e[0].max(e[1]).max(e[2]) * 1.08).max(1e-3);
    let hair_band = hairline_band(scalp, band_width);
    let mut rep = AlphaCoverage {
        res: res as u32,
        ..Default::default()
    };
    let mut total = Acc::default();
    let mut part = Acc::default();
    let mut hl = Acc::default();
    for view in [View::Front, View::Side, View::Back, View::Top] {
        let fr = Frame::new(view, c, half, res);
        rep.mm_per_px = 2.0 * half / res as f32 * 1e3;
        let px_mm2 = (fr.pixel_area() * 1e6) as f64;
        let mut base = ZBuf::new(res);
        if let Some(h) = head {
            base.draw(&fr, &h.positions, &h.triangles, 1, 0.0);
        }
        base.draw(&fr, &scalp.positions, &scalp.triangles, 2, 0.0001);
        let mut covered = vec![false; res * res];
        let mut trans = vec![1.0f32; res * res];
        for t in cards.triangles {
            let p = t.map(|v| cards.positions[v as usize]);
            let uv = t.map(|v| cards.uvs.get(v as usize).copied().unwrap_or([0.0; 2]));
            raster(&fr, p, |x, y, z, b| {
                let k = y * res + x;
                if base.tag[k] != 2 || z <= base.z[k] - 0.0001 {
                    return;
                }
                let a = match cards.texture {
                    Some(tex) => {
                        let u = [
                            b[0] * uv[0][0] + b[1] * uv[1][0] + b[2] * uv[2][0],
                            b[0] * uv[0][1] + b[1] * uv[1][1] + b[2] * uv[2][1],
                        ];
                        tex.alpha(u)
                    }
                    None => 1.0,
                };
                if a >= cards.cutoff {
                    covered[k] = true;
                }
                trans[k] *= 1.0 - a.clamp(0.0, 1.0);
            });
        }
        let interp = |k: usize, f: &dyn Fn(usize) -> f32| -> f32 {
            let t = scalp.triangles[base.id[k] as usize];
            let b = base.bary[k];
            b[0] * f(t[0] as usize) + b[1] * f(t[1] as usize) + b[2] * f(t[2] as usize)
        };
        let mut v_acc = Acc::default();
        let mut p_acc = Acc::default();
        let mut h_acc = Acc::default();
        let mut bare_all = vec![false; res * res];
        let mut bare_p = vec![false; res * res];
        let mut bare_h = vec![false; res * res];
        for k in 0..res * res {
            if base.tag[k] != 2 || interp(k, &|v| scalp.coverage_at(v)) < 0.5 {
                continue;
            }
            let bare = !covered[k];
            let see = trans[k] as f64;
            v_acc.wanted += 1;
            v_acc.see += see;
            if bare {
                v_acc.bare += 1;
                bare_all[k] = true;
                if (v_acc.bare as usize) <= HAIRLINE_BARE_KEEP {
                    let q = [0, 1, 2].map(|c| interp(k, &|v| scalp.positions[v][c]));
                    rep.bare.push((view.name(), q));
                }
            }
            let in_part = view == View::Top
                && scalp
                    .parting
                    .as_ref()
                    .is_some_and(|m| interp(k, &|v| m.get(v).copied().unwrap_or(0.0)) >= 0.5);
            if in_part {
                p_acc.wanted += 1;
                p_acc.see += see;
                if bare {
                    p_acc.bare += 1;
                    bare_p[k] = true;
                }
            }
            let in_hair = view != View::Back && interp(k, &|v| hair_band[v]) >= 0.5;
            if in_hair {
                h_acc.wanted += 1;
                h_acc.see += see;
                if bare {
                    h_acc.bare += 1;
                    bare_h[k] = true;
                    if rep.hairline_bare.len() < HAIRLINE_BARE_KEEP {
                        let q = [0, 1, 2].map(|c| interp(k, &|v| scalp.positions[v][c]));
                        rep.hairline_bare.push((view.name(), q));
                    }
                }
            }
        }
        v_acc.speckles = clusters(&bare_all, res);
        p_acc.speckles = clusters(&bare_p, res);
        h_acc.speckles = clusters(&bare_h, res);
        for a in [&mut v_acc, &mut p_acc, &mut h_acc] {
            a.area = a.bare as f64 * px_mm2;
        }
        rep.views.push((view.name(), v_acc.report()));
        if view != View::Back {
            rep.hairline_views.push((view.name(), h_acc.report()));
        }
        total.add(&v_acc);
        part.add(&p_acc);
        hl.add(&h_acc);
    }
    rep.total = total.report();
    rep.parting = part.report();
    rep.hairline = hl.report();
    rep
}

/// Stray cards against the hair's own mass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MassStrays {
    /// Cards measured.
    pub cards: u32,
    /// Cards with a vertex more than the bound from every other card.
    pub stray_cards: u32,
    /// Bound used, mm.
    pub bound_mm: f32,
    /// Farthest vertex from the mass, mm (capped at 60).
    pub max_off_mm: f32,
}

/// Cards with a vertex more than `bound` (metres) from every other card's
/// triangles (hlab's "off the hair's mass" stray test). Distances are
/// searched up to 60 mm.
pub fn mass_strays(pos: &[Point3], tris: &[[u32; 3]], bound: f32) -> MassStrays {
    let (ids, n) = card_ids(pos.len(), tris);
    let boxes: Vec<(Point3, Point3)> = tris.iter().map(|t| bbox(t.map(|v| pos[v as usize]))).collect();
    let grid = Grid::build(&boxes, 0.006);
    let mut vcard = vec![u32::MAX; pos.len()];
    for (t, &id) in tris.iter().zip(&ids) {
        for &v in t {
            vcard[v as usize] = id;
        }
    }
    let mut worst = vec![0.0f32; n as usize];
    let mut buf = Vec::new();
    let cap = 0.06f32;
    for (v, &p) in pos.iter().enumerate() {
        let id = vcard[v];
        if id == u32::MAX {
            continue;
        }
        let mut r = 0.004f32;
        let mut best = f32::INFINITY;
        while r <= cap * 2.0 {
            grid.query(sub(p, [r; 3]), add(p, [r; 3]), &mut buf);
            for &ti in buf.iter() {
                if ids[ti as usize] == id {
                    continue;
                }
                let q = tris[ti as usize].map(|x| pos[x as usize]);
                let (c, _) = closest_on_tri(p, q[0], q[1], q[2]);
                best = best.min(dist(c, p));
            }
            if best <= r {
                break;
            }
            r *= 2.0;
        }
        let w = &mut worst[id as usize];
        *w = w.max(best.min(cap));
    }
    MassStrays {
        cards: n,
        stray_cards: worst.iter().filter(|&&w| w > bound).count() as u32,
        bound_mm: bound * 1e3,
        max_off_mm: worst.iter().fold(0.0f32, |a, &b| a.max(b)) * 1e3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;

    fn sphere_scalp() -> (Scalp, TriSurface) {
        let t = Mesh::uv_sphere(0.1, 48, 24).to_tri_mesh();
        let s = TriSurface {
            positions: t.positions.clone(),
            triangles: t.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
        };
        let scalp = Scalp {
            positions: s.positions.clone(),
            triangles: s.triangles.clone(),
            coverage: s.positions.iter().map(|p| ((p[1] / 0.1 - 0.2) * 3.0).clamp(0.0, 1.0)).collect(),
            parting: Some(s.positions.iter().map(|p| if p[0].abs() < 0.01 && p[1] > 0.0 { 1.0 } else { 0.0 }).collect()),
            ..Default::default()
        };
        (scalp, s)
    }

    fn lid(y: f32, half: f32) -> (Vec<Point3>, Vec<[u32; 3]>, Vec<[f32; 2]>) {
        (
            vec![[-half, y, -half], [half, y, -half], [half, y, half], [-half, y, half]],
            vec![[0, 1, 2], [0, 2, 3]],
            vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        )
    }

    #[test]
    fn alpha_test_decides_coverage() {
        let (scalp, head) = sphere_scalp();
        let (p, t, uv) = lid(0.11, 0.12);
        // Opaque lid: the top view is fully covered.
        let opaque = TexturedCards { positions: &p, triangles: &t, uvs: &uv, texture: None, cutoff: 0.5 };
        let r = alpha_coverage(&scalp, Some(&head), &opaque, 128, 0.01);
        let top = &r.views.iter().find(|v| v.0 == "top").unwrap().1;
        assert!(top.wanted_px > 1000 && top.bare_px == 0, "{top:?}");
        assert_eq!(r.parting.bare_px, 0);
        assert!(r.parting.wanted_px > 0);
        // A checkerboard alpha texture: half the lid passes the test.
        let mut tex = Texture { width: 16, height: 16, rgba: vec![0; 16 * 16 * 4] };
        for y in 0..16 {
            for x in 0..16 {
                tex.rgba[(y * 16 + x) * 4 + 3] = if (x + y) % 2 == 0 { 255 } else { 0 };
            }
        }
        let checker = TexturedCards { texture: Some(&tex), ..opaque };
        let r = alpha_coverage(&scalp, Some(&head), &checker, 128, 0.01);
        let top = &r.views.iter().find(|v| v.0 == "top").unwrap().1;
        assert!(top.bare_pct > 20.0 && top.bare_pct < 80.0, "{top:?}");
        assert!(top.see_through_pct > 20.0 && top.see_through_pct < 80.0, "{top:?}");
        assert!(top.speckles > 10, "{top:?}");
        // No cards: everything wanted is bare, the hairline band too.
        let none = TexturedCards { positions: &[], triangles: &[], uvs: &[], texture: None, cutoff: 0.5 };
        let r = alpha_coverage(&scalp, Some(&head), &none, 128, 0.01);
        assert_eq!(r.total.bare_px, r.total.wanted_px);
        assert!(r.hairline.wanted_px > 0 && r.hairline.bare_px == r.hairline.wanted_px);
    }

    #[test]
    fn mass_strays_find_the_loner() {
        let (mut p, mut t, _) = lid(0.0, 0.05);
        let b = p.len() as u32;
        let (p2, t2, _) = lid(0.004, 0.05);
        p.extend(p2);
        t.extend(t2.iter().map(|x| x.map(|v| v + b)));
        let r = mass_strays(&p, &t, 0.008);
        assert_eq!((r.cards, r.stray_cards), (2, 0), "{r:?}");
        let b = p.len() as u32;
        let (p3, t3, _) = lid(0.03, 0.01);
        p.extend(p3);
        t.extend(t3.iter().map(|x| x.map(|v| v + b)));
        let r = mass_strays(&p, &t, 0.008);
        assert_eq!(r.stray_cards, 1, "{r:?}");
        assert!(r.max_off_mm > 20.0 && r.max_off_mm < 30.0, "{r:?}");
    }
}
