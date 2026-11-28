//! Packing charts into the unit square.
//!
//! Every chart is first scaled so its UV area equals its 3D area (uniform
//! texel density) and, with arbitrary rotation, turned so its minimum-area
//! bounding rectangle is axis aligned (rotating calipers on the convex hull,
//! H. Freeman, R. Shapira, "Determining the minimum-area encasing rectangle
//! for an arbitrary closed curve", CACM 1975).
//!
//! Charts are then placed largest first on a raster atlas of `R` texel
//! columns with a *skyline* heuristic: each chart is conservatively
//! rasterised (every texel its triangles touch), reduced to per-column
//! bottom/top profiles in each of the four 90° orientations, and dropped
//! at the position where its dilated bottom profile rests on the skyline
//! with the least atlas growth and the least wasted area underneath. Charts
//! therefore nest into the uneven tops of earlier charts, which an
//! axis-aligned rectangle packer cannot do. The margin is a Chebyshev
//! dilation of `ceil(margin · R)` texels, so every pair of charts (and every
//! chart and the atlas border) is at least `margin` apart after the final
//! scale to `[0, 1]`. A bisection on the chart scale finds the largest
//! scale whose layout fits in `R × R`.

use super::geom::*;

/// Rotation freedom when packing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PackRotation {
    /// Keep each chart's orientation.
    None,
    /// Try the four 90° orientations.
    Ninety,
    /// Align each chart's minimum-area rectangle to the axes, then try the four 90° orientations.
    #[default]
    Arbitrary,
}

pub(crate) struct PackChart<'a> {
    pub uv: Vec<V2>,
    pub tris: &'a [[u32; 3]],
    /// Boundary edges `[from, to]` (empty: rasterise the triangles).
    pub boundary: &'a [[u32; 2]],
    pub area3d: f64,
}

/// How hard the packer searches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PackEffort {
    /// Six (order, scoring) strategies, then up to six width refinements.
    Full,
    /// Two strategies, up to three width refinements, a coarser x step and
    /// fewer texels per chart.
    Fast,
}

pub(crate) struct PackOutput {
    /// Final UVs per chart (counter-clockwise = front), inside `[0, 1]²`.
    pub uvs: Vec<Vec<V2>>,
    /// True if the requested margin could not be honoured.
    pub margin_reduced: bool,
}

/// Per-orientation column profiles of a rasterised chart.
struct Orient {
    w: usize,
    h: usize,
    top: Vec<i32>,
    dbot_min: i32,
    top_max: i32,
    /// Dilated bottom profile over columns `-m .. w + m` (empty columns at
    /// a large negative value).
    dbot64: Vec<i64>,
    /// Largest finite `dbot`.
    dmax: i64,
    /// Sum of the finite `bot` values.
    sumb: i64,
}

/// Fast effort: from this many charts on, pack bounding rectangles
/// ([`super::boxpack`]) instead of rasters. With hundreds of small charts
/// (an organic mesh in project mode) the raster layout dominated the whole
/// unwrap (about 80 % of 20 ms on the CC0 body) while rectangles lose little:
/// the charts are small and convex enough that their rectangles fill well.
const BOX_MIN_CHARTS: usize = 128;

/// Largest raster side of one chart, in texels.
const MAX_RASTER: f64 = 4096.0;

