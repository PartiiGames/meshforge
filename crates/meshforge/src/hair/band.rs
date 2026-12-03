//! Re-authored scalp bands (H2): the hairline and the parting.
//!
//! Sparse fine hairline cards leave a speckled band between the forehead
//! and the main mass, and a gap between the cards either side of a parting
//! shows bare scalp. Both bands get their own base layer here: short cards
//! lying on the scalp, overlapping by half their width, combed with the
//! local hair flow.
//!
//! - **Hairline**: cards rooted just inside the wanted coverage's 0.5
//!   contour (the hairline), spaced evenly along it.
//! - **Parting**: cards rooted on both sides of the parting plane, combed
//!   away from it, never crossing it; [`guard_parting`] keeps the guide cards
//!   on their own side too.

use super::build::{pick_tile, push_strip_tris, tile_uv, Prepared, SKind};
use super::cleanup::{BAND_LIFT, ROOT_LIFT};
use super::geom::{dist, Grid, Surface};
use super::{Card, CardKind, CardOptions, HairCards, Scalp, StrandRoot, Tier, TileKind};
use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};

/// Spacing, length and rows of band cards for a tier.
fn tier_params(opts: &CardOptions) -> (f32, f32, u32) {
    let budget = opts.tier.triangle_budget();
    let (sp, len, rows) = match opts.tier {
        Tier::Hero => (0.006, 0.024, 3),
        Tier::Game => (0.010, 0.030, 2),
        Tier::Phone => (0.016, 0.034, 2),
        Tier::Custom { .. } if budget >= 10_000 => (0.006, 0.024, 3),
        Tier::Custom { .. } if budget >= 2_000 => (0.010, 0.030, 2),
        Tier::Custom { .. } => (0.016, 0.034, 2),
    };
    let sp = if opts.band.spacing > 0.0 { opts.band.spacing } else { sp };
    let len = if opts.band.length > 0.0 { opts.band.length } else { len };
    let rows = if opts.band.rows >= 2 { opts.band.rows } else { rows };
    (sp, len, rows)
}

/// The component of `d` in the plane with normal `n`, normalised (`alt` if
/// it vanishes).
fn tangent(d: Vec3, n: Vec3, alt: Vec3) -> Vec3 {
    let t = normalize(sub(d, scale(n, dot(d, n))));
    if t == [0.0; 3] {
        let a = normalize(sub(alt, scale(n, dot(alt, n))));
        if a == [0.0; 3] {
            normalize(cross(n, [1.0, 0.0, 0.0]))
        } else {
            a
        }
    } else {
        t
    }
}

/// A candidate band card: a point on the scalp and the direction that
/// leaves the band (into the hair for the hairline, away from the plane for
/// the parting).
#[derive(Clone, Copy, Debug)]
struct Seed {
    p: Point3,
    out: Vec3,
    /// Parting side (0 for the hairline).
    side: i8,
}

/// Points every `step` metres on the 0.5 contour of the scalp coverage, with
/// the direction of rising coverage.
fn hairline_points(scalp: &Scalp, step: f32) -> Vec<Seed> {
    let mut out = Vec::new();
    if scalp.coverage.is_empty() {
        return out;
    }
    for t in &scalp.triangles {
        let p = t.map(|v| scalp.positions[v as usize]);
        let c = t.map(|v| scalp.coverage_at(v as usize));
        let mut cut: Vec<Point3> = Vec::new();
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            if (c[a] - 0.5) * (c[b] - 0.5) < 0.0 {
                let f = (0.5 - c[a]) / (c[b] - c[a]);
                cut.push(add(p[a], scale(sub(p[b], p[a]), f)));
            }
        }
        if cut.len() != 2 {
            continue;
        }
        // Gradient of the coverage in the triangle's plane.
        let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        let nn = dot(n, n);
        if nn <= 1e-20 {
            continue;
        }
        let g = add(
            add(scale(cross(n, sub(p[2], p[1])), c[0]), scale(cross(n, sub(p[0], p[2])), c[1])),
            scale(cross(n, sub(p[1], p[0])), c[2]),
        );
        let g = normalize(scale(g, 1.0 / nn));
        if g == [0.0; 3] {
            continue;
        }
        let l = dist(cut[0], cut[1]);
        let k = ((l / step).ceil() as usize).max(1);
        for i in 0..=k {
            let f = i as f32 / k as f32;
            out.push(Seed {
                p: add(cut[0], scale(sub(cut[1], cut[0]), f)),
                out: g,
                side: 0,
            });
        }
    }
    out
}

