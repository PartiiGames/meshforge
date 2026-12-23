//! Static collision surfaces for [`super::ClothSim`].
//!
//! A [`ClothCollider`] is a triangle list with a BVH, face normals and
//! angle-weighted pseudo-normals on its edges and vertices, so a cloth point
//! near the surface gets a signed distance with the right sign at faces,
//! creases and corners (Bærentzen and Aanæs, "Signed distance computation
//! using the angle weighted pseudonormal", IEEE TVCG 2005). The sign is
//! positive in front of the faces: a closed collider must face outwards, an
//! open one (a floor, a table top) towards the cloth.
//!
//! Queries are bounded by a search radius (the collision thickness plus how
//! far the point moved this substep), so points far from the surface cost a
//! few box tests.
//!
//! **Moving colliders.** A collider built with [`ClothCollider::new_moving`]
//! keeps its vertex positions and can be moved every frame to a new pose of
//! the same triangles (a skinned body, a rigid object on a path):
//! [`ClothCollider::begin_motion`] takes the pose at the end of the frame,
//! and the simulation moves the surface linearly between the two poses
//! within the frame, so each vertex has a constant velocity there. Moving
//! recomputes the normals and *refits* the BVH (same tree, new boxes; see
//! [`Bvh::refit`]), which is linear in the triangles and allocates
//! nothing. Hits report the surface velocity at the closest point, so cloth
//! is carried along by friction and pushed by the surface's motion.

use std::collections::HashMap;

use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;
use crate::weights::bvh::Bvh;

/// A point in contact keeps a second contact plane, per collider, on the
/// closest surface that faces away from its first one by more than 60°
/// (normals' dot product below 0.5): in a concave crease (a leg against a
/// belly, an arm against a side) the closest point alternates between the
/// two faces, and one plane pushes the cloth off one face and into the
/// other. 0.5 leaves out the neighbours on a smoothly curved surface (on a
/// sphere or cylinder of radius `R` they are at least `R` away, out of
/// contact reach unless `R` is about a thickness) while keeping any crease
/// sharper than 120°; on a convex edge the second point is on the edge
/// itself with the first plane's normal, so it is dropped.
pub(crate) const SECOND_PLANE_COS: f32 = 0.5;

/// Barycentric coordinates at or below this count as zero (the point lies
/// on an edge or a vertex of the triangle).
const BARY_EPS: f32 = 1e-5;

/// A surface cloth collides with: static, or (built with
/// [`ClothCollider::new_moving`]) moved every frame.
#[derive(Clone, Debug)]
pub struct ClothCollider {
    bvh: Bvh,
    normal_bounds: Vec<(Vec3, Vec3)>,
    tris: Vec<[u32; 3]>,
    face_n: Vec<Vec3>,
    /// Pseudo-normal of each triangle's edge opposite corner `k`.
    edge_n: Vec<[Vec3; 3]>,
    vert_n: Vec<Vec3>,
    closed: bool,
    /// Triangles left out as buried ([`ClothCollider::union`]); 0 otherwise.
    buried: usize,
    /// Pose state of a collider that can move (`None`: static).
    motion: Option<Box<Motion>>,
}

/// The poses of a moving collider: it goes linearly from `from` to `to`
/// over a frame; `pos` is where the BVH and normals are now.
#[derive(Clone, Debug)]
struct Motion {
    pos: Vec<Point3>,
    from: Vec<Point3>,
    to: Vec<Point3>,
    /// `(to - from) / dt`: constant within the frame.
    vel: Vec<Vec3>,
    /// Fastest vertex this frame (m/s).
    max_speed: f32,
    /// Half its thickness at the target pose (see
    /// [`ClothCollider::half_size`]).
    half_size: f32,
    /// Where `pos` is in the current motion (0 = `from`, 1 = `to`).
    now: f32,
    /// `pos`, `from` and `to` are equal and `vel` is zero: holding and
    /// moving in time change nothing (O(1)).
    still: bool,
    /// The triangle across each triangle's edge opposite corner `k`, if
    /// that edge has exactly two triangles (`u32::MAX` otherwise: its
    /// pseudo-normal is then the face normal once the collider moves).
    nbr: Vec<[u32; 3]>,
    /// Mesh vertex slot of each collider vertex ([`ClothCollider::new_moving`]).
    slots: Vec<u32>,
}

/// A point close to a [`ClothCollider`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColliderHit {
    /// Signed distance (positive in front of the surface).
    pub signed_distance: f32,
    /// The closest surface point.
    pub point: Point3,
    /// Unit direction that leaves the surface (towards the front).
    pub normal: Vec3,
    /// Velocity of the surface at `point` (m/s; zero on a static
    /// collider).
    pub velocity: Vec3,
}

/// Where a pinned cloth vertex sits relative to a collider triangle, fixed
/// at binding: the barycentric point and the offset from it in the
/// triangle's frame (first edge, normal, their cross product).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SurfaceBinding {
    pub tri: u32,
    pub bary: [f32; 3],
    pub offset: [f32; 3],
}

/// `a + (b - a)·t`, exactly `b` at `t >= 1`.
#[inline]
fn lerp(a: Point3, b: Point3, t: f32) -> Point3 {
    if t >= 1.0 {
        b
    } else {
        add(a, scale(sub(b, a), t))
    }
}

