//! Skin: a mesh of square tubes around a skeleton of points and edges,
//! with a radius per point (the job of Blender's Skin modifier).
//!
//! # Method
//! After Ji, Liu and Wang, "B-Mesh: A modeling system for base meshes of 3D
//! articulated shapes" (2010): each edge is a four-sided tube, and where
//! three or more edges meet, the tube ends are joined by their convex hull.
//!
//! * **Joints.** The tube ends around a joint lie on one sphere about it,
//!   far enough out that each stays behind the planes of the others. So
//!   every tube end is a face of the hull, whatever the angles, and the
//!   joint always closes cleanly. Where a short edge leaves no room, the
//!   tubes are narrowed at that joint instead (reported).
//! * **Bends** (points with two edges) get one mitred ring, **ends** a flat
//!   cap at the point, a point without edges a cube.
//! * The hull's triangles are joined into quads where they pair up, so a
//!   Catmull-Clark `subdivide` afterwards gives a smooth organic shape.
//!
//! The result is closed and manifold for every skeleton that passes the
//! checks. Tubes that run through each other are not merged (as in
//! Blender); a voxel remesh does that.
//!
//! With `armature`, a joint per point (parents towards the first point of
//! each connected piece) and weights that follow the edges come with it.

use super::triangulate::{tris_to_quads, TrisToQuadsOptions};
use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3, MAT4_IDENTITY};
use crate::skin::{Influence, Skeleton, SkinWeights};
use crate::{FaceId, Mesh};
use std::collections::HashSet;

/// Most skeleton points.
pub const MAX_SKIN_POINTS: usize = 16_384;

/// Most skeleton edges.
pub const MAX_SKIN_EDGES: usize = 4 * MAX_SKIN_POINTS;

/// Peak working memory per predicted face, at most (measured in
/// `tests/remesh_alloc.rs`).
const BYTES_PER_FACE: u64 = 300;

/// Most working memory: 1 GiB, checked before anything is built.
const MAX_BYTES: u64 = 1 << 30;

/// The share of the widest possible tube end a joint uses: at 1 the ends
/// would touch and the faces between them have no width.
const CLEARANCE: f32 = 0.7;

/// Two edges leaving a point closer than this (degrees) are refused.
pub const MIN_EDGE_ANGLE_DEG: f32 = 2.0;

/// A skeleton of points and edges and its radii.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct SkinParams {
    /// Skeleton points.
    pub points: Vec<Point3>,
    /// Edges, each two point indices (`None`: a chain through the points in
    /// order).
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub edges: Option<Vec<[u32; 2]>>,
    /// Half the tube's width, for every point (default 0.25).
    #[cfg_attr(feature = "command", serde(default = "default_radius"))]
    pub radius: f32,
    /// A radius per point, instead of `radius`.
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub radii: Option<Vec<f32>>,
    /// Cut each tube along its length into about square faces: its length
    /// over its mean width, rounded (default true). False: one long face per side and edge.
    #[cfg_attr(feature = "command", serde(default = "yes"))]
    pub even: bool,
}

impl Default for SkinParams {
    fn default() -> Self {
        SkinParams {
            points: Vec::new(),
            edges: None,
            radius: 0.25,
            radii: None,
            even: true,
        }
    }
}

/// Most faces along one tube.
const MAX_CUTS: f32 = 256.0;

#[cfg(feature = "command")]
fn yes() -> bool {
    true
}

#[cfg(feature = "command")]
fn default_radius() -> f32 {
    0.25
}

/// A refused skeleton: the field and what is wrong with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkinMeshError {
    /// `points`, `edges`, `radius` or `radii`.
    pub field: &'static str,
    /// What is wrong.
    pub reason: String,
}

impl std::fmt::Display for SkinMeshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.reason)
    }
}

impl std::error::Error for SkinMeshError {}

/// What [`skin_mesh`] built.
#[derive(Clone, Debug, Default)]
pub struct SkinMeshOutput {
    /// The mesh; weighted to `skeleton` when there is one.
    pub mesh: Mesh,
    /// A joint per point, named `point_<index>` (with `armature`).
    pub skeleton: Option<Skeleton>,
    /// Points where tubes were narrowed because an edge is too short or two
    /// edges are too close for their radius.
    pub narrowed: Vec<u32>,
}

