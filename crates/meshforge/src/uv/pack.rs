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
//!
//! Wide margins: this packer cannot keep a margin of `1 / (1 + √n)` or
//! more between `n` charts ([`max_margin`]), so such a margin is lowered
//! before any layout is tried. A margin wider than [`MAX_MARGIN_TEXELS`] texels makes the raster
//! coarser, which keeps the layout cost about the same at any margin, and a
//! margin the layout cannot keep is retried narrower (at most
//! [`MARGIN_ATTEMPTS`] searches); the caller warns with the margin kept.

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
    /// Six (order, scoring) strategies, then up to six width refinements of
    /// the best one ([`UvQuality::High`](super::UvQuality::High): the same
    /// layouts as before the quality presets).
    Full,
    /// [`PackEffort::Full`], and for few charts more: up to
    /// [`REFINE_ALL_MAX_CHARTS`] charts the six base strategies are all
    /// width-refined; up to [`FEW_CHARTS`], more placement orders and a
    /// width sweep ([`UvQuality::Standard`](super::UvQuality::Standard)).
    Thorough,
    /// Two strategies, up to three width refinements, a coarser x step and
    /// fewer texels per chart; from [`BOX_MIN_CHARTS`] charts on, bounding
    /// rectangles instead of rasters (project mode).
    Fast,
    /// [`PackEffort::Fast`] without the rectangle fallback: always the
    /// raster layout (seam charts at the standard quality: many irregular
    /// charts nest into each other's gaps, which rectangles lose).
    FastRaster,
}

pub(crate) struct PackOutput {
    /// Final UVs per chart (counter-clockwise = front), inside `[0, 1]²`.
    pub uvs: Vec<Vec<V2>>,
    /// True if the requested margin could not be honoured.
    pub margin_reduced: bool,
    /// The margin every pair of charts (and every chart and the border)
    /// keeps: the requested one unless `margin_reduced`.
    pub margin: f64,
    /// Skyline columns compared by the raster layouts (their cost; 0 for
    /// rectangle packing).
    pub work: u64,
}

/// Per-orientation column profiles of a rasterised chart.
#[derive(Clone)]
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
pub(crate) const BOX_MIN_CHARTS: usize = 128;

/// Largest raster side of one chart, in texels.
const MAX_RASTER: f64 = 4096.0;

/// Margins tried before giving up on keeping one: the requested margin,
/// then narrower ones (see [`pack`]).
const MARGIN_ATTEMPTS: usize = 3;

/// Largest margin, in texels, the raster layout works with. The local x
/// search in [`layout`] costs about `(chart width + 2 m)² / stride_div` per
/// chart and orientation, so a margin of hundreds of texels made packing
/// slow (152 one-face charts at margin 0.15 took 24 s, mostly in layouts
/// thousands of texels wide). Above this the charts are rasterised at a
/// coarser scale instead: when the margin is that wide, chart detail finer
/// than 1/128 of it barely changes the layout.
const MAX_MARGIN_TEXELS: f64 = 128.0;
/// Widths (as factors of the first width) the fast efforts also try with
/// the first strategy, in the first round of layouts (see `search`). On the
/// `uv_seams_*` rows (814 charts, 600 texels per chart) this packed 56.2% /
/// 56.6% against 55.4% / 54.2% with the refinement chain, in one round
/// instead of three.
const FAST_WIDTHS: [f64; 2] = [0.975, 1.025];
/// [`FAST_WIDTHS`] only up to this margin in texels (the `uv_seams_*` and
/// `uv_lightmap_pack` rows: 1 to 3 texels).
const FAST_WIDTHS_MAX_MARGIN_TEXELS: f64 = 8.0;

/// Up to this many charts, [`Grid`] adds placement orders (each chart
/// moved to the front and to the back of the first order).
const FEW_CHARTS: usize = 5;

