//! Triangulate faces, and join triangle pairs back into quads.
//!
//! [`triangulate_faces`] splits every chosen face with more than three
//! corners into triangles:
//!
//! * **Quads** ([`QuadMethod`]): `Fixed` cuts along corners 0-2,
//!   `FixedAlternate` along 1-3, `ShortestDiagonal` / `LongestDiagonal`
//!   pick by 3D length, and `Beauty` picks the cut whose two triangles have
//!   the larger smallest interior angle, never one that turns a triangle
//!   away from the quad's (Newell) normal when the other cut does not (so
//!   a non-convex "dart" quad is always cut through its reflex corner).
//!   Ties go to 0-2.
//! * **N-gons** ([`NgonMethod`]): `Clip` is ear clipping in the plane of
//!   the face's Newell normal (a fan for convex polygons); `Beauty` starts
//!   from the clipped triangles and flips inner diagonals (Lawson flips)
//!   while a flip keeps both triangles facing the polygon normal and raises
//!   the pair's smallest angle, so its smallest angle is never below
//!   `Clip`'s.
//!
//! Every triangle keeps the face layers of its source face and the corner
//! layers of the source corner at each vertex. Only original polygon edges
//! keep their seam marks; new diagonals are never seams. A flat face whose
//! outline does not cross itself gets no reversed triangle, whichever way its
//! corners line up; if it touches itself, some have no area. Not so: `Fixed`,
//! `FixedAlternate` and the two diagonal lengths, which cut a quad as they say; a quad that is bent, or bent
//! by rounding far from the origin; `Beauty`'s flips on a bent face; and a
//! polygon that is too much work to split once more (some of those with over
//! 64 corners whose outline touches itself). [`TriangulateResult::folded`]
//! counts the polygons in which one is left.
//!
//! [`tris_to_quads`] does the opposite: it joins pairs of adjacent triangles
//! into quads, best pairs first. A pair is a candidate when the angle
//! between the two triangle normals is within
//! [`TrisToQuadsOptions::face_threshold_deg`], the quad is strictly convex
//! in its own plane, its worst corner is within
//! [`TrisToQuadsOptions::shape_threshold_deg`] of a right angle, and no
//! respected delimiter (seam, sharp corner normals or sharp edge, material, UVs, colours)
//! separates the two triangles.
//!
//! Both ops leave the mesh untouched (handles stay valid) when there is
//! nothing to do; otherwise they rebuild it with vertices in their old
//! order and faces in source-face order, and return maps from old handles
//! to new ones. All arithmetic is deterministic (no platform trig).

use super::rebuild::{rebuild, soup_of, Soup, Src};
use crate::attr::{AttrData, AttrDomain, COLOR0, MATERIAL, NORMAL, UV0};
use crate::handles::{FaceId, HalfEdgeId, VertId};
use crate::math::{cross, dot, length, sub, Point3, Vec3};
use crate::mesh::triangles::{plane_axes, settle_quad, turn, turn_call, Rule};
use crate::mesh::{BuildReport, Mesh, NONE};
use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_2, PI};

/// How [`triangulate_faces`] splits a quad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum QuadMethod {
    /// The cut whose triangles have the larger smallest angle, avoiding a
    /// cut that flips a triangle (non-convex quads); ties cut 0-2.
    #[default]
    Beauty,
    /// Always cut along corners 0-2.
    Fixed,
    /// Always cut along corners 1-3.
    FixedAlternate,
    /// The shorter diagonal (3D length; ties cut 0-2).
    ShortestDiagonal,
    /// The longer diagonal (3D length; ties cut 0-2).
    LongestDiagonal,
}

/// How [`triangulate_faces`] splits a polygon with five or more corners.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NgonMethod {
    /// Ear clipping, then edge flips inside the polygon that raise the
    /// smallest angle.
    #[default]
    Beauty,
    /// Ear clipping in the plane of the face normal.
    Clip,
}

/// What [`triangulate_faces`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TriangulateResult {
    /// For each old vertex slot, the vertex it became (`None` if it was
    /// deleted before the call).
    pub vertex_map: Vec<Option<VertId>>,
    /// For each old face slot, the first new face made from it (the face
    /// itself when it was not split; `None` if it was deleted before the
    /// call or dropped as degenerate).
    pub face_map: Vec<Option<FaceId>>,
    /// Every triangle made from a split face, in output order.
    pub new_faces: Vec<FaceId>,
    /// Number of faces split.
    pub triangulated: usize,
    /// How many of them, of those with over four corners, have a triangle that
    /// lies reversed over others: their outline crosses itself, or touches
    /// itself and has too many corners, or they are bent that far. (Not told
    /// where a session of 0.7.1 or older is replayed.)
    pub folded: usize,
}

/// Settings for [`tris_to_quads`]. Thresholds are in degrees, valid
/// `0..=180` (clamped).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrisToQuadsOptions {
    /// Largest angle between the two triangle normals (default 40).
    pub face_threshold_deg: f32,
    /// Largest deviation of any quad corner from 90 degrees (default 40).
    pub shape_threshold_deg: f32,
    /// Keep pairs apart whose corner `uv0` values differ across the shared
    /// edge (default false).
    pub respect_uvs: bool,
    /// Keep pairs apart across marked seams (default true).
    pub respect_seams: bool,
    /// Keep pairs apart across a hard shading edge (default true): a
    /// marked sharp edge, a flat face next to a smooth one, or corner
    /// `normal` values that differ across the shared edge.
    pub respect_sharp: bool,
    /// Keep pairs apart whose face `material` differs (default true).
    pub respect_materials: bool,
    /// Keep pairs apart whose corner `color0` values differ across the
    /// shared edge (default false).
    pub respect_colors: bool,
}

