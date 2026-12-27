//! Edge slide and vertex slide: move vertices along the edges beside them
//! without changing the topology (Blender's Edge Slide and Vertex Slide,
//! written from its manual and from measured results: factor, Even, Flipped,
//! Clamp, Correct UVs).
//!
//! **Edge slide** takes edges forming open or closed chains (at most two at
//! a vertex). On each side of its chain a vertex has a *rail*, the way it
//! goes on that side:
//!
//! * one edge on that side: that edge;
//! * several (triangles, poles): their mean, corrected so the vertex keeps
//!   the distance of the outer ones to the chain (round an L-shaped corner
//!   this gives the offset corner);
//! * none, the chain turning inside one face: the opposite corner of a
//!   quad, the middle of a triangle's third edge, else the face's centre;
//! * at a chain's end: the edge next to the chain around the vertex.
//!
//! Factor 1 takes every vertex to the end of its rail on the positive side,
//! -1 on the other. With `even` every vertex keeps the same distance to the
//! positive neighbour loop (`flip`: the negative one), the distance the
//! chain's first vertex gets from `factor`, so the chain takes that loop's
//! shape.
//!
//! **Data.** With `carry_data` the values stored on the surface stay where
//! they are while the vertices move over it: a face corner takes the value
//! (UV, colour) its layer has at the vertex's new place, on its own side of
//! any seam; vertex layers, shape-key offsets and skin weights are
//! interpolated along the rail. Integer layers and normals are left alone.

use super::poly2::blend_vertex;
use crate::attr::{AttrData, NORMAL, TANGENT};
use crate::handles::{FaceId, HalfEdgeId, VertId};
use crate::math::{Scalar, Vec3};
use crate::mesh::{Mesh, NONE};
use std::collections::HashMap;
use std::fmt;

type V = [f64; 3];

/// Options of [`edge_slide`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeSlideOptions {
    /// How far along the rails: 1 the positive neighbour, -1 the negative
    /// one, 0 stays.
    pub factor: Scalar,
    /// Keep one distance to the neighbour loop instead of one fraction.
    pub even: bool,
    /// With `even`: follow the negative neighbour loop.
    pub flip: bool,
    /// Stop at the neighbours (default true); false slides on past them.
    pub clamp: bool,
    /// The positive side is the one lying more towards this direction.
    /// `None`: left of the chain, walked along its first half-edge and seen
    /// from outside (or the only side that has faces).
    pub toward: Option<Vec3>,
    /// Keep UVs, colours, weights and shape keys in place on the surface
    /// (default true).
    pub carry_data: bool,
}

impl Default for EdgeSlideOptions {
    fn default() -> Self {
        EdgeSlideOptions {
            factor: 0.0,
            even: false,
            flip: false,
            clamp: true,
            toward: None,
            carry_data: true,
        }
    }
}

/// Options of [`vertex_slide`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VertexSlideOptions {
    /// How far along each vertex's edge: 0 stays, 1 its other end.
    pub factor: Scalar,
    /// Move every vertex the same distance: `factor` times the first
    /// vertex's edge length.
    pub even: bool,
    /// Keep every vertex on its edge (default true).
    pub clamp: bool,
    /// As [`EdgeSlideOptions::carry_data`].
    pub carry_data: bool,
}

impl Default for VertexSlideOptions {
    fn default() -> Self {
        VertexSlideOptions {
            factor: 0.0,
            even: false,
            clamp: true,
            carry_data: true,
        }
    }
}

/// What a slide did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideResult {
    /// Vertices whose position changed, ascending.
    pub moved: Vec<VertId>,
    /// Chain vertices with nothing to slide along on the chosen side (an
    /// open border); they stayed.
    pub fixed: usize,
    /// Edge chains slid.
    pub chains: usize,
}

/// Why a slide refused (the mesh is unchanged).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlideError {
    /// No edges or vertices given.
    Empty,
    /// A handle refers to a deleted element.
    DeadElement,
    /// More than two of the edges meet at this vertex.
    Branch(VertId),
    /// The two vertices share no edge.
    NotAdjacent(VertId, VertId),
    /// The vertex is given two different target edges.
    TwoTargets(VertId),
    /// A number is not finite, or `toward` is zero.
    NotFinite,
}

