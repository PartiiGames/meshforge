//! Hair card metrics. Each takes plain triangles, so they judge any card
//! mesh: ours, or another tool's bake loaded from a GLB.
//!
//! - [`coverage_gaps`]: bare scalp (wanted coverage >= 0.5 but no card in
//!   front) in front, top and back rasters, plus the parting band.
//! - [`stray_cards`]: cards with vertices more than the shell offset
//!   outside the guide envelope.
//! - [`intersections`]: card-card and card-head crossings.
//! - [`overdraw`]: alpha layers per covered pixel.
//! - [`physics::simulate`](super::physics::simulate): chain stability.
//!
//! [`measure`] runs them all.

use super::build::{head_frame, prepare, Clock};
use super::cleanup::GuideShell;
use super::geom::{bbox, tris_cross, Grid, Surface};
use super::physics::{self, Collider, Colliders, HeadClip, PhysicsOptions, PhysicsReport};
use super::raster::{raster, Frame, View, ZBuf};
use super::{Guides, Scalp, TriSurface};
use crate::math::{add, scale, sub, Point3};

/// Card ids per triangle: connected components over shared vertices.
pub fn card_ids(nverts: usize, tris: &[[u32; 3]]) -> (Vec<u32>, u32) {
    let mut parent: Vec<u32> = (0..nverts as u32).collect();
    fn find(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    for t in tris {
        let a = find(&mut parent, t[0]);
        for &v in &t[1..] {
            let b = find(&mut parent, v);
            if a != b {
                let (lo, hi) = (a.min(b), a.max(b));
                parent[hi as usize] = lo;
            }
        }
    }
    let mut label = vec![u32::MAX; nverts];
    let mut next = 0u32;
    let mut ids = Vec::with_capacity(tris.len());
    for t in tris {
        let r = find(&mut parent, t[0]) as usize;
        if label[r] == u32::MAX {
            label[r] = next;
            next += 1;
        }
        ids.push(label[r]);
    }
    (ids, next)
}

/// Bare scalp in one view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewCoverage {
    /// View name.
    pub view: &'static str,
    /// Pixels where the scalp wants coverage and is visible without hair.
    pub wanted_px: u32,
    /// Of those, pixels still showing scalp with the cards drawn.
    pub bare_px: u32,
    /// `bare_px` as an area, mm^2.
    pub bare_mm2: f32,
    /// `bare_px / wanted_px`, %.
    pub bare_pct: f32,
}

/// Coverage report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CoverageReport {
    /// Front, top and back.
    pub views: Vec<ViewCoverage>,
    /// Bare pixels in the parting band (top view).
    pub parting_bare_px: u32,
    /// Wanted pixels in the parting band (top view).
    pub parting_wanted_px: u32,
    /// Parting band bare area, mm^2.
    pub parting_bare_mm2: f32,
    /// Sum of bare pixels over the views.
    pub total_bare_px: u32,
}

fn frame_for(view: View, pts: &[Point3], res: usize) -> Frame {
    let (lo, hi) = bbox(pts.iter().copied());
    let c = scale(add(lo, hi), 0.5);
    let e = sub(hi, lo);
    let half = 0.5 * e[0].max(e[1]).max(e[2]) * 1.05;
    Frame::new(view, c, half.max(1e-3), res)
}

