//! Game-tier card placement (loop C): instead of merging guide strands
//! down to the budget, wide cards are laid greedily in shingled rows over
//! the scalp, from the parting (and the crown) outward, until the scalp
//! the groom covers is covered.
//!
//! Each card copies the shape of the nearest main guide strand on its side
//! of the parting, moved to the card's root, so it lies along the groom's
//! flow. Only the root part of a card marks the scalp as covered, so the
//! next row starts under the tips of the last one, like roof tiles.

use super::build::{Prepared, SKind};
use super::geom::{dist, Grid, Surface};
use super::lod::{Unit, NS};
use super::{CardOptions, Scalp};
use crate::math::{sub, Point3};
use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Placed cards' stats, for the report line.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PlaceStats {
    pub target: u32,
    pub covered: u32,
    pub cards: u32,
    /// Inner layer cards (the first ones).
    pub inner: u32,
}

#[derive(PartialEq)]
struct Item(f32, u32);
impl Eq for Item {}
impl PartialOrd for Item {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Item {
    fn cmp(&self, o: &Self) -> Ordering {
        o.0.partial_cmp(&self.0).unwrap_or(Ordering::Equal).then(o.1.cmp(&self.1))
    }
}

fn hash01(i: u64) -> f32 {
    let h = i.wrapping_add(7).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40;
    h as f32 / (1u64 << 24) as f32
}

fn side_at(scalp: &Scalp, p: Point3) -> i8 {
    match scalp.plane {
        Some(pl) if p[2] > pl.from_z => {
            if p[0] >= pl.x {
                1
            } else {
                -1
            }
        }
        _ => 0,
    }
}

/// Places up to `max_cards` cards. `use_strand` marks the strands that may
/// lend their shape (clump, dense and other strands are used; baby and fly
/// strands never are).
pub(crate) fn place_units(
    st: &[Prepared],
    use_strand: &[bool],
    scalp: &Scalp,
    ss: &Surface,
    opts: &CardOptions,
    max_cards: usize,
    inner_only: bool,
) -> (Vec<Unit>, PlaceStats) {
    let nv = scalp.positions.len();
    let pos = &scalp.positions;
    let mut stats = PlaceStats::default();
    // Main strands by root.
    let main: Vec<u32> = (0..st.len() as u32)
        .filter(|&i| {
            let s = &st[i as usize];
            use_strand[i as usize] && matches!(s.kind, SKind::Clump | SKind::Dense | SKind::Other) && s.length >= opts.min_strand_length
        })
        .collect();
    if main.is_empty() || nv == 0 {
        return (Vec::new(), stats);
    }
    let rb: Vec<(Point3, Point3)> = main.iter().map(|&i| (st[i as usize].samples[0], st[i as usize].samples[0])).collect();
    let rgrid = Grid::build(&rb, 0.01);
    let mut buf = Vec::new();
    let near_root = |p: Point3, r: f32, side: i8, buf: &mut Vec<u32>| -> Option<u32> {
        rgrid.query([p[0] - r, p[1] - r, p[2] - r], [p[0] + r, p[1] + r, p[2] + r], buf);
        buf.iter()
            .map(|&k| main[k as usize])
            .filter(|&i| side == 0 || st[i as usize].side == 0 || st[i as usize].side == side)
            .map(|i| (dist(st[i as usize].samples[0], p), i))
            .filter(|x| x.0 <= r)
            .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal).then(a.1.cmp(&b.1)))
            .map(|x| x.1)
    };
    // Scalp vertex adjacency, for the order.
    let mut adj: Vec<Vec<u32>> = vec![Vec::new(); nv];
    for t in &scalp.triangles {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            adj[a as usize].push(b);
            adj[b as usize].push(a);
        }
    }
    // Order: distance over the scalp from the parting and the crown.
    let reach = opts.place_reach.max(0.005);
    let cov = |v: usize| scalp.coverage.get(v).copied().unwrap_or(1.0);
    let mut key = vec![f32::INFINITY; nv];
    let mut heap = BinaryHeap::new();
    let top = (0..nv).filter(|&v| cov(v) >= 0.35).max_by(|&a, &b| pos[a][1].partial_cmp(&pos[b][1]).unwrap_or(Ordering::Equal));
    if let Some(t) = top {
        key[t] = 0.0;
        heap.push(Item(0.0, t as u32));
    }
    if let Some(pl) = scalp.plane {
        for v in 0..nv {
            if pos[v][2] > pl.from_z && (pos[v][0] - pl.x).abs() < 0.008 {
                key[v] = 0.0;
                heap.push(Item(0.0, v as u32));
            }
        }
    }
    while let Some(Item(d, v)) = heap.pop() {
        if d > key[v as usize] {
            continue;
        }
        for &u in &adj[v as usize] {
            let nd = d + dist(pos[v as usize], pos[u as usize]);
            if nd < key[u as usize] {
                key[u as usize] = nd;
                heap.push(Item(nd, u));
            }
        }
    }
    // Target: points spread over the scalp (the scalp mesh is coarse)
    // where the groom wants coverage and main strands root near.
    let step = opts.place_step.max(0.001);
    let zgap = pos.iter().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max) - opts.place_gap_front;
    let mut sp: Vec<Point3> = Vec::new();
    let mut skey: Vec<f32> = Vec::new();
    for t in &scalp.triangles {
        let [a, b, c] = t.map(|i| pos[i as usize]);
        let e = dist(a, b).max(dist(b, c)).max(dist(c, a));
        let n = (e / step).ceil().max(1.0) as u32;
        for i in 0..=n {
            for j in 0..=(n - i) {
                // Interior and two edges only, so shared edges are not doubled.
                if i + j == n && n > 0 && j == 0 {
                    continue;
                }
                let (u, w) = (i as f32 / n as f32, j as f32 / n as f32);
                let z = 1.0 - u - w;
                let p = [a[0] * z + b[0] * u + c[0] * w, a[1] * z + b[1] * u + c[1] * w, a[2] * z + b[2] * u + c[2] * w];
                let cv = cov(t[0] as usize) * z + cov(t[1] as usize) * u + cov(t[2] as usize) * w;
                // The parting gap is kept behind the front band only (at the
            // front it opens holes in the three-quarter view).
            let in_gap = scalp.plane.is_some_and(|pl| p[2] > pl.from_z && p[2] < zgap && (p[0] - pl.x).abs() < opts.place_part_gap);
                if in_gap || cv < 0.35 || near_root(p, reach, 0, &mut buf).is_none() {
                    continue;
                }
                sp.push(p);
                let k = [key[t[0] as usize], key[t[1] as usize], key[t[2] as usize]];
                skey.push(if k.iter().all(|x| x.is_finite()) { k[0] * z + k[1] * u + k[2] * w } else { k.iter().copied().fold(f32::INFINITY, f32::min) });
            }
        }
    }
    let nsp = sp.len();
    stats.target = nsp as u32;
    let mut order: Vec<u32> = (0..nsp as u32).collect();
    order.sort_by(|&a, &b| skey[a as usize].partial_cmp(&skey[b as usize]).unwrap_or(Ordering::Equal).then(a.cmp(&b)));
    let vb: Vec<(Point3, Point3)> = sp.iter().map(|&p| (p, p)).collect();
    let vgrid = Grid::build(&vb, 0.008);
    let mut units = Vec::new();
    let lift = opts.place_lift.max(0.002);
    // Two passes, each with its own coverage: a flat inner layer of wide
    // dense cards (the bake's inner layer hides the scalp), then the clump
    // layer on top for volume.
    let inner_cap = if opts.place_inner_cards > 0 { (opts.place_inner_cards as usize).min(if inner_only { max_cards } else { max_cards / 2 }) } else { 0 };
    let mut covered_all = vec![false; nsp];
    for pass in 0..if inner_only { 1 } else { 2 } {
        let inner = pass == 0;
        let cap = if inner { inner_cap } else { max_cards };
        if units.len() >= cap {
            continue;
        }
        let cover = if inner { 0.9 } else { opts.place_cover.clamp(0.1, 1.0) };
        let mut covered = vec![false; nsp];
        for &v in &order {
            if units.len() >= cap {
                break;
            }
            if covered[v as usize] {
                continue;
            }
            let p = sp[v as usize];
            let side = side_at(scalp, p);
            let Some(si) = near_root(p, 2.0 * reach, side, &mut buf) else {
                covered[v as usize] = true;
                continue;
            };
            let s = &st[si as usize];
            // Comb: the mean shape (root-relative) of the main strands
            // rooted within `comb` on this side (the same kind for the
            // clump layer), weighted by nearness.
            let comb = opts.place_comb;
            let mut acc = vec![[0.0f32; 3]; NS];
            let mut wsum = 0.0f32;
            if comb > 0.0 {
                rgrid.query([p[0] - comb, p[1] - comb, p[2] - comb], [p[0] + comb, p[1] + comb, p[2] + comb], &mut buf);
                for &k in buf.iter() {
                    let o = &st[main[k as usize] as usize];
                    let d = dist(o.samples[0], p);
                    if d > comb || (!inner && o.kind != s.kind) || (inner && opts.place_inner_by_clump && o.kind != SKind::Clump) || (side != 0 && o.side != 0 && o.side != side) {
                        continue;
                    }
                    let wt = 1.0 - d / comb;
                    for i in 0..NS {
                        let r = sub(o.samples[i], o.samples[0]);
                        acc[i] = [acc[i][0] + wt * r[0], acc[i][1] + wt * r[1], acc[i][2] + wt * r[2]];
                    }
                    wsum += wt;
                }
            }
            let mut center: Vec<Point3> = if wsum > 0.0 {
                acc.iter().map(|r| [p[0] + r[0] / wsum, p[1] + r[1] / wsum, p[2] + r[2] / wsum]).collect()
            } else {
                let off = sub(p, s.samples[0]);
                s.samples.iter().map(|q| [q[0] + off[0], q[1] + off[1], q[2] + off[2]]).collect()
            };
            if inner {
                // Lay it on the scalp: each sample near the scalp moves to
                // its closest scalp point, lifted `place_inner_off` at most
                // (ramped from the root).
                let off = opts.place_inner_off;
                for (i, q) in center.iter_mut().enumerate().skip(1) {
                    let Some(h) = ss.closest(*q, &mut buf) else { continue };
                    if dist(h.point, *q) > 0.03 {
                        continue;
                    }
                    let n = ss.normal_at(h.tri, h.bary);
                    let t = (i as f32 / (NS - 1) as f32).min(0.3) / 0.3;
                    *q = [h.point[0] + n[0] * off * t, h.point[1] + n[1] * off * t, h.point[2] + n[2] * off * t];
                }
            }
            // Near the parting, a card points away from it.
            if let (Some(pl), true) = (scalp.plane, side != 0) {
                if p[2] > pl.from_z && (p[0] - pl.x).abs() < opts.place_part_zone {
                    let dx: f32 = center.iter().map(|q| q[0] - p[0]).sum();
                    if dx * (side as f32) < 0.0 {
                        for q in &mut center {
                            q[0] = 2.0 * p[0] - q[0];
                        }
                    }
                }
            }
            if side != 0 {
                if let Some(pl) = scalp.plane {
                    let sg = side as f32;
                    for q in &mut center {
                        if q[2] > pl.from_z && sg * (q[0] - pl.x) < 0.001 {
                            q[0] = pl.x + sg * 0.001;
                        }
                    }
                }
            }
            let n = units.len() as u64;
            let base = if inner || s.kind == SKind::Dense { opts.place_width[1] } else { opts.place_width[0] };
            let w = base * (1.0 + opts.place_jitter * (2.0 * hash01(n) - 1.0));
            // Cover the scalp under the root part of the card.
            let ncov = ((NS as f32 - 1.0) * cover).round() as usize;
            let r = opts.place_radius * w;
            covered[v as usize] = true;
            for i in 0..=ncov.min(NS - 1) {
                let q = center[i];
                // The card narrows to the tip (as `ribbon` tapers it).
                let t = i as f32 / (NS - 1) as f32;
                let r = r * (1.0 + (opts.tip_taper - 1.0) * t.powf(1.2)).max(0.05);
                let Some(h) = ss.closest(q, &mut buf) else { continue };
                if dist(h.point, q) > lift {
                    continue;
                }
                let c = h.point;
                vgrid.query([c[0] - r, c[1] - r, c[2] - r], [c[0] + r, c[1] + r, c[2] + r], &mut buf);
                for &k in buf.iter() {
                    if dist(sp[k as usize], c) <= r && side_at(scalp, sp[k as usize]) == side {
                        covered[k as usize] = true;
                        covered_all[k as usize] = true;
                    }
                }
            }
            units.push(Unit {
                members: vec![si],
                center,
                clump: s.clump,
                npts: s.points.len() as u32,
                kind: if inner { SKind::Dense } else { s.kind },
                side,
                boost: 1.0,
                fixed_w: w,
            });
        }
    }
    let covered = covered_all;
    stats.inner = units.iter().filter(|u| u.kind == SKind::Dense).count().min(inner_cap) as u32;
    stats.covered = covered.iter().filter(|&&c| c).count() as u32;
    stats.cards = units.len() as u32;
    (units, stats)
}

