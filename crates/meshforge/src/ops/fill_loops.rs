//! Filling planar boundary loops with faces (bisect's cap, later `fill`).
//!
//! Loops are boundary loops of the mesh (half-edges without a face), given
//! as vertex lists in boundary-loop order, so a face over a loop in that
//! order is oriented like the surrounding surface. Loops are projected on
//! the plane of `normal`: loops turning counter-clockwise about the fill
//! direction are outlines, clockwise ones are holes and go to the smallest
//! outline around them. An outline without holes becomes one n-gon (as
//! Blender's bisect fill makes); an outline with holes is triangulated with
//! the text module's exact ear clipping (hole bridges after Eberly), on an
//! integer grid so the result is the same on every platform.
//!
//! A cut's loops ([`fill_loops`]) may touch at a vertex: a plane through a
//! saddle point of the surface cuts an outline and a hole that meet there,
//! two outlines that meet there, or one loop passing it twice.
//! [`separate_loops`] first rejoins the loops at such a vertex so that each
//! one bounds a single connected piece of the cap; where the surface itself
//! only holds together by that point, each part gets its own copy of the
//! vertex. A cut's cap is also checked for folds ([`folds`]), and left out
//! if it would lie on top of itself.

use crate::handles::{FaceId, HalfEdgeId, VertId};
use crate::math::{cross, dot, normalize, Point3, Vec3};
use crate::mesh::{Mesh, NONE};
use crate::text::geom::{self, Work, IP};

/// What [`fill_loops`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FillOutcome {
    /// New faces, outline by outline.
    pub faces: Vec<FaceId>,
    /// Loops that could not be filled (a hole outside every outline, or a
    /// triangulation that failed).
    pub unfilled: usize,
    /// New vertices: copies of vertices where parts of the surface touch at
    /// a point, and middles of cap edges the mesh already had.
    pub new_vertices: Vec<VertId>,
    /// Outlines filled without knowing whether the cap folds: the checks
    /// ran out of [`FOLD_WORK`].
    pub unchecked: usize,
}

/// Fewest steps the exact ear clipping of one outline (with its holes)
/// gets; it gets 64 n^2 for n vertices in all, up to
/// [`MAX_NGON_HOLES_WORK`].
const FILL_WORK: u64 = 1 << 28;

/// Most steps one outline with its holes may take (64 n^2 for 8192
/// vertices in all): past it the outline is left unfilled (reported).
const MAX_NGON_HOLES_WORK: u64 = 1 << 32;

/// Grid size for the exact triangulation (coordinates in `0..=GRID`).
const GRID: f64 = (1u64 << 30) as f64;

/// Two perpendicular unit vectors `u`, `v` with `u x v = n` (`n` unit).
pub(crate) fn plane_basis(n: Vec3) -> (Vec3, Vec3) {
    let a = if n[0].abs() <= n[1].abs() && n[0].abs() <= n[2].abs() {
        [1.0, 0.0, 0.0]
    } else if n[1].abs() <= n[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let u = normalize(cross(a, n));
    let v = cross(n, u);
    (u, v)
}

fn area2(p: &[[f64; 2]]) -> f64 {
    let mut a = 0.0;
    for k in 0..p.len() {
        let (x, y) = (p[k], p[(k + 1) % p.len()]);
        a += x[0] * y[1] - y[0] * x[1];
    }
    a
}

fn inside(poly: &[[f64; 2]], q: [f64; 2]) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > q[1]) != (b[1] > q[1]) {
            let x = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if q[0] < x {
                c = !c;
            }
        }
    }
    c
}

/// How far rounding can move the projected vertices of a loop: a few f32
/// steps at the loop's distance from the origin.
fn point_error(mesh: &Mesh, l: &[VertId]) -> f64 {
    let far = l
        .iter()
        .flat_map(|&v| mesh.position(v))
        .fold(0.0f64, |m, x| m.max(x.abs() as f64));
    4.0 * f32::EPSILON as f64 * far
}

/// Most the area sums of [`area2`] can be off for a loop from rounding: a
/// vertex off by [`point_error`] changes twice the area by at most that
/// times the two edges at it.
fn area2_error(mesh: &Mesh, l: &[VertId], pts: &[[f64; 2]]) -> f64 {
    let around: f64 = (0..pts.len())
        .map(|k| {
            let (a, b) = (pts[k], pts[(k + 1) % pts.len()]);
            (b[0] - a[0]).abs() + (b[1] - a[1]).abs()
        })
        .sum();
    2.0 * around * point_error(mesh, l)
}

/// A value growing with the direction's angle (0..4, one per quadrant).
fn pseudo_angle(d: [f64; 2]) -> f64 {
    let t = d[1] / (d[0].abs() + d[1].abs());
    if d[0] < 0.0 {
        2.0 - t
    } else if t < 0.0 {
        4.0 + t
    } else {
        t
    }
}

/// One edge of a loop at a vertex the loops share.
struct Ray {
    v: u32,
    /// [`pseudo_angle`] of its direction from the vertex.
    angle: f64,
    /// How much of `angle` may be rounding.
    err: f64,
    /// Does the loop come in along it (else it leaves)?
    way_in: bool,
    /// The loop's half-edge along it.
    he: u32,
}

