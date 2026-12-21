//! Which open loops `fill_holes` fills together (an outline and the holes
//! inside it) and which on their own.
//!
//! Loops are taken largest first (by the length of their Newell normal,
//! twice their area). A loop joins the group of the first, largest, seed
//! (a loop that joined no group) it lies in:
//!
//! - its normal is parallel or opposite to the seed's within about 10
//!   degrees;
//! - its bounding box lies in the seed's, both padded by the plane
//!   tolerance below (a rim a rounding step off a bisect plane counts);
//! - every one of its vertices is within 1e-4 of the seed's size of the
//!   seed's plane (so the two faces of an opening through a thin panel,
//!   even a tapered one, stay apart);
//! - seen along the seed's normal, one of its vertices is strictly inside
//!   the seed's outline and none of its edges touches or crosses an edge of
//!   the outline (so it lies inside a concave outline too).
//!
//! A loop in the seed's plane whose box overlaps the seed's (padded) and
//! that crosses its outline, or has a vertex strictly inside it and
//! touches it (a shared vertex, say), conflicts: its cap and the seed's
//! would overlap, so it and the seed's whole group are left unfilled
//! (`open`). A loop that only shares a vertex with an outline from outside
//! is fine. Otherwise it seeds a group of its own, filled along its own
//! normal.
//!
//! A loop that touches the outline only through the outline itself (its
//! vertices, or along its edges, collinear contact included), with no
//! vertex strictly inside and no proper crossing, is split at the outline
//! vertices on its edges and the middle of each piece is placed: a piece
//! strictly inside the outline (a chord or a run through its vertices)
//! conflicts, and so does a loop with every piece on the outline (the two
//! caps would coincide). Pieces outside or along the outline are fine.
//! "On the outline" means within 1e-9 of the outline's size, so contact
//! is caught when the loops share exact positions (shared vertices, or a
//! vertex on an axis-aligned edge). A vertex placed on a slanted outline
//! edge is rounded off it by f32 and counts as inside or outside: inside,
//! the loop conflicts (both left open); outside, it is a separate face.
//! Comparing with the seed (not with any member) keeps loops spread around
//! a curved surface apart, and the seed's normal never cancels.
//!
//! Seeds are found through a 3D grid of their bounding boxes, and each
//! seed's outline gets a 2D grid of its edges when a loop is first tested
//! against it, so the work grows with the loops' sizes, not with their
//! count squared. The work is bounded ([`GROUP_WORK`]); if it runs out,
//! no loop is filled (a hole left out of its outline's group would be
//! capped over).

use crate::handles::VertId;
use crate::math::Vec3;
use crate::mesh::Mesh;
use std::collections::HashMap;

/// Steps the grouping may take (grid cells, candidate tests, edge tests).
pub(crate) const GROUP_WORK: u64 = 1 << 28;

/// A seed covering more grid cells than this is kept in a list every loop
/// is tested against, not in the cells.
const LARGE_SEED_CELLS: u64 = 1 << 12;

type P3 = [f64; 3];
type P2 = [f64; 2];

fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

struct Info {
    /// Unit normal (zero for a degenerate loop).
    n: P3,
    len: f64,
    c: P3,
    lo: P3,
    hi: P3,
}

/// A seed's outline in its own plane, with a grid of its edges.
struct Outline {
    basis: [P3; 2],
    pts: Vec<P2>,
    lo: P2,
    hi: P2,
    cell: f64,
    nx: usize,
    ny: usize,
    /// Edge indices per cell (row-major), built on first use.
    cells: Vec<Vec<u32>>,
    eps: f64,
}