impl ClothCollider {
    /// Appends this collider's feature points to `out` (see
    /// `feature.rs`): every edge with one triangle, more than two, or two
    /// whose faces meet at more than `sharp_deg`, sampled at most
    /// `spacing` apart (both ends; at most `max_samples` an edge), each
    /// vertex once. Nothing for a collider that can move.
    pub(super) fn feature_points(&self, spacing: f32, max_samples: usize, sharp_deg: f32, out: &mut Vec<Point3>) {
        if self.motion.is_some() || self.tris.is_empty() {
            return;
        }
        // Corner positions by triangle, from the BVH's leaf order.
        let (verts, ids) = self.bvh.leaf_triangles();
        let mut corner = vec![[[0.0f32; 3]; 3]; self.tris.len()];
        for (leaf, &t) in ids.iter().enumerate() {
            corner[t as usize] = verts[leaf];
        }
        // Edges (low vertex, high vertex, triangle, corner of the low end).
        let mut edges: Vec<(u32, u32, u32, u8)> = Vec::with_capacity(self.tris.len() * 3);
        for (t, tv) in self.tris.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (tv[k], tv[(k + 1) % 3]);
                if a == b {
                    continue;
                }
                let (lo, ka) = if a < b { (a, k) } else { (b, (k + 1) % 3) };
                edges.push((lo, a.max(b), t as u32, ka as u8));
            }
        }
        edges.sort_unstable();
        let cos_sharp = libm::cosf(sharp_deg.to_radians());
        let n_verts = self.tris.iter().flatten().map(|&v| v as usize + 1).max().unwrap_or(0);
        let mut seen = vec![false; n_verts];
        let mut i = 0;
        while i < edges.len() {
            let mut j = i + 1;
            while j < edges.len() && (edges[j].0, edges[j].1) == (edges[i].0, edges[i].1) {
                j += 1;
            }
            let feature = match j - i {
                2 => dot(self.face_n[edges[i].2 as usize], self.face_n[edges[i + 1].2 as usize]) < cos_sharp,
                _ => true,
            };
            if feature {
                let (lo, hi, t, k) = edges[i];
                let tv = self.tris[t as usize];
                let pa = corner[t as usize][k as usize];
                let kb = (0..3).find(|&m| tv[m] == hi).unwrap_or(0);
                let pb = corner[t as usize][kb];
                for (v, p) in [(lo, pa), (hi, pb)] {
                    if !seen[v as usize] {
                        seen[v as usize] = true;
                        out.push(p);
                    }
                }
                let len = length(sub(pb, pa));
                let n = if spacing > 0.0 { ((len / spacing).ceil() as usize).clamp(1, max_samples.max(2) - 1) } else { 1 };
                for s in 1..n {
                    out.push(lerp(pa, pb, s as f32 / n as f32));
                }
            }
            i = j;
        }
    }

    /// Prepares the live faces of `m` (triangulated). `None` if it has no
    /// faces.
    pub fn new(m: &Mesh) -> Option<ClothCollider> {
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

    /// Like [`ClothCollider::new`], for a collider that moves: it keeps its
    /// vertex positions (by live vertex, in slot order; see
    /// [`ClothCollider::mesh_slots`]) so it can take new poses
    /// ([`ClothCollider::begin_motion`]) and carry pins
    /// (`ClothSim::bind_pins`).
    pub fn new_moving(m: &Mesh) -> Option<ClothCollider> {
        let slots: Vec<u32> = m.vertices().map(|v| v.raw()).collect();
        let mut c = Self::new(m)?;
        let pos: Vec<Point3> = slots.iter().map(|&s| m.positions()[s as usize]).collect();
        c.motion = Some(Box::new(Motion::new(&c.tris, pos, slots)));
        Some(c)
    }

    /// Like [`ClothCollider::from_triangles`], for a collider that moves
    /// (see [`ClothCollider::new_moving`]); its vertices are `pos`'s.
    pub fn from_triangles_moving(pos: Vec<Point3>, tris: Vec<[u32; 3]>) -> Option<ClothCollider> {
        let mut c = Self::from_triangles(pos.clone(), tris)?;
        let slots = (0..pos.len() as u32).collect();
        c.motion = Some(Box::new(Motion::new(&c.tris, pos, slots)));
        Some(c)
    }

    /// Prepares a triangle list. `None` if it is empty or an index is out
    /// of range.
    pub fn from_triangles(pos: Vec<Point3>, tris: Vec<[u32; 3]>) -> Option<ClothCollider> {
        Self::build(pos, tris, None)
    }

    /// Like [`ClothCollider::new`], for a mesh of overlapping closed shells
    /// (a mannequin whose arms are pushed into its torso): the collider is
    /// their union. See [`ClothCollider::union`].
    pub fn new_union(m: &Mesh) -> Result<ClothCollider, UnionError> {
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
        Self::union(pos, tris)
    }

    /// A static collider that is the union of the closed shells (pieces
    /// connected by shared vertices) of a triangle list. Triangles whose
    /// centre lies inside another solid shell (an arm's root buried in the
    /// torso) are not judged against, so a point inside the torso by the
    /// armpit reads inside; [`ClothCollider::from_triangles`] would judge it
    /// against the buried root and say outside. A shell wound against the
    /// whole (negative volume where the closed shells together are
    /// positive) is a cavity: it is always kept and never buries anything,
    /// and a point inside a cavity of the burying shell is not buried. A
    /// solid that reaches into another shell's cavity is not merged with
    /// it: both keep all their triangles there. Open shells bury nothing
    /// (their triangles inside a solid shell are buried like any others).
    /// Burial goes by each triangle's centre, so near where one shell
    /// enters another the union is as exact as the triangles crossing that
    /// seam are small. [`ClothCollider::buried_triangles`] says how many
    /// were left out.
    ///
    /// For static forms: which triangles are buried is fixed when it is
    /// built, so it is not for colliders whose pieces move against each
    /// other.
    ///
    /// At most [`MAX_UNION_SHELLS`] shells. Overlapping shells are found by
    /// sort and sweep on their boxes, and each shell that may bury another
    /// gets a collider of its own vertices while it is tested (one at a
    /// time), so the extra memory is about one shell's collider.
    pub fn union(pos: Vec<Point3>, tris: Vec<[u32; 3]>) -> Result<ClothCollider, UnionError> {
        if tris.is_empty() {
            return Err(UnionError::NoTriangles);
        }
        if tris.iter().flatten().any(|&i| i as usize >= pos.len()) {
            return Err(UnionError::IndexOutOfRange);
        }
        let buried = buried_in_union(&pos, &tris)?;
        Self::build(pos, tris, buried.as_deref()).ok_or(UnionError::NoTriangles)
    }

    fn build(pos: Vec<Point3>, mut tris: Vec<[u32; 3]>, buried: Option<&[bool]>) -> Option<ClothCollider> {
        if tris.is_empty() || tris.iter().flatten().any(|&i| i as usize >= pos.len()) {
            return None;
        }
        // A closed surface wound inside out (negative volume) is turned
        // around, so its front is always the outside.
        let vol6: f64 = tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| pos[i as usize].map(f64::from));
                a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                    + a[2] * (b[0] * c[1] - b[1] * c[0])
            })
            .sum();
        if vol6 < 0.0 && closed_edges(&tris) {
            for t in &mut tris {
                t.swap(1, 2);
            }
        }
        let mut face_n: Vec<Vec3> = tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| pos[i as usize]);
                normalize(cross(sub(b, a), sub(c, a)))
            })
            .collect();
        let mut vert_n = vec![[0.0f32; 3]; pos.len()];
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let p = pos[t[k] as usize];
                let e1 = normalize(sub(pos[t[(k + 1) % 3] as usize], p));
                let e2 = normalize(sub(pos[t[(k + 2) % 3] as usize], p));
                let w = libm::acosf(dot(e1, e2).clamp(-1.0, 1.0));
                let v = t[k] as usize;
                vert_n[v] = add(vert_n[v], scale(face_n[ti], w));
            }
        }
        for n in &mut vert_n {
            *n = normalize(*n);
        }
        let mut edges: HashMap<(u32, u32), (Vec3, u32)> = HashMap::with_capacity(tris.len() * 2);
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (t[(k + 1) % 3], t[(k + 2) % 3]);
                let e = edges.entry((a.min(b), a.max(b))).or_insert(([0.0; 3], 0));
                e.0 = add(e.0, face_n[ti]);
                e.1 += 1;
            }
        }
        let closed = edges.values().all(|e| e.1 == 2);
        // Zero-area triangles have no normal: they count for closedness and
        // add nothing to the edge and vertex normals, but no point is ever
        // judged against them (that would always say "outside").
        // A union's buried triangles likewise ([`ClothCollider::union`]).
        if face_n.contains(&[0.0; 3]) || buried.is_some() {
            let (t2, n2): (Vec<[u32; 3]>, Vec<Vec3>) = tris
                .iter()
                .zip(&face_n)
                .enumerate()
                .filter(|(i, (_, n))| **n != [0.0; 3] && !buried.is_some_and(|b| b[*i]))
                .map(|(_, (t, n))| (*t, *n))
                .unzip();
            if t2.is_empty() {
                return None;
            }
            tris = t2;
            face_n = n2;
        }
        let edge_n: Vec<[Vec3; 3]> = tris
            .iter()
            .enumerate()
            .map(|(ti, t)| {
                let mut out = [face_n[ti]; 3];
                for (k, o) in out.iter_mut().enumerate() {
                    let (a, b) = (t[(k + 1) % 3], t[(k + 2) % 3]);
                    if let Some(e) = edges.get(&(a.min(b), a.max(b))) {
                        let n = normalize(e.0);
                        if n != [0.0; 3] {
                            *o = n;
                        }
                    }
                }
                out
            })
            .collect();
        let bvh = Bvh::new(&pos, &tris);
        let mut normal_bounds = vec![([0.0; 3], [0.0; 3]); bvh.num_nodes()];
        bvh.normal_bounds(&face_n, &mut normal_bounds);
        Some(ClothCollider {
            normal_bounds,
            bvh,
            tris,
            face_n,
            edge_n,
            vert_n,
            closed,
            buried: buried.map_or(0, |b| b.iter().filter(|&&x| x).count()),
            motion: None,
        })
    }

    /// Triangles a union ([`ClothCollider::union`]) left out as buried in
    /// another shell; 0 for other colliders.
    pub fn buried_triangles(&self) -> usize {
        self.buried
    }

    /// True if the collider was built to move ([`ClothCollider::new_moving`]).
    pub fn can_move(&self) -> bool {
        self.motion.is_some()
    }

    /// The vertex positions now (moving colliders only).
    pub fn positions(&self) -> Option<&[Point3]> {
        self.motion.as_ref().map(|m| m.pos.as_slice())
    }

    /// For a collider built from a mesh with [`ClothCollider::new_moving`]:
    /// the mesh vertex slot of each collider vertex, so a pose given by slot
    /// (a skinned copy of the mesh) maps to [`ClothCollider::begin_motion`]'s
    /// order with `slots.iter().map(|&s| posed[s])`.
    pub fn mesh_slots(&self) -> Option<&[u32]> {
        self.motion.as_ref().map(|m| m.slots.as_slice())
    }

    /// Fastest vertex of the current motion (m/s; 0 when static).
    pub fn max_speed(&self) -> f32 {
        self.motion.as_ref().map_or(0.0, |m| m.max_speed)
    }

    /// Half the moving collider's thickness at its target pose (0 when
    /// static): its extent along its thinnest principal axis (the axis of
    /// least spread of its vertices), so it does not depend on how the
    /// collider is turned. The simulation keeps the collider's travel per
    /// contact window under a quarter of this. A whole-collider measure: a thin
    /// part of a large collider (a hand on a body) is thinner than this.
    pub fn half_size(&self) -> f32 {
        self.motion.as_ref().map_or(0.0, |m| m.half_size)
    }

    /// Starts a frame of motion to the pose `to` (one position per
    /// collider vertex) over `dt` seconds: the surface goes linearly from
    /// where it is now to `to`. The simulation then moves it within the
    /// frame. Returns false (and changes nothing) if the collider cannot
    /// move, `to` has the wrong length or a non-finite coordinate, or `dt`
    /// is not positive.
    pub fn begin_motion(&mut self, to: &[Point3], dt: f32) -> bool {
        let Some(m) = self.motion.as_deref_mut() else {
            return false;
        };
        if to.len() != m.pos.len()
            || !(dt > 0.0 && dt.is_finite())
            || to.iter().flatten().any(|c| !c.is_finite())
        {
            return false;
        }
        m.from.copy_from_slice(&m.pos);
        m.to.copy_from_slice(to);
        let inv = 1.0 / dt;
        let mut max2 = 0.0f32;
        for ((v, a), b) in m.vel.iter_mut().zip(&m.from).zip(&m.to) {
            *v = scale(sub(*b, *a), inv);
            max2 = max2.max(dot(*v, *v));
        }
        m.max_speed = max2.sqrt();
        m.now = 0.0;
        // Still: `to` equals `from` (which is `pos`), so nothing moves and
        // the thickness (only used to pace motion) is not needed.
        m.still = m.from == m.to;
        if !m.still {
            m.half_size = 0.5 * thickness(&m.to);
        }
        true
    }

    /// Holds a moving collider still for a frame (velocity zero). O(1)
    /// when it is already still.
    pub fn hold(&mut self) {
        if let Some(m) = self.motion.as_deref_mut() {
            if m.still {
                return;
            }
            m.still = true;
            m.now = 0.0;
            m.from.copy_from_slice(&m.pos);
            m.to.copy_from_slice(&m.pos);
            m.vel.fill([0.0; 3]);
            m.max_speed = 0.0;
        }
    }

    /// Moves the surface to the fraction `t` (0..=1) of the current motion:
    /// new normals and a refitted BVH. Exactly the target pose at `t >= 1`.
    pub(crate) fn set_time(&mut self, t: f32) {
        let Some(m) = self.motion.as_deref_mut() else {
            return;
        };
        // Already there (`lerp` gives `to` for any t >= 1).
        if m.still || t == m.now || (t >= 1.0 && m.now >= 1.0) {
            return;
        }
        m.now = t;
        {
            let (from, to) = (&m.from, &m.to);
            crate::ops::util::fill(&mut m.pos, |i| lerp(from[i], to[i], t));
        }
        let (pos, tris, nbr) = (&m.pos, &self.tris, &m.nbr);
        // Face normals; a triangle that degenerates keeps its last normal.
        for (n, t) in self.face_n.iter_mut().zip(tris) {
            let [a, b, c] = t.map(|i| pos[i as usize]);
            let f = normalize(cross(sub(b, a), sub(c, a)));
            if f != [0.0; 3] {
                *n = f;
            }
        }
        let face_n = &self.face_n;
        crate::ops::util::fill(&mut self.edge_n, |ti| {
            let mut out = [face_n[ti]; 3];
            for (k, o) in out.iter_mut().enumerate() {
                let j = nbr[ti][k];
                if j != u32::MAX {
                    let n = normalize(add(face_n[ti], face_n[j as usize]));
                    if n != [0.0; 3] {
                        *o = n;
                    }
                }
            }
            out
        });
        self.vert_n.fill([0.0; 3]);
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let p = pos[t[k] as usize];
                let e1 = normalize(sub(pos[t[(k + 1) % 3] as usize], p));
                let e2 = normalize(sub(pos[t[(k + 2) % 3] as usize], p));
                let w = libm::acosf(dot(e1, e2).clamp(-1.0, 1.0));
                let v = t[k] as usize;
                self.vert_n[v] = add(self.vert_n[v], scale(face_n[ti], w));
            }
        }
        for n in &mut self.vert_n {
            *n = normalize(*n);
        }
        self.bvh.refit(pos, tris);
        self.bvh.normal_bounds(face_n, &mut self.normal_bounds);
    }

    /// Twice the area over the longest edge squared of triangle `tri` now
    /// (about 0.87 for an equilateral triangle, near 0 for a sliver whose
    /// normal turns a lot for a small change of its corners).
    pub(crate) fn shape_quality(&self, tri: u32) -> f32 {
        let (Some(m), Some(t)) = (self.motion.as_deref(), self.tris.get(tri as usize)) else {
            return 0.0;
        };
        let p = t.map(|i| m.pos[i as usize]);
        let l2 = [sub(p[1], p[0]), sub(p[2], p[1]), sub(p[0], p[2])]
            .iter()
            .map(|e| dot(*e, *e))
            .fold(0.0f32, f32::max);
        if l2 <= 0.0 {
            return 0.0;
        }
        length(cross(sub(p[1], p[0]), sub(p[2], p[0]))) / l2
    }

    /// Binds the point `p` to the closest point of the surface now.
    pub(crate) fn bind(&self, p: Point3) -> Option<SurfaceBinding> {
        let m = self.motion.as_deref()?;
        let h = self.bvh.closest_point(p, f32::INFINITY)?;
        let (o, e1, n, e2) = frame_at(&m.pos, self.tris[h.tri as usize], h.bary)?;
        let d = sub(p, o);
        Some(SurfaceBinding {
            tri: h.tri,
            bary: h.bary,
            offset: [dot(d, e1), dot(d, n), dot(d, e2)],
        })
    }

    /// Where a bound point is at the fraction `t` of the current motion.
    /// `None` if the collider cannot move or the triangle has degenerated
    /// (the caller keeps the last position).
    pub(crate) fn bound_point(&self, b: &SurfaceBinding, t: f32) -> Option<Point3> {
        let m = self.motion.as_deref()?;
        let tri = *self.tris.get(b.tri as usize)?;
        let p: [Point3; 3] = tri.map(|i| lerp(m.from[i as usize], m.to[i as usize], t));
        let (o, e1, n, e2) = frame_of(p, b.bary)?;
        Some(add(
            o,
            add(scale(e1, b.offset[0]), add(scale(n, b.offset[1]), scale(e2, b.offset[2]))),
        ))
    }

    fn velocity_at(&self, tri: u32, bary: [f32; 3]) -> Vec3 {
        match self.motion.as_deref() {
            Some(m) if m.max_speed > 0.0 => {
                let t = self.tris[tri as usize];
                let mut v = [0.0f32; 3];
                for k in 0..3 {
                    v = add(v, scale(m.vel[t[k] as usize], bary[k]));
                }
                v
            }
            _ => [0.0; 3],
        }
    }

    /// True if every edge has exactly two triangles (inside is well defined).
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// The triangles (after zero-area ones are dropped and a closed
    /// inside-out surface is turned around).
    #[cfg(test)]
    pub(crate) fn triangles(&self) -> &[[u32; 3]] {
        &self.tris
    }

    /// Number of triangles.
    pub fn num_triangles(&self) -> usize {
        self.tris.len()
    }

    /// Heap bytes held.
    pub fn memory_bytes(&self) -> usize {
        self.bvh.memory_bytes()
            + self.normal_bounds.len() * 24
            + self.tris.len() * (12 + 12 + 36)
            + self.vert_n.len() * 12
            + self.motion.as_ref().map_or(0, |m| m.pos.len() * (4 * 12 + 4) + m.nbr.len() * 12)
    }

    fn pseudo_normal(&self, tri: u32, bary: [f32; 3]) -> Vec3 {
        let t = tri as usize;
        let zero = [
            bary[0] <= BARY_EPS,
            bary[1] <= BARY_EPS,
            bary[2] <= BARY_EPS,
        ];
        match zero.iter().filter(|&&z| z).count() {
            1 => {
                let k = zero.iter().position(|&z| z).unwrap_or(0);
                self.edge_n[t][k]
            }
            2 => {
                let k = zero.iter().position(|&z| !z).unwrap_or(0);
                let n = self.vert_n[self.tris[t][k] as usize];
                if n == [0.0; 3] {
                    self.face_n[t]
                } else {
                    n
                }
            }
            _ => self.face_n[t],
        }
    }

    fn hit(&self, p: Point3, d2: f32, tri: u32, point: Point3, bary: [f32; 3]) -> ColliderHit {
        let pn = self.pseudo_normal(tri, bary);
        let d = sub(p, point);
        let dist = d2.max(0.0).sqrt();
        let outside = dot(d, pn) >= 0.0;
        let normal = if outside && dist > 1e-7 {
            scale(d, 1.0 / dist)
        } else {
            pn
        };
        ColliderHit {
            signed_distance: if outside { dist } else { -dist },
            point,
            normal,
            velocity: self.velocity_at(tri, bary),
        }
    }

    /// The closest surface point to `p` within `radius`, with the signed
    /// distance and the direction that leaves the surface. `None` if
    /// nothing is that close.
    pub fn query(&self, p: Point3, radius: f32) -> Option<ColliderHit> {
        let h = self.bvh.closest_point(p, radius * radius)?;
        Some(self.hit(p, h.dist2, h.tri, h.point, h.bary))
    }

    /// The second contact of a point whose closest contact leaves the
    /// surface along `n` (see [`SECOND_PLANE_COS`]): the closest point
    /// within `radius` on a triangle that faces away from `n`, if the
    /// direction leaving the surface there also does and the point is in
    /// front of it (never the far side of a thin part: the back of a plate
    /// faces away too, but the point is behind it). `None` otherwise.
    pub(crate) fn query_second(&self, p: Point3, radius: f32, n: Vec3) -> Option<ColliderHit> {
        let fnorm = &self.face_n;
        // The box corner minimizing the dot product bounds every face
        // in this subtree, using the same f32 operation order as the
        // triangle test. Surviving triangles retain their tie order.
        let h = self.bvh.closest_filtered(
            p,
            radius * radius,
            |t| dot(fnorm[t as usize], n) < SECOND_PLANE_COS,
            |i| {
                let (lo, hi) = self.normal_bounds[i];
                let corner = std::array::from_fn(|k| if n[k] < 0.0 { hi[k] } else { lo[k] });
                let visit = dot(corner, n) < SECOND_PLANE_COS;
                #[cfg(test)]
                if !visit {
                    PRUNED.with(|count| count.set(count.get() + 1));
                }
                visit
            },
        )?;
        let hit = self.hit(p, h.dist2, h.tri, h.point, h.bary);
        (dot(hit.normal, n) < SECOND_PLANE_COS && hit.signed_distance >= 0.0).then_some(hit)
    }
}

