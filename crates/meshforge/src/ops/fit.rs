//! Fitting one surface to another, for garments, hair and placed parts.
//!
//! - [`shrinkwrap`] moves vertices onto a target surface (its closest point,
//!   or the first hit of a ray along the vertex normal), plus an offset
//!   along the target's normal. Topology is kept; the report says how far
//!   vertices moved and which faces turned over.
//! - [`FitTarget::nearest`] finds the closest surface point and its normal
//!   (the command API's `snap_to_surface` places a whole part with it).
//! - [`poke_through`] says where a garment and a body pass through each
//!   other: garment vertices inside the body (or closer to it than a
//!   clearance), and garment/body triangle pairs that cross.
//!
//! Two kinds of normals. The offset uses smooth normals: each triangle
//! corner's normal averages the faces around that vertex that lie within
//! [`CREASE_DEG`] of the corner's own face, interpolated across the
//! triangle, so an offset shell over a smooth body is smooth and one over a
//! box keeps flat sides. Inside/outside tests use the angle-weighted
//! pseudo-normal of the closest feature (face, edge or vertex), which gives
//! the right sign for any point near a closed surface (Bærentzen and Aanæs,
//! "Signed distance computation using the angle weighted pseudonormal",
//! IEEE TVCG 2005).
//!
//! All closest-point queries run the point-triangle test in `f64`
//! ([`Bvh::closest_point_f64`]), and angles go through `libm`, so results
//! are deterministic and identical on native and wasm32.

use std::collections::HashMap;

use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;
use crate::weights::bvh::{Bvh, PointHit};
use crate::{FaceId, VertId};

/// Faces meeting at more than this angle (degrees) keep separate offset
/// normals (a box's sides stay flat; a body stays smooth).
pub const CREASE_DEG: f32 = 60.0;
/// Most smoothing passes [`shrinkwrap`] accepts.
pub const MAX_SMOOTH: u32 = 100;
/// Most flipped face ids a [`ShrinkwrapReport`] lists.
pub const MAX_LISTED_FLIPS: usize = 8;
/// Most crossing points [`poke_through`] keeps to pick samples from.
const CROSSING_POOL: usize = 4096;
/// Triangles probed by the self-intersection count of [`shrinkwrap`].
const SELF_CHECK_TRIANGLES: usize = 1 << 18;
/// Default most triangle pairs [`poke_through`] tests for crossings.
pub const MAX_PAIR_TESTS: usize = 20_000_000;

/// A closest point (or ray hit) on a [`FitTarget`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SurfacePoint {
    /// The point on the surface.
    pub point: Point3,
    /// Smooth unit normal there (for offsets).
    pub normal: Vec3,
    /// Triangle index in the target's triangle list.
    pub tri: u32,
    /// Barycentric coordinates in that triangle.
    pub bary: [f32; 3],
    /// Distance from the query point.
    pub dist: f32,
}

/// A target surface prepared for fitting queries: the live triangles of a
/// mesh with a BVH, smooth corner normals and pseudo-normals.
#[derive(Clone, Debug)]
pub struct FitTarget {
    pos: Vec<Point3>,
    tris: Vec<[u32; 3]>,
    bvh: Bvh,
    /// Smooth (creased) unit normal per triangle corner.
    corner_n: Vec<[Vec3; 3]>,
    /// Unit face normal per triangle.
    face_n: Vec<Vec3>,
    /// Angle-weighted pseudo-normal per vertex.
    vert_pn: Vec<Vec3>,
    /// Sum of the adjacent triangles' unit normals per edge (sorted pair),
    /// and how many triangles use the edge.
    edges: HashMap<(u32, u32), (Vec3, u32)>,
    diag: f32,
}

impl FitTarget {
    /// Prepares `m` (its live faces, triangulated). `None` if it has no
    /// faces.
    pub fn new(m: &Mesh) -> Option<FitTarget> {
        let mut map = vec![u32::MAX; m.vertex_slots()];
        let mut pos = Vec::with_capacity(m.num_vertices());
        for v in m.vertices() {
            map[v.index()] = pos.len() as u32;
            pos.push(m.positions()[v.index()]);
        }
        let tris: Vec<[u32; 3]> = m
            .to_triangles()
            .into_iter()
            .map(|t| t.map(|i| map[i as usize]))
            .collect();
        Self::from_triangles(pos, tris)
    }