/// Puts the rays around one vertex (sorted by angle) in counter-clockwise
/// order for pairing: rays on top of each other within rounding have the
/// ways in first, starting after the widest gap so that none of these runs
/// is cut in two.
fn order_ring(ring: &mut [Ray]) {
    let n = ring.len();
    let gap = |k: usize| {
        let before = if k == 0 {
            ring[n - 1].angle - 4.0
        } else {
            ring[k - 1].angle
        };
        ring[k].angle - before
    };
    let start = (0..n)
        .max_by(|&a, &b| gap(a).total_cmp(&gap(b)).then(b.cmp(&a)))
        .unwrap_or(0);
    for r in &mut ring[..start] {
        r.angle += 4.0;
    }
    ring.rotate_left(start);
    let mut from = 0;
    for k in 1..=n {
        if k == n || ring[k].angle - ring[k - 1].angle > ring[k].err.max(ring[k - 1].err) {
            // Stable: equal ways keep their order.
            ring[from..k].sort_by_key(|r| !r.way_in);
            from = k;
        }
    }
}

/// Loops prepared for filling by [`separate_loops`].
struct Separated {
    loops: Vec<Vec<VertId>>,
    /// Per loop: does it pass a vertex, or two copies of one, twice?
    touching: Vec<bool>,
    split: Vec<VertId>,
}

/// Rejoins loops that meet at a vertex (or pass it twice). `None`, and
/// nothing changes, when every vertex is on one loop once: the usual case.
///
/// At such a vertex every loop comes in along one edge and leaves along
/// another. Which way out belongs to which way in is free (all of them
/// start or end a gap in the faces around the vertex), and the mesh pairs
/// them by the order its faces were deleted in. Seen in the plane of the
/// cap, the cap lies left of each loop, so the wedge from a way out,
/// counter-clockwise, to the next way in is one corner of the cap: these
/// two are paired. Edges on top of each other (within rounding) count as a
/// slit between two corners, not as a corner of no width. Faces around the
/// vertex that no longer hang together by edges and cap corners are
/// separate parts touching at a point; all but the first get their own copy
/// of the vertex.
fn separate_loops(
    mesh: &mut Mesh,
    loops: &[Vec<VertId>],
    proj: &dyn Fn(Point3) -> [f64; 2],
) -> Option<Separated> {
    let mut ids: Vec<u32> = loops.iter().flatten().map(|v| v.0).collect();
    ids.sort_unstable();
    let mut shared: Vec<u32> = ids
        .windows(2)
        .filter(|w| w[0] == w[1])
        .map(|w| w[0])
        .collect();
    shared.dedup();
    if shared.is_empty() {
        return None;
    }
    let mut hs: Vec<u32> = Vec::with_capacity(ids.len());
    for l in loops {
        let (a, b) = (l[0], *l.get(1)?);
        let h0 = mesh
            .vertex_outgoing(a)
            .find(|&h| mesh.is_boundary_halfedge(h) && mesh.to_vertex(h) == b)?;
        hs.extend(mesh.loop_halfedges(h0).map(|h| h.0));
    }
    let err = loops
        .iter()
        .map(|l| point_error(mesh, l))
        .fold(0.0, f64::max);
    // Direction from the vertex along the loop (`fwd`: leaving it), past
    // vertices at the same place, and how far rounding can turn it.
    let away = |mesh: &Mesh, out: u32, fwd: bool| -> (f64, f64) {
        let o = proj(mesh.pos[mesh.he[out as usize].from as usize]);
        let mut h = out;
        loop {
            h = if fwd {
                mesh.he[h as usize].next
            } else {
                mesh.he[h as usize].prev
            };
            if h == out {
                return (0.0, 0.0);
            }
            let q = proj(mesh.pos[mesh.he[h as usize].from as usize]);
            let d = [q[0] - o[0], q[1] - o[1]];
            let len = d[0].abs() + d[1].abs();
            if len > 4.0 * err {
                return (pseudo_angle(d), 4.0 * err / len);
            }
        }
    };
    // Ways out of the shared vertices, by vertex. All directions are read
    // before any loop is rejoined.
    let mut outs: Vec<(u32, u32)> = hs
        .iter()
        .map(|&h| (mesh.he[h as usize].from, h))
        .filter(|(v, _)| shared.binary_search(v).is_ok())
        .collect();
    outs.sort_unstable();
    let mut rays: Vec<Ray> = Vec::with_capacity(2 * outs.len());
    for &(v, h) in &outs {
        for (way_in, he) in [(false, h), (true, mesh.he[h as usize].prev)] {
            let (angle, err) = away(mesh, h, !way_in);
            rays.push(Ray {
                v,
                angle,
                err,
                way_in,
                he,
            });
        }
    }
    rays.sort_by(|a, b| {
        (a.v.cmp(&b.v))
            .then(a.angle.total_cmp(&b.angle))
            .then(a.he.cmp(&b.he))
    });
    let mut split: Vec<VertId> = Vec::new();
    let mut copy_of: Vec<u32> = Vec::new();
    let first_copy = mesh.v_he.len() as u32;
    let mut at = 0;
    for &v in &shared {
        let n = rays[at..].iter().take_while(|r| r.v == v).count();
        let ring = &mut rays[at..at + n];
        at += n;
        order_ring(ring);
        let ring = &*ring;
        // Like brackets, around the vertex twice: a way in closes the last
        // way out that is still open.
        let mut open: Vec<u32> = Vec::new();
        let mut done = vec![false; n];
        for (k, r) in ring.iter().chain(ring).enumerate() {
            if !r.way_in {
                if k < n {
                    open.push(r.he);
                }
            } else if !done[k % n] {
                if let Some(out) = open.pop() {
                    mesh.link(r.he, out);
                    done[k % n] = true;
                }
            }
        }
        // Parts around the vertex: walk each one's edges.
        let mut seen = std::collections::HashSet::new();
        for r in ring.iter().filter(|r| !r.way_in) {
            if seen.contains(&r.he) {
                continue;
            }
            let first = seen.is_empty();
            let to = if first {
                v
            } else {
                let c = super::util::dup_vertex(mesh, v);
                split.push(VertId(c));
                copy_of.push(v);
                c
            };
            mesh.v_he[to as usize] = r.he;
            let mut h = r.he;
            loop {
                if mesh.he[h as usize].face == NONE {
                    seen.insert(h);
                }
                mesh.he[h as usize].from = to;
                h = mesh.he[h as usize ^ 1].next;
                if h == r.he {
                    break;
                }
            }
        }
    }
    let mut out = Separated {
        loops: Vec::new(),
        touching: Vec::new(),
        split,
    };
    let mut seen = std::collections::HashSet::new();
    for h0 in hs {
        if seen.contains(&h0) {
            continue;
        }
        let mut l = Vec::new();
        for h in mesh.loop_halfedges(HalfEdgeId(h0)) {
            seen.insert(h.0);
            l.push(mesh.from_vertex(h));
        }
        let mut o: Vec<u32> = l
            .iter()
            .map(|v| match v.0.checked_sub(first_copy) {
                Some(k) => copy_of[k as usize],
                None => v.0,
            })
            .collect();
        o.sort_unstable();
        out.touching.push(o.windows(2).any(|w| w[0] == w[1]));
        out.loops.push(l);
    }
    Some(out)
}