/// Bare scalp pixels in front, top and back rasters at `res`, and in the
/// parting band (the scalp's `parting` mask, else 8 mm either side of the
/// head's mid plane, top view).
pub fn coverage_gaps(
    scalp: &Scalp,
    head: Option<&TriSurface>,
    card_pos: &[Point3],
    card_tris: &[[u32; 3]],
    res: usize,
) -> CoverageReport {
    let mut pts: Vec<Point3> = scalp.positions.clone();
    if let Some(h) = head {
        pts.extend_from_slice(&h.positions);
    }
    let (cx, ..) = head_frame(&pts);
    pts.extend_from_slice(card_pos);
    let mut rep = CoverageReport::default();
    for view in [View::Front, View::Top, View::Back] {
        let fr = frame_for(view, &pts, res);
        let mut base = ZBuf::new(res);
        if let Some(h) = head {
            base.draw(&fr, &h.positions, &h.triangles, 1, 0.0);
        }
        base.draw(&fr, &scalp.positions, &scalp.triangles, 2, 0.0005);
        let mut with = ZBuf {
            res,
            z: base.z.clone(),
            tag: base.tag.clone(),
            id: base.id.clone(),
            bary: base.bary.clone(),
        };
        with.draw(&fr, card_pos, card_tris, 3, 0.0);
        let interp = |zb: &ZBuf, k: usize, f: &dyn Fn(usize) -> f32| -> f32 {
            let t = scalp.triangles[zb.id[k] as usize];
            let b = zb.bary[k];
            b[0] * f(t[0] as usize) + b[1] * f(t[1] as usize) + b[2] * f(t[2] as usize)
        };
        let mut vc = ViewCoverage {
            view: view.name(),
            ..Default::default()
        };
        for k in 0..res * res {
            if base.tag[k] != 2 || interp(&base, k, &|v| scalp.coverage_at(v)) < 0.5 {
                continue;
            }
            vc.wanted_px += 1;
            let bare = with.tag[k] == 2;
            if bare {
                vc.bare_px += 1;
            }
            if view == View::Top {
                let in_band = match &scalp.parting {
                    Some(m) => interp(&base, k, &|v| m.get(v).copied().unwrap_or(0.0)) >= 0.5,
                    None => {
                        let w = fr.unproject_xy(k % res, k / res);
                        (w[0] - cx[0]).abs() < 0.008
                    }
                };
                if in_band {
                    rep.parting_wanted_px += 1;
                    if bare {
                        rep.parting_bare_px += 1;
                    }
                }
            }
        }
        vc.bare_mm2 = vc.bare_px as f32 * fr.pixel_area() * 1e6;
        vc.bare_pct = 100.0 * vc.bare_px as f32 / vc.wanted_px.max(1) as f32;
        if view == View::Top {
            rep.parting_bare_mm2 = rep.parting_bare_px as f32 * fr.pixel_area() * 1e6;
        }
        rep.total_bare_px += vc.bare_px;
        rep.views.push(vc);
    }
    rep
}

/// Stray-card report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrayReport {
    /// Cards measured.
    pub cards: u32,
    /// Cards with any vertex beyond the shell.
    pub stray_cards: u32,
    /// Farthest vertex beyond the shell, mm.
    pub max_off_mm: f32,
    /// Shell offset used, mm.
    pub shell_mm: f32,
}

/// Cards with a vertex more than `shell` (metres) outside the guide
/// envelope (each guide segment's tube of half its width), the head band
/// (within `shell` of the head) counting as inside.
pub fn stray_cards(
    guides: &Guides,
    scalp: &Scalp,
    head: Option<&TriSurface>,
    card_pos: &[Point3],
    card_tris: &[[u32; 3]],
    shell: f32,
) -> StrayReport {
    let ss = Surface::new(&scalp.positions, &scalp.triangles);
    let hs = head.map(|h| Surface::new(&h.positions, &h.triangles));
    let hsurf = hs.as_ref().unwrap_or(&ss);
    let (c, ..) = head_frame(hsurf.pos);
    let (st, _) = prepare(guides, &ss, &[], c);
    let sh = GuideShell::new(&st, shell);
    let (ids, n) = card_ids(card_pos.len(), card_tris);
    let mut vcard = vec![u32::MAX; card_pos.len()];
    for (t, &id) in card_tris.iter().zip(&ids) {
        for &v in t {
            vcard[v as usize] = id;
        }
    }
    let mut worst = vec![0.0f32; n as usize];
    let mut buf = Vec::new();
    for (v, &p) in card_pos.iter().enumerate() {
        if vcard[v] == u32::MAX {
            continue;
        }
        let e = sh.excess(p, Some(hsurf), &mut buf);
        let w = &mut worst[vcard[v] as usize];
        *w = w.max(e);
    }
    StrayReport {
        cards: n,
        stray_cards: worst.iter().filter(|&&w| w > 0.0).count() as u32,
        max_off_mm: worst.iter().fold(0.0f32, |a, &b| a.max(b)) * 1e3,
        shell_mm: shell * 1e3,
    }
}