fn err(field: &'static str, reason: impl Into<String>) -> SkinMeshError {
    SkinMeshError {
        field,
        reason: reason.into(),
    }
}

impl SkinParams {
    /// The edges, with the default chain written out.
    fn edge_list(&self) -> Vec<[u32; 2]> {
        match &self.edges {
            Some(e) => e.clone(),
            None => (1..self.points.len() as u32).map(|i| [i - 1, i]).collect(),
        }
    }

    fn radius_of(&self, i: usize) -> f32 {
        self.radii.as_ref().map_or(self.radius, |r| r[i])
    }

    /// Faces along edge `[a, b]`'s tube when it is `len` long.
    fn cuts(&self, [a, b]: [u32; 2], len: f32) -> usize {
        if !self.even {
            return 1;
        }
        let width = self.radius_of(a as usize) + self.radius_of(b as usize);
        libm::roundf(len / width).clamp(1.0, MAX_CUTS) as usize
    }

    /// Checks the skeleton, naming the bad field.
    pub fn validate(&self) -> Result<(), SkinMeshError> {
        let n = self.points.len();
        if n == 0 || n > MAX_SKIN_POINTS {
            return Err(err(
                "points",
                format!("needs 1..={MAX_SKIN_POINTS} points, got {n}"),
            ));
        }
        if let Some(i) = self.points.iter().position(|p| {
            !p.iter()
                .all(|c| c.is_finite() && c.abs() <= crate::MAX_COORDINATE)
        }) {
            return Err(err(
                "points",
                format!("point {i} is not finite or beyond 1e9"),
            ));
        }
        let good = |r: f32| r.is_finite() && r > 0.0 && r <= crate::MAX_COORDINATE;
        if !good(self.radius) {
            return Err(err("radius", "must be a finite number > 0"));
        }
        if let Some(r) = &self.radii {
            if r.len() != n {
                return Err(err(
                    "radii",
                    format!("needs one radius per point ({n}), got {}", r.len()),
                ));
            }
            if let Some(i) = r.iter().position(|&r| !good(r)) {
                return Err(err(
                    "radii",
                    format!("radius {i} must be a finite number > 0"),
                ));
            }
        }
        let edges = self.edge_list();
        if edges.len() > MAX_SKIN_EDGES {
            return Err(err(
                "edges",
                format!("at most {MAX_SKIN_EDGES} edges, got {}", edges.len()),
            ));
        }
        let field = if self.edges.is_some() {
            "edges"
        } else {
            "points"
        };
        let mut seen = HashSet::new();
        let mut near: Vec<Vec<(u32, Vec3)>> = vec![Vec::new(); n];
        for (i, &[a, b]) in edges.iter().enumerate() {
            if a as usize >= n || b as usize >= n {
                return Err(err(
                    field,
                    format!("edge {i} [{a},{b}] names a point that does not exist ({n} points)"),
                ));
            }
            if a == b {
                return Err(err(field, format!("edge {i} joins point {a} to itself")));
            }
            if !seen.insert((a.min(b), a.max(b))) {
                return Err(err(field, format!("edge {i} [{a},{b}] is listed twice")));
            }
            let d = normalize(sub(self.points[b as usize], self.points[a as usize]));
            if d == [0.0; 3] {
                return Err(err(
                    field,
                    format!("edge {i}: points {a} and {b} are at the same place"),
                ));
            }
            near[a as usize].push((b, d));
            near[b as usize].push((a, scale(d, -1.0)));
        }
        let most = libm::cosf(MIN_EDGE_ANGLE_DEG.to_radians());
        for (p, l) in near.iter().enumerate() {
            for (i, x) in l.iter().enumerate() {
                for y in &l[..i] {
                    if dot(x.1, y.1) > most {
                        return Err(err(
                            field,
                            format!(
                                "the edges from point {p} to {} and {} leave in the same direction (under {MIN_EDGE_ANGLE_DEG} degrees apart)",
                                y.0, x.0
                            ),
                        ));
                    }
                }
            }
        }
        let bytes = self.most_faces(&edges).saturating_mul(BYTES_PER_FACE);
        if bytes > MAX_BYTES {
            return Err(err(
                "points",
                format!(
                    "the skin would need up to {} MiB, over the limit {} MiB: use fewer edges, a larger radius, or even false",
                    bytes >> 20,
                    MAX_BYTES >> 20
                ),
            ));
        }
        Ok(())
    }