/// Points every `step` metres where the parting plane cuts the scalp (in
/// front of `from_z`, where coverage is wanted), once per side.
fn parting_points(scalp: &Scalp, step: f32) -> Vec<Seed> {
    let mut out = Vec::new();
    let Some(pl) = scalp.plane else { return out };
    for t in &scalp.triangles {
        let p = t.map(|v| scalp.positions[v as usize]);
        let c = t.map(|v| scalp.coverage_at(v as usize));
        let mut cut: Vec<(Point3, f32)> = Vec::new();
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            let (da, db) = (p[a][0] - pl.x, p[b][0] - pl.x);
            // A vertex on the plane counts as the + side (centre partings
            // often run along a row of vertices at x = 0).
            if (da >= 0.0) != (db >= 0.0) {
                let f = da / (da - db);
                cut.push((add(p[a], scale(sub(p[b], p[a]), f)), c[a] + (c[b] - c[a]) * f));
            }
        }
        if cut.len() != 2 {
            continue;
        }
        let l = dist(cut[0].0, cut[1].0);
        let k = ((l / step).ceil() as usize).max(1);
        for i in 0..=k {
            let f = i as f32 / k as f32;
            let q = add(cut[0].0, scale(sub(cut[1].0, cut[0].0), f));
            let cov = cut[0].1 + (cut[1].1 - cut[0].1) * f;
            if q[2] <= pl.from_z || cov < 0.5 {
                continue;
            }
            for side in [-1i8, 1] {
                out.push(Seed {
                    p: q,
                    out: [side as f32, 0.0, 0.0],
                    side,
                });
            }
        }
    }
    out
}

/// Greedy even spacing: keeps seeds (in input order) at least `r` from every
/// kept seed of the same side.
fn space_out(seeds: &[Seed], r: f32) -> Vec<Seed> {
    if seeds.is_empty() {
        return Vec::new();
    }
    let boxes: Vec<(Point3, Point3)> = seeds.iter().map(|s| (s.p, s.p)).collect();
    let grid = Grid::build(&boxes, r);
    let mut taken = vec![false; seeds.len()];
    let mut blocked = vec![false; seeds.len()];
    let mut buf = Vec::new();
    for i in 0..seeds.len() {
        if blocked[i] {
            continue;
        }
        taken[i] = true;
        let p = seeds[i].p;
        grid.query(sub(p, [r; 3]), add(p, [r; 3]), &mut buf);
        for &j in buf.iter() {
            let j = j as usize;
            if seeds[j].side == seeds[i].side && dist(seeds[j].p, p) < r {
                blocked[j] = true;
            }
        }
    }
    seeds.iter().zip(taken).filter(|(_, t)| *t).map(|(s, _)| *s).collect()
}