/// Thickness of the point set `p`: its extent along the eigenvector of
/// the smallest eigenvalue of its covariance (its thinnest principal
/// axis), so the same for any rotation of `p`. 0 for a flat set.
pub(crate) fn thickness(p: &[Point3]) -> f32 {
    if p.is_empty() {
        return 0.0;
    }
    let n = p.len() as f64;
    let mut mean = [0.0f64; 3];
    for q in p {
        for k in 0..3 {
            mean[k] += q[k] as f64;
        }
    }
    mean = mean.map(|c| c / n);
    let mut a = [[0.0f64; 3]; 3];
    for q in p {
        let d = [0, 1, 2].map(|k| q[k] as f64 - mean[k]);
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] += d[i] * d[j];
            }
        }
    }
    let axis = sym3_min_axis(a);
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for q in p {
        let t = (0..3).map(|k| (q[k] as f64 - mean[k]) * axis[k]).sum::<f64>();
        lo = lo.min(t);
        hi = hi.max(t);
    }
    (hi - lo).max(0.0) as f32
}

/// Unit eigenvector of the smallest eigenvalue of the symmetric 3x3 `a`
/// (cyclic Jacobi rotations; deterministic, `sqrt` only).
fn sym3_min_axis(mut a: [[f64; 3]; 3]) -> [f64; 3] {
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..32 {
        let mut done = true;
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            let scale = a[p][p].abs() + a[q][q].abs();
            if a[p][q].abs() <= 1e-15 * scale || a[p][q] == 0.0 {
                continue;
            }
            done = false;
            let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
            let sign = if theta >= 0.0 { 1.0 } else { -1.0 };
            let t = sign / (theta.abs() + (theta * theta + 1.0).sqrt());
            let c = 1.0 / (t * t + 1.0).sqrt();
            let s = t * c;
            for k in 0..3 {
                let (x, y) = (a[k][p], a[k][q]);
                a[k][p] = c * x - s * y;
                a[k][q] = s * x + c * y;
            }
            for k in 0..3 {
                let (x, y) = (a[p][k], a[q][k]);
                a[p][k] = c * x - s * y;
                a[q][k] = s * x + c * y;
            }
            for row in &mut v {
                let (x, y) = (row[p], row[q]);
                row[p] = c * x - s * y;
                row[q] = s * x + c * y;
            }
        }
        if done {
            break;
        }
    }
    let mut k = 0;
    for j in 1..3 {
        if a[j][j] < a[k][k] {
            k = j;
        }
    }
    [v[0][k], v[1][k], v[2][k]]
}