impl Default for TrisToQuadsOptions {
    fn default() -> Self {
        TrisToQuadsOptions {
            face_threshold_deg: 40.0,
            shape_threshold_deg: 40.0,
            respect_uvs: false,
            respect_seams: true,
            respect_sharp: true,
            respect_materials: true,
            respect_colors: false,
        }
    }
}

/// What [`tris_to_quads`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrisToQuadsResult {
    /// For each old vertex slot, the vertex it became (`None` if it was
    /// deleted before the call).
    pub vertex_map: Vec<Option<VertId>>,
    /// For each old face slot, the face it became (both triangles of a
    /// joined pair map to their quad; `None` if deleted before the call).
    pub face_map: Vec<Option<FaceId>>,
    /// Number of quads made.
    pub joined: usize,
    /// The quads made, in output order.
    pub new_faces: Vec<FaceId>,
}

/// Relative slack for diagonal-length ties.
const LEN_TIE: f32 = 1e-6;
/// Angle slack (radians) for Beauty ties.
const ANGLE_TIE: f32 = 1e-6;
/// Smallest gain (radians) of the pair's smallest angle for a Lawson flip.
const FLIP_GAIN: f32 = 1e-5;

/// Splits the given faces (all faces when `None`; dead or out-of-range
/// ids are ignored) that have more than three corners into triangles; see
/// the module docs for the methods. Other faces keep their corners as they
/// are. The mesh is rebuilt (handles renumbered; use the result's maps)
/// unless no face needed splitting, in which case it is untouched.
pub fn triangulate_faces(
    mesh: &mut Mesh,
    faces: Option<&[FaceId]>,
    quad: QuadMethod,
    ngon: NgonMethod,
) -> TriangulateResult {
    let mut pick = selection(mesh, faces);
    for f in mesh.faces() {
        if pick[f.index()] && mesh.face_degree(f) <= 3 {
            pick[f.index()] = false;
        }
    }
    let triangulated = pick.iter().filter(|&&p| p).count();
    if triangulated == 0 {
        let (vertex_map, face_map) = identity_maps(mesh);
        return TriangulateResult {
            vertex_map,
            face_map,
            new_faces: Vec::new(),
            triangulated: 0,
            folded: 0,
        };
    }
    let (mut soup, vid) = soup_of(mesh, |_| false);
    let mut split: Vec<bool> = Vec::with_capacity(mesh.num_faces() * 2);
    let mut corners: Vec<u32> = Vec::new();
    let mut pts: Vec<Point3> = Vec::new();
    let mut tris: Vec<[u32; 3]> = Vec::new();
    let (mut pool, mut folded) = (EXACT_POOL, 0);
    let from = |h: u32| mesh.from_vertex(HalfEdgeId::new(h)).index();
    for f in mesh.faces() {
        corners.clear();
        corners.extend(mesh.face_halfedges(f).map(|h| h.raw()));
        if !pick[f.index()] {
            for &h in &corners {
                soup.corner(vid[from(h)], Src::copy(h), h);
            }
            soup.face(f.raw());
            split.push(false);
            continue;
        }
        pts.clear();
        pts.extend(corners.iter().map(|&h| mesh.pos[from(h)]));
        let n = mesh.face_newell(f);
        tris.clear();
        folded += split_polygon(&pts, n, quad, ngon, &mut pool, &mut tris) as usize;
        let m = corners.len() as u32;
        for t in &tris {
            for k in 0..3 {
                let (i, j) = (t[k], t[(k + 1) % 3]);
                let h = corners[i as usize];
                let edge = if j == (i + 1) % m { h } else { NONE };
                soup.corner(vid[from(h)], Src::copy(h), edge);
            }
            soup.face(f.raw());
            split.push(true);
        }
    }
    let (out, rep) = rebuild(mesh, &soup);
    let (vertex_map, face_map) = maps(mesh, &vid, &soup, &rep);
    let new_faces = rep
        .face_origin
        .iter()
        .enumerate()
        .filter(|&(_, &sf)| split[sf as usize])
        .map(|(nf, _)| FaceId::new(nf as u32))
        .collect();
    *mesh = out;
    TriangulateResult {
        vertex_map,
        face_map,
        new_faces,
        triangulated,
        folded,
    }
}

/// A join candidate: the pair's shared edge seen from the lower face.
struct Pair {
    score: f32,
    edge: u32,
    lo: u32,
    hi: u32,
    /// Half-edge of the shared edge inside `lo`.
    diag: u32,
}

