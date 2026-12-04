//! `set_physics`, `collider` and `joint`: rigid-body physics descriptions on
//! objects, written by `export_glb` as glTF `extras` whose field names and
//! units mirror the Khronos drafts KHR_physics_rigid_bodies and
//! KHR_implicit_shapes (so a later flag can write the real extensions), and
//! read back by `import_gltf`. Conventions match Rapier: metres, kilograms,
//! seconds, radians in the file, Y up; capsules and cylinders lie along
//! their local Y axis.
//!
//! Storage: an object's body, mass properties and colliders live on the
//! object ([`ObjectPhysics`]); a joint lives on its `b` object and names its
//! `a` object. Undo and checkpoints treat them like the rest of the object;
//! `duplicate` and `join` make objects without physics, and
//! `rename_object` carries joint references along.

// `!(x > 0.0)` deliberately treats NaN as "not positive".
#![allow(clippy::neg_cmp_op_on_partial_ord)]
use super::types::*;
use super::{Saved, Session};
use crate::physics::axes::{round_features, symmetry_axis, AxisLine, RoundFeature, SymmetryAxis};
use crate::physics::decompose::{decompose, DecomposeOptions};
use crate::physics::fit::{self, FitError, Shape};
use crate::physics::hull::{convex_hull, Hull};
use crate::physics::mass::{mass_props, MassProps};
use crate::physics::{self as ph, Solid, V3};
use crate::Mesh;
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// Version of the `extras.physics` layout.
pub(crate) const EXTRAS_VERSION: u32 = 1;
/// Densest input the API accepts, kg/m³ (osmium is 22 590).
const MAX_DENSITY: f64 = 1e6;
/// Default density when neither mass nor density is given (water).
const DEFAULT_DENSITY: f64 = 1000.0;
/// Most triangles a collider fit or a joint's axis search reads.
const MAX_PHYSICS_TRIS: usize = 400_000;
/// Most triangles `decompose` reads.
const MAX_DECOMPOSE_TRIS: usize = 100_000;

/// Physics of one object.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ObjectPhysics {
    pub body: BodyKind,
    /// Density given (kg/m³).
    pub density: Option<f64>,
    /// Mass given (kg).
    pub mass: Option<f64>,
    /// Mass properties computed from the closed mesh.
    pub props: Option<MassProps>,
    /// Geometry stamp the mass properties were computed from.
    pub props_stamp: u64,
    pub friction: Option<f64>,
    pub restitution: Option<f64>,
    pub group: Option<String>,
    pub mask: Option<Vec<String>>,
    pub colliders: Vec<ColliderRec>,
    /// Geometry stamp the colliders were fitted to.
    pub colliders_stamp: u64,
    /// Joints whose `b` is this object.
    pub joints: Vec<JointRec>,
}

impl ObjectPhysics {
    fn new(body: BodyKind) -> Self {
        ObjectPhysics {
            body,
            density: None,
            mass: None,
            props: None,
            props_stamp: 0,
            friction: None,
            restitution: None,
            group: None,
            mask: None,
            colliders: Vec::new(),
            colliders_stamp: 0,
            joints: Vec::new(),
        }
    }
}

/// One collider.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ColliderRec {
    pub shape: ColliderShape,
    pub fit: Option<FitError>,
    /// A hull reduced to `max_vertices`.
    pub capped: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ColliderShape {
    Shape(Shape),
    /// The object's own triangle mesh (static bodies only).
    Trimesh,
}

/// A joint (stored on its `b` object).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct JointRec {
    pub name: String,
    pub kind: JointKind,
    pub a: String,
    pub anchor: V3,
    pub axis: V3,
    /// hinge: radians; slider: metres; ball: [0, cone half-angle radians].
    pub limits: Option<[f64; 2]>,
    pub motor: Option<MotorRec>,
    pub collide: bool,
    /// How the anchor and axis were found.
    pub found: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MotorRec {
    /// Target velocity: rad/s (hinge) or m/s (slider).
    pub velocity: f64,
    /// Most torque (N·m) or force (N); `None` = unlimited.
    pub max_force: Option<f64>,
    /// How hard the motor holds its velocity (1/s; acceleration mode).
    pub damping: f64,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Rounds for replies: 6 significant digits.
fn r6(x: f64) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let k = 10f64.powi(5 - x.abs().log10().floor() as i32);
    (x * k).round() / k
}
fn r6v<const N: usize>(v: [f64; N]) -> [f64; N] {
    v.map(r6)
}

/// A content stamp of an object's geometry (positions and triangles), to
/// tell whether physics computed from it is stale.
pub(crate) fn geometry_stamp(m: &Mesh) -> u64 {
    use std::hash::Hasher;
    let mut h = crate::hash::FxHasher::default();
    for p in m.positions() {
        for c in p {
            h.write_u32(c.to_bits());
        }
    }
    for f in m.faces() {
        h.write_u32(f.raw());
        for v in m.face_vertices(f) {
            h.write_u32(v.raw());
        }
    }
    h.finish()
}

fn finite_positive(field: &str, x: f32, max: f64, hint: &str) -> Result<f64, CommandError> {
    let v = x as f64;
    if !(v > 0.0) || !v.is_finite() || v > max {
        return Err(CommandError::invalid_with(
            field,
            format!("must be > 0 and <= {max}, got {x}"),
            format!("0 < {field} <= {max}"),
            hint,
        ));
    }
    Ok(v)
}

fn in_range(field: &str, x: f32, lo: f64, hi: f64, hint: &str) -> Result<f64, CommandError> {
    let v = x as f64;
    if !(v >= lo && v <= hi) {
        return Err(CommandError::invalid_with(
            field,
            format!("must be in {lo}..={hi}, got {x}"),
            format!("{lo}..={hi}"),
            hint,
        ));
    }
    Ok(v)
}

fn int_range(field: &str, x: u32, lo: u32, hi: u32, hint: &str) -> Result<usize, CommandError> {
    if !(lo..=hi).contains(&x) {
        return Err(CommandError::invalid_with(
            field,
            format!("must be in {lo}..={hi}, got {x}"),
            format!("{lo}..={hi}"),
            hint,
        ));
    }
    Ok(x as usize)
}

fn body_name(b: BodyKind) -> &'static str {
    match b {
        BodyKind::Static => "static",
        BodyKind::Dynamic => "dynamic",
        BodyKind::Kinematic => "kinematic",
    }
}

fn joint_name(k: JointKind) -> &'static str {
    match k {
        JointKind::Fixed => "fixed",
        JointKind::Hinge => "hinge",
        JointKind::Slider => "slider",
        JointKind::Ball => "ball",
    }
}

fn closed(m: &Mesh) -> bool {
    m.boundary_loops().is_empty()
}

/// Whether some two shells' bounding boxes overlap (their volumes may then
/// overlap and count twice).
fn shells_overlap(m: &Mesh) -> Option<usize> {
    let shells = m.shells();
    if shells.len() < 2 {
        return None;
    }
    let p = m.positions();
    let boxes: Vec<crate::Aabb> = shells
        .iter()
        .filter_map(|s| {
            crate::Aabb::from_points(
                s.iter()
                    .flat_map(|&f| m.face_vertices(f))
                    .map(|v| p[v.index()]),
            )
        })
        .collect();
    for i in 0..boxes.len() {
        for j in i + 1..boxes.len() {
            let (a, b) = (&boxes[i], &boxes[j]);
            if (0..3).all(|k| a.min[k] < b.max[k] && b.min[k] < a.max[k]) {
                return Some(shells.len());
            }
        }
    }
    None
}

/// The shape's JSON for replies and `query` (Rapier-ready: half extents,
/// half heights, local Y axis).
fn shape_json(s: &Shape, round: bool) -> Value {
    let r = |x: f64| if round { r6(x) } else { x };
    let rv = |v: V3| v.map(r);
    let rq = |q: [f64; 4]| q.map(r);
    match s {
        Shape::Box {
            center,
            rotation,
            half,
        } => {
            json!({"shape":"box","center":rv(*center),"rotation":rq(*rotation),"half_extents":rv(*half)})
        }
        Shape::Sphere { center, radius } => {
            json!({"shape":"sphere","center":rv(*center),"radius":r(*radius)})
        }
        Shape::Capsule {
            center,
            rotation,
            half_height,
            radius,
        } => {
            json!({"shape":"capsule","center":rv(*center),"rotation":rq(*rotation),"half_height":r(*half_height),"radius":r(*radius)})
        }
        Shape::Cylinder {
            center,
            rotation,
            half_height,
            radius,
        } => {
            json!({"shape":"cylinder","center":rv(*center),"rotation":rq(*rotation),"half_height":r(*half_height),"radius":r(*radius)})
        }
        Shape::Convex(h) => {
            json!({"shape":"convex","vertices":h.points.len(),"triangles":h.tris.len()})
        }
    }
}

fn collider_reply(c: &ColliderRec, tris: usize) -> Value {
    let mut v = match &c.shape {
        ColliderShape::Shape(s) => {
            let mut v = shape_json(s, true);
            v["cost"] = json!(r6(s.cost()));
            v
        }
        ColliderShape::Trimesh => {
            json!({"shape":"trimesh","triangles":tris,"cost":tris as f64})
        }
    };
    if let Some(f) = c.fit {
        v["fit"] = json!({"over": f.over, "under": f.under});
    }
    if c.capped {
        v["capped"] = json!(true);
    }
    v
}

fn props_json(p: &MassProps) -> Value {
    json!({
        "volume": r6(p.volume),
        "mass": r6(p.mass),
        "density": r6(p.density),
        "center_of_mass": r6v(p.center_of_mass),
        "inertia_diagonal": r6v(p.inertia_diagonal),
        "inertia_orientation": r6v(p.inertia_orientation),
    })
}