/// Fills `loops` (vertex lists in boundary-loop order, see module docs),
/// seen along `-fill_normal`: faces get normals close to `fill_normal`.
/// New faces copy the face layers of the face across their first edge and
/// their corner layers from the faces around ([`CornerSources`]).
pub(crate) fn fill_loops(mesh: &mut Mesh, loops: &[Vec<VertId>], fill_normal: Vec3) -> FillOutcome {
    let style = FillStyle {
        cut: true,
        ..Default::default()
    };
    fill_loops_with(mesh, loops, fill_normal, style)
}

/// How [`fill_loops_with`] fills an outline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FillStyle {
    /// Triangles even without holes (default: one n-gon per outline).
    pub triangles: bool,
    /// Flip triangle diagonals towards a Delaunay triangulation (largest
    /// smallest angle), never across the loops.
    pub beauty: bool,
    /// The loops are a plane's cut through the mesh, so a flat cap without
    /// folds should fit them: loops touching at a vertex are rejoined there
    /// ([`separate_loops`]), loops without area get a face, an outline
    /// whose cap would fold stays unfilled, and where the mesh already has
    /// an edge the triangles need (it has faces in the plane), theirs gets
    /// a middle vertex (up to two more triangles per edge).
    pub cut: bool,
}

/// [`fill_loops`] with a [`FillStyle`].
pub(crate) fn fill_loops_with(
    mesh: &mut Mesh,
    loops: &[Vec<VertId>],
    fill_normal: Vec3,
    style: FillStyle,
) -> FillOutcome {
    let mut out = FillOutcome::default();
    if loops.is_empty() {
        return out;
    }
    let (u, v) = plane_basis(normalize(fill_normal));
    let proj = |p: Point3| -> [f64; 2] { [dot(p, u) as f64, dot(p, v) as f64] };
    let separated = if style.cut {
        separate_loops(mesh, loops, &proj)
    } else {
        None
    };
    let (loops, touching) = match &separated {
        Some(s) => {
            out.new_vertices.clone_from(&s.split);
            (&s.loops[..], &s.touching[..])
        }
        None => (loops, &[][..]),
    };
    let touches = |i: usize| touching.get(i).is_some_and(|&t| t);
    let corners = CornerSources::from_vertex_loops(mesh, loops);
    let pts: Vec<Vec<[f64; 2]>> = loops
        .iter()
        .map(|l| l.iter().map(|&x| proj(mesh.position(x))).collect())
        .collect();
    let areas: Vec<f64> = pts.iter().map(|p| area2(p)).collect();
    let mut outers: Vec<usize> = Vec::new();
    let mut holes: Vec<usize> = Vec::new();
    // Loops of a cut too thin to tell which way they turn: it only grazes
    // the surface there. They get a face of their own (as thin as they are).
    let mut slivers: Vec<usize> = Vec::new();
    for (i, &a) in areas.iter().enumerate() {
        if loops[i].len() < 3 {
            out.unfilled += 1;
        } else if a == 0.0 {
            if style.cut {
                slivers.push(i);
            } else {
                out.unfilled += 1;
            }
        } else if a > 0.0 {
            outers.push(i);
        } else {
            holes.push(i);
        }
    }
    // Each hole goes to the smallest outline containing its first point, or
    // for a cut one of a few others (the first may touch the outline).
    let mut owned: Vec<Vec<usize>> = vec![Vec::new(); outers.len()];
    for &h in &holes {
        let step = pts[h].len().div_ceil(8);
        let tries = if style.cut { 8 } else { 1 };
        let best = pts[h].iter().step_by(step).take(tries).find_map(|&q| {
            outers
                .iter()
                .enumerate()
                .filter(|(_, &o)| inside(&pts[o], q))
                .min_by(|a, b| areas[*a.1].total_cmp(&areas[*b.1]).then(a.0.cmp(&b.0)))
        });
        match best {
            Some((k, _)) => owned[k].push(h),
            None if style.cut && -areas[h] <= area2_error(mesh, &loops[h], &pts[h]) => {
                slivers.push(h)
            }
            None => out.unfilled += 1,
        }
    }
    owned.resize(outers.len() + slivers.len(), Vec::new());
    let first_sliver = outers.len();
    outers.extend(slivers);
    let mut steps = Steps(FOLD_WORK);
    for (k, &o) in outers.iter().enumerate() {
        // How the outline meets itself; `None`: not known, too much work.
        let safe = !style.cut || convex(&pts[o]);
        let meets = if safe {
            Some(Meets::Apart)
        } else {
            self_meets(&pts[o], 4.0 * point_error(mesh, &loops[o]), &mut steps)
        };
        if meets == Some(Meets::Cross) {
            out.unfilled += 1 + owned[k].len();
            continue;
        }
        if k >= first_sliver || (owned[k].is_empty() && !style.triangles && !touches(o)) {
            let Ok(f) = mesh.add_face(&loops[o]) else {
                out.unfilled += 1;
                continue;
            };
            let fold = if safe {
                Some(false)
            } else {
                let err = area2_error(mesh, &loops[o], &pts[o]);
                meets.and_then(|m| ngon_folds(mesh, f, &proj, &pts[o], m, err, &mut steps))
            };
            if fold != Some(true) {
                out.unchecked += fold.is_none() as usize;
                inherit_face_layers(mesh, f);
                corners.apply(mesh, f);
                out.faces.push(f);
                continue;
            }
            // Cut edges on top of each other: triangles made here may still
            // fit where those the mesh would make of the n-gon do not.
            let _ = mesh.delete_face(f, false);
        }
        // Outline with holes, or touching itself: exact ear clipping on an
        // integer grid.
        let all = std::iter::once(o).chain(owned[k].iter().copied());
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for i in all.clone() {
            for p in &pts[i] {
                for a in 0..2 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
        }
        let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        if !(ext > 0.0 && ext.is_finite()) {
            out.unfilled += 1 + owned[k].len();
            continue;
        }
        let s = GRID / ext;
        let q = |i: usize| -> Vec<(IP, u32)> {
            pts[i]
                .iter()
                .zip(&loops[i])
                .map(|(p, &x)| {
                    (
                        [
                            ((p[0] - lo[0]) * s).round() as i64,
                            ((p[1] - lo[1]) * s).round() as i64,
                        ],
                        x.raw(),
                    )
                })
                .collect()
        };
        let outer = q(o);
        let hs: Vec<Vec<(IP, u32)>> = owned[k].iter().map(|&h| q(h)).collect();
        let n: usize = outer.len() + hs.iter().map(Vec::len).sum::<usize>();
        // 64 n^2 steps for the outline and its holes together, at least
        // FILL_WORK and at most MAX_NGON_HOLES_WORK (up to 8192 vertices
        // in all), so large caps still fill. An outline the ear clipping
        // cannot finish within its allowance is left unfilled.
        let allowance = (n as u64)
            .saturating_mul(n as u64)
            .saturating_mul(64)
            .clamp(FILL_WORK, MAX_NGON_HOLES_WORK);
        let mut work = Work::new(allowance);
        let (mut tris, _) = geom::triangulate(&outer, &hs, &mut work);
        if work.over() || tris.len() + 2 < n {
            out.unfilled += 1 + owned[k].len();
            continue;
        }
        let mut unchecked = 0;
        if style.beauty || style.cut {
            let mut at: std::collections::HashMap<u32, [f64; 2]> = std::collections::HashMap::new();
            let mut err = 0.0f64;
            for i in std::iter::once(o).chain(owned[k].iter().copied()) {
                err += area2_error(mesh, &loops[i], &pts[i]);
                for (p, &x) in pts[i].iter().zip(&loops[i]) {
                    at.insert(x.raw(), *p);
                }
            }
            if style.beauty {
                beautify(&mut tris, &|v| at[&v]);
            }
            if style.cut {
                let flat: Vec<_> = tris.iter().map(|t| t.map(|v| at[&v])).collect();
                let all: Vec<&[[f64; 2]]> = std::iter::once(o)
                    .chain(owned[k].iter().copied())
                    .map(|i| &pts[i][..])
                    .collect();
                // Turned back triangles are found whatever the work.
                let m = meets.unwrap_or(Meets::Touch);
                match folds(&flat, &all, m, err, &mut steps) {
                    Some(true) => {
                        out.unfilled += 1 + owned[k].len();
                        continue;
                    }
                    Some(false) => {}
                    None => unchecked = 1,
                }
            }
        }
        let faces = add_triangles(mesh, &corners, &tris, &[]).or_else(|| {
            if !style.cut {
                return None;
            }
            let (tris, mids) = split_taken_edges(mesh, &tris);
            if mids.is_empty() {
                return None;
            }
            let faces = add_triangles(mesh, &corners, &tris, &mids);
            for &(m, _) in &mids {
                match faces {
                    Some(_) => out.new_vertices.push(VertId(m)),
                    None => {
                        let _ = mesh.delete_isolated_vertex(VertId(m));
                    }
                }
            }
            faces
        });
        match faces {
            Some(f) => {
                out.faces.extend(f);
                out.unchecked += unchecked;
            }
            None => out.unfilled += 1 + owned[k].len(),
        }
    }
    out
}

/// Twice the area of the triangles that turn clockwise. In a cap's
/// triangulation these lie on top of others: the cap folds, if it is more
/// than the outline's [`area2_error`].
fn turned_back(tris: &[[[f64; 2]; 3]]) -> f64 {
    tris.iter().map(|t| (-area2(t)).max(0.0)).sum()
}

/// Most steps (vertices or edges looked at) the fold checks of one
/// [`fill_loops`] call may take, all loops together. Loops they do not get
/// through are filled unchecked and counted.
const FOLD_WORK: u64 = 1 << 26;

/// Steps left for the fold checks.
struct Steps(u64);

impl Steps {
    fn spend(&mut self, n: usize) -> bool {
        match self.0.checked_sub(n as u64) {
            Some(left) => self.0 = left,
            None => self.0 = 0,
        }
        self.0 > 0
    }
}

/// Is the outline convex: always turning left or going straight on, and
/// only once round? It cannot fold then.
fn convex(p: &[[f64; 2]]) -> bool {
    let n = p.len();
    let dir = |k: usize| {
        let (a, b) = (p[k % n], p[(k + 1) % n]);
        [b[0] - a[0], b[1] - a[1]]
    };
    // Directions in the lower half turn: they are entered once per round.
    let low = |d: [f64; 2]| d[1] < 0.0 || (d[1] == 0.0 && d[0] < 0.0);
    let mut rounds = 0;
    for k in 0..n {
        let (d, e) = (dir(k), dir(k + 1));
        let turn = area2(&[p[k], p[(k + 1) % n], p[(k + 2) % n]]);
        if !(turn > 0.0 || (turn == 0.0 && d[0] * e[0] + d[1] * e[1] > 0.0)) {
            return false;
        }
        rounds += (low(e) && !low(d)) as usize;
    }
    rounds == 1 && (1..n - 1).all(|k| area2(&[p[0], p[k], p[k + 1]]) >= 0.0)
}

/// How the edges of one loop lie to each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meets {
    /// Never closer than rounding.
    Apart,
    /// Somewhere on top of each other within rounding.
    Touch,
    /// Two of them cross.
    Cross,
}