/// Mean initial direction of the strands rooted within `r` of `p` (on
/// `side` of the parting when it is not 0), or `None`.
fn flow(st: &[Prepared], grid: &Grid, p: Point3, r: f32, side: i8, buf: &mut Vec<u32>) -> Option<Vec3> {
    let mut rr = r;
    for _ in 0..3 {
        grid.query(sub(p, [rr; 3]), add(p, [rr; 3]), buf);
        let mut acc = [0.0f32; 3];
        let mut n = 0;
        for &i in buf.iter() {
            let s = &st[i as usize];
            if side != 0 && s.side != 0 && s.side != side {
                continue;
            }
            let d = dist(s.samples[0], p);
            if d > rr {
                continue;
            }
            let dir = normalize(sub(s.samples[2.min(s.samples.len() - 1)], s.samples[0]));
            // Baby hairs say most about the hairline itself.
            let w = if s.kind == SKind::Baby { 2.0 } else { 1.0 } / (d + 0.004);
            acc = add(acc, scale(dir, w));
            n += 1;
        }
        if n > 0 && length(acc) > 1e-9 {
            return Some(normalize(acc));
        }
        rr *= 2.0;
    }
    None
}

/// Mean initial direction of the clump and dense strands rooted within
/// `r` of `p` (widening up to 4 times), weighted by closeness, or `None`.
fn main_flow(st: &[Prepared], grid: &Grid, p: Point3, r: f32, buf: &mut Vec<u32>) -> Option<Vec3> {
    let mut rr = r;
    for _ in 0..3 {
        grid.query(sub(p, [rr; 3]), add(p, [rr; 3]), buf);
        let mut acc = [0.0f32; 3];
        for &i in buf.iter() {
            let s = &st[i as usize];
            if !matches!(s.kind, SKind::Clump | SKind::Dense) {
                continue;
            }
            let d = dist(s.samples[0], p);
            if d > rr {
                continue;
            }
            let dir = normalize(sub(s.samples[2.min(s.samples.len() - 1)], s.samples[0]));
            acc = add(acc, scale(dir, 1.0 / (d + 0.004)));
        }
        if length(acc) > 1e-9 {
            return Some(normalize(acc));
        }
        rr *= 2.0;
    }
    None
}

/// Builds the band cards (hairline and parting) as a standalone card set;
/// [`append`] adds them to the output.
pub(crate) fn band_cards(scalp: &Scalp, ss: &Surface, head: &Surface, st: &[Prepared], opts: &CardOptions) -> HairCards {
    let mut out = HairCards::default();
    if !opts.band.hairline && !(opts.band.parting && scalp.plane.is_some()) {
        return out;
    }
    let (sp, len, rows) = tier_params(opts);
    let rboxes: Vec<(Point3, Point3)> = st.iter().map(|s| (s.samples[0], s.samples[0])).collect();
    let rgrid = Grid::build(&rboxes, 0.01);
    let mut buf = Vec::new();
    let mut seeds = Vec::new();
    if opts.band.hairline {
        seeds.extend(space_out(&hairline_points(scalp, 0.001), sp));
    }
    let hair_n = seeds.len();
    if opts.band.parting {
        seeds.extend(space_out(&parting_points(scalp, 0.001), 0.8 * sp));
    }
    for (si, seed) in seeds.iter().enumerate() {
        let parting = si >= hair_n;
        let wf = if opts.band.width_factor > 0.0 { opts.band.width_factor } else { 2.0 };
        let (l, w) = if parting { (1.3 * len, 1.6 * sp) } else { (len, wf * sp) };
        // Root: just inside the band edge.
        let start = if parting {
            add(seed.p, scale(seed.out, 0.0008))
        } else {
            add(seed.p, scale(seed.out, 0.001))
        };
        let Some(h) = ss.closest(start, &mut buf) else { continue };
        let n0 = ss.normal_at(h.tri, h.bary);
        let out_t = tangent(seed.out, n0, [0.0, -1.0, 0.0]);
        let f = flow(st, &rgrid, h.point, 0.012, seed.side, &mut buf).unwrap_or(out_t);
        let f = tangent(f, n0, out_t);
        let d = if parting {
            // Away from the plane, bending with the flow on this side.
            let d = tangent(add(scale(out_t, 0.6), scale(f, 0.8)), n0, out_t);
            let a = dot(d, out_t);
            if a < 0.3 {
                tangent(add(d, scale(out_t, 0.3 - a + 0.05)), n0, out_t)
            } else {
                d
            }
        } else if dot(f, out_t) < -0.2 {
            // The flow leaves the scalp over the face (a fringe): lie the
            // card back into the hair instead.
            tangent(add(out_t, scale(f, 0.3)), n0, out_t)
        } else {
            f
        };
        let tile = pick_tile(&opts.tiles, TileKind::Dense, w, si as u32);
        let root = StrandRoot { tri: h.tri, bary: h.bary };
        let uv = Uv::Start(opts.band.uv_start);
        let Some(first) = lay(&mut out, head, opts, (h.point, n0), d, (l, w, rows), tile, uv, &mut buf) else { continue };
        if parting {
            keep_side(&mut out.positions[first as usize..], scalp, seed.side);
        }
        push_strip_tris(&mut out, first, rows);
        out.cards.push(Card {
            kind: CardKind::Band,
            clump: u32::MAX,
            strands: 0,
            root,
            first_vertex: first,
            rows,
            strip: tile.map_or(0, |t| t as u32),
            length: l,
            chain: None,
        });
    }
    out
}