    /// See [`predict_skin_faces`].
    fn most_faces(&self, edges: &[[u32; 2]]) -> u64 {
        let tubes: u64 = edges
            .iter()
            .map(|&[a, b]| {
                let d = sub(self.points[a as usize], self.points[b as usize]);
                4 * self.cuts([a, b], length(d)) as u64
            })
            .sum();
        // A hull of 4k corners has 8k - 4 triangles, 2k of them inside the
        // tube ends; summed over the points, k adds to 2e. A cube has 6.
        tubes + 12 * edges.len() as u64 + 6 * self.points.len() as u64
    }
}

/// Most faces [`skin_mesh`] makes: 4 per cut of each edge, and per point a
/// hull of 4 corners per edge there (or its caps). 0 for bad parameters.
pub fn predict_skin_faces(p: &SkinParams) -> u64 {
    if p.validate().is_err() {
        return 0;
    }
    p.most_faces(&p.edge_list())
}

/// `x` turned by the smallest rotation taking unit `a` to unit `b`.
fn turn(x: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    let c = 1.0 + dot(a, b);
    if c < 1e-6 {
        // Half a turn: any axis across `a`; `x` is across it already.
        return x;
    }
    let v = cross(a, b);
    let vx = cross(v, x);
    add(add(x, vx), scale(cross(v, vx), 1.0 / c))
}

/// `x` made square to unit `d` and unit length.
fn square_to(x: Vec3, d: Vec3) -> Vec3 {
    normalize(sub(x, scale(d, dot(x, d))))
}

/// A ring's four corner offsets for half width `r`, counter-clockwise
/// about `d`; `u` is a unit vector across `d`.
fn corners(d: Vec3, u: Vec3, r: f32) -> [Vec3; 4] {
    let v = cross(d, u);
    [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)]
        .map(|(a, b)| add(scale(u, a * r), scale(v, b * r)))
}

struct Build {
    pos: Vec<Point3>,
    /// Corners of all faces, and where each face ends.
    corners: Vec<u32>,
    ends: Vec<u32>,
    /// Weights per vertex, over skeleton points (with a skeleton).
    weight: Option<Vec<[(u32, f32); 2]>>,
}

impl Build {
    fn ring(&mut self, c: Point3, off: [Vec3; 4], w: [(u32, f32); 2]) -> [u32; 4] {
        off.map(|o| {
            self.pos.push(add(c, o));
            if let Some(x) = &mut self.weight {
                x.push(w);
            }
            self.pos.len() as u32 - 1
        })
    }

    fn face(&mut self, v: impl IntoIterator<Item = u32>) {
        self.corners.extend(v);
        self.ends.push(self.corners.len() as u32);
    }

    /// Four quads from ring `a` to ring `z`, both counter-clockwise about
    /// the way from `a` to `z`.
    fn tube(&mut self, a: [u32; 4], z: [u32; 4]) {
        for k in 0..4 {
            let j = (k + 1) % 4;
            self.face([a[k], a[j], z[j], z[k]]);
        }
    }
}