    /// Prepares a triangle list. `None` if it is empty.
    pub fn from_triangles(pos: Vec<Point3>, tris: Vec<[u32; 3]>) -> Option<FitTarget> {
        if tris.is_empty() {
            return None;
        }
        let face_n: Vec<Vec3> = tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| pos[i as usize]);
                normalize(cross(sub(b, a), sub(c, a)))
            })
            .collect();
        // Triangles around each vertex (CSR).
        let mut start = vec![0u32; pos.len() + 1];
        for t in &tris {
            for &v in t {
                start[v as usize + 1] += 1;
            }
        }
        for i in 0..pos.len() {
            start[i + 1] += start[i];
        }
        let mut fill = start.clone();
        let mut ring = vec![0u32; tris.len() * 3];
        for (ti, t) in tris.iter().enumerate() {
            for &v in t {
                ring[fill[v as usize] as usize] = ti as u32;
                fill[v as usize] += 1;
            }
        }
        let corner_angle = |ti: usize, k: usize| -> f32 {
            let t = tris[ti];
            let p = pos[t[k] as usize];
            let e1 = normalize(sub(pos[t[(k + 1) % 3] as usize], p));
            let e2 = normalize(sub(pos[t[(k + 2) % 3] as usize], p));
            libm::acosf(dot(e1, e2).clamp(-1.0, 1.0))
        };
        let mut vert_pn = vec![[0.0f32; 3]; pos.len()];
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let w = corner_angle(ti, k);
                let v = t[k] as usize;
                vert_pn[v] = add(vert_pn[v], scale(face_n[ti], w));
            }
        }
        let cos_crease = libm::cosf(CREASE_DEG.to_radians());
        let mut corner_n = vec![[[0.0f32; 3]; 3]; tris.len()];
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let v = t[k] as usize;
                let mut n = [0.0f32; 3];
                for &tj in &ring[start[v] as usize..start[v + 1] as usize] {
                    let tj = tj as usize;
                    if dot(face_n[tj], face_n[ti]) >= cos_crease {
                        let kj = tris[tj].iter().position(|&x| x as usize == v).unwrap_or(0);
                        n = add(n, scale(face_n[tj], corner_angle(tj, kj)));
                    }
                }
                let n = normalize(n);
                corner_n[ti][k] = if n == [0.0; 3] { face_n[ti] } else { n };
            }
        }
        for n in &mut vert_pn {
            *n = normalize(*n);
        }
        let mut edges: HashMap<(u32, u32), (Vec3, u32)> = HashMap::with_capacity(tris.len() * 2);
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let e = edges.entry((a.min(b), a.max(b))).or_insert(([0.0; 3], 0));
                e.0 = add(e.0, face_n[ti]);
                e.1 += 1;
            }
        }
        let bvh = Bvh::new(&pos, &tris);
        let diag = crate::math::Aabb::from_points(pos.iter().copied())
            .map_or(1.0, |b| length(b.size()).max(f32::MIN_POSITIVE));
        Some(FitTarget {
            pos,
            tris,
            bvh,
            corner_n,
            face_n,
            vert_pn,
            edges,
            diag,
        })
    }

    /// Bounding-box diagonal of the target.
    pub fn diagonal(&self) -> f32 {
        self.diag
    }

    /// True if every edge is used by exactly two triangles (no holes, no
    /// non-manifold edges), so inside/outside is well defined.
    pub fn is_closed(&self) -> bool {
        self.edges.values().all(|e| e.1 == 2)
    }

    fn surface_point(&self, tri: u32, point: Point3, bary: [f32; 3], dist: f32) -> SurfacePoint {
        let cn = &self.corner_n[tri as usize];
        let mut n = [0.0f32; 3];
        for k in 0..3 {
            n = add(n, scale(cn[k], bary[k]));
        }
        let n = normalize(n);
        SurfacePoint {
            point,
            normal: if n == [0.0; 3] {
                self.face_n[tri as usize]
            } else {
                n
            },
            tri,
            bary,
            dist,
        }
    }

    fn hit(&self, h: PointHit) -> SurfacePoint {
        self.surface_point(h.tri, h.point, h.bary, h.dist2.max(0.0).sqrt())
    }

    /// The closest surface point to `p`.
    pub fn nearest(&self, p: Point3) -> Option<SurfacePoint> {
        self.bvh
            .closest_point_f64(p, f32::INFINITY)
            .map(|h| self.hit(h))
    }

    /// The nearest surface point along the line through `p` with direction
    /// `dir` (either way), or `None` if the line misses the surface.
    pub fn along(&self, p: Point3, dir: Vec3) -> Option<SurfacePoint> {
        let d = normalize(dir);
        if d == [0.0; 3] {
            return None;
        }
        let fwd = self.bvh.intersect_closest(p, d, 0.0, f32::INFINITY);
        let back = self
            .bvh
            .intersect_closest(p, scale(d, -1.0), 0.0, f32::INFINITY);
        let (h, s) = match (fwd, back) {
            (Some(f), Some(b)) if b.t < f.t => (b, -1.0),
            (Some(f), _) => (f, 1.0),
            (None, Some(b)) => (b, -1.0),
            (None, None) => return None,
        };
        let point = add(p, scale(d, s * h.t));
        Some(self.surface_point(h.tri, point, h.bary, h.t))
    }

    /// Which coordinates of `bary` are zero (the point is on the opposite
    /// edge; two zeros: on a vertex).
    fn zeros(bary: [f32; 3]) -> Vec<usize> {
        const EPS: f32 = 1e-5;
        (0..3).filter(|&k| bary[k] <= EPS).collect()
    }

    /// The direction to offset a point placed at `sp` (found from the query
    /// point `p`). Inside a face: the smooth normal. On an edge or a vertex
    /// (a crease or corner the query point lies beyond): from the surface
    /// towards `p` when `p` is outside, so an offset shell rounds the crease
    /// instead of bunching vertices on it or leaving a gap; the feature's
    /// pseudo-normal when `p` is inside or on the surface.
    pub fn offset_direction(&self, p: Point3, sp: &SurfacePoint) -> Vec3 {
        if Self::zeros(sp.bary).is_empty() {
            return sp.normal;
        }
        let pn = self.pseudo_normal(sp.tri, sp.bary);
        let d = sub(p, sp.point);
        let l = length(d);
        if l > self.diag * 1e-6 && dot(d, pn) > 0.0 {
            scale(d, 1.0 / l)
        } else {
            pn
        }
    }

    /// Unit pseudo-normal of the feature of triangle `tri` that the
    /// barycentric point `bary` lies on (face, edge or vertex).
    fn pseudo_normal(&self, tri: u32, bary: [f32; 3]) -> Vec3 {
        let t = self.tris[tri as usize];
        let zero = Self::zeros(bary);
        match zero.len() {
            1 => {
                let k = zero[0];
                let (a, b) = (t[(k + 1) % 3], t[(k + 2) % 3]);
                match self.edges.get(&(a.min(b), a.max(b))) {
                    Some(e) if normalize(e.0) != [0.0; 3] => normalize(e.0),
                    _ => self.face_n[tri as usize],
                }
            }
            2 => {
                let k = (0..3).find(|k| !zero.contains(k)).unwrap_or(0);
                let n = self.vert_pn[t[k] as usize];
                if n == [0.0; 3] {
                    self.face_n[tri as usize]
                } else {
                    n
                }
            }
            _ => self.face_n[tri as usize],
        }
    }

    /// Signed distance from `p` to the surface (positive outside, along the
    /// front of the faces) and the closest point.
    pub fn signed_distance(&self, p: Point3) -> Option<(f32, SurfacePoint)> {
        let h = self.bvh.closest_point_f64(p, f32::INFINITY)?;
        let sp = self.hit(h);
        let n = self.pseudo_normal(h.tri, h.bary);
        let s = if dot(sub(p, sp.point), n) < 0.0 {
            -1.0
        } else {
            1.0
        };
        Some((s * sp.dist, sp))
    }

    /// Number of triangles.
    pub fn num_triangles(&self) -> usize {
        self.tris.len()
    }

    /// The closest surface point to `p` with the outward pseudo-normal of
    /// the feature it lies on (the shrinkwrap modifier's inside test).
    #[cfg(feature = "modifiers")]
    pub(crate) fn nearest_with_side(&self, p: Point3) -> Option<(Point3, u32, [f32; 3], Vec3)> {
        let h = self.bvh.closest_point_f64(p, f32::INFINITY)?;
        Some((h.point, h.tri, h.bary, self.pseudo_normal(h.tri, h.bary)))
    }

    /// The first surface hit along the ray `o + t·d` (`d` unit) with
    /// `0 <= t <= t_max`, as (point, triangle, barycentrics, pseudo-normal),
    /// or `None` if it misses or the first hit is culled: `cull_front`
    /// refuses a hit on a face's front side (its normal against the ray),
    /// `cull_back` one on its back side. A culled hit blocks the ray (the
    /// faces behind it are not tried), as Blender's shrinkwrap modifier does.
    #[cfg(feature = "modifiers")]
    pub(crate) fn ray_first(
        &self,
        o: Point3,
        d: Vec3,
        t_max: f32,
        cull_front: bool,
        cull_back: bool,
    ) -> Option<(Point3, u32, [f32; 3], Vec3, f32)> {
        let h = self.bvh.intersect_closest(o, d, 0.0, t_max)?;
        let front = dot(self.face_n[h.tri as usize], d) < 0.0;
        if (front && cull_front) || (!front && cull_back) {
            return None;
        }
        let point = add(o, scale(d, h.t));
        Some((point, h.tri, h.bary, self.pseudo_normal(h.tri, h.bary), h.t))
    }

    /// The smooth normal at barycentrics `bary` of triangle `tri`: the
    /// angle-weighted vertex normals interpolated (no crease), unit; the
    /// face normal where they cancel.
    #[cfg(feature = "modifiers")]
    pub(crate) fn smooth_normal(&self, tri: u32, bary: [f32; 3]) -> Vec3 {
        let t = self.tris[tri as usize];
        let mut n = [0.0f32; 3];
        for k in 0..3 {
            n = add(n, scale(self.vert_pn[t[k] as usize], bary[k]));
        }
        let n = normalize(n);
        if n == [0.0; 3] {
            self.face_n[tri as usize]
        } else {
            n
        }
    }
}

