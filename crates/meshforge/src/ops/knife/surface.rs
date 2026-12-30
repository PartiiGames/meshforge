//! Lines over the surface: from point to point, face by face.

use super::arrange::{edge_point, Frame};
use super::poly::{cross2, dot2, len2, lerp2, point_in_polygon, sub2, P2};
use super::{along_edge, End, KnifeError, Piece, Work, MAX_KNIFE_PIECES};
use crate::handles::{EdgeId, FaceId, VertId};
use crate::math::Point3;
use crate::mesh::{Mesh, NONE};
use crate::weights::bvh::Bvh;

type V = [f64; 3];

fn vsub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn vadd(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn vdot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn vcross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn vlen(a: V) -> f64 {
    vdot(a, a).sqrt()
}
fn unit(a: V) -> V {
    let l = vlen(a);
    if l > 1e-300 {
        a.map(|x| x / l)
    } else {
        [0.0; 3]
    }
}

/// A point on the surface.
#[derive(Clone, Copy)]
struct Loc {
    end: End,
    pos: V,
    /// The face it lies in ([`End::Inside`]).
    face: u32,
}

fn normal(mesh: &Mesh, f: u32) -> V {
    unit(mesh.face_newell(FaceId(f)).map(|x| x as f64))
}

/// The faces at a point.
fn faces_at(mesh: &Mesh, l: &Loc, out: &mut Vec<u32>) {
    out.clear();
    match l.end {
        End::Inside { .. } => out.push(l.face),
        End::Edge { e, .. } => {
            for h in [2 * e as usize, 2 * e as usize + 1] {
                if mesh.he[h].face != NONE {
                    out.push(mesh.he[h].face);
                }
            }
        }
        End::Vert(v) => out.extend(mesh.vertex_faces(VertId(v)).map(|f| f.0)),
    }
}

fn same(a: &End, b: &End, len: f64, thr: f64) -> bool {
    match (a, b) {
        (End::Vert(x), End::Vert(y)) => x == y,
        (End::Edge { e: x, t: s }, End::Edge { e: y, t }) => x == y && (s - t).abs() * len <= thr,
        (End::Inside { key: x, .. }, End::Inside { key: y, .. }) => x == y,
        _ => false,
    }
}

/// The pieces of the line through `points`.
pub(super) fn pieces(
    mesh: &Mesh,
    points: &[Point3],
    closed: bool,
    thr: f64,
) -> Result<Vec<Piece>, KnifeError> {
    let tris = mesh.triangulate();
    let ids: Vec<[u32; 3]> = tris
        .iter()
        .map(|t| t.map(|h| mesh.he[h.index()].from))
        .collect();
    let bvh = Bvh::new(mesh.positions(), &ids);
    let mut work = Work::new();
    let mut locs: Vec<Loc> = Vec::with_capacity(points.len());
    for (i, &p) in points.iter().enumerate() {
        let hit = bvh
            .closest_point_f64(p, f32::INFINITY)
            .ok_or(KnifeError::NoFaces)?;
        let face = mesh.he[tris[hit.tri as usize][0].index()].face;
        work.step(16 * mesh.face_degree(FaceId(face)))?;
        locs.push(locate(
            mesh,
            face,
            hit.point.map(|x| x as f64),
            i as u32,
            thr,
        ));
    }
    drop(bvh);
    let mut out = Vec::new();
    let n = locs.len();
    for i in 0..if closed { n } else { n - 1 } {
        walk(mesh, &locs[i], &locs[(i + 1) % n], thr, &mut work, &mut out)?
            .ok_or(KnifeError::OffSurface(i))?;
    }
    Ok(out)
}

/// The vertex, edge or inside of `face` at `pos`.
fn locate(mesh: &Mesh, face: u32, pos: V, key: u32, thr: f64) -> Loc {
    let mut edge: Option<(f64, u32, f64)> = None;
    for h in mesh.face_halfedges(FaceId(face)) {
        let v = mesh.he[h.index()].from;
        let p = mesh.pos[v as usize].map(|x| x as f64);
        if vlen(vsub(p, pos)) <= thr {
            return Loc {
                end: End::Vert(v),
                pos: p,
                face,
            };
        }
        let e = h.0 >> 1;
        let (a, b) = (edge_point(mesh, e, 0.0), edge_point(mesh, e, 1.0));
        let d = vsub(b, a);
        let t = (vdot(vsub(pos, a), d) / vdot(d, d).max(1e-300)).clamp(0.0, 1.0);
        let far = vlen(vsub(edge_point(mesh, e, t), pos));
        if far <= thr && edge.is_none_or(|x| far < x.0) {
            edge = Some((far, e, t));
        }
    }
    match edge {
        Some((_, e, t)) => Loc {
            end: End::Edge { e, t },
            pos: edge_point(mesh, e, t),
            face,
        },
        None => Loc {
            end: End::Inside { key, pos },
            pos,
            face,
        },
    }
}

/// One step through a face: where it ends and whether it ran along the
/// outline.
struct Step {
    to: Loc,
    along: bool,
    dir: V,
    arrived: bool,
}

/// Follows the plane through `p` and `q` that stands on the surface from
/// `p` to `q`.
fn walk(
    mesh: &Mesh,
    p: &Loc,
    q: &Loc,
    thr: f64,
    work: &mut Work,
    out: &mut Vec<Piece>,
) -> Result<Option<()>, KnifeError> {
    let span = vsub(q.pos, p.pos);
    if vlen(span) <= thr {
        return Ok(Some(()));
    }
    let mut fs = Vec::new();
    let mut n = [0.0; 3];
    for l in [p, q] {
        faces_at(mesh, l, &mut fs);
        let mut s = [0.0; 3];
        for &f in &fs {
            work.step(4 * mesh.face_degree(FaceId(f)))?;
            let m = normal(mesh, f);
            s = [s[0] + m[0], s[1] + m[1], s[2] + m[2]];
        }
        let s = unit(s);
        n = [n[0] + s[0], n[1] + s[1], n[2] + s[2]];
    }
    let dir = unit(span);
    let mut plane = vcross(dir, n);
    if vlen(plane) <= 1e-6 {
        faces_at(mesh, p, &mut fs);
        plane = vcross(dir, normal(mesh, fs[0]));
    }
    if vlen(plane) <= 1e-6 {
        return Ok(None);
    }
    let plane = unit(plane);
    let mut goal = Vec::new();
    faces_at(mesh, q, &mut goal);
    let mut at = *p;
    let mut heading = dir;
    let mut last = NONE;
    for _ in 0..4 * mesh.num_faces() + 16 {
        faces_at(mesh, &at, &mut fs);
        let mut best: Option<(f64, u32, Step)> = None;
        for &f in &fs {
            if f == last {
                continue;
            }
            work.step(48 * mesh.face_degree(FaceId(f)))?;
            let goal = goal.contains(&f).then_some(q);
            let Some(s) = step(mesh, f, &at, plane, goal, thr) else {
                continue;
            };
            let d = vdot(s.dir, heading) + if s.arrived { 2.0 } else { 0.0 };
            if best.as_ref().is_none_or(|b| d > b.0) {
                best = Some((d, f, s));
            }
        }
        let Some((_, f, s)) = best else {
            return Ok(None);
        };
        if out.len() >= MAX_KNIFE_PIECES {
            return Err(KnifeError::TooComplex);
        }
        out.push(Piece {
            face: f,
            a: at.end,
            b: s.to.end,
            along: s.along,
        });
        if s.arrived {
            return Ok(Some(()));
        }
        at = s.to;
        heading = s.dir;
        // (An inner corner may lead on through the same face.)
        last = match at.end {
            End::Vert(_) => NONE,
            _ if s.along => NONE,
            _ => f,
        };
    }
    Ok(None)
}

/// From `at`, on through face `f` along `plane` to where that line leaves
/// the face or, if `goal` can be reached first, straight to it. `None` if
/// the plane does not lead into the face from there.
///
/// The line is taken within the face, from `at` itself: where the plane lies
/// nearly flat to the face, the rounding of a corner moves their common line
/// a long way, and the outline must be tested against the way really cut.
fn step(mesh: &Mesh, f: u32, at: &Loc, plane: V, goal: Option<&Loc>, thr: f64) -> Option<Step> {
    let frame = Frame::of(mesh, f)?;
    let dir = vcross(normal(mesh, f), plane);
    if vlen(dir) <= 1e-6 {
        return None;
    }
    let dir = unit(dir);
    let hs: Vec<u32> = mesh.face_halfedges(FaceId(f)).map(|h| h.0).collect();
    let n = hs.len();
    let vs: Vec<u32> = hs.iter().map(|&h| mesh.he[h as usize].from).collect();
    let pos = |i: usize| mesh.pos[vs[i] as usize].map(|x| x as f64);
    let from = frame.p(at.pos);
    let poly: Vec<P2> = (0..n).map(|i| sub2(frame.p(pos(i)), from)).collect();
    // Straight on along `d` (length 1): where the outline is met first (how
    // far, the place and the length of the edge met).
    let ahead = |d: P2| -> Option<(f64, Loc, f64)> {
        let side: Vec<f64> = poly
            .iter()
            .map(|&p| cross2(d, p))
            .map(|s| if s.abs() <= thr { 0.0 } else { s })
            .collect();
        let mut best: Option<(f64, Loc, f64)> = None;
        for i in 0..n {
            let j = (i + 1) % n;
            let (far, to, len) = if side[i] == 0.0 {
                let to = Loc {
                    end: End::Vert(vs[i]),
                    pos: pos(i),
                    face: f,
                };
                (dot2(d, poly[i]), to, 0.0)
            } else if side[i] * side[j] < 0.0 {
                let (a, b) = if hs[i] & 1 == 0 { (i, j) } else { (j, i) };
                let t = side[a] / (side[a] - side[b]);
                let e = hs[i] >> 1;
                let to = Loc {
                    end: End::Edge { e, t },
                    pos: edge_point(mesh, e, t),
                    face: f,
                };
                (
                    dot2(d, lerp2(poly[a], poly[b], t)),
                    to,
                    len2(sub2(poly[a], poly[b])),
                )
            } else {
                continue;
            };
            if far > 0.0 && best.is_none_or(|b| far < b.0) && !same(&to.end, &at.end, len, thr) {
                best = Some((far, to, len));
            }
        }
        best
    };
    // Straight to `to`: does the way lie in the face, and along its edge?
    let way = |to: &Loc| -> Option<bool> {
        let m = lerp2([0.0; 2], sub2(frame.p(to.pos), from), 0.5);
        if along_edge(mesh, &hs, at.end, to.end) {
            Some(true)
        } else {
            point_in_polygon(&poly, m).then_some(false)
        }
    };
    let d = sub2(frame.p(vadd(at.pos, dir)), from);
    if let Some(g) = goal {
        let to = sub2(frame.p(g.pos), from);
        let far = len2(to);
        // (Not even a gap narrower than `thr` may be jumped.)
        let free = |x: (f64, Loc, f64)| far <= x.0 || same(&x.1.end, &g.end, x.2, thr);
        if dot2(to, d) > -thr && (far <= thr || ahead([to[0] / far, to[1] / far]).is_none_or(free))
        {
            if let Some(along) = way(g) {
                return Some(Step {
                    to: *g,
                    along,
                    dir,
                    arrived: true,
                });
            }
        }
    }
    let (_, next, _) = ahead(d)?;
    let along = way(&next)?;
    Some(Step {
        to: next,
        along,
        dir,
        arrived: false,
    })
}

/// The faces on the smaller side (by area) of the closed line `edges`,
/// ascending; none if the line does not separate the surface.
pub(super) fn smaller_side(mesh: &Mesh, edges: &[EdgeId]) -> Vec<FaceId> {
    let mut wall = vec![false; mesh.he.len() / 2];
    for e in edges {
        wall[e.index()] = true;
    }
    let mut part = vec![0u8; mesh.f_he.len()];
    let mut sides: [(f64, Vec<FaceId>); 2] = Default::default();
    for (s, side) in sides.iter_mut().enumerate() {
        let mark = s as u8 + 1;
        let mut stack: Vec<u32> = Vec::new();
        // One side of the first edge; the other side of the same edge.
        let Some(e) = edges.iter().find(|e| {
            mesh.he[2 * e.index()].face != NONE && mesh.he[2 * e.index() + 1].face != NONE
        }) else {
            return Vec::new();
        };
        let f = mesh.he[2 * e.index() + s].face;
        if part[f as usize] != 0 {
            return Vec::new();
        }
        part[f as usize] = mark;
        stack.push(f);
        while let Some(f) = stack.pop() {
            side.0 += mesh.face_area(FaceId(f)) as f64;
            side.1.push(FaceId(f));
            for h in mesh.face_halfedges(FaceId(f)) {
                let g = mesh.he[h.index() ^ 1].face;
                if g != NONE && !wall[h.index() >> 1] && part[g as usize] == 0 {
                    part[g as usize] = mark;
                    stack.push(g);
                }
            }
        }
    }
    let [a, b] = sides;
    let mut small = if a.0 <= b.0 { a.1 } else { b.1 };
    small.sort_unstable();
    small
}