/// Builds the skin of `p` (see the module docs).
pub fn skin_mesh(p: &SkinParams, armature: bool) -> Result<SkinMeshOutput, SkinMeshError> {
    p.validate()?;
    let n = p.points.len();
    let edges = p.edge_list();
    let pt = |i: u32| p.points[i as usize];
    // Edge ends at each point: (edge, other point, direction away).
    let mut ends: Vec<Vec<(usize, u32, Vec3)>> = vec![Vec::new(); n];
    for (i, &[a, b]) in edges.iter().enumerate() {
        let d = normalize(sub(pt(b), pt(a)));
        ends[a as usize].push((i, b, d));
        ends[b as usize].push((i, a, scale(d, -1.0)));
    }
    // Breadth-first from the first point of each piece; the reference
    // vector across each edge turns as little as possible along the way.
    let mut parent = vec![u32::MAX; n];
    let mut order: Vec<u32> = Vec::with_capacity(n);
    let mut seen = vec![false; n];
    let mut across = vec![[0.0f32; 3]; edges.len()];
    let mut known = vec![false; edges.len()];
    for root in 0..n {
        if seen[root] {
            continue;
        }
        seen[root] = true;
        let mut at = order.len();
        order.push(root as u32);
        while at < order.len() {
            let i = order[at] as usize;
            at += 1;
            // The direction the reference comes in along, and the vector.
            let (din, uin) = match ends[i]
                .iter()
                .find(|e| parent[i] != u32::MAX && e.1 == parent[i])
            {
                Some(&(e, _, d)) => (scale(d, -1.0), across[e]),
                None => match ends[i].first() {
                    Some(&(_, _, d)) => {
                        let k = (0..3).fold(0, |k, j| if d[j].abs() < d[k].abs() { j } else { k });
                        let mut x = [0.0; 3];
                        x[k] = 1.0;
                        (d, square_to(x, d))
                    }
                    None => ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
                },
            };
            for &(e, o, d) in &ends[i] {
                if !known[e] {
                    known[e] = true;
                    across[e] = square_to(turn(uin, din, d), d);
                }
                if !seen[o as usize] {
                    seen[o as usize] = true;
                    parent[o as usize] = i as u32;
                    order.push(o);
                }
            }
        }
    }
    let mut b = Build {
        pos: Vec::new(),
        corners: Vec::new(),
        ends: vec![0],
        weight: armature.then(Vec::new),
    };
    // Per edge: the ring at each end, counter-clockwise about the edge.
    let mut rings = vec![[[0u32; 4]; 2]; edges.len()];
    let mut narrowed = Vec::new();
    let mut hull_faces: Vec<FaceId> = Vec::new();
    for i in 0..n as u32 {
        let c = pt(i);
        let r = p.radius_of(i as usize);
        let here = &ends[i as usize];
        let up = parent[i as usize];
        // The ring belongs to the bone from the parent, or to this one, or
        // is shared between them at a bend.
        let own = [(i, 1.0), (i, 0.0)];
        let shared = if up == u32::MAX {
            own
        } else {
            [(up, 0.5), (i, 0.5)]
        };
        let end_of = |e: usize| usize::from(edges[e][0] != i);
        match here.len() {
            0 => {
                let (d, u) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
                let q = corners(d, u, r);
                let lo = b.ring(sub(c, scale(d, r)), q, own);
                let hi = b.ring(add(c, scale(d, r)), q, own);
                b.tube(lo, hi);
                b.face([lo[3], lo[2], lo[1], lo[0]]);
                b.face(hi);
            }
            1 => {
                let (e, _, d) = here[0];
                let w = if up == u32::MAX {
                    own
                } else {
                    [(up, 1.0), (up, 0.0)]
                };
                let q = b.ring(c, corners(d, across[e], r), w);
                b.face([q[3], q[2], q[1], q[0]]);
                rings[e][end_of(e)] = about_edge(q, end_of(e));
            }
            2 => {
                // In along the parent's edge (or the first), out along the
                // other: one ring in the plane between them.
                let k = usize::from(here[1].1 == up);
                let (ein, _, back) = here[k];
                let (eout, _, dout) = here[1 - k];
                let din = scale(back, -1.0);
                let t = add(din, dout);
                let u = across[ein];
                let q = if length(t) > 1e-3 {
                    let t = normalize(t);
                    // At most about 3.3 times the width at a hairpin.
                    let cos = dot(din, t).max(0.3);
                    corners(din, u, r).map(|o| sub(o, scale(din, dot(o, t) / cos)))
                } else {
                    corners(din, u, r)
                };
                let q = b.ring(c, q, shared);
                rings[ein][end_of(ein)] = about_edge(q, 1 - end_of(ein));
                rings[eout][end_of(eout)] = about_edge(q, end_of(eout));
            }
            _ => {
                let first = b.ends.len();
                if joint(
                    p, &mut b, i, &ends, &across, &edges, own, shared, &mut rings,
                )? {
                    narrowed.push(i);
                }
                hull_faces.extend((first..b.ends.len()).map(|f| FaceId(f as u32 - 1)));
            }
        }
    }
    for (r, &[a, z]) in rings.iter().zip(&edges) {
        // Join the corners that face each other best.
        let centre = |q: &[u32; 4]| {
            let s = q.iter().fold([0.0; 3], |s, &v| add(s, b.pos[v as usize]));
            scale(s, 0.25)
        };
        let (ca, cb) = (centre(&r[0]), centre(&r[1]));
        let mut best = (0, f32::NEG_INFINITY);
        for s in 0..4 {
            let x: f32 = (0..4)
                .map(|k| {
                    let a = sub(b.pos[r[0][k] as usize], ca);
                    let z = sub(b.pos[r[1][(k + s) % 4] as usize], cb);
                    dot(a, z)
                })
                .sum();
            if x > best.1 {
                best = (s, x);
            }
        }
        // Rings in between belong to the bone along the edge.
        let last: [u32; 4] = std::array::from_fn(|k| r[1][(k + best.0) % 4]);
        let ends = [r[0], last].map(|q| q.map(|v| b.pos[v as usize]));
        let way = sub(cb, ca);
        let cuts = p.cuts([a, z], length(way));
        // An end ring at a bend leans along the tube. The rings between
        // straighten up as fast as they can without catching up with it, so
        // that only the faces next to a bend are skewed.
        let axis = normalize(way);
        let lean = ends.map(|q| q.map(|v| dot(v, axis)));
        let lean = [0, 1].map(|k| lean[k].map(|x| x - dot([ca, cb][k], axis)));
        let most = lean.iter().flatten().fold(0.0f32, |m, x| m.max(x.abs()));
        let pitch = length(way) / cuts as f32;
        let rate = (0.5 * pitch / most.max(1e-30)).clamp(1.0 / cuts as f32, 1.0);
        let left = |i: usize| (1.0 - i as f32 * rate).max(0.0);
        let mut from = r[0];
        for i in 1..cuts {
            let t = i as f32 / cuts as f32;
            let w = if parent[z as usize] == a {
                [(a, 1.0), (z, 0.0)]
            } else if parent[a as usize] == z {
                [(z, 1.0), (a, 0.0)]
            } else {
                [(a, 1.0 - t), (z, t)]
            };
            let q = std::array::from_fn(|k| {
                let at = add(scale(ends[0][k], 1.0 - t), scale(ends[1][k], t));
                let more = lean[0][k] * (left(i) - (1.0 - t)) + lean[1][k] * (left(cuts - i) - t);
                add(at, scale(axis, more))
            });
            let q = b.ring([0.0; 3], q, w);
            b.tube(from, q);
            from = q;
        }
        b.tube(from, last);
    }
    drop((ends, rings, across, known, seen));
    let (mut mesh, counts) = Mesh::from_flat_polygons_counted(b.pos, &b.corners, &b.ends)
        .map_err(|e| err("points", format!("the skin could not be built: {e}")))?;
    if counts != Default::default() {
        return Err(err(
            "points",
            "the skin could not be closed: the points are too close together for f32 coordinates",
        ));
    }
    let skeleton = if let Some(w) = &b.weight {
        let (s, w) = rig(p, &order, &parent, w)?;
        let _ = mesh.set_skin_weights(w);
        Some(s)
    } else {
        None
    };
    if !hull_faces.is_empty() {
        let o = TrisToQuadsOptions {
            face_threshold_deg: 60.0,
            shape_threshold_deg: 60.0,
            ..Default::default()
        };
        tris_to_quads(&mut mesh, Some(&hull_faces), &o);
    }
    Ok(SkinMeshOutput {
        mesh,
        skeleton,
        narrowed,
    })
}