/// Smallest raster (texels of chart area) for [`PackEffort::Thorough`]
/// (250k for the other efforts). At 100k texels `torus_90x45` packed
/// below Smart UV Project; 150k and 250k pass every `uv_quality` input.
const THOROUGH_MIN_TEXELS: f64 = 150_000.0;

/// Width sweep steps for [`FEW_CHARTS`] or fewer charts.
const SWEEP_STEPS: usize = 16;

/// Up to this many charts, [`search`] refines the width of every placement
/// strategy instead of only the best one at the first width.
const REFINE_ALL_MAX_CHARTS: usize = 64;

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
            margin,
            work: 0,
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
            // Rotate by minus the rectangle's angle (no platform trig, so
            // the layout is bit-identical on every target).
            let [cs, sn] = min_area_rect_dir(&c.uv);
            let sn = -sn;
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
    // A margin this packer cannot keep between this many charts (see
    // `max_margin`): pack with a narrower one instead of searching for a
    // layout it cannot make.
    let mut mu = margin;
    let mut reduced = false;
    if mu > 0.0 && mu >= max_margin(nc) {
        mu = fallback_margin(nc);
        reduced = true;
    }
    if effort == PackEffort::Fast && nc >= BOX_MIN_CHARTS {
        if let Some(l) = super::boxpack::pack_boxes(&size, mu, rotation != PackRotation::None) {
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
                margin_reduced: reduced,
                margin: mu,
                work: 0,
            };
        }
    }
    let charts: &[PackChart<'_>] = charts;
    let rots: &[u8] = if rotation == PackRotation::None {
        &[0]
    } else {
        &[0, 1, 2, 3]
    };
    // Fixed texel density: about `target` texels of chart area in total.
    // (Fast: fewer texels per chart; costs well under 1 % of efficiency on
    // many-chart inputs and cuts the layout time. FastRaster, many seam or
    // lightmap charts: fewer still, a third less layout time; `uv_seams_*`
    // pack 54.1% / 54.2% instead of 56.2% / 56.6% (Blender 52.5% / 39.8%),
    // `uv_lightmap_pack` 50.6% instead of 46.3% (Blender 40.1%).)
    let per_chart = match effort {
        PackEffort::Full | PackEffort::Thorough => 1500.0,
        PackEffort::Fast => 600.0,
        PackEffort::FastRaster => 300.0,
    };
    // (Thorough, the standard quality: a smaller floor; few-chart layouts
    // are cheap at 150k texels and pack as well on the uv_quality inputs.)
    let tex_min = if effort == PackEffort::Thorough {
        THOROUGH_MIN_TEXELS
    } else {
        250_000.0
    };
    let target = (per_chart * nc as f64).clamp(tex_min, 1_500_000.0);
    // Slivers can have a long side but no area: cap the raster size.
    let max_side = size.iter().map(|s| s[0].max(s[1])).fold(0.0, f64::max);
    let mut k = (target / area_tot).sqrt();
    if max_side > 0.0 {
        k = k.min(MAX_RASTER / max_side);
    }
    // A layout that keeps the margin, else (rarely, wide margins) one with
    // a narrower margin: the geometric mean of the margin and `low`, then
    // `low` itself; then the first width.
    let low = if fallback_margin(nc) < mu {
        fallback_margin(nc)
    } else {
        0.5 * mu
    };
    let mut work = 0u64;
    let mut try_mu = mu;
    let mut found = None;
    for attempt in 0..MARGIN_ATTEMPTS {
        let last = attempt + 1 == MARGIN_ATTEMPTS;
        let (r, ok, w) = search(charts, k, try_mu, rots, effort, last);
        work += w;
        if ok || try_mu <= 0.0 || last {
            found = r.map(|r| (r, ok, try_mu));
            break;
        }
        reduced = true;
        try_mu = if attempt == 0 { (mu * low).sqrt() } else { low };
    }
    let ((l, k, m), ok, used) = found.expect("the last search returns a layout");
    reduced |= !ok;
    // (A layout that keeps `used` may round it down by 1e-9 texels.)
    let kept = if ok || used <= 0.0 {
        used
    } else {
        (m as f64 / l.side.max(1) as f64).min(used)
    };
    let mut out = finish(charts, l, k, reduced, kept);
    out.work = work;
    out
}