/// How [`shrinkwrap`] finds each vertex's place on the target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WrapMode {
    /// The closest surface point.
    #[default]
    Nearest,
    /// The nearest hit along the vertex's own normal, either way; vertices
    /// whose normal line misses the target stay where they are.
    Project,
}

/// Options of [`shrinkwrap`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShrinkwrapOptions {
    /// Distance kept from the target, along its smooth normal (negative
    /// goes inside).
    pub offset: f32,
    /// How each vertex finds its place.
    pub mode: WrapMode,
    /// Relaxation passes after wrapping (at most [`MAX_SMOOTH`]): each moves
    /// every wrapped interior vertex halfway to the mean of its neighbours,
    /// then back onto the offset surface (by closest point), which evens
    /// out vertices bunched by the projection. Border vertices (of open
    /// meshes) only re-snap.
    pub smooth: u32,
}

/// What [`shrinkwrap`] did.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct ShrinkwrapReport {
    /// Vertices whose position changed.
    pub moved: usize,
    /// Largest distance a vertex moved.
    pub max_displacement: f32,
    /// [`WrapMode::Project`]: vertices whose normal line missed the target
    /// (left in place).
    pub missed: usize,
    /// Faces whose normal turned by more than 90 degrees.
    pub flipped: usize,
    /// Up to [`MAX_LISTED_FLIPS`] of their ids, lowest first.
    pub flipped_faces: Vec<u32>,
    /// Faces around the moved vertices left with (near) zero area.
    pub degenerate: usize,
    /// Crossing face pairs of the object the wrap added (self-intersection
    /// count after minus before; see [`super::self_intersections`]).
    pub self_intersections: usize,
}