/// Ring `q` as seen along its edge: reversed when it was made about the
/// opposite direction.
fn about_edge(q: [u32; 4], reversed: usize) -> [u32; 4] {
    if reversed == 1 {
        [q[3], q[2], q[1], q[0]]
    } else {
        q
    }
}

/// The hull joining three or more tubes at point `i`; true if the tubes
/// had to be narrowed there.
#[allow(clippy::too_many_arguments)]
fn joint(
    p: &SkinParams,
    b: &mut Build,
    i: u32,
    ends: &[Vec<(usize, u32, Vec3)>],
    across: &[Vec3],
    edges: &[[u32; 2]],
    own: [(u32, f32); 2],
    shared: [(u32, f32); 2],
    rings: &mut [[[u32; 4]; 2]],
) -> Result<bool, SkinMeshError> {
    let here = &ends[i as usize];
    let c = p.points[i as usize];
    let r = p.radius_of(i as usize);
    // The tube ends are squares of one size at one distance, so their
    // corners lie on a sphere and all are corners of the hull. A square is
    // a face of it while the other ones stay behind its plane: half width
    // over distance under (1 - cos) / reach for every pair, where `reach`
    // is how far the other square's corners stick out this way.
    let mut slope = 1.0f32;
    for y in here {
        let square = corners(y.2, across[y.0], 1.0);
        for x in here {
            if x.0 != y.0 {
                let reach = square.iter().fold(0.0f32, |m, o| m.max(dot(*o, x.2)));
                slope = slope.min(CLEARANCE * (1.0 - dot(x.2, y.2)) / reach.max(1e-6));
            }
        }
    }
    // At most just under half an edge between two joints; further where
    // the other end is a cap or a bend, whose ring leans this way by its
    // half angle's tangent.
    let room = here
        .iter()
        .map(|x| {
            let len = length(sub(p.points[x.1 as usize], c));
            match ends[x.1 as usize].as_slice() {
                [_] => 0.8 * len,
                [a, z] => {
                    let sin = (0.5 * length(add(a.2, z.2))).min(1.0);
                    let tan = sin / (1.0 - sin * sin).max(0.09).sqrt();
                    let lean = p.radius_of(x.1 as usize) * std::f32::consts::SQRT_2 * tan;
                    (0.8 * len - lean).max(0.45 * len)
                }
                _ => 0.45 * len,
            }
        })
        .fold(f32::INFINITY, f32::min);
    let want = r / slope;
    let far = want.min(room);
    let width = far * slope;
    let mut pts: Vec<Point3> = Vec::with_capacity(4 * here.len());
    let mut ids: Vec<u32> = Vec::with_capacity(4 * here.len());
    for &(e, o, d) in here {
        let w = if o == p_parent(shared, own) {
            shared
        } else {
            own
        };
        let q = b.ring(add(c, scale(d, far)), corners(d, across[e], width), w);
        for v in q {
            // Relative to the joint, so far-off skeletons keep precision.
            pts.push(sub(b.pos[v as usize], c));
            ids.push(v);
        }
        let end = usize::from(edges[e][0] != i);
        rings[e][end] = about_edge(q, end);
    }
    let hull = super::convex_hull(&pts).map_err(|e| {
        err(
            "points",
            format!("the joint at point {i} could not be closed: {e}"),
        )
    })?;
    if hull.hull_vertices.len() != pts.len() {
        return Err(err(
            "points",
            format!("the joint at point {i} could not be closed: its tubes are too thin for its coordinates"),
        ));
    }
    for f in hull.mesh.faces() {
        let t: Vec<u32> = hull
            .mesh
            .face_vertices(f)
            .map(|v| hull.hull_vertices[v.index()])
            .collect();
        // The two triangles over a tube end open into the tube.
        if t.iter().all(|&v| v / 4 == t[0] / 4) {
            continue;
        }
        b.face(t.iter().map(|&v| ids[v as usize]));
    }
    Ok(far < want)
}

