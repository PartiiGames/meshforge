//! Splitting faces along the pieces of a knife line: edge splits, then per
//! face the planar graph of the pieces, inserted path by path.

use super::super::fill_loops::plane_basis;
use super::super::loop_cut::{split_edge, split_face};
use super::super::poly2::{blend_into, blend_vertex};
use super::index::{close_pairs, Hanging, Net, Segments};
use super::poly::{
    area2, cross2, dot2, len2, lerp2, mean_value, nearest_on_seg, seg_cross, sub2, P2,
};
use super::project::Outline;
use super::{End, KnifeEnds, KnifeError, KnifeResult, Piece, Work};
use crate::handles::{EdgeId, FaceId, VertId};
use crate::math::{length, normalize};
use crate::mesh::{Mesh, NONE};
use std::collections::HashMap;

/// A face's plane: 2D coordinates in which its outline runs
/// counter-clockwise.
pub(super) struct Frame {
    o: [f64; 3],
    u: [f64; 3],
    v: [f64; 3],
}

impl Frame {
    /// `None` for a face without area.
    pub(super) fn of(mesh: &Mesh, f: u32) -> Option<Frame> {
        let n = mesh.face_newell(FaceId(f));
        if length(n) <= 0.0 || !length(n).is_finite() {
            return None;
        }
        let (u, v) = plane_basis(normalize(n));
        let first = mesh.he[mesh.f_he[f as usize] as usize].from;
        Some(Frame {
            o: mesh.pos[first as usize].map(|x| x as f64),
            u: u.map(|x| x as f64),
            v: v.map(|x| x as f64),
        })
    }
    pub(super) fn p(&self, x: [f64; 3]) -> P2 {
        let d = [x[0] - self.o[0], x[1] - self.o[1], x[2] - self.o[2]];
        let dot = |a: &[f64; 3]| a[0] * d[0] + a[1] * d[1] + a[2] * d[2];
        [dot(&self.u), dot(&self.v)]
    }
}

fn pos64(mesh: &Mesh, v: u32) -> [f64; 3] {
    mesh.pos[v as usize].map(|x| x as f64)
}

/// Splits `mesh` along `pieces` (`inside` of the result is left empty). A
/// refused cut leaves the mesh as it was.
pub(super) fn apply(
    mesh: &mut Mesh,
    pieces: &[Piece],
    thr: f64,
    ends: KnifeEnds,
) -> Result<KnifeResult, KnifeError> {
    apply_with(mesh, pieces, thr, ends, Work::new())
}

/// [`apply`] with a given limit.
pub(super) fn apply_with(
    mesh: &mut Mesh,
    pieces: &[Piece],
    thr: f64,
    ends: KnifeEnds,
    mut work: Work,
) -> Result<KnifeResult, KnifeError> {
    let mut pieces = pieces.to_vec();
    if ends == KnifeEnds::Extend {
        extend_ends(mesh, &mut pieces, thr, &mut work)?;
    }
    let mut order: Vec<u32> = (0..pieces.len() as u32)
        .filter(|&k| !pieces[k as usize].along)
        .collect();
    order.sort_by_key(|&k| pieces[k as usize].face);
    // A refusal halfway needs a copy to go back to. No copy when even the
    // worst case stays within the limit. A lone piece from outline to
    // outline just splits its face. Else the new nodes are at most the q
    // ends inside and crossings, and each may need a helper edge, looked for
    // among q * (q + n) pairs that take a few hundred steps per node (n
    // corners) to rule out.
    // (Two pieces count at most 4 crossings.)
    let (mut steps, mut crossings) = (0u64, 0u64);
    for o in order.chunk_by(|&a, &b| pieces[a as usize].face == pieces[b as usize].face) {
        let n = mesh.face_degree(FaceId(pieces[o[0] as usize].face)) as u64;
        let k = o.len() as u64;
        let ends = (o.iter()).flat_map(|&i| [pieces[i as usize].a, pieces[i as usize].b]);
        let inside = ends.filter(|x| matches!(x, End::Inside { .. })).count() as u64;
        let q = inside + k * (k - 1) / 2;
        let pairs = q.saturating_mul(q + n);
        let join = pairs.saturating_mul(pairs).saturating_mul(600);
        steps = steps.saturating_add(join).saturating_add(256 * (k + n + 8));
        crossings += 2 * k * (k - 1);
    }
    let back = (steps > work.steps || crossings > work.crossings).then(|| mesh.clone());
    let r = apply_pieces(mesh, &pieces, &order, thr, ends, &mut work);
    if r.is_err() {
        debug_assert!(back.is_some(), "the worst case was over the limit");
        if let Some(back) = back {
            *mesh = back;
        }
    }
    r
}