/// Do edges of the loop meet away from their common ends (`near`: how
/// close counts as touching)? `None` when `steps` ran out.
fn self_meets(p: &[[f64; 2]], near: f64, steps: &mut Steps) -> Option<Meets> {
    let n = p.len();
    let ends = |i: u32| (p[i as usize], p[(i as usize + 1) % n]);
    let mut order: Vec<(f64, u32)> = (0..n as u32)
        .map(|i| (ends(i).0[0].min(ends(i).1[0]), i))
        .collect();
    order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut meets = Meets::Apart;
    for (k, &(_, i)) in order.iter().enumerate() {
        let (a, b) = ends(i);
        let right = a[0].max(b[0]) + near;
        let (lo, hi) = (a[1].min(b[1]) - near, a[1].max(b[1]) + near);
        let rest = &order[k + 1..];
        let reach = rest.iter().position(|e| e.0 > right).unwrap_or(rest.len());
        if !steps.spend(reach + 1) {
            return None;
        }
        for &(_, j) in &rest[..reach] {
            let (c, d) = ends(j);
            if c[1].max(d[1]) < lo || c[1].min(d[1]) > hi {
                continue;
            }
            let apart = i.abs_diff(j);
            if apart == 1 || apart as usize == n - 1 {
                continue;
            }
            // On which side of a-b a point lies: 0 within `near`.
            let side = |a: [f64; 2], b: [f64; 2], q: [f64; 2]| -> i32 {
                let (x, y) = (b[0] - a[0], b[1] - a[1]);
                let t = x * (q[1] - a[1]) - y * (q[0] - a[0]);
                let tol = near * (x * x + y * y).sqrt();
                (t > tol) as i32 - (t < -tol) as i32
            };
            let (u, v) = (side(a, b, c), side(a, b, d));
            let (w, x) = (side(c, d, a), side(c, d, b));
            if u * v > 0 || w * x > 0 {
                continue;
            }
            if u * v < 0 && w * x < 0 {
                return Some(Meets::Cross);
            }
            meets = Meets::Touch;
        }
    }
    Some(meets)
}