/// Searches for the smallest layout of `charts` that keeps margin `mu`:
/// every (order, scoring) strategy at a first width, then width
/// refinements of the best. Returns the layout, its raster scale and
/// margin in texels, whether it keeps `mu`, and the work done. A layout
/// that does not keep `mu` (the first width) is only made if `degrade`.
#[allow(clippy::type_complexity)]
fn search(
    charts: &[PackChart<'_>],
    k: f64,
    mu: f64,
    rots: &[u8],
    effort: PackEffort,
    degrade: bool,
) -> (Option<(Layout, f64, usize)>, bool, u64) {
    let k_first = k;
    let mut g = Grid::new(charts, k, effort == PackEffort::Thorough);
    let mut grid_work = g.work;
    // Evaluate every (order, scoring) at the first width, then refine the
    // width with the best one.
    // (side in chart units, layout, raster scale, margin in texels)
    let mut best: Option<(f64, Layout, f64, usize)> = None;
    // The strategy that made `best`.
    let mut best_st: Option<(usize, Scoring)> = None;
    let mut w0 = (g.tex_total / 0.6).sqrt().max(1.0);
    let mut strategies: Vec<(usize, Scoring)> = Vec::new();
    for oi in 0..g.orders.len() {
        for sc in [Scoring::Growth, Scoring::LowestTop] {
            strategies.push((oi, sc));
        }
    }
    // Width refinements and the coarse x step (footprint / stride_div).
    let (refinements, stride_div) = match effort {
        PackEffort::Full | PackEffort::Thorough => (6, 8),
        PackEffort::Fast | PackEffort::FastRaster => {
            strategies.retain(|&(oi, sc)| oi < 2 && sc == Scoring::Growth);
            (3, 4)
        }
    };
    let margin_texels = |w: f64, ratio: f64| -> usize {
        if mu > 0.0 {
            (mu * w * ratio).ceil() as usize
        } else {
            0
        }
    };
    // Coarser raster when the margin would span too many texels (see
    // MAX_MARGIN_TEXELS): returns the factor `w` scales by.
    let coarsen = |g: &mut Grid, w: f64, ratio: f64| -> f64 {
        let mt = mu * w * ratio;
        if mt <= MAX_MARGIN_TEXELS {
            return 1.0;
        }
        let f = MAX_MARGIN_TEXELS / mt;
        *g = Grid::new(charts, g.k * f, effort == PackEffort::Thorough);
        f
    };
    // (Coarsening rebuilds the grid: its rasterising counts as work too.)
    let orient_all = |g: &Grid, m: usize| -> Vec<Vec<Orient>> {
        super::par_map(&g.rasters, |(cw, ch, p)| orientations(*cw, *ch, p, rots, m))
    };
    let run = |g: &Grid,
               ors: &[Vec<Orient>],
               w: f64,
               m: usize,
               oi: usize,
               sc: Scoring|
     -> (Layout, bool) {
        let l = layout(
            ors,
            &g.orders[oi],
            rots,
            w.ceil() as usize,
            m,
            sc,
            stride_div,
        );
        let ok = mu <= 0.0 || m as f64 >= mu * l.side as f64 - 1e-9;
        (l, ok)
    };
    if coarsen(&mut g, w0, 1.05) < 1.0 {
        grid_work += g.work;
        w0 = (g.tex_total / 0.6).sqrt().max(1.0);
    }
    // Every strategy at the first width (in parallel; same result as in
    // sequence), then refine the width with the best one.
    let m0 = margin_texels(w0, 1.05);
    let ors = orient_all(&g, m0);
    let ors_m = m0;
    // FastRaster at an ordinary margin: the first strategy also at widths
    // around the first (FAST_WIDTHS), in the same parallel round; a layout
    // there that keeps the margin ends the search without a refinement
    // chain (one round of layouts instead of a chain of them; the widths
    // are fixed, so the result does not depend on the thread count). Fast
    // (project charts) keeps the chain: it packs those tighter. Wide
    // margins and the degraded last attempt also keep the chain alone, so
    // their work stays that of one ordinary search.
    let fast =
        effort == PackEffort::FastRaster && !degrade && m0 as f64 <= FAST_WIDTHS_MAX_MARGIN_TEXELS;
    let mut jobs: Vec<(f64, (usize, Scoring))> = strategies.iter().map(|&st| (1.0, st)).collect();
    if fast {
        jobs.extend(FAST_WIDTHS.iter().map(|&f| (f, strategies[0])));
    }
    let first: Vec<(Layout, bool, usize)> = super::par_map_each(&jobs, |&(f, (oi, sc))| {
        if f == 1.0 {
            let (l, ok) = run(&g, &ors, w0, m0, oi, sc);
            return (l, ok, m0);
        }
        let w = w0 * f;
        let m = margin_texels(w, 1.05);
        let own = (m != m0).then(|| orient_all(&g, m));
        let (l, ok) = run(&g, own.as_deref().unwrap_or(&ors), w, m, oi, sc);
        (l, ok, m)
    });
    let mut work: u64 = grid_work + first.iter().map(|(l, _, _)| l.work).sum::<u64>();
    // (strategy, side, height, ok) of every strategy at w0, best first.
    let mut at_w0: Vec<((usize, Scoring), usize, usize, bool)> = Vec::new();
    for (&(f, st), (l, ok, m)) in jobs.iter().zip(first) {
        if f == 1.0 {
            at_w0.push((st, l.side, l.height, ok));
        }
        if ok && best.as_ref().is_none_or(|b| l.side as f64 / g.k < b.0) {
            best = Some((l.side as f64 / g.k, l, g.k, m));
            best_st = Some(st);
        }
    }
    // Refine the best at the first width, then (few charts) the base
    // strategies (the three base orders x two scorings); the extra orders
    // of very few charts are only tried at the first width.
    let base_strategies = 6;
    let mut cand: Vec<((usize, Scoring), usize, usize, bool)> = Vec::new();
    if let Some(b) = at_w0.iter().min_by_key(|x| x.1) {
        cand.push(*b);
    }
    // Few charts (cheap layouts, Full effort): refine the width of every
    // strategy, not only the best at the first width; the smallest layout
    // wins, so this never packs worse.
    let thorough = effort == PackEffort::Thorough;
    let refine_all = thorough && charts.len() <= REFINE_ALL_MAX_CHARTS;
    if refine_all {
        for x in at_w0.iter().take(base_strategies) {
            if x.0 != cand[0].0 {
                cand.push(*x);
            }
        }
    }
    // Each candidate's width refinement is a chain of layouts that depends
    // only on its own results, from the same start (the first width's
    // raster and orientations), so the chains run in parallel; their best
    // layouts are merged in candidate order, the same choice as running
    // them one after another (the first strictly smallest wins).
    let k0 = g.k;
    let (base, ors0, m00) = (&g, &ors, ors_m);
    let chain = |&((oi, sc), _, h0, ok0): &((usize, Scoring), usize, usize, bool)| {
        // The chain's own raster (once coarsened) and orientations (once
        // the margin in texels changes).
        let mut own: Option<Grid> = None;
        let mut own_ors: Option<Vec<Vec<Orient>>> = None;
        let mut ors_m = m00;
        let mut work = 0u64;
        let mut best: Option<(f64, Layout, f64, usize)> = None;
        let mut w = w0;
        let mut ratio = 1.05f64;
        // The first refinement step is the layout already made at w0.
        let mut cached = Some((h0 as f64, ok0));
        for _ in 0..refinements {
            let (h, ok) = match cached.take() {
                Some(c) => c,
                None => {
                    let mt = mu * w * ratio;
                    if mt > MAX_MARGIN_TEXELS {
                        let f = MAX_MARGIN_TEXELS / mt;
                        let gk = own.as_ref().map_or(base.k, |x| x.k);
                        let ng = Grid::new(charts, gk * f, thorough);
                        work += ng.work;
                        own = Some(ng);
                        w *= f;
                        ors_m = usize::MAX;
                    }
                    let gr = own.as_ref().unwrap_or(base);
                    let m = margin_texels(w, ratio);
                    if m != ors_m {
                        own_ors = (own.is_some() || m != m00).then(|| orient_all(gr, m));
                        ors_m = m;
                    }
                    let (l, ok) = run(gr, own_ors.as_deref().unwrap_or(ors0), w, m, oi, sc);
                    work += l.work;
                    let h = l.height as f64;
                    if ok && best.as_ref().is_none_or(|b| l.side as f64 / gr.k < b.0) {
                        best = Some((l.side as f64 / gr.k, l, gr.k, m));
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
        (best, work, own.map_or(base.k, |x| x.k))
    };
    let chains = if fast && best.is_some() {
        Vec::new()
    } else {
        super::par_map_each(&cand, chain)
    };
    // The raster scale after the best strategy's own refinement: the
    // degraded fallback below uses that raster (as before the extra
    // strategies existed).
    let k_best = chains.first().map_or(k0, |c| c.2);
    for (c, (b, wk, _)) in cand.iter().zip(chains) {
        work += wk;
        if let Some(b) = b {
            if best.as_ref().is_none_or(|x| b.0 < x.0) {
                best = Some(b);
                best_st = Some(c.0);
            }
        }
    }
    // Very few charts: also sweep the atlas width around the first width
    // with the best strategy (the skyline's result depends on the width in
    // steps), on the first raster.
    if thorough && charts.len() <= FEW_CHARTS {
        if let Some((oi, sc)) = best_st {
            // (In parallel; merged in sweep order.)
            let steps: Vec<usize> = (0..=SWEEP_STEPS).collect();
            let swept = super::par_map_each(&steps, |&j| {
                let ws = w0 * (0.8 + 0.4 * j as f64 / SWEEP_STEPS as f64);
                let m = margin_texels(ws, 1.05);
                let own = (m != ors_m).then(|| orient_all(&g, m));
                let (l, ok) = run(&g, own.as_deref().unwrap_or(&ors), ws, m, oi, sc);
                (l, ok, m)
            });
            for (l, ok, m) in swept {
                work += l.work;
                if ok && best.as_ref().is_none_or(|b| l.side as f64 / g.k < b.0) {
                    best = Some((l.side as f64 / g.k, l, g.k, m));
                }
            }
        }
    }
    // (The degraded fallback uses the best strategy at the first width, on
    // the raster its refinement left.)
    let (oi, sc) = cand[0].0;
    match best {
        Some((_, l, k, m)) => (Some((l, k, m)), true, work),
        None if degrade => {
            if g.k != k_best {
                g = Grid::new(charts, k_best, thorough);
                work += g.work;
            }
            // No layout kept the margin: the first width on the current
            // raster, with the margin it gives.
            let w = w0 * g.k / k_first;
            let m = margin_texels(w, 1.0);
            let l = run(&g, &orient_all(&g, m), w, m, oi, sc).0;
            work += l.work;
            (Some((l, g.k, m)), false, work)
        }
        None => (None, false, work),
    }
}

/// Charts at one raster scale: profiles, texel counts and the three
/// placement orders.
struct Grid {
    k: f64,
    rasters: Vec<(usize, usize, [Vec<i32>; 4])>,
    orders: Vec<Vec<usize>>,
    tex_total: f64,
    /// Profile entries made (the cost of rasterising, as layout work).
    work: u64,
}

impl Grid {
    /// `extra_orders`: with [`FEW_CHARTS`] or fewer charts, also the orders
    /// with each chart moved to the front and to the back
    /// ([`PackEffort::Thorough`]).
    fn new(charts: &[PackChart<'_>], k: f64, extra_orders: bool) -> Grid {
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
            let mut o: Vec<usize> = (0..charts.len()).collect();
            o.sort_by(|&a, &b| key(b).total_cmp(&key(a)).then(a.cmp(&b)));
            o
        };
        let mut orders = vec![
            by(&|i| rasters[i].0.max(rasters[i].1) as f64),
            by(&|i| texels[i]),
            by(&|i| rasters[i].0.min(rasters[i].1) as f64),
        ];
        // Very few charts: the greedy order matters most and layouts are
        // cheap, so also try each chart of the first order moved to the
        // front and to the back.
        if extra_orders && charts.len() <= FEW_CHARTS {
            let base = orders[0].clone();
            for i in 0..base.len() {
                for front in [true, false] {
                    let mut o: Vec<usize> =
                        base.iter().copied().filter(|&x| x != base[i]).collect();
                    if front {
                        o.insert(0, base[i]);
                    } else {
                        o.push(base[i]);
                    }
                    // Duplicates are kept: the number of orders must not
                    // depend on the raster (a strategy index chosen on one
                    // raster is reused after a rebuild at another scale). A
                    // duplicate makes the same layout, never strictly better.
                    orders.push(o);
                }
            }
        }
        let work = rasters.iter().map(|(w, h, _)| 2 * (w + h) as u64).sum();
        Grid {
            k,
            rasters,
            orders,
            tex_total,
            work,
        }
    }
}

/// The smallest margin this packer cannot keep between `n` charts. Its
/// margin is a Chebyshev (square) gap: each chart grown by `μ/2` in the
/// max norm holds a `μ × μ` square, the grown charts are disjoint and lie
/// in a square of side `1 - μ`, so `n μ² < (1 - μ)²`, i.e.
/// `μ < 1 / (1 + √n)`. (This bounds square gaps only: a hexagonal layout
/// of near-point charts can keep a slightly wider Euclidean margin.)
pub(crate) fn max_margin(n: usize) -> f64 {
    1.0 / (1.0 + (n as f64).sqrt())
}

/// The margin used instead of one at or above [`max_margin`] (and the
/// last a retry asks for): the gaps alone then take about a ninth of the atlas,
/// `n μ² = (1 - μ)² / 9`, which leaves the charts room to fill a useful
/// part of it.
fn fallback_margin(n: usize) -> f64 {
    1.0 / (1.0 + 3.0 * (n as f64).sqrt())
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
    /// Skyline columns compared while placing (the layout's cost).
    work: u64,
}

fn finish(charts: &[PackChart<'_>], l: Layout, k: f64, reduced: bool, margin: f64) -> PackOutput {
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
        margin,
        work: 0,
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
    let work = std::cell::Cell::new(0u64);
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
            // On the empty skyline every position scores identically
            // except for the leftmost tie break.
            let last = if height == 0 { 0 } else { width - span };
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
                    work.set(work.get() + sc.len() as u64);
                    // Fixed-size reductions expose independent maxima to
                    // the vectorizer. Keep the same early-out granularity.
                    if let (Ok(s), Ok(d)) = (<&[i64; 32]>::try_from(sc), <&[i64; 32]>::try_from(dc))
                    {
                        let mut lanes = [y; 4];
                        for i in 0..32 {
                            lanes[i % 4] = lanes[i % 4].max(s[i] - d[i]);
                        }
                        y = lanes.into_iter().max().unwrap();
                    } else {
                        for (s, d) in sc.iter().zip(dc) {
                            y = y.max(s - d);
                        }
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
        work: work.get(),
    }
}

/// Direction `(cos, sin)` of the minimum-area bounding rectangle's first
/// side (`(1, 0)` for fewer than two distinct points).
fn min_area_rect_dir(pts: &[V2]) -> V2 {
    let hull = convex_hull(pts);
    if hull.len() < 3 {
        if hull.len() == 2 {
            let d = sub2(hull[1], hull[0]);
            let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
            if l > 0.0 {
                return [d[0] / l, d[1] / l];
            }
        }
        return [1.0, 0.0];
    }
    let mut best = (f64::INFINITY, [1.0, 0.0]);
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
            best = (area, ex);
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
        let d = min_area_rect_dir(&r);
        let got = d[1].atan2(d[0]);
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

    /// `n` one-triangle charts of mixed size and shape (counter-clockwise).
    fn triangles(n: usize) -> Vec<PackChart<'static>> {
        let mut seed = 7u64;
        let mut rnd = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        (0..n)
            .map(|_| {
                let s = 0.05 + 0.3 * rnd();
                let mut uv = vec![
                    [0.0, 0.0],
                    [s * (0.3 + rnd()), s * 0.2 * rnd()],
                    [s * rnd(), s * (0.3 + rnd())],
                ];
                if orient2(uv[0], uv[1], uv[2]) < 0.0 {
                    uv.swap(1, 2);
                }
                let area3d = 0.5 * orient2(uv[0], uv[1], uv[2]);
                PackChart {
                    uv,
                    tris: &[[0, 1, 2]],
                    boundary: &[[0, 1], [1, 2], [2, 0]],
                    area3d,
                }
            })
            .collect()
    }

    #[test]
    fn wide_margin_work_is_bounded() {
        // Found by fuzzing: 152 one-face charts at margin 0.15 took 24 s
        // (layouts tens of thousands of texels wide with margins of
        // thousands of texels). The layout work must stay about the same
        // at any margin, and a margin this packer cannot keep is lowered up front.
        let work = |n: usize, margin: f64, effort: PackEffort| {
            let mut cs = triangles(n);
            let out = pack(&mut cs, margin, PackRotation::Arbitrary, effort);
            assert_eq!(out.margin_reduced, out.margin < margin);
            if margin >= max_margin(n) {
                assert!(out.margin_reduced && out.margin <= fallback_margin(n));
            }
            for u in &out.uvs {
                for p in u {
                    assert!(p.iter().all(|x| (0.0..=1.0).contains(x)));
                }
            }
            out.work
        };
        // (Fast packs rectangles from BOX_MIN_CHARTS charts on, so it gets
        // fewer charts to test its raster layout.)
        let mut bad = Vec::new();
        for (n, effort) in [
            (152, PackEffort::Full),
            (100, PackEffort::Fast),
            (100, PackEffort::FastRaster),
        ] {
            let normal = work(n, 0.005, effort);
            for margin in [0.02, 0.05, 0.07, 0.1, 0.15, 0.2] {
                let w = work(n, margin, effort);
                println!("{effort:?} {n} charts, margin {margin}: {w} columns compared ({normal} at 0.005)");
                // At most MARGIN_ATTEMPTS searches, each about as much work
                // as one at an ordinary margin (before the fix: ~1000x).
                if w > (MARGIN_ATTEMPTS as u64 + 2) * normal {
                    bad.push((effort, margin, w, normal));
                }
            }
        }
        assert!(bad.is_empty(), "too much work vs margin 0.005: {bad:?}");
    }

    #[test]
    fn max_margin_bound() {
        // n zero-size charts on a regular grid: the best layout keeps a
        // margin of 1 / (√n + 1); max_margin may not be below it.
        for side in 1..12usize {
            let n = side * side;
            assert!(max_margin(n) >= 1.0 / (side as f64 + 1.0) - 1e-12);
            assert!(fallback_margin(n) < max_margin(n));
        }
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