/// [`apply`] for the pieces `order` (sorted by face) and those along edges.
fn apply_pieces(
    mesh: &mut Mesh,
    pieces: &[Piece],
    order: &[u32],
    thr: f64,
    ends: KnifeEnds,
    work: &mut Work,
) -> Result<KnifeResult, KnifeError> {
    let mut res = KnifeResult::default();
    // Edge splits, points within the threshold being one.
    let mut cuts: Vec<(u32, f64)> = pieces
        .iter()
        .filter(|p| !p.along)
        .flat_map(|p| [p.a, p.b])
        .filter_map(|x| match x {
            End::Edge { e, t } => Some((e, t)),
            _ => None,
        })
        .collect();
    cuts.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    // (edge, first t, last t, vertex), sorted.
    let mut splits: Vec<(u32, f64, f64, u32)> = Vec::new();
    let mut i = 0;
    while i < cuts.len() {
        let e = cuts[i].0;
        let (a, b) = (
            mesh.he[2 * e as usize].from,
            mesh.he[2 * e as usize + 1].from,
        );
        let (pa, pb) = (pos64(mesh, a), pos64(mesh, b));
        let len = (0..3).map(|k| (pa[k] - pb[k]).powi(2)).sum::<f64>().sqrt();
        let tol = if len > 0.0 { thr / len } else { 1.0 };
        let first = splits.len();
        while i < cuts.len() && cuts[i].0 == e {
            let t = cuts[i].1;
            i += 1;
            if splits.len() > first {
                let last = splits.last_mut().expect("one there");
                if t - last.1 <= tol {
                    last.2 = t;
                    continue;
                }
            }
            splits.push((e, t, t, NONE));
        }
        // From the far end, so half-edge 2e stays the first part.
        let mut done = 1.0;
        for s in splits[first..].iter_mut().rev() {
            let t = 0.5 * (s.1 + s.2);
            s.3 = if t <= tol.min(0.25) || t <= 0.0 {
                a
            } else if t >= 1.0 - tol.min(0.25) || t >= 1.0 {
                b
            } else {
                let m = split_edge(mesh, 2 * e, (t / done) as f32);
                done = t;
                res.new_vertices.push(VertId(m));
                m
            };
        }
    }
    let vertex = |x: End| -> Option<u32> {
        match x {
            End::Vert(v) => Some(v),
            End::Edge { e, t } => {
                let k = splits.partition_point(|s| s.0 < e || (s.0 == e && s.2 < t));
                splits.get(k).filter(|s| s.0 == e && s.1 <= t).map(|s| s.3)
            }
            End::Inside { .. } => None,
        }
    };
    // Pieces along edges only mark them.
    let along: Vec<(u32, u32)> = pieces
        .iter()
        .filter(|p| p.along)
        .filter_map(|p| Some((vertex(p.a)?, vertex(p.b)?)))
        .collect();
    for c in order.chunk_by(|&a, &b| pieces[a as usize].face == pieces[b as usize].face) {
        let own: Vec<Piece> = c.iter().map(|&k| pieces[k as usize]).collect();
        cut_face(mesh, own[0].face, &own, &vertex, thr, ends, work, &mut res)?;
    }
    for (a, b) in along {
        mark_run(mesh, a, b, &mut res.cut_edges);
    }
    res.cut_edges.sort_unstable();
    res.cut_edges.dedup();
    Ok(res)
}

/// Where an end lies.
fn end_point(mesh: &Mesh, x: End) -> [f64; 3] {
    match x {
        End::Vert(v) => pos64(mesh, v),
        End::Edge { e, t } => edge_point(mesh, e, t),
        End::Inside { pos, .. } => pos,
    }
}

/// At most how many faces cutting along `pieces` leaves: each piece, each
/// crossing of two and each end of one on another adds at most one (a helper
/// edge is paid for by the corner it starts at).
pub(super) fn count_faces(
    mesh: &Mesh,
    mut pieces: Vec<Piece>,
    thr: f64,
    ends: KnifeEnds,
) -> Result<u64, KnifeError> {
    let mut work = Work::new();
    if ends == KnifeEnds::Extend {
        extend_ends(mesh, &mut pieces, thr, &mut work)?;
    }
    pieces.retain(|p| !p.along);
    pieces.sort_by_key(|p| p.face);
    let before = work.crossings;
    let (mut welded, mut loose) = (0, 0);
    for c in pieces.chunk_by(|a, b| a.face == b.face) {
        // Joining a part of the line that touches no edge of the face takes
        // up to one helper edge more than it has nodes, so up to a face more
        // than it has pieces. (A lone piece inside is kept by `Join` only.)
        let inside = |x: &End| matches!(x, End::Inside { .. });
        if c.len() == 1 {
            loose += u64::from(ends == KnifeEnds::Join && inside(&c[0].a) && inside(&c[0].b));
        } else {
            loose += parts_inside(c);
        }
        let Some(frame) = (c.len() > 1).then(|| Frame::of(mesh, c[0].face)).flatten() else {
            continue;
        };
        // Ends that are one point are one node, as in the cut.
        let mut ids: HashMap<(u32, u32, u64), u32> = HashMap::new();
        let mut pts: Vec<P2> = Vec::with_capacity(c.len() + 1);
        let mut id = |x: End| {
            let key = match x {
                End::Vert(v) => (0, v, 0),
                End::Edge { e, t } => (1, e, t.to_bits()),
                End::Inside { key, .. } => (2, key, 0),
            };
            *ids.entry(key).or_insert_with(|| {
                pts.push(frame.p(end_point(mesh, x)));
                pts.len() as u32 - 1
            })
        };
        let segs: Vec<(u32, u32)> = c.iter().map(|p| (id(p.a), id(p.b))).collect();
        let mut inner: Vec<bool> = vec![false; pts.len()];
        for (p, s) in c.iter().zip(&segs) {
            inner[s.0 as usize] = inside(&p.a);
            inner[s.1 as usize] = inside(&p.b);
        }
        let (lo, hi) = pts.iter().fold((pts[0], pts[0]), |(lo, hi), p| {
            (
                [lo[0].min(p[0]), lo[1].min(p[1])],
                [hi[0].max(p[0]), hi[1].max(p[1])],
            )
        });
        // (Welding moves both ends of a piece and the point beside it.)
        let eps = 4.0 * thr.max(1e-7 * len2(sub2(hi, lo)));
        let own = pts.len();
        split_segments(&mut pts, &segs, eps, &mut work)?;
        inner.resize(pts.len(), true);
        // A node inside pays for one of the edges at it. One that is welded
        // to the outline or to another node does not: a face more.
        let mut all: Vec<P2> = (mesh.face_vertices(FaceId(c[0].face)))
            .map(|v| frame.p(pos64(mesh, v.0)))
            .collect();
        all.extend((0..own).filter(|&i| !inner[i]).map(|i| pts[i]));
        let corners = all.len();
        all.extend((0..pts.len()).filter(|&i| inner[i]).map(|i| pts[i]));
        if all.len() == corners {
            continue;
        }
        let mut merged = vec![false; all.len()];
        close_pairs(&all, corners, eps, &mut work, |_, hi| {
            merged[hi as usize] = true;
        })?;
        welded += merged.iter().filter(|&&x| x).count() as u64;
    }
    Ok((mesh.num_faces() + pieces.len()) as u64 + before - work.crossings + welded + loose)
}