/// Cuts cards that come down past the front hairline. The hairline is the
/// lowest groomed scalp (coverage >= 0.35) per 20 mm of x, over the front
/// `band` of the scalp (by z); a sample in that band more than `margin`
/// below it ends the card there, and the centreline is resampled. Cards
/// left shorter than 10 mm are dropped. Returns the number of cards cut.
pub(crate) fn trim_front(units: &mut Vec<Unit>, scalp: &Scalp, band: f32, margin: f32) -> u32 {
    let fl = FrontLine::new(scalp, band, f32::INFINITY);
    let (zf, line) = (fl.zf, |x: f32| fl.at(x));
    let mut cut = 0;
    units.retain_mut(|u| {
        let mut end = NS;
        for i in 1..NS {
            let q = u.center[i];
            if q[2] > zf && q[1] < line(q[0]) - margin {
                end = i;
                break;
            }
        }
        if end == NS {
            return true;
        }
        cut += 1;
        let kept: Vec<Point3> = u.center[..end].to_vec();
        let len: f32 = kept.windows(2).map(|w| dist(w[0], w[1])).sum();
        if kept.len() < 2 || len < 0.01 {
            return false;
        }
        // Resample to NS samples along the kept part.
        let mut cum = vec![0.0f32];
        for w in kept.windows(2) {
            cum.push(cum.last().copied().unwrap_or(0.0) + dist(w[0], w[1]));
        }
        let mut out = Vec::with_capacity(NS);
        let mut j = 0;
        for i in 0..NS {
            let s = len * i as f32 / (NS - 1) as f32;
            while j + 2 < cum.len() && cum[j + 1] < s {
                j += 1;
            }
            let seg = (cum[j + 1] - cum[j]).max(1e-9);
            let t = ((s - cum[j]) / seg).clamp(0.0, 1.0);
            let (a, b) = (kept[j], kept[j + 1]);
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]);
        }
        u.center = out;
        true
    });
    cut
}