impl Motion {
    fn new(tris: &[[u32; 3]], pos: Vec<Point3>, slots: Vec<u32>) -> Motion {
        // Triangle neighbours across manifold edges, by sorting the edges.
        let mut e: Vec<(u32, u32, u32, u8)> = Vec::with_capacity(tris.len() * 3);
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (t[(k + 1) % 3], t[(k + 2) % 3]);
                e.push((a.min(b), a.max(b), ti as u32, k as u8));
            }
        }
        e.sort_unstable();
        let mut nbr = vec![[u32::MAX; 3]; tris.len()];
        let mut i = 0;
        while i < e.len() {
            let mut j = i + 1;
            while j < e.len() && (e[j].0, e[j].1) == (e[i].0, e[i].1) {
                j += 1;
            }
            if j - i == 2 {
                let (x, y) = (e[i], e[i + 1]);
                nbr[x.2 as usize][x.3 as usize] = y.2;
                nbr[y.2 as usize][y.3 as usize] = x.2;
            }
            i = j;
        }
        let n = pos.len();
        Motion {
            from: pos.clone(),
            to: pos.clone(),
            pos,
            vel: vec![[0.0; 3]; n],
            max_speed: 0.0,
            half_size: 0.0,
            now: 0.0,
            still: true,
            nbr,
            slots,
        }
    }
}