/// Adds the edges from `a` to `b` where they are joined by one edge or by a
/// straight run of split ones.
fn mark_run(mesh: &Mesh, a: u32, b: u32, out: &mut Vec<EdgeId>) {
    let (pb, mut at) = (pos64(mesh, b), a);
    for _ in 0..64 {
        if at == b {
            return;
        }
        if let Some(h) = mesh.find_halfedge(VertId(at), VertId(b)) {
            out.push(h.edge());
            return;
        }
        let pa = pos64(mesh, at);
        let dir: [f64; 3] = std::array::from_fn(|k| pb[k] - pa[k]);
        let l = dir.iter().map(|x| x * x).sum::<f64>().sqrt();
        let next = mesh.vertex_outgoing(VertId(at)).find(|&h| {
            let q = pos64(mesh, mesh.to_vertex(h).0);
            let d: [f64; 3] = std::array::from_fn(|k| q[k] - pa[k]);
            let m = d.iter().map(|x| x * x).sum::<f64>().sqrt();
            let c = (0..3).map(|k| d[k] * dir[k]).sum::<f64>();
            m < l && c > (1.0 - 1e-9) * m * l
        });
        match next {
            Some(h) => {
                out.push(h.edge());
                at = mesh.to_vertex(h).0;
            }
            None => return,
        }
    }
}

/// Adds a piece from every loose end inside a face straight on to the
/// face's outline. An end on another piece (a line back at its first point,
/// a point given twice) is not loose.
fn extend_ends(
    mesh: &Mesh,
    pieces: &mut Vec<Piece>,
    thr: f64,
    work: &mut Work,
) -> Result<(), KnifeError> {
    let mut uses: HashMap<(u32, u32), u32> = HashMap::new();
    let mut of_face: HashMap<u32, Vec<u32>> = HashMap::new();
    for (k, p) in pieces.iter().enumerate() {
        of_face.entry(p.face).or_default().push(k as u32);
        for x in [p.a, p.b] {
            if let End::Inside { key, .. } = x {
                *uses.entry((p.face, key)).or_default() += 1;
            }
        }
    }
    let mut add = Vec::new();
    for (k, p) in pieces.iter().enumerate() {
        for (x, y) in [(p.a, p.b), (p.b, p.a)] {
            let End::Inside { key, pos } = x else {
                continue;
            };
            if uses[&(p.face, key)] != 1 {
                continue;
            }
            let Some(fr) = Frame::of(mesh, p.face) else {
                continue;
            };
            let (a, b) = (fr.p(end_point(mesh, y)), fr.p(pos));
            let own = &of_face[&p.face];
            work.step(8 * (own.len() + mesh.face_degree(FaceId(p.face))))?;
            if own.iter().any(|&o| {
                let q = pieces[o as usize];
                let [c, d] = [q.a, q.b].map(|x| fr.p(end_point(mesh, x)));
                o as usize != k && nearest_on_seg(c, d, b).1 <= thr
            }) {
                continue;
            }
            let d = sub2(b, a);
            let l = len2(d);
            if l <= 0.0 {
                continue;
            }
            let d = [d[0] / l, d[1] / l];
            let mut best: Option<(f64, End)> = None;
            for h in mesh.face_halfedges(FaceId(p.face)) {
                let e = h.0 >> 1;
                let (va, vb) = (
                    mesh.he[2 * e as usize].from,
                    mesh.he[2 * e as usize + 1].from,
                );
                let (qa, qb) = (fr.p(pos64(mesh, va)), fr.p(pos64(mesh, vb)));
                let s = sub2(qb, qa);
                let den = cross2(d, s);
                if den.abs() <= 1e-12 * len2(s) {
                    continue;
                }
                let w = sub2(qa, b);
                let (r, t) = (cross2(w, s) / den, cross2(w, d) / den);
                let tol = thr / len2(s).max(1e-300);
                if r <= 0.0 || t < -tol || t > 1.0 + tol {
                    continue;
                }
                let end = if t <= tol {
                    End::Vert(va)
                } else if t >= 1.0 - tol {
                    End::Vert(vb)
                } else {
                    End::Edge { e, t }
                };
                if best.is_none_or(|x| r < x.0) {
                    best = Some((r, end));
                }
            }
            if let Some((_, end)) = best {
                add.push(Piece {
                    face: p.face,
                    a: x,
                    b: end,
                    along: false,
                });
            }
        }
    }
    pieces.extend(add);
    Ok(())
}