pub(crate) fn pack(
    charts: &mut [PackChart<'_>],
    margin: f64,
    rotation: PackRotation,
    effort: PackEffort,
) -> PackOutput {
    let nc = charts.len();
    if nc == 0 {
        return PackOutput {
            uvs: Vec::new(),
            margin_reduced: false,
        };
    }
    // 1. Normalise scale and orientation; move each bbox to the origin
    //    (in parallel: one convex hull per chart).
    let norm: Vec<(V2, f64)> = super::par_map_mut(charts, |c| {
        let a_uv: f64 = c
            .tris
            .iter()
            .map(|t| {
                0.5 * orient2(
                    c.uv[t[0] as usize],
                    c.uv[t[1] as usize],
                    c.uv[t[2] as usize],
                )
                .abs()
            })
            .sum();
        let s = if a_uv > 0.0 && c.area3d > 0.0 {
            (c.area3d / a_uv).sqrt()
        } else {
            1.0
        };
        for p in &mut c.uv {
            p[0] *= s;
            p[1] *= s;
        }
        if rotation == PackRotation::Arbitrary {
            let ang = min_area_rect_angle(&c.uv);
            let (sn, cs) = (-ang).sin_cos();
            for p in &mut c.uv {
                *p = [cs * p[0] - sn * p[1], sn * p[0] + cs * p[1]];
            }
        }
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for p in &c.uv {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        for p in &mut c.uv {
            p[0] -= lo[0];
            p[1] -= lo[1];
        }
        (
            [hi[0] - lo[0], hi[1] - lo[1]],
            if a_uv > 0.0 { c.area3d } else { 0.0 },
        )
    });
    let mut size: Vec<V2> = norm.iter().map(|n| n.0).collect();
    let mut area_tot: f64 = norm.iter().map(|n| n.1).sum();
    if super::geom::not_gt(area_tot, 0.0) {
        area_tot = size
            .iter()
            .map(|s| (s[0] * s[1]).max(1e-12))
            .sum::<f64>()
            .max(1e-12);
    } else {
        // Charts without area (degenerate input) keep their shape but are
        // shrunk to a small fraction of an average chart.
        let cap = 0.1 * (area_tot / nc as f64).sqrt();
        for (c, sz) in charts.iter_mut().zip(&mut size) {
            let deg = c.area3d <= 0.0 || sz[0] * sz[1] <= 0.0 || {
                let a: f64 = c
                    .tris
                    .iter()
                    .map(|t| {
                        0.5 * orient2(
                            c.uv[t[0] as usize],
                            c.uv[t[1] as usize],
                            c.uv[t[2] as usize],
                        )
                        .abs()
                    })
                    .sum();
                a <= 0.0
            };
            let big = sz[0].max(sz[1]);
            if deg && big > cap {
                let f = cap / big;
                for p in &mut c.uv {
                    p[0] *= f;
                    p[1] *= f;
                }
                sz[0] *= f;
                sz[1] *= f;
            }
        }
    }
    if effort == PackEffort::Fast && nc >= BOX_MIN_CHARTS {
        if let Some(l) = super::boxpack::pack_boxes(&size, margin, rotation != PackRotation::None) {
            let s = l.side;
            let uvs = charts
                .iter()
                .zip(&size)
                .zip(&l.place)
                .map(|((c, sz), p)| {
                    c.uv.iter()
                        .map(|q| {
                            let q = if p.rot { [sz[1] - q[1], q[0]] } else { *q };
                            [
                                ((q[0] + p.x) / s).clamp(0.0, 1.0),
                                ((q[1] + p.y) / s).clamp(0.0, 1.0),
                            ]
                        })
                        .collect()
                })
                .collect();
            return PackOutput {
                uvs,
                margin_reduced: false,
            };
        }
    }
    let rots: &[u8] = if rotation == PackRotation::None {
        &[0]
    } else {
        &[0, 1, 2, 3]
    };
    // Fixed texel density: about `target` texels of chart area in total.
    // (Fast: fewer texels per chart; costs well under 1 % of efficiency on
    // many-chart inputs and cuts the layout time.)
    let per_chart = match effort {
        PackEffort::Full => 1500.0,
        PackEffort::Fast => 600.0,
    };
    let target = (per_chart * nc as f64).clamp(250_000.0, 1_500_000.0);
    // Slivers can have a long side but no area: cap the raster size.
    let max_side = size.iter().map(|s| s[0].max(s[1])).fold(0.0, f64::max);
    let mut k = (target / area_tot).sqrt();
    if max_side > 0.0 {
        k = k.min(MAX_RASTER / max_side);
    }
    let rasters: Vec<(usize, usize, [Vec<i32>; 4])> = super::par_map(charts, |c| raster(c, k));
    let texels: Vec<f64> = rasters
        .iter()
        .map(|(_, _, p)| {
            p[0].iter()
                .zip(&p[1])
                .filter(|(b, _)| **b != i32::MAX)
                .map(|(b, t)| (t - b + 1) as f64)
                .sum()
        })
        .collect();
    let tex_total: f64 = texels.iter().sum();

    let by = |key: &dyn Fn(usize) -> f64| -> Vec<usize> {
        let mut o: Vec<usize> = (0..nc).collect();
        o.sort_by(|&a, &b| key(b).total_cmp(&key(a)).then(a.cmp(&b)));
        o
    };
    let orders: Vec<Vec<usize>> = vec![
        by(&|i| rasters[i].0.max(rasters[i].1) as f64),
        by(&|i| texels[i]),
        by(&|i| rasters[i].0.min(rasters[i].1) as f64),
    ];
    // Evaluate every (order, scoring) at the first width, then refine the
    // width with the best one.
    let mut best: Option<(f64, Layout, usize)> = None; // (side, layout, m)
    let w0 = (tex_total / 0.6).sqrt().max(1.0);
    let mut strategies: Vec<(usize, Scoring)> = Vec::new();
    for oi in 0..orders.len() {
        for sc in [Scoring::Growth, Scoring::LowestTop] {
            strategies.push((oi, sc));
        }
    }
    // Width refinements and the coarse x step (footprint / stride_div).
    let (refinements, stride_div) = match effort {
        PackEffort::Full => (6, 8),
        PackEffort::Fast => {
            strategies.retain(|&(oi, sc)| oi < 2 && sc == Scoring::Growth);
            (3, 4)
        }
    };
    let margin_texels = |w: f64, ratio: f64| -> usize {
        if margin > 0.0 {
            (margin * w * ratio).ceil() as usize
        } else {
            0
        }
    };
    let orient_all = |m: usize| -> Vec<Vec<Orient>> {
        super::par_map(&rasters, |(cw, ch, p)| orientations(*cw, *ch, p, rots, m))
    };
    let run = |ors: &[Vec<Orient>], w: f64, m: usize, oi: usize, sc: Scoring| -> (Layout, bool) {
        let l = layout(ors, &orders[oi], rots, w.ceil() as usize, m, sc, stride_div);
        let ok = margin <= 0.0 || m as f64 >= margin * l.side as f64 - 1e-9;
        (l, ok)
    };
    // Every strategy at the first width (in parallel; same result as in
    // sequence), then refine the width with the best one.
    let m0 = margin_texels(w0, 1.05);
    let mut ors = orient_all(m0);
    let mut ors_m = m0;
    let first: Vec<(Layout, bool)> =
        super::par_map(&strategies, |&(oi, sc)| run(&ors, w0, m0, oi, sc));
    // (strategy, side, height, ok) of the best strategy at w0.
    let mut best_strategy = (strategies[0], usize::MAX, 0usize, false);
    for (&st, (l, ok)) in strategies.iter().zip(first) {
        if l.side < best_strategy.1 {
            best_strategy = (st, l.side, l.height, ok);
        }
        if ok && best.as_ref().is_none_or(|b| (l.side as f64) < b.0) {
            best = Some((l.side as f64, l, m0));
        }
    }
    let ((oi, sc), _, h0, ok0) = best_strategy;
    let mut w = w0;
    let mut ratio = 1.05f64;
    // The first refinement step is the layout already made at w0.
    let mut cached = Some((h0 as f64, ok0));
    for _ in 0..refinements {
        let (h, ok) = match cached.take() {
            Some(c) => c,
            None => {
                let m = margin_texels(w, ratio);
                if m != ors_m {
                    ors = orient_all(m);
                    ors_m = m;
                }
                let (l, ok) = run(&ors, w, m, oi, sc);
                let h = l.height as f64;
                if ok && best.as_ref().is_none_or(|b| (l.side as f64) < b.0) {
                    best = Some((l.side as f64, l, m));
                }
                (h, ok)
            }
        };
        if !ok {
            ratio *= 1.05;
        }
        let adj = (h / w).sqrt();
        if (adj - 1.0).abs() < 0.01 && ok {
            break;
        }
        w *= adj;
    }
    let reduced = best.is_none();
    let l = match best {
        Some((_, l, _)) => l,
        None => {
            let m = margin_texels(w0, 1.0);
            run(&orient_all(m), w0, m, oi, sc).0
        }
    };
    finish(charts, l, k, reduced)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scoring {
    /// Least atlas growth, then least wasted area underneath.
    Growth,
    /// Lowest resulting top edge, then least waste.
    LowestTop,
}

struct Layout {
    /// (rotation, x, y) per chart, in texels.
    place: Vec<(u8, i64, i64)>,
    /// Mask size (unrotated) per chart.
    dims: Vec<(usize, usize)>,
    height: usize,
    side: usize,
}

fn finish(charts: &[PackChart<'_>], l: Layout, k: f64, reduced: bool) -> PackOutput {
    let s = l.side.max(1) as f64;
    let uvs = charts
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let (r, x, y) = l.place[i];
            let (w, h) = (l.dims[i].0 as f64, l.dims[i].1 as f64);
            c.uv.iter()
                .map(|p| {
                    let q = [p[0] * k, p[1] * k];
                    let q = rotate_cont(q, r, w, h);
                    [
                        ((q[0] + x as f64) / s).clamp(0.0, 1.0),
                        ((q[1] + y as f64) / s).clamp(0.0, 1.0),
                    ]
                })
                .collect()
        })
        .collect();
    PackOutput {
        uvs,
        margin_reduced: reduced,
    }
}

#[inline]
fn rotate_cont(q: V2, r: u8, w: f64, h: f64) -> V2 {
    match r {
        0 => q,
        1 => [h - q[1], q[0]],
        2 => [w - q[0], h - q[1]],
        _ => [q[1], w - q[0]],
    }
}

/// Conservative raster profiles of one chart at scale `k`: per column
/// bottom/top and per row left/right, plus the mask size.
fn raster(c: &PackChart<'_>, k: f64) -> (usize, usize, [Vec<i32>; 4]) {
    let mut wq = 0.0f64;
    let mut hq = 0.0f64;
    for p in &c.uv {
        wq = wq.max(p[0] * k);
        hq = hq.max(p[1] * k);
    }
    let w = (wq.ceil() as usize).max(1);
    let h = (hq.ceil() as usize).max(1);
    let mut cb = vec![i32::MAX; w];
    let mut ct = vec![i32::MIN; w];
    let mut rl = vec![i32::MAX; h];
    let mut rr = vec![i32::MIN; h];
    let clampi = |v: f64, n: usize| -> usize { (v.max(0.0) as usize).min(n - 1) };
    // The extreme texels of every column and row of a region lie on its
    // boundary, so a fold-free chart only needs its boundary edges
    // rasterised (conservatively: every texel a segment touches).
    let fold_free = !c.boundary.is_empty()
        && c.tris.iter().all(|t| {
            orient2(
                c.uv[t[0] as usize],
                c.uv[t[1] as usize],
                c.uv[t[2] as usize],
            ) > 0.0
        });
    if fold_free {
        let seg_cols =
            |a: V2, b: V2, n_major: usize, n_minor: usize, lo: &mut [i32], hi: &mut [i32]| {
                // a, b in (major, minor) coordinates.
                let (a, b) = if a[0] <= b[0] { (a, b) } else { (b, a) };
                let eps = 1e-9 * (1.0 + a[0].abs().max(b[0].abs()));
                let i0 = clampi((a[0] - eps).floor(), n_major);
                let i1 = clampi((b[0] + eps).ceil() - 1.0, n_major).max(i0);
                let dx = b[0] - a[0];
                for i in i0..=i1 {
                    let (y0, y1) = if dx > 0.0 {
                        let xa = (i as f64).max(a[0]);
                        let xb = ((i + 1) as f64).min(b[0]);
                        let ya = a[1] + (b[1] - a[1]) * ((xa - a[0]) / dx).clamp(0.0, 1.0);
                        let yb = a[1] + (b[1] - a[1]) * ((xb - a[0]) / dx).clamp(0.0, 1.0);
                        (ya.min(yb), ya.max(yb))
                    } else {
                        (a[1].min(b[1]), a[1].max(b[1]))
                    };
                    let j0 = clampi((y0 - eps).floor(), n_minor) as i32;
                    let j1 = (clampi((y1 + eps).ceil() - 1.0, n_minor) as i32).max(j0);
                    lo[i] = lo[i].min(j0);
                    hi[i] = hi[i].max(j1);
                }
            };
        for e in c.boundary {
            let p = c.uv[e[0] as usize];
            let q = c.uv[e[1] as usize];
            let (p, q) = ([p[0] * k, p[1] * k], [q[0] * k, q[1] * k]);
            seg_cols(p, q, w, h, &mut cb, &mut ct);
            seg_cols([p[1], p[0]], [q[1], q[0]], h, w, &mut rl, &mut rr);
        }
    }
    let mut mark = |i: usize, j: usize| {
        let (ii, jj) = (i as i32, j as i32);
        cb[i] = cb[i].min(jj);
        ct[i] = ct[i].max(jj);
        rl[j] = rl[j].min(ii);
        rr[j] = rr[j].max(ii);
    };
    for t in c.tris.iter().filter(|_| !fold_free) {
        let mut p = t.map(|i| [c.uv[i as usize][0] * k, c.uv[i as usize][1] * k]);
        let o = orient2(p[0], p[1], p[2]);
        let (mut x0, mut y0, mut x1, mut y1) = (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        for q in &p {
            x0 = x0.min(q[0]);
            y0 = y0.min(q[1]);
            x1 = x1.max(q[0]);
            y1 = y1.max(q[1]);
        }
        let (i0, i1) = (
            clampi(x0.floor(), w),
            clampi(x1.ceil() - 1.0, w).max(clampi(x0.floor(), w)),
        );
        let (j0, j1) = (
            clampi(y0.floor(), h),
            clampi(y1.ceil() - 1.0, h).max(clampi(y0.floor(), h)),
        );
        let scale = (x1 - x0).max(y1 - y0);
        if o.abs() <= 1e-12 * scale * scale {
            for j in j0..=j1 {
                for i in i0..=i1 {
                    mark(i, j);
                }
            }
            continue;
        }
        if o < 0.0 {
            p.swap(1, 2);
        }
        for j in j0..=j1 {
            for i in i0..=i1 {
                let mut inside = true;
                for e in 0..3 {
                    let (a, b) = (p[e], p[(e + 1) % 3]);
                    let d = sub2(b, a);
                    // Corner of the texel furthest along the inward normal (-d.y, d.x).
                    let cx = i as f64 + if -d[1] > 0.0 { 1.0 } else { 0.0 };
                    let cy = j as f64 + if d[0] > 0.0 { 1.0 } else { 0.0 };
                    if cross2(d, [cx - a[0], cy - a[1]]) < -1e-9 * scale {
                        inside = false;
                        break;
                    }
                }
                if inside {
                    mark(i, j);
                }
            }
        }
    }
    let empty = cb.iter().all(|&b| b == i32::MAX);
    if empty {
        cb[0] = 0;
        ct[0] = 0;
        rl[0] = 0;
        rr[0] = 0;
    }
    (w, h, [cb, ct, rl, rr])
}

fn orientations(w: usize, h: usize, prof: &[Vec<i32>; 4], rots: &[u8], m: usize) -> Vec<Orient> {
    let [cb, ct, rl, rr] = prof;
    rots.iter()
        .map(|&r| {
            let (ow, oh, bot, top): (usize, usize, Vec<i32>, Vec<i32>) = match r {
                0 => (w, h, cb.clone(), ct.clone()),
                1 => (
                    h,
                    w,
                    (0..h).map(|x| rl[h - 1 - x]).collect(),
                    (0..h).map(|x| rr[h - 1 - x]).collect(),
                ),
                2 => (
                    w,
                    h,
                    (0..w).map(|x| flip(ct[w - 1 - x], h)).collect(),
                    (0..w).map(|x| flip(cb[w - 1 - x], h)).collect(),
                ),
                _ => (
                    h,
                    w,
                    (0..h).map(|x| flip(rr[x], w)).collect(),
                    (0..h).map(|x| flip(rl[x], w)).collect(),
                ),
            };
            // Dilated bottom: sliding minimum over 2m+1 columns, minus m
            // (monotone deque; dbot[c] covers bot[c - 2m ..= c]).
            let mut dbot = vec![i32::MAX; ow + 2 * m];
            let mut dq: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
            for (c, d) in dbot.iter_mut().enumerate() {
                if c < ow {
                    while dq.back().is_some_and(|&b| bot[b] >= bot[c]) {
                        dq.pop_back();
                    }
                    dq.push_back(c);
                }
                while dq.front().is_some_and(|&f| f + 2 * m < c) {
                    dq.pop_front();
                }
                let v = dq.front().map_or(i32::MAX, |&f| bot[f]);
                *d = if v == i32::MAX {
                    i32::MAX
                } else {
                    v - m as i32
                };
            }
            let dbot_min = dbot.iter().copied().min().unwrap_or(0);
            let top_max = top.iter().copied().max().unwrap_or(0);
            let dmax = dbot
                .iter()
                .copied()
                .filter(|&d| d != i32::MAX)
                .max()
                .unwrap_or(0) as i64;
            let sumb = bot
                .iter()
                .filter(|&&b| b != i32::MAX)
                .map(|&b| b as i64)
                .sum();
            let dbot64 = dbot
                .iter()
                .map(|&d| {
                    if d == i32::MAX {
                        i64::MIN / 4
                    } else {
                        d as i64
                    }
                })
                .collect();
            Orient {
                w: ow,
                h: oh,
                top,
                dbot64,
                dbot_min,
                top_max,
                dmax,
                sumb,
            }
        })
        .collect()
}

#[inline]
fn flip(v: i32, n: usize) -> i32 {
    match v {
        i32::MAX => i32::MIN,
        i32::MIN => i32::MAX,
        _ => n as i32 - 1 - v,
    }
}

fn layout(
    ors: &[Vec<Orient>],
    order: &[usize],
    rots: &[u8],
    width: usize,
    m: usize,
    sc: Scoring,
    stride_div: usize,
) -> Layout {
    let nc = ors.len();
    let mut place = vec![(0u8, 0i64, 0i64); nc];
    let mut dims = vec![(0usize, 0usize); nc];
    let mut width = width.max(1);
    for (i, o) in ors.iter().enumerate() {
        // rots[0] is always 0, so o[0] is the unrotated mask.
        dims[i] = (o[0].w, o[0].h);
        let wmin = o.iter().map(|o| o.w + 2 * m).min().unwrap_or(1);
        width = width.max(wmin);
    }
    let mut sky = vec![0i64; width];
    let mut prefix = vec![0i64; width + 1];
    // Skyline maximum per block of BLOCK columns: the maximum over the full
    // blocks inside a footprint bounds the window maximum from below.
    const BLOCK: usize = 16;
    let mut blk = vec![0i64; width.div_ceil(BLOCK)];
    let mut height = 0i64;
    let mut used_w = 0i64;
    for &ci in order {
        let mut best: Option<(i64, i64, i64, i64, usize)> = None;
        for (i, s) in sky.iter().enumerate() {
            prefix[i + 1] = prefix[i] + s;
        }
        for (oi, o) in ors[ci].iter().enumerate() {
            let span = o.w + 2 * m;
            if span > width {
                continue;
            }
            let last = width - span;
            // A lower bound on the skyline maximum over the footprint (so on
            // y), and prefix sums (waste in O(1): every mask column is set).
            let (sky_r, blk_r) = (&sky, &blk);
            let win_lb = move |xl: usize| -> i64 {
                let end = xl + span;
                let (b0, b1) = (xl.div_ceil(BLOCK), end / BLOCK);
                if b1 > b0 {
                    blk_r[b0..b1].iter().copied().max().unwrap_or(0)
                } else {
                    sky_r[xl..end].iter().copied().max().unwrap_or(0)
                }
            };
            let dmax = o.dmax;
            let y0 = ((m as i64) - o.dbot_min as i64).max(0);
            let sumb = o.sumb;
            let wl = o.w as i64;
            let topoff = o.top_max as i64 + 1 + m as i64;
            let mk = |y: i64, xl: usize| -> (i64, i64, i64, i64) {
                let top = y + topoff;
                let waste = wl * y + sumb - (prefix[xl + m + o.w] - prefix[xl + m]);
                match sc {
                    Scoring::Growth => (height.max(top), waste, y, xl as i64),
                    Scoring::LowestTop => (top, waste, y, xl as i64),
                }
            };
            let mut local: Option<(i64, i64, i64, i64)> = best.map(|b| (b.0, b.1, b.2, b.3));
            let mut found = false;
            let try_x = |xl: usize, local: &mut Option<(i64, i64, i64, i64)>, found: &mut bool| {
                let lb = y0.max(win_lb(xl) - dmax);
                // y >= lb and waste grows with y, so mk(lb) bounds the key below.
                if local.is_some_and(|b| mk(lb, xl) >= b) {
                    return;
                }
                // Exact y = max(y0, sky - dbot), starting from the bound and
                // giving up as soon as the partial maximum is already worse.
                let mut y = lb;
                for (sc, dc) in sky[xl..xl + span].chunks(32).zip(o.dbot64.chunks(32)) {
                    for (s, d) in sc.iter().zip(dc) {
                        y = y.max(s - d);
                    }
                    if local.is_some_and(|b| mk(y, xl) >= b) {
                        return;
                    }
                }
                let kk = mk(y, xl);
                if local.is_none_or(|b| kk < b) {
                    *local = Some(kk);
                    *found = true;
                }
            };
            let stride = (span / stride_div).max(1);
            let mut xl = 0;
            loop {
                try_x(xl, &mut local, &mut found);
                if xl == last {
                    break;
                }
                xl = (xl + stride).min(last);
            }
            if found && stride > 1 {
                let bx = local.expect("found").3 as usize;
                for xl in bx.saturating_sub(stride - 1)..=(bx + stride - 1).min(last) {
                    try_x(xl, &mut local, &mut found);
                }
            }
            if !found {
                continue;
            }
            if let Some((a, b2, c, d)) = local {
                let kk = (a, b2, c, d, oi);
                if best.is_none_or(|b| kk < b) {
                    best = Some(kk);
                }
            }
        }
        let (_, _, y, xl, oi) = best.expect("width fits every chart");
        let o = &ors[ci][oi];
        let x = xl + m as i64;
        for c in 0..o.w {
            if o.top[c] != i32::MIN {
                let s = &mut sky[(x as usize) + c];
                *s = (*s).max(y + o.top[c] as i64 + 1);
            }
        }
        let x0 = x as usize;
        for b in x0 / BLOCK..(x0 + o.w).div_ceil(BLOCK).min(blk.len()) {
            let e = ((b + 1) * BLOCK).min(width);
            blk[b] = sky[b * BLOCK..e].iter().copied().max().unwrap_or(0);
        }
        height = height.max(y + o.top_max as i64 + 1 + m as i64);
        used_w = used_w.max(xl + (o.w + 2 * m) as i64);
        place[ci] = (rots[oi], x, y);
    }
    Layout {
        place,
        dims,
        height: height as usize,
        side: height.max(used_w) as usize,
    }
}

/// Angle of the minimum-area bounding rectangle's first side.
fn min_area_rect_angle(pts: &[V2]) -> f64 {
    let hull = convex_hull(pts);
    if hull.len() < 3 {
        if hull.len() == 2 {
            let d = sub2(hull[1], hull[0]);
            return d[1].atan2(d[0]);
        }
        return 0.0;
    }
    let mut best = (f64::INFINITY, 0.0);
    for i in 0..hull.len() {
        let d = sub2(hull[(i + 1) % hull.len()], hull[i]);
        let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
        if l <= 0.0 {
            continue;
        }
        let ex = [d[0] / l, d[1] / l];
        let ey = [-ex[1], ex[0]];
        let (mut a0, mut a1, mut b0, mut b1) = (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        );
        for p in &hull {
            let a = dot2(*p, ex);
            let b = dot2(*p, ey);
            a0 = a0.min(a);
            a1 = a1.max(a);
            b0 = b0.min(b);
            b1 = b1.max(b);
        }
        let area = (a1 - a0) * (b1 - b0);
        if area < best.0 - 1e-12 * area.abs() {
            best = (area, ex[1].atan2(ex[0]));
        }
    }
    best.1
}

/// Andrew's monotone chain convex hull (counter-clockwise, no collinear points).
fn convex_hull(pts: &[V2]) -> Vec<V2> {
    let mut p: Vec<V2> = pts.to_vec();
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let mut h: Vec<V2> = Vec::with_capacity(2 * p.len());
    for pass in 0..2 {
        let start = h.len();
        let it: Box<dyn Iterator<Item = &V2>> = if pass == 0 {
            Box::new(p.iter())
        } else {
            Box::new(p.iter().rev())
        };
        for &q in it {
            while h.len() >= start + 2 && orient2(h[h.len() - 2], h[h.len() - 1], q) <= 0.0 {
                h.pop();
            }
            h.push(q);
        }
        h.pop();
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hull_and_rect() {
        let pts = [
            [0.0, 0.0],
            [1.0, 1.0],
            [2.0, 0.0],
            [1.0, 0.5],
            [2.0, 2.0],
            [0.0, 2.0],
        ];
        assert_eq!(convex_hull(&pts).len(), 4);
        // A rectangle rotated by 30 degrees.
        let a = 30f64.to_radians();
        let (s, c) = a.sin_cos();
        let r: Vec<V2> = [[0.0, 0.0], [3.0, 0.0], [3.0, 1.0], [0.0, 1.0]]
            .iter()
            .map(|p| [c * p[0] - s * p[1], s * p[0] + c * p[1]])
            .collect();
        let got = min_area_rect_angle(&r);
        let diff = ((got - a) / std::f64::consts::FRAC_PI_2).rem_euclid(1.0);
        assert!(!(1e-9..=1.0 - 1e-9).contains(&diff), "{got}");
    }

    fn square(at: V2, s: f64) -> PackChart<'static> {
        PackChart {
            uv: vec![
                at,
                [at[0] + s, at[1]],
                [at[0] + s, at[1] + s],
                [at[0], at[1] + s],
            ],
            tris: &[[0, 1, 2], [0, 2, 3]],
            boundary: &[[0, 1], [1, 2], [2, 3], [3, 0]],
            area3d: s * s,
        }
    }

    #[test]
    fn packs_squares_with_margin() {
        let mut cs: Vec<PackChart> = (0..20)
            .map(|i| square([0.0, 0.0], 1.0 + (i % 3) as f64))
            .collect();
        let out = pack(&mut cs, 0.01, PackRotation::Arbitrary, PackEffort::Full);
        assert!(!out.margin_reduced);
        let boxes: Vec<[f64; 4]> = out
            .uvs
            .iter()
            .map(|u| {
                let mut b = [
                    f64::INFINITY,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                ];
                for p in u {
                    assert!((0.0..=1.0).contains(&p[0]) && (0.0..=1.0).contains(&p[1]));
                    b[0] = b[0].min(p[0]);
                    b[1] = b[1].min(p[1]);
                    b[2] = b[2].max(p[0]);
                    b[3] = b[3].max(p[1]);
                }
                b
            })
            .collect();
        let mut area = 0.0;
        for (i, a) in boxes.iter().enumerate() {
            area += (a[2] - a[0]) * (a[3] - a[1]);
            assert!(
                a[0] >= 0.01 - 1e-9
                    && a[1] >= 0.01 - 1e-9
                    && a[2] <= 0.99 + 1e-9
                    && a[3] <= 0.99 + 1e-9
            );
            for b in &boxes[i + 1..] {
                let gap = (b[0] - a[2])
                    .max(a[0] - b[2])
                    .max(b[1] - a[3])
                    .max(a[1] - b[3]);
                assert!(gap >= 0.01 - 1e-9, "gap {gap}");
            }
        }
        assert!(area > 0.6, "fill {area}");
    }

    #[test]
    fn boundary_raster_matches_triangle_raster() {
        // A star-shaped fan (concave), at several scales and rotations.
        for (scale, rot) in [(7.3, 0.0), (19.1, 0.4), (3.2, 1.1), (40.0, 2.5)] {
            let n = 11;
            let mut uv = vec![[0.0, 0.0]];
            for i in 0..n {
                let a = rot + 2.0 * std::f64::consts::PI * i as f64 / n as f64;
                let r = if i % 2 == 0 { 1.0 } else { 0.45 };
                uv.push([r * a.cos(), r * a.sin()]);
            }
            let lo = uv
                .iter()
                .fold([f64::INFINITY; 2], |l, p| [l[0].min(p[0]), l[1].min(p[1])]);
            for p in &mut uv {
                *p = [(p[0] - lo[0]) * scale / 2.0, (p[1] - lo[1]) * scale / 2.0];
            }
            let tris: Vec<[u32; 3]> = (0..n as u32)
                .map(|i| [0, 1 + i, 1 + (i + 1) % n as u32])
                .collect();
            let boundary: Vec<[u32; 2]> = (0..n as u32)
                .map(|i| [1 + i, 1 + (i + 1) % n as u32])
                .collect();
            let with_b = PackChart {
                uv: uv.clone(),
                tris: &tris,
                boundary: &boundary,
                area3d: 1.0,
            };
            let without = PackChart {
                uv,
                tris: &tris,
                boundary: &[],
                area3d: 1.0,
            };
            let (w1, h1, p1) = raster(&with_b, 1.0);
            let (w2, h2, p2) = raster(&without, 1.0);
            assert_eq!((w1, h1), (w2, h2));
            for k in 0..4 {
                for (a, b) in p1[k].iter().zip(&p2[k]) {
                    // Same texels, up to one texel more where an edge just touches.
                    let loose = if k % 2 == 0 { *a <= *b } else { *a >= *b };
                    assert!(loose && (a - b).abs() <= 1, "profile {k}: {a} vs {b}");
                }
            }
        }
    }
}