/// How a lying card maps onto its tile.
#[derive(Clone, Copy, Debug)]
enum Uv {
    /// From this share down the tile (its dense part), keeping the whole
    /// card on it.
    Start(f32),
    /// The whole tile stretched over the card.
    Fit,
}

/// Lays one card of `rows` rows on the head from `root` (point and normal)
/// along `d`, following the surface: `(length, width, rows)`. Returns its
/// first vertex, or `None` (nothing added) if the head runs out.
#[allow(clippy::too_many_arguments)]
fn lay(
    out: &mut HairCards,
    head: &Surface,
    opts: &CardOptions,
    root: (Point3, Vec3),
    mut d: Vec3,
    (l, w, rows): (f32, f32, u32),
    tile: Option<usize>,
    uv: Uv,
    buf: &mut Vec<u32>,
) -> Option<u32> {
    let first = out.positions.len() as u32;
    let (mut q, mut nq) = root;
    for j in 0..rows {
        if j > 0 {
            let step = add(q, scale(d, l / (rows - 1) as f32));
            match head.closest(step, buf) {
                Some(hh) => {
                    nq = head.normal_at(hh.tri, hh.bary);
                    q = hh.point;
                    d = tangent(d, nq, d);
                }
                None => {
                    out.positions.truncate(first as usize);
                    out.normals.truncate(first as usize);
                    out.uvs.truncate(first as usize);
                    return None;
                }
            }
        }
        let fr = j as f32 / (rows - 1) as f32;
        let lift = ROOT_LIFT + (BAND_LIFT - ROOT_LIFT) * fr;
        let c = add(q, scale(nq, lift));
        let side = normalize(cross(d, nq));
        let hw = 0.5 * w * (1.0 - 0.2 * fr);
        out.positions.push(sub(c, scale(side, hw)));
        out.positions.push(add(c, scale(side, hw)));
        out.normals.push(nq);
        out.normals.push(nq);
        let s = l * fr;
        match tile {
            Some(ti) => {
                let tl = opts.tiles[ti].length;
                let s = match uv {
                    Uv::Start(u) => s + (u.clamp(0.0, 0.9) * tl).min((tl - l).max(0.0)),
                    Uv::Fit => fr * tl,
                };
                out.uvs.push(tile_uv(&opts.tiles[ti], 0, s));
                out.uvs.push(tile_uv(&opts.tiles[ti], 1, s));
            }
            None => {
                let v = opts.atlas[1] + (opts.atlas[3] - opts.atlas[1]) * fr;
                let s1 = opts.atlas[0] + (opts.atlas[2] - opts.atlas[0]) / opts.atlas_strips.max(1) as f32;
                out.uvs.push([opts.atlas[0], v]);
                out.uvs.push([s1, v]);
            }
        }
    }
    Some(first)
}

/// Rows of a baby card for a tier.
fn baby_rows(opts: &CardOptions) -> u32 {
    if opts.tier.triangle_budget() >= 10_000 {
        3
    } else {
        2
    }
}

