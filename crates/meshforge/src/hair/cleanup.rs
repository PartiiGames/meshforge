//! Card cleanup: the groom shell (guide envelope) clamp, head push-out and
//! scalp coverage fill cards.

use super::build::{push_strip_tris, Prepared, SKind};
use super::geom::{bbox, closest_on_seg, dist, lerp3, ray_tri, Grid, Surface};
use super::{Card, CardKind, CardOptions, HairCards, Scalp, StrandRoot};
use crate::math::{add, cross, dot, normalize, scale, sub, Point3, Vec3};

/// The guide envelope: every guide segment as a tube of its half width,
/// offset by `offset`. The head band (within `offset` of the head) counts
/// as inside too, so fill cards on the scalp are never stray.
pub(crate) struct GuideShell {
    segs: Vec<(Point3, Point3, f32, f32)>,
    grid: Grid,
    pub offset: f32,
}

impl GuideShell {
    pub(crate) fn new(st: &[Prepared], offset: f32) -> GuideShell {
        let mut segs = Vec::new();
        for s in st {
            for i in 1..s.points.len() {
                segs.push((
                    s.points[i - 1],
                    s.points[i],
                    0.5 * s.point_width[i - 1],
                    0.5 * s.point_width[i],
                ));
            }
        }
        Self::from_segments(segs, offset)
    }

    pub(crate) fn from_segments(segs: Vec<(Point3, Point3, f32, f32)>, offset: f32) -> GuideShell {
        let boxes: Vec<(Point3, Point3)> = segs.iter().map(|s| bbox([s.0, s.1])).collect();
        let grid = Grid::build(&boxes, 0.0);
        GuideShell { segs, grid, offset }
    }

    /// Nearest guide segment point and the distance beyond its tube.
    pub(crate) fn nearest(&self, p: Point3, buf: &mut Vec<u32>) -> Option<(Point3, f32)> {
        if self.segs.is_empty() {
            return None;
        }
        let mut r = self.grid.cell();
        let mut best: Option<(Point3, f32, f32)> = None; // point, beyond tube, raw distance
        for _ in 0..24 {
            self.grid.query(sub(p, [r; 3]), add(p, [r; 3]), buf);
            for &i in buf.iter() {
                let s = self.segs[i as usize];
                let (q, t) = closest_on_seg(p, s.0, s.1);
                let d = dist(p, q);
                let beyond = d - (s.2 + (s.3 - s.2) * t);
                if best.is_none_or(|b| beyond < b.1) {
                    best = Some((q, beyond, d));
                }
            }
            if let Some(b) = best {
                if b.2 <= r {
                    return Some((b.0, b.1));
                }
            }
            r *= 2.0;
        }
        best.map(|b| (b.0, b.1))
    }

    /// How far (metres) `p` sits outside the shell (0 inside).
    pub(crate) fn excess(&self, p: Point3, head: Option<&Surface>, buf: &mut Vec<u32>) -> f32 {
        let g = self.nearest(p, buf).map(|x| x.1).unwrap_or(f32::INFINITY);
        if g <= self.offset {
            return 0.0;
        }
        let h = head
            .and_then(|h| h.signed(p, buf))
            .map(|x| x.0.max(0.0))
            .unwrap_or(f32::INFINITY);
        (g.min(h) - self.offset).max(0.0)
    }
}

/// Height of card roots above the scalp (metres).
pub(crate) const ROOT_LIFT: f32 = 0.0003;

/// Clearance of hairline and parting band cards above the scalp (metres):
/// under the guide cards' `head_clearance`, so they form the base layer.
pub(crate) const BAND_LIFT: f32 = 0.0007;

/// With `main_flow`: fill and baby cards only within this distance of a
/// carded clump or dense root (metres).
pub(crate) const NEAR_MAIN: f32 = 0.015;

/// Clearance wanted at fraction `t` along a root segment: from the root
/// lift at the root up to `clearance` at the next row.
pub(crate) fn root_clearance(clearance: f32, t: f32) -> f32 {
    ROOT_LIFT + (clearance - ROOT_LIFT) * t
}

fn is_root_row(c: &Card, v: u32) -> bool {
    v < c.first_vertex + 2
}