/// Moves vertices `verts` of `m` onto `target` (see [`WrapMode`]), offset
/// along the target's smooth normal. Topology, attributes and every other
/// vertex are left alone.
pub fn shrinkwrap(
    m: &mut Mesh,
    target: &FitTarget,
    verts: &[VertId],
    opts: &ShrinkwrapOptions,
) -> ShrinkwrapReport {
    let mut rep = ShrinkwrapReport::default();
    let mut verts: Vec<VertId> = verts
        .iter()
        .copied()
        .filter(|&v| m.is_vertex_alive(v))
        .collect();
    verts.sort_unstable_by_key(|v| v.raw());
    verts.dedup();
    if verts.is_empty() {
        return rep;
    }
    let orig: Vec<Point3> = m.positions().to_vec();
    // Faces around the moved vertices, with their normals before.
    let mut faces: Vec<FaceId> = verts.iter().flat_map(|&v| m.vertex_faces(v)).collect();
    faces.sort_unstable_by_key(|f| f.raw());
    faces.dedup();
    let before: Vec<Vec3> = faces.iter().map(|&f| m.face_newell(f)).collect();
    let crossings_before = super::self_intersections(m, SELF_CHECK_TRIANGLES).count;
    let place = |p: Point3, sp: SurfacePoint| {
        add(
            sp.point,
            scale(target.offset_direction(p, &sp), opts.offset),
        )
    };
    let normals = if opts.mode == WrapMode::Project {
        own_normals(m)
    } else {
        Vec::new()
    };
    let mut wrapped = vec![false; m.vertex_slots()];
    for &v in &verts {
        let p = m.position(v);
        let sp = match opts.mode {
            WrapMode::Nearest => target.nearest(p),
            WrapMode::Project => target.along(p, normals[v.index()]),
        };
        match sp {
            Some(sp) => {
                m.set_position(v, place(p, sp));
                wrapped[v.index()] = true;
            }
            None => rep.missed += 1,
        }
    }
    let smooth = opts.smooth.min(MAX_SMOOTH);
    // Border vertices (of open meshes) stay where the wrap put them.
    let inner: Vec<VertId> = verts
        .iter()
        .copied()
        .filter(|&v| wrapped[v.index()] && !m.is_boundary_vertex(v))
        .collect();
    let mut next = vec![[0.0f32; 3]; inner.len()];
    for _ in 0..smooth {
        for (i, &v) in inner.iter().enumerate() {
            let p = m.position(v);
            let (mut s, mut n) = ([0.0f32; 3], 0u32);
            for u in m.vertex_neighbors(v) {
                s = add(s, m.position(u));
                n += 1;
            }
            next[i] = if n == 0 {
                p
            } else {
                add(scale(p, 0.5), scale(s, 0.5 / n as f32))
            };
        }
        for (i, &v) in inner.iter().enumerate() {
            if let Some(sp) = target.nearest(next[i]) {
                m.set_position(v, place(next[i], sp));
            }
        }
    }
    for &v in &verts {
        let d = length(sub(m.position(v), orig[v.index()]));
        if m.position(v) != orig[v.index()] {
            rep.moved += 1;
            rep.max_displacement = rep.max_displacement.max(d);
        }
    }
    let tiny = m.bounding_box().map_or(0.0, |b| length(b.size()) * 1e-7);
    for (f, b) in faces.iter().zip(&before) {
        let a = m.face_newell(*f);
        // Newell's vector is twice the area.
        if length(a) <= tiny * tiny {
            rep.degenerate += 1;
        }
        if dot(a, *b) < 0.0 {
            rep.flipped += 1;
            if rep.flipped_faces.len() < MAX_LISTED_FLIPS {
                rep.flipped_faces.push(f.raw());
            }
        }
    }
    let crossings_after = super::self_intersections(m, SELF_CHECK_TRIANGLES).count;
    rep.self_intersections = crossings_after.saturating_sub(crossings_before);
    rep
}