/// Coverage wanted at a scalp point (1 with no coverage given).
fn coverage_near(scalp: &Scalp, ss: &Surface, p: Point3, buf: &mut Vec<u32>) -> f32 {
    if scalp.coverage.is_empty() {
        return 1.0;
    }
    let Some(h) = ss.closest(p, buf) else { return 1.0 };
    let t = scalp.triangles[h.tri as usize];
    (0..3).map(|k| h.bary[k] * scalp.coverage_at(t[k] as usize)).sum()
}

/// Baby hair as flat clumped cards lying on the scalp: the baby strands'
/// roots are spaced out to about `opts.band.baby_cards` seeds; each seed
/// gets one card of `opts.band.baby_size` on the baby tile, combed with the
/// baby strands around it. A card whose tip would leave the wanted
/// coverage (onto the face) starts further back.
pub(crate) fn baby_cards(scalp: &Scalp, ss: &Surface, head: &Surface, st: &[Prepared], opts: &CardOptions) -> HairCards {
    let mut out = HairCards::default();
    let want = opts.band.baby_cards as usize;
    let mboxes: Vec<(Point3, Point3)> = st.iter().map(|s| (s.samples[0], s.samples[0])).collect();
    let mgrid = Grid::build(&mboxes, 0.01);
    let mut nb = Vec::new();
    // With main_flow, only baby strands among the main hair (no fuzz cards
    // on a faded nape).
    let babies: Vec<usize> = (0..st.len())
        .filter(|&i| st[i].kind == SKind::Baby)
        .filter(|&i| !opts.main_flow || super::build::near_main(st, &mgrid, st[i].samples[0], super::cleanup::NEAR_MAIN, opts.min_strand_length, &mut nb))
        .collect();
    if want == 0 || babies.is_empty() {
        return out;
    }
    let seeds: Vec<Seed> = babies.iter().map(|&i| Seed { p: st[i].samples[0], out: [0.0; 3], side: 0 }).collect();
    // The smallest spacing that keeps at most `want` seeds (bisection).
    let (mut lo, mut hi) = (0.001f32, 0.05f32);
    for _ in 0..14 {
        let mid = 0.5 * (lo + hi);
        if space_out(&seeds, mid).len() > want {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let r = hi;
    let picked = space_out(&seeds, r);
    let bboxes: Vec<(Point3, Point3)> = babies.iter().map(|&i| (st[i].samples[0], st[i].samples[0])).collect();
    let bgrid = Grid::build(&bboxes, r.max(0.004));
    let mut buf = Vec::new();
    let [w, l] = opts.band.baby_size;
    let rows = baby_rows(opts);
    for (si, seed) in picked.iter().enumerate() {
        // Flow: the main strands' around the seed (main_flow), else the
        // mean root direction of the baby strands within r.
        let main = if opts.main_flow { main_flow(st, &mgrid, seed.p, 0.012, &mut nb) } else { None };
        let mut acc = main.unwrap_or([0.0f32; 3]);
        if main.is_none() {
            bgrid.query(sub(seed.p, [r; 3]), add(seed.p, [r; 3]), &mut nb);
            for &k in nb.iter() {
                let s = &st[babies[k as usize]];
                if dist(s.samples[0], seed.p) > r {
                    continue;
                }
                let dir = normalize(sub(s.samples[2.min(s.samples.len() - 1)], s.samples[0]));
                acc = add(acc, dir);
            }
        }
        let Some(h) = ss.closest(seed.p, &mut buf) else { continue };
        let n0 = ss.normal_at(h.tri, h.bary);
        let mut d = tangent(acc, n0, [0.0, -1.0, 0.0]);
        let mut root = h.point;
        // Keep the tip in the hair: back the root up along the flow, then
        // turn the card round if that is not enough.
        let tip = add(root, scale(d, l));
        if coverage_near(scalp, ss, tip, &mut buf) < 0.35 {
            let back = sub(root, scale(d, 0.5 * l));
            if coverage_near(scalp, ss, add(back, scale(d, l)), &mut buf) >= 0.35 {
                root = back;
            } else if opts.main_flow {
                // Combed with the main flow: end at the seed instead of
                // turning against the hair around it.
                root = sub(root, scale(d, l));
            } else {
                d = scale(d, -1.0);
            }
        }
        let Some(hr) = ss.closest(root, &mut buf) else { continue };
        let nr = ss.normal_at(hr.tri, hr.bary);
        let d = tangent(d, nr, d);
        // Some size variety, as clumps vary.
        let jit = 0.85 + 0.3 * hash01(si as u64);
        let (lj, wj) = (l * jit, w * (1.15 - 0.3 * hash01(si as u64 ^ 0x5bd1)));
        let tile = pick_tile(&opts.tiles, TileKind::Hairline, wj, si as u32);
        let Some(first) = lay(&mut out, head, opts, (hr.point, nr), d, (lj, wj, rows), tile, Uv::Fit, &mut buf) else { continue };
        push_strip_tris(&mut out, first, rows);
        out.cards.push(Card {
            kind: CardKind::Baby,
            clump: u32::MAX,
            strands: 0,
            root: StrandRoot { tri: hr.tri, bary: hr.bary },
            first_vertex: first,
            rows,
            strip: tile.map_or(0, |t| t as u32),
            length: lj,
            chain: None,
        });
    }
    out
}

/// A deterministic number in 0..1 from `i`.
fn hash01(i: u64) -> f32 {
    let h = i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40;
    h as f32 / (1u64 << 24) as f32
}

/// Keeps points on `side` of the parting plane (in front of `from_z`),
/// 0.5 mm clear of it.
fn keep_side(pts: &mut [Point3], scalp: &Scalp, side: i8) {
    let Some(pl) = scalp.plane else { return };
    if side == 0 {
        return;
    }
    let s = side as f32;
    for p in pts {
        if p[2] > pl.from_z && s * (p[0] - pl.x) < 0.0005 {
            p[0] = pl.x + s * 0.0005;
        }
    }
}

/// Appends a band card set to `out` (vertex indices shifted).
pub(crate) fn append(out: &mut HairCards, bands: &HairCards) {
    let base = out.positions.len() as u32;
    out.positions.extend_from_slice(&bands.positions);
    out.normals.extend_from_slice(&bands.normals);
    out.uvs.extend_from_slice(&bands.uvs);
    out.triangles.extend(bands.triangles.iter().map(|t| t.map(|v| v + base)));
    out.cards.extend(bands.cards.iter().map(|c| Card {
        first_vertex: c.first_vertex + base,
        ..*c
    }));
}

/// Keeps every guide card rooted near the parting on its own side of it:
/// rows within 40 mm (along the card) of a root that lies within 25 mm of
/// the plane are moved off the far side.
pub(crate) fn guard_parting(out: &mut HairCards, scalp: &Scalp) {
    let Some(pl) = scalp.plane else { return };
    for c in &out.cards {
        if c.kind != CardKind::Guide {
            continue;
        }
        let a = c.first_vertex as usize;
        let r = super::geom::lerp3(out.positions[a], out.positions[a + 1], 0.5);
        if r[2] <= pl.from_z || (r[0] - pl.x).abs() > 0.025 {
            continue;
        }
        let side = if r[0] >= pl.x { 1i8 } else { -1 };
        let mut s = 0.0f32;
        let mut prev = r;
        for j in 0..c.rows as usize {
            let m = super::geom::lerp3(out.positions[a + 2 * j], out.positions[a + 2 * j + 1], 0.5);
            s += dist(prev, m);
            prev = m;
            if s > 0.04 {
                break;
            }
            keep_side(&mut out.positions[a + 2 * j..a + 2 * j + 2], scalp, side);
        }
    }
}