/// Sinks the root row of every guide card into the head along the scalp
/// normal at its root, each card `range[0]..range[1]` deep (a fixed hash
/// of its index), so the cards grow out of the scalp with no root line.
/// Returns how many cards moved.
pub(crate) fn sink_roots(out: &mut HairCards, scalp: &Surface, range: [f32; 2], back: f32, skip: &[bool]) -> u32 {
    let mut n = 0;
    for (ci, c) in out.cards.iter().enumerate() {
        if c.kind != CardKind::Guide || c.rows < 2 || skip.get(ci).copied().unwrap_or(false) {
            continue;
        }
        let nrm = scalp.normal_at(c.root.tri, c.root.bary);
        let h = ((ci as u64).wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f32 / (1u64 << 24) as f32;
        let depth = range[0] + (range[1] - range[0]) * h;
        // Back along the card's start (in the scalp's plane).
        let f = c.first_vertex as usize;
        let r0 = lerp3(out.positions[f], out.positions[f + 1], 0.5);
        let r1 = lerp3(out.positions[f + 2], out.positions[f + 3], 0.5);
        let t = sub(r1, r0);
        let t = normalize(sub(t, scale(nrm, dot(t, nrm))));
        let mv = add(scale(nrm, depth), scale(t, back * depth));
        for v in c.first_vertex..c.first_vertex + 2 {
            let p = &mut out.positions[v as usize];
            *p = sub(*p, mv);
        }
        n += 1;
    }
    n
}

/// Pulls card vertices (not the root row) of the cards flagged in `todo`
/// back inside the shell. Returns how many moved and which cards.
pub(crate) fn clamp_to_shell(out: &mut HairCards, shell: &GuideShell, head: &Surface, todo: &[bool]) -> (u32, Vec<bool>) {
    let mut buf = Vec::new();
    let mut moved = 0;
    let mut cards = vec![false; out.cards.len()];
    for (ci, c) in out.cards.iter().enumerate() {
        if c.kind != CardKind::Guide || !todo.get(ci).copied().unwrap_or(false) {
            continue;
        }
        for v in c.first_vertex + 2..c.first_vertex + 2 * c.rows {
            let p = out.positions[v as usize];
            let Some((q, beyond)) = shell.nearest(p, &mut buf) else { continue };
            if beyond <= shell.offset {
                continue;
            }
            // In the head band counts as inside.
            if head.near(p, shell.offset) && head.signed(p, &mut buf).is_some_and(|x| x.0 <= shell.offset) {
                continue;
            }
            let d = dist(p, q);
            let allowed = d - beyond + shell.offset; // tube radius + offset
            if d > 0.0 && d > allowed {
                out.positions[v as usize] = lerp3(q, p, allowed / d);
                moved += 1;
                cards[ci] = true;
            }
        }
    }
    (moved, cards)
}

/// Pushes card vertices of the cards flagged in `todo` to at least
/// `clearance` outside the head (root rows to [`ROOT_LIFT`]), then lifts
/// segments whose edges or faces still dip into it. Returns how many
/// vertices or segments moved and which cards.
pub(crate) fn push_out(out: &mut HairCards, head: &Surface, clearance: f32, todo: &[bool]) -> (u32, Vec<bool>) {
    let mut buf = Vec::new();
    let mut moved = 0;
    let mut cards = vec![false; out.cards.len()];
    for (ci, c) in out.cards.iter().enumerate() {
        if !todo.get(ci).copied().unwrap_or(false) {
            continue;
        }
        for v in c.first_vertex..c.first_vertex + 2 * c.rows {
            // Root rows stay on the scalp, just clear of its facets.
            let clear = if is_root_row(c, v) { ROOT_LIFT } else { clearance };
            if !head.near(out.positions[v as usize], clear) {
                continue;
            }
            let mut hit = false;
            for _ in 0..2 {
                let p = out.positions[v as usize];
                let Some((sd, h)) = head.signed(p, &mut buf) else { break };
                if sd >= clear {
                    break;
                }
                let n = head.normal_at(h.tri, h.bary);
                out.positions[v as usize] = add(h.point, scale(n, clear));
                hit = true;
            }
            if hit {
                moved += 1;
                cards[ci] = true;
            }
        }
        // Segments: over a curved head a long or wide segment can cut a
        // chord through it with every vertex outside. Lift its far row (and
        // the near one unless it is the root row) by the worst deficit at
        // the side-edge midpoints, the centre and both face centroids.
        let segs = c.rows.saturating_sub(1) as usize;
        let mut check = vec![true; segs];
        for _ in 0..3 {
            let mut next = vec![false; segs];
            let mut any = false;
            for j in 0..segs {
                if !check[j] {
                    continue;
                }
                let a = (c.first_vertex + 2 * j as u32) as usize;
                let b = a + 2;
                let p = |k: usize| out.positions[k];
                let third = |x: Point3, y: Point3, z: Point3| scale(add(add(x, y), z), 1.0 / 3.0);
                // (point, weight of the far row b in it).
                let mut samples: Vec<(Point3, f32)> = vec![
                    (lerp3(p(a), p(b), 0.5), 0.5),
                    (lerp3(p(a + 1), p(b + 1), 0.5), 0.5),
                    (lerp3(lerp3(p(a), p(a + 1), 0.5), lerp3(p(b), p(b + 1), 0.5), 0.5), 0.5),
                    (third(p(a), p(a + 1), p(b)), 1.0 / 3.0),
                    (third(p(a + 1), p(b + 1), p(b)), 2.0 / 3.0),
                ];
                if j == 0 {
                    // A shallow first segment sags just past the root.
                    for t in [0.05f32, 0.12, 0.25] {
                        samples.push((lerp3(p(a), p(b), t), t));
                        samples.push((lerp3(p(a + 1), p(b + 1), t), t));
                        samples.push((lerp3(lerp3(p(a), p(a + 1), 0.5), lerp3(p(b), p(b + 1), 0.5), t), t));
                    }
                }
                // (lift, normal, rows to lift).
                let mut worst: Option<(f32, Vec3, bool)> = None;
                for (m, wb) in samples {
                    if !head.near(m, clearance) {
                        continue;
                    }
                    let Some((sd, h)) = head.signed(m, &mut buf) else { continue };
                    // Root segment: near the root lift both rows (the root
                    // row stays within 1.5 mm); further out only row b,
                    // scaled by its weight in the sample.
                    let (need, both) = if j == 0 && wb <= 0.12 {
                        ((root_clearance(clearance, wb) - sd).min(0.0015), true)
                    } else if j == 0 {
                        ((root_clearance(clearance, wb) - sd) / wb.max(0.1), false)
                    } else {
                        (clearance - sd, true)
                    };
                    if need > 0.0 && worst.is_none_or(|w| need > w.0) {
                        worst = Some((need, head.normal_at(h.tri, h.bary), both));
                    }
                }
                if let Some((need, n, both)) = worst {
                    let lift = scale(n, need);
                    let rows: &[usize] = if both { &[a, b] } else { &[b] };
                    for &r in rows {
                        out.positions[r] = add(out.positions[r], lift);
                        out.positions[r + 1] = add(out.positions[r + 1], lift);
                    }
                    moved += 1;
                    cards[ci] = true;
                    any = true;
                    for k in j.saturating_sub(1)..(j + 2).min(segs) {
                        next[k] = true;
                    }
                }
            }
            if !any {
                break;
            }
            check = next;
        }
    }
    (moved, cards)
}

/// Rows of a fill card: one segment on small budgets, two otherwise.
pub(crate) fn fill_rows(opts: &CardOptions) -> u32 {
    if opts.tier.triangle_budget() <= 1500 {
        2
    } else {
        3
    }
}

/// A scalp point whose wanted coverage is not met.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Gap {
    pub p: Point3,
    pub n: Vec3,
    pub cov: f32,
    pub tri: u32,
    pub bary: [f32; 3],
}