impl Outline {
    fn new(mesh: &Mesh, l: &[VertId], n: P3) -> Self {
        let (u, v) = super::fill_loops::plane_basis(if n == [0.0; 3] {
            [0.0, 0.0, 1.0]
        } else {
            n.map(|x| x as f32)
        });
        let basis = [u.map(|x| x as f64), v.map(|x| x as f64)];
        let pts: Vec<P2> = l
            .iter()
            .map(|&x| {
                let p = mesh.position(x).map(|q| q as f64);
                [dot(p, basis[0]), dot(p, basis[1])]
            })
            .collect();
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &pts {
            for a in 0..2 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
        let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        Outline {
            basis,
            pts,
            lo,
            hi,
            cell: 0.0,
            nx: 0,
            ny: 0,
            cells: Vec::new(),
            eps: 1e-9 * ext,
        }
    }

    fn project(&self, p: P3) -> P2 {
        [dot(p, self.basis[0]), dot(p, self.basis[1])]
    }

    /// Builds the edge grid; returns the work spent.
    fn build(&mut self) -> u64 {
        if !self.cells.is_empty() || self.pts.len() < 3 {
            return 0;
        }
        let n = self.pts.len();
        let ext = (self.hi[0] - self.lo[0]).max(self.hi[1] - self.lo[1]);
        if !(ext > 0.0 && ext.is_finite()) {
            return 0;
        }
        let side = ((n as f64).sqrt().ceil() as usize).clamp(1, 1024);
        self.cell = ext / side as f64;
        self.nx = (((self.hi[0] - self.lo[0]) / self.cell) as usize + 1).min(side + 1);
        self.ny = (((self.hi[1] - self.lo[1]) / self.cell) as usize + 1).min(side + 1);
        self.cells = vec![Vec::new(); self.nx * self.ny];
        let mut work = 0u64;
        for i in 0..n {
            let (a, b) = (self.pts[i], self.pts[(i + 1) % n]);
            let (c0, r0) = self.cell_of([a[0].min(b[0]), a[1].min(b[1])]);
            let (c1, r1) = self.cell_of([a[0].max(b[0]), a[1].max(b[1])]);
            for r in r0..=r1 {
                for c in c0..=c1 {
                    self.cells[r * self.nx + c].push(i as u32);
                    work += 1;
                }
            }
        }
        work
    }

    fn cell_of(&self, q: P2) -> (usize, usize) {
        let c = ((q[0] - self.lo[0]) / self.cell).floor();
        let r = ((q[1] - self.lo[1]) / self.cell).floor();
        (
            (c.max(0.0) as usize).min(self.nx - 1),
            (r.max(0.0) as usize).min(self.ny - 1),
        )
    }

    fn edge(&self, i: u32) -> (P2, P2) {
        let n = self.pts.len();
        (self.pts[i as usize], self.pts[(i as usize + 1) % n])
    }

    /// `q` strictly inside the outline (not within `eps` of an edge).
    fn strictly_inside(&self, q: P2, work: &mut u64) -> bool {
        if q[0] <= self.lo[0] || q[0] >= self.hi[0] || q[1] <= self.lo[1] || q[1] >= self.hi[1] {
            return false;
        }
        let (qc, qr) = self.cell_of(q);
        // On (or within eps of) an edge near q: not strictly inside.
        for r in qr.saturating_sub(1)..=(qr + 1).min(self.ny - 1) {
            for c in qc.saturating_sub(1)..=(qc + 1).min(self.nx - 1) {
                *work = work.saturating_sub(1);
                for &e in &self.cells[r * self.nx + c] {
                    *work = work.saturating_sub(1);
                    let (a, b) = self.edge(e);
                    if seg_dist(a, b, q) <= self.eps {
                        return false;
                    }
                }
            }
        }
        // Ray to +x: each crossing counted in the cell it lies in.
        let mut inside = false;
        for c in qc..self.nx {
            *work = work.saturating_sub(1);
            for &e in &self.cells[qr * self.nx + c] {
                *work = work.saturating_sub(1);
                let (a, b) = self.edge(e);
                if (a[1] > q[1]) != (b[1] > q[1]) {
                    let x = (a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
                        .clamp(a[0].min(b[0]), a[0].max(b[0]));
                    if x > q[0] && self.cell_of([x, q[1]]).0 == c {
                        inside = !inside;
                    }
                }
            }
        }
        inside
    }

    /// `q` within `eps` of an edge of the outline.
    fn on_edge(&self, q: P2, work: &mut u64) -> bool {
        let (qc, qr) = self.cell_of(q);
        for r in qr.saturating_sub(1)..=(qr + 1).min(self.ny - 1) {
            for c in qc.saturating_sub(1)..=(qc + 1).min(self.nx - 1) {
                *work = work.saturating_sub(1);
                for &e in &self.cells[r * self.nx + c] {
                    *work = work.saturating_sub(1);
                    let (a, b) = self.edge(e);
                    if seg_dist(a, b, q) <= self.eps {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Where along `a`-`b` (0 < t < 1) the outline's vertices lie on it
    /// (within `eps`), sorted.
    fn vertices_on(&self, a: P2, b: P2, work: &mut u64) -> Vec<f64> {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        let mut ts = Vec::new();
        if l2 <= 0.0 || !l2.is_finite() {
            return ts;
        }
        let (c0, r0) = self.cell_of([a[0].min(b[0]) - self.eps, a[1].min(b[1]) - self.eps]);
        let (c1, r1) = self.cell_of([a[0].max(b[0]) + self.eps, a[1].max(b[1]) + self.eps]);
        for r in r0..=r1 {
            for c in c0..=c1 {
                *work = work.saturating_sub(1);
                for &e in &self.cells[r * self.nx + c] {
                    *work = work.saturating_sub(1);
                    let (p, q) = self.edge(e);
                    for v in [p, q] {
                        if seg_dist(a, b, v) <= self.eps {
                            let t = ((v[0] - a[0]) * dx + (v[1] - a[1]) * dy) / l2;
                            if t > 0.0 && t < 1.0 {
                                ts.push(t);
                            }
                        }
                    }
                }
            }
        }
        ts.sort_by(f64::total_cmp);
        ts.dedup();
        ts
    }

    /// Segment `a`-`b` crosses an edge of the outline, or with `near`
    /// also comes within eps of one.
    fn touches(&self, a: P2, b: P2, near: bool, work: &mut u64) -> bool {
        let (c0, r0) = self.cell_of([a[0].min(b[0]) - self.eps, a[1].min(b[1]) - self.eps]);
        let (c1, r1) = self.cell_of([a[0].max(b[0]) + self.eps, a[1].max(b[1]) + self.eps]);
        for r in r0..=r1 {
            for c in c0..=c1 {
                *work = work.saturating_sub(1);
                for &e in &self.cells[r * self.nx + c] {
                    *work = work.saturating_sub(1);
                    let (p, q) = self.edge(e);
                    if segments_touch(a, b, p, q, near.then_some(self.eps)) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

fn seg_dist(a: P2, b: P2, q: P2) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 {
        (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (ex, ey) = (a[0] + t * dx - q[0], a[1] + t * dy - q[1]);
    (ex * ex + ey * ey).sqrt()
}

fn orient(a: P2, b: P2, c: P2) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Segments `a`-`b` and `p`-`q` properly cross, or (with `eps`) come
/// within `eps`.
fn segments_touch(a: P2, b: P2, p: P2, q: P2, eps: Option<f64>) -> bool {
    let (d1, d2) = (orient(p, q, a), orient(p, q, b));
    let (d3, d4) = (orient(a, b, p), orient(a, b, q));
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    {
        return true;
    }
    let Some(eps) = eps else {
        return false;
    };
    seg_dist(p, q, a) <= eps
        || seg_dist(p, q, b) <= eps
        || seg_dist(a, b, p) <= eps
        || seg_dist(a, b, q) <= eps
}

/// What [`groups`] decided.
pub(crate) enum Grouping {
    /// Groups of loop indices (each sorted; groups in seed order) with the
    /// normal to fill them along.
    Groups {
        groups: Vec<(Vec<usize>, Vec3)>,
        /// Loops left unfilled (sorted): each loop that crosses a coplanar
        /// outline or lies partly inside it touching it (a shared vertex,
        /// say), and every loop of that outline's group, since their caps
        /// would overlap.
        open: Vec<usize>,
    },
    /// The work ran out: fill nothing.
    TooMany,
}

/// Groups `ls` (vertex loops) as the module docs say.
pub(crate) fn groups(mesh: &Mesh, ls: &[Vec<VertId>]) -> Grouping {
    let info: Vec<Info> = ls
        .iter()
        .map(|l| {
            let mut nv = [0.0f64; 3];
            for i in 0..l.len() {
                let (a, b) = (mesh.position(l[i]), mesh.position(l[(i + 1) % l.len()]));
                let c = crate::math::cross(a, b);
                for k in 0..3 {
                    nv[k] += c[k] as f64;
                }
            }
            let len = dot(nv, nv).sqrt();
            let len = if len.is_finite() { len } else { 0.0 };
            let (mut c, mut lo, mut hi) = ([0.0f64; 3], [f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for &v in l {
                let p = mesh.position(v);
                for a in 0..3 {
                    c[a] += p[a] as f64;
                    lo[a] = lo[a].min(p[a] as f64);
                    hi[a] = hi[a].max(p[a] as f64);
                }
            }
            let m = l.len().max(1) as f64;
            Info {
                n: if len > 0.0 {
                    nv.map(|x| x / len)
                } else {
                    [0.0; 3]
                },
                len,
                c: c.map(|x| x / m),
                lo,
                hi,
            }
        })
        .collect();
    let k = ls.len();
    let mut order: Vec<usize> = (0..k).collect();
    order.sort_by(|&a, &b| info[b].len.total_cmp(&info[a].len).then(a.cmp(&b)));
    // The 3D grid of seed boxes.
    let (mut glo, mut ghi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for i in &info {
        for a in 0..3 {
            glo[a] = glo[a].min(i.lo[a]);
            ghi[a] = ghi[a].max(i.hi[a]);
        }
    }
    let gext = (0..3).map(|a| ghi[a] - glo[a]).fold(0.0f64, f64::max);
    let side = ((k as f64).cbrt().ceil()).clamp(1.0, 1024.0);
    let gcell = if gext > 0.0 && gext.is_finite() {
        gext / side
    } else {
        1.0
    };
    let gkey = |p: P3| -> [i64; 3] {
        [0, 1, 2].map(|a| {
            let x = ((p[a] - glo[a]) / gcell).floor();
            if x.is_finite() {
                x as i64
            } else {
                0
            }
        })
    };
    let mut grid: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
    let mut large: Vec<u32> = Vec::new();
    let mut seeds: Vec<(usize, Outline)> = Vec::new();
    let mut members: Vec<Vec<usize>> = Vec::new();
    let mut work = GROUP_WORK;
    let cos_limit = 10f64.to_radians().cos();
    let mut cand: Vec<u32> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut spoiled: Vec<bool> = Vec::new();
    for &i in &order {
        if work == 0 {
            return Grouping::TooMany;
        }
        let li = &info[i];
        let mut joined = None;
        let mut conflict = false;
        let finite = (0..3).all(|a| li.lo[a].is_finite() && li.hi[a].is_finite());
        if li.len > 0.0 && finite && !ls[i].is_empty() {
            // Seeds registered in the cells of this loop's padded box (and
            // the large ones); every seed if the box covers many cells.
            cand.clear();
            let size = (0..3).map(|a| li.hi[a] - li.lo[a]).fold(0.0f64, f64::max);
            let pad = 1e-4 * size;
            let (a, b) = (gkey(li.lo.map(|x| x - pad)), gkey(li.hi.map(|x| x + pad)));
            let cells = cell_count(a, b);
            if cells > LARGE_SEED_CELLS {
                work = work.saturating_sub(seeds.len() as u64);
                cand.extend(0..seeds.len() as u32);
            } else {
                work = work.saturating_sub(cells);
                for x in a[0]..=b[0] {
                    for y in a[1]..=b[1] {
                        for z in a[2]..=b[2] {
                            if let Some(v) = grid.get(&[x, y, z]) {
                                work = work.saturating_sub(v.len() as u64);
                                cand.extend_from_slice(v);
                            }
                        }
                    }
                }
                cand.extend_from_slice(&large);
            }
            if work == 0 {
                return Grouping::TooMany;
            }
            cand.sort_unstable();
            cand.dedup();
            for &g in &cand {
                work = work.saturating_sub(1);
                if work == 0 {
                    return Grouping::TooMany;
                }
                let s = seeds[g as usize].0;
                let si = &info[s];
                if dot(li.n, si.n).abs() < cos_limit {
                    continue;
                }
                let size = (0..3).map(|a| si.hi[a] - si.lo[a]).fold(0.0f64, f64::max);
                let tol = 1e-4 * size;
                // Boxes padded by the plane tolerance (a rim a rounding step
                // off a bisect plane still counts): apart, nothing to do;
                // overlapping, check for crossings; inside, maybe a hole.
                if (0..3).any(|a| li.hi[a] < si.lo[a] - tol || li.lo[a] > si.hi[a] + tol) {
                    continue;
                }
                let contained =
                    (0..3).all(|a| li.lo[a] >= si.lo[a] - tol && li.hi[a] <= si.hi[a] + tol);
                work = work.saturating_sub(ls[i].len() as u64);
                let in_plane = ls[i].iter().all(|&v| {
                    let p = mesh.position(v).map(|x| x as f64);
                    let d = [p[0] - si.c[0], p[1] - si.c[1], p[2] - si.c[2]];
                    dot(d, si.n).abs() <= tol
                });
                if !in_plane {
                    continue;
                }
                let o = &mut seeds[g as usize].1;
                work = work.saturating_sub(o.build());
                if o.cells.is_empty() {
                    continue;
                }
                let q: Vec<P2> = ls[i]
                    .iter()
                    .map(|&v| o.project(mesh.position(v).map(|x| x as f64)))
                    .collect();
                let m = q.len();
                let mut inside = false;
                for &p in &q {
                    if o.strictly_inside(p, &mut work) {
                        inside = true;
                        break;
                    }
                    if work == 0 {
                        return Grouping::TooMany;
                    }
                }
                // Inside: touching the outline (a shared vertex, say) or
                // not within its box means it crosses. Outside: only a
                // proper crossing (a neighbour sharing a corner is fine).
                let mut hit = false;
                for e in 0..m {
                    if o.touches(q[e], q[(e + 1) % m], inside, &mut work) {
                        hit = true;
                        break;
                    }
                    if work == 0 {
                        return Grouping::TooMany;
                    }
                }
                if !hit && !inside {
                    // Contact only through the outline (its vertices, or
                    // along its edges): split each edge where an outline
                    // vertex lies on it and see where the pieces run. Into
                    // the outline (through its vertices, or a chord between
                    // them) the caps overlap; all along it, they coincide.
                    hit = touches_inside(o, &q, &mut work);
                }
                if work == 0 {
                    return Grouping::TooMany;
                }
                if hit || (inside && !contained) {
                    // Its cap and the seed's would overlap: both left open.
                    conflict = true;
                    spoiled[g as usize] = true;
                } else if inside && joined.is_none() && !conflict {
                    joined = Some(g as usize);
                }
            }
        }
        if conflict {
            open.push(i);
            continue;
        }
        match joined {
            Some(g) => members[g].push(i),
            None => {
                let id = seeds.len() as u32;
                // Registered over its box padded like the box test above.
                let size = (0..3).map(|a| li.hi[a] - li.lo[a]).fold(0.0f64, f64::max);
                let pad = 1e-4 * size;
                let (a, b) = (gkey(li.lo.map(|x| x - pad)), gkey(li.hi.map(|x| x + pad)));
                let cells = cell_count(a, b);
                if !finite {
                    // Never a candidate (its box is not finite).
                } else if cells > LARGE_SEED_CELLS {
                    large.push(id);
                    work = work.saturating_sub(1);
                } else {
                    work = work.saturating_sub(cells);
                    for x in a[0]..=b[0] {
                        for y in a[1]..=b[1] {
                            for z in a[2]..=b[2] {
                                grid.entry([x, y, z]).or_default().push(id);
                            }
                        }
                    }
                }
                seeds.push((i, Outline::new(mesh, &ls[i], li.n)));
                members.push(vec![i]);
                spoiled.push(false);
            }
        }
    }
    let mut groups = Vec::new();
    for (((s, _), mut m), bad) in seeds.iter().zip(members).zip(spoiled) {
        if bad {
            open.extend(m);
            continue;
        }
        m.sort_unstable();
        let n = if info[*s].len > 0.0 {
            info[*s].n.map(|x| x as f32)
        } else {
            [0.0, 0.0, 1.0]
        };
        groups.push((m, n));
    }
    open.sort_unstable();
    Grouping::Groups { groups, open }
}

/// For a loop `q` with no vertex strictly inside the outline and no proper
/// crossing: whether a piece of it runs strictly inside the outline, or
/// none runs outside (it lies along the outline). An edge that does not
/// touch the outline lies outside it (its ends are not inside, and it does
/// not cross). An edge that does is split at the outline's vertices on it
/// and the middle of each piece is placed: on the outline (cheap, from the
/// edge grid), else inside or outside (a ray), so a long run shared with a
/// neighbour costs no rays.
fn touches_inside(o: &Outline, q: &[P2], work: &mut u64) -> bool {
    let m = q.len();
    let mut outside = false;
    for e in 0..m {
        if *work == 0 {
            return false;
        }
        let (a, b) = (q[e], q[(e + 1) % m]);
        if !o.touches(a, b, true, work) {
            outside = true;
            continue;
        }
        let mut ts = o.vertices_on(a, b, work);
        ts.insert(0, 0.0);
        ts.push(1.0);
        for w in ts.windows(2) {
            *work = work.saturating_sub(1);
            if *work == 0 {
                return false;
            }
            let t = 0.5 * (w[0] + w[1]);
            let p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
            if o.on_edge(p, work) {
                continue;
            }
            if o.strictly_inside(p, work) {
                return true;
            }
            outside = true;
        }
    }
    !outside
}

/// Grid cells in the box of cells `a..=b`, saturating.
fn cell_count(a: [i64; 3], b: [i64; 3]) -> u64 {
    (0..3).fold(1u64, |acc, x| {
        acc.saturating_mul(b[x].saturating_sub(a[x]).saturating_add(1).max(1) as u64)
    })
}