/// Area-weighted vertex normals per slot (scalar, so every target agrees).
fn own_normals(m: &Mesh) -> Vec<Vec3> {
    let mut n = vec![[0.0f32; 3]; m.vertex_slots()];
    for f in m.faces() {
        let fn_ = m.face_newell(f);
        for v in m.face_vertices(f) {
            n[v.index()] = add(n[v.index()], fn_);
        }
    }
    for x in &mut n {
        *x = normalize(*x);
    }
    n
}

/// Options of [`poke_through`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PokeOptions {
    /// Garment vertices closer than this to the body (outside it) count as
    /// poking too (default 0: only vertices inside the body).
    pub clearance: f32,
    /// Most samples listed of each kind.
    pub max_samples: usize,
    /// Most garment triangles tested for crossings (spread evenly).
    pub max_triangles: usize,
    /// Most garment/body triangle pairs tested for crossings; past it the
    /// count stops and `complete` is false.
    pub max_pair_tests: usize,
}

impl Default for PokeOptions {
    fn default() -> Self {
        PokeOptions {
            clearance: 0.0,
            max_samples: 5,
            max_triangles: 1 << 20,
            max_pair_tests: MAX_PAIR_TESTS,
        }
    }
}

/// One garment vertex that is inside the body (or too close to it).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct PokeSample {
    /// Garment vertex id.
    pub vertex: u32,
    /// Its position.
    pub position: Point3,
    /// How far it is past the allowed surface: `clearance - signed distance`.
    pub depth: f32,
}