/// Scalp samples (4 per triangle) with wanted coverage >= 0.5 where a ray
/// along the scalp normal hits no card within 4 cm.
/// With `views`, also along each view axis the scalp faces.
/// `spacing > 0` samples each scalp triangle on a grid that fine instead of
/// at 4 points (small holes between card roots slip between those).
pub(crate) fn uncovered(out: &HairCards, scalp: &Scalp, ss: &Surface, views: bool, spacing: f32) -> Vec<Gap> {
    let boxes: Vec<(Point3, Point3)> = out
        .triangles
        .iter()
        .map(|t| bbox(t.map(|v| out.positions[v as usize])))
        .collect();
    let grid = Grid::build(&boxes, 0.0);
    let mut buf = Vec::new();
    let mut res = Vec::new();
    let step = grid.cell().max(0.002);
    let max_t = 0.04;
    const SAMPLES: [[f32; 3]; 4] = [
        [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0],
        [2.0 / 3.0, 1.0 / 6.0, 1.0 / 6.0],
        [1.0 / 6.0, 2.0 / 3.0, 1.0 / 6.0],
        [1.0 / 6.0, 1.0 / 6.0, 2.0 / 3.0],
    ];
    for (ti, t) in scalp.triangles.iter().enumerate() {
        let cv = t.map(|v| scalp.coverage_at(v as usize));
        if cv.iter().all(|&c| c < 0.5) {
            continue;
        }
        let samples: Vec<[f32; 3]> = if spacing > 0.0 {
            let q = t.map(|v| scalp.positions[v as usize]);
            let e = dist(q[0], q[1]).max(dist(q[1], q[2])).max(dist(q[2], q[0]));
            let n = ((e / spacing).ceil() as usize).clamp(2, 24);
            let nf = n as f32;
            let mut v = Vec::new();
            for i in 0..n {
                for j in 0..n - i {
                    let (a, b) = ((i as f32 + 1.0 / 3.0) / nf, (j as f32 + 1.0 / 3.0) / nf);
                    v.push([a, b, 1.0 - a - b]);
                    if i + j + 2 <= n {
                        let (a, b) = ((i as f32 + 2.0 / 3.0) / nf, (j as f32 + 2.0 / 3.0) / nf);
                        v.push([a, b, 1.0 - a - b]);
                    }
                }
            }
            v
        } else {
            SAMPLES.to_vec()
        };
        for b in samples {
            let cov = b[0] * cv[0] + b[1] * cv[1] + b[2] * cv[2];
            if cov < 0.5 {
                continue;
            }
            let n = ss.normal_at(ti as u32, b);
            let p = ss.point_at(ti as u32, b);
            let o = add(p, scale(n, 0.0005));
            let hit = |d: Vec3, buf: &mut Vec<u32>| -> bool {
                let mut t0 = 0.0f32;
                while t0 < max_t {
                    let a = add(o, scale(d, t0));
                    let e = add(o, scale(d, (t0 + step).min(max_t)));
                    let (lo, hi) = bbox([a, e]);
                    grid.query(lo, hi, buf);
                    for &k in buf.iter() {
                        let q = out.triangles[k as usize].map(|x| out.positions[x as usize]);
                        if ray_tri(o, d, max_t, q[0], q[1], q[2]).is_some() {
                            return true;
                        }
                    }
                    t0 += step;
                }
                false
            };
            let mut covered = hit(n, &mut buf);
            if covered && views {
                // The view axes the scalp faces (front, back, sides, top):
                // a hole seen from a view is a hole even when the normal
                // ray finds a card.
                for d in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
                    if dot(d, n) > 0.35 && !hit(d, &mut buf) {
                        covered = false;
                        break;
                    }
                }
            }
            if !covered {
                res.push(Gap { p, n, cov, tri: ti as u32, bary: b });
            }
        }
    }
    res
}