/// The point at fraction `t` of edge `e`.
pub(super) fn edge_point(mesh: &Mesh, e: u32, t: f64) -> [f64; 3] {
    let a = pos64(mesh, mesh.he[2 * e as usize].from);
    let b = pos64(mesh, mesh.he[2 * e as usize + 1].from);
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

/// How many connected parts of these pieces have no end on an edge or corner
/// of the mesh.
fn parts_inside(pieces: &[Piece]) -> u64 {
    // Union-find over the points inside; 0 is the outline.
    let mut ids: HashMap<u32, usize> = HashMap::new();
    let mut up: Vec<usize> = vec![0];
    fn root(up: &mut [usize], mut x: usize) -> usize {
        while up[x] != x {
            up[x] = up[up[x]];
            x = up[x];
        }
        x
    }
    for p in pieces {
        let [a, b] = [p.a, p.b].map(|x| match x {
            End::Inside { key, .. } => *ids.entry(key).or_insert_with(|| {
                up.push(up.len());
                up.len() - 1
            }),
            _ => 0,
        });
        let (a, b) = (root(&mut up, a), root(&mut up, b));
        // (The outline, 0, stays a root.)
        up[a.max(b)] = a.min(b);
    }
    (1..up.len()).filter(|&i| up[i] == i).count() as u64
}

/// Splits the segments `segs` (index pairs into `pts`) where they meet:
/// ends and crossings within `eps` of a segment split it. New crossing
/// points are appended to `pts`. Returns the parts, each once, sorted.
pub(super) fn split_segments(
    pts: &mut Vec<P2>,
    segs: &[(u32, u32)],
    eps: f64,
    work: &mut Work,
) -> Result<Vec<(u32, u32)>, KnifeError> {
    let mut order: Vec<u32> = (0..segs.len() as u32).collect();
    let span = |s: (u32, u32), k: usize| {
        let (a, b) = (pts[s.0 as usize][k], pts[s.1 as usize][k]);
        (a.min(b) - eps, a.max(b) + eps)
    };
    let xs: Vec<(f64, f64)> = segs.iter().map(|&s| span(s, 0)).collect();
    let ys: Vec<(f64, f64)> = segs.iter().map(|&s| span(s, 1)).collect();
    order.sort_by(|&a, &b| {
        xs[a as usize]
            .0
            .total_cmp(&xs[b as usize].0)
            .then(a.cmp(&b))
    });
    let mut on: Vec<Vec<(f64, u32)>> = vec![Vec::new(); segs.len()];
    // Many are looked up by the cells they run through: the same ones in the
    // same order, without all the others.
    let grid = (segs.len() > 64).then(|| {
        let at = |k: usize| (pts[segs[k].0 as usize], pts[segs[k].1 as usize]);
        Segments::new(segs.len(), at, eps)
    });
    let mut rank = vec![0u32; segs.len()];
    for (o, &i) in order.iter().enumerate() {
        rank[i as usize] = o as u32;
    }
    let mut close: Vec<u32> = Vec::new();
    for (o, &i) in order.iter().enumerate() {
        let i = i as usize;
        let later = match &grid {
            None => &order[o + 1..],
            Some(g) => {
                close.clear();
                let mut looked = 0;
                let (a, b) = (pts[segs[i].0 as usize], pts[segs[i].1 as usize]);
                g.along(a, b, |j| {
                    looked += 1;
                    if rank[j as usize] > o as u32 {
                        close.push(j);
                    }
                    true
                });
                work.step(looked + 8 * close.len())?;
                close.sort_unstable_by_key(|&j| rank[j as usize]);
                close.dedup();
                &close[..]
            }
        };
        for &j in later {
            let j = j as usize;
            work.step(4)?;
            if xs[j].0 > xs[i].1 {
                break;
            }
            if ys[j].0 > ys[i].1 || ys[i].0 > ys[j].1 {
                continue;
            }
            let (si, sj) = (segs[i], segs[j]);
            let mut touch = [si.0, si.1].iter().any(|x| *x == sj.0 || *x == sj.1);
            for (s, t, k) in [(si, sj, i), (sj, si, j)] {
                for n in [t.0, t.1] {
                    if n == s.0 || n == s.1 {
                        continue;
                    }
                    let (a, b) = (pts[s.0 as usize], pts[s.1 as usize]);
                    let (r, d) = nearest_on_seg(a, b, pts[n as usize]);
                    if d <= eps {
                        // Counted beside an end too: the two may cross there.
                        touch = true;
                        work.crossing()?;
                        if r > 0.0 && r < 1.0 {
                            on[k].push((r, n));
                        }
                    }
                }
            }
            if touch {
                continue;
            }
            let (a, b) = (pts[si.0 as usize], pts[si.1 as usize]);
            let (c, d) = (pts[sj.0 as usize], pts[sj.1 as usize]);
            if let Some((r, s)) = seg_cross(a, b, c, d) {
                let q = lerp2(a, b, r);
                work.crossing()?;
                work.step(on[i].len() + on[j].len())?;
                // A third segment through the same point uses its vertex.
                let near = on[i]
                    .iter()
                    .chain(&on[j])
                    .map(|x| x.1)
                    .find(|&n| len2(sub2(pts[n as usize], q)) <= eps);
                let n = near.unwrap_or_else(|| {
                    pts.push(q);
                    pts.len() as u32 - 1
                });
                on[i].push((r, n));
                on[j].push((s, n));
            }
        }
    }
    let mut out = Vec::with_capacity(segs.len());
    for (s, on) in segs.iter().zip(&mut on) {
        on.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut at = s.0;
        for n in on.iter().map(|x| x.1).chain([s.1]) {
            if n != at {
                out.push((at.min(n), at.max(n)));
            }
            at = n;
        }
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// Makes points within `eps` of each other one (the lowest; the first
/// `fixed` points never join each other): remaps `segs` and drops the ones
/// left without length and the doubles.
fn weld(
    pts: &[P2],
    segs: &mut Vec<(u32, u32)>,
    fixed: usize,
    eps: f64,
    work: &mut Work,
) -> Result<(), KnifeError> {
    let mut to: Vec<u32> = (0..pts.len() as u32).collect();
    let mut any = false;
    close_pairs(pts, fixed, eps, work, |lo, hi| {
        to[hi as usize] = to[hi as usize].min(lo);
        any = true;
    })?;
    if !any {
        return Ok(());
    }
    // Lower ids are final before higher ones look them up.
    for i in 0..to.len() {
        to[i] = to[to[i] as usize];
    }
    for s in segs.iter_mut() {
        let (a, b) = (to[s.0 as usize], to[s.1 as usize]);
        *s = (a.min(b), a.max(b));
    }
    segs.retain(|s| s.0 != s.1);
    segs.sort_unstable();
    segs.dedup();
    Ok(())
}

/// True if direction `d` points into the corner that runs counter-clockwise
/// from `d1` to `d0`.
fn in_wedge(d1: P2, d: P2, d0: P2) -> bool {
    let c = cross2(d1, d0);
    if c > 0.0 {
        cross2(d1, d) > 0.0 && cross2(d, d0) > 0.0
    } else if c < 0.0 {
        !(cross2(d0, d) >= 0.0 && cross2(d, d1) >= 0.0)
    } else if dot2(d1, d0) < 0.0 {
        cross2(d1, d) > 0.0
    } else {
        true
    }
}

struct Node {
    p: P2,
    /// Mesh vertex, `NONE` until inserted.
    vert: u32,
    pos: Option<[f64; 3]>,
}

struct Cutter<'a> {
    mesh: &'a mut Mesh,
    f: u32,
    /// Face slots from here on are parts of `f`.
    first_new: u32,
    /// Corner half-edges, vertices and 2D outline of `f` as it was.
    hs: Vec<u32>,
    vs: Vec<u32>,
    poly: Vec<P2>,
    nodes: Vec<Node>,
    at: HashMap<u32, P2>,
    new_vertices: Vec<VertId>,
    /// Area and length of the outline of `f` and of each part of it (the
    /// faces from `first_new` on).
    parts: Vec<(f64, f64)>,
    eps: f64,
}

/// A place in the outline where a path would start.
struct Fit {
    hu: u32,
    hw: u32,
    /// Area and outline length of the part from `hu` on to `hw`, and of the
    /// rest.
    parts: [(f64, f64); 2],
    /// How far the worse part is from being turned over (below 0: it is).
    room: f64,
}

impl Cutter<'_> {
    /// The index in `parts` of face `f`.
    fn part(&self, f: u32) -> Option<usize> {
        if f == self.f {
            Some(0)
        } else if f != NONE && f >= self.first_new {
            Some((f - self.first_new) as usize + 1)
        } else {
            None
        }
    }

    /// What cutting along `path` from the corner `hu` would leave: `None` if
    /// the path's end is not on that part.
    fn fit(&self, hu: u32, path: &[u32], work: &mut Work) -> Result<Option<Fit>, KnifeError> {
        let m = &*self.mesh;
        let vw = self.nodes[path[path.len() - 1] as usize].vert;
        let whole = self.parts[self.part(m.he[hu as usize].face).expect("a part")];
        let o = self.nodes[path[0] as usize].p;
        let at = |v: u32| sub2(self.at[&v], o);
        // Both ways round at once, so the cost is the shorter way.
        let (mut f, mut b) = (hu, hu);
        let (mut pf, mut pb) = ([0.0; 2], [0.0; 2]);
        let (mut sf, mut sb) = ((0.0, 0.0), (0.0, 0.0));
        let mut steps = 0;
        let (forward, hw) = loop {
            steps += 8;
            f = m.he[f as usize].next;
            let v = m.he[f as usize].from;
            let q = at(v);
            sf = (sf.0 + 0.5 * cross2(pf, q), sf.1 + len2(sub2(q, pf)));
            pf = q;
            if v == vw {
                break (true, f);
            }
            if f == b {
                work.step(steps)?;
                return Ok(None);
            }
            b = m.he[b as usize].prev;
            let v = m.he[b as usize].from;
            let q = at(v);
            sb = (sb.0 + 0.5 * cross2(q, pb), sb.1 + len2(sub2(q, pb)));
            pb = q;
            if v == vw {
                break (false, b);
            }
            if f == b {
                work.step(steps)?;
                return Ok(None);
            }
        };
        work.step(steps)?;
        let mut line = (0.0, 0.0);
        for s in path.windows(2) {
            let [x, y] = [s[0], s[1]].map(|n| sub2(self.nodes[n as usize].p, o));
            line = (line.0 + 0.5 * cross2(x, y), line.1 + len2(sub2(y, x)));
        }
        // The outline from hu to hw and back along the path; the rest.
        let near = if forward {
            (sf.0 - line.0, sf.1 + line.1)
        } else {
            (sb.0 + line.0, sb.1 + line.1)
        };
        let far = (whole.0 - near.0, whole.1 + 2.0 * line.1 - near.1);
        let room = |p: (f64, f64)| p.0 / p.1.max(1e-300);
        Ok(Some(Fit {
            hu,
            hw,
            parts: if forward { [near, far] } else { [far, near] },
            room: room(near).min(room(far)),
        }))
    }

    /// Splits the part of the face that the path (node ids; its ends are
    /// mesh vertices, the rest is new) runs through. Returns the path's
    /// edges, or `None` if it does not fit.
    fn insert(&mut self, path: &[u32], work: &mut Work) -> Result<Option<Vec<EdgeId>>, KnifeError> {
        let (u, w) = (path[0] as usize, path[path.len() - 1] as usize);
        let (vu, vw) = (self.nodes[u].vert, self.nodes[w].vert);
        let mut path = path.to_vec();
        if path.len() == 2 {
            if let Some(h) = self.mesh.find_halfedge(VertId(vu), VertId(vw)) {
                let own =
                    |f: Option<FaceId>| f.is_some_and(|f| f.0 == self.f || f.0 >= self.first_new);
                if own(self.mesh.face(h)) || own(self.mesh.face(h.twin())) {
                    // The outline already runs there.
                    return Ok(Some(vec![h.edge()]));
                }
                // Joined outside this face: a vertex keeps the edges apart.
                let p = lerp2(self.nodes[u].p, self.nodes[w].p, 0.5);
                self.nodes.push(Node {
                    p,
                    vert: NONE,
                    pos: None,
                });
                path.insert(1, self.nodes.len() as u32 - 1);
            }
        }
        let d = sub2(self.nodes[path[1] as usize].p, self.nodes[u].p);
        let m = &*self.mesh;
        // The corner the path leads into. Next to edges shorter than the
        // snapping distance directions say nothing, so no part may come out
        // turned over: then it is another corner of the same vertex.
        let mut best: Option<Fit> = None;
        for wedge in [true, false] {
            for h in m.vertex_outgoing(VertId(vu)).map(|h| h.0) {
                let x = m.he[h as usize];
                if self.part(x.face).is_none() {
                    continue;
                }
                let (n, p) = (m.he[h as usize ^ 1].from, m.he[x.prev as usize].from);
                let o = self.nodes[u].p;
                if in_wedge(sub2(self.at[&n], o), d, sub2(self.at[&p], o)) != wedge {
                    continue;
                }
                if let Some(x) = self.fit(h, &path, work)? {
                    if best.as_ref().is_none_or(|b| x.room > b.room) {
                        best = Some(x);
                    }
                }
            }
            if best.as_ref().is_some_and(|b| b.room >= -self.eps) {
                break;
            }
        }
        let Some(fit) = best.filter(|b| b.room >= -self.eps) else {
            return Ok(None);
        };
        work.step(16 * (path.len() - 2) * self.vs.len())?;
        let part = self.part(m.he[fit.hu as usize].face).expect("a part");
        let (n0, _) = split_face(self.mesh, fit.hu, fit.hw);
        self.parts[part] = fit.parts[0];
        self.parts.push(fit.parts[1]);
        let mut cur = n0 ^ 1;
        let mut out = vec![EdgeId(cur >> 1)];
        let inner = &path[1..path.len() - 1];
        for (i, &n) in inner.iter().enumerate() {
            let v = split_edge(self.mesh, cur, 1.0 / (inner.len() - i + 1) as f32);
            let node = &mut self.nodes[n as usize];
            node.vert = v;
            let w = mean_value(&self.poly, node.p);
            let pos = node.pos.unwrap_or_else(|| {
                let mut s = [0.0; 3];
                for (&x, &w) in self.vs.iter().zip(&w) {
                    for (k, s) in s.iter_mut().enumerate() {
                        *s += w * self.mesh.pos[x as usize][k] as f64;
                    }
                }
                s
            });
            self.at.insert(v, node.p);
            self.mesh.pos[v as usize] = pos.map(|x| x as f32);
            blend_vertex(self.mesh, v, &self.vs, &w);
            let c = self.mesh.he[cur as usize].next;
            for (_, d) in &mut self.mesh.cattrs.layers {
                blend_into(d, &self.hs, &w, c as usize);
                d.copy_value(c as usize, cur as usize ^ 1);
            }
            self.new_vertices.push(VertId(v));
            cur = c;
            out.push(EdgeId(cur >> 1));
        }
        Ok(Some(out))
    }
}

/// Splits face `f` along its pieces.
#[allow(clippy::too_many_arguments)]
fn cut_face(
    mesh: &mut Mesh,
    f: u32,
    pieces: &[Piece],
    vertex: &dyn Fn(End) -> Option<u32>,
    thr: f64,
    ends: KnifeEnds,
    work: &mut Work,
    res: &mut KnifeResult,
) -> Result<(), KnifeError> {
    let Some(frame) = Frame::of(mesh, f) else {
        res.skipped += pieces.len();
        return Ok(());
    };
    let hs: Vec<u32> = mesh.face_halfedges(FaceId(f)).map(|h| h.0).collect();
    let vs: Vec<u32> = hs.iter().map(|&h| mesh.he[h as usize].from).collect();
    let poly: Vec<P2> = vs.iter().map(|&v| frame.p(pos64(mesh, v))).collect();
    let n = vs.len();
    let mut slot: HashMap<u32, u32> = HashMap::with_capacity(n);
    for (i, &v) in vs.iter().enumerate() {
        if slot.insert(v, i as u32).is_some() {
            // An outline touching itself.
            res.skipped += pieces.len();
            return Ok(());
        }
    }
    let (mut lo, mut hi) = (poly[0], poly[0]);
    for p in &poly {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let eps = thr.max(1e-7 * len2(sub2(hi, lo)));
    // Nodes: the outline, then points inside.
    let mut pts = poly.clone();
    let mut pos: Vec<Option<[f64; 3]>> = vec![None; n];
    let mut keys: HashMap<u32, u32> = HashMap::new();
    let mut segs: Vec<(u32, u32)> = Vec::with_capacity(pieces.len());
    for p in pieces {
        let mut id = |x: End| -> Option<u32> {
            if let End::Inside { key, pos: q } = x {
                return Some(*keys.entry(key).or_insert_with(|| {
                    pts.push(frame.p(q));
                    pos.push(Some(q));
                    pts.len() as u32 - 1
                }));
            }
            slot.get(&vertex(x)?).copied()
        };
        match (id(p.a), id(p.b)) {
            (Some(a), Some(b)) if a != b => segs.push((a, b)),
            (Some(_), Some(_)) => {}
            _ => res.skipped += 1,
        }
    }
    weld(&pts, &mut segs, n, eps, work)?;
    let mut edges = split_segments(&mut pts, &segs, eps, work)?;
    weld(&pts, &mut edges, n, eps, work)?;
    pos.resize(pts.len(), None);
    // Parts that are outline edges.
    let next = |i: u32| (i + 1) % n as u32;
    edges.retain(|&(a, b)| {
        let outline = (a as usize) < n && (b as usize) < n && (next(a) == b || next(b) == a);
        if outline {
            let h = if next(a) == b {
                hs[a as usize]
            } else {
                hs[b as usize]
            };
            res.cut_edges.push(EdgeId(h >> 1));
        }
        !outline
    });
    // Trim loose ends.
    let links = |edges: &[(u32, u32)]| {
        let mut adj: Vec<Vec<(u32, u32)>> = vec![Vec::new(); pts.len()];
        for (k, &(a, b)) in edges.iter().enumerate() {
            adj[a as usize].push((b, k as u32));
            adj[b as usize].push((a, k as u32));
        }
        adj
    };
    let adj = links(&edges);
    let mut used = vec![false; edges.len()];
    let mut degree: Vec<u32> = adj.iter().map(|x| x.len() as u32).collect();
    for i in n..pts.len() {
        if adj[i].len() != 1 || degree[i] != 1 {
            continue;
        }
        // The loose part up to a branch or the mesh.
        let (mut at, mut run, mut len) = (i, Vec::new(), 0.0);
        while at >= n && (at == i || degree[at] == 2) {
            let last = run.last().copied();
            let Some(&(b, k)) = adj[at]
                .iter()
                .find(|x| !used[x.1 as usize] && Some(x.1) != last)
            else {
                break;
            };
            len += len2(sub2(pts[at], pts[b as usize]));
            run.push(k);
            at = b as usize;
        }
        // A corner a hair past an edge leaves a stub: not an end of the
        // line, and never worth keeping.
        let stub = len <= 8.0 * eps;
        if ends == KnifeEnds::Join && !stub {
            continue;
        }
        res.trimmed += usize::from(!stub);
        for k in run {
            used[k as usize] = true;
            degree[edges[k as usize].0 as usize] -= 1;
            degree[edges[k as usize].1 as usize] -= 1;
        }
    }
    let mut kept = used.iter().map(|&u| !u);
    edges.retain(|_| kept.next().expect("one flag per edge"));
    if edges.is_empty() {
        return Ok(());
    }
    let mut adj = links(&edges);
    let mut used = vec![false; edges.len()];
    let mut c = Cutter {
        first_new: mesh.f_he.len() as u32,
        mesh,
        f,
        at: vs.iter().copied().zip(poly.iter().copied()).collect(),
        nodes: pts
            .iter()
            .zip(&pos)
            .enumerate()
            .map(|(i, (&p, &pos))| Node {
                p,
                vert: vs.get(i).copied().unwrap_or(NONE),
                pos,
            })
            .collect(),
        hs,
        vs,
        new_vertices: Vec::new(),
        parts: vec![(
            0.5 * area2(&poly),
            (0..n).map(|i| len2(sub2(poly[(i + 1) % n], poly[i]))).sum(),
        )],
        eps,
        poly,
    };
    let cut = edges.len();
    // Nodes already in the mesh, in the order they got there.
    let mut done = n as u32;
    let mut is_done: Vec<bool> = (0..pts.len()).map(|i| i < n).collect();
    let mut place: Vec<u32> = (0..pts.len() as u32).collect();
    let mut from: Vec<u32> = vec![NONE; pts.len()];
    // Those a path may start from, in the same order: at first all with a
    // piece, later the ones at the part a helper edge was added to.
    let mut active: Vec<u32> = (0..n as u32)
        .filter(|&u| !adj[u as usize].is_empty())
        .collect();
    let mut hanging: Option<Hanging> = None;
    let around = std::cell::OnceCell::new();
    let inside = |q: P2, poly: &[P2], work: &mut Work| -> Result<bool, KnifeError> {
        let o = around.get_or_init(|| Outline::of_polygon(poly));
        work.step(4 * o.row_len() as usize)?;
        Ok(o.inside(q))
    };
    loop {
        // Paths from the mesh through new nodes back to it.
        let mut progress = false;
        let mut i = 0;
        while i < active.len() {
            let u = active[i];
            i += 1;
            work.step(1)?;
            for q in 0..adj[u as usize].len() {
                let (v, k) = adj[u as usize][q];
                if used[k as usize] {
                    continue;
                }
                let Some((path, along)) =
                    find_path(u, v, k, &adj, &used, &is_done, &mut from, work)?
                else {
                    continue;
                };
                for &e in &along {
                    used[e as usize] = true;
                }
                match c.insert(&path, work)? {
                    Some(new) => {
                        // (A path with a helper edge is not all cut line.)
                        for (i, e) in new.iter().enumerate() {
                            if (along[i.min(along.len() - 1)] as usize) < cut {
                                res.cut_edges.push(*e);
                            }
                        }
                        for &x in &path[1..path.len() - 1] {
                            is_done[x as usize] = true;
                            place[x as usize] = done;
                            done += 1;
                            active.push(x);
                            if let Some(h) = &mut hanging {
                                h.done(x);
                            }
                        }
                        progress = true;
                    }
                    None => res.skipped += 1,
                }
            }
        }
        if progress {
            active.retain(|&u| adj[u as usize].iter().any(|x| !used[x.1 as usize]));
            continue;
        }
        if used.iter().all(|&u| u) {
            break;
        }
        let net = Net {
            pts: &pts,
            edges: &edges,
            used: &used,
            adj: &adj,
            is_done: &is_done,
            n,
            eps,
        };
        let h = hanging.get_or_insert_with(|| Hanging::new(&net));
        let (a, b, hooks) = match h.helper(&net, |q, w| inside(q, &c.poly, w), work)? {
            Ok(h) => (h.a, h.b, h.hooks),
            Err(any) => {
                res.skipped += any as usize;
                break;
            }
        };
        let k = edges.len() as u32;
        edges.push((a, b));
        used.push(false);
        adj[a as usize].push((b, k));
        adj[b as usize].push((a, k));
        let net = Net {
            pts: &pts,
            edges: &edges,
            used: &used,
            adj: &adj,
            is_done: &is_done,
            n,
            eps,
        };
        h.added(&net, k as usize);
        active = hooks;
        active.push(b);
        active.sort_unstable_by_key(|&u| place[u as usize]);
        active.dedup();
    }
    res.split_faces += usize::from(c.parts.len() > 1);
    res.new_vertices.append(&mut c.new_vertices);
    Ok(())
}

/// The shortest way from done node `u` over edge `k` to `v` and on through
/// new nodes and unused edges to another done node: its nodes and edges.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn find_path(
    u: u32,
    v: u32,
    k: u32,
    adj: &[Vec<(u32, u32)>],
    used: &[bool],
    is_done: &[bool],
    from: &mut [u32],
    work: &mut Work,
) -> Result<Option<(Vec<u32>, Vec<u32>)>, KnifeError> {
    if is_done[v as usize] {
        return Ok(Some((vec![u, v], vec![k])));
    }
    // Breadth first; `from[x]` is the edge x was reached by.
    let mut queue = vec![v];
    from[v as usize] = k;
    let mut i = 0;
    let mut end = None;
    'search: while i < queue.len() {
        let x = queue[i];
        i += 1;
        work.step(adj[x as usize].len())?;
        for &(y, e) in &adj[x as usize] {
            if used[e as usize] || y == u {
                continue;
            }
            if is_done[y as usize] {
                end = Some((x, y, e));
                break 'search;
            }
            if from[y as usize] == NONE {
                from[y as usize] = e;
                queue.push(y);
            }
        }
    }
    let out = end.map(|(mut x, y, e)| {
        let (mut path, mut es) = (vec![y], vec![e]);
        loop {
            path.push(x);
            let e = from[x as usize];
            es.push(e);
            if x == v {
                break;
            }
            x = adj[x as usize]
                .iter()
                .find(|a| a.1 == e)
                .expect("the edge it came by")
                .0;
        }
        path.push(u);
        path.reverse();
        es.reverse();
        (path, es)
    });
    for x in queue {
        from[x as usize] = NONE;
    }
    Ok(out)
}