/// The front hairline: the lowest groomed scalp (coverage >= 0.35) per
/// 20 mm of x over the front `band` of the scalp (by z).
pub(crate) struct FrontLine {
    pub zf: f32,
    /// Forehead span: |x - xc| <= half (the temples are left alone).
    pub xc: f32,
    pub half: f32,
    edge: Vec<f32>,
}

impl FrontLine {
    const X0: f32 = -0.1;
    const BW: f32 = 0.02;
    pub(crate) fn new(scalp: &Scalp, band: f32, half: f32) -> FrontLine {
        let pos = &scalp.positions;
        let zmax = pos.iter().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max);
        let zf = zmax - band;
        let nb = 10usize;
        let mut edge = vec![f32::INFINITY; nb];
        for (v, p) in pos.iter().enumerate() {
            if p[2] > zf && scalp.coverage_at(v) >= 0.35 {
                let b = (((p[0] - Self::X0) / Self::BW).floor().max(0.0) as usize).min(nb - 1);
                edge[b] = edge[b].min(p[1]);
            }
        }
        let (lo, hi) = pos.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |a, p| (a.0.min(p[0]), a.1.max(p[0])));
        FrontLine { zf, edge, xc: 0.5 * (lo + hi), half }
    }
    /// The line's height at `x` (linear between bin centres; -inf where
    /// there is no groomed scalp).
    pub(crate) fn at(&self, x: f32) -> f32 {
        if (x - self.xc).abs() > self.half {
            return f32::NEG_INFINITY;
        }
        let nb = self.edge.len();
        let f = ((x - Self::X0) / Self::BW - 0.5).clamp(0.0, (nb - 1) as f32);
        let (i, t) = (f.floor() as usize, f.fract());
        let j = (i + 1).min(nb - 1);
        let e = &self.edge;
        match (e[i].is_finite(), e[j].is_finite()) {
            (true, true) => e[i] * (1.0 - t) + e[j] * t,
            (true, false) => e[i],
            (false, true) => e[j],
            _ => f32::NEG_INFINITY,
        }
    }
}