/// Adds fill cards (one or two segments, lying on the scalp) at uncovered
/// scalp points, spaced `fill_spacing` apart, at most `max_cards`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fill_gaps(
    out: &mut HairCards,
    scalp: &Scalp,
    ss: &Surface,
    head: &Surface,
    st: &[Prepared],
    opts: &CardOptions,
    max_w: f32,
    max_cards: usize,
) -> u32 {
    let gaps = uncovered(out, scalp, ss, opts.fill_views, opts.fill_sample);
    if gaps.is_empty() || max_cards == 0 {
        return 0;
    }
    // Priority: higher wanted coverage first, then sample order.
    let mut order: Vec<usize> = (0..gaps.len()).collect();
    order.sort_by(|&a, &b| {
        gaps[b].cov.partial_cmp(&gaps[a].cov).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b))
    });
    let pboxes: Vec<(Point3, Point3)> = gaps.iter().map(|g| (g.p, g.p)).collect();
    let pgrid = Grid::build(&pboxes, opts.fill_spacing);
    let mut claimed = vec![false; gaps.len()];
    // Guide roots for the local direction.
    let rboxes: Vec<(Point3, Point3)> = st.iter().map(|s| (s.points[0], s.points[0])).collect();
    let rgrid = Grid::build(&rboxes, 0.01);
    let mut buf = Vec::new();
    let mut made = 0u32;
    let main_flow = opts.main_flow;
    for &gi in &order {
        if made as usize >= max_cards {
            break;
        }
        if claimed[gi] {
            continue;
        }
        let gap = gaps[gi];
        let p = gap.p;
        let r = opts.fill_spacing;
        pgrid.query(sub(p, [r; 3]), add(p, [r; 3]), &mut buf);
        for &i in buf.iter() {
            if dist(gaps[i as usize].p, p) <= r {
                claimed[i as usize] = true;
            }
        }
        claimed[gi] = true;
        // Only among the main hair: where no clump or dense strand grows
        // (a faded nape) the scalp stays bare, as in the bake.
        if main_flow && !super::build::near_main(st, &rgrid, p, NEAR_MAIN, opts.min_strand_length, &mut buf) {
            continue;
        }
        let n = gap.n;
        // Nearest guide root's flow direction (else down the head).
        let mut dir: Vec3 = [0.0, -1.0, 0.0];
        let mut len = 0.03f32;
        let mut rr = 0.02f32;
        for _ in 0..8 {
            rgrid.query(sub(p, [rr; 3]), add(p, [rr; 3]), &mut buf);
            let best = buf
                .iter()
                .filter(|&&i| !main_flow || !matches!(st[i as usize].kind, SKind::Baby | SKind::Fly))
                .map(|&i| (dist(st[i as usize].points[0], p), i))
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
            if let Some((_, i)) = best {
                let s = &st[i as usize];
                dir = sub(s.samples[2], s.samples[0]);
                len = (0.5 * s.length).clamp(0.015, 0.04);
                break;
            }
            rr *= 2.0;
        }
        let tangent = |d: Vec3, n: Vec3| -> Vec3 {
            let t = normalize(sub(d, scale(n, dot(d, n))));
            if t == [0.0; 3] {
                normalize(cross(n, [1.0, 0.0, 0.0]))
            } else {
                t
            }
        };
        let w = (2.0 * opts.fill_spacing).clamp(opts.min_card_width, max_w);
        let first = out.positions.len() as u32;
        // Start upstream so the card spans the gap instead of starting at it.
        let mut d = tangent(dir, n);
        let (mut q, mut nq, mut root) = (p, n, StrandRoot { tri: gap.tri, bary: gap.bary });
        if let Some(h) = ss.closest(sub(p, scale(d, 0.35 * len)), &mut buf) {
            q = h.point;
            nq = ss.normal_at(h.tri, h.bary);
            root = StrandRoot { tri: h.tri, bary: h.bary };
            d = tangent(d, nq);
        }
        let rows = fill_rows(opts);
        let fill_tile = super::build::pick_tile(&opts.tiles, super::TileKind::Dense, w, made);
        for j in 0..rows {
            if j > 0 {
                let step = add(q, scale(d, len / (rows - 1) as f32));
                if let Some(h) = head.closest(step, &mut buf) {
                    nq = head.normal_at(h.tri, h.bary);
                    q = h.point;
                    d = tangent(d, nq);
                } else {
                    q = step;
                }
            }
            let lift = ROOT_LIFT + opts.head_clearance * j as f32;
            let c = add(q, scale(nq, lift));
            let side = normalize(cross(d, nq));
            let taper = 1.0 + (opts.tip_taper - 1.0) * (j as f32 / (rows - 1) as f32);
            let hw = 0.5 * w * taper;
            out.positions.push(sub(c, scale(side, hw)));
            out.positions.push(add(c, scale(side, hw)));
            out.normals.push(nq);
            out.normals.push(nq);
            match fill_tile {
                Some(ti) => {
                    let s = len * j as f32 / (rows - 1) as f32 + opts.uv_root_skip.clamp(0.0, 0.5) * opts.tiles[ti].length;
                    out.uvs.push(super::build::tile_uv(&opts.tiles[ti], 0, s));
                    out.uvs.push(super::build::tile_uv(&opts.tiles[ti], 1, s));
                }
                None => {
                    let v0 = opts.atlas[1] + (opts.atlas[3] - opts.atlas[1]) * j as f32 / (rows - 1) as f32;
                    let s1 = opts.atlas[0] + (opts.atlas[2] - opts.atlas[0]) / opts.atlas_strips.max(1) as f32;
                    out.uvs.push([opts.atlas[0], v0]);
                    out.uvs.push([s1, v0]);
                }
            }
        }
        push_strip_tris(out, first, rows);
        out.cards.push(Card {
            kind: CardKind::Fill,
            clump: u32::MAX,
            strands: 0,
            root,
            first_vertex: first,
            rows,
            strip: fill_tile.map_or(0, |t| t as u32),
            length: len,
            chain: None,
        });
        made += 1;
    }
    made
}