/// Does a triangle larger than `err` (twice its area) lie where the loops
/// `all` do not go round exactly once? `None` when `steps` ran out.
fn covers_twice(
    tris: &[[[f64; 2]; 3]],
    all: &[&[[f64; 2]]],
    err: f64,
    steps: &mut Steps,
) -> Option<bool> {
    for t in tris.iter().filter(|t| area2(&t[..]) > err) {
        let q = [0, 1].map(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0);
        let mut turns = 0i32;
        for l in all {
            if !steps.spend(l.len()) {
                return None;
            }
            for k in 0..l.len() {
                let (a, b) = (l[k], l[(k + 1) % l.len()]);
                if (a[1] > q[1]) != (b[1] > q[1]) {
                    let left = (b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0]);
                    if b[1] > a[1] {
                        turns += (left > 0.0) as i32;
                    } else {
                        turns -= (left < 0.0) as i32;
                    }
                }
            }
        }
        if turns != 1 {
            return Some(true);
        }
    }
    Some(false)
}

/// Does the cap made of `tris` lie on top of itself, by more than `err`
/// (its loops' [`area2_error`])? `meets` is what [`self_meets`] said of its
/// outline. `None` when `steps` ran out.
fn folds(
    tris: &[[[f64; 2]; 3]],
    all: &[&[[f64; 2]]],
    meets: Meets,
    err: f64,
    steps: &mut Steps,
) -> Option<bool> {
    if turned_back(tris) > err {
        return Some(true);
    }
    match meets {
        Meets::Apart => Some(false),
        Meets::Touch => covers_twice(tris, all, err, steps),
        Meets::Cross => Some(true),
    }
}