/// Raises guide-card vertices in the front band that are more than
/// `margin` below the hairline to `margin` below it: wide cards rooted at
/// the hairline otherwise poke a root corner down onto the forehead.
/// Returns the vertices moved.
pub(crate) fn clamp_front(out: &mut super::HairCards, scalp: &Scalp, band: f32, margin: f32) -> u32 {
    let fl = FrontLine::new(scalp, band, 0.04);
    let mut moved = 0;
    for c in &out.cards {
        if c.kind != super::CardKind::Guide {
            continue;
        }
        for v in c.first_vertex..c.first_vertex + 2 * c.rows {
            let p = &mut out.positions[v as usize];
            let lim = fl.at(p[0]) - margin;
            if p[2] > fl.zf && p[1] < lim {
                p[1] = lim;
                moved += 1;
            }
        }
    }
    moved
}

/// Narrows root rows that reach below the front hairline (wide cards at the
/// temples): both root vertices move toward their midpoint until the lower
/// one is on the line, down to 30% of the width. Returns the rows narrowed.
pub(crate) fn narrow_front_roots(out: &mut super::HairCards, scalp: &Scalp, band: f32) -> u32 {
    let fl = FrontLine::new(scalp, band, f32::INFINITY);
    let mut n = 0;
    for c in &out.cards {
        if c.kind != super::CardKind::Guide {
            continue;
        }
        let f = c.first_vertex as usize;
        let (a, b) = (out.positions[f], out.positions[f + 1]);
        let m = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5, (a[2] + b[2]) * 0.5];
        let low = if a[1] < b[1] { a } else { b };
        let line = fl.at(low[0]);
        if low[2] <= fl.zf || low[1] >= line || m[1] - low[1] <= 1e-6 {
            continue;
        }
        let k = ((m[1] - line) / (m[1] - low[1])).clamp(0.3, 1.0);
        for v in [f, f + 1] {
            let p = out.positions[v];
            out.positions[v] = [m[0] + (p[0] - m[0]) * k, m[1] + (p[1] - m[1]) * k, m[2] + (p[2] - m[2]) * k];
        }
        n += 1;
    }
    n
}
