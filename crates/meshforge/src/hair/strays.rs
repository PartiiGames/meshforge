//! Stray clump cards on baked hair: the measure and the post-process.
//!
//! **Measure** ([`stray_views`]). A card is a *stray* in a view when one of
//! its vertices lies more than `outside` (15 mm) from the silhouette of all
//! the *other* cards, seen front-on (x, y) or side-on (z, y). A card lying
//! on the hair mass always has other cards behind or beside it; a card that
//! stands off the mass (a clump at the shoulder, a card lifted off the
//! crown) is drawn alone against the background. Hair only: the body and
//! clothes are not part of the outline.
//!
//! **Post-process** ([`fix_strays`]). Only cards that are strays at rest
//! (front or side) move; every other vertex keeps its position and weights
//! bit for bit. A stray card is treated as a chain of its rows, root row
//! fixed:
//!
//! - each row keeps its own shape (its vertices move rigidly with the
//!   row's centre and turn with the card's local direction), and the
//!   distance between consecutive row centres is kept, so the card neither
//!   tears nor stretches;
//! - the rows are drawn towards the nearest point of the hair mass (the
//!   cards that are not strays) until they lie within `target` of it;
//! - after every step the rows are pushed out of the obstacles (head, body
//!   and garment surfaces) to at least `clearance` outside, and the chain
//!   lengths are restored from the root down.
//!
//! Optionally (`reweight`) a moved card's rows take the skin weights of the
//! mass vertex they settle next to, so the card rides with that part of
//! the mass when the chains swing.

use super::geom::{dist, Grid, Surface};
use super::metrics::card_ids;
use super::TriSurface;
use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};

/// Skin weights per vertex: 4 bone indices, 4 weights.
pub type Weights4 = ([u16; 4], [f32; 4]);

/// Options of the stray measure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrayOptions {
    /// How far outside the other cards' silhouette a vertex must lie to
    /// make its card a stray, metres (hlab: 15 mm).
    pub outside: f32,
    /// Raster pixel size, metres.
    pub pixel: f32,
}

impl Default for StrayOptions {
    fn default() -> Self {
        StrayOptions { outside: 0.015, pixel: 0.002 }
    }
}

/// Stray cards per view (card ids as in [`card_ids`], ascending).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrayViews {
    /// Strays seen front-on (projected on x, y).
    pub front: Vec<u32>,
    /// Strays seen side-on (projected on z, y).
    pub side: Vec<u32>,
}

impl StrayViews {
    /// Front plus side (a card stray in both counts twice, as hlab counts).
    pub fn total(&self) -> usize {
        self.front.len() + self.side.len()
    }

    /// Cards stray in either view (sorted, unique).
    pub fn union(&self) -> Vec<u32> {
        let mut u: Vec<u32> = self.front.iter().chain(&self.side).copied().collect();
        u.sort_unstable();
        u.dedup();
        u
    }
}

/// A 2D coverage raster of the cards in one view.
struct Plane {
    lo: [f32; 2],
    px: f32,
    w: usize,
    h: usize,
    axes: [usize; 2],
}

impl Plane {
    fn new(pos: &[Point3], used: &[bool], axes: [usize; 2], px: f32, margin: f32) -> Plane {
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        for (p, _) in pos.iter().zip(used).filter(|(p, &u)| u && p.iter().all(|c| c.is_finite())) {
            for k in 0..2 {
                lo[k] = lo[k].min(p[axes[k]]);
                hi[k] = hi[k].max(p[axes[k]]);
            }
        }
        if !lo[0].is_finite() {
            lo = [0.0; 2];
            hi = [0.0; 2];
        }
        let lo = [lo[0] - margin, lo[1] - margin];
        let w = (((hi[0] + margin - lo[0]) / px).ceil() as usize).clamp(1, 8192);
        let h = (((hi[1] + margin - lo[1]) / px).ceil() as usize).clamp(1, 8192);
        Plane { lo, px, w, h, axes }
    }

    fn uv(&self, p: Point3) -> [f32; 2] {
        [(p[self.axes[0]] - self.lo[0]) / self.px, (p[self.axes[1]] - self.lo[1]) / self.px]
    }