/// The parent point in a joint's shared weights (`u32::MAX` at a root).
fn p_parent(shared: [(u32, f32); 2], own: [(u32, f32); 2]) -> u32 {
    if shared == own {
        u32::MAX
    } else {
        shared[0].0
    }
}

/// A joint per point, parents first, and the vertices' weights.
fn rig(
    p: &SkinParams,
    order: &[u32],
    parent: &[u32],
    weight: &[[(u32, f32); 2]],
) -> Result<(Skeleton, SkinWeights), SkinMeshError> {
    let mut bone = vec![0u16; order.len()];
    let mut s = Skeleton::new();
    for &i in order {
        let c = p.points[i as usize];
        let mut m = MAT4_IDENTITY;
        m[12] = c[0];
        m[13] = c[1];
        m[14] = c[2];
        let up = match parent[i as usize] {
            u32::MAX => None,
            q => Some(bone[q as usize]),
        };
        bone[i as usize] = s
            .add_bone(&format!("point_{i}"), up, m)
            .map_err(|e| err("points", e.to_string()))?;
    }
    let mut w = SkinWeights::with_capacity(weight.len(), weight.len() * 2);
    for x in weight {
        let inf = x.map(|(i, w)| Influence {
            bone: bone[i as usize],
            weight: w,
        });
        w.push(&inf).map_err(|e| err("points", e.to_string()))?;
    }
    Ok((s, w))
}

#[cfg(test)]
mod tests;