/// The point at `bary` of triangle `t` of `pos` and the triangle's frame.
fn frame_at(pos: &[Point3], t: [u32; 3], bary: [f32; 3]) -> Option<(Point3, Vec3, Vec3, Vec3)> {
    frame_of(t.map(|i| pos[i as usize]), bary)
}

/// The point at `bary` of triangle `p` and its frame: the direction of its
/// longest edge (the best-conditioned one; the first of equal ones), the
/// face normal and their cross product (`None` if the triangle is
/// degenerate).
fn frame_of(p: [Point3; 3], bary: [f32; 3]) -> Option<(Point3, Vec3, Vec3, Vec3)> {
    let o = add(
        scale(p[0], bary[0]),
        add(scale(p[1], bary[1]), scale(p[2], bary[2])),
    );
    let e = [sub(p[1], p[0]), sub(p[2], p[1]), sub(p[0], p[2])];
    let mut k = 0;
    for j in 1..3 {
        if dot(e[j], e[j]) > dot(e[k], e[k]) {
            k = j;
        }
    }
    let e1 = normalize(e[k]);
    let n = normalize(cross(sub(p[1], p[0]), sub(p[2], p[0])));
    if e1 == [0.0; 3] || n == [0.0; 3] {
        return None;
    }
    Some((o, e1, n, cross(n, e1)))
}