/// Do the triangles the mesh makes of n-gon `f` over the outline `p` fold
/// ([`folds`])?
fn ngon_folds(
    mesh: &Mesh,
    f: FaceId,
    proj: &dyn Fn(Point3) -> [f64; 2],
    p: &[[f64; 2]],
    meets: Meets,
    err: f64,
    steps: &mut Steps,
) -> Option<bool> {
    let mut tris = Vec::with_capacity(p.len());
    if !mesh.triangulate_face_within(f, &mut tris, |n| steps.spend(n)) {
        return None;
    }
    let at = |h| proj(mesh.position(mesh.from_vertex(h)));
    let flat: Vec<_> = tris.iter().map(|t| t.map(at)).collect();
    folds(&flat, &[p], meets, err, steps)
}

/// The middle vertex of a cap edge, and the edge's ends.
type Middle = (u32, [u32; 2]);

/// Adds all of `tris`, or none (`None`).
fn add_triangles(
    mesh: &mut Mesh,
    corners: &CornerSources,
    tris: &[[u32; 3]],
    mids: &[Middle],
) -> Option<Vec<FaceId>> {
    let mut faces = Vec::with_capacity(tris.len());
    for t in tris {
        match mesh.add_face(&t.map(VertId::new)) {
            Ok(f) => {
                inherit_face_layers(mesh, f);
                if mids.is_empty() {
                    corners.apply(mesh, f);
                } else {
                    corners.apply_blended(mesh, f, &|v| {
                        let k = mids.binary_search_by_key(&v, |m| m.0).ok()?;
                        Some(mids[k].1.map(|e| (e, 0.5)).to_vec())
                    });
                }
                faces.push(f);
            }
            Err(_) => {
                for f in faces {
                    let _ = mesh.delete_face(f, false);
                }
                return None;
            }
        }
    }
    Some(faces)
}

/// Gives every edge of `tris` that the mesh already has, with a face on
/// that side, a vertex in its middle, and splits the triangles there.
fn split_taken_edges(mesh: &mut Mesh, tris: &[[u32; 3]]) -> (Vec<[u32; 3]>, Vec<Middle>) {
    let mut taken: Vec<[u32; 2]> = Vec::new();
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let h = mesh.find_halfedge(VertId(a), VertId(b));
            if h.is_some_and(|h| !mesh.is_boundary_halfedge(h)) {
                taken.push([a.min(b), a.max(b)]);
            }
        }
    }
    taken.sort_unstable();
    taken.dedup();
    let mids: Vec<Middle> = taken
        .iter()
        .map(|&[a, b]| {
            let m = super::util::dup_vertex(mesh, a);
            let (p, q) = (mesh.pos[a as usize], mesh.pos[b as usize]);
            mesh.pos[m as usize] = [0, 1, 2].map(|k| p[k] + (q[k] - p[k]) * 0.5);
            for (_, d) in &mut mesh.vattrs.layers {
                super::util::lerp_value(d, a as usize, b as usize, 0.5, m as usize);
            }
            if let Some(w) = &mut mesh.weights {
                let (buf, k) = super::util::blend_weights(w, &[(a, 0.5), (b, 0.5)]);
                w.set(m as usize, &buf[..k as usize]).expect("valid blend");
            }
            (m, [a, b])
        })
        .collect();
    let mid = |a: u32, b: u32| {
        taken
            .binary_search(&[a.min(b), a.max(b)])
            .ok()
            .map(|k| mids[k].0)
    };
    let mut out = Vec::with_capacity(tris.len() + 2 * mids.len());
    for &t in tris {
        let m = [mid(t[0], t[1]), mid(t[1], t[2]), mid(t[2], t[0])];
        // Turned so that a lone split edge, or the first of two, is a-b.
        let k = match m {
            [Some(_), None, Some(_)] => 2,
            _ => m.iter().position(Option::is_some).unwrap_or(0),
        };
        let [a, b, c] = [t[k], t[(k + 1) % 3], t[(k + 2) % 3]];
        match [m[k], m[(k + 1) % 3], m[(k + 2) % 3]] {
            [Some(x), Some(y), Some(z)] => {
                out.extend([[a, x, z], [b, y, x], [c, z, y], [x, y, z]]);
            }
            [Some(x), Some(y), None] => out.extend([[x, b, y], [a, x, y], [a, y, c]]),
            [Some(x), None, _] => out.extend([[a, x, c], [x, b, c]]),
            _ => out.push(t),
        }
    }
    (out, mids)
}