    fn pixel(&self, p: Point3) -> Option<usize> {
        let [u, v] = self.uv(p);
        if !(u >= 0.0 && v >= 0.0) {
            return None;
        }
        let (x, y) = (u as usize, v as usize);
        (x < self.w && y < self.h).then_some(y * self.w + x)
    }

    /// Pixel centres inside the projected triangle (either winding).
    fn raster(&self, t: [Point3; 3], mut f: impl FnMut(usize)) {
        let [a, b, c] = t.map(|p| self.uv(p));
        if !(a.iter().chain(&b).chain(&c).all(|x| x.is_finite())) {
            return;
        }
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-9 {
            return;
        }
        let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as usize;
        let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as usize;
        let x1 = (a[0].max(b[0]).max(c[0]).ceil().max(0.0) as usize).min(self.w - 1);
        let y1 = (a[1].max(b[1]).max(c[1]).ceil().max(0.0) as usize).min(self.h - 1);
        let inv = 1.0 / area;
        for y in y0..=y1 {
            let py = y as f32 + 0.5;
            for x in x0..=x1 {
                let px = x as f32 + 0.5;
                let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) * inv;
                let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) * inv;
                if w0 < 0.0 || w1 < 0.0 || w0 + w1 > 1.0 {
                    continue;
                }
                f(y * self.w + x);
            }
        }
    }
}

/// Stray cards of a card mesh in the front and side views (see the module
/// docs). `tri_card` gives each triangle's card (as [`card_ids`]).
pub fn stray_views(pos: &[Point3], tris: &[[u32; 3]], tri_card: &[u32], ncards: u32, opts: &StrayOptions) -> StrayViews {
    let mut used = vec![false; pos.len()];
    let mut vcard = vec![u32::MAX; pos.len()];
    for (t, &c) in tris.iter().zip(tri_card) {
        for &v in t {
            used[v as usize] = true;
            vcard[v as usize] = c;
        }
    }
    let mut by_card: Vec<Vec<u32>> = vec![Vec::new(); ncards as usize];
    for (i, &c) in tri_card.iter().enumerate() {
        by_card[c as usize].push(i as u32);
    }
    let mut verts_of: Vec<Vec<u32>> = vec![Vec::new(); ncards as usize];
    for (v, &c) in vcard.iter().enumerate() {
        if c != u32::MAX {
            verts_of[c as usize].push(v as u32);
        }
    }
    let tri = |i: u32| tris[i as usize].map(|v| pos[v as usize]);
    let mut out = StrayViews::default();
    for (vi, axes) in [[0usize, 1usize], [2, 1]].into_iter().enumerate() {
        let pl = Plane::new(pos, &used, axes, opts.pixel, opts.outside + 4.0 * opts.pixel);
        // Distinct cards per pixel.
        let mut cnt = vec![0u16; pl.w * pl.h];
        let mut last = vec![u32::MAX; pl.w * pl.h];
        for (c, ts) in by_card.iter().enumerate() {
            for &t in ts {
                pl.raster(tri(t), |k| {
                    if last[k] != c as u32 {
                        last[k] = c as u32;
                        cnt[k] = cnt[k].saturating_add(1);
                    }
                });
            }
        }
        let r = (opts.outside / opts.pixel).ceil() as i64;
        let r2 = (opts.outside / opts.pixel).powi(2);
        let mut strays = Vec::new();
        let mut own: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for c in 0..ncards as usize {
            let lone: Vec<usize> = verts_of[c].iter().filter_map(|&v| pl.pixel(pos[v as usize])).filter(|&k| cnt[k] <= 1).collect();
            if lone.is_empty() {
                continue;
            }
            own.clear();
            for &t in &by_card[c] {
                pl.raster(tri(t), |k| {
                    own.insert(k);
                });
            }
            let others = |k: usize| cnt[k] as i32 - own.contains(&k) as i32 >= 1;
            let far = lone.iter().any(|&k| {
                let (x0, y0) = ((k % pl.w) as i64, (k / pl.w) as i64);
                for dy in -r..=r {
                    for dx in -r..=r {
                        if (dx * dx + dy * dy) as f32 > r2 {
                            continue;
                        }
                        let (x, y) = (x0 + dx, y0 + dy);
                        if x < 0 || y < 0 || x >= pl.w as i64 || y >= pl.h as i64 {
                            continue;
                        }
                        if others(y as usize * pl.w + x as usize) {
                            return false;
                        }
                    }
                }
                true
            });
            if far {
                strays.push(c as u32);
            }
        }
        if vi == 0 {
            out.front = strays;
        } else {
            out.side = strays;
        }
    }
    out
}