/// Joins pairs of adjacent triangles among the given faces (all faces when
/// `None`; dead or out-of-range ids are ignored) into quads, best pairs
/// first; see the module docs and [`TrisToQuadsOptions`]. Each quad takes
/// the place (in face order) and the face layers of the lower face id of
/// its pair, and follows that triangle's winding. The mesh is rebuilt
/// (handles renumbered; use the result's maps) unless nothing joined, in
/// which case it is untouched.
pub fn tris_to_quads(
    mesh: &mut Mesh,
    faces: Option<&[FaceId]>,
    opts: &TrisToQuadsOptions,
) -> TrisToQuadsResult {
    let mut pick = selection(mesh, faces);
    for f in mesh.faces() {
        if pick[f.index()] && mesh.face_degree(f) != 3 {
            pick[f.index()] = false;
        }
    }
    let deg = |x: f32| {
        if x.is_nan() {
            0.0
        } else {
            x.clamp(0.0, 180.0) * (PI / 180.0)
        }
    };
    let (thr_face, thr_shape) = (deg(opts.face_threshold_deg), deg(opts.shape_threshold_deg));
    let corner_layer = |on: bool, name: &str| {
        if on {
            mesh.attr(AttrDomain::Corner, name)
        } else {
            None
        }
    };
    let uv = corner_layer(opts.respect_uvs, UV0);
    let col = corner_layer(opts.respect_colors, COLOR0);
    let nrm = corner_layer(opts.respect_sharp, NORMAL);
    let mat = if opts.respect_materials {
        mesh.attr(AttrDomain::Face, MATERIAL)
            .and_then(AttrData::as_i32)
    } else {
        None
    };
    let p = |h: HalfEdgeId| mesh.pos[mesh.from_vertex(h).index()];
    let mut pairs: Vec<Pair> = Vec::new();
    for e in mesh.edges() {
        let h0 = HalfEdgeId::new(2 * e.raw());
        let (Some(fa), Some(fb)) = (mesh.face(h0), mesh.face(h0.twin())) else {
            continue;
        };
        if fa == fb || !pick[fa.index()] || !pick[fb.index()] {
            continue;
        }
        let (lo, hi, hd) = if fa < fb {
            (fa, fb, h0)
        } else {
            (fb, fa, h0.twin())
        };
        let t = hd.twin();
        let (hn, tn, tp) = (mesh.next(hd), mesh.next(t), mesh.prev(t));
        // lo = (a, b, c), hi = (b, a, d); the quad is (a, d, b, c).
        let hc = mesh.prev(hd);
        if mesh.from_vertex(hc) == mesh.from_vertex(tp) {
            continue;
        }
        if opts.respect_seams && mesh.is_seam(e) {
            continue;
        }
        // Sharp edges and flat-vs-smooth faces are hard shading edges too.
        if opts.respect_sharp
            && (mesh.is_sharp(e) || crate::ops::is_flat(mesh, lo) != crate::ops::is_flat(mesh, hi))
        {
            continue;
        }
        if let Some(m) = mat {
            if m[lo.index()] != m[hi.index()] {
                continue;
            }
        }
        // Corners at a: hd (lo) and tn (hi); at b: hn (lo) and t (hi).
        let differs = |d: Option<&AttrData>, tol: f32| {
            d.is_some_and(|d| {
                !corner_close(d, hd.index(), tn.index(), tol)
                    || !corner_close(d, hn.index(), t.index(), tol)
            })
        };
        if differs(uv, 1e-6) || differs(col, 1e-6) || differs(nrm, 1e-4) {
            continue;
        }
        let (pa, pb, pc, pd) = (p(hd), p(hn), p(hc), p(tp));
        let n_lo = cross(sub(pb, pa), sub(pc, pa));
        let n_hi = cross(sub(pa, pb), sub(pd, pb));
        if length(n_lo) == 0.0 || length(n_hi) == 0.0 {
            continue;
        }
        let normal_angle = angle_between(n_lo, n_hi);
        if normal_angle > thr_face {
            continue;
        }
        let Some(shape) = quad_shape_error(&[pa, pd, pb, pc]) else {
            continue;
        };
        if shape > thr_shape {
            continue;
        }
        let part = |x: f32, thr: f32| if thr > 0.0 { x / thr } else { 0.0 };
        pairs.push(Pair {
            score: part(normal_angle, thr_face) + part(shape, thr_shape),
            edge: e.raw(),
            lo: lo.raw(),
            hi: hi.raw(),
            diag: hd.raw(),
        });
    }
    pairs.sort_by(|x, y| x.score.total_cmp(&y.score).then(x.edge.cmp(&y.edge)));
    // partner[f] = the other face of f's pair; diag[f] = the lower face's
    // shared half-edge.
    let nf = mesh.face_slots();
    let mut partner = vec![NONE; nf];
    let mut diag = vec![NONE; nf];
    let mut joined = 0usize;
    for pr in &pairs {
        if partner[pr.lo as usize] != NONE || partner[pr.hi as usize] != NONE {
            continue;
        }
        partner[pr.lo as usize] = pr.hi;
        partner[pr.hi as usize] = pr.lo;
        diag[pr.lo as usize] = pr.diag;
        joined += 1;
    }
    if joined == 0 {
        let (vertex_map, face_map) = identity_maps(mesh);
        return TrisToQuadsResult {
            vertex_map,
            face_map,
            joined: 0,
            new_faces: Vec::new(),
        };
    }
    let (mut soup, vid) = soup_of(mesh, |_| false);
    let mut is_quad: Vec<bool> = Vec::with_capacity(mesh.num_faces());
    let from = |h: HalfEdgeId| mesh.from_vertex(h).index();
    for f in mesh.faces() {
        let fi = f.index();
        let other = partner[fi];
        if other != NONE && diag[fi] == NONE {
            continue; // the higher face of a pair: emitted with the lower one
        }
        for h in mesh.face_halfedges(f) {
            if h.raw() == diag[fi] {
                let t = h.twin();
                let (tn, tp) = (mesh.next(t), mesh.prev(t));
                soup.corner(vid[from(h)], Src::copy(h.raw()), tn.raw());
                soup.corner(vid[from(tp)], Src::copy(tp.raw()), tp.raw());
            } else {
                soup.corner(vid[from(h)], Src::copy(h.raw()), h.raw());
            }
        }
        soup.face(f.raw());
        is_quad.push(other != NONE);
    }
    let (out, rep) = rebuild(mesh, &soup);
    let (vertex_map, mut face_map) = maps(mesh, &vid, &soup, &rep);
    for f in 0..nf {
        if partner[f] != NONE && diag[f] == NONE {
            face_map[f] = face_map[partner[f] as usize];
        }
    }
    let new_faces = rep
        .face_origin
        .iter()
        .enumerate()
        .filter(|&(_, &sf)| is_quad[sf as usize])
        .map(|(nf, _)| FaceId::new(nf as u32))
        .collect();
    *mesh = out;
    TrisToQuadsResult {
        vertex_map,
        face_map,
        joined,
        new_faces,
    }
}