/// Intersection report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IntersectionReport {
    /// Triangle pairs of different cards that cross.
    pub card_card_tri_pairs: u32,
    /// Card pairs with at least one crossing.
    pub card_card_pairs: u32,
    /// Cards crossing another card.
    pub cards_crossing: u32,
    /// Card triangles crossing the head.
    pub card_head_tris: u32,
    /// Cards with a triangle crossing the head.
    pub card_head_cards: u32,
    /// Card triangles crossing the head away from the card's root: a
    /// triangle touching the card's sunk root (its vertices inside the head
    /// that connect to the card's deepest vertex through inside vertices)
    /// does not count; sunk roots go through the head by design.
    pub card_head_tris_above: u32,
    /// Cards with such a triangle.
    pub card_head_cards_above: u32,
}


/// Card-card and card-head crossings (edges through triangles).
pub fn intersections(card_pos: &[Point3], card_tris: &[[u32; 3]], head: Option<&TriSurface>) -> IntersectionReport {
    let (ids, n) = card_ids(card_pos.len(), card_tris);
    let tri = |i: usize| card_tris[i].map(|v| card_pos[v as usize]);
    let boxes: Vec<(Point3, Point3)> = (0..card_tris.len()).map(|i| bbox(tri(i))).collect();
    let grid = Grid::build(&boxes, 0.0);
    let mut rep = IntersectionReport::default();
    let mut pairs: Vec<(u32, u32)> = Vec::new();
    let mut buf = Vec::new();
    for i in 0..card_tris.len() {
        grid.query(boxes[i].0, boxes[i].1, &mut buf);
        let ti = tri(i);
        for &j in buf.iter() {
            let j = j as usize;
            if j <= i || ids[j] == ids[i] {
                continue;
            }
            let (a, b) = (&boxes[i], &boxes[j]);
            if (0..3).any(|k| a.1[k] < b.0[k] || b.1[k] < a.0[k]) {
                continue;
            }
            if tris_cross(ti, tri(j)) {
                rep.card_card_tri_pairs += 1;
                pairs.push((ids[i].min(ids[j]), ids[i].max(ids[j])));
            }
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    rep.card_card_pairs = pairs.len() as u32;
    let mut crossing = vec![false; n as usize];
    for &(a, b) in &pairs {
        crossing[a as usize] = true;
        crossing[b as usize] = true;
    }
    rep.cards_crossing = crossing.iter().filter(|&&c| c).count() as u32;
    if let Some(h) = head {
        let hb: Vec<(Point3, Point3)> = h
            .triangles
            .iter()
            .map(|t| bbox(t.map(|v| h.positions[v as usize])))
            .collect();
        let hg = Grid::build(&hb, 0.0);
        let hs = Surface::new(&h.positions, &h.triangles);
        // Each card's sunk root: its deepest vertex, if inside the head,
        // and the inside vertices joined to it by card edges.
        let sd: Vec<f32> = card_pos.iter().map(|&p| hs.signed(p, &mut buf).map_or(f32::INFINITY, |x| x.0)).collect();
        let mut deep: Vec<(f32, u32)> = vec![(0.0, u32::MAX); n as usize];
        for (i, t) in card_tris.iter().enumerate() {
            for &v in t {
                let e = &mut deep[ids[i] as usize];
                if sd[v as usize] < e.0 {
                    *e = (sd[v as usize], v);
                }
            }
        }
        let mut adj: Vec<Vec<u32>> = vec![Vec::new(); card_pos.len()];
        for t in card_tris {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if sd[a as usize] < 0.0 && sd[b as usize] < 0.0 {
                    adj[a as usize].push(b);
                    adj[b as usize].push(a);
                }
            }
        }
        let mut root = vec![false; card_pos.len()];
        for &(_, v) in &deep {
            if v == u32::MAX || root[v as usize] {
                continue;
            }
            let mut stack = vec![v];
            root[v as usize] = true;
            while let Some(x) = stack.pop() {
                for &y in &adj[x as usize] {
                    if !root[y as usize] {
                        root[y as usize] = true;
                        stack.push(y);
                    }
                }
            }
        }
        let mut hit = vec![false; n as usize];
        let mut hit_above = vec![false; n as usize];
        for i in 0..card_tris.len() {
            hg.query(boxes[i].0, boxes[i].1, &mut buf);
            let ti = tri(i);
            if buf.iter().any(|&j| {
                let t = h.triangles[j as usize].map(|v| h.positions[v as usize]);
                tris_cross(ti, t)
            }) {
                rep.card_head_tris += 1;
                hit[ids[i] as usize] = true;
                if !card_tris[i].iter().any(|&v| root[v as usize]) {
                    rep.card_head_tris_above += 1;
                    hit_above[ids[i] as usize] = true;
                }
            }
        }
        rep.card_head_cards = hit.iter().filter(|&&c| c).count() as u32;
        rep.card_head_cards_above = hit_above.iter().filter(|&&c| c).count() as u32;
    }
    rep
}

/// Overdraw in one view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewOverdraw {
    /// View name.
    pub view: &'static str,
    /// Pixels with at least one card layer.
    pub covered_px: u32,
    /// Mean layers per covered pixel.
    pub mean: f32,
    /// 95th percentile of layers.
    pub p95: u32,
    /// Most layers on one pixel.
    pub max: u32,
}