/// One card's rows, root first: vertex indices per row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardRows {
    /// Rows from the root, each the vertices sharing one `along` value.
    pub rows: Vec<Vec<u32>>,
}

/// Groups each card's vertices into rows by their `along` value (root 0 to
/// tip 1, e.g. hlab's vertex colour B), root first. `None` for a card whose
/// rows cannot be told apart (fewer than 2 rows, or rows of different
/// sizes): such a card is never moved.
pub fn card_rows(nverts: usize, tris: &[[u32; 3]], tri_card: &[u32], ncards: u32, along: &[f32]) -> Vec<Option<CardRows>> {
    let mut verts: Vec<Vec<u32>> = vec![Vec::new(); ncards as usize];
    let mut seen = vec![false; nverts];
    for (t, &c) in tris.iter().zip(tri_card) {
        for &v in t {
            if !seen[v as usize] {
                seen[v as usize] = true;
                verts[c as usize].push(v);
            }
        }
    }
    verts
        .into_iter()
        .map(|mut vs| {
            if vs.iter().any(|&v| along.get(v as usize).is_none_or(|a| !a.is_finite())) {
                return None;
            }
            vs.sort_by(|&a, &b| along[a as usize].total_cmp(&along[b as usize]).then(a.cmp(&b)));
            let mut rows: Vec<Vec<u32>> = Vec::new();
            for v in vs {
                match rows.last_mut() {
                    Some(r) if (along[r[0] as usize] - along[v as usize]).abs() < 1e-4 => r.push(v),
                    _ => rows.push(vec![v]),
                }
            }
            let n = rows.first().map(|r| r.len()).unwrap_or(0);
            (rows.len() >= 2 && rows.iter().all(|r| r.len() == n)).then_some(CardRows { rows })
        })
        .collect()
}

/// Options of the post-process.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FixOptions {
    /// The stray measure (which cards move).
    pub stray: StrayOptions,
    /// How close to the mass a row is drawn, metres.
    pub target: f32,
    /// Least distance kept outside the obstacles, metres.
    pub clearance: f32,
    /// Pull / constrain iterations per pass.
    pub iterations: u32,
    /// Measure-and-fix passes (a card freed by moving its neighbour can
    /// turn stray; later passes take it).
    pub passes: u32,
    /// Moved rows take the skin weights of the mass vertex they settle by.
    pub reweight: bool,
}

impl Default for FixOptions {
    fn default() -> Self {
        FixOptions { stray: StrayOptions::default(), target: 0.005, clearance: 0.004, iterations: 24, passes: 3, reweight: false }
    }
}

/// What to fix.
pub struct FixInput<'a> {
    /// Card vertices (rest pose), metres.
    pub pos: &'a [Point3],
    /// Card triangles.
    pub tris: &'a [[u32; 3]],
    /// Root (0) to tip (1) along each vertex's card.
    pub along: &'a [f32],
    /// Skin weights per vertex (bone indices on the caller's skeleton).
    pub weights: &'a [Weights4],
    /// Surfaces the cards must stay outside of (head, body, garments).
    pub obstacles: &'a [&'a TriSurface],
}

/// What the post-process did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FixReport {
    /// Cards in the mesh.
    pub cards: u32,
    /// Strays at rest before.
    pub before: StrayViews,
    /// Strays at rest after.
    pub after: StrayViews,
    /// Cards moved (ascending).
    pub moved: Vec<u32>,
    /// Stray cards left alone because their rows could not be read.
    pub skipped: Vec<u32>,
    /// Largest vertex move, mm.
    pub max_move_mm: f32,
    /// Mean vertex move over moved cards, mm.
    pub mean_move_mm: f32,
}