/// Most shells [`ClothCollider::union`] takes.
pub const MAX_UNION_SHELLS: usize = 64;

/// Why [`ClothCollider::union`] refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnionError {
    /// No triangles (or none with an area).
    NoTriangles,
    /// A triangle names a vertex that does not exist.
    IndexOutOfRange,
    /// More than [`MAX_UNION_SHELLS`] separate shells (counted up to one
    /// past the cap).
    TooManyShells(usize),
}

impl core::fmt::Display for UnionError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            UnionError::NoTriangles => write!(f, "has no triangles with an area"),
            UnionError::IndexOutOfRange => write!(f, "has a triangle index out of range"),
            UnionError::TooManyShells(_) => write!(
                f,
                "has more than {MAX_UNION_SHELLS} separate shells; a union takes at most {MAX_UNION_SHELLS}"
            ),
        }
    }
}

impl std::error::Error for UnionError {}

/// One shell of a union: its triangles (indices into the whole list), its
/// own vertices and triangles, its box, signed volume (x6) and whether it
/// is closed.
struct UnionShell {
    tris: Vec<usize>,
    pos: Vec<Point3>,
    local: Vec<[u32; 3]>,
    lo: [f32; 3],
    hi: [f32; 3],
    vol6: f64,
    closed: bool,
}

