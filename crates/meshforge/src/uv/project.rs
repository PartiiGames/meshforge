//! Planar-projection charts ([`super::ChartMode::Project`]).
//!
//! Our own design (no third-party code): faces are grouped by the direction
//! their normals point and every chart is projected orthographically onto
//! the plane perpendicular to its direction. No linear solve is needed, so
//! this is much faster than [`super::ChartMode::Auto`], at the cost of some
//! stretch (a face tilted by `θ` from its chart's direction is shortened by
//! `cos θ` across the tilt).
//!
//! 1. **Normal histogram.** Face normals are binned on an octahedral map of
//!    the sphere (`BINS²` cells); each cell keeps the weighted sum of its
//!    normals. The face weight blends a constant (each face counts the same)
//!    and the face area by `area_weight`.
//! 2. **Directions.** Farthest-point seeding over the occupied cells (the
//!    heaviest cell first, then the cell furthest from every chosen
//!    direction) until every cell is within `angle_limit / 2` of a direction,
//!    then weighted spherical k-means (Lloyd) iterations. If Lloyd leaves a
//!    cell uncovered, it becomes a new seed and Lloyd runs again. The cost is
//!    `O(cells · directions)`, independent of the face count.
//! 3. **Charts.** Each face takes the nearest direction; charts are the
//!    connected groups of faces with the same direction (cut edges, mesh
//!    boundaries and seams always separate). Tiny fragments along the borders
//!    between directions join a neighbouring chart when their normals are
//!    within `angle_limit / 2` (plus slack) of that chart's direction.
//! 4. **Projection.** Each chart is projected along the area-weighted mean
//!    normal of its own faces (or its cluster direction, whichever keeps the
//!    most tilted face flatter). A chart whose projection folds (a triangle
//!    turned away from the direction, or the boundary crossing itself, as on
//!    a spiral ramp, or coplanar faces overlapping with touching boundaries)
//!    is bisected and retried; a single face falls back to
//!    its own plane, then to LSCM.

use super::chart::{ChartMesh, Ctx};
use super::geom::*;
use super::param::{self, ParamOpts};
use crate::handles::FaceId;

/// Octahedral histogram resolution per side.
const BINS: usize = 32;
/// Upper bound on projection directions.
const MAX_DIRS: usize = 512;

/// Unit vector to an octahedral-map cell index.
fn bin_of(n: V3) -> usize {
    let s = n[0].abs() + n[1].abs() + n[2].abs();
    if not_gt(s, 0.0) {
        return 0;
    }
    let (mut x, mut y) = (n[0] / s, n[1] / s);
    if n[2] < 0.0 {
        let (ax, ay) = (x.abs(), y.abs());
        x = (1.0 - ay) * if x >= 0.0 { 1.0 } else { -1.0 };
        y = (1.0 - ax) * if y >= 0.0 { 1.0 } else { -1.0 };
    }
    let cell = |t: f64| (((t + 1.0) * 0.5 * BINS as f64) as usize).min(BINS - 1);
    cell(y) * BINS + cell(x)
}

/// Face and triangle normals.
pub(crate) struct Normals {
    /// Per face slot: unit normal (zero for dead or degenerate faces).
    pub face: Vec<V3>,
    /// Per face slot: area.
    pub area: Vec<f64>,
    /// Per triangle of `Ctx::tris`: unit normal (zero if degenerate), or
    /// empty once `release_tri` freed it (then recomputed where needed:
    /// the same values).
    tri: Vec<V3>,
}

/// Unit normal of a triangle of `Ctx::tris` (zero if degenerate), computed
/// as `Normals::new` does.
#[inline]
fn tri_normal(ctx: &Ctx, t: &[crate::handles::HalfEdgeId; 3]) -> V3 {
    let m = ctx.mesh;
    let p = t.map(|h| v3(m.position(m.from_vertex(h))));
    norm3(cross3(sub3(p[1], p[0]), sub3(p[2], p[0])))
}

/// Smallest cosine between `d` and any of these triangle normals that is
/// not degenerate (`+inf` if none).
#[inline]
fn worst_of(normals: &[V3], d: V3) -> f64 {
    let mut w = f64::INFINITY;
    for n in normals {
        if dot3(*n, *n) > 0.5 {
            w = w.min(dot3(*n, d));
        }
    }
    w
}