/// The fixed cards: positions and weights for every input vertex (only
/// moved cards differ from the input).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FixResult {
    /// Positions, metres.
    pub pos: Vec<Point3>,
    /// Skin weights.
    pub weights: Vec<Weights4>,
    /// Report.
    pub report: FixReport,
}

fn rot_between(a: Vec3, b: Vec3) -> [f32; 4] {
    let (a, b) = (normalize(a), normalize(b));
    let d = dot(a, b);
    if d < -0.9999 {
        let mut ax = cross([1.0, 0.0, 0.0], a);
        if length(ax) < 1e-4 {
            ax = cross([0.0, 1.0, 0.0], a);
        }
        let ax = normalize(ax);
        return [ax[0], ax[1], ax[2], 0.0];
    }
    let c = cross(a, b);
    let q = [c[0], c[1], c[2], 1.0 + d];
    let l = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-12);
    q.map(|v| v / l)
}

fn qrot(q: [f32; 4], v: Vec3) -> Vec3 {
    let u = [q[0], q[1], q[2]];
    let t = scale(cross(u, v), 2.0);
    add(add(v, scale(t, q[3])), cross(u, t))
}

/// Nearest mass vertex to `p` (grid of mass points).
struct Mass {
    pts: Vec<Point3>,
    idx: Vec<u32>,
    grid: Grid,
}

impl Mass {
    fn new(pos: &[Point3], keep: impl Fn(usize) -> bool) -> Mass {
        let idx: Vec<u32> = (0..pos.len()).filter(|&v| keep(v) && pos[v].iter().all(|c| c.is_finite())).map(|v| v as u32).collect();
        let pts: Vec<Point3> = idx.iter().map(|&v| pos[v as usize]).collect();
        let boxes: Vec<(Point3, Point3)> = pts.iter().map(|&p| (p, p)).collect();
        let grid = Grid::build(&boxes, 0.01);
        Mass { pts, idx, grid }
    }

    fn nearest(&self, p: Point3, buf: &mut Vec<u32>) -> Option<(Point3, u32)> {
        if self.pts.is_empty() {
            return None;
        }
        let mut r = self.grid.cell();
        for _ in 0..12 {
            self.grid.query(sub(p, [r; 3]), add(p, [r; 3]), buf);
            let best = buf
                .iter()
                .map(|&i| (dist(self.pts[i as usize], p), i))
                .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            if let Some((d, i)) = best {
                if d <= r {
                    return Some((self.pts[i as usize], self.idx[i as usize]));
                }
            }
            r *= 2.0;
        }
        None
    }
}

/// Lays one stray card onto the mass (see the module docs). Returns the new
/// row centres.
fn settle(centres: &[Point3], mass: &Mass, obstacles: &[Surface], opts: &FixOptions) -> Vec<Point3> {
    let n = centres.len();
    let seg: Vec<f32> = (1..n).map(|i| dist(centres[i], centres[i - 1])).collect();
    let mut c = centres.to_vec();
    let mut buf = Vec::new();
    for _ in 0..opts.iterations {
        // Pull towards the mass.
        for p in c.iter_mut().skip(1) {
            if let Some((m, _)) = mass.nearest(*p, &mut buf) {
                let d = dist(*p, m);
                if d > opts.target {
                    let goal = add(m, scale(sub(*p, m), opts.target / d));
                    *p = add(*p, scale(sub(goal, *p), 0.5));
                }
            }
        }
        // Lengths from the root down, then out of the obstacles.
        for i in 1..n {
            let d = sub(c[i], c[i - 1]);
            let l = length(d);
            c[i] = if l > 1e-9 { add(c[i - 1], scale(d, seg[i - 1] / l)) } else { add(c[i - 1], sub(centres[i], centres[i - 1])) };
            for s in obstacles {
                if !s.near(c[i], opts.clearance) {
                    continue;
                }
                if let Some((sd, h)) = s.signed(c[i], &mut buf) {
                    if sd < opts.clearance {
                        let nrm = s.normal_at(h.tri, h.bary);
                        c[i] = add(h.point, scale(nrm, opts.clearance));
                    }
                }
            }
        }
    }
    c
}