/// Which triangles of `tris` are buried in another solid shell; `None`
/// when none are (one shell, or none overlapping).
fn buried_in_union(pos: &[Point3], tris: &[[u32; 3]]) -> Result<Option<Vec<bool>>, UnionError> {
    let mut parent: Vec<u32> = (0..pos.len() as u32).collect();
    fn find(p: &mut [u32], mut a: u32) -> u32 {
        while p[a as usize] != a {
            p[a as usize] = p[p[a as usize] as usize];
            a = p[a as usize];
        }
        a
    }
    for t in tris {
        let r0 = find(&mut parent, t[0]);
        for &v in &t[1..] {
            let r = find(&mut parent, v);
            if r != r0 {
                parent[r.max(r0) as usize] = r.min(r0);
            }
        }
    }
    let mut slot: HashMap<u32, usize> = HashMap::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (ti, t) in tris.iter().enumerate() {
        let r = find(&mut parent, t[0]);
        let k = *slot.entry(r).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        if groups.len() > MAX_UNION_SHELLS {
            return Err(UnionError::TooManyShells(groups.len()));
        }
        groups[k].push(ti);
    }
    drop(parent);
    if groups.len() < 2 {
        return Ok(None);
    }
    let shells: Vec<UnionShell> = groups
        .into_iter()
        .map(|ts| {
            let mut map: HashMap<u32, u32> = HashMap::new();
            let mut sp = Vec::new();
            let local: Vec<[u32; 3]> = ts
                .iter()
                .map(|&ti| {
                    tris[ti].map(|v| {
                        *map.entry(v).or_insert_with(|| {
                            sp.push(pos[v as usize]);
                            sp.len() as u32 - 1
                        })
                    })
                })
                .collect();
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for q in &sp {
                for k in 0..3 {
                    lo[k] = lo[k].min(q[k]);
                    hi[k] = hi[k].max(q[k]);
                }
            }
            let vol6: f64 = local
                .iter()
                .map(|t| {
                    let [a, b, c] = t.map(|i| sp[i as usize].map(f64::from));
                    a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                        + a[2] * (b[0] * c[1] - b[1] * c[0])
                })
                .sum();
            let closed = closed_edges(&local);
            UnionShell { tris: ts, pos: sp, local, lo, hi, vol6, closed }
        })
        .collect();
    // The whole's orientation: a closed shell wound the other way is a
    // cavity.
    // Closed shells only: an open shell's volume depends on the origin.
    let whole: f64 = shells.iter().filter(|s| s.closed).map(|s| s.vol6).sum();
    let solid = |s: &UnionShell| s.closed && s.vol6 != 0.0 && (s.vol6 > 0.0) == (whole >= 0.0);
    let cavity = |s: &UnionShell| s.closed && s.vol6 != 0.0 && (s.vol6 > 0.0) != (whole >= 0.0);
    // The cavities' own colliders (built when first needed): a point in a
    // cavity is not buried in the solid around it.
    let mut cavities: Vec<Option<Option<ClothCollider>>> = (0..shells.len()).map(|_| None).collect();
    // Overlapping pairs: sort and sweep along x, then test y and z.
    let mut order: Vec<usize> = (0..shells.len()).collect();
    order.sort_by(|&a, &b| shells[a].lo[0].total_cmp(&shells[b].lo[0]));
    let mut partners: Vec<Vec<usize>> = vec![Vec::new(); shells.len()];
    let mut active: Vec<usize> = Vec::new();
    for &i in &order {
        active.retain(|&j| shells[j].hi[0] >= shells[i].lo[0]);
        for &j in &active {
            let (a, b) = (&shells[i], &shells[j]);
            if (1..3).all(|k| a.lo[k] <= b.hi[k] && b.lo[k] <= a.hi[k]) {
                partners[i].push(j);
                partners[j].push(i);
            }
        }
        active.push(i);
    }
    let mut buried = vec![false; tris.len()];
    let mut any = false;
    for (j, sj) in shells.iter().enumerate() {
        if !solid(sj) || partners[j].is_empty() {
            continue;
        }
        // Built for this shell's tests only, then dropped.
        let Some(col) = ClothCollider::from_triangles(sj.pos.clone(), sj.local.clone()) else {
            continue;
        };
        let reach = (0..3).map(|k| sj.hi[k] - sj.lo[k]).fold(0.0f32, f32::max);
        // The cavities of this shell: inside its box, a vertex inside it.
        let holes: Vec<usize> = partners[j]
            .iter()
            .copied()
            .filter(|&k| {
                let sk = &shells[k];
                cavity(sk)
                    && (0..3).all(|a| sk.lo[a] >= sj.lo[a] && sk.hi[a] <= sj.hi[a])
                    && col.query(sk.pos[0], reach).is_some_and(|h| h.signed_distance < 0.0)
            })
            .collect();
        for &i in &partners[j] {
            let si = &shells[i];
            // A cavity is never buried.
            if cavity(si) {
                continue;
            }
            for &ti in &si.tris {
                if buried[ti] {
                    continue;
                }
                let t = tris[ti];
                let c = [0, 1, 2].map(|k| (pos[t[0] as usize][k] + pos[t[1] as usize][k] + pos[t[2] as usize][k]) / 3.0);
                if !(0..3).all(|k| c[k] >= sj.lo[k] && c[k] <= sj.hi[k]) {
                    continue;
                }
                if !col.query(c, reach).is_some_and(|h| h.signed_distance < 0.0) {
                    continue;
                }
                let in_cavity = holes.iter().any(|&k| {
                    let sk = &shells[k];
                    if !(0..3).all(|a| c[a] >= sk.lo[a] && c[a] <= sk.hi[a]) {
                        return false;
                    }
                    // Built on its own, a cavity is turned outwards: its
                    // inside is the hole.
                    cavities[k]
                        .get_or_insert_with(|| ClothCollider::from_triangles(sk.pos.clone(), sk.local.clone()))
                        .as_ref()
                        .and_then(|ck| ck.query(c, reach))
                        .is_some_and(|h| h.signed_distance < 0.0)
                });
                if !in_cavity {
                    buried[ti] = true;
                    any = true;
                }
            }
        }
    }
    Ok(any.then_some(buried))
}