impl Normals {
    /// The face normals and areas, plus per triangle of `Ctx::tris` its
    /// unit normal and area (for the direction histogram only).
    fn new(ctx: &Ctx) -> (Self, Vec<f64>) {
        let m = ctx.mesh;
        let n = m.face_slots();
        let mut face = vec![[0.0; 3]; n];
        let mut area = vec![0.0; n];
        let mut tri = vec![[0.0; 3]; ctx.tris.len()];
        let mut tri_area = vec![0.0; ctx.tris.len()];
        for f in m.faces() {
            let mut s = [0.0; 3];
            let t0 = ctx.tri_start[f.index()] as usize;
            for (k, t) in ctx.face_tris(f).iter().enumerate() {
                let p = t.map(|h| v3(m.position(m.from_vertex(h))));
                let c = cross3(sub3(p[1], p[0]), sub3(p[2], p[0]));
                tri_area[t0 + k] = 0.5 * len3(c);
                tri[t0 + k] = norm3(c);
                s = add3(s, c);
            }
            area[f.index()] = 0.5 * len3(s);
            face[f.index()] = norm3(s);
        }
        (Normals { face, area, tri }, tri_area)
    }

    /// Smallest cosine between `d` and the normal of any non-degenerate
    /// triangle of face `f` (`+inf` if it has none).
    #[inline]
    pub fn worst(&self, ctx: &Ctx, f: FaceId, d: V3) -> f64 {
        if !self.tri.is_empty() {
            return worst_of(&self.tri[tris_of(ctx, f)], d);
        }
        let mut w = f64::INFINITY;
        for t in ctx.face_tris(f) {
            let n = tri_normal(ctx, t);
            if dot3(n, n) > 0.5 {
                w = w.min(dot3(n, d));
            }
        }
        w
    }

    /// Unit normal of triangle `t` (index into `Ctx::tris`).
    #[inline]
    fn tri_n(&self, ctx: &Ctx, t: usize) -> V3 {
        if self.tri.is_empty() {
            tri_normal(ctx, &ctx.tris[t])
        } else {
            self.tri[t]
        }
    }

    /// Frees the stored triangle normals (after the first projection
    /// round, which reads all of them; later rounds see few faces).
    pub fn release_tri(&mut self) {
        self.tri = Vec::new();
    }
}

/// Triangle indices (into `Ctx::tris`) of face `f`.
#[inline]
fn tris_of(ctx: &Ctx, f: FaceId) -> std::ops::Range<usize> {
    ctx.tri_start[f.index()] as usize..ctx.tri_start[f.index() + 1] as usize
}

/// Chooses projection directions (unit vectors). See the module docs.
pub(crate) fn directions(normal: &[V3], weight: &[f64], cos_half: f64) -> Vec<V3> {
    let nb = BINS * BINS;
    let mut sum = vec![[0.0f64; 3]; nb];
    let mut w = vec![0.0f64; nb];
    for (n, &wt) in normal.iter().zip(weight) {
        if wt > 0.0 && dot3(*n, *n) > 0.5 {
            let b = bin_of(*n);
            sum[b] = add3(sum[b], scale3(*n, wt));
            w[b] += wt;
        }
    }
    // Occupied cells: (representative normal, weight).
    let cells: Vec<(V3, f64)> = (0..nb)
        .filter(|&b| w[b] > 0.0)
        .map(|b| {
            let r = norm3(sum[b]);
            // Opposite normals in one cell cancel: fall back to the cell's first.
            let r = if dot3(r, r) > 0.5 {
                r
            } else {
                normal
                    .iter()
                    .zip(weight)
                    .find(|(n, &wt)| wt > 0.0 && dot3(**n, **n) > 0.5 && bin_of(**n) == b)
                    .map(|(n, _)| *n)
                    .unwrap_or([0.0, 0.0, 1.0])
            };
            (r, w[b])
        })
        .collect();
    if cells.is_empty() {
        return vec![[0.0, 0.0, 1.0]];
    }
    let heaviest = (0..cells.len())
        .max_by(|&a, &b| cells[a].1.total_cmp(&cells[b].1).then(b.cmp(&a)))
        .expect("non-empty");
    let mut dirs: Vec<V3> = vec![cells[heaviest].0];
    // best[i] = largest cos between cell i and any direction.
    let mut best: Vec<f64> = cells.iter().map(|c| dot3(c.0, dirs[0])).collect();
    let mut assign: Vec<u32> = vec![0; cells.len()];
    let cover = |dirs: &mut Vec<V3>, best: &mut Vec<f64>| {
        while dirs.len() < MAX_DIRS {
            let (i, &b) = best
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(b.1).then(a.0.cmp(&b.0)))
                .expect("non-empty");
            if b >= cos_half {
                break;
            }
            let d = cells[i].0;
            dirs.push(d);
            for (bv, c) in best.iter_mut().zip(&cells) {
                *bv = bv.max(dot3(c.0, d));
            }
        }
    };
    cover(&mut dirs, &mut best);
    for _round in 0..6 {
        // Weighted spherical k-means.
        for _ in 0..6 {
            let mut acc = vec![[0.0f64; 3]; dirs.len()];
            for (i, c) in cells.iter().enumerate() {
                let mut bi = 0;
                let mut bd = f64::NEG_INFINITY;
                for (k, d) in dirs.iter().enumerate() {
                    let v = dot3(c.0, *d);
                    if v > bd {
                        bd = v;
                        bi = k;
                    }
                }
                assign[i] = bi as u32;
                acc[bi] = add3(acc[bi], scale3(c.0, c.1));
            }
            let mut moved = 0.0f64;
            for (d, a) in dirs.iter_mut().zip(&acc) {
                let nd = norm3(*a);
                if dot3(nd, nd) > 0.5 {
                    moved = moved.max(1.0 - dot3(nd, *d));
                    *d = nd;
                }
            }
            if moved < 1e-6 {
                break;
            }
        }
        for (bv, c) in best.iter_mut().zip(&cells) {
            *bv = dirs
                .iter()
                .map(|d| dot3(c.0, *d))
                .fold(f64::NEG_INFINITY, f64::max);
        }
        let before = dirs.len();
        cover(&mut dirs, &mut best);
        if dirs.len() == before {
            break;
        }
    }
    dirs
}