/// Moves the stray cards of a baked card mesh back onto the hair mass (see
/// the module docs). Deterministic.
pub fn fix_strays(inp: &FixInput, opts: &FixOptions) -> FixResult {
    let (tri_card, ncards) = card_ids(inp.pos.len(), inp.tris);
    let rows = card_rows(inp.pos.len(), inp.tris, &tri_card, ncards, inp.along);
    let mut vcard = vec![u32::MAX; inp.pos.len()];
    for (t, &c) in inp.tris.iter().zip(&tri_card) {
        for &v in t {
            vcard[v as usize] = c;
        }
    }
    let obstacles: Vec<Surface> = inp.obstacles.iter().map(|s| Surface::new(&s.positions, &s.triangles)).collect();
    let mut pos = inp.pos.to_vec();
    let mut w = inp.weights.to_vec();
    let before = stray_views(&pos, inp.tris, &tri_card, ncards, &opts.stray);
    let mut moved = vec![false; ncards as usize];
    let mut skipped = Vec::new();
    let mut views = before.clone();
    for _ in 0..opts.passes.max(1) {
        let todo: Vec<u32> = views.union().into_iter().filter(|&c| !moved[c as usize]).collect();
        if todo.is_empty() {
            break;
        }
        let is_todo = {
            let mut m = vec![false; ncards as usize];
            for &c in &todo {
                m[c as usize] = true;
            }
            m
        };
        // The mass: every card not being moved now (cards moved in an
        // earlier pass count: they lie on the mass already).
        let mass = Mass::new(&pos, |v| vcard[v] != u32::MAX && !is_todo[vcard[v] as usize]);
        let mut buf = Vec::new();
        for &c in &todo {
            let Some(cr) = &rows[c as usize] else {
                skipped.push(c);
                continue;
            };
            let centre = |r: &Vec<u32>, p: &[Point3]| scale(r.iter().fold([0.0; 3], |a, &v| add(a, p[v as usize])), 1.0 / r.len() as f32);
            let old: Vec<Point3> = cr.rows.iter().map(|r| centre(r, &pos)).collect();
            let new = settle(&old, &mass, &obstacles, opts);
            let nr = old.len();
            let tangent = |p: &[Point3], i: usize| {
                let (a, b) = if i == 0 { (p[0], p[1]) } else if i + 1 >= nr { (p[i - 1], p[i]) } else { (p[i - 1], p[i + 1]) };
                sub(b, a)
            };
            for (i, r) in cr.rows.iter().enumerate().skip(1) {
                let q = rot_between(tangent(&old, i), tangent(&new, i));
                for &v in r {
                    let off = sub(pos[v as usize], old[i]);
                    pos[v as usize] = add(new[i], qrot(q, off));
                }
                if opts.reweight {
                    if let Some((_, mv)) = mass.nearest(new[i], &mut buf) {
                        let wm = inp.weights[mv as usize];
                        for &v in r {
                            w[v as usize] = wm;
                        }
                    }
                }
            }
            moved[c as usize] = true;
        }
        views = stray_views(&pos, inp.tris, &tri_card, ncards, &opts.stray);
    }
    skipped.sort_unstable();
    skipped.dedup();
    let mut maxm = 0.0f32;
    let mut sum = 0.0f64;
    let mut cnt = 0u32;
    for v in 0..pos.len() {
        if vcard[v] != u32::MAX && moved[vcard[v] as usize] {
            let d = dist(pos[v], inp.pos[v]);
            maxm = maxm.max(d);
            sum += d as f64;
            cnt += 1;
        }
    }
    FixResult {
        pos,
        weights: w,
        report: FixReport {
            cards: ncards,
            before,
            after: views,
            moved: (0..ncards).filter(|&c| moved[c as usize]).collect(),
            skipped,
            max_move_mm: maxm * 1e3,
            mean_move_mm: if cnt > 0 { (sum / cnt as f64) as f32 * 1e3 } else { 0.0 },
        },
    }
}
