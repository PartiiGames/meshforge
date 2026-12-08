//! Card textures baked from the strands.
//!
//! Each atlas cell is baked from the cards of one level that use it (up to
//! `cards_per_cell` of them, those standing for the most strands, overlaid;
//! every card in the cell shares the texture). The card's own strands are mapped
//! into its `(u, v)` space (`u` across the card, `v` root to tip along the
//! rows) and drawn as anti-aliased lines as thick as the strands:
//!
//! * **alpha**: coverage. [`CardAlpha::Union`] (default): `1 - prod(1 -
//!   c_i)` over the strands of every card baked into the cell, which keeps
//!   an alpha-tested (MASK) card's silhouette but overstates its opacity
//!   (each card shows the strands of up to `cards_per_cell` cards).
//!   [`CardAlpha::Coverage`]: the mean over those cards of each card's own
//!   coverage, the expected opacity of one card, for alpha-blended (BLEND)
//!   or dithered materials (accurate fractional coverage falls under an
//!   alpha-test cutoff, so alpha-tested cards lose silhouette with it);
//! * **depth**: height above the card plane (along its normal) of the
//!   frontmost strand, `0.5` on the plane, scaled per cell so the cell's
//!   highest point is 1 and its lowest 0;
//! * **root-tip**: arc-length fraction along the strand (0 root, 1 tip);
//! * **id**: a per-strand random value in 0..=1;
//! * **flow**: the strand direction in the card's tangent frame (from the
//!   card's own width and length, not the atlas pixels), encoded as a
//!   `KHR_materials_anisotropy` direction: red `0.5 + 0.5 x` along the
//!   tangent (`+u`), green `0.5 + 0.5 y` along the bitangent (tip to root,
//!   the glTF / MikkTSpace convention), so a straight strand is
//!   `(0.5, 0.0)`. Coarser levels whose cards share a cell use these
//!   directions too (the cell is baked from the finest level's cards);
//! * **base colour**: the strands' linear colour, coverage-weighted, with
//!   per-strand brightness variation, stored sRGB.
//!
//! Attributes other than alpha and colour come from the frontmost strand
//! covering the pixel. Output depends only on the inputs and options.

use super::{CardLod, HairCards, StrandsRef};
use crate::math::{add, dot, length, normalize, scale, sub, Point3, Vec3};

/// Options of [`bake`].
#[derive(Clone, Debug, PartialEq)]
pub struct BakeOptions {
    /// Atlas size in pixels `[width, height]`.
    pub size: [u32; 2],
    /// Level whose cards are baked (cells are shared by all levels).
    pub lod: usize,
    /// Per-strand brightness variation, 0..=1 (0.15: +-15 %).
    pub color_variation: f32,
    /// Seed of the per-strand random values (id, variation).
    pub seed: u32,
    /// Cards whose strands are baked into each cell (the cell's cards with
    /// the most strands), each through its own card frame.
    pub cards_per_cell: u32,
    /// How the alpha map combines those cards (see the module docs).
    pub alpha: CardAlpha,
}

/// How a cell's alpha combines the cards baked into it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardAlpha {
    /// Union of all their strands: keeps the silhouette of alpha-tested
    /// (MASK) cards, overstates opacity. The default.
    #[default]
    Union,
    /// Mean of each card's own coverage: the expected opacity of one card,
    /// for alpha-blended (BLEND) or dithered materials. Never above
    /// `Union` at any texel; equal to it with one card per cell.
    Coverage,
}

impl Default for BakeOptions {
    fn default() -> Self {
        BakeOptions {
            size: [1024, 512],
            lod: 0,
            color_variation: 0.15,
            seed: 0,
            cards_per_cell: 6,
            alpha: CardAlpha::Union,
        }
    }
}

/// Most pixels one atlas may have (each side at most 8192).
pub const MAX_SIDE: u32 = 8192;

/// Smallest atlas cell baked, in pixels (an atlas grid with more cells than
/// `width * height / MIN_CELL_PIXELS` is not baked: the cells would be
/// too small to show a strand, and per-cell work would grow with the grid).
pub const MIN_CELL_PIXELS: u64 = 16;

/// Whether an atlas of `size` pixels can hold `grid` cells (see
/// [`MIN_CELL_PIXELS`]).
pub fn grid_fits(size: [u32; 2], grid: [u32; 2]) -> bool {
    let [w, h] = size.map(|v| v.clamp(1, MAX_SIDE) as u64);
    let [gc, gr] = grid.map(|v| v.max(1) as u64);
    gc * gr <= (w * h / MIN_CELL_PIXELS).max(1) && gc <= w && gr <= h
}