/// Labels every live face (in `ctx.label`) with a projection chart and
/// returns the charts with their cluster direction.
pub(crate) fn project_charts(
    ctx: &mut Ctx,
    angle_limit_deg: f64,
    area_weight: f64,
) -> (Normals, Vec<(Vec<FaceId>, V3)>) {
    // Reuse triangle areas for histogram weights. A zero-area triangle
    // already has a zero normal, so later tilt tests only need normals.
    let (nm, mut weight) = Normals::new(ctx);
    let m = ctx.mesh;
    let nf = m.face_slots();
    let half = (0.5 * angle_limit_deg).to_radians();
    let cos_half = libm::cos(half);
    let live = m.num_faces().max(1) as f64;
    let mean_area = nm.area.iter().sum::<f64>() / live;
    // Histogram samples are triangles, so non-planar faces are covered too;
    // a face's weight is shared by its triangles in proportion to area.
    for f in m.faces() {
        let a = nm.area[f.index()];
        let fw = if mean_area > 0.0 {
            (1.0 - area_weight) + area_weight * a / mean_area
        } else {
            1.0
        };
        let ts = tris_of(ctx, f);
        let sum: f64 = weight[ts.clone()].iter().sum();
        if sum > 0.0 {
            for t in ts {
                weight[t] = fw * weight[t] / sum;
            }
        } else {
            weight[ts].fill(0.0);
        }
    }
    let dirs = directions(&nm.tri, &weight, cos_half);
    drop(weight);
    let worst = |f: FaceId, d: V3| nm.worst(ctx, f, d);
    // Per face: the direction that keeps its most tilted triangle flattest
    // (faces without a normal get their own chart).
    const NODIR: u32 = u32::MAX;
    let live_faces: Vec<FaceId> = m.faces().collect();
    let best_dir = super::par_map(&live_faces, |&f| {
        let n = nm.face[f.index()];
        if dot3(n, n) < 0.5 {
            return NODIR;
        }
        let planar = ctx.face_tris(f).len() == 1;
        let mut bi = 0u32;
        let mut bd = f64::NEG_INFINITY;
        for (k, d) in dirs.iter().enumerate() {
            let v = if planar { dot3(n, *d) } else { worst(f, *d) };
            if v > bd {
                bd = v;
                bi = k as u32;
            }
        }
        bi
    });
    let mut dir_of = vec![NODIR; nf];
    for (f, d) in live_faces.iter().zip(best_dir) {
        dir_of[f.index()] = d;
    }
    // Connected components with equal direction.
    let mut comp_of = vec![u32::MAX; nf];
    let mut comps: Vec<Vec<FaceId>> = Vec::new();
    let mut comp_dir: Vec<u32> = Vec::new();
    for f0 in m.faces() {
        if comp_of[f0.index()] != u32::MAX {
            continue;
        }
        let c = comps.len() as u32;
        let d = dir_of[f0.index()];
        let mut list = vec![f0];
        comp_of[f0.index()] = c;
        let mut i = 0;
        while i < list.len() {
            let f = list[i];
            i += 1;
            if d == NODIR {
                break;
            }
            for h in m.face_halfedges(f) {
                if ctx.cut[h.edge().index()] {
                    continue;
                }
                if let Some(g) = m.face(h.twin()) {
                    if comp_of[g.index()] == u32::MAX && dir_of[g.index()] == d {
                        comp_of[g.index()] = c;
                        list.push(g);
                    }
                }
            }
        }
        comps.push(list);
        comp_dir.push(d);
    }
    // Merge small fragments into the neighbour sharing the longest border,
    // if every fragment face stays within the slack cone of its direction.
    let cos_merge = libm::cos((half * 1.25).min(80f64.to_radians()));
    let total_faces = m.num_faces();
    let small = (total_faces / 2000).clamp(2, 16);
    let mut parent: Vec<u32> = (0..comps.len() as u32).collect();
    fn root(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    let mut order: Vec<usize> = (0..comps.len())
        .filter(|&c| comps[c].len() <= small && comp_dir[c] != NODIR)
        .collect();
    order.sort_by_key(|&c| (comps[c].len(), c));
    for c in order {
        // Border length per neighbouring component root.
        let mut border: Vec<(u32, f64)> = Vec::new();
        for &f in &comps[c] {
            for h in m.face_halfedges(f) {
                if ctx.cut[h.edge().index()] {
                    continue;
                }
                let Some(g) = m.face(h.twin()) else { continue };
                let gc = root(&mut parent, comp_of[g.index()]);
                if gc == root(&mut parent, c as u32) || comp_dir[gc as usize] == NODIR {
                    continue;
                }
                let len = len3(sub3(
                    v3(m.position(m.from_vertex(h))),
                    v3(m.position(m.to_vertex(h))),
                ));
                match border.iter_mut().find(|b| b.0 == gc) {
                    Some(b) => b.1 += len,
                    None => border.push((gc, len)),
                }
            }
        }
        border.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        for (gc, _) in border {
            let d = dirs[comp_dir[gc as usize] as usize];
            if comps[c].iter().all(|&f| worst(f, d) >= cos_merge) {
                let rc = root(&mut parent, c as u32);
                parent[rc as usize] = gc;
                break;
            }
        }
    }
    let mut merged: Vec<Vec<FaceId>> = vec![Vec::new(); comps.len()];
    for (c, list) in comps.into_iter().enumerate() {
        let r = root(&mut parent, c as u32) as usize;
        merged[r].extend(list);
    }
    let mut out = Vec::new();
    for (c, faces) in merged.into_iter().enumerate() {
        if faces.is_empty() {
            continue;
        }
        let l = ctx.fresh_label();
        for f in &faces {
            ctx.label[f.index()] = l;
        }
        let d = if comp_dir[c] == NODIR {
            [0.0, 0.0, 1.0]
        } else {
            dirs[comp_dir[c] as usize]
        };
        out.push((faces, d));
    }
    (nm, out)
}

/// The projection direction for a chart: its area-weighted mean normal, or
/// `cluster` if that keeps the most tilted triangle flatter, followed by a
/// few steps that tip the direction towards the most tilted triangle while
/// that improves it (a cheap minimax refinement).
pub(crate) fn chart_direction(ctx: &Ctx, faces: &[FaceId], nm: &Normals, cluster: V3) -> V3 {
    let mut s = [0.0; 3];
    // The chart's triangle normals, gathered once (the loop below scans them
    // up to ten times).
    let mut tn: Vec<V3> = Vec::with_capacity(faces.len() * 2);
    for f in faces {
        s = add3(s, scale3(nm.face[f.index()], nm.area[f.index()]));
        for t in tris_of(ctx, *f) {
            let n = nm.tri_n(ctx, t);
            if dot3(n, n) > 0.5 {
                tn.push(n);
            }
        }
    }
    let worst = |d: V3| -> (f64, V3) {
        let mut w = (f64::INFINITY, d);
        for n in &tn {
            let c = dot3(*n, d);
            if c < w.0 {
                w = (c, *n);
            }
        }
        w
    };
    let mean = norm3(s);
    let mut best = worst(cluster);
    let mut d = cluster;
    if dot3(mean, mean) > 0.5 {
        let wm = worst(mean);
        if wm.0 >= best.0 {
            best = wm;
            d = mean;
        }
    }
    let mut step = 0.25;
    for _ in 0..8 {
        if !best.0.is_finite() || best.0 > 0.999 {
            break;
        }
        let nd = norm3(add3(d, scale3(best.1, step)));
        let w = worst(nd);
        if w.0 > best.0 {
            d = nd;
            best = w;
        } else {
            step *= 0.5;
        }
    }
    d
}

/// Splits `faces` (one chart) into the faces whose most tilted triangle is
/// steeper than `cos_cap` from `d` (each its own chart) and the connected
/// pieces of the rest. Every piece gets a fresh label. `None` if no face is
/// that steep or the chart is a single face.
pub(crate) fn peel_steep(
    ctx: &mut Ctx,
    faces: &[FaceId],
    nm: &Normals,
    d: V3,
    cos_cap: f64,
) -> Option<Vec<Vec<FaceId>>> {
    if faces.len() < 2 {
        return None;
    }
    let steep: Vec<bool> = faces
        .iter()
        .map(|&f| nm.worst(ctx, f, d) < cos_cap)
        .collect();
    let n_steep = steep.iter().filter(|&&b| b).count();
    if n_steep == 0 || n_steep == faces.len() {
        return None;
    }
    let keep = ctx.fresh_label();
    let mut pieces = Vec::new();
    for (&f, &st) in faces.iter().zip(&steep) {
        if st {
            ctx.label[f.index()] = ctx.fresh_label();
            pieces.push(vec![f]);
        } else {
            ctx.label[f.index()] = keep;
        }
    }
    let m = ctx.mesh;
    for (&f0, &st) in faces.iter().zip(&steep) {
        if st || ctx.label[f0.index()] != keep {
            continue;
        }
        let l = ctx.fresh_label();
        ctx.label[f0.index()] = l;
        let mut list = vec![f0];
        let mut i = 0;
        while i < list.len() {
            let f = list[i];
            i += 1;
            for h in m.face_halfedges(f) {
                if ctx.cut[h.edge().index()] {
                    continue;
                }
                if let Some(g) = m.face(h.twin()) {
                    if ctx.label[g.index()] == keep {
                        ctx.label[g.index()] = l;
                        list.push(g);
                    }
                }
            }
        }
        pieces.push(list);
    }
    Some(pieces)
}

/// Orthographic projection of the chart along `d` (counter-clockwise =
/// front for faces facing `d`). `None` if it folds or overlaps itself.
pub(crate) fn project(cm: &ChartMesh, d: V3) -> Option<Vec<V2>> {
    let a = if d[0].abs() <= d[1].abs() && d[0].abs() <= d[2].abs() {
        [1.0, 0.0, 0.0]
    } else if d[1].abs() <= d[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let u = norm3(cross3(a, d));
    let v = cross3(d, u);
    let uv: Vec<V2> = cm.pos.iter().map(|p| [dot3(*p, u), dot3(*p, v)]).collect();
    for t in &cm.tris {
        let p = t.map(|i| cm.pos[i as usize]);
        let e1 = sub3(p[1], p[0]);
        let e2 = sub3(p[2], p[0]);
        let a3 = len3(cross3(e1, e2));
        let scale = dot3(e1, e1).max(dot3(e2, e2));
        if not_gt(a3, 1e-12 * scale) {
            continue; // no 3D area: no orientation to keep
        }
        let auv = orient2(uv[t[0] as usize], uv[t[1] as usize], uv[t[2] as usize]);
        // Reject triangles turned away or tilted past ~89.4 degrees (their
        // UV area is too small to survive f32 rounding and packing).
        if not_gt(auv, 1e-2 * a3) {
            return None;
        }
    }
    if cm.faces.len() > 1
        && (wraps_around_a_wedge(cm, &uv) || param::boundary_self_intersects(cm, &uv))
    {
        return None;
    }
    Some(uv)
}

/// True if the triangle corners around some wedge cover a direction twice
/// (the layout overlaps itself at that wedge). Every triangle is assumed to
/// be counter-clockwise. The probe direction is the wedge's outgoing
/// boundary edge (where the fan of a boundary wedge starts) or, for an
/// interior wedge, the first edge of any of its corners (an interior fan
/// winds uniformly, so any direction will do). Corners are half-open
/// sectors `[a, b)`, so the fan's own seams count once.
///
/// This catches what crossing tests miss: coplanar faces that overlap with
/// collinear, touching boundaries (for example an extruded box flush with a
/// larger face), whose boundaries meet without ever crossing.
pub(crate) fn wraps_around_a_wedge(cm: &ChartMesh, uv: &[V2]) -> bool {
    const NONE: V2 = [0.0, 0.0];
    let mut probe = vec![NONE; cm.pos.len()];
    for e in &cm.boundary {
        probe[e[0] as usize] = sub2(uv[e[1] as usize], uv[e[0] as usize]);
    }
    let ok = |t: &[u32; 3]| {
        let p = t.map(|i| cm.pos[i as usize]);
        let e1 = sub3(p[1], p[0]);
        let e2 = sub3(p[2], p[0]);
        len3(cross3(e1, e2)) > 1e-12 * dot3(e1, e1).max(dot3(e2, e2))
    };
    for t in cm.tris.iter().filter(|t| ok(t)) {
        for k in 0..3 {
            let w = t[k] as usize;
            if probe[w] == NONE {
                probe[w] = sub2(uv[t[(k + 1) % 3] as usize], uv[w]);
            }
        }
    }
    let mut count = vec![0u8; cm.pos.len()];
    for t in cm.tris.iter().filter(|t| ok(t)) {
        for k in 0..3 {
            let w = t[k] as usize;
            let o = uv[w];
            let a = sub2(uv[t[(k + 1) % 3] as usize], o);
            let b = sub2(uv[t[(k + 2) % 3] as usize], o);
            let r = probe[w];
            let (la, lb, lr) = (dot2(a, a).sqrt(), dot2(b, b).sqrt(), dot2(r, r).sqrt());
            let ca = cross2(a, r);
            let tol_a = 1e-9 * la * lr;
            // r at or just after a (never opposite it) and strictly before b.
            let after_a = ca > tol_a || (ca >= -tol_a && dot2(a, r) > 0.0);
            if after_a && cross2(r, b) > 1e-9 * lr * lb {
                count[w] += 1;
                if count[w] > 1 {
                    return true;
                }
            }
        }
    }
    false
}

/// Flattens a chart that cannot be bisected (one face): its own plane, then LSCM.
pub(crate) fn single_face(cm: &ChartMesh, normal: V3) -> Option<Vec<V2>> {
    if dot3(normal, normal) > 0.5 {
        if let Some(uv) = project(cm, normal) {
            return Some(uv);
        }
    }
    param::parameterize(
        cm,
        &ParamOpts {
            arap_iterations: 0,
            arap_above: None,
            slim_above: None,
        },
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octahedral_bins_cover_the_sphere() {
        let mut seen = vec![false; BINS * BINS];
        for i in 0..200 {
            for j in 0..100 {
                let th = std::f64::consts::PI * (j as f64 + 0.5) / 100.0;
                let ph = 2.0 * std::f64::consts::PI * i as f64 / 200.0;
                let n = [th.sin() * ph.cos(), th.sin() * ph.sin(), th.cos()];
                seen[bin_of(n)] = true;
            }
        }
        assert!(seen.iter().filter(|&&s| s).count() > BINS * BINS * 9 / 10);
    }

    #[test]
    fn directions_cover_within_half_angle() {
        let mut normals = Vec::new();
        for i in 0..64 {
            for j in 1..32 {
                let th = std::f64::consts::PI * j as f64 / 32.0;
                let ph = 2.0 * std::f64::consts::PI * i as f64 / 64.0;
                normals.push([th.sin() * ph.cos(), th.sin() * ph.sin(), th.cos()]);
            }
        }
        let w = vec![1.0; normals.len()];
        let cos_half = 33f64.to_radians().cos();
        let dirs = directions(&normals, &w, cos_half);
        assert!(dirs.len() >= 8 && dirs.len() < 64, "{}", dirs.len());
        // Cell representatives are covered; individual normals within a cell width.
        let slack = (33f64 + 8.0).to_radians().cos();
        for n in &normals {
            let b = dirs.iter().map(|d| dot3(*n, *d)).fold(-2.0, f64::max);
            assert!(b >= slack, "{b}");
        }
    }
}