/// Overdraw report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OverdrawReport {
    /// Resolution used (pixels per side, framed on the cards).
    pub res: u32,
    /// Front, side, back and top.
    pub views: Vec<ViewOverdraw>,
    /// Mean of the views' means.
    pub mean: f32,
}

/// Alpha overdraw: every card fragment is a blended layer (no depth test).
pub fn overdraw(card_pos: &[Point3], card_tris: &[[u32; 3]], res: usize) -> OverdrawReport {
    let mut rep = OverdrawReport {
        res: res as u32,
        ..Default::default()
    };
    if card_tris.is_empty() {
        return rep;
    }
    for view in [View::Front, View::Side, View::Back, View::Top] {
        let fr = frame_for(view, card_pos, res);
        let mut cnt = vec![0u32; res * res];
        for t in card_tris {
            raster(&fr, t.map(|v| card_pos[v as usize]), |x, y, _, _| cnt[y * res + x] += 1);
        }
        let mut cov: Vec<u32> = cnt.into_iter().filter(|&c| c > 0).collect();
        cov.sort_unstable();
        let n = cov.len();
        let vo = ViewOverdraw {
            view: view.name(),
            covered_px: n as u32,
            mean: if n > 0 { cov.iter().map(|&c| c as f64).sum::<f64>() as f32 / n as f32 } else { 0.0 },
            p95: if n > 0 { cov[(n * 95 / 100).min(n - 1)] } else { 0 },
            max: cov.last().copied().unwrap_or(0),
        };
        rep.views.push(vo);
    }
    rep.mean = rep.views.iter().map(|v| v.mean).sum::<f32>() / rep.views.len() as f32;
    rep
}

/// Colliders guessed from a head surface: a sphere at the head centre and
/// a shoulder capsule below it.
pub fn default_colliders(head: &[Point3]) -> Colliders {
    let (c, pivot, r) = head_frame(head);
    let (lo, hi) = bbox(head.iter().copied());
    let h = hi[1] - lo[1];
    let sy = lo[1] - 0.45 * h;
    Colliders {
        head: vec![Collider::Sphere { center: c, radius: 0.92 * r }],
        body: vec![Collider::Capsule {
            a: [pivot[0] - 1.8 * r, sy, pivot[2] - 0.1 * r],
            b: [pivot[0] + 1.8 * r, sy, pivot[2] - 0.1 * r],
            radius: 0.65 * r,
        }],
    }
}

/// Inputs of [`measure`].
#[derive(Clone, Copy, Debug)]
pub struct MetricsInput<'a> {
    /// Card vertex positions.
    pub card_positions: &'a [Point3],
    /// Card triangles.
    pub card_triangles: &'a [[u32; 3]],
    /// Guides (for the shell; `None` skips the stray-card metric).
    pub guides: Option<&'a Guides>,
    /// Scalp with wanted coverage.
    pub scalp: &'a Scalp,
    /// Head (default: the scalp).
    pub head: Option<&'a TriSurface>,
    /// Chain polylines (empty: rigid).
    pub chains: &'a [Vec<Point3>],
    /// Colliders (`None`: [`default_colliders`] of the head).
    pub colliders: Option<&'a Colliders>,
}