/// Corner values (UVs, colours) for faces added over open boundary loops,
/// as Blender's Make Face takes them from the faces around: a new face's
/// corner on a loop edge gets the value the old face across that edge has
/// at the same vertex (so each side of a UV seam keeps its side's value);
/// other corners at a loop vertex take the old face across the loop edge
/// leaving the vertex. New vertices (a grid's inside, a fan's centre)
/// blend their source vertices' values with the weights their positions
/// use. Empty, and free, when the mesh has no corner layers.
#[derive(Debug, Default)]
pub(crate) struct CornerSources {
    /// `(vertex, corner half-edge)`, sorted by vertex (first source kept).
    src: Vec<(u32, u32)>,
    /// Faces in slots below this existed before the fill (new faces are
    /// appended).
    old_faces: u32,
}

impl CornerSources {
    /// Sources for the vertices of the boundary loops through `loops`
    /// (boundary half-edges), taken before any face is added over them.
    pub(crate) fn from_loops(mesh: &Mesh, loops: impl IntoIterator<Item = HalfEdgeId>) -> Self {
        let mut src = Vec::new();
        let old_faces = mesh.face_slots() as u32;
        if mesh.cattrs.layers.is_empty() {
            return Self { src, old_faces };
        }
        for h0 in loops {
            for h in mesh.loop_halfedges(h0) {
                let t = h.twin();
                if mesh.face(t).is_some() {
                    // `next(t)` leaves `from(h)` inside the old face.
                    src.push((mesh.from_vertex(h).0, mesh.next(t).0));
                }
            }
        }
        src.sort_by_key(|&(v, _)| v);
        src.dedup_by_key(|&mut (v, _)| v);
        Self { src, old_faces }
    }

    /// Sources for loops given as vertex lists in boundary-loop order.
    pub(crate) fn from_vertex_loops(mesh: &Mesh, loops: &[Vec<VertId>]) -> Self {
        if mesh.cattrs.layers.is_empty() {
            return Self::default();
        }
        let hs = loops.iter().filter_map(|l| {
            let (a, b) = (*l.first()?, *l.get(1)?);
            mesh.vertex_outgoing(a)
                .find(|&h| mesh.is_boundary_halfedge(h) && mesh.to_vertex(h) == b)
        });
        let hs: Vec<HalfEdgeId> = hs.collect();
        Self::from_loops(mesh, hs)
    }

    fn get(&self, v: u32) -> Option<u32> {
        self.src
            .binary_search_by_key(&v, |&(x, _)| x)
            .ok()
            .map(|i| self.src[i].1)
    }

    fn is_old(&self, mesh: &Mesh, h: HalfEdgeId) -> bool {
        mesh.face(h).is_some_and(|f| f.0 < self.old_faces)
    }

    /// The source of corner `h` of a new face: the old face across `h`'s
    /// own edge, else across the edge before it (so each side of a UV seam
    /// keeps its side's value), else the vertex's source.
    fn source(&self, mesh: &Mesh, h: HalfEdgeId) -> Option<u32> {
        let t = h.twin();
        if self.is_old(mesh, t) {
            return Some(mesh.next(t).0);
        }
        let p = mesh.prev(h).twin();
        if self.is_old(mesh, p) {
            return Some(p.0);
        }
        self.get(mesh.from_vertex(h).0)
    }

    /// Sets every corner of `f` whose vertex has a source.
    pub(crate) fn apply(&self, mesh: &mut Mesh, f: FaceId) {
        if self.src.is_empty() {
            return;
        }
        let hs: Vec<HalfEdgeId> = mesh.face_halfedges(f).collect();
        for h in hs {
            if let Some(s) = self.source(mesh, h) {
                for (_, d) in &mut mesh.cattrs.layers {
                    d.copy_value(s as usize, h.index());
                }
            }
        }
    }

    /// Sets the corners of `f` at new vertices: `blend(v)` gives the
    /// source vertices and weights of vertex `v`, or `None` for vertices
    /// that have a source of their own.
    pub(crate) fn apply_blended(
        &self,
        mesh: &mut Mesh,
        f: FaceId,
        blend: &dyn Fn(u32) -> Option<Vec<(u32, f32)>>,
    ) {
        if self.src.is_empty() {
            return;
        }
        let hs: Vec<HalfEdgeId> = mesh.face_halfedges(f).collect();
        for h in hs {
            let v = mesh.from_vertex(h).0;
            if let Some(s) = self.source(mesh, h) {
                for (_, d) in &mut mesh.cattrs.layers {
                    d.copy_value(s as usize, h.index());
                }
                continue;
            }
            let Some(ws) = blend(v) else { continue };
            let dst = h.index();
            for (_, d) in &mut mesh.cattrs.layers {
                let mut acc = 0.0f32;
                for &(sv, w) in &ws {
                    let Some(s) = self.get(sv) else { continue };
                    if w <= 0.0 {
                        continue;
                    }
                    acc += w;
                    if acc == w {
                        d.copy_value(s as usize, dst);
                    } else {
                        super::util::lerp_value(d, dst, s as usize, w / acc, dst);
                    }
                }
            }
        }
    }
}