/// The baked maps, row-major from the top-left pixel (glTF UV `(0, 0)`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardTextures {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Coverage.
    pub alpha: Vec<u8>,
    /// Height above the card (0.5 = on the card plane).
    pub depth: Vec<u8>,
    /// Root (0) to tip (255).
    pub root_tip: Vec<u8>,
    /// Per-strand random id.
    pub id: Vec<u8>,
    /// Strand direction in UV space (R across, G root to tip).
    pub flow: Vec<[u8; 2]>,
    /// sRGB base colour.
    pub color: Vec<[u8; 3]>,
    /// Cards baked into each atlas cell (empty: no card uses the cell).
    pub cell_cards: Vec<Vec<u32>>,
}

impl CardTextures {
    /// Base colour with alpha (glTF `baseColorTexture`, alpha mask/blend).
    pub fn base_color_rgba(&self) -> Vec<[u8; 4]> {
        self.color
            .iter()
            .zip(&self.alpha)
            .map(|(c, &a)| [c[0], c[1], c[2], a])
            .collect()
    }

    /// Data map: R depth, G root-tip, B id, A alpha.
    pub fn data_rgba(&self) -> Vec<[u8; 4]> {
        (0..self.alpha.len())
            .map(|i| [self.depth[i], self.root_tip[i], self.id[i], self.alpha[i]])
            .collect()
    }

    /// Flow map: R, G the direction in the card tangent frame (see the module docs), B 255, A alpha.
    pub fn flow_rgba(&self) -> Vec<[u8; 4]> {
        self.flow
            .iter()
            .zip(&self.alpha)
            .map(|(f, &a)| [f[0], f[1], 255, a])
            .collect()
    }

    /// Alpha at UV `uv` (nearest pixel), 0..=1.
    pub fn alpha_at(&self, uv: [f32; 2]) -> f32 {
        if self.width == 0 || self.height == 0 {
            return 0.0;
        }
        let x =
            ((uv[0] * self.width as f32).floor() as i64).clamp(0, self.width as i64 - 1) as usize;
        let y =
            ((uv[1] * self.height as f32).floor() as i64).clamp(0, self.height as i64 - 1) as usize;
        self.alpha[y * self.width as usize + x] as f32 / 255.0
    }
}

pub(crate) fn hash01(seed: u32, i: u32, salt: u32) -> f32 {
    let mut h = (seed as u64) << 32 | i as u64;
    h ^= (salt as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^= h >> 31;
    (h >> 40) as f32 / (1u64 << 24) as f32
}

fn to_srgb8(x: f32) -> u8 {
    let x = x.clamp(0.0, 1.0);
    let s = if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5) as u8
}