impl fmt::Display for SlideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SlideError::Empty => write!(f, "nothing to slide"),
            SlideError::DeadElement => write!(f, "handle refers to a deleted element"),
            SlideError::Branch(v) => write!(
                f,
                "more than two of the edges meet at vertex {}; slide one loop at a time",
                v.0
            ),
            SlideError::NotAdjacent(a, b) => {
                write!(f, "vertices {} and {} share no edge", a.0, b.0)
            }
            SlideError::TwoTargets(v) => write!(f, "vertex {} has two targets", v.0),
            SlideError::NotFinite => write!(f, "numbers must be finite and toward non-zero"),
        }
    }
}

impl std::error::Error for SlideError {}

/// Where a vertex may go on one side: the offset to the rail's end, and the
/// edge it follows if it is one.
#[derive(Clone, Copy, Debug)]
struct Rail {
    to: V,
    edge: Option<u32>,
}

/// One vertex's move.
struct Move {
    v: u32,
    offset: V,
    /// `(outgoing half-edge, fraction)` when moving along an edge.
    along: Option<(u32, f64)>,
}

#[inline]
fn vsub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
fn vadd(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
fn vscale(a: V, s: f64) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
fn vdot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
fn vlen(a: V) -> f64 {
    vdot(a, a).sqrt()
}
fn unit(a: V) -> V {
    let l = vlen(a);
    if l > 1e-30 {
        vscale(a, 1.0 / l)
    } else {
        [0.0; 3]
    }
}
#[inline]
fn p64(m: &Mesh, v: u32) -> V {
    m.pos[v as usize].map(|x| x as f64)
}
/// Offset along outgoing half-edge `h`.
fn span(m: &Mesh, h: u32) -> V {
    vsub(
        p64(m, m.he[h as usize ^ 1].from),
        p64(m, m.he[h as usize].from),
    )
}

/// Centres of the faces with 5 or more corners seen so far: a chain can turn
/// at every corner of a face, and each centre takes a walk round all of it.
#[derive(Default)]
struct Centres(HashMap<u32, V>);

impl Centres {
    fn get(&mut self, m: &Mesh, f: u32) -> V {
        *self.0.entry(f).or_insert_with(|| {
            let (s, n) = m
                .face_vertices(FaceId(f))
                .fold(([0.0; 3], 0u32), |(s, n), v| (vadd(s, p64(m, v.0)), n + 1));
            vscale(s, 1.0 / n as f64)
        })
    }
}

/// The rail inside a face at the corner of outgoing half-edge `h`, where
/// the chain passes from one edge of the face to the next.
fn corner_rail(m: &Mesh, h: u32, centres: &mut Centres) -> Rail {
    let next = |h: u32| m.he[h as usize].next;
    let at = |h: u32| p64(m, m.he[h as usize].from);
    let (h1, h2) = (next(h), next(next(h)));
    let h3 = next(h2);
    let to = if h3 == h {
        vscale(vadd(at(h1), at(h2)), 0.5)
    } else if next(h3) == h {
        at(h2)
    } else {
        centres.get(m, m.he[h as usize].face)
    };
    Rail {
        to: vsub(to, at(h)),
        edge: None,
    }
}

/// The rail of a vertex on the side holding the edges `side` (outgoing
/// half-edges in ring order), between chain edges `first` (beside
/// `side[0]`) and `last`.
fn fan_rail(m: &Mesh, side: &[u32], first: u32, last: u32) -> Rail {
    if let [h] = side {
        return Rail {
            to: span(m, *h),
            edge: Some(*h),
        };
    }
    let mean = vscale(
        side.iter().fold([0.0; 3], |a, &h| vadd(a, span(m, h))),
        1.0 / side.len() as f64,
    );
    // Distance of each outer side edge's end to the chain edge beside it.
    let perp = |s: u32, c: u32| -> (V, f64) {
        let (s, d) = (span(m, s), unit(span(m, c)));
        let q = vsub(s, vscale(d, vdot(s, d)));
        (unit(q), vlen(q))
    };
    let (na, ha) = perp(side[0], first);
    let (nb, hb) = perp(side[side.len() - 1], last);
    let (ra, rb) = (ha - vdot(mean, na), hb - vdot(mean, nb));
    let g = vdot(na, nb);
    let fix = if g.abs() < 0.9 {
        let det = 1.0 - g * g;
        vadd(
            vscale(na, (ra - g * rb) / det),
            vscale(nb, (rb - g * ra) / det),
        )
    } else if g > 0.0 {
        vscale(unit(vadd(na, nb)), 0.5 * (ra + rb))
    } else {
        [0.0; 3]
    };
    Rail {
        to: vadd(mean, fix),
        edge: None,
    }
}

/// The rails `[left, right]` of a vertex with chain half-edges `next`
/// and/or `prev` (both outgoing).
fn rails(
    m: &Mesh,
    next: Option<u32>,
    prev: Option<u32>,
    centres: &mut Centres,
) -> [Option<Rail>; 2] {
    // The next outgoing half-edge clockwise (over the face right of `h`),
    // `None` across an open border; and counter-clockwise.
    let cw = |h: u32| {
        let t = m.he[h as usize ^ 1];
        (t.face != NONE).then_some(t.next)
    };
    let ccw = |h: u32| {
        let x = m.he[h as usize];
        (x.face != NONE).then_some(x.prev ^ 1)
    };
    let edge = |h: u32| Rail {
        to: span(m, h),
        edge: Some(h),
    };
    match (next, prev) {
        (Some(n), Some(p)) => {
            // Between the chain edges on one side, walking from `a` with
            // `step` until `b`, and from `b` backwards after a gap.
            let mut side = |a: u32, b: u32| -> Option<Rail> {
                let mut fan = Vec::new();
                let mut h = a;
                loop {
                    match cw(h) {
                        Some(x) if x == b => {
                            return Some(if fan.is_empty() {
                                // The chain turns inside the face right of
                                // `a`: its corner here is `b`'s.
                                corner_rail(m, b, centres)
                            } else {
                                fan_rail(m, &fan, a, b)
                            });
                        }
                        Some(x) => {
                            fan.push(x);
                            h = x;
                        }
                        None => break,
                    }
                }
                // An open border on this side: the edges on both its sides.
                let mut back = Vec::new();
                let mut h = b;
                while let Some(x) = ccw(h) {
                    back.push(x);
                    h = x;
                }
                back.reverse();
                fan.extend(back);
                (!fan.is_empty()).then(|| fan_rail(m, &fan, a, b))
            };
            [side(p, n), side(n, p)]
        }
        (Some(n), None) => [ccw(n).map(edge), cw(n).map(edge)],
        // Walking into the end: left and right swap.
        (None, Some(p)) => [cw(p).map(edge), ccw(p).map(edge)],
        (None, None) => [None, None],
    }
}

/// Slides the chains formed by `edges` (each given by one of its
/// half-edges, whose direction sets the chain's; see the module docs).
pub fn edge_slide(
    mesh: &mut Mesh,
    edges: &[HalfEdgeId],
    opts: &EdgeSlideOptions,
) -> Result<SlideResult, SlideError> {
    if edges.is_empty() {
        return Err(SlideError::Empty);
    }
    if !opts.factor.is_finite()
        || opts
            .toward
            .is_some_and(|t| !t.iter().all(|x| x.is_finite()) || t == [0.0; 3])
    {
        return Err(SlideError::NotFinite);
    }
    // Outgoing chain half-edges per vertex, sorted by vertex.
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(2 * edges.len());
    for &h in edges {
        if !mesh.is_halfedge_alive(h) {
            return Err(SlideError::DeadElement);
        }
        out.push((mesh.he[h.index()].from, h.0));
        out.push((mesh.he[h.index() ^ 1].from, h.0 ^ 1));
    }
    out.sort_unstable();
    out.dedup();
    if let Some(w) = out.windows(3).find(|w| w[0].0 == w[2].0) {
        return Err(SlideError::Branch(VertId(w[0].0)));
    }
    let start = |v: u32| out.partition_point(|x| x.0 < v);
    let mut seen = vec![false; out.len()];
    let mut res = SlideResult::default();
    let mut moves: Vec<Move> = Vec::new();
    let mut centres = Centres::default();
    for &h0 in edges {
        let i0 = out
            .binary_search(&(mesh.he[h0.index()].from, h0.0))
            .expect("listed above");
        if seen[i0] {
            continue;
        }
        // The chain through h0 as (vertex, next, prev) in h0's direction.
        let other = |v: u32, h: u32| -> Option<u32> {
            let i = start(v);
            [i, i + 1]
                .into_iter()
                .filter_map(|k| out.get(k))
                .find(|x| x.0 == v && x.1 != h)
                .map(|x| x.1)
        };
        let mut fwd: Vec<(u32, Option<u32>, Option<u32>)> = Vec::new();
        let first = mesh.he[h0.index()].from;
        fwd.push((first, Some(h0.0), None));
        let mut h = h0.0;
        let mut closed = false;
        loop {
            let v = mesh.he[h as usize ^ 1].from;
            let n = other(v, h ^ 1);
            if v == first {
                closed = true;
                fwd[0].2 = Some(h ^ 1);
                break;
            }
            fwd.push((v, n, Some(h ^ 1)));
            match n {
                Some(n) => h = n,
                None => break,
            }
        }
        if !closed {
            let mut back: Vec<(u32, Option<u32>, Option<u32>)> = Vec::new();
            let mut v = first;
            let mut via = h0.0;
            while let Some(p) = other(v, via) {
                match back.last_mut() {
                    None => fwd[0].2 = Some(p),
                    Some(b) => b.2 = Some(p),
                }
                v = mesh.he[p as usize ^ 1].from;
                via = p ^ 1;
                back.push((v, Some(p ^ 1), None));
            }
            back.reverse();
            back.append(&mut fwd);
            fwd = back;
        }
        for &(v, ..) in &fwd {
            let i = start(v);
            for k in i..(i + 2).min(out.len()) {
                seen[k] |= out[k].0 == v;
            }
        }
        res.chains += 1;
        let mut rs: Vec<[Option<Rail>; 2]> = fwd
            .iter()
            .map(|&(_, n, p)| rails(mesh, n, p, &mut centres))
            .collect();
        let flip_sides = match opts.toward {
            Some(t) => {
                let t = t.map(|x| x as f64);
                let s: f64 = rs
                    .iter()
                    .map(|r| {
                        let d = |x: Option<Rail>| x.map_or(0.0, |x| vdot(x.to, t));
                        d(r[0]) - d(r[1])
                    })
                    .sum();
                s < 0.0
            }
            None => rs.iter().all(|r| r[0].is_none()),
        };
        if flip_sides {
            rs.iter_mut().for_each(|r| r.swap(0, 1));
        }
        slide_chain(&fwd, &rs, first, opts, &mut moves, &mut res.fixed);
    }
    finish(mesh, moves, opts.carry_data, &mut res);
    Ok(res)
}

/// The moves of one chain. `rs[i]` is `[positive, negative]`.
fn slide_chain(
    chain: &[(u32, Option<u32>, Option<u32>)],
    rs: &[[Option<Rail>; 2]],
    first: u32,
    opts: &EdgeSlideOptions,
    moves: &mut Vec<Move>,
    fixed: &mut usize,
) {
    let clampf = |t: f64| if opts.clamp { t.clamp(-1.0, 1.0) } else { t };
    let f = clampf(opts.factor as f64);
    let len = |r: Option<Rail>| r.map_or(0.0, |r| vlen(r.to));
    // Even: the distance to the followed loop, from the first vertex.
    let near = opts.flip as usize;
    let dist = opts.even.then(|| {
        let i = chain.iter().position(|c| c.0 == first).unwrap_or(0);
        let (l, o) = (len(rs[i][near]), len(rs[i][1 - near]));
        // The factor seen from the followed side.
        let g = if opts.flip { -f } else { f };
        if g >= 0.0 {
            (1.0 - g) * l
        } else {
            l - g * o
        }
    });
    for (&(v, ..), r) in chain.iter().zip(rs) {
        let (side, t) = match dist {
            None => (usize::from(f < 0.0), f.abs()),
            Some(d) => {
                let l = len(r[near]);
                if d <= l && l > 0.0 {
                    (near, 1.0 - d / l)
                } else {
                    let o = len(r[1 - near]);
                    let t = if o > 0.0 { (d - l) / o } else { 0.0 };
                    (1 - near, if opts.clamp { t.min(1.0) } else { t })
                }
            }
        };
        let Some(r) = r[side] else {
            *fixed += usize::from(f != 0.0 || opts.even);
            continue;
        };
        if t != 0.0 {
            moves.push(Move {
                v,
                offset: vscale(r.to, t),
                along: r.edge.map(|h| (h, t)),
            });
        }
    }
}

/// Slides each vertex of `targets` along its edge to the paired vertex.
pub fn vertex_slide(
    mesh: &mut Mesh,
    targets: &[(VertId, VertId)],
    opts: &VertexSlideOptions,
) -> Result<SlideResult, SlideError> {
    if targets.is_empty() {
        return Err(SlideError::Empty);
    }
    if !opts.factor.is_finite() {
        return Err(SlideError::NotFinite);
    }
    let mut hs: Vec<(u32, u32)> = Vec::with_capacity(targets.len());
    for &(v, w) in targets {
        if !mesh.is_vertex_alive(v) || !mesh.is_vertex_alive(w) {
            return Err(SlideError::DeadElement);
        }
        let h = mesh
            .find_halfedge(v, w)
            .ok_or(SlideError::NotAdjacent(v, w))?;
        hs.push((v.0, h.0));
    }
    let dist = opts
        .even
        .then(|| opts.factor as f64 * vlen(span(mesh, hs[0].1)));
    hs.sort_unstable();
    hs.dedup();
    if let Some(w) = hs.windows(2).find(|w| w[0].0 == w[1].0) {
        return Err(SlideError::TwoTargets(VertId(w[0].0)));
    }
    let mut moves = Vec::with_capacity(hs.len());
    for (v, h) in hs {
        let s = span(mesh, h);
        let l = vlen(s);
        let mut t = match dist {
            Some(d) if l > 0.0 => d / l,
            Some(_) => 0.0,
            None => opts.factor as f64,
        };
        if opts.clamp {
            t = t.clamp(0.0, 1.0);
        }
        if t != 0.0 {
            moves.push(Move {
                v,
                offset: vscale(s, t),
                along: Some((h, t)),
            });
        }
    }
    let mut res = SlideResult::default();
    finish(mesh, moves, opts.carry_data, &mut res);
    Ok(res)
}

/// Applies the moves: layer values first (from the old shape), then the
/// positions.
fn finish(mesh: &mut Mesh, mut moves: Vec<Move>, carry: bool, res: &mut SlideResult) {
    moves.sort_by_key(|m| m.v);
    if carry && !moves.is_empty() {
        carry_values(mesh, &moves);
    }
    for m in &moves {
        let p = mesh.pos[m.v as usize];
        let q: [f32; 3] = std::array::from_fn(|k| (p[k] as f64 + m.offset[k]) as f32);
        if q != p {
            mesh.pos[m.v as usize] = q;
            res.moved.push(VertId(m.v));
        }
    }
}

/// The corner of outgoing half-edge `h`, seen as an affine frame: weights
/// `(next corner, previous corner)` that reach offset `d` in its face.
fn affine(m: &Mesh, h: u32, d: V) -> (f64, f64) {
    let a = span(m, h);
    let b = span(m, m.he[h as usize].prev ^ 1);
    let (aa, ab, bb) = (vdot(a, a), vdot(a, b), vdot(b, b));
    let det = aa * bb - ab * ab;
    if det <= 1e-10 * aa * bb || det <= 0.0 {
        return (0.0, 0.0);
    }
    let (da, db) = (vdot(d, a), vdot(d, b));
    ((da * bb - db * ab) / det, (db * aa - da * ab) / det)
}

/// Up to three `(corner, weight)` terms of a new corner value.
type Recipe = [(u32, f64); 3];

/// Writes the values the moved vertices and their corners get (see the
/// module docs), all read from the shape and layers before the moves.
fn carry_values(mesh: &mut Mesh, moves: &[Move]) {
    // Corner layers. UVs go on straight where the move leaves the corner's
    // face; colours and other values stay in the range they come from.
    let mut layers = std::mem::take(&mut mesh.cattrs.layers);
    let mut recipes: Vec<(u32, Recipe)> = Vec::new();
    for (name, data) in &mut layers {
        if matches!(data, AttrData::I32(_)) || name == NORMAL || name == TANGENT {
            continue;
        }
        recipes.clear();
        for mv in moves {
            corner_recipes(mesh, data, mv, &mut recipes);
        }
        macro_rules! vecs {
            ($d:ident, $n:literal, $inside:literal) => {{
                let new: Vec<[f32; $n]> = recipes
                    .iter()
                    .map(|(_, r)| {
                        let mut c = [0.0f64; $n];
                        let (mut lo, mut hi) = ([f32::INFINITY; $n], [f32::NEG_INFINITY; $n]);
                        for &(s, w) in r {
                            if w != 0.0 {
                                for k in 0..$n {
                                    let x = $d[s as usize][k];
                                    c[k] += w * x as f64;
                                    lo[k] = lo[k].min(x);
                                    hi[k] = hi[k].max(x);
                                }
                            }
                        }
                        let mut c = c.map(|x| x as f32);
                        if $inside {
                            for k in 0..$n {
                                c[k] = c[k].max(lo[k]).min(hi[k]);
                            }
                        }
                        c
                    })
                    .collect();
                for ((h, _), x) in recipes.iter().zip(new) {
                    $d[*h as usize] = x;
                }
            }};
        }
        match data {
            AttrData::F32(d) => {
                let new: Vec<f32> = recipes
                    .iter()
                    .map(|(_, r)| {
                        let used = || r.iter().filter(|x| x.1 != 0.0);
                        let s: f64 = used().map(|&(s, w)| w * d[s as usize] as f64).sum();
                        let of = |f: fn(f32, f32) -> f32, a: f32| {
                            used().fold(a, |a, x| f(a, d[x.0 as usize]))
                        };
                        (s as f32)
                            .max(of(f32::min, f32::INFINITY))
                            .min(of(f32::max, f32::NEG_INFINITY))
                    })
                    .collect();
                for ((h, _), x) in recipes.iter().zip(new) {
                    d[*h as usize] = x;
                }
            }
            AttrData::Vec2(d) => vecs!(d, 2, false),
            AttrData::Vec3(d) => vecs!(d, 3, true),
            AttrData::Vec4(d) => vecs!(d, 4, true),
            AttrData::I32(_) => {}
        }
    }
    mesh.cattrs.layers = layers;
    // Vertex layers and weights, from a copy of the sources (a source may
    // be moving too).
    if mesh.vattrs.layers.is_empty() && mesh.weights.is_none() {
        return;
    }
    let srcs: Vec<(Vec<u32>, Vec<f64>)> = moves
        .iter()
        .map(|mv| {
            let to = |h: u32| mesh.he[h as usize ^ 1].from;
            match mv.along {
                Some((h, t)) => {
                    let t = t.clamp(0.0, 1.0);
                    (vec![mv.v, to(h)], vec![1.0 - t, t])
                }
                None => match host(mesh, mv) {
                    Some((h, a, b)) => {
                        let (a, b) = (a.max(0.0), b.max(0.0));
                        let s = (a + b).max(1.0);
                        let (a, b) = (a / s, b / s);
                        let p = to(mesh.he[h as usize].prev ^ 1);
                        (vec![mv.v, to(h), p], vec![1.0 - a - b, a, b])
                    }
                    None => (vec![mv.v], vec![1.0]),
                },
            }
        })
        .collect();
    // Blend into scratch slots appended behind the vertices, then copy.
    let n = mesh.v_he.len();
    let keep: Vec<(String, AttrData)> = mesh
        .vattrs
        .layers
        .iter()
        .filter(|(n, d)| n == NORMAL || n == TANGENT || matches!(d, AttrData::I32(_)))
        .cloned()
        .collect();
    let m = moves.len();
    for (_, d) in &mut mesh.vattrs.layers {
        d.resize(n + m);
    }
    if let Some(w) = &mut mesh.weights {
        w.resize(n + m);
    }
    for (i, (vs, ws)) in srcs.iter().enumerate() {
        blend_vertex(mesh, (n + i) as u32, vs, ws);
    }
    for (i, mv) in moves.iter().enumerate() {
        for (_, d) in &mut mesh.vattrs.layers {
            d.copy_value(n + i, mv.v as usize);
        }
        if let Some(w) = &mut mesh.weights {
            let x = w.get(n + i).to_vec();
            w.set(mv.v as usize, &x).expect("a valid blend");
        }
    }
    for (_, d) in &mut mesh.vattrs.layers {
        d.resize(n);
    }
    if let Some(w) = &mut mesh.weights {
        w.resize(n);
    }
    for (name, d) in keep {
        mesh.vattrs.insert(&name, d);
    }
}

/// The corner at `mv.v` whose face the move runs into, with its affine
/// weights: the one it lies deepest inside.
fn host(m: &Mesh, mv: &Move) -> Option<(u32, f64, f64)> {
    let mut best: Option<(f64, (u32, f64, f64))> = None;
    for h in m.vertex_outgoing(VertId(mv.v)) {
        if m.he[h.index()].face == NONE {
            continue;
        }
        let (a, b) = affine(m, h.0, mv.offset);
        let s = a.min(b);
        // (0, 0) is a degenerate corner.
        if (a, b) != (0.0, 0.0) && best.as_ref().is_none_or(|x| s > x.0) {
            best = Some((s, (h.0, a, b)));
        }
    }
    best.map(|b| b.1)
}

fn corner_recipes(m: &Mesh, data: &AttrData, mv: &Move, out: &mut Vec<(u32, Recipe)>) {
    let nil = (0u32, 0.0);
    // Corners the move runs through, with the value it gives them.
    let mut lead: [Option<(u32, Recipe)>; 2] = [None, None];
    match mv.along {
        Some((h, t)) => {
            let g = h ^ 1;
            if m.he[h as usize].face != NONE {
                lead[0] = Some((h, [(h, 1.0 - t), (m.he[h as usize].next, t), nil]));
            }
            if m.he[g as usize].face != NONE {
                let c = m.he[g as usize].next;
                lead[1] = Some((c, [(c, 1.0 - t), (g, t), nil]));
            }
        }
        None => {
            if let Some((h, a, b)) = host(m, mv) {
                let x = m.he[h as usize];
                lead[0] = Some((h, [(h, 1.0 - a - b), (x.next, a), (x.prev, b)]));
            }
        }
    }
    for h in m.vertex_outgoing(VertId(mv.v)) {
        let h = h.0;
        let x = m.he[h as usize];
        if x.face == NONE {
            continue;
        }
        // The lead corner itself first, then one on the same side of every
        // seam at this vertex; across a seam, the corner's own face goes on
        // straight.
        let r = lead
            .iter()
            .flatten()
            .find(|l| l.0 == h)
            .or_else(|| {
                lead.iter()
                    .flatten()
                    .find(|l| data.values_equal(l.0 as usize, h as usize))
            })
            .map(|l| l.1)
            .unwrap_or_else(|| {
                let (a, b) = affine(m, h, mv.offset);
                [(h, 1.0 - a - b), (x.next, a), (x.prev, b)]
            });
        out.push((h, r));
    }
}

#[cfg(test)]
mod tests;