fn joint_json(j: &JointRec, b: &str) -> Value {
    let mut v = json!({
        "name": j.name,
        "type": joint_name(j.kind),
        "a": j.a,
        "b": b,
        "anchor": r6v(j.anchor),
        "axis": r6v(j.axis),
        "found": j.found,
    });
    if let Some([lo, hi]) = j.limits {
        v["limits"] = match j.kind {
            JointKind::Hinge => {
                json!({"min_deg": r6(lo.to_degrees()), "max_deg": r6(hi.to_degrees())})
            }
            JointKind::Slider => json!({"min": r6(lo), "max": r6(hi)}),
            _ => json!({"cone_deg": r6(hi.to_degrees())}),
        };
    }
    if let Some(m) = &j.motor {
        let mut mv = match j.kind {
            JointKind::Hinge => json!({"speed_dps": r6(m.velocity.to_degrees())}),
            _ => json!({"speed": r6(m.velocity)}),
        };
        if let Some(f) = m.max_force {
            mv[if j.kind == JointKind::Hinge {
                "max_torque"
            } else {
                "max_force"
            }] = json!(r6(f));
        }
        mv["damping"] = json!(r6(m.damping));
        v["motor"] = mv;
    }
    if j.collide {
        v["collide"] = json!(true);
    }
    v
}

fn feature_json(f: &RoundFeature) -> Value {
    json!({
        "kind": if f.hole { "hole" } else { "shaft" },
        "point": r6v(f.axis.point),
        "axis": r6v(f.axis.dir),
        "radius": r6(f.radius),
        "length": r6(f.length),
        "coverage_deg": r6(f.coverage_deg),
    })
}

// ---------------------------------------------------------------------------
// Axis and anchor resolution
// ---------------------------------------------------------------------------

/// A resolved anchor: a point, maybe an axis, and how they were found.
struct Resolved {
    point: V3,
    axis: Option<V3>,
    found: String,
}

/// Triangle boxes of a mesh, sorted by min x, for touch tests.
struct TriBoxes {
    boxes: Vec<(V3, V3)>,
    max_w: f64,
}

impl TriBoxes {
    fn of(s: &Solid) -> Self {
        let mut boxes: Vec<(V3, V3)> = s
            .tris
            .iter()
            .filter_map(|t| ph::bounds(&t.map(|i| s.pos[i as usize])))
            .collect();
        boxes.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
        let max_w = boxes.iter().map(|b| b.1[0] - b.0[0]).fold(0.0, f64::max);
        TriBoxes { boxes, max_w }
    }

    /// Whether the box `[lo, hi]` overlaps any triangle box.
    fn hits(&self, lo: V3, hi: V3) -> bool {
        let start = self.boxes.partition_point(|b| b.0[0] < lo[0] - self.max_w);
        for b in &self.boxes[start..] {
            if b.0[0] > hi[0] {
                break;
            }
            if (0..3).all(|k| b.0[k] <= hi[k] && lo[k] <= b.1[k]) {
                return true;
            }
        }
        false
    }
}

/// Whether feature `f` of mesh `m` comes within `tol` of `other`.
fn touches(m: &Mesh, f: &RoundFeature, other: &TriBoxes, tol: f64) -> bool {
    let p = m.positions();
    f.faces.iter().any(|&fi| {
        let pts: Vec<V3> = m
            .face_vertices(crate::FaceId::new(fi))
            .map(|v| p[v.index()].map(f64::from))
            .collect();
        let Some((lo, hi)) = ph::bounds(&pts) else {
            return false;
        };
        other.hits(lo.map(|x| x - tol), hi.map(|x| x + tol))
    })
}

/// Groups features by axis line (parallel within 2 degrees, within `tol`
/// of each other): each group is (index of its first feature, members).
fn group_lines<'a>(feats: &[(&'a str, &'a RoundFeature)], tol: f64) -> Vec<Vec<usize>> {
    let cos2 = libm::cos(2.0f64.to_radians());
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, (_, f)) in feats.iter().enumerate() {
        let t = tol.max(0.05 * f.radius);
        match groups
            .iter_mut()
            .find(|g| feats[g[0]].1.axis.same_line(&f.axis, cos2, t))
        {
            Some(g) => g.push(i),
            None => groups.push(vec![i]),
        }
    }
    groups
}