fn q8(x: f32) -> u8 {
    (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// A card's rows: centre, width axis, width, normal, v.
struct Frame {
    c: Vec<Point3>,
    w: Vec<Vec3>,
    width: Vec<f32>,
    n: Vec<Vec3>,
    v: Vec<f32>,
    /// Card length (scene units).
    length: f32,
}

fn frame_of(lod: &CardLod, card: usize) -> Frame {
    let ci = &lod.cards[card];
    let (f, rows) = (ci.first_vertex as usize, ci.rows as usize);
    let mut fr = Frame {
        c: Vec::with_capacity(rows),
        w: Vec::with_capacity(rows),
        width: Vec::with_capacity(rows),
        n: Vec::with_capacity(rows),
        v: Vec::with_capacity(rows),
        length: ci.length,
    };
    let (vmin, vmax) = (lod.uvs[f][1], lod.uvs[f + 2 * (rows - 1)][1]);
    for r in 0..rows {
        let (l, rr) = (lod.positions[f + 2 * r], lod.positions[f + 2 * r + 1]);
        let d = sub(rr, l);
        let wl = length(d);
        fr.c.push(scale(add(l, rr), 0.5));
        fr.w.push(if wl > 0.0 {
            scale(d, 1.0 / wl)
        } else {
            [
                lod.tangents[f + 2 * r][0],
                lod.tangents[f + 2 * r][1],
                lod.tangents[f + 2 * r][2],
            ]
        });
        fr.width.push(wl.max(1e-12));
        fr.n.push(lod.normals[f + 2 * r]);
        let vv = lod.uvs[f + 2 * r][1];
        fr.v.push(if vmax > vmin {
            (vv - vmin) / (vmax - vmin)
        } else {
            r as f32 / (rows - 1).max(1) as f32
        });
    }
    fr
}

/// `(u, v, depth)` of `p` in the card's space, and the card width there.
fn card_coords(fr: &Frame, p: Point3) -> (f32, f32, f32, f32) {
    let mut best = (f32::INFINITY, 0usize, 0.0f32);
    for r in 0..fr.c.len().saturating_sub(1) {
        let (a, b) = (fr.c[r], fr.c[r + 1]);
        let ab = sub(b, a);
        let l2 = dot(ab, ab);
        let s = if l2 > 0.0 {
            (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        // Distance to the centreline only along the strip direction: the
        // offset across the card is measured as u.
        let q = add(a, scale(ab, s));
        let e = dot(sub(p, q), sub(p, q));
        if e < best.0 {
            best = (e, r, s);
        }
    }
    let (_, r, mut s) = best;
    let r1 = (r + 1).min(fr.c.len() - 1);
    // Past the root or the tip: extrapolate, so those points leave the cell.
    let last = fr.c.len().saturating_sub(2);
    if (r == 0 && s == 0.0) || (r == last && s == 1.0) {
        let ab = sub(fr.c[r1], fr.c[r]);
        let l2 = dot(ab, ab);
        if l2 > 0.0 {
            s = dot(sub(p, fr.c[r]), ab) / l2;
        }
    }
    let lerp = |x: f32, y: f32| x + (y - x) * s;
    let c = add(fr.c[r], scale(sub(fr.c[r1], fr.c[r]), s));
    let w = normalize(add(scale(fr.w[r], 1.0 - s), scale(fr.w[r1], s)));
    let n = normalize(add(scale(fr.n[r], 1.0 - s), scale(fr.n[r1], s)));
    let width = lerp(fr.width[r], fr.width[r1])
        .max(0.25 * fr.width[r].min(fr.width[r1]))
        .max(1e-12);
    let d = sub(p, c);
    (
        0.5 + dot(d, w) / width,
        lerp(fr.v[r], fr.v[r1]),
        dot(d, n),
        width,
    )
}

/// One cell's bake, `cw x ch` pixels.
struct CellMaps {
    alpha: Vec<f32>,
    front: Vec<f32>,
    depth: Vec<f32>,
    root: Vec<f32>,
    id: Vec<f32>,
    flow: Vec<[f32; 2]>,
    col: Vec<[f32; 3]>,
    colw: Vec<f32>,
}

#[allow(clippy::too_many_arguments)]
fn bake_cell(
    s: &StrandsRef,
    colors: &[[f32; 3]],
    lod: &CardLod,
    cards: &[(usize, &[u32])],
    cw: usize,
    ch: usize,
    o: &BakeOptions,
) -> (CellMaps, f32) {
    let np = cw * ch;
    let mut m = CellMaps {
        alpha: vec![1.0; np], // transmittance until the end
        front: vec![f32::NEG_INFINITY; np],
        depth: vec![0.0; np],
        root: vec![0.0; np],
        id: vec![0.0; np],
        flow: vec![[0.0, 0.0]; np],
        col: vec![[0.0; 3]; np],
        colw: vec![0.0; np],
    };
    let mut dmax = 0.0f32;
    let coverage = o.alpha == CardAlpha::Coverage;
    // Coverage: each card's own transmittance, and the sum of the cards'
    // coverages.
    let (mut tcard, mut csum) = if coverage {
        (vec![1.0f32; np], vec![0.0f32; np])
    } else {
        (Vec::new(), Vec::new())
    };
    for &(card, members) in cards {
        let fr = frame_of(lod, card);
        if coverage {
            tcard.iter_mut().for_each(|t| *t = 1.0);
        }
        for &si in members {
            let i = si as usize;
            let pts = &s.positions[s.offsets[i] as usize..s.offsets[i + 1] as usize];
            if pts.len() < 2 {
                continue;
            }
            let rad = s.radius_of(i);
            let total: f32 = pts.windows(2).map(|w| length(sub(w[1], w[0]))).sum();
            if total <= 0.0 {
                continue;
            }
            let idv = hash01(o.seed, si, 1);
            let var = 1.0 + o.color_variation * (2.0 * hash01(o.seed, si, 2) - 1.0);
            let base = colors.get(i).copied().unwrap_or([0.3, 0.2, 0.12]);
            let col = base.map(|c| (c * var).clamp(0.0, 1.0));
            let mapped: Vec<(f32, f32, f32, f32)> =
                pts.iter().map(|&p| card_coords(&fr, p)).collect();
            let mut acc = 0.0f32;
            for j in 0..pts.len() - 1 {
                let seg = length(sub(pts[j + 1], pts[j]));
                let (t0, t1) = (acc / total, (acc + seg) / total);
                acc += seg;
                let (u0, v0, d0, w0) = mapped[j];
                let (u1, v1, d1, _) = mapped[j + 1];
                dmax = dmax.max(d0.abs()).max(d1.abs());
                // Pixels: x = u * cw, y = v * ch.
                let (x0, y0, x1, y1) = (
                    u0 * cw as f32,
                    v0 * ch as f32,
                    u1 * cw as f32,
                    v1 * ch as f32,
                );
                let r0 = rad[0] + (rad[1] - rad[0]) * t0;
                let rpx = (r0 / w0.max(1e-12)) * cw as f32;
                let (dx, dy) = (x1 - x0, y1 - y0);
                let l2 = dx * dx + dy * dy;
                // Direction in the card's own metric (across: u times the
                // card width; along: v times the card length), not in atlas
                // pixels, whose aspect differs from the card's.
                let (fx, fy) = ((u1 - u0) * w0, (v1 - v0) * fr.length);
                let fl2 = fx * fx + fy * fy;
                let fl = if fl2 > 0.0 {
                    [fx / fl2.sqrt(), fy / fl2.sqrt()]
                } else {
                    [0.0, 1.0]
                };
                let reach = rpx.max(0.5) + 1.0;
                let bx0 = (x0.min(x1) - reach).floor().max(0.0) as i64;
                let bx1 = ((x0.max(x1) + reach).ceil() as i64).min(cw as i64 - 1);
                let by0 = (y0.min(y1) - reach).floor().max(0.0) as i64;
                let by1 = ((y0.max(y1) + reach).ceil() as i64).min(ch as i64 - 1);
                if bx0 > bx1 || by0 > by1 {
                    continue;
                }
                for y in by0..=by1 {
                    for x in bx0..=bx1 {
                        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                        let f = if l2 > 0.0 {
                            (((px - x0) * dx + (py - y0) * dy) / l2).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let (qx, qy) = (x0 + dx * f, y0 + dy * f);
                        let dist = ((px - qx) * (px - qx) + (py - qy) * (py - qy)).sqrt();
                        let cov = if rpx >= 0.5 {
                            (0.5 + rpx - dist).clamp(0.0, 1.0)
                        } else {
                            (1.0 - dist).clamp(0.0, 1.0) * 2.0 * rpx
                        };
                        if cov <= 0.0 {
                            continue;
                        }
                        let k = y as usize * cw + x as usize;
                        if coverage {
                            tcard[k] *= 1.0 - cov;
                        } else {
                            m.alpha[k] *= 1.0 - cov;
                        }
                        let d = d0 + (d1 - d0) * f;
                        m.col[k] = [
                            m.col[k][0] + col[0] * cov,
                            m.col[k][1] + col[1] * cov,
                            m.col[k][2] + col[2] * cov,
                        ];
                        m.colw[k] += cov;
                        if d > m.front[k] {
                            m.front[k] = d;
                            m.depth[k] = d;
                            m.root[k] = t0 + (t1 - t0) * f;
                            m.id[k] = idv;
                            m.flow[k] = fl;
                        }
                    }
                }
            }
        }
        if coverage {
            for (c, t) in csum.iter_mut().zip(&tcard) {
                *c += 1.0 - t;
            }
        }
    }
    if coverage && !cards.is_empty() {
        let inv = 1.0 / cards.len() as f32;
        for (a, c) in m.alpha.iter_mut().zip(&csum) {
            *a = 1.0 - c * inv;
        }
    }
    (m, dmax)
}

/// Bakes the card textures of level `opts.lod` of `cards` from `strands`
/// (`colors`: linear RGB per strand; empty: a mid brown).
pub fn bake(
    strands: StrandsRef,
    colors: &[[f32; 3]],
    cards: &HairCards,
    grid: [u32; 2],
    opts: &BakeOptions,
) -> CardTextures {
    let [w, h] = opts.size.map(|v| v.clamp(1, MAX_SIDE));
    let [gc, gr] = grid.map(|v| v.max(1));
    let fits = grid_fits([w, h], [gc, gr]);
    // A grid too fine for the atlas is not baked (empty maps, no cells).
    let ncell = if fits { (gc as usize) * (gr as usize) } else { 0 };
    let mut out = CardTextures {
        width: w,
        height: h,
        alpha: vec![0; (w * h) as usize],
        depth: vec![128; (w * h) as usize],
        root_tip: vec![0; (w * h) as usize],
        id: vec![0; (w * h) as usize],
        flow: vec![[128, 0]; (w * h) as usize],
        color: vec![[0; 3]; (w * h) as usize],
        cell_cards: vec![Vec::new(); ncell],
    };
    let Some(lod) = cards.lods.get(opts.lod) else {
        return out;
    };
    if !fits {
        return out;
    }
    // Cards baked per cell: the ones standing for the most strands (first
    // on ties), so the texture is as full as the cell's cards get.
    let mut by_cell: Vec<Vec<usize>> = vec![Vec::new(); ncell];
    for (i, c) in lod.cards.iter().enumerate() {
        if (c.cell as usize) < ncell {
            by_cell[c.cell as usize].push(i);
        }
    }
    for (cell, list) in by_cell.iter_mut().enumerate() {
        list.sort_by(|&a, &b| {
            lod.cards[b]
                .strands
                .cmp(&lod.cards[a].strands)
                .then(a.cmp(&b))
        });
        out.cell_cards[cell] = list
            .iter()
            .take(opts.cards_per_cell.max(1) as usize)
            .map(|&c| c as u32)
            .collect();
    }
    // Only cells some card uses are baked.
    let occupied: Vec<usize> = (0..ncell).filter(|&c| !out.cell_cards[c].is_empty()).collect();
    let mut members: Vec<Vec<u32>> = vec![Vec::new(); lod.cards.len()];
    for (si, &k) in lod.strand_card.iter().enumerate() {
        if (k as usize) < members.len() {
            members[k as usize].push(si as u32);
        }
    }
    let rect = |cell: usize| {
        let (col, row) = ((cell as u64) % gc as u64, (cell as u64) / gc as u64);
        let (w, h, gc, gr) = (w as u64, h as u64, gc as u64, gr as u64);
        let (x0, x1) = ((col * w / gc) as usize, ((col + 1) * w / gc) as usize);
        let (y0, y1) = ((row * h / gr) as usize, ((row + 1) * h / gr) as usize);
        (x0, x1, y0, y1)
    };
    let job = |cell: usize| -> Option<(CellMaps, f32)> {
        if out.cell_cards[cell].is_empty() {
            return None;
        }
        let (x0, x1, y0, y1) = rect(cell);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let list: Vec<(usize, &[u32])> = out.cell_cards[cell]
            .iter()
            .map(|&c| (c as usize, members[c as usize].as_slice()))
            .collect();
        Some(bake_cell(
            &strands,
            colors,
            lod,
            &list,
            x1 - x0,
            y1 - y0,
            opts,
        ))
    };
    #[cfg(feature = "rayon")]
    let baked: Vec<Option<(CellMaps, f32)>> = {
        use rayon::prelude::*;
        occupied.par_iter().map(|&c| job(c)).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let baked: Vec<Option<(CellMaps, f32)>> = occupied.iter().map(|&c| job(c)).collect();
    for (&cell, b) in occupied.iter().zip(baked) {
        let Some((m, dmax)) = b else { continue };
        let (x0, x1, y0, y1) = rect(cell);
        let cw = x1 - x0;
        let dscale = if dmax > 0.0 { 0.5 / dmax } else { 0.0 };
        for y in y0..y1 {
            for x in x0..x1 {
                let k = (y - y0) * cw + (x - x0);
                let o = y * w as usize + x;
                out.alpha[o] = q8(1.0 - m.alpha[k]);
                if m.colw[k] > 0.0 {
                    let c = m.col[k].map(|v| v / m.colw[k]);
                    out.color[o] = c.map(to_srgb8);
                }
                if m.front[k] > f32::NEG_INFINITY {
                    out.depth[o] = q8(0.5 + m.depth[k] * dscale);
                    out.root_tip[o] = q8(m.root[k]);
                    out.id[o] = q8(m.id[k]);
                    out.flow[o] = [q8(0.5 + 0.5 * m.flow[k][0]), q8(0.5 - 0.5 * m.flow[k][1])];
                }
            }
        }
    }
    // Colour bleeds one pass into empty neighbours so mipmaps and bilinear
    // filtering at strand edges do not pull in black.
    let src = out.color.clone();
    let (wu, hu) = (w as usize, h as usize);
    for y in 0..hu {
        for x in 0..wu {
            let o = y * wu + x;
            if out.alpha[o] != 0 {
                continue;
            }
            let mut acc = [0u32; 3];
            let mut n = 0u32;
            for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx < 0 || ny < 0 || nx >= wu as i64 || ny >= hu as i64 {
                    continue;
                }
                let q = ny as usize * wu + nx as usize;
                if out.alpha[q] != 0 {
                    for c in 0..3 {
                        acc[c] += src[q][c] as u32;
                    }
                    n += 1;
                }
            }
            if n > 0 {
                out.color[o] = acc.map(|a| (a / n) as u8);
            }
        }
    }
    out
}