/// Settings of [`measure`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MetricsOptions {
    /// Coverage raster resolution.
    pub coverage_res: usize,
    /// Overdraw raster resolution.
    pub overdraw_res: usize,
    /// Shell offset for stray cards (metres).
    pub shell: f32,
    /// Physics clip rate.
    pub fps: f32,
    /// Solver.
    pub physics: PhysicsOptions,
}

impl Default for MetricsOptions {
    fn default() -> Self {
        MetricsOptions {
            coverage_res: 256,
            overdraw_res: 256,
            shell: 0.008,
            fps: 60.0,
            physics: PhysicsOptions::default(),
        }
    }
}

/// Every metric.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HairMetrics {
    /// Card triangles.
    pub triangles: u32,
    /// Cards (connected components).
    pub cards: u32,
    /// Coverage gaps.
    pub coverage: CoverageReport,
    /// Stray cards (`None` without guides).
    pub stray: Option<StrayReport>,
    /// Crossings.
    pub intersections: IntersectionReport,
    /// Alpha overdraw.
    pub overdraw: OverdrawReport,
    /// Physics stability.
    pub physics: PhysicsReport,
    /// Timings, ms.
    pub timings_ms: Vec<(&'static str, f32)>,
}

/// Runs every metric.
pub fn measure(inp: &MetricsInput, opts: &MetricsOptions) -> HairMetrics {
    let mut t = Vec::new();
    let mut clock = Clock::start();
    let (_, cards) = card_ids(inp.card_positions.len(), inp.card_triangles);
    let coverage = coverage_gaps(inp.scalp, inp.head, inp.card_positions, inp.card_triangles, opts.coverage_res);
    clock.lap("coverage", &mut t);
    let stray = inp
        .guides
        .map(|g| stray_cards(g, inp.scalp, inp.head, inp.card_positions, inp.card_triangles, opts.shell));
    clock.lap("stray", &mut t);
    let head_or_scalp = inp.head.cloned().unwrap_or_else(|| TriSurface {
        positions: inp.scalp.positions.clone(),
        triangles: inp.scalp.triangles.clone(),
    });
    let intersections = intersections(inp.card_positions, inp.card_triangles, Some(&head_or_scalp));
    clock.lap("intersections", &mut t);
    let overdraw = overdraw(inp.card_positions, inp.card_triangles, opts.overdraw_res);
    clock.lap("overdraw", &mut t);
    let cols = inp.colliders.cloned().unwrap_or_else(|| default_colliders(&head_or_scalp.positions));
    let (_, pivot, _) = head_frame(&head_or_scalp.positions);
    let clip = HeadClip::scripted(pivot, opts.fps);
    let physics = physics::simulate(inp.chains, &cols, &clip, &opts.physics);
    clock.lap("physics", &mut t);
    HairMetrics {
        triangles: inp.card_triangles.len() as u32,
        cards,
        coverage,
        stray,
        intersections,
        overdraw,
        physics,
        timings_ms: t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hair::Strand;
    use crate::mesh::Mesh;

    fn sphere(r: f32) -> TriSurface {
        let t = Mesh::uv_sphere(r, 32, 16).to_tri_mesh();
        TriSurface {
            positions: t.positions,
            triangles: t.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
        }
    }

    fn quad(c: Point3, half: f32, y: f32) -> (Vec<Point3>, Vec<[u32; 3]>) {
        (
            vec![
                [c[0] - half, y, c[2] - half],
                [c[0] + half, y, c[2] - half],
                [c[0] + half, y, c[2] + half],
                [c[0] - half, y, c[2] + half],
            ],
            vec![[0, 1, 2], [0, 2, 3]],
        )
    }

    #[test]
    fn card_ids_split_components() {
        let tris = [[0, 1, 2], [1, 2, 3], [4, 5, 6]];
        let (ids, n) = card_ids(7, &tris);
        assert_eq!(n, 2);
        assert_eq!(ids, vec![0, 0, 1]);
    }

    #[test]
    fn coverage_counts_bare_scalp() {
        let s = sphere(0.1);
        let scalp = Scalp {
            positions: s.positions.clone(),
            triangles: s.triangles.clone(),
            coverage: s.positions.iter().map(|p| if p[1] > 0.0 { 1.0 } else { 0.0 }).collect(),
            parting: None,
            side: None,
            plane: None,
        };
        // No cards: the whole top is bare.
        let none = coverage_gaps(&scalp, None, &[], &[], 128);
        let top = &none.views[1];
        assert!(top.wanted_px > 1000 && top.bare_px == top.wanted_px, "{top:?}");
        assert!(none.parting_bare_px > 0);
        // A big lid over the top covers it.
        let (p, t) = quad([0.0, 0.0, 0.0], 0.12, 0.11);
        let lid = coverage_gaps(&scalp, None, &p, &t, 128);
        assert_eq!(lid.views[1].bare_px, 0, "{:?}", lid.views[1]);
        assert_eq!(lid.parting_bare_px, 0);
    }

    #[test]
    fn stray_detects_far_card() {
        let s = sphere(0.1);
        let scalp = Scalp {
            positions: s.positions.clone(),
            triangles: s.triangles.clone(),
            ..Default::default()
        };
        let g = Guides {
            strands: vec![Strand {
                root: None,
                points: vec![[0.0, 0.1, 0.0], [0.0, 0.1, -0.05], [0.0, 0.08, -0.1]],
                width: vec![0.01],
                clump: 0,
                kind: "scalp".into(),
            }],
        };
        // On the guide: fine. 5 cm above the crown: stray by ~4 cm.
        let (p, t) = quad([0.0, 0.0, -0.05], 0.003, 0.1);
        assert_eq!(stray_cards(&g, &scalp, None, &p, &t, 0.008).stray_cards, 0);
        let (p, t) = quad([0.0, 0.0, 0.0], 0.003, 0.16);
        let r = stray_cards(&g, &scalp, None, &p, &t, 0.008);
        assert_eq!(r.stray_cards, 1);
        assert!(r.max_off_mm > 40.0 && r.max_off_mm < 60.0, "{r:?}");
    }

    #[test]
    fn intersections_count_crossings() {
        let (mut p, mut t) = quad([0.0, 0.0, 0.0], 0.05, 0.0);
        // A vertical card through the first.
        let base = p.len() as u32;
        p.extend([[-0.03, -0.02, 0.0], [0.03, -0.02, 0.0], [0.03, 0.02, 0.0], [-0.03, 0.02, 0.0]]);
        t.extend([[base, base + 1, base + 2], [base, base + 2, base + 3]]);
        let r = intersections(&p, &t, None);
        assert_eq!(r.card_card_pairs, 1);
        assert_eq!(r.cards_crossing, 2);
        assert!(r.card_card_tri_pairs >= 1);
        // A card through a head sphere.
        let head = sphere(0.1);
        let (p, t) = quad([0.0, 0.0, 0.0], 0.2, 0.05);
        let r = intersections(&p, &t, Some(&head));
        assert_eq!(r.card_head_cards, 1);
        assert_eq!(r.card_head_tris, 2);
    }

    #[test]
    fn overdraw_counts_layers() {
        let (mut p, mut t) = quad([0.0, 0.0, 0.0], 0.05, 0.0);
        let (p2, t2) = quad([0.0, 0.0, 0.0], 0.05, 0.01);
        let b = p.len() as u32;
        p.extend(p2);
        t.extend(t2.iter().map(|x| x.map(|v| v + b)));
        let r = overdraw(&p, &t, 64);
        let top = r.views.iter().find(|v| v.view == "top").unwrap();
        assert!(top.covered_px > 3000);
        // Pixel centres on the shared diagonal count for both triangles.
        assert!(top.mean >= 1.99 && top.mean < 2.1, "{top:?}");
        assert!(top.max >= 2 && top.max <= 4);
    }
}