fn lines_text(feats: &[(&str, &RoundFeature)], groups: &[Vec<usize>]) -> String {
    groups
        .iter()
        .take(6)
        .map(|g| {
            let (o, f) = feats[g[0]];
            format!(
                "{} {} of '{o}' r={} through {:?} along {:?}",
                if f.hole { "hole" } else { "shaft" },
                g.len(),
                r6(f.radius),
                r6v(f.axis.point),
                r6v(f.axis.dir)
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn ambiguous(what: String, hint: &str) -> CommandError {
    CommandError::invalid_with(
        "anchor",
        what,
        "pivot, axis_of:<object>, hole_of:<object>, center_of:<object> or [x, y, z]",
        hint,
    )
}

const ANCHOR_HINT: &str = "give anchor as axis_of:<a round part>, hole_of:<part with the hole>, or a point [x,y,z] with axis [x,y,z]; {\"op\":\"query\",\"object\":NAME,\"include\":[\"physics\"]} lists a part's round surfaces";

impl Session {
    fn physics_mesh(&self, idx: usize) -> Result<Arc<Mesh>, CommandError> {
        let o = &self.objects[idx];
        let m = o.evaluated();
        let tris = super::mesh_tris(&m);
        if tris == 0 {
            return Err(CommandError::invalid_with(
                "object",
                format!("'{}' has no faces", o.name),
                "an object with faces",
                "build or import geometry first",
            ));
        }
        if tris > MAX_PHYSICS_TRIS {
            return Err(CommandError::invalid_with(
                "object",
                format!(
                    "'{}' has {tris} triangles, over the {MAX_PHYSICS_TRIS} physics reads",
                    o.name
                ),
                format!("at most {MAX_PHYSICS_TRIS} triangles"),
                "decimate it (or a copy used only for physics) first",
            ));
        }
        Ok(m)
    }

    /// `axis_of:<obj>`: the symmetry axis, else the one axis its cylindrical
    /// surfaces share.
    fn axis_of(&self, name: &str) -> Result<Resolved, CommandError> {
        let i = self.require(name)?;
        let m = self.physics_mesh(i)?;
        let why = match symmetry_axis(&m) {
            SymmetryAxis::Axis {
                line,
                source,
                ratio,
            } => {
                return Ok(Resolved {
                    point: line.point,
                    axis: Some(line.dir),
                    found: format!(
                        "axis_of:{name}: its symmetry axis ({source}; moment ratio {}), through its centre of mass",
                        r6(ratio)
                    ),
                })
            }
            SymmetryAxis::Isotropic => "it is equally round every way (sphere- or cube-like)",
            SymmetryAxis::NotRound { .. } => "it is not round as a whole",
        };
        let feats = round_features(&m);
        let list: Vec<(&str, &RoundFeature)> = feats.iter().map(|f| (name, f)).collect();
        let groups = group_lines(&list, 1e-4 * bbox_diag(&m));
        if groups.len() == 1 {
            let f = list[groups[0][0]].1;
            return Ok(Resolved {
                point: f.axis.point,
                axis: Some(f.axis.dir),
                found: format!(
                    "axis_of:{name}: the axis of its cylindrical {} (radius {})",
                    if f.hole { "hole" } else { "surface" },
                    r6(f.radius)
                ),
            });
        }
        Err(ambiguous(
            if groups.is_empty() {
                format!("axis_of:{name}: no axis: {why}, and it has no cylindrical surfaces")
            } else {
                format!(
                    "axis_of:{name}: ambiguous: {why}, and its cylindrical surfaces lie on {} different axes: {}",
                    groups.len(),
                    lines_text(&list, &groups)
                )
            },
            ANCHOR_HINT,
        ))
    }

    fn center_of(&self, name: &str) -> Result<Resolved, CommandError> {
        let i = self.require(name)?;
        let m = self.physics_mesh(i)?;
        let s = Solid::from_mesh(&m);
        if closed(&m) {
            if let Some(p) = mass_props(&s, Some(1.0), None) {
                return Ok(Resolved {
                    point: p.center_of_mass,
                    axis: None,
                    found: format!("center_of:{name}: its centre of mass"),
                });
            }
        }
        let (lo, hi) = s.bounds().expect("faces");
        Ok(Resolved {
            point: ph::mid(lo, hi),
            axis: None,
            found: format!("center_of:{name}: its bounding-box centre (open mesh)"),
        })
    }

    /// `hole_of:<obj>` (`only_holes`) or `pivot` (round surfaces of both
    /// objects): see `docs/command-api.md` "joint".
    fn pivot(
        &self,
        ia: usize,
        ib: usize,
        hole_of: Option<usize>,
    ) -> Result<Resolved, CommandError> {
        let (na, nb) = (self.objects[ia].name.clone(), self.objects[ib].name.clone());
        let ma = self.physics_mesh(ia)?;
        let mb = self.physics_mesh(ib)?;
        let (sa, sb) = (Solid::from_mesh(&ma), Solid::from_mesh(&mb));
        let diag = {
            let mut pts = Vec::new();
            for s in [&sa, &sb] {
                if let Some((lo, hi)) = s.bounds() {
                    pts.push(lo);
                    pts.push(hi);
                }
            }
            ph::bounds(&pts).map_or(1.0, |(lo, hi)| ph::len(ph::sub(hi, lo)))
        };
        let tol = 0.005 * diag;
        let fa = round_features(&ma);
        let fb = round_features(&mb);
        let label = match hole_of {
            Some(h) => format!("hole_of:{}", self.objects[h].name),
            None => "pivot".to_string(),
        };
        // Candidate features per side.
        let pick = |own: usize, f: &RoundFeature| hole_of.is_none_or(|h| h == own && f.hole);
        let ca: Vec<&RoundFeature> = fa.iter().filter(|f| pick(ia, f)).collect();
        let cb: Vec<&RoundFeature> = fb.iter().filter(|f| pick(ib, f)).collect();
        if let (Some(h), true, true) = (hole_of, ca.is_empty(), cb.is_empty()) {
            return Err(ambiguous(
                format!(
                    "{label}: '{}' has no round holes (a hole is a cylindrical surface facing its axis, e.g. from boolean difference with a cylinder)",
                    self.objects[h].name
                ),
                ANCHOR_HINT,
            ));
        }
        let cos2 = libm::cos(2.0f64.to_radians());
        // 1. Coaxial pairs: a surface of a and one of b on the same line
        //    (a shaft in a bore, two bores on one pin).
        let all_a: Vec<&RoundFeature> = fa.iter().collect();
        let all_b: Vec<&RoundFeature> = fb.iter().collect();
        let (left, right): (&[&RoundFeature], &[&RoundFeature]) = match hole_of {
            Some(h) if h == ia => (&ca, &all_b),
            Some(_) => (&all_a, &cb),
            None => (&ca, &cb),
        };
        let mut pairs: Vec<(&str, &RoundFeature)> = Vec::new();
        for f in left {
            for g in right {
                let t = tol.max(0.05 * f.radius.min(g.radius));
                if f.axis.same_line(&g.axis, cos2, t) {
                    pairs.push((&na, f));
                    pairs.push((&nb, g));
                }
            }
        }
        let groups = group_lines(&pairs, tol);
        if groups.len() == 1 {
            let g = &groups[0];
            let pts: Vec<V3> = g.iter().map(|&i| pairs[i].1.axis.point).collect();
            let line = pairs[g[0]].1.axis;
            let point = project(&line, mean(&pts));
            return Ok(Resolved {
                point,
                axis: Some(line.dir),
                found: format!(
                    "{label}: the shared axis of a {} of '{}' and a {} of '{}' (radii {} and {})",
                    kind(pairs[g[0]].1),
                    pairs[g[0]].0,
                    kind(pairs[g[0] + 1].1),
                    pairs[g[0] + 1].0,
                    r6(pairs[g[0]].1.radius),
                    r6(pairs[g[0] + 1].1.radius)
                ),
            });
        }
        if groups.len() > 1 {
            return Err(ambiguous(
                format!(
                    "{label}: '{na}' and '{nb}' share {} different round axes: {}",
                    groups.len(),
                    lines_text(&pairs, &groups)
                ),
                ANCHOR_HINT,
            ));
        }
        // 2. Round surfaces of one touching the other.
        let (ta, tb) = (TriBoxes::of(&sa), TriBoxes::of(&sb));
        let mut touching: Vec<(&str, &RoundFeature)> = Vec::new();
        for f in &ca {
            if touches(&ma, f, &tb, tol) {
                touching.push((&na, f));
            }
        }
        for f in &cb {
            if touches(&mb, f, &ta, tol) {
                touching.push((&nb, f));
            }
        }
        let groups = group_lines(&touching, tol);
        if groups.len() == 1 {
            let (o, f) = touching[groups[0][0]];
            return Ok(Resolved {
                point: f.axis.point,
                axis: Some(f.axis.dir),
                found: format!(
                    "{label}: the axis of the cylindrical {} of '{o}' where it meets '{}' (radius {})",
                    if f.hole { "hole" } else { "surface" },
                    if o == na { &nb } else { &na },
                    r6(f.radius)
                ),
            });
        }
        if groups.len() > 1 {
            return Err(ambiguous(
                format!(
                    "{label}: {} round axes where '{na}' and '{nb}' meet: {}",
                    groups.len(),
                    lines_text(&touching, &groups)
                ),
                ANCHOR_HINT,
            ));
        }
        // 3. A round part's own symmetry axis (b first: usually the part
        //    that turns), when no surfaces decide.
        if hole_of.is_none() {
            for (n, m) in [(&nb, &mb), (&na, &ma)] {
                if let SymmetryAxis::Axis { line, source, .. } = symmetry_axis(m) {
                    return Ok(Resolved {
                        point: line.point,
                        axis: Some(line.dir),
                        found: format!(
                            "pivot: no shared round surface, so the symmetry axis of '{n}' ({source}), through its centre of mass"
                        ),
                    });
                }
            }
        }
        Err(ambiguous(
            format!(
                "{label}: no round surface where '{na}' and '{nb}' meet ({} round surfaces on '{na}', {} on '{nb}')",
                fa.len(),
                fb.len()
            ),
            ANCHOR_HINT,
        ))
    }

    fn resolve_anchor(
        &self,
        anchor: &AnchorArg,
        ia: usize,
        ib: usize,
    ) -> Result<Resolved, CommandError> {
        match anchor {
            AnchorArg::Point(p) => {
                if p.iter().any(|x| !x.is_finite()) {
                    return Err(CommandError::invalid("anchor", "must be finite"));
                }
                Ok(Resolved {
                    point: p.map(f64::from),
                    axis: None,
                    found: "anchor given as a point".into(),
                })
            }
            AnchorArg::Ref(s) => {
                let s = s.trim();
                if s == "pivot" {
                    return self.pivot(ia, ib, None);
                }
                let (kind, obj) = s
                    .split_once(':')
                    .map_or((s, ""), |(k, o)| (k.trim(), o.trim()));
                if obj.is_empty() && kind != "pivot" {
                    return Err(ambiguous(
                        format!("unknown anchor '{s}'"),
                        "examples: \"pivot\", \"axis_of:gear24\", \"hole_of:frame\", \"center_of:ball\", [0, 1, 0]",
                    ));
                }
                match kind {
                    "axis_of" => self.axis_of(obj),
                    "center_of" => self.center_of(obj),
                    "hole_of" => {
                        let h = self.require(obj)?;
                        if h != ia && h != ib {
                            return Err(ambiguous(
                                format!("hole_of:{obj}: '{obj}' is neither a nor b of this joint"),
                                "name a or b: the part with the hole the joint turns in",
                            ));
                        }
                        self.pivot(ia, ib, Some(h))
                    }
                    _ => Err(ambiguous(
                        format!("unknown anchor '{s}'"),
                        "examples: \"pivot\", \"axis_of:gear24\", \"hole_of:frame\", \"center_of:ball\", [0, 1, 0]",
                    )),
                }
            }
        }
    }
}

fn kind(f: &RoundFeature) -> &'static str {
    if f.hole {
        "hole"
    } else {
        "shaft"
    }
}

fn mean(pts: &[V3]) -> V3 {
    let mut s = [0.0; 3];
    for p in pts {
        s = ph::add(s, *p);
    }
    ph::scale(s, 1.0 / pts.len().max(1) as f64)
}

fn project(l: &AxisLine, p: V3) -> V3 {
    let t = ph::dot(ph::sub(p, l.point), l.dir);
    ph::add(l.point, ph::scale(l.dir, t))
}

fn bbox_diag(m: &Mesh) -> f64 {
    m.bounding_box().map_or(1.0, |b| {
        let s = b.size();
        ((s[0] * s[0] + s[1] * s[1] + s[2] * s[2]) as f64).sqrt()
    })
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// Arguments of `set_physics`.
pub(super) struct SetPhysicsArgs {
    pub object: String,
    pub body: Option<BodyKind>,
    pub mass: Option<f32>,
    pub density: Option<f32>,
    pub friction: Option<f32>,
    pub restitution: Option<f32>,
    pub group: Option<String>,
    pub mask: Option<Vec<String>>,
    pub clear: Option<bool>,
}

/// Arguments of `collider`.
pub(super) struct ColliderArgs {
    pub object: String,
    pub shape: Option<ColliderKind>,
    pub tolerance: Option<f32>,
    pub max_hulls: Option<u32>,
    pub max_vertices: Option<u32>,
    pub resolution: Option<u32>,
    pub add: Option<bool>,
}

/// Arguments of `joint`.
pub(super) struct JointArgs {
    pub name: Option<String>,
    pub kind: JointKind,
    pub a: String,
    pub b: String,
    pub anchor: Option<AnchorArg>,
    pub axis: Option<AxisArg>,
    pub limits: Option<JointLimits>,
    pub motor: Option<JointMotor>,
    pub collide: Option<bool>,
}

fn check_name(field: &str, s: &str) -> Result<(), CommandError> {
    if s.trim().is_empty() || s.len() > 64 {
        return Err(CommandError::invalid_with(
            field,
            "must be 1..=64 characters",
            "1..=64 characters",
            "",
        ));
    }
    Ok(())
}

impl Session {
    pub(super) fn set_physics(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        a: SetPhysicsArgs,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&a.object)?;
        let name = self.objects[idx].name.clone();
        if a.clear == Some(true) {
            if a.body.is_some()
                || a.mass.is_some()
                || a.density.is_some()
                || a.friction.is_some()
                || a.restitution.is_some()
                || a.group.is_some()
                || a.mask.is_some()
            {
                return Err(CommandError::invalid_with(
                    "clear",
                    "clear removes all physics and takes no other settings",
                    "clear alone",
                    "send clear on its own, then set_physics again with the new settings",
                ));
            }
            self.save_object(tx, &name);
            self.obj_mut(idx).physics = None;
            let mut res = self.base_result(op, idx);
            res.changed_objects = vec![name.clone()];
            res.physics = Some(json!({"cleared": true}));
            let refs: Vec<String> = self.joints_naming(&name);
            if !refs.is_empty() {
                res.warnings.push(format!(
                    "joints {} still name '{name}' as a; they export only while it has a body",
                    refs.join(", ")
                ));
            }
            return Ok(res);
        }
        if a.mass.is_some() && a.density.is_some() {
            return Err(CommandError::invalid_with(
                "density",
                "give mass or density, not both",
                "mass (kg) or density (kg/m³)",
                "density gives the mass from the closed mesh's volume; mass sets it directly",
            ));
        }
        let mass = a
            .mass
            .map(|m| finite_positive("mass", m, 1e9, "the body's mass in kilograms, e.g. 12.5"))
            .transpose()?;
        let density = a
            .density
            .map(|d| {
                finite_positive(
                    "density",
                    d,
                    MAX_DENSITY,
                    "kg/m³: wood ~600, water 1000, steel ~7850",
                )
            })
            .transpose()?;
        let friction = a
            .friction
            .map(|f| {
                in_range(
                    "friction",
                    f,
                    0.0,
                    100.0,
                    "typical 0.2 (ice-like) to 1.0 (rubber)",
                )
            })
            .transpose()?;
        let restitution = a
            .restitution
            .map(|r| {
                in_range(
                    "restitution",
                    r,
                    0.0,
                    1.0,
                    "0 = no bounce, 1 = perfectly elastic",
                )
            })
            .transpose()?;
        if let Some(g) = &a.group {
            check_name("group", g)?;
        }
        if let Some(ms) = &a.mask {
            for m in ms {
                check_name("mask", m)?;
            }
        }
        let old = self.objects[idx].physics.as_deref().cloned();
        let mut p = old
            .clone()
            .unwrap_or_else(|| ObjectPhysics::new(BodyKind::Dynamic));
        if let Some(b) = a.body {
            p.body = b;
        }
        if p.body != BodyKind::Static
            && p.colliders
                .iter()
                .any(|c| c.shape == ColliderShape::Trimesh)
        {
            return Err(CommandError::invalid_with(
                "body",
                format!(
                    "'{name}' has a trimesh collider, and trimesh colliders are for static bodies only"
                ),
                "static with a trimesh collider; dynamic or kinematic with primitive, convex or decompose colliders",
                format!(
                    "run {{\"op\":\"collider\",\"object\":\"{name}\",\"shape\":\"decompose\"}} (or convex) first, or keep the body static"
                ),
            ));
        }
        if mass.is_some() || density.is_some() {
            p.mass = mass;
            p.density = density;
        }
        if friction.is_some() {
            p.friction = friction;
        }
        if restitution.is_some() {
            p.restitution = restitution;
        }
        if a.group.is_some() {
            p.group = a.group.clone();
        }
        if a.mask.is_some() {
            p.mask = a.mask.clone();
        }
        let m = self.physics_mesh(idx)?;
        let is_closed = closed(&m);
        let mut warnings = Vec::new();
        if p.density.is_some() && !is_closed {
            return Err(CommandError::invalid_with(
                "density",
                format!(
                    "'{name}' is open ({} boundary loops), so it has no volume for a density to fill",
                    m.boundary_loops().len()
                ),
                "a closed mesh (query include closed)",
                "close it first (fill the holes, or solidify a sheet), or give mass instead of density",
            ));
        }
        let s = Solid::from_mesh(&m);
        p.props = None;
        if is_closed {
            let dens = match (p.density, p.mass) {
                (Some(d), _) => Some(d),
                (None, Some(_)) => None,
                (None, None) => Some(DEFAULT_DENSITY),
            };
            let Some(props) = mass_props(&s, dens, p.mass) else {
                return Err(CommandError::invalid_with(
                    "object",
                    format!(
                        "'{name}' encloses no volume (signed volume {}): it is flat or inside out",
                        r6(s.volume())
                    ),
                    "a closed mesh with outward faces",
                    "flip the faces outward (recalculate normals) or give it thickness (solidify)",
                ));
            };
            if p.density.is_none() && p.mass.is_none() {
                warnings.push(format!(
                    "no mass or density given: used density {DEFAULT_DENSITY} kg/m³ (water)"
                ));
            }
            p.props = Some(props);
            if let Some(n) = shells_overlap(&m) {
                warnings.push(format!(
                    "'{name}' has {n} shells whose boxes overlap: volume they share counts twice in the mass; union them (boolean) for an exact mass"
                ));
            }
        } else {
            warnings.push(format!(
                "'{name}' is open: centre of mass and inertia are left to the engine (it derives them from the colliders)"
            ));
        }
        p.props_stamp = geometry_stamp(&m);
        if p.body != BodyKind::Static && p.colliders.is_empty() {
            warnings.push(format!(
                "'{name}' has no colliders yet: add one ({{\"op\":\"collider\",\"object\":\"{name}\",\"shape\":\"auto\"}})"
            ));
        }
        self.save_object(tx, &name);
        let reply = {
            let mut v = json!({"body": body_name(p.body)});
            if let Some(pr) = &p.props {
                if let (Value::Object(dst), Value::Object(src)) = (&mut v, props_json(pr)) {
                    dst.extend(src);
                }
            } else if let Some(mm) = p.mass {
                v["mass"] = json!(r6(mm));
            }
            for (k, x) in [("friction", p.friction), ("restitution", p.restitution)] {
                if let Some(x) = x {
                    v[k] = json!(r6(x));
                }
            }
            if let Some(g) = &p.group {
                v["group"] = json!(g);
            }
            if let Some(ms) = &p.mask {
                v["mask"] = json!(ms);
            }
            v["colliders"] = json!(p.colliders.len());
            v
        };
        self.obj_mut(idx).physics = Some(Arc::new(p));
        let mut res = self.base_result(op, idx);
        res.changed_objects = vec![name];
        res.physics = Some(reply);
        res.warnings = warnings;
        Ok(res)
    }

    pub(super) fn collider(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        a: ColliderArgs,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&a.object)?;
        let name = self.objects[idx].name.clone();
        let shape = a.shape.unwrap_or(ColliderKind::Auto);
        let only = |field: &str, given: bool, ok: bool, which: &str| -> Result<(), CommandError> {
            if given && !ok {
                return Err(CommandError::invalid_with(
                    field,
                    format!("only applies to shape {which}"),
                    format!("shape {which}"),
                    format!("drop {field}, or use shape {which}"),
                ));
            }
            Ok(())
        };
        use ColliderKind as K;
        only("tolerance", a.tolerance.is_some(), shape == K::Auto, "auto")?;
        only(
            "max_hulls",
            a.max_hulls.is_some(),
            shape == K::Decompose,
            "decompose",
        )?;
        only(
            "resolution",
            a.resolution.is_some(),
            shape == K::Decompose,
            "decompose",
        )?;
        only(
            "max_vertices",
            a.max_vertices.is_some(),
            matches!(shape, K::Decompose | K::Convex | K::Auto),
            "convex, decompose or auto",
        )?;
        let tolerance = a
            .tolerance
            .map(|t| {
                in_range(
                    "tolerance",
                    t,
                    0.0,
                    10.0,
                    "0.05 = the shape may differ from the mesh by 5% of its volume",
                )
            })
            .transpose()?
            .unwrap_or(0.05);
        let max_hulls = a
            .max_hulls
            .map(|n| {
                int_range(
                    "max_hulls",
                    n,
                    1,
                    64,
                    "more hulls follow the shape closer but cost more per contact",
                )
            })
            .transpose()?
            .unwrap_or(8);
        let max_vertices = a
            .max_vertices
            .map(|n| {
                int_range(
                    "max_vertices",
                    n,
                    4,
                    256,
                    "vertices per hull; 32-64 is plenty for most props",
                )
            })
            .transpose()?;
        let resolution = a
            .resolution
            .map(|n| int_range("resolution", n, 8, 96, "voxel cells along the longest side"))
            .transpose()?
            .unwrap_or(40);
        let body = self.objects[idx]
            .physics
            .as_ref()
            .map_or(BodyKind::Static, |p| p.body);
        if shape == K::Trimesh && body != BodyKind::Static {
            return Err(CommandError::invalid_with(
                "shape",
                format!(
                    "'{name}' is a {} body; trimesh colliders are for static bodies only",
                    body_name(body)
                ),
                "box, sphere, capsule, cylinder, convex, decompose or auto for moving bodies",
                "use shape decompose (concave parts) or convex; or make it static with set_physics body static",
            ));
        }
        let m = self.physics_mesh(idx)?;
        let s = Solid::from_mesh(&m);
        let is_closed = closed(&m);
        let mut warnings = Vec::new();
        if shape == K::Decompose && !is_closed {
            return Err(CommandError::invalid_with(
                "shape",
                format!(
                    "decompose needs a closed mesh; '{name}' has {} boundary loops",
                    m.boundary_loops().len()
                ),
                "a closed mesh",
                "close it first (fill the holes, or solidify a sheet), or use shape convex",
            ));
        }
        if shape == K::Decompose && s.tris.len() > MAX_DECOMPOSE_TRIS {
            return Err(CommandError::invalid_with(
                "object",
                format!(
                    "'{name}' has {} triangles; decompose reads at most {MAX_DECOMPOSE_TRIS}",
                    s.tris.len()
                ),
                format!("at most {MAX_DECOMPOSE_TRIS} triangles"),
                "decimate a copy and decompose that, or use shape convex",
            ));
        }
        let principal = if is_closed {
            mass_props(&s, Some(1.0), None).map(|p| p.principal_axes)
        } else {
            None
        };
        let com = if is_closed {
            mass_props(&s, Some(1.0), None).map(|p| p.center_of_mass)
        } else {
            None
        };
        let full_hull = convex_hull(&s.pos, None);
        let fit_pts: Vec<V3> = match &full_hull {
            Ok(h) => h.points.clone(),
            Err(_) => s.pos.clone(),
        };
        let flat_err = || {
            CommandError::invalid_with(
                "shape",
                format!("'{name}' is flat (all its points lie in a plane), so it has no convex volume"),
                "a part with thickness",
                "use shape box (a thin box), give it thickness (solidify), or use trimesh on a static body",
            )
        };
        let thin = |sh: Shape, warnings: &mut Vec<String>| -> Shape {
            // A flat part gets a thin box, not a degenerate one.
            if let Shape::Box {
                center,
                rotation,
                half,
            } = &sh
            {
                let mx = half[0].max(half[1]).max(half[2]);
                let floor = (mx * 1e-3).max(1e-6);
                if half.iter().any(|h| *h < floor) {
                    warnings.push(format!(
                        "'{name}' is flat along one box axis: the box is given a thickness of {}",
                        r6(2.0 * floor)
                    ));
                    return Shape::Box {
                        center: *center,
                        rotation: *rotation,
                        half: half.map(|h| h.max(floor)),
                    };
                }
            }
            sh
        };
        let measure = |cands: &[Vec<Shape>]| -> Vec<Option<FitError>> {
            if is_closed {
                fit::fit_errors(&s, cands, 64_000)
                    .into_iter()
                    .map(Some)
                    .collect()
            } else {
                vec![None; cands.len()]
            }
        };
        let hull_capped = |cap: usize| -> Result<(Hull, bool), CommandError> {
            let h = full_hull.clone().map_err(|_| flat_err())?;
            if h.points.len() > cap {
                Ok((
                    convex_hull(&h.points, Some(cap)).map_err(|_| flat_err())?,
                    true,
                ))
            } else {
                Ok((h, false))
            }
        };
        let mut candidates_json = Vec::new();
        let mut chose = String::new();
        let new: Vec<ColliderRec> = match shape {
            K::Trimesh => vec![ColliderRec {
                shape: ColliderShape::Trimesh,
                fit: is_closed.then_some(FitError::default()),
                capped: false,
            }],
            K::Box | K::Sphere | K::Capsule | K::Cylinder => {
                let sh = match shape {
                    K::Box => fit::fit_box(&fit_pts, principal).map(|b| thin(b, &mut warnings)),
                    K::Sphere => fit::fit_sphere(&fit_pts, com),
                    K::Capsule => fit::fit_capsule(&fit_pts, principal),
                    _ => fit::fit_cylinder(&fit_pts, principal),
                }
                .ok_or_else(flat_err)?;
                let f = measure(&[vec![sh.clone()]])[0];
                vec![ColliderRec {
                    shape: ColliderShape::Shape(sh),
                    fit: f,
                    capped: false,
                }]
            }
            K::Convex => {
                let (h, capped) = hull_capped(max_vertices.unwrap_or(64))?;
                let sh = Shape::Convex(h);
                let f = measure(&[vec![sh.clone()]])[0];
                vec![ColliderRec {
                    shape: ColliderShape::Shape(sh),
                    fit: f,
                    capped,
                }]
            }
            K::Auto => {
                let mut cands: Vec<Shape> = Vec::new();
                if let Some(x) = fit::fit_sphere(&fit_pts, com) {
                    cands.push(x);
                }
                if let Some(x) = fit::fit_capsule(&fit_pts, principal) {
                    cands.push(x);
                }
                if let Some(x) = fit::fit_box(&fit_pts, principal) {
                    cands.push(thin(x, &mut warnings));
                }
                if let Some(x) = fit::fit_cylinder(&fit_pts, principal) {
                    cands.push(x);
                }
                let hull = hull_capped(max_vertices.unwrap_or(64)).ok();
                if let Some((h, _)) = &hull {
                    cands.push(Shape::Convex(h.clone()));
                }
                let sets: Vec<Vec<Shape>> = cands.iter().map(|c| vec![c.clone()]).collect();
                let errs = measure(&sets);
                for (c, e) in cands.iter().zip(&errs) {
                    let mut v = json!({"shape": c.kind(), "cost": r6(c.cost())});
                    if let Some(e) = e {
                        v["over"] = json!(e.over);
                        v["under"] = json!(e.under);
                    }
                    candidates_json.push(v);
                }
                let fits = |e: &Option<FitError>| e.is_some_and(|e| e.over + e.under <= tolerance);
                let pick = cands
                    .iter()
                    .zip(&errs)
                    .position(|(c, e)| !matches!(c, Shape::Convex(_)) && fits(e));
                let (i, capped) = match pick {
                    Some(i) => {
                        chose = format!(
                            "{}: the simplest shape within tolerance {}",
                            cands[i].kind(),
                            r6(tolerance)
                        );
                        (i, false)
                    }
                    None => match &hull {
                        Some((_, capped)) => {
                            chose = if is_closed {
                                format!("convex: no primitive within tolerance {}", r6(tolerance))
                            } else {
                                "convex: the mesh is open, so fits cannot be measured".into()
                            };
                            (cands.len() - 1, *capped)
                        }
                        None => {
                            // Flat: the thin box.
                            let i = cands
                                .iter()
                                .position(|c| matches!(c, Shape::Box { .. }))
                                .ok_or_else(flat_err)?;
                            chose = "box: the part is flat".into();
                            (i, false)
                        }
                    },
                };
                vec![ColliderRec {
                    shape: ColliderShape::Shape(cands[i].clone()),
                    fit: errs[i],
                    capped,
                }]
            }
            K::Decompose => {
                let opts = DecomposeOptions {
                    max_hulls,
                    max_vertices: max_vertices.unwrap_or(32),
                    resolution,
                    threshold: 0.01,
                };
                let parts = decompose(&s, &opts).map_err(|_| flat_err())?;
                let shapes: Vec<Shape> = parts
                    .iter()
                    .map(|p| Shape::Convex(p.hull.clone()))
                    .collect();
                let f = measure(std::slice::from_ref(&shapes))[0];
                chose = format!("decompose: {} hulls", parts.len());
                parts
                    .into_iter()
                    .map(|p| ColliderRec {
                        shape: ColliderShape::Shape(Shape::Convex(p.hull)),
                        // The union's fit (per-hull fits are not meaningful).
                        fit: f,
                        capped: p.capped,
                    })
                    .collect()
            }
        };
        if !is_closed && shape != K::Trimesh {
            warnings.push(format!(
                "'{name}' is open: fit errors (volume over/under) need a closed mesh and are left out"
            ));
        }
        if new.iter().any(|c| c.capped) {
            warnings.push(format!(
                "a hull was reduced to its {} furthest points and covers slightly less than the mesh (see fit.under); raise max_vertices to cover more",
                max_vertices.unwrap_or(if shape == K::Decompose { 32 } else { 64 })
            ));
        }
        let tris = s.tris.len();
        let mut p = self.objects[idx]
            .physics
            .as_deref()
            .cloned()
            .unwrap_or_else(|| ObjectPhysics::new(BodyKind::Static));
        let stamp = geometry_stamp(&m);
        if a.add == Some(true) {
            if !p.colliders.is_empty() && p.colliders_stamp != stamp {
                warnings.push(format!(
                    "'{name}' changed since its other colliders were made; run collider again without add to refit them"
                ));
            }
        } else {
            p.colliders.clear();
        }
        p.colliders.extend(new.iter().cloned());
        p.colliders_stamp = stamp;
        let total_cost: f64 = p
            .colliders
            .iter()
            .map(|c| match &c.shape {
                ColliderShape::Shape(s) => s.cost(),
                ColliderShape::Trimesh => tris as f64,
            })
            .sum();
        let mut reply = json!({
            "colliders": new.iter().map(|c| collider_reply(c, tris)).collect::<Vec<_>>(),
            "total_colliders": p.colliders.len(),
            "total_cost": r6(total_cost),
        });
        if !chose.is_empty() {
            reply["chose"] = json!(chose);
        }
        if !candidates_json.is_empty() {
            reply["candidates"] = json!(candidates_json);
        }
        self.save_object(tx, &name);
        self.obj_mut(idx).physics = Some(Arc::new(p));
        let mut res = self.base_result(op, idx);
        res.changed_objects = vec![name];
        res.physics = Some(reply);
        res.warnings = warnings;
        Ok(res)
    }

    /// Names of joints whose `a` is `name`.
    fn joints_naming(&self, name: &str) -> Vec<String> {
        self.objects
            .iter()
            .filter_map(|o| o.physics.as_ref())
            .flat_map(|p| p.joints.iter())
            .filter(|j| j.a == name)
            .map(|j| j.name.clone())
            .collect()
    }

    pub(super) fn joint(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        a: JointArgs,
    ) -> Result<CommandResult, CommandError> {
        let ia = self.require(&a.a)?;
        let ib = self.require(&a.b)?;
        if ia == ib {
            return Err(CommandError::invalid_with(
                "b",
                "a and b must be two different objects",
                "two object names",
                "a joint connects two bodies, e.g. a frame (a) and the gear that turns on it (b)",
            ));
        }
        let (na, nb) = (self.objects[ia].name.clone(), self.objects[ib].name.clone());
        let jname = a.name.clone().unwrap_or_else(|| format!("{na}_{nb}"));
        check_name("name", &jname)?;
        // Limits and motor per type.
        let lim = a.limits.unwrap_or_default();
        let given = |x: &Option<f32>| x.is_some();
        let bad_limit = |field: &str, which: &str| {
            CommandError::invalid_with(
                &format!("limits.{field}"),
                format!("does not apply to a {} joint", joint_name(a.kind)),
                which.to_string(),
                "hinge: min_deg/max_deg; slider: min/max (metres); ball: cone_deg; fixed: no limits",
            )
        };
        let limits: Option<[f64; 2]> = match a.kind {
            JointKind::Fixed => {
                if a.limits.is_some() {
                    return Err(bad_limit("min_deg", "no limits on a fixed joint"));
                }
                None
            }
            JointKind::Hinge => {
                for (f, x) in [
                    ("min", &lim.min),
                    ("max", &lim.max),
                    ("cone_deg", &lim.cone_deg),
                ] {
                    if given(x) {
                        return Err(bad_limit(f, "min_deg, max_deg"));
                    }
                }
                match (lim.min_deg, lim.max_deg) {
                    (None, None) => None,
                    (lo, hi) => {
                        let lo = in_range(
                            "limits.min_deg",
                            lo.unwrap_or(-180.0),
                            -360.0,
                            360.0,
                            "degrees about the axis, e.g. -45",
                        )?;
                        let hi = in_range(
                            "limits.max_deg",
                            hi.unwrap_or(180.0),
                            -360.0,
                            360.0,
                            "degrees about the axis, e.g. 90",
                        )?;
                        if lo > hi {
                            return Err(CommandError::invalid_with(
                                "limits.min_deg",
                                format!("min_deg {lo} is above max_deg {hi}"),
                                "min_deg <= max_deg",
                                "swap them",
                            ));
                        }
                        Some([lo.to_radians(), hi.to_radians()])
                    }
                }
            }
            JointKind::Slider => {
                for (f, x) in [
                    ("min_deg", &lim.min_deg),
                    ("max_deg", &lim.max_deg),
                    ("cone_deg", &lim.cone_deg),
                ] {
                    if given(x) {
                        return Err(bad_limit(f, "min, max (metres)"));
                    }
                }
                match (lim.min, lim.max) {
                    (None, None) => None,
                    (lo, hi) => {
                        let lo = lo.map_or(Ok(-1e6), |x| {
                            in_range("limits.min", x, -1e6, 1e6, "metres along the axis")
                        })?;
                        let hi = hi.map_or(Ok(1e6), |x| {
                            in_range("limits.max", x, -1e6, 1e6, "metres along the axis")
                        })?;
                        if lo > hi {
                            return Err(CommandError::invalid_with(
                                "limits.min",
                                format!("min {lo} is above max {hi}"),
                                "min <= max",
                                "swap them",
                            ));
                        }
                        Some([lo, hi])
                    }
                }
            }
            JointKind::Ball => {
                for (f, x) in [
                    ("min_deg", &lim.min_deg),
                    ("max_deg", &lim.max_deg),
                    ("min", &lim.min),
                    ("max", &lim.max),
                ] {
                    if given(x) {
                        return Err(bad_limit(f, "cone_deg"));
                    }
                }
                lim.cone_deg
                    .map(|c| {
                        in_range(
                            "limits.cone_deg",
                            c,
                            0.0,
                            180.0,
                            "half-angle of the cone the b part may swing in",
                        )
                    })
                    .transpose()?
                    .map(|c| [0.0, c.to_radians()])
            }
        };
        let motor = match (&a.motor, a.kind) {
            (None, _) => None,
            (Some(_), JointKind::Fixed | JointKind::Ball) => {
                return Err(CommandError::invalid_with(
                    "motor",
                    format!("a {} joint has no motor", joint_name(a.kind)),
                    "hinge or slider joints",
                    "drive a hinge (speed_dps) or a slider (speed)",
                ))
            }
            (Some(m), k) => {
                let hinge = k == JointKind::Hinge;
                let (sp_ok, f_ok) = if hinge {
                    (m.speed.is_none(), m.max_force.is_none())
                } else {
                    (m.speed_dps.is_none(), m.max_torque.is_none())
                };
                if !sp_ok || !f_ok {
                    return Err(CommandError::invalid_with(
                        "motor",
                        if hinge {
                            "a hinge motor takes speed_dps (degrees per second) and max_torque (N·m)"
                        } else {
                            "a slider motor takes speed (m/s) and max_force (N)"
                        },
                        "hinge: speed_dps, max_torque, damping; slider: speed, max_force, damping",
                        "",
                    ));
                }
                let speed = if hinge { m.speed_dps } else { m.speed };
                let Some(speed) = speed else {
                    return Err(CommandError::invalid_with(
                        if hinge {
                            "motor.speed_dps"
                        } else {
                            "motor.speed"
                        },
                        "the motor's target speed is required",
                        if hinge {
                            "degrees per second"
                        } else {
                            "metres per second"
                        },
                        if hinge {
                            "e.g. {\"speed_dps\":90}"
                        } else {
                            "e.g. {\"speed\":0.2}"
                        },
                    ));
                };
                let v = in_range(
                    if hinge {
                        "motor.speed_dps"
                    } else {
                        "motor.speed"
                    },
                    speed,
                    -1e6,
                    1e6,
                    "target speed; negative turns the other way",
                )?;
                let f = if hinge { m.max_torque } else { m.max_force };
                let max_force = f
                    .map(|x| {
                        finite_positive(
                            if hinge {
                                "motor.max_torque"
                            } else {
                                "motor.max_force"
                            },
                            x,
                            1e12,
                            "most torque (N·m) or force (N) the motor may use",
                        )
                    })
                    .transpose()?;
                let damping = m
                    .damping
                    .map(|d| {
                        finite_positive(
                            "motor.damping",
                            d,
                            1e6,
                            "how hard the motor holds its speed; 10 reaches it in about 0.1 s",
                        )
                    })
                    .transpose()?
                    .unwrap_or(10.0);
                Some(MotorRec {
                    velocity: if hinge { v.to_radians() } else { v },
                    max_force,
                    damping,
                })
            }
        };
        // Anchor and axis.
        let default_anchor = match a.kind {
            JointKind::Fixed => AnchorArg::Ref(format!("center_of:{nb}")),
            _ => AnchorArg::Ref("pivot".into()),
        };
        let anchor = a.anchor.clone().unwrap_or(default_anchor);
        let res_anchor = self.resolve_anchor(&anchor, ia, ib)?;
        let axis: V3 = match &a.axis {
            Some(AxisArg::Vector(v)) => {
                let d = v.map(f64::from);
                if !(ph::len(d) > 1e-12) || d.iter().any(|x| !x.is_finite()) {
                    return Err(CommandError::invalid_with(
                        "axis",
                        "must be a non-zero direction",
                        "[x, y, z], not all zero, or \"auto\"",
                        "e.g. [0, 0, 1]",
                    ));
                }
                ph::norm(d)
            }
            _ => match (res_anchor.axis, a.kind) {
                (Some(d), _) => d,
                (None, JointKind::Hinge | JointKind::Slider) => {
                    return Err(CommandError::invalid_with(
                        "axis",
                        format!(
                            "\"auto\" needs an anchor that has an axis; {} gives only a point",
                            res_anchor.found
                        ),
                        "[x, y, z], or an anchor of pivot, axis_of:<part> or hole_of:<part>",
                        "give axis as a direction, e.g. [0, 0, 1], or use anchor axis_of:<the part that turns>",
                    ))
                }
                (None, JointKind::Ball) => [0.0, 1.0, 0.0],
                (None, JointKind::Fixed) => [1.0, 0.0, 0.0],
            },
        };
        let mut warnings = Vec::new();
        let moving = |i: usize| {
            self.objects[i]
                .physics
                .as_ref()
                .is_some_and(|p| p.body != BodyKind::Static)
        };
        if !moving(ia) && !moving(ib) {
            warnings.push(format!(
                "neither '{na}' nor '{nb}' can move yet: give the part that turns a dynamic body ({{\"op\":\"set_physics\",\"object\":\"{nb}\",\"body\":\"dynamic\"}})"
            ));
        }
        let rec = JointRec {
            name: jname.clone(),
            kind: a.kind,
            a: na.clone(),
            anchor: res_anchor.point,
            axis,
            limits,
            motor,
            collide: a.collide.unwrap_or(false),
            found: res_anchor.found,
        };
        // A joint of the same name elsewhere is replaced.
        for i in 0..self.objects.len() {
            let has = self.objects[i]
                .physics
                .as_ref()
                .is_some_and(|p| p.joints.iter().any(|j| j.name == jname));
            if has && i != ib {
                let n = self.objects[i].name.clone();
                self.save_object(tx, &n);
                let mut p = self.objects[i].physics.as_deref().cloned().expect("has");
                p.joints.retain(|j| j.name != jname);
                self.obj_mut(i).physics = Some(Arc::new(p));
                warnings.push(format!("replaced joint '{jname}' (it was on '{n}')"));
            }
        }
        self.save_object(tx, &nb);
        let mut p = self.objects[ib]
            .physics
            .as_deref()
            .cloned()
            .unwrap_or_else(|| ObjectPhysics::new(BodyKind::Static));
        if let Some(k) = p.joints.iter().position(|j| j.name == jname) {
            p.joints[k] = rec.clone();
            warnings.push(format!("replaced joint '{jname}'"));
        } else {
            p.joints.push(rec.clone());
        }
        self.obj_mut(ib).physics = Some(Arc::new(p));
        let mut res = self.base_result(op, ib);
        res.changed_objects = vec![nb.clone()];
        res.physics = Some(json!({"joint": joint_json(&rec, &nb)}));
        res.warnings = warnings;
        Ok(res)
    }

    /// `rename_object` of `from` to `to`: joints naming `from` as their `a`
    /// follow (each changed object is saved for undo first).
    pub(super) fn rename_joint_refs(&mut self, tx: &mut Vec<Saved>, from: &str, to: &str) {
        for i in 0..self.objects.len() {
            let hit = self.objects[i]
                .physics
                .as_ref()
                .is_some_and(|p| p.joints.iter().any(|j| j.a == from));
            if !hit {
                continue;
            }
            let n = self.objects[i].name.clone();
            self.save_object(tx, &n);
            let mut p = self.objects[i].physics.as_deref().cloned().expect("hit");
            for j in p.joints.iter_mut().filter(|j| j.a == from) {
                j.a = to.to_string();
            }
            self.obj_mut(i).physics = Some(Arc::new(p));
        }
    }

    /// `query` `include: ["physics"]` for one object.
    pub(super) fn physics_query(&self, idx: usize) -> Value {
        let o = &self.objects[idx];
        let ev = o.evaluated();
        let tris = super::mesh_tris(&ev);
        let mut v = Map::new();
        if let Some(p) = &o.physics {
            let stamp = geometry_stamp(&ev);
            v.insert("body".into(), json!(body_name(p.body)));
            if let Some(pr) = &p.props {
                if let Value::Object(m) = props_json(pr) {
                    v.extend(m);
                }
            } else if let Some(m) = p.mass {
                v.insert("mass".into(), json!(r6(m)));
            }
            for (k, x) in [("friction", p.friction), ("restitution", p.restitution)] {
                if let Some(x) = x {
                    v.insert(k.into(), json!(r6(x)));
                }
            }
            if let Some(g) = &p.group {
                v.insert("group".into(), json!(g));
            }
            if let Some(ms) = &p.mask {
                v.insert("mask".into(), json!(ms));
            }
            v.insert(
                "colliders".into(),
                json!(p
                    .colliders
                    .iter()
                    .map(|c| collider_reply(c, tris))
                    .collect::<Vec<_>>()),
            );
            let mut stale = Vec::new();
            if p.props.is_some() && p.props_stamp != stamp {
                stale.push("mass");
            }
            if !p.colliders.is_empty() && p.colliders_stamp != stamp {
                stale.push("colliders");
            }
            if !stale.is_empty() {
                v.insert("stale".into(), json!(stale));
            }
        }
        let mut joints = Vec::new();
        for q in &self.objects {
            if let Some(p) = &q.physics {
                for j in &p.joints {
                    if q.name == o.name || j.a == o.name {
                        joints.push(joint_json(j, &q.name));
                    }
                }
            }
        }
        if !joints.is_empty() {
            v.insert("joints".into(), json!(joints));
        }
        if super::mesh_tris(&ev) <= MAX_PHYSICS_TRIS {
            match symmetry_axis(&ev) {
                SymmetryAxis::Axis { line, source, .. } => {
                    v.insert(
                        "symmetry_axis".into(),
                        json!({"point": r6v(line.point), "axis": r6v(line.dir), "source": source}),
                    );
                }
                SymmetryAxis::Isotropic => {
                    v.insert("symmetry_axis".into(), json!("isotropic"));
                }
                SymmetryAxis::NotRound { .. } => {}
            }
            let feats = round_features(&ev);
            if !feats.is_empty() {
                v.insert(
                    "round".into(),
                    json!(feats.iter().take(16).map(feature_json).collect::<Vec<_>>()),
                );
            }
        }
        Value::Object(v)
    }
}

// ---------------------------------------------------------------------------
// glTF extras (export / import)
// ---------------------------------------------------------------------------

/// Extras for an export of objects `idxs` (in that order; object `k`'s glTF
/// mesh and node index is `k`, because skeleton nodes come first only when
/// there are skeletons, see `node_base`).
pub(crate) struct PhysicsExport {
    pub node_extras: Vec<Option<Value>>,
    pub scene_extras: Option<Value>,
    pub collider_meshes: Vec<crate::io::gltf::ExtraMesh>,
    pub warnings: Vec<String>,
}

fn shape_khr(s: &Shape) -> (Value, Value, V3, [f64; 4]) {
    // (geometry.shape, rapier, translation, rotation)
    match s {
        Shape::Box {
            center,
            rotation,
            half,
        } => (
            json!({"type":"box","box":{"size": half.map(|h| 2.0 * h)}}),
            json!({"shape":"cuboid","halfExtents": half}),
            *center,
            *rotation,
        ),
        Shape::Sphere { center, radius } => (
            json!({"type":"sphere","sphere":{"radius": radius}}),
            json!({"shape":"ball","radius": radius}),
            *center,
            [0.0, 0.0, 0.0, 1.0],
        ),
        Shape::Capsule {
            center,
            rotation,
            half_height,
            radius,
        } => (
            json!({"type":"capsule","capsule":{"height": 2.0 * half_height, "radiusTop": radius, "radiusBottom": radius}}),
            json!({"shape":"capsule_y","halfHeight": half_height, "radius": radius}),
            *center,
            *rotation,
        ),
        Shape::Cylinder {
            center,
            rotation,
            half_height,
            radius,
        } => (
            json!({"type":"cylinder","cylinder":{"height": 2.0 * half_height, "radiusTop": radius, "radiusBottom": radius}}),
            json!({"shape":"cylinder","halfHeight": half_height, "radius": radius}),
            *center,
            *rotation,
        ),
        Shape::Convex(_) => unreachable!("convex colliders are meshes"),
    }
}

impl Session {
    /// The physics extras for exporting objects `idxs` (export order).
    pub(super) fn physics_export(&self, idxs: &[usize]) -> PhysicsExport {
        let n = idxs.len();
        let mut out = PhysicsExport {
            node_extras: vec![None; n],
            scene_extras: None,
            collider_meshes: Vec::new(),
            warnings: Vec::new(),
        };
        // Node index of export object k: skeleton joint nodes come first.
        let base = self.node_base(idxs);
        let names: Vec<&str> = idxs
            .iter()
            .map(|&i| self.objects[i].name.as_str())
            .collect();
        let mut joints = Vec::new();
        for (k, &i) in idxs.iter().enumerate() {
            let o = &self.objects[i];
            let Some(p) = &o.physics else { continue };
            let ev = o.evaluated();
            let stamp = geometry_stamp(&ev);
            if p.props.is_some() && p.props_stamp != stamp {
                out.warnings.push(format!(
                    "'{}' changed since set_physics: its mass properties are from the old shape; run set_physics again",
                    o.name
                ));
            }
            if !p.colliders.is_empty() && p.colliders_stamp != stamp {
                out.warnings.push(format!(
                    "'{}' changed since its colliders were made; run collider again",
                    o.name
                ));
            }
            let mut v = Map::new();
            v.insert("v".into(), json!(EXTRAS_VERSION));
            v.insert("body".into(), json!(body_name(p.body)));
            if p.body != BodyKind::Static {
                let mut m = Map::new();
                m.insert("isKinematic".into(), json!(p.body == BodyKind::Kinematic));
                if let Some(pr) = &p.props {
                    m.insert("mass".into(), json!(pr.mass));
                    m.insert("centerOfMass".into(), json!(pr.center_of_mass));
                    m.insert("inertiaDiagonal".into(), json!(pr.inertia_diagonal));
                    m.insert("inertiaOrientation".into(), json!(pr.inertia_orientation));
                } else if let Some(mm) = p.mass {
                    m.insert("mass".into(), json!(mm));
                }
                v.insert("motion".into(), Value::Object(m));
            }
            if let Some(d) = p.density {
                v.insert("density".into(), json!(d));
            }
            if p.friction.is_some() || p.restitution.is_some() {
                let mut m = Map::new();
                if let Some(f) = p.friction {
                    m.insert("staticFriction".into(), json!(f));
                    m.insert("dynamicFriction".into(), json!(f));
                }
                if let Some(r) = p.restitution {
                    m.insert("restitution".into(), json!(r));
                }
                v.insert("physicsMaterial".into(), Value::Object(m));
            }
            if p.group.is_some() || p.mask.is_some() {
                let mut m = Map::new();
                if let Some(g) = &p.group {
                    m.insert("collisionSystems".into(), json!([g]));
                }
                if let Some(ms) = &p.mask {
                    m.insert("collideWithSystems".into(), json!(ms));
                }
                v.insert("collisionFilter".into(), Value::Object(m));
            }
            let mut cols = Vec::new();
            for c in &p.colliders {
                let mut cv = Map::new();
                match &c.shape {
                    ColliderShape::Trimesh => {
                        cv.insert("geometry".into(), json!({"mesh": k, "convexHull": false}));
                        cv.insert("rapier".into(), json!({"shape":"trimesh"}));
                    }
                    ColliderShape::Shape(Shape::Convex(h)) => {
                        let mi = n + out.collider_meshes.len();
                        out.collider_meshes.push(crate::io::gltf::ExtraMesh {
                            name: format!("{}.collider{}", o.name, cols.len()),
                            positions: h.points.iter().map(|q| q.map(|x| x as f32)).collect(),
                            indices: h.tris.iter().flatten().copied().collect(),
                        });
                        cv.insert("geometry".into(), json!({"mesh": mi, "convexHull": true}));
                        cv.insert("rapier".into(), json!({"shape":"convex_hull"}));
                    }
                    ColliderShape::Shape(s) => {
                        let (g, r, t, q) = shape_khr(s);
                        cv.insert("translation".into(), json!(t));
                        cv.insert("rotation".into(), json!(q));
                        cv.insert("geometry".into(), json!({"shape": g}));
                        cv.insert("rapier".into(), r);
                    }
                }
                if let Some(f) = c.fit {
                    cv.insert("fit".into(), json!({"over": f.over, "under": f.under}));
                }
                if c.capped {
                    cv.insert("capped".into(), json!(true));
                }
                cols.push(Value::Object(cv));
            }
            v.insert("colliders".into(), json!(cols));
            out.node_extras[k] = Some(json!({ "physics": Value::Object(v) }));
            for j in &p.joints {
                let Some(ka) = names.iter().position(|x| *x == j.a) else {
                    out.warnings.push(format!(
                        "joint '{}' left out: its a ('{}') is not exported",
                        j.name, j.a
                    ));
                    continue;
                };
                joints.push(joint_export(j, &o.name, base + ka, base + k));
            }
        }
        if !joints.is_empty() {
            out.scene_extras = Some(json!({"physics": {"v": EXTRAS_VERSION, "joints": joints}}));
        }
        out
    }

    /// Node index of the first exported object: skeleton joint nodes come
    /// first in the file (one per bone of each skeleton used).
    fn node_base(&self, idxs: &[usize]) -> usize {
        let mut seen: Vec<&str> = Vec::new();
        let mut n = 0;
        for &i in idxs {
            if let Some(sn) = &self.objects[i].skeleton {
                if !seen.contains(&sn.as_str()) {
                    seen.push(sn);
                    n += self.skeleton(sn).map_or(0, |s| s.len());
                }
            }
        }
        n
    }
}

/// KHR-style limits and drives for a joint (attachment frame: local X is
/// the joint axis).
fn joint_export(j: &JointRec, b: &str, node_a: usize, node_b: usize) -> Value {
    let frame = ph::quat_from_basis(ph::basis_with_axis(j.axis, 0));
    let lin3 = json!({"linearAxes":[0,1,2],"min":0.0,"max":0.0});
    let mut limits = Vec::new();
    let mut drives = Vec::new();
    match j.kind {
        JointKind::Fixed => {
            limits.push(lin3);
            limits.push(json!({"angularAxes":[0,1,2],"min":0.0,"max":0.0}));
        }
        JointKind::Hinge => {
            limits.push(lin3);
            limits.push(json!({"angularAxes":[1,2],"min":0.0,"max":0.0}));
            if let Some([lo, hi]) = j.limits {
                limits.push(json!({"angularAxes":[0],"min":lo,"max":hi}));
            }
        }
        JointKind::Slider => {
            limits.push(json!({"linearAxes":[1,2],"min":0.0,"max":0.0}));
            limits.push(json!({"angularAxes":[0,1,2],"min":0.0,"max":0.0}));
            if let Some([lo, hi]) = j.limits {
                limits.push(json!({"linearAxes":[0],"min":lo,"max":hi}));
            }
        }
        JointKind::Ball => {
            limits.push(lin3);
            if let Some([_, cone]) = j.limits {
                limits.push(json!({"angularAxes":[1,2],"max":cone}));
            }
        }
    }
    if let Some(m) = &j.motor {
        let mut d = json!({
            "type": if j.kind == JointKind::Hinge { "angular" } else { "linear" },
            "mode": "acceleration",
            "axis": 0,
            "velocityTarget": m.velocity,
            "stiffness": 0.0,
            "damping": m.damping,
        });
        if let Some(f) = m.max_force {
            d["maxForce"] = json!(f);
        }
        drives.push(d);
    }
    let mut v = json!({
        "name": j.name,
        "type": joint_name(j.kind),
        "a": j.a,
        "b": b,
        "node": node_a,
        "connectedNode": node_b,
        "anchor": j.anchor,
        "axis": j.axis,
        "frame": {"translation": j.anchor, "rotation": frame},
        "limits": limits,
        "enableCollision": j.collide,
        "found": j.found,
    });
    if !drives.is_empty() {
        v["drives"] = json!(drives);
    }
    v
}

impl Session {
    /// `import_gltf`: gives the new objects (`node_of`: name and source
    /// node) the physics in the file's extras.
    pub(super) fn adopt_file_physics(
        &mut self,
        bytes: &[u8],
        node_of: &[(String, Option<usize>)],
        warnings: &mut Vec<String>,
    ) {
        let Ok(ex) = crate::io::gltf::read_extras(bytes) else {
            return;
        };
        if !ex
            .nodes
            .iter()
            .any(|(e, _)| e.as_ref().is_some_and(|e| e.get("physics").is_some()))
        {
            return;
        }
        let mut names: Vec<Option<String>> = vec![None; ex.nodes.len()];
        for (n, node) in node_of {
            if let Some(k) = node.filter(|&k| k < names.len()) {
                names[k] = Some(n.clone());
            }
        }
        let read = |mi: usize| crate::io::gltf::read_mesh_triangles(bytes, mi).ok();
        let per_node = import_physics(&ex.nodes, ex.scene.as_ref(), &names, &read, warnings);
        for (k, p) in per_node.into_iter().enumerate() {
            let (Some(mut p), Some(name)) = (p, names[k].clone()) else {
                continue;
            };
            let Some(i) = self.find(&name) else { continue };
            let stamp = geometry_stamp(&self.objects[i].evaluated());
            p.props_stamp = stamp;
            p.colliders_stamp = stamp;
            self.obj_mut(i).physics = Some(Arc::new(p));
        }
    }
}

/// Reads a collider mesh (positions, triangle indices) by glTF mesh index.
pub(crate) type ReadMesh<'a> = dyn Fn(usize) -> Option<(Vec<[f32; 3]>, Vec<u32>)> + 'a;

/// Reads `extras.physics` back. `node_names[node]` = the session object the
/// node became; `read_mesh` reads a collider mesh by index.
pub(crate) fn import_physics(
    doc_nodes: &[(Option<Value>, bool)],
    scene_extras: Option<&Value>,
    node_names: &[Option<String>],
    read_mesh: &ReadMesh<'_>,
    warnings: &mut Vec<String>,
) -> Vec<Option<ObjectPhysics>> {
    let num = |v: &Value| v.as_f64();
    let v3 = |v: Option<&Value>| -> Option<V3> {
        let a = v?.as_array()?;
        (a.len() == 3)
            .then(|| [num(&a[0]), num(&a[1]), num(&a[2])])
            .and_then(|x| Some([x[0]?, x[1]?, x[2]?]))
    };
    let q4 = |v: Option<&Value>| -> Option<[f64; 4]> {
        let a = v?.as_array()?;
        if a.len() != 4 {
            return None;
        }
        Some([num(&a[0])?, num(&a[1])?, num(&a[2])?, num(&a[3])?])
    };
    let mut out: Vec<Option<ObjectPhysics>> = vec![None; doc_nodes.len()];
    for (ni, (ex, identity)) in doc_nodes.iter().enumerate() {
        let Some(p) = ex.as_ref().and_then(|e| e.get("physics")) else {
            continue;
        };
        let name = node_names[ni]
            .clone()
            .unwrap_or_else(|| format!("node{ni}"));
        if !identity {
            warnings.push(format!(
                "'{name}': physics extras on a transformed node were left out (meshforge writes them on untransformed nodes)"
            ));
            continue;
        }
        if p.get("v").and_then(Value::as_u64) != Some(EXTRAS_VERSION as u64) {
            warnings.push(format!(
                "'{name}': physics extras of an unknown version were left out"
            ));
            continue;
        }
        let body = match p.get("body").and_then(Value::as_str) {
            Some("dynamic") => BodyKind::Dynamic,
            Some("kinematic") => BodyKind::Kinematic,
            _ => BodyKind::Static,
        };
        let mut ph_ = ObjectPhysics::new(body);
        ph_.density = p.get("density").and_then(Value::as_f64);
        if let Some(m) = p.get("motion") {
            let mass = m.get("mass").and_then(Value::as_f64);
            match (
                mass,
                v3(m.get("centerOfMass")),
                v3(m.get("inertiaDiagonal")),
                q4(m.get("inertiaOrientation")),
            ) {
                (Some(mass), Some(com), Some(diag), Some(q)) => {
                    let axes = ph::basis_from_quat(q);
                    // I = R diag Rᵀ
                    let mut inertia = [[0.0; 3]; 3];
                    for r in 0..3 {
                        for c in 0..3 {
                            inertia[r][c] = (0..3).map(|k| axes[k][r] * diag[k] * axes[k][c]).sum();
                        }
                    }
                    let density = ph_.density.unwrap_or(0.0);
                    ph_.props = Some(MassProps {
                        volume: if density > 0.0 { mass / density } else { 0.0 },
                        mass,
                        density,
                        center_of_mass: com,
                        inertia,
                        inertia_diagonal: diag,
                        principal_axes: axes,
                        inertia_orientation: q,
                    });
                    if ph_.density.is_none() {
                        ph_.mass = Some(mass);
                    }
                }
                (Some(mass), ..) => ph_.mass = Some(mass),
                _ => {}
            }
        }
        if let Some(m) = p.get("physicsMaterial") {
            ph_.friction = m.get("dynamicFriction").and_then(Value::as_f64);
            ph_.restitution = m.get("restitution").and_then(Value::as_f64);
        }
        if let Some(f) = p.get("collisionFilter") {
            ph_.group = f
                .get("collisionSystems")
                .and_then(|g| g.get(0))
                .and_then(Value::as_str)
                .map(str::to_string);
            ph_.mask = f
                .get("collideWithSystems")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                });
        }
        for c in p
            .get("colliders")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let fit = c.get("fit").map(|f| FitError {
                over: f.get("over").and_then(Value::as_f64).unwrap_or(0.0),
                under: f.get("under").and_then(Value::as_f64).unwrap_or(0.0),
            });
            let capped = c.get("capped").and_then(Value::as_bool).unwrap_or(false);
            let g = c.get("geometry");
            let shape = if let Some(mi) = g.and_then(|g| g.get("mesh")).and_then(Value::as_u64) {
                if g.and_then(|g| g.get("convexHull")).and_then(Value::as_bool) == Some(true) {
                    match read_mesh(mi as usize) {
                        Some((pos, idx)) if idx.len() >= 12 => {
                            let h = Hull {
                                points: pos.iter().map(|q| q.map(f64::from)).collect(),
                                tris: idx.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect(),
                            };
                            Some(ColliderShape::Shape(Shape::Convex(h)))
                        }
                        _ => None,
                    }
                } else {
                    Some(ColliderShape::Trimesh)
                }
            } else {
                let t = v3(c.get("translation")).unwrap_or([0.0; 3]);
                let q = q4(c.get("rotation")).unwrap_or([0.0, 0.0, 0.0, 1.0]);
                let s = g.and_then(|g| g.get("shape"));
                let ty = s.and_then(|s| s.get("type")).and_then(Value::as_str);
                let body = |k: &str| s.and_then(|s| s.get(k));
                let f =
                    |o: Option<&Value>, k: &str| o.and_then(|o| o.get(k)).and_then(Value::as_f64);
                match ty {
                    Some("box") => v3(body("box").and_then(|b| b.get("size"))).map(|sz| {
                        ColliderShape::Shape(Shape::Box {
                            center: t,
                            rotation: q,
                            half: sz.map(|x| 0.5 * x),
                        })
                    }),
                    Some("sphere") => f(body("sphere"), "radius").map(|r| {
                        ColliderShape::Shape(Shape::Sphere {
                            center: t,
                            radius: r,
                        })
                    }),
                    Some(k @ ("capsule" | "cylinder")) => {
                        match (f(body(k), "height"), f(body(k), "radiusTop")) {
                            (Some(h), Some(r)) => Some(ColliderShape::Shape(if k == "capsule" {
                                Shape::Capsule {
                                    center: t,
                                    rotation: q,
                                    half_height: 0.5 * h,
                                    radius: r,
                                }
                            } else {
                                Shape::Cylinder {
                                    center: t,
                                    rotation: q,
                                    half_height: 0.5 * h,
                                    radius: r,
                                }
                            })),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            };
            match shape {
                Some(shape) => ph_.colliders.push(ColliderRec { shape, fit, capped }),
                None => warnings.push(format!(
                    "'{name}': a collider it could not read was left out"
                )),
            }
        }
        out[ni] = Some(ph_);
    }
    // Joints go on their b node's object.
    let joints = scene_extras
        .and_then(|s| s.get("physics"))
        .filter(|p| p.get("v").and_then(Value::as_u64) == Some(EXTRAS_VERSION as u64))
        .and_then(|p| p.get("joints"))
        .and_then(Value::as_array);
    for j in joints.into_iter().flatten() {
        let node = |k: &str| j.get(k).and_then(Value::as_u64).map(|x| x as usize);
        let (Some(na), Some(nb)) = (node("node"), node("connectedNode")) else {
            continue;
        };
        let (Some(Some(a_name)), true) = (node_names.get(na), nb < out.len()) else {
            warnings.push("a joint whose bodies are not in the file was left out".into());
            continue;
        };
        let kind = match j.get("type").and_then(Value::as_str) {
            Some("fixed") => JointKind::Fixed,
            Some("slider") => JointKind::Slider,
            Some("ball") => JointKind::Ball,
            _ => JointKind::Hinge,
        };
        let (Some(anchor), Some(axis)) = (v3(j.get("anchor")), v3(j.get("axis"))) else {
            continue;
        };
        let limits = j.get("limits").and_then(Value::as_array).and_then(|ls| {
            ls.iter().find_map(|l| {
                let one = |k: &str| {
                    l.get(k)
                        .and_then(Value::as_array)
                        .is_some_and(|a| a.len() == 1 && a[0].as_u64() == Some(0))
                };
                let cone = kind == JointKind::Ball
                    && l.get("angularAxes")
                        .and_then(Value::as_array)
                        .is_some_and(|a| a.len() == 2);
                if (kind == JointKind::Hinge && one("angularAxes"))
                    || (kind == JointKind::Slider && one("linearAxes"))
                {
                    Some([
                        l.get("min").and_then(Value::as_f64)?,
                        l.get("max").and_then(Value::as_f64)?,
                    ])
                } else if cone {
                    Some([0.0, l.get("max").and_then(Value::as_f64)?])
                } else {
                    None
                }
            })
        });
        let motor = j
            .get("drives")
            .and_then(Value::as_array)
            .and_then(|d| d.first())
            .and_then(|d| {
                Some(MotorRec {
                    velocity: d.get("velocityTarget").and_then(Value::as_f64)?,
                    max_force: d.get("maxForce").and_then(Value::as_f64),
                    damping: d.get("damping").and_then(Value::as_f64).unwrap_or(10.0),
                })
            });
        let rec = JointRec {
            name: j
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("joint")
                .to_string(),
            kind,
            a: a_name.clone(),
            anchor,
            axis,
            limits,
            motor,
            collide: j
                .get("enableCollision")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            found: j
                .get("found")
                .and_then(Value::as_str)
                .unwrap_or("imported")
                .to_string(),
        };
        let p = out[nb].get_or_insert_with(|| ObjectPhysics::new(BodyKind::Static));
        p.joints.push(rec);
    }
    out
}