/// Tucks stray rows back towards the hair's mass: a row of an eligible card
/// whose vertex lies more than `bound` from every other card is moved
/// (both vertices by one offset, so the card keeps its width) towards the
/// nearest other card until it is `0.8 * bound` away. Root rows stay. Two
/// passes, each over a fresh grid. Returns the rows moved.
pub(crate) fn tuck_strays(out: &mut HairCards, bound: f32, eligible: &[bool]) -> u32 {
    let cap = 0.06f32;
    let mut moved = 0;
    for _ in 0..2 {
        let mut tcard = vec![0u32; out.triangles.len()];
        let mut vcard = vec![u32::MAX; out.positions.len()];
        for (ci, c) in out.cards.iter().enumerate() {
            for v in c.first_vertex..c.first_vertex + 2 * c.rows {
                vcard[v as usize] = ci as u32;
            }
        }
        for (t, tri) in out.triangles.iter().enumerate() {
            tcard[t] = vcard[tri[0] as usize];
        }
        let boxes: Vec<(Point3, Point3)> = out.triangles.iter().map(|t| bbox(t.map(|v| out.positions[v as usize]))).collect();
        let grid = Grid::build(&boxes, 0.006);
        let mut buf = Vec::new();
        let near_other = |pos: &[Point3], p: Point3, ci: u32, buf: &mut Vec<u32>| -> Option<(f32, Point3)> {
            let mut r = 0.004f32;
            let mut best: Option<(f32, Point3)> = None;
            while r <= cap * 2.0 {
                grid.query(sub(p, [r; 3]), add(p, [r; 3]), buf);
                for &ti in buf.iter() {
                    if tcard[ti as usize] == ci {
                        continue;
                    }
                    let q = out.triangles[ti as usize].map(|x| pos[x as usize]);
                    let (c, _) = super::geom::closest_on_tri(p, q[0], q[1], q[2]);
                    let d = dist(c, p);
                    if best.is_none_or(|b| d < b.0) {
                        best = Some((d, c));
                    }
                }
                if best.is_some_and(|b| b.0 <= r) {
                    break;
                }
                r *= 2.0;
            }
            best
        };
        let mut pass = 0;
        for ci in 0..out.cards.len() {
            if !eligible.get(ci).copied().unwrap_or(false) {
                continue;
            }
            let c = &out.cards[ci];
            let (fv, rows) = (c.first_vertex as usize, c.rows as usize);
            for r in 1..rows {
                let (a, b) = (fv + 2 * r, fv + 2 * r + 1);
                let mut worst: Option<(f32, Point3, Point3)> = None;
                for v in [a, b] {
                    let p = out.positions[v];
                    if let Some((d, q)) = near_other(&out.positions, p, ci as u32, &mut buf) {
                        if d > bound && worst.is_none_or(|w| d > w.0) {
                            worst = Some((d, p, q));
                        }
                    }
                }
                if let Some((d, p, q)) = worst {
                    let off = scale(sub(q, p), 1.0 - 0.8 * bound / d);
                    out.positions[a] = add(out.positions[a], off);
                    out.positions[b] = add(out.positions[b], off);
                    pass += 1;
                }
            }
        }
        moved += pass;
        if pass == 0 {
            break;
        }
    }
    moved
}