// ----- shared helpers ------------------------------------------------------

/// Per face slot: chosen and alive.
fn selection(mesh: &Mesh, faces: Option<&[FaceId]>) -> Vec<bool> {
    let mut pick = vec![false; mesh.face_slots()];
    match faces {
        None => {
            for f in mesh.faces() {
                pick[f.index()] = true;
            }
        }
        Some(fs) => {
            for &f in fs {
                if mesh.is_face_alive(f) {
                    pick[f.index()] = true;
                }
            }
        }
    }
    pick
}

fn identity_maps(mesh: &Mesh) -> (Vec<Option<VertId>>, Vec<Option<FaceId>>) {
    let vm = (0..mesh.vertex_slots() as u32)
        .map(|v| {
            mesh.is_vertex_alive(VertId::new(v))
                .then_some(VertId::new(v))
        })
        .collect();
    let fm = (0..mesh.face_slots() as u32)
        .map(|f| mesh.is_face_alive(FaceId::new(f)).then_some(FaceId::new(f)))
        .collect();
    (vm, fm)
}

/// Old vertex and face slots -> new handles through a rebuild's report
/// (the first output element made from each).
fn maps(
    mesh: &Mesh,
    vid: &[u32],
    soup: &Soup,
    rep: &BuildReport,
) -> (Vec<Option<VertId>>, Vec<Option<FaceId>>) {
    let mut first = vec![NONE; soup.pos.len()];
    for (nv, &o) in rep.vertex_origin.iter().enumerate() {
        if first[o as usize] == NONE {
            first[o as usize] = nv as u32;
        }
    }
    let vertex_map = vid
        .iter()
        .map(|&s| {
            if s == NONE || first[s as usize] == NONE {
                None
            } else {
                Some(VertId::new(first[s as usize]))
            }
        })
        .collect();
    let mut face_map = vec![None; mesh.face_slots()];
    for (nf, &sf) in rep.face_origin.iter().enumerate() {
        let old = soup.fsrc[sf as usize] as usize;
        if face_map[old].is_none() {
            face_map[old] = Some(FaceId::new(nf as u32));
        }
    }
    (vertex_map, face_map)
}

/// True if corner values `a` and `b` agree within `tol` per component.
fn corner_close(d: &AttrData, a: usize, b: usize, tol: f32) -> bool {
    fn close<const N: usize>(x: &[f32; N], y: &[f32; N], tol: f32) -> bool {
        x.iter().zip(y).all(|(p, q)| p == q || (p - q).abs() <= tol)
    }
    match d {
        AttrData::F32(v) => close(&[v[a]], &[v[b]], tol),
        AttrData::Vec2(v) => close(&v[a], &v[b], tol),
        AttrData::Vec3(v) => close(&v[a], &v[b], tol),
        AttrData::Vec4(v) => close(&v[a], &v[b], tol),
        AttrData::I32(v) => v[a] == v[b],
    }
}

/// Angle in radians between two vectors (portable `atan2`; 0 if either is
/// zero).
fn angle_between(a: Vec3, b: Vec3) -> f32 {
    let c = length(cross(a, b));
    let d = dot(a, b);
    if c == 0.0 && d == 0.0 {
        0.0
    } else {
        libm::atan2f(c, d)
    }
}

/// Interior angle at `p` of the triangle (p, a, b).
fn corner_angle(p: Point3, a: Point3, b: Point3) -> f32 {
    angle_between(sub(a, p), sub(b, p))
}

/// Smallest interior angle of triangle (a, b, c).
fn min_angle(a: Point3, b: Point3, c: Point3) -> f32 {
    corner_angle(a, b, c)
        .min(corner_angle(b, c, a))
        .min(corner_angle(c, a, b))
}

/// True if triangle (a, b, c) faces along `n` (strictly).
fn faces_along(a: Point3, b: Point3, c: Point3, n: Vec3) -> bool {
    dot(cross(sub(b, a), sub(c, a)), n) > 0.0
}