/// True if every edge of `tris` is used by exactly two triangles.
fn closed_edges(tris: &[[u32; 3]]) -> bool {
    let mut e: Vec<(u32, u32)> = tris
        .iter()
        .flat_map(|t| (0..3).map(move |k| (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]))))
        .collect();
    e.sort_unstable();
    let mut i = 0;
    while i < e.len() {
        let mut j = i + 1;
        while j < e.len() && e[j] == e[i] {
            j += 1;
        }
        if j - i != 2 {
            return false;
        }
        i = j;
    }
    true
}

#[cfg(feature = "gpu")]
impl ClothCollider {
    /// True if the surface moves in the current frame (its snapshot changes
    /// within the frame); false for a static or still collider.
    pub(super) fn gpu_moving(&self) -> bool {
        self.motion.as_deref().is_some_and(|m| !m.still)
    }

    /// Depth of the BVH (levels below the root): the GPU traversal holds
    /// 63 (`MAX_BVH_DEPTH` in gpu.rs).
    pub(super) fn gpu_bvh_depth(&self) -> usize {
        if self.bvh.num_nodes() == 0 {
            return 0;
        }
        let mut deepest = 0;
        let mut stack = vec![(0u32, 0usize)];
        while let Some((i, d)) = stack.pop() {
            deepest = deepest.max(d);
            let (_, _, first, count) = self.bvh.node(i as usize);
            if count == 0 {
                stack.push((first, d + 1));
                stack.push((first + 1, d + 1));
            }
        }
        deepest
    }

    /// Appends this collider as it is now to `out` for the GPU solver
    /// (`cloth.wgsl`): BVH nodes (min, max, first, count), leaf-order
    /// triangle corners, leaf-to-input triangle ids, triangles, face, edge
    /// and vertex normals, and vertex velocities if it moves. Returns the
    /// header with the word offsets (absolute: `base` is where `out` starts
    /// in the buffer).
    pub(super) fn gpu_pack(&self, base: u32, out: &mut Vec<u32>) -> [u32; 12] {
        const NONE: u32 = u32::MAX;
        let at = |out: &Vec<u32>| base + out.len() as u32;
        let f = |out: &mut Vec<u32>, v: Vec3| out.extend(v.map(f32::to_bits));
        let mut h = [0u32; 12];
        h[0] = self.bvh.num_nodes() as u32;
        h[1] = at(out);
        for i in 0..self.bvh.num_nodes() {
            let (mn, mx, first, count) = self.bvh.node(i);
            f(out, mn);
            f(out, mx);
            out.push(first);
            out.push(count);
        }
        let (verts, ids) = self.bvh.leaf_triangles();
        h[2] = at(out);
        for t in verts {
            for p in t {
                f(out, *p);
            }
        }
        h[3] = at(out);
        out.extend_from_slice(ids);
        h[4] = at(out);
        for t in &self.tris {
            out.extend_from_slice(t);
        }
        h[5] = at(out);
        for n in &self.face_n {
            f(out, *n);
        }
        h[6] = at(out);
        for e in &self.edge_n {
            for n in e {
                f(out, *n);
            }
        }
        h[7] = at(out);
        for n in &self.vert_n {
            f(out, *n);
        }
        h[8] = match self.motion.as_deref() {
            Some(m) if m.max_speed > 0.0 => {
                let o = at(out);
                for v in &m.vel {
                    f(out, *v);
                }
                o
            }
            _ => NONE,
        };
        h
    }
}

#[cfg(test)]
std::thread_local! {
    static PRUNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn crease_bounds_match_unpruned_search_after_refit() {
    let mut c = ClothCollider::new_moving(&Mesh::uv_sphere(1.0, 24, 12)).unwrap();
    let pose: Vec<_> = c.positions().unwrap().iter()
        .map(|&[x, y, z]| [y, -x, z * 0.4]).collect();
    assert!(c.begin_motion(&pose, 0.1));
    for t in [0.0, 0.5, 1.0] {
        c.set_time(t);
        PRUNED.with(|count| count.set(0));
        let mut hits = 0;
        for k in 0..32 {
            let a = k as f32 * 0.2;
            let p = [1.1 * a.cos(), 1.1 * a.sin(), 0.2];
            for n in [[0.0, 0.0, 1.0], normalize(p), scale(normalize(p), -1.0)] {
                for radius in [0.3, 1.0, 3.0] {
                    let raw = c.bvh.closest_point_where(p, radius * radius, |i| {
                        dot(c.face_n[i as usize], n) < SECOND_PLANE_COS
                    });
                    let expected = raw.map(|h| c.hit(p, h.dist2, h.tri, h.point, h.bary))
                        .filter(|h| dot(h.normal, n) < SECOND_PLANE_COS && h.signed_distance >= 0.0);
                    hits += usize::from(expected.is_some());
                    assert_eq!(c.query_second(p, radius, n), expected);
                }
            }
        }
        assert!(hits > 0, "no qualifying contacts at t={t}");
        assert!(PRUNED.with(|count| count.get()) > 0, "no pruning at t={t}");
    }
}