/// Result of [`poke_through`].
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct PokeThrough {
    /// Garment vertices tested.
    pub vertices: usize,
    /// Of them, vertices inside the body or closer than the clearance.
    pub inside: usize,
    /// Largest depth among them (0 when none).
    pub max_depth: f32,
    /// The deepest of them (up to `max_samples`), deepest first.
    pub samples: Vec<PokeSample>,
    /// Garment/body triangle pairs that pass through each other.
    pub crossings: usize,
    /// Up to `max_samples` crossing points, spread over all crossings.
    pub crossing_points: Vec<Point3>,
    /// True if every garment triangle was tested against every body
    /// triangle near it (false: the triangle or pair cap was hit, and
    /// `crossings` is a lower bound).
    pub complete: bool,
    /// False if the body has holes, so "inside" is not well defined.
    pub body_closed: bool,
}

impl PokeThrough {
    /// No vertex inside and no crossing.
    pub fn clean(&self) -> bool {
        self.inside == 0 && self.crossings == 0
    }
}

/// Where `garment` and `body` pass through each other: garment vertices
/// inside the body (or within `clearance` of it), and garment triangles
/// crossing body triangles. Touching surfaces do not count as crossing.
pub fn poke_through(garment: &Mesh, body: &FitTarget, opts: &PokeOptions) -> PokeThrough {
    let mut out = PokeThrough {
        body_closed: body.is_closed(),
        complete: true,
        ..Default::default()
    };
    let gdiag = garment.bounding_box().map_or(0.0, |b| length(b.size()));
    let eps = (gdiag.max(body.diag) * 1e-5) as f64;
    let mut hits: Vec<PokeSample> = Vec::new();
    for v in garment.vertices() {
        out.vertices += 1;
        let p = garment.position(v);
        let Some((sd, _)) = body.signed_distance(p) else {
            continue;
        };
        let depth = opts.clearance - sd;
        if depth as f64 > eps {
            out.inside += 1;
            out.max_depth = out.max_depth.max(depth);
            hits.push(PokeSample {
                vertex: v.raw(),
                position: p,
                depth,
            });
        }
    }
    hits.sort_by(|a, b| b.depth.total_cmp(&a.depth).then(a.vertex.cmp(&b.vertex)));
    hits.truncate(opts.max_samples);
    out.samples = hits;

    // Crossings: each garment triangle against the body triangles whose
    // boxes overlap it.
    let gt = garment.to_triangles();
    let gp = garment.positions();
    let step = gt.len().div_ceil(opts.max_triangles.max(1)).max(1);
    out.complete = step == 1;
    let to64 = |p: Point3| p.map(f64::from);
    // Every `stride`-th crossing goes into the pool; when it fills, every
    // other one is dropped and the stride doubles, so the pool stays spread
    // over all crossings found.
    let mut pool: Vec<Point3> = Vec::new();
    let mut stride = 1usize;
    let mut tests = 0usize;
    let mut cand: Vec<u32> = Vec::new();
    'tris: for t in gt.iter().step_by(step) {
        let a = t.map(|i| gp[i as usize]);
        let (mut mn, mut mx) = (a[0], a[0]);
        for q in &a[1..] {
            for k in 0..3 {
                mn[k] = mn[k].min(q[k]);
                mx[k] = mx[k].max(q[k]);
            }
        }
        cand.clear();
        body.bvh.for_each_box_overlap(mn, mx, |j| cand.push(j));
        cand.sort_unstable();
        let a64 = a.map(to64);
        for &j in &cand {
            if tests >= opts.max_pair_tests {
                out.complete = false;
                break 'tris;
            }
            tests += 1;
            let b64 = body.tris[j as usize].map(|i| to64(body.pos[i as usize]));
            let hit = super::self_intersect::pierce_point(b64, a64, eps)
                .or_else(|| super::self_intersect::pierce_point(a64, b64, eps));
            if let Some(r) = hit {
                if out.crossings % stride == 0 {
                    if pool.len() == CROSSING_POOL {
                        let kept: Vec<Point3> = pool.iter().copied().step_by(2).collect();
                        pool = kept;
                        stride *= 2;
                    }
                    if out.crossings % stride == 0 {
                        pool.push(r.map(|x| x as f32));
                    }
                }
                out.crossings += 1;
            }
        }
    }
    let n = opts.max_samples.min(pool.len());
    out.crossing_points = (0..n).map(|i| pool[i * pool.len() / n]).collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sphere(r: f32, seg: u32, rings: u32) -> Mesh {
        Mesh::uv_sphere(r, seg, rings)
    }

    #[test]
    fn nearest_and_sign_on_a_sphere() {
        let t = FitTarget::new(&sphere(1.0, 32, 16)).unwrap();
        assert!(t.is_closed());
        let (d, sp) = t.signed_distance([0.0, 2.0, 0.0]).unwrap();
        assert!((d - 1.0).abs() < 1e-3, "{d}");
        assert!((sp.normal[1] - 1.0).abs() < 1e-3);
        let (d, _) = t.signed_distance([0.0, 0.5, 0.0]).unwrap();
        assert!(d < 0.0 && (d + 0.5).abs() < 0.02, "{d}");
        let hit = t.along([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]).unwrap();
        assert!((hit.dist - 1.0).abs() < 0.01, "{}", hit.dist);
    }

    /// A sphere wrapped round a box at an offset: every vertex ends at the
    /// offset distance (the shell rounds the box's edges and corners), with
    /// no vertices bunched on the same spot and no faces collapsed.
    #[test]
    fn box_wrap_rounds_creases_without_bunching() {
        let t = FitTarget::new(&Mesh::cube(1.0)).unwrap();
        let mut m = sphere(1.3, 32, 16);
        let verts: Vec<VertId> = m.vertices().collect();
        let r = shrinkwrap(
            &mut m,
            &t,
            &verts,
            &ShrinkwrapOptions {
                offset: 0.1,
                ..Default::default()
            },
        );
        assert_eq!(r.flipped, 0, "{r:?}");
        assert_eq!(r.degenerate, 0, "{r:?}");
        assert_eq!(r.self_intersections, 0, "{r:?}");
        let pos: Vec<Point3> = m.vertices().map(|v| m.position(v)).collect();
        for p in &pos {
            let (d, _) = t.signed_distance(*p).unwrap();
            assert!((d - 0.1).abs() < 1e-4, "{p:?}: {d}");
        }
        // No bunching: distinct vertices stay apart (with one face's
        // normal at an edge, the vertices beyond it all landed on one line).
        let mut min = f32::INFINITY;
        for i in 0..pos.len() {
            for j in i + 1..pos.len() {
                min = min.min(length(sub(pos[i], pos[j])));
            }
        }
        assert!(min > 1e-3, "{min}");
        // No gaps: no edge much longer than the shell's own spacing.
        for e in m.edges() {
            let (a, b) = m.edge_vertices(e);
            let l = length(sub(m.position(a), m.position(b)));
            assert!(l < 0.4, "{l}");
        }
        assert!(m.validate().is_ok());
    }

    /// One huge garment triangle over a dense body: the pair cap stops the
    /// crossing count and says it is incomplete.
    #[test]
    fn poke_through_pair_cap() {
        let body = FitTarget::new(&sphere(1.0, 64, 32)).unwrap();
        let g = Mesh::from_polygons(
            &[[-5.0, 0.03, -5.0], [5.0, 0.03, -5.0], [0.0, 0.03, 5.0]],
            &[vec![0, 1, 2]],
        )
        .unwrap();
        let full = poke_through(&g, &body, &PokeOptions::default());
        assert!(full.complete);
        assert!(full.crossings > 0);
        assert_eq!(full.crossing_points.len(), 5);
        let capped = poke_through(
            &g,
            &body,
            &PokeOptions {
                max_pair_tests: 100,
                ..Default::default()
            },
        );
        assert!(!capped.complete);
        assert!(capped.crossings <= full.crossings);
    }

    #[test]
    fn shrinkwrap_onto_sphere_keeps_topology() {
        let t = FitTarget::new(&sphere(1.0, 32, 16)).unwrap();
        let mut m = sphere(1.5, 12, 6);
        let (v0, f0) = (m.num_vertices(), m.num_faces());
        let verts: Vec<VertId> = m.vertices().collect();
        let r = shrinkwrap(
            &mut m,
            &t,
            &verts,
            &ShrinkwrapOptions {
                offset: 0.1,
                ..Default::default()
            },
        );
        assert_eq!((m.num_vertices(), m.num_faces()), (v0, f0));
        assert_eq!(r.moved, v0);
        assert_eq!(r.flipped, 0);
        for v in m.vertices() {
            let d = length(m.position(v));
            assert!((d - 1.1).abs() < 0.01, "{d}");
        }
        assert!(m.validate().is_ok());
    }
}