/// Worst |corner angle - 90 degrees| of quad `q` (radians), or `None` if it
/// is degenerate or not strictly convex in its own (Newell) plane.
fn quad_shape_error(q: &[Point3; 4]) -> Option<f32> {
    let o = q[0];
    let mut n = [0.0f32; 3];
    for i in 0..4 {
        let a = sub(q[i], o);
        let b = sub(q[(i + 1) % 4], o);
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    if length(n) == 0.0 {
        return None;
    }
    let mut worst = 0.0f32;
    for i in 0..4 {
        let (prev, cur, next) = (q[(i + 3) % 4], q[i], q[(i + 1) % 4]);
        if dot(cross(sub(cur, prev), sub(next, cur)), n) <= 0.0 {
            return None;
        }
        worst = worst.max((corner_angle(cur, prev, next) - FRAC_PI_2).abs());
    }
    Some(worst)
}

// ----- splitting one polygon -------------------------------------------------

/// Triangles (local corner indices, counter-clockwise about `n`) of the
/// polygon `pts` with Newell normal `n`. Whether one is left that lies
/// reversed over others (not told of quads). `pool`: see [`EXACT_POOL`].
fn split_polygon(
    pts: &[Point3],
    n: Vec3,
    quad: QuadMethod,
    ngon: NgonMethod,
    pool: &mut u64,
    out: &mut Vec<[u32; 3]>,
) -> bool {
    let m = pts.len();
    if m < 4 {
        if m == 3 {
            out.push([0, 1, 2]);
        }
        return false;
    }
    if m == 4 {
        let alt = quad_uses_alternate(pts, n, quad);
        if alt {
            out.extend([[1, 2, 3], [1, 3, 0]]);
        } else {
            out.extend([[0, 1, 2], [0, 2, 3]]);
        }
        return false;
    }
    let (u, v, sign) = plane_axes(n);
    let p2: Vec<[f32; 2]> = pts.iter().map(|q| [q[u], q[v] * sign]).collect();
    let steps = ear_clip_steps(&p2, out);
    let flips = ngon == NgonMethod::Beauty && m <= MAX_FLIP_CORNERS;
    let mut clipped = if flips { out.clone() } else { Vec::new() };
    let mut flips_left = (m * m).max(16);
    if flips {
        flips_left -= lawson_flips(pts, n, out, flips_left);
    }
    if !any_reversed(&p2, out) || Rule::keeps_reversed() {
        return false;
    }
    // Split once more with exact signs, if it was the clipping, with the
    // work that is left of [`triangulate_work`] and the pool. It stays as it
    // was if that runs out or finds nothing: the outline crosses itself.
    if !flips || any_reversed(&p2, &clipped) {
        let Some(tris) = clip_within(&p2, steps, pool).1 else {
            return any_folded(pts, n, &p2, out);
        };
        out.clone_from(&tris);
        clipped = tris;
        if flips {
            lawson_flips(pts, n, out, flips_left);
        }
    }
    // On a flat face a flip can still turn a hair-thin triangle.
    if flips && any_reversed(&p2, out) && is_flat(pts, n) {
        *out = clipped;
    }
    any_folded(pts, n, &p2, out)
}

/// [`split_exact`] for a polygon on which [`ear_clip_steps`] took
/// `steps`: all steps together, and the triangles if it finished. At most
/// [`CLIP_WORK_FACTOR`] `m²`; what is over it comes out of `pool`, up to
/// [`EXACT_WORK_FACTOR`] `m²`.
fn clip_within(p2: &[[f32; 2]], steps: u64, pool: &mut u64) -> (u64, Option<Vec<[u32; 3]>>) {
    let m = p2.len() as u64;
    let own = (CLIP_WORK_FACTOR * m * m).saturating_sub(steps);
    let left = (own + *pool).min(EXACT_WORK_FACTOR * m * m);
    let mut tris = Vec::with_capacity(p2.len() - 2);
    // (A test and the turn to the next take two steps per corner and one.)
    let (more, done) = split_exact(p2, &mut |s| s + 2 * m < left, &mut tris);
    *pool = pool.saturating_sub(more.saturating_sub(own));
    (steps + more, done.then_some(tris))
}

fn any_reversed(p2: &[[f32; 2]], tris: &[[u32; 3]]) -> bool {
    tris.iter().any(|t| {
        let [a, b, c] = t.map(|i| p2[i as usize]);
        turn(a, b, c) < 0.0
    })
}

/// Whether one of `tris` is reversed, and by more than rounding makes also
/// along `n` (as `Mesh::crossed_outlines` judges).
fn any_folded(pts: &[Point3], n: Vec3, p2: &[[f32; 2]], tris: &[[u32; 3]]) -> bool {
    tris.iter().any(|t| {
        let [a, b, c] = t.map(|i| pts[i as usize]);
        any_reversed(p2, std::slice::from_ref(t))
            && dot(cross(sub(b, a), sub(c, a)), n) < -1e-4 * dot(n, n)
    })
}

/// Whether `pts` lie in the plane of `n` but for their rounding.
fn is_flat(pts: &[Point3], n: Vec3) -> bool {
    let size = pts.iter().flatten().fold(0.0f32, |s, x| s.max(x.abs()));
    let off = 8.0 * f32::EPSILON * size * length(n);
    pts.iter().all(|&q| dot(sub(q, pts[0]), n).abs() <= off)
}

/// N-gons with more corners than this are not refined by `Beauty`'s
/// Lawson flips (their cost grows with the square of the corners); they
/// keep the ear-clipped (or fan) triangles.
pub const MAX_FLIP_CORNERS: usize = 4096;

fn cross2(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// `cross2` in f64 (exact differences of the f32 inputs).
fn cross2d(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f64 {
    let d = |x: f32, y: f32| x as f64 - y as f64;
    d(b[0], a[0]) * d(c[1], a[1]) - d(b[1], a[1]) * d(c[0], a[0])
}

/// The corner to fan the polygon `p2` (counter-clockwise) from, if a fan
/// is a valid triangulation with no zero-area triangle: no corner turns
/// back by more than about 0.6 degrees (f32 rounding makes the corners of
/// a fine circle wobble around straight), and every fan triangle is
/// strictly counter-clockwise (in f64). Corner 0 when it works (so a
/// strictly convex polygon fans from 0), else the corner whose two
/// neighbours turn most: a fan's thinnest triangles sit next to its apex,
/// and a straight corner there would give zero area. O(m).
fn fan_apex(p2: &[[f32; 2]]) -> Option<usize> {
    let m = p2.len();
    let at = |i: usize| p2[i % m];
    let len = |a: [f32; 2], b: [f32; 2]| {
        let (x, y) = (b[0] as f64 - a[0] as f64, b[1] as f64 - a[1] as f64);
        (x * x + y * y).sqrt()
    };
    let mut turn = vec![0.0f64; m];
    for (i, t) in turn.iter_mut().enumerate() {
        let (a, b, c) = (at(i + m - 1), at(i), at(i + 1));
        *t = cross2d(a, b, c);
        if *t < -1e-2 * len(a, b) * len(b, c) {
            return None;
        }
    }
    let fans_from = |k: usize| (1..m - 1).all(|i| cross2d(at(k), at(k + i), at(k + i + 1)) > 0.0);
    if fans_from(0) {
        return Some(0);
    }
    let k = (0..m)
        .max_by(|&x, &y| {
            let sx = turn[(x + m - 1) % m].min(turn[(x + 1) % m]);
            let sy = turn[(y + m - 1) % m].min(turn[(y + 1) % m]);
            sx.total_cmp(&sy).then(y.cmp(&x))
        })
        .expect("m >= 3");
    fans_from(k).then_some(k)
}

/// Rough work of triangulating face `f` with `ngon` (in corner-pair
/// visits): `m` for triangles, quads and polygons that fan cleanly,
/// `4 m²` for others (ear clipping, a bound on its steps), plus `m²` for
/// `Beauty`'s flips up to
/// [`MAX_FLIP_CORNERS`] corners. For budgets: one pass over the corners,
/// nothing allocated per corner beyond their 2D projection.
pub fn triangulate_work(mesh: &Mesh, f: FaceId, ngon: NgonMethod) -> u64 {
    let m = mesh.face_degree(f) as u64;
    if m <= 4 {
        return m;
    }
    let (u, v, sign) = plane_axes(mesh.face_newell(f));
    let p2: Vec<[f32; 2]> = mesh
        .face_vertices(f)
        .map(|x| {
            let q = mesh.pos[x.index()];
            [q[u], q[v] * sign]
        })
        .collect();
    let mut w = if fan_apex(&p2).is_some() {
        m
    } else {
        CLIP_WORK_FACTOR.saturating_mul(m).saturating_mul(m)
    };
    if ngon == NgonMethod::Beauty && m as usize <= MAX_FLIP_CORNERS {
        w = w.saturating_add(m.saturating_mul(m));
    }
    w
}

/// Whether quad `p` is cut along 1-3 (else 0-2).
fn quad_uses_alternate(p: &[Point3], n: Vec3, quad: QuadMethod) -> bool {
    let (p0, p1, p2, p3) = (p[0], p[1], p[2], p[3]);
    match quad {
        QuadMethod::Fixed => false,
        QuadMethod::FixedAlternate => true,
        QuadMethod::ShortestDiagonal => {
            let (la, lb) = (length(sub(p2, p0)), length(sub(p3, p1)));
            lb < la * (1.0 - LEN_TIE)
        }
        QuadMethod::LongestDiagonal => {
            let (la, lb) = (length(sub(p2, p0)), length(sub(p3, p1)));
            lb > la * (1.0 + LEN_TIE)
        }
        QuadMethod::Beauty => {
            let a_ok = faces_along(p0, p1, p2, n) && faces_along(p0, p2, p3, n);
            let b_ok = faces_along(p1, p2, p3, n) && faces_along(p1, p3, p0, n);
            let alt = match (a_ok, b_ok) {
                (true, false) => false,
                (false, true) => true,
                _ => {
                    let ma = min_angle(p0, p1, p2).min(min_angle(p0, p2, p3));
                    let mb = min_angle(p1, p2, p3).min(min_angle(p1, p3, p0));
                    mb > ma + ANGLE_TIE
                }
            };
            !settle_quad([p0, p1, p2, p3], n, !alt)
        }
    }
}

/// Bound on the steps of [`ear_clip_steps`] for a polygon that does not fan,
/// per corner squared, one that is clipped again included (see there).
pub(crate) const CLIP_WORK_FACTOR: u64 = 4;

/// Splits `p2` (counter-clockwise) by rounded signs: a fan when one is valid
/// with no zero-area triangle (see `fan_apex`), else [`clip`], which clips
/// the current corner when a full turn finds no ear (degenerate polygons), so
/// it always ends. Returns its steps (corner visits: ear tests count the
/// ring corners they look at, scan moves count one). At most `m` for a
/// fan, else at most [`CLIP_WORK_FACTOR`] `m²`: ear flags are computed once
/// (≤ m²), then only the two neighbours of each clipped ear are tested
/// again (≤ m² in all); the scan for the next flagged ear takes at most
/// one turn of the ring per clip (≤ m²/2 in all), and when a full turn
/// finds no flag (a stale flag in a degenerate polygon) every flag is
/// recomputed once per polygon (≤ m², plus one more turn) before the
/// current corner is clipped anyway.
fn ear_clip_steps(p2: &[[f32; 2]], out: &mut Vec<[u32; 3]>) -> u64 {
    let m = p2.len();
    // A fan only when every fan triangle has positive area (see
    // fan_apex). Others are clipped, and a straight corner is never an ear.
    if let Some(k) = fan_apex(p2) {
        let k = k as u32;
        let mm = m as u32;
        for i in 1..mm - 1 {
            out.push([k, (k + i) % mm, (k + i + 1) % mm]);
        }
        return m as u64;
    }
    m as u64 + clip(p2, None, out).0
}

/// Splits `p2` (counter-clockwise) with exact signs so that no triangle is
/// reversed: [`clip`], and where that finds no ear, [`search`]. Returns the
/// steps, and whether there is such a split; also stops once `go`, told the
/// steps so far, says no.
pub(crate) fn split_exact(
    p2: &[[f32; 2]],
    go: &mut dyn FnMut(u64) -> bool,
    out: &mut Vec<[u32; 3]>,
) -> (u64, bool) {
    let (mut steps, mut done) = clip(p2, Some(&mut *go), out);
    if !done {
        out.clear();
        done = search(p2, &mut steps, go, out);
    }
    (steps, done)
}

/// Most steps of [`split_exact`] for one face, per corner squared.
pub(crate) const EXACT_WORK_FACTOR: u64 = 16;

/// Steps that all faces of one [`triangulate_faces`] together, in their order,
/// may take in [`split_exact`] beyond what [`triangulate_work`] counts.
const EXACT_POOL: u64 = 1 << 24;

/// Most corners of an outline that [`search`] takes: that is under 3 million
/// steps, and it notes two bits per pair of them (16 KB).
pub(crate) const MAX_SEARCH_CORNERS: usize = 256;

/// Finds triangles of `p2` of which none is reversed, some without area, if
/// there are any: an outline that touches itself needs such, and a clipped ear
/// can lie outside of it or leave a rest that has none. Such triangles cover
/// every point as often as the outline winds round it: if two overlap, it
/// winds twice there, so it crosses itself, and they are refused.
///
/// The part from corner `i` to `j` is split by the first corner `k` between
/// them that turns left or lies in line and leaves two parts that can be
/// split. What is known of a part is noted, so none is looked at twice: at
/// most `m³/6` steps, and `m²` for the triangles and their overlaps.
#[cold]
fn search(
    p2: &[[f32; 2]],
    steps: &mut u64,
    go: &mut dyn FnMut(u64) -> bool,
    out: &mut Vec<[u32; 3]>,
) -> bool {
    const YES: u64 = 1;
    const NO: u64 = 2;
    let m = p2.len();
    if m > MAX_SEARCH_CORNERS {
        return false;
    }
    let mut notes = vec![0u64; m * m / 32 + 1];
    let slot = |i: usize, j: usize| ((i * m + j) / 32, (i * m + j) % 32 * 2);
    let known = |notes: &[u64], i: usize, j: usize| {
        let (at, shift) = slot(i, j);
        if j - i < 2 {
            YES
        } else {
            (notes[at] >> shift) & 3
        }
    };
    let turns = |i: usize, k: usize, j: usize| turn_call(p2[i], p2[k], p2[j]) >= 0.0;
    // Parts under way: from, to, the corner between, and whether it fits.
    let mut parts = vec![(0, m - 1, 1, false)];
    while let Some((i, j, k, fits)) = parts.pop() {
        let (at, shift) = slot(i, j);
        if k == j {
            notes[at] |= NO << shift;
            continue;
        }
        if !fits {
            if !go(*steps) {
                return false;
            }
            *steps += 1;
        }
        let half = [(i, k), (k, j)].map(|(a, b)| (known(&notes, a, b), a, b));
        if half.iter().any(|h| h.0 == NO) || !(fits || turns(i, k, j)) {
            parts.push((i, j, k + 1, false));
        } else if let Some(&(_, a, b)) = half.iter().find(|h| h.0 != YES) {
            parts.push((i, j, k, true));
            parts.push((a, b, a + 1, false));
        } else {
            notes[at] |= YES << shift;
        }
    }
    if known(&notes, 0, m - 1) != YES {
        return false;
    }
    let mut parts = vec![(0, m - 1)];
    while let Some((i, j)) = parts.pop() {
        if j - i < 2 {
            continue;
        }
        let good = |a, b| known(&notes, a, b) == YES;
        // The same corner as above.
        let Some(k) = (i + 1..j).find(|&k| good(i, k) && good(k, j) && turns(i, k, j)) else {
            return false;
        };
        if !go(*steps) {
            return false;
        }
        *steps += (k - i) as u64;
        out.push([i as u32, k as u32, j as u32]);
        parts.extend([(k, j), (i, k)]);
    }
    let corners = |t: &[u32; 3]| t.map(|i| p2[i as usize]);
    let solid: Vec<_> = out
        .iter()
        .map(corners)
        .filter(|t| turn_call(t[0], t[1], t[2]) > 0.0)
        .collect();
    // Apart if all of one lies on the outer side of a side of the other.
    let outside = |s: &[[f32; 2]; 3], t: &[[f32; 2]; 3]| {
        (0..3).any(|k| t.iter().all(|&q| turn_call(s[k], s[(k + 1) % 3], q) <= 0.0))
    };
    for (n, s) in solid.iter().enumerate() {
        for t in &solid[..n] {
            if !go(*steps) {
                return false;
            }
            *steps += 1;
            if !outside(s, t) && !outside(t, s) {
                return false;
            }
        }
    }
    true
}

/// Clips the ears of `p2` (counter-clockwise) in the order of its corners.
/// Returns the steps, and whether every triangle was an ear.
///
/// Without `go` it uses rounded signs, and clips what it finds. With `go`
/// they are exact, and it stops when a turn finds no ear, which no outline has
/// that neither crosses nor touches itself: a corner on a diagonal counts as
/// inside the ear, so what is left is such an outline again. It also stops
/// once `go`, told the steps so far before each test of a corner, says no.
pub(crate) fn clip(
    p2: &[[f32; 2]],
    mut go: Option<&mut dyn FnMut(u64) -> bool>,
    out: &mut Vec<[u32; 3]>,
) -> (u64, bool) {
    let m = p2.len();
    let exact = go.is_some();
    let mut stop = false;
    let mut steps = 0u64;
    let side = |a, b, c| {
        if exact {
            turn_call(a, b, c)
        } else {
            f64::from(cross2(a, b, c))
        }
    };
    // Whether ring corner `ib` is an ear: it turns left and no other ring
    // corner lies in (or on) its triangle.
    let mut is_ear = |ring: &[u32], ib: usize, steps: &mut u64, stop: &mut bool| -> bool {
        let r = ring.len();
        if let Some(go) = &mut go {
            *stop = *stop || !go(*steps);
            if *stop {
                return false;
            }
        }
        let (ia, ic) = ((ib + r - 1) % r, (ib + 1) % r);
        let (a, b, c) = (
            p2[ring[ia] as usize],
            p2[ring[ib] as usize],
            p2[ring[ic] as usize],
        );
        *steps += 1;
        if side(a, b, c) <= 0.0 {
            return false;
        }
        for (k, &rk) in ring.iter().enumerate() {
            if k == ia || k == ib || k == ic {
                continue;
            }
            *steps += 1;
            let q = p2[rk as usize];
            if q == a || q == b || q == c {
                continue;
            }
            if side(a, b, q) >= 0.0 && side(b, c, q) >= 0.0 && side(c, a, q) >= 0.0 {
                return false;
            }
        }
        true
    };
    let mut ring: Vec<u32> = (0..m as u32).collect();
    let mut ear: Vec<bool> = (0..m)
        .map(|k| is_ear(&ring, k, &mut steps, &mut stop))
        .collect();
    let mut i = 0usize;
    let mut misses = 0usize;
    let mut recomputed = false;
    while ring.len() > 3 {
        if stop {
            return (steps, false);
        }
        let r = ring.len();
        let ib = i % r;
        let forced = !exact && misses >= r && recomputed;
        if misses >= r && (exact || !recomputed) {
            // A full turn without a flagged ear: refresh every flag once
            // (or until no ear is left).
            recomputed = true;
            misses = 0;
            for (k, e) in ear.iter_mut().enumerate() {
                *e = is_ear(&ring, k, &mut steps, &mut stop);
            }
            if exact && !ear.contains(&true) {
                return (steps, false);
            }
            continue;
        }
        if ear[ib] || forced {
            let (ia, ic) = ((ib + r - 1) % r, (ib + 1) % r);
            out.push([ring[ia], ring[ib], ring[ic]]);
            ring.remove(ib);
            ear.remove(ib);
            misses = 0;
            let r = ring.len();
            if r > 3 {
                // The clipped ear's two neighbours changed; the others
                // keep their flags.
                let left = if ib == 0 { r - 1 } else { ib - 1 };
                let right = ib % r;
                ear[left] = is_ear(&ring, left, &mut steps, &mut stop);
                ear[right] = is_ear(&ring, right, &mut steps, &mut stop);
            }
            i = if ib == 0 { 0 } else { ib - 1 };
        } else {
            steps += 1;
            i = (i + 1) % r;
            misses += 1;
        }
    }
    out.push([ring[0], ring[1], ring[2]]);
    let [a, b, c] = [0, 1, 2].map(|k| p2[ring[k] as usize]);
    (steps, exact && turn_call(a, b, c) >= 0.0)
}

/// The corner of triangle `t` after the directed edge `a -> b`.
fn third(t: [u32; 3], a: u32, b: u32) -> Option<u32> {
    (0..3)
        .find(|&k| t[k] == a && t[(k + 1) % 3] == b)
        .map(|k| t[(k + 2) % 3])
}

/// Lawson flips of the inner diagonals of a polygon's triangulation: a
/// diagonal flips when both new triangles face along `n` and the pair's
/// smallest angle grows by more than [`FLIP_GAIN`]. At most `max_flips`;
/// returns how many.
fn lawson_flips(pts: &[Point3], n: Vec3, tris: &mut [[u32; 3]], max_flips: usize) -> usize {
    let m = pts.len() as u32;
    let mut owner: BTreeMap<(u32, u32), usize> = BTreeMap::new();
    for (ti, t) in tris.iter().enumerate() {
        for k in 0..3 {
            owner.insert((t[k], t[(k + 1) % 3]), ti);
        }
    }
    let is_diag = |a: u32, b: u32| b != (a + 1) % m && a != (b + 1) % m;
    let mut stack: Vec<(u32, u32)> = owner
        .keys()
        .filter(|&&(a, b)| a < b && is_diag(a, b) && owner.contains_key(&(b, a)))
        .copied()
        .collect();
    stack.reverse();
    let mut flips = 0usize;
    let p = |i: u32| pts[i as usize];
    while let Some((a, b)) = stack.pop() {
        if flips >= max_flips {
            break;
        }
        let (Some(&t1), Some(&t2)) = (owner.get(&(a, b)), owner.get(&(b, a))) else {
            continue;
        };
        if t1 == t2 {
            continue;
        }
        let (Some(c), Some(d)) = (third(tris[t1], a, b), third(tris[t2], b, a)) else {
            continue;
        };
        if c == d || owner.contains_key(&(c, d)) || owner.contains_key(&(d, c)) {
            continue;
        }
        let (pa, pb, pc, pd) = (p(a), p(b), p(c), p(d));
        if !(faces_along(pa, pd, pc, n) && faces_along(pd, pb, pc, n)) {
            continue;
        }
        let old = min_angle(pa, pb, pc).min(min_angle(pb, pa, pd));
        let new = min_angle(pa, pd, pc).min(min_angle(pd, pb, pc));
        if new <= old + FLIP_GAIN {
            continue;
        }
        owner.remove(&(a, b));
        owner.remove(&(b, a));
        tris[t1] = [a, d, c];
        tris[t2] = [d, b, c];
        for (x, y, t) in [
            (a, d, t1),
            (d, c, t1),
            (c, a, t1),
            (d, b, t2),
            (b, c, t2),
            (c, d, t2),
        ] {
            owner.insert((x, y), t);
        }
        flips += 1;
        for (x, y) in [(a, d), (d, b), (b, c), (c, a)] {
            if is_diag(x, y) {
                stack.push((x.min(y), x.max(y)));
            }
        }
    }
    flips
}

#[cfg(test)]
mod tests;