/// Copies the face layers of the face across one of `f`'s edges (the first
/// that has a face) into `f`, so a cap keeps its neighbours' material.
pub(crate) fn inherit_face_layers(mesh: &mut Mesh, f: FaceId) {
    let src = mesh
        .face_halfedges(f)
        .find_map(|h| mesh.face(h.twin()).filter(|&g| g != f));
    if let Some(g) = src {
        for (_, d) in &mut mesh.fattrs.layers {
            d.copy_value(g.index(), f.index());
        }
    }
}

/// Delaunay flips on counter-clockwise triangles `tris` (2D positions from
/// `at`): an interior edge flips when the opposite vertex of one side lies
/// inside the other side's circumcircle and the quad is convex. Edges used
/// by one triangle (the loops) never flip.
pub(crate) fn beautify(tris: &mut [[u32; 3]], at: &dyn Fn(u32) -> [f64; 2]) {
    use std::collections::HashMap;
    let key = |a: u32, b: u32| (a.min(b), a.max(b));
    let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (t, tri) in tris.iter().enumerate() {
        for k in 0..3 {
            edges
                .entry(key(tri[k], tri[(k + 1) % 3]))
                .or_default()
                .push(t);
        }
    }
    let mut queue: Vec<(u32, u32)> = edges
        .iter()
        .filter(|(_, v)| v.len() == 2)
        .map(|(k, _)| *k)
        .collect();
    queue.sort_unstable();
    let orient = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let incircle = |a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]| {
        let (ax, ay) = (a[0] - d[0], a[1] - d[1]);
        let (bx, by) = (b[0] - d[0], b[1] - d[1]);
        let (cx, cy) = (c[0] - d[0], c[1] - d[1]);
        (ax * ax + ay * ay) * (bx * cy - cx * by) - (bx * bx + by * by) * (ax * cy - cx * ay)
            + (cx * cx + cy * cy) * (ax * by - bx * ay)
    };
    let mut budget = tris.len().saturating_mul(64).max(1024);
    while let Some(e) = queue.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        let Some(ts) = edges.get(&e).filter(|v| v.len() == 2).cloned() else {
            continue;
        };
        let (t1, t2) = (ts[0], ts[1]);
        // Rotate t1 to (a, b, c) with edge a-b, t2 to (b, a, d).
        let rot = |t: [u32; 3], a: u32, b: u32| -> Option<[u32; 3]> {
            (0..3)
                .map(|k| [t[k], t[(k + 1) % 3], t[(k + 2) % 3]])
                .find(|r| r[0] == a && r[1] == b)
        };
        let (a, b) = (e.0, e.1);
        let (r1, r2) = match (rot(tris[t1], a, b), rot(tris[t2], b, a)) {
            (Some(r1), Some(r2)) => (r1, r2),
            _ => match (rot(tris[t1], b, a), rot(tris[t2], a, b)) {
                (Some(r1), Some(r2)) => (r1, r2),
                _ => continue,
            },
        };
        let (a, b, c, d) = (r1[0], r1[1], r1[2], r2[2]);
        let (pa, pb, pc, pd) = (at(a), at(b), at(c), at(d));
        let ext = [pb, pc, pd]
            .iter()
            .map(|q| (q[0] - pa[0]).abs().max((q[1] - pa[1]).abs()))
            .fold(0.0f64, f64::max);
        // Cocircular (within rounding): keep, so flips cannot cycle.
        if incircle(pa, pb, pc, pd) <= 1e-9 * ext.powi(4) {
            continue;
        }
        // Convex quad a, d, b, c: both new triangles counter-clockwise.
        if orient(pa, pd, pc) <= 0.0 || orient(pd, pb, pc) <= 0.0 {
            continue;
        }
        let n1 = [a, d, c];
        let n2 = [d, b, c];
        tris[t1] = n1;
        tris[t2] = n2;
        edges.remove(&key(a, b));
        edges.insert(key(c, d), vec![t1, t2]);
        for (x, y, from, to) in [
            (a, c, t1, t1),
            (b, c, t1, t2),
            (a, d, t2, t1),
            (b, d, t2, t2),
        ] {
            if let Some(v) = edges.get_mut(&key(x, y)) {
                for t in v.iter_mut() {
                    if *t == from {
                        *t = to;
                    }
                }
                if v.len() == 2 {
                    queue.push(key(x, y));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basis_is_right_handed() {
        for n in [
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
            normalize([0.3, -0.2, 0.9]),
        ] {
            let (u, v) = plane_basis(n);
            let c = cross(u, v);
            for k in 0..3 {
                assert!((c[k] - n[k]).abs() < 1e-6);
            }
        }
    }
}
