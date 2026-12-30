//! Scene graph commands: parents, empties, collections, object transforms,
//! linked duplicates, cameras and lights.
//!
//! Every mesh object keeps its vertices in scene space, as always; an
//! object that takes part in a scene op also gets an [`ObjectNode`]: its
//! parent, its collections and its frame (the transform its local space
//! has in the scene). Whole-object moves (`transform`, `place`, `align`,
//! `snap_to_surface`, `set_transform`) move the frame and every descendant
//! with it; edits of some vertices do not. An object without a node has
//! the identity frame and exports as before.
//!
//! Linked duplicates and scatter sets keep no vertices of their own: their
//! content is a [`SharedMesh`] in local space. A command that names one runs
//! on a plain scene-space copy ([`Session::lift_links`]); afterwards
//! ([`Session::settle_scene`]) an unchanged object gets its link back, and a
//! changed one either updates the shared mesh or becomes a plain mesh
//! ([`LinkedEdit`]).

use super::*;
use crate::anim::Trs;
use crate::scene_graph::{
    replicate, transform_mesh, Affine, Camera, Light, LightKind, SHEAR_TOLERANCE,
};
use std::borrow::Cow;

/// An object's place in the scene graph.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjectNode {
    /// Parent object.
    pub parent: Option<String>,
    /// The object's transform in the scene.
    pub frame: Affine,
    /// Collections it is in, sorted.
    pub collections: Vec<String>,
    /// What it holds.
    pub content: ObjectContent,
}

/// What an object holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ObjectContent {
    /// Its own mesh ([`SessionObject::mesh`], scene space), hair or a curve.
    #[default]
    Mesh,
    /// Nothing.
    Empty,
    /// A camera.
    Camera(Camera),
    /// A light.
    Light(Light),
    /// A mesh shared with other objects ([`SessionObject::mesh`] is empty).
    Linked {
        /// The mesh, in the object's space.
        shared: Arc<SharedMesh>,
        /// A scatter set: one transform per copy, in the object's space.
        items: Option<Arc<Vec<Trs>>>,
        /// What an edit does.
        on_edit: LinkedEdit,
    },
}

/// A mesh used by several objects, stored once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SharedMesh {
    /// The mesh, in its users' local space.
    pub mesh: Mesh,
    pub(crate) uv0_generated: bool,
}

impl ObjectContent {
    /// `linked`, `instances`, `empty`, `camera`, `light`, `mesh`.
    pub fn kind(&self) -> &'static str {
        match self {
            ObjectContent::Mesh => "mesh",
            ObjectContent::Empty => "empty",
            ObjectContent::Camera(_) => "camera",
            ObjectContent::Light(_) => "light",
            ObjectContent::Linked { items: None, .. } => "linked",
            ObjectContent::Linked { items: Some(_), .. } => "instances",
        }
    }
}

/// A linked object's mesh and, for a scatter set, its copies.
pub(super) type Shared<'a> = (&'a Arc<SharedMesh>, Option<&'a Arc<Vec<Trs>>>);

/// The arguments of `transform` for a whole object.
pub(super) type Move = (Option<[f32; 3]>, Option<[f32; 3]>, Option<ScaleArg>, Option<Pivot>);

/// A linked object while a command works on its plain copy.
pub(super) struct Lifted {
    name: String,
    index: usize,
    orig: Arc<SessionObject>,
    plain: Arc<SessionObject>,
}

impl Lifted {
    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// Over the budget: the command reads it as empty.
    pub(super) fn left_out(&self) -> bool {
        self.plain.mesh.num_faces() == 0 && self.orig.world_faces() > 0
    }
}

/// What a command moved as whole objects.
#[derive(Default)]
struct Moved {
    /// Object index and the scene-space map it was moved by.
    list: Vec<(usize, Affine)>,
    /// Skinned objects among them whose skeleton has to come along.
    rigs: Vec<usize>,
    /// Objects a mesh command (`transform`, `place`, ...) moved: their
    /// skeleton comes along if nothing else holds it (see `free_rigs`).
    loose: Vec<usize>,
    /// Those whose own transform keys come along, with the map.
    keys: Vec<(usize, Affine)>,
    /// Names, in order.
    names: Vec<String>,
}

/// The whole move of each object: one moved twice (itself, then with its
/// parent) adds up.
fn sum_moves(list: &[(usize, Affine)]) -> std::collections::BTreeMap<usize, Affine> {
    let mut by = std::collections::BTreeMap::new();
    for (i, a) in list {
        by.entry(*i).and_modify(|x: &mut Affine| *x = a.mul(x)).or_insert(*a);
    }
    by
}

pub(super) fn inverse_of(name: &str, f: &Affine) -> Result<Affine, CommandError> {
    f.inverse().ok_or_else(|| {
        CommandError::invalid_with(
            "object",
            format!("'{name}' has a transform that is flat, so it cannot be undone"),
            "an object with non-zero scales",
            "set_transform with a scale repairs it",
        )
    })
}

/// The error for `faces` faces of linked copies written out as real ones.
pub(super) fn copies_over(op: &str, field: &str, faces: u64, limit: u64, total: bool) -> CommandError {
    CommandError::BudgetExceeded {
        op: op.into(),
        estimated_faces: faces,
        limit,
        limit_kind: Some(if total { "total" } else { "object" }.into()),
        field: Some(field.into()),
        hint: format!(
            "every linked copy would become real faces: use the source object or fewer copies (export_glb stores a linked mesh once), or raise {} with set_limits",
            if total { "max_total_faces" } else { "max_faces" }
        ),
    }
}

fn d3(p: [f32; 3]) -> [f64; 3] {
    p.map(f64::from)
}

/// Sine and cosine of `deg`, exact at multiples of 90 degrees.
fn sin_cos_deg(deg: f64) -> (f64, f64) {
    let r = deg % 360.0;
    let q = r / 90.0;
    if q == q.trunc() {
        return match (q as i32).rem_euclid(4) {
            0 => (0.0, 1.0),
            1 => (1.0, 0.0),
            2 => (0.0, -1.0),
            _ => (-1.0, 0.0),
        };
    }
    let a = r * (std::f64::consts::PI / 180.0);
    (libm::sin(a), libm::cos(a))
}

/// Rotation X then Y then Z, times scale; translation `t`.
pub(super) fn trs_affine(t: [f64; 3], deg: [f32; 3], s: [f64; 3]) -> Affine {
    let [x, y, z] = deg.map(|d| sin_cos_deg(d as f64));
    let ((sx, cx), (sy, cy), (sz, cz)) = (x, y, z);
    let r = [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ];
    Affine {
        m: std::array::from_fn(|i| std::array::from_fn(|j| r[i][j] * s[j])),
        t,
    }
}

/// Euler degrees (X then Y then Z) of a unit quaternion.
fn euler_deg(q: [f32; 4]) -> [f32; 3] {
    let a = Affine::from_trs(&Trs {
        rotation: q,
        ..Trs::IDENTITY
    });
    let m = a.m;
    let deg = 180.0 / std::f64::consts::PI;
    let sy = -m[2][0];
    let v = if sy.abs() < 0.999_999_9 {
        [
            libm::atan2(m[2][1], m[2][2]),
            libm::asin(sy),
            libm::atan2(m[1][0], m[0][0]),
        ]
    } else {
        // Straight up or down: X and Z turn about one axis; all of it in X.
        [
            libm::atan2(-m[1][2], m[1][1]),
            std::f64::consts::FRAC_PI_2 * sy.signum(),
            0.0,
        ]
    };
    v.map(|x| {
        let d = (x * deg) as f32;
        if d == 0.0 {
            0.0
        } else {
            d
        }
    })
}

pub(super) fn trs_info(a: &Affine) -> TrsInfo {
    let (t, err) = a.decompose();
    TrsInfo {
        translate: t.translation,
        rotate_deg: euler_deg(t.rotation),
        quaternion: t.rotation,
        scale: t.scale,
        sheared: err > SHEAR_TOLERANCE,
    }
}

/// `eye` looking along -Z at `target`, +Y as near to scene up as it can.
fn look_at(eye: [f64; 3], target: [f64; 3]) -> Option<Affine> {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let unit = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        (l > 0.0 && l.is_finite()).then(|| v.map(|x| x / l))
    };
    let z = unit(sub(eye, target))?;
    let up = if z[1].abs() < 0.999_999 {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, -z[1].signum()]
    };
    let x = unit(cross(up, z))?;
    let y = cross(z, x);
    Some(Affine {
        m: std::array::from_fn(|i| [x[i], y[i], z[i]]),
        t: eye,
    })
}

/// Every (key, object name) `cmd` gives under a key that names objects, at
/// any depth (nested arguments such as colliders' motions or modifiers).
/// A test walks the schema for string fields missing here.
pub(super) fn named_objects(cmd: &Command) -> Vec<(String, String)> {
    const KEYS: &[&str] = &[
        "object", "objects", "target", "with", "from", "to", "ground", "source", "against", "on",
        "occluders", "colliders", "union_colliders", "pin_to", "rest_object", "target_object",
        "from_object", "form", "guides", "cutter",
    ];
    fn walk(v: &Value, out: &mut Vec<(String, String)>) {
        match v {
            Value::Object(map) => {
                for (k, v) in map {
                    if KEYS.contains(&k.as_str()) {
                        match v {
                            Value::String(s) => out.push((k.clone(), s.clone())),
                            Value::Array(a) => out.extend(
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .map(|s| (k.clone(), s.to_string())),
                            ),
                            _ => {}
                        }
                    }
                    walk(v, out);
                }
            }
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut v = serde_json::to_value(cmd).unwrap_or(Value::Null);
    let op = cmd.op_name();
    // One of a few words ("target":"object"), or a vertex group's name.
    if let (Some(m), Some(spec)) = (v.as_object_mut(), schema::OPS.iter().find(|s| s.op == op)) {
        m.retain(|k, _| {
            let word = spec.fields.iter().any(|f| f.name == k && !f.enum_values.is_empty());
            !(word || op == "vertex_group_rename" && k == "to")
        });
    }
    let mut out = Vec::new();
    walk(&v, &mut out);
    out
}

/// The object an undo item is about (one-object items only).
fn item_object(s: &Saved) -> Option<&str> {
    match s {
        Saved::Object { name, .. }
        | Saved::Positions { name, .. }
        | Saved::Modifiers { name, .. }
        | Saved::Pose { name, .. }
        | Saved::ShapeKeys { name, .. }
        | Saved::Node { name, .. }
        | Saved::Visibility { name, .. } => Some(name),
        _ => None,
    }
}

const LINK_HINT: &str = "make_single_user gives the object a mesh of its own";

impl SessionObject {
    /// The object's place in the scene graph (`None`: a root at the scene
    /// origin with its own mesh).
    pub fn node(&self) -> Option<&ObjectNode> {
        self.node.as_deref()
    }

    /// The object's transform in the scene.
    pub fn frame(&self) -> Affine {
        self.node.as_ref().map_or(Affine::IDENTITY, |n| n.frame)
    }

    /// What the object holds.
    pub fn content(&self) -> &ObjectContent {
        const MESH: ObjectContent = ObjectContent::Mesh;
        self.node.as_ref().map_or(&MESH, |n| &n.content)
    }

    /// An empty, camera or light: no mesh at all.
    pub fn is_node_only(&self) -> bool {
        matches!(
            self.content(),
            ObjectContent::Empty | ObjectContent::Camera(_) | ObjectContent::Light(_)
        )
    }

    /// `hair object` or `curve object`: no mesh, and no transform, so no
    /// place below or above another object.
    pub(super) fn placeless(&self) -> Option<&'static str> {
        if self.hair.is_some() {
            Some("hair object")
        } else {
            self.curve.as_ref().map(|_| "curve object")
        }
    }

    /// The shared mesh and, for a scatter set, its copies.
    pub(super) fn shared(&self) -> Option<Shared<'_>> {
        match self.content() {
            ObjectContent::Linked { shared, items, .. } => Some((shared, items.as_ref())),
            _ => None,
        }
    }

    /// The object's mesh in scene space, before modifiers: borrowed for a
    /// plain object, built for a linked duplicate or a scatter set. A set
    /// whose copies have more than `max_faces` faces together is refused
    /// (`budget_exceeded`, naming `op`) before anything is built;
    /// [`Session::check_copies`] checks several objects against the
    /// session's limit.
    pub fn world_mesh(&self, op: &str, max_faces: u64) -> Result<Cow<'_, Mesh>, CommandError> {
        if let Some(m) = self.one_copy() {
            return Ok(m);
        }
        let (s, items) = self.shared().expect("not one copy");
        let items: &[Trs] = items.map_or(&[], |x| x.as_slice());
        let faces = self.world_faces();
        if faces > max_faces {
            return Err(copies_over(op, "object", faces, max_faces, false));
        }
        let f = self.frame();
        let xs: Vec<Affine> = items.iter().map(|x| f.mul(&Affine::from_trs(x))).collect();
        replicate(&s.mesh, &xs).map(Cow::Owned).ok_or_else(|| CommandError::OpFailed {
            op: op.into(),
            reason: format!("the copies of '{}' do not fit one mesh (32-bit ids)", self.name),
        })
    }

    /// [`SessionObject::world_mesh`] of anything but a scatter set.
    pub(super) fn one_copy(&self) -> Option<Cow<'_, Mesh>> {
        match self.shared() {
            None => Some(Cow::Borrowed(&self.mesh)),
            Some((s, None)) => {
                let mut m = s.mesh.clone();
                transform_mesh(&mut m, &self.frame());
                Some(Cow::Owned(m))
            }
            Some((_, Some(_))) => None,
        }
    }

    /// The mesh as stored: the shared one, in the object's space, for a
    /// linked duplicate or a scatter set, else [`SessionObject::mesh`].
    pub fn stored_mesh(&self) -> &Mesh {
        self.shared().map_or(&self.mesh, |(s, _)| &s.mesh)
    }

    /// Faces of [`SessionObject::world_mesh`], without building it.
    pub fn world_faces(&self) -> u64 {
        match self.shared() {
            None => self.mesh.num_faces() as u64,
            Some((s, items)) => {
                (s.mesh.num_faces() as u64).saturating_mul(items.map_or(1, |x| x.len() as u64))
            }
        }
    }

    /// Stats of a linked object (for a scatter set: totals over its copies
    /// and a box around each copy's box) without building its mesh.
    pub(super) fn shared_stats(&self) -> Option<Stats> {
        let (s, items) = self.shared()?;
        let Some(items) = items else {
            return self.one_copy().map(|m| mesh_stats(&m));
        };
        let one = mesh_stats(&s.mesh);
        let n = items.len();
        Some(Stats {
            tris: one.tris * n,
            vertices: one.vertices * n,
            faces: one.faces.map(|f| f * n),
            bbox: self.set_bounds().map(bbox_info),
            ..Default::default()
        })
    }

    /// A scatter set's box: around each copy's transformed box.
    pub(super) fn set_bounds(&self) -> Option<Aabb> {
        self.set_bounds_at(&self.frame())
    }

    /// The same with the object's frame at `f`.
    pub(super) fn set_bounds_at(&self, f: &Affine) -> Option<Aabb> {
        let (s, items) = self.shared()?;
        let b = s.mesh.bounding_box()?;
        let corner = |k: usize| {
            [0, 1, 2].map(|a| if k >> a & 1 == 0 { b.min[a] } else { b.max[a] })
        };
        let one = [Trs::IDENTITY];
        let xs: &[Trs] = items.map_or(&one, |x| x.as_slice());
        Aabb::from_points(xs.iter().flat_map(|x| {
            let a = f.mul(&Affine::from_trs(x));
            (0..8).map(move |k| a.point(corner(k)))
        }))
    }
}

impl Session {
    /// The faces of the objects `names` with every linked copy written out
    /// as real faces, against the session's `max_total_faces`. For callers
    /// that build those meshes themselves (previews, file writers): nothing
    /// is built here. Plain objects alone always pass.
    pub fn check_copies(&self, op: &str, names: &[&str]) -> Result<(), CommandError> {
        self.check_copies_of(op, &names.iter().filter_map(|n| self.find(n)).collect::<Vec<_>>())
    }

    /// [`Session::check_copies`] by object index.
    pub(super) fn check_copies_of(&self, op: &str, idxs: &[usize]) -> Result<(), CommandError> {
        if idxs.iter().all(|&i| self.objects[i].shared().is_none()) {
            return Ok(());
        }
        let faces = idxs.iter().map(|&i| self.objects[i].world_faces()).fold(0, u64::saturating_add);
        if faces > self.max_total_faces() {
            return Err(copies_over(op, "objects", faces, self.max_total_faces(), true));
        }
        Ok(())
    }

    /// True when any object is not a plain mesh.
    fn has_node_content(&self) -> bool {
        self.objects
            .iter()
            .any(|o| !matches!(o.content(), ObjectContent::Mesh))
    }

    /// Object names in `names` (checked, each once, in order).
    pub(super) fn name_list(&self, field: &str, names: &NameList) -> Result<Vec<usize>, CommandError> {
        let mut out: Vec<usize> = match names {
            NameList::One(n) if n == "*" => (0..self.objects.len()).collect(),
            NameList::One(n) => vec![self.require(n)?],
            NameList::Many(ns) => ns.iter().map(|n| self.require(n)).collect::<Result<_, _>>()?,
        };
        let mut seen = std::collections::HashSet::new();
        out.retain(|i| seen.insert(*i));
        if out.is_empty() {
            return Err(CommandError::invalid(field, "names no object"));
        }
        Ok(out)
    }

    fn save_node(&self, tx: &mut Vec<Saved>, idx: usize) {
        let o = &self.objects[idx];
        tx.push(Saved::Node {
            name: o.name.clone(),
            node: o.node.clone(),
        });
    }

    /// The object's node for writing (added when it has none); saved first.
    fn node_mut(&mut self, tx: &mut Vec<Saved>, idx: usize) -> &mut ObjectNode {
        self.save_node(tx, idx);
        self.obj_mut(idx).node.get_or_insert_with(Default::default)
    }

    // ----- linked objects around a command ------------------------------

    /// Refuses commands that need faces on empties, cameras and lights, and
    /// swaps every linked object `cmd` names (all of them for a command
    /// that reads the whole scene) for a plain scene-space copy. Also
    /// returns warnings: sets a scene-wide command leaves out because their
    /// copies are over the budget.
    pub(super) fn lift_links(&mut self, cmd: &Command) -> Result<(Vec<Lifted>, Vec<String>), CommandError> {
        if !self.has_node_content() {
            return Ok(Default::default());
        }
        // These read the scene graph themselves.
        let native = matches!(
            cmd,
            Command::DeleteObject { .. }
                | Command::RenameObject { .. }
                | Command::SetVisibility { .. }
                | Command::Duplicate { .. }
                | Command::Parent { .. }
                | Command::Unparent { .. }
                | Command::AddEmpty { .. }
                | Command::SetTransform { .. }
                | Command::SetOrigin { .. }
                | Command::Collection { .. }
                | Command::MakeSingleUser { .. }
                | Command::SetLinkedEdit { .. }
                | Command::SetCamera { .. }
                | Command::SetLight { .. }
                | Command::CurveCreate { .. }
                | Command::CurveEdit { .. }
                | Command::CurveToMesh { .. }
                | Command::ExportGlb { .. }
                | Command::ExportStl { .. }
                | Command::ExportObj { .. }
                | Command::ExportPly { .. }
                | Command::Export3mf { .. }
                | Command::Checkpoint { .. }
                | Command::Restore { .. }
                | Command::DropCheckpoint { .. }
                | Command::ListCheckpoints {}
                | Command::SetLimits { .. }
                | Command::Undo { .. }
                | Command::Redo { .. }
                | Command::Query { .. }
        );
        if native {
            return Ok(Default::default());
        }
        if let Command::Transform { object, target, faces, vertices, .. } = cmd {
            if self.object(object).is_some_and(|o| whole_frame(o, target, faces, vertices)) {
                return Ok(Default::default());
            }
        }
        let op = cmd.op_name();
        let mut idx: Vec<(String, usize)> = Vec::new();
        for (k, n) in named_objects(cmd) {
            // `scatter` shares its sources' meshes.
            if matches!(cmd, Command::Scatter { .. }) && k != "on" {
                continue;
            }
            // Constraints read where a target is, not its faces (and `from`
            // of a bake names an action).
            if matches!(cmd, Command::ConstraintAdd { .. } | Command::ConstraintSet { .. } | Command::ConstraintBake { .. }) && k != "object" {
                continue;
            }
            let Some(i) = self.find(&n) else { continue };
            let o = &self.objects[i];
            if o.is_node_only() {
                let kind = o.content().kind();
                return Err(CommandError::invalid_with(
                    &k,
                    format!("'{n}' is {} {kind}; {op} works on meshes", article(kind)),
                    "a mesh object",
                    "empties, cameras and lights take set_transform, transform, parent, collection, duplicate, rename_object, set_visibility and delete_object",
                ));
            }
            if o.shared().is_some() {
                idx.push((k, i));
            } else if let Some(s) = o.hair.as_ref().and_then(|h| h.surface.as_deref()).and_then(|s| self.find(s)) {
                // Hair ops read the surface the strands stand on.
                if self.objects[s].shared().is_some() {
                    idx.push((k, s));
                }
            }
        }
        // Commands that read every object when none is named.
        let whole_scene = matches!(
            cmd,
            Command::CheckContacts { .. }
                | Command::BakeAo { .. }
                | Command::BakeNormal { .. }
                | Command::BakeCurvature { .. }
                | Command::BakeThickness { .. }
                | Command::BakeLightmap { .. }
        );
        let named = idx.len();
        if whole_scene {
            for i in 0..self.objects.len() {
                if self.objects[i].shared().is_some() {
                    idx.push(("objects".into(), i));
                }
            }
        }
        let (limit, total) = (self.max_faces(), self.max_total_faces());
        if !idx.is_empty() {
            self.faces_before = self.total_faces();
        }
        let mut built = 0u64;
        let mut out: Vec<Lifted> = Vec::new();
        let mut left: Vec<String> = Vec::new();
        for (at, (k, i)) in idx.into_iter().enumerate() {
            let orig = &self.objects[i];
            if out.iter().any(|l| l.index == i) {
                continue;
            }
            let set = matches!(orig.shared(), Some((_, Some(_))));
            let faces = orig.world_faces();
            let sum = built.saturating_add(faces);
            let over = if set && faces > limit {
                Some((faces, limit, false))
            } else if sum > total {
                Some((sum, total, true))
            } else {
                None
            };
            if let Some((n, max, all)) = over {
                if at >= named {
                    left.push(format!(
                        "{op}: '{}' is a {} of {faces} faces, over the budget, and was left out (raise {} with set_limits to include it)",
                        orig.name,
                        if set { "set of instances" } else { "linked copy" },
                        if all { "max_total_faces" } else { "max_faces" }
                    ));
                    // Read as empty.
                    self.left_out.push(self.objects[i].name.clone());
                    out.push(self.lift(i, Mesh::default()));
                    continue;
                }
                let mut e = copies_over(op, &k, n, max, all);
                if let CommandError::BudgetExceeded { hint, .. } = &mut e {
                    *hint = format!("'{}' does not fit: {hint}", orig.name);
                }
                self.restore_lifted(out);
                return Err(e);
            }
            built = sum;
            let world = match orig.world_mesh(op, u64::MAX) {
                Ok(m) => m.into_owned(),
                Err(e) => {
                    self.restore_lifted(out);
                    return Err(e);
                }
            };
            out.push(self.lift(i, world));
        }
        Ok((out, left))
    }

    /// Swaps linked object `i` for a plain one with the mesh `world`.
    fn lift(&mut self, i: usize, world: Mesh) -> Lifted {
        let orig = &self.objects[i];
        let mut plain = SessionObject::clone(orig);
        plain.mesh = world;
        plain.uv0_generated = orig.shared().is_some_and(|(s, _)| s.uv0_generated);
        if let Some(n) = &mut plain.node {
            n.content = ObjectContent::Mesh;
        }
        plain.gen = Gen {
            linked: orig.gen.now,
            ..Gen::fresh()
        };
        let plain = Arc::new(plain);
        let orig = std::mem::replace(&mut self.objects[i], Arc::clone(&plain));
        Lifted { name: orig.name.clone(), index: i, orig, plain }
    }

    /// Puts lifted objects back (after an error, with `tx` rolled back).
    pub(super) fn restore_lifted(&mut self, lifted: Vec<Lifted>) {
        for l in lifted {
            if let Some(i) = self.find(&l.name) {
                self.objects[i] = l.orig;
            }
        }
    }

    /// After a command: links lifted objects again (or applies their edit),
    /// moves the frames and children of moved objects, and frees children
    /// of deleted ones.
    pub(super) fn settle_scene(
        &mut self,
        tx: &mut Vec<Saved>,
        r: &mut CommandResult,
        lifted: &[Lifted],
    ) -> Result<(), CommandError> {
        let moves = std::mem::take(&mut self.moves);
        // Links first go back to every object whose mesh is untouched, so an
        // edit of one copy (with another as its operand, say) finds all the
        // users of the shared mesh.
        let mut edited: Vec<(*const SharedMesh, String)> = Vec::new();
        let (same, changed): (Vec<&Lifted>, Vec<&Lifted>) = lifted.iter().partition(|l| {
            moves.iter().any(|(n, _)| *n == l.name)
                || self.object(&l.name).is_none_or(|o| o.mesh == l.plain.mesh)
        });
        let mut split = Vec::new();
        for l in same {
            self.settle_link(tx, r, l, true, &mut edited, &mut split)?;
        }
        for l in changed {
            self.settle_link(tx, r, l, false, &mut edited, &mut split)?;
        }
        self.split_off(r, split)?;
        if moves.is_empty() && self.objects.iter().all(|o| o.node.is_none()) {
            return Ok(());
        }
        // Moves: the frame follows, and so does everything below it.
        let movers: Vec<String> = moves.iter().map(|(n, _)| n.clone()).collect();
        let mut moved = Moved::default();
        for (name, a) in moves {
            let Some(i) = self.find(&name) else { continue };
            if self.objects[i].node.is_some() {
                let to = a.mul(&self.objects[i].frame());
                self.check_frame("object", &to)?;
                self.node_mut(tx, i).frame = to;
            }
            moved.list.push((i, a));
            moved.keys.push((i, a));
            moved.loose.push(i);
            self.move_children(tx, &name, &a, &movers, &mut moved)?;
        }
        self.finish_moves(tx, moved, r)?;
        // Parents that no longer exist.
        let names: std::collections::HashSet<&str> =
            self.objects.iter().map(|o| o.name.as_str()).collect();
        let orphans: Vec<usize> = (0..self.objects.len())
            .filter(|&i| {
                self.objects[i]
                    .node()
                    .and_then(|n| n.parent.as_deref())
                    .is_some_and(|p| !names.contains(p))
            })
            .collect();
        if !orphans.is_empty() {
            let mut list = Vec::new();
            for i in orphans {
                self.node_mut(tx, i).parent = None;
                list.push(self.objects[i].name.clone());
            }
            r.warnings.push(format!(
                "the parent of {} is gone; now without a parent, in place",
                quoted(&list)
            ));
        }
        self.settle_far_versions(tx);
        Ok(())
    }

    /// Decides what a command did to one lifted object.
    #[allow(clippy::too_many_arguments)]
    fn settle_link(
        &mut self,
        tx: &mut Vec<Saved>,
        r: &mut CommandResult,
        l: &Lifted,
        same: bool,
        edited: &mut Vec<(*const SharedMesh, String)>,
        split: &mut Vec<String>,
    ) -> Result<(), CommandError> {
        // Undo goes back to the link, not to the plain copy.
        for s in tx.iter_mut() {
            if let Saved::Object { state: Some(a), .. } = s {
                if Arc::ptr_eq(a, &l.plain) {
                    *a = Arc::clone(&l.orig);
                }
            }
        }
        let Some(i) = self.find(&l.name) else {
            tx.retain(|s| match s {
                Saved::Object { .. } => true,
                s => item_object(s) != Some(l.name.as_str()),
            });
            return Ok(());
        };
        if Arc::ptr_eq(&self.objects[i], &l.plain) {
            self.objects[i] = Arc::clone(&l.orig);
            return Ok(());
        }
        let saves = tx
            .iter()
            .filter(|s| matches!(s, Saved::Object { name, .. } if *name == l.name))
            .count();
        if saves > 1 {
            // Removed and made anew under the same name (a join): a new
            // object, not an edit of the link.
            return Ok(());
        }
        // One undo item for the object: back to the link.
        let first = tx
            .iter()
            .position(|s| item_object(s) == Some(l.name.as_str()));
        let mut index = l.index;
        if let Some(at) = first {
            for s in &tx[at..] {
                if let Saved::Object { name, index: k, .. } = s {
                    if *name == l.name {
                        index = *k;
                    }
                }
            }
        }
        let mut k = 0;
        tx.retain(|s| {
            let keep = item_object(s) != Some(l.name.as_str());
            k += 1;
            keep || first == Some(k - 1)
        });
        let undo = Saved::Object {
            name: l.name.clone(),
            index,
            state: Some(Arc::clone(&l.orig)),
        };
        match first {
            Some(at) => tx[at] = undo,
            None => tx.push(undo),
        }

        let ObjectContent::Linked { shared, items, on_edit } = l.orig.content().clone() else {
            unreachable!("only linked objects are lifted")
        };
        let cur = &self.objects[i];
        let own = if !cur.modifiers.is_empty() {
            Some("modifiers")
        } else if cur.skeleton.is_some() {
            Some("a skin")
        } else if !cur.shape_keys.is_empty() {
            Some("shape keys")
        } else if cur.pose != l.orig.pose {
            Some("a pose")
        } else {
            None
        };
        if let Some(what) = own {
            if on_edit == LinkedEdit::SingleUser && items.is_none() {
                split.push(l.name.clone());
                return Ok(());
            }
            return Err(CommandError::invalid_with(
                "object",
                format!("'{}' shares its mesh with other objects, so it cannot have {what} of its own", l.name),
                "an object with its own mesh",
                LINK_HINT,
            ));
        }
        if !same {
            if items.is_some() {
                return Err(CommandError::invalid_with(
                    "object",
                    format!("'{}' is a set of instances; their mesh cannot be edited through it", l.name),
                    "an object with its own mesh",
                    "edit the source object if it is linked, or make_single_user to turn the set into one real mesh",
                ));
            }
            if on_edit == LinkedEdit::SingleUser {
                split.push(l.name.clone());
                return Ok(());
            }
            return self.edit_shared(tx, r, i, l, &shared, edited);
        }
        let o = self.obj_mut(i);
        o.mesh = Mesh::default();
        o.uv0_generated = false;
        let n = o.node.get_or_insert_with(Default::default);
        n.content = ObjectContent::Linked { shared, items, on_edit };
        Ok(())
    }

    /// Objects `split` keep the plain meshes a command gave them, and with
    /// that meshes of their own; refused when they take the session over its
    /// budget. Called once every other link is back, so nothing counts twice.
    fn split_off(&self, r: &mut CommandResult, split: Vec<String>) -> Result<(), CommandError> {
        if split.is_empty() {
            return Ok(());
        }
        let (total, limit) = (self.total_faces(), self.max_total_faces());
        if total > limit && total > self.faces_before {
            return Err(CommandError::BudgetExceeded {
                op: r.op.clone(),
                estimated_faces: total,
                limit,
                limit_kind: Some("total".into()),
                field: Some("object".into()),
                hint: format!("{} would get a mesh of its own instead of a shared one: set_linked_edit with \"all\" changes every copy at once, or raise max_total_faces with set_limits", quoted(&split)),
            });
        }
        for name in split {
            r.warnings.push(format!("'{name}' now has a mesh of its own (it was linked)"));
        }
        Ok(())
    }

    /// Writes an edited plain copy back to the shared mesh, for every user.
    fn edit_shared(
        &mut self,
        tx: &mut Vec<Saved>,
        r: &mut CommandResult,
        i: usize,
        l: &Lifted,
        shared: &Arc<SharedMesh>,
        edited: &mut Vec<(*const SharedMesh, String)>,
    ) -> Result<(), CommandError> {
        let key = Arc::as_ptr(shared);
        if let Some((_, other)) = edited.iter().find(|(p, _)| *p == key) {
            return Err(CommandError::invalid_with(
                "objects",
                format!("'{other}' and '{}' share one mesh, and this command edits both", l.name),
                "one of them, or objects with their own mesh",
                LINK_HINT,
            ));
        }
        edited.push((key, l.name.clone()));
        let inv = inverse_of(&l.name, &l.orig.frame())?;
        let o = self.obj_mut(i);
        let world = std::mem::take(&mut o.mesh);
        let uv0_generated = std::mem::take(&mut o.uv0_generated);
        let mut mesh = world.clone();
        transform_mesh(&mut mesh, &inv);
        // Vertices the edit left alone keep their exact shared position.
        let (was, old) = (l.plain.mesh.positions(), shared.mesh.positions());
        for ((p, w), (a, b)) in mesh
            .positions_mut()
            .iter_mut()
            .zip(world.positions())
            .zip(was.iter().zip(old))
        {
            if w == a {
                *p = *b;
            }
        }
        let new = Arc::new(SharedMesh { mesh, uv0_generated });
        let same_ids = new.mesh.vertex_slots() == shared.mesh.vertex_slots()
            && new.mesh.face_slots() == shared.mesh.face_slots();
        let mut others = Vec::new();
        for k in 0..self.objects.len() {
            let uses = k == i
                || self.objects[k].shared().is_some_and(|(s, _)| Arc::ptr_eq(s, shared));
            if !uses {
                continue;
            }
            if k != i {
                let name = self.objects[k].name.clone();
                self.save_object(tx, &name);
                others.push(name);
            }
            let (_, items) = match l.orig.shared() {
                Some(x) if k == i => x,
                _ => self.objects[k].shared().expect("uses it"),
            };
            let items = items.cloned();
            let o = self.obj_mut(k);
            if k != i && !same_ids {
                o.selection = Selection::empty();
            }
            let n = o.node.get_or_insert_with(Default::default);
            let on_edit = match &n.content {
                ObjectContent::Linked { on_edit, .. } => *on_edit,
                _ => LinkedEdit::All,
            };
            n.content = ObjectContent::Linked { shared: Arc::clone(&new), items, on_edit };
        }
        if !others.is_empty() {
            r.warnings.push(format!(
                "'{}' shares its mesh: {} changed too (make_single_user first to edit it alone)",
                l.name,
                quoted(&others)
            ));
            for n in others {
                if !r.changed_objects.contains(&n) {
                    r.changed_objects.push(n);
                }
            }
        }
        Ok(())
    }

    // ----- moving -------------------------------------------------------

    /// Direct children of `name`.
    fn children(&self, name: &str) -> Vec<usize> {
        (0..self.objects.len())
            .filter(|&i| self.objects[i].node().is_some_and(|n| n.parent.as_deref() == Some(name)))
            .collect()
    }

    /// Moves everything below `name` by `a`, except `movers` (moved by the
    /// command itself) and what is below them.
    fn move_children(
        &mut self,
        tx: &mut Vec<Saved>,
        name: &str,
        a: &Affine,
        movers: &[String],
        moved: &mut Moved,
    ) -> Result<(), CommandError> {
        if self.children(name).is_empty() {
            return Ok(());
        }
        // Built once: a scene may hold thousands of objects.
        let mut kids: std::collections::HashMap<String, Vec<usize>> = Default::default();
        for (i, o) in self.objects.iter().enumerate() {
            if let Some(p) = o.node().and_then(|n| n.parent.clone()) {
                kids.entry(p).or_default().push(i);
            }
        }
        let movers: std::collections::HashSet<&str> = movers.iter().map(String::as_str).collect();
        let mut stack = kids.remove(name).unwrap_or_default();
        while let Some(i) = stack.pop() {
            let n = self.objects[i].name.clone();
            if movers.contains(n.as_str()) {
                continue;
            }
            stack.extend(kids.remove(&n).unwrap_or_default());
            self.move_one(tx, i, a, moved)?;
            moved.names.push(n);
        }
        Ok(())
    }

    /// Moves one object (its mesh and its frame), not its children.
    fn move_one(&mut self, tx: &mut Vec<Saved>, i: usize, a: &Affine, moved: &mut Moved) -> Result<(), CommandError> {
        let to = match self.objects[i].node() {
            Some(n) => {
                let to = a.mul(&n.frame);
                self.check_frame("object", &to)?;
                Some(to)
            }
            None => None,
        };
        moved.list.push((i, *a));
        moved.keys.push((i, *a));
        if self.objects[i].skeleton.is_some() {
            moved.rigs.push(i);
        }
        if matches!(self.objects[i].content(), ObjectContent::Mesh) {
            tx.push(Saved::Object {
                name: self.objects[i].name.clone(),
                index: i,
                state: Some(Arc::clone(&self.objects[i])),
            });
            let o = self.obj_mut(i);
            transform_mesh(&mut o.mesh, a);
            if let (Some(n), Some(to)) = (&mut o.node, to) {
                n.frame = to;
            }
        } else if let Some(to) = to {
            self.node_mut(tx, i).frame = to;
        }
        Ok(())
    }

    /// Ends a command's moves: skeletons and transform keys follow their
    /// objects, and `r` lists what moved.
    fn finish_moves(&mut self, tx: &mut Vec<Saved>, mut moved: Moved, r: &mut CommandResult) -> Result<(), CommandError> {
        self.move_far_versions(tx, &mut moved)?;
        self.free_rigs(&mut moved, r);
        self.move_rigs(tx, &moved, r)?;
        self.move_keys(tx, &moved.keys)?;
        self.scale_animals(tx, &moved, r);
        let mut listed: std::collections::HashSet<String> = r.changed_objects.iter().cloned().collect();
        r.changed_objects
            .extend(moved.names.into_iter().filter(|n| listed.insert(n.clone())));
        Ok(())
    }

    /// The far version of the animal `i`, while it is still on its skeleton.
    pub(super) fn far_of(&self, i: usize) -> Option<usize> {
        let o = &self.objects[i];
        let k = self.find(&o.creature.as_ref()?.far_object)?;
        (k != i && o.skeleton.is_some() && self.objects[k].skeleton == o.skeleton).then_some(k)
    }

    /// An animal takes its far version along.
    fn move_far_versions(&mut self, tx: &mut Vec<Saved>, moved: &mut Moved) -> Result<(), CommandError> {
        let by = sum_moves(&moved.list);
        for (&i, a) in &by {
            let Some(k) = self.far_of(i) else { continue };
            if !by.contains_key(&k) {
                self.move_one(tx, k, a, moved)?;
                moved.names.push(self.objects[k].name.clone());
            }
            // The animal answers for the skeleton of both.
            moved.rigs.retain(|&x| x != k);
            moved.loose.retain(|&x| x != k);
        }
        Ok(())
    }

    /// Which skeletons come along with the objects a mesh command moved. One
    /// that something else uses stays (a garment is fitted by moving it over
    /// the body it shares a skeleton with), and so does any under a stretch
    /// or mirror (where 0.6.0 moved the mesh alone, too), each
    /// with a warning. Animals are left to `move_rigs`, which refuses what
    /// would break them.
    fn free_rigs(&self, moved: &mut Moved, r: &mut CommandResult) {
        if self.as_060() {
            // 0.6.0 moved the mesh alone.
            moved.loose.clear();
            return;
        }
        let by = sum_moves(&moved.list);
        moved.loose.sort_unstable();
        moved.loose.dedup();
        for i in std::mem::take(&mut moved.loose) {
            let (o, a) = (&self.objects[i], by.get(&i).copied().unwrap_or_default());
            let Some(rig) = o.skeleton.as_ref().filter(|_| !a.is_identity()) else { continue };
            let other = self.off_the_move(i, &a, &by).map(|k| &self.objects[k].name);
            if o.creature.is_some() || (other.is_none() && a.is_even()) {
                moved.rigs.push(i);
                continue;
            }
            // A copy is made to be reshaped and weighted anew.
            if r.op == "duplicate" {
                continue;
            }
            let (why, fix) = match other {
                Some(k) => (
                    format!("because '{k}' uses it too"),
                    "move them together: parent them to one object and move that",
                ),
                None => (
                    "as a skeleton cannot be stretched or mirrored".to_string(),
                    "bind it again (auto_weights)",
                ),
            };
            r.warnings.push(format!(
                "'{}' is skinned, and only its mesh moved: the skeleton '{rig}' stayed {why}, so poses and actions no longer fit it; {fix}",
                o.name
            ));
        }
    }

    /// An object on the skeleton of `i` that does not move by `a` with it.
    fn off_the_move(&self, i: usize, a: &Affine, by: &std::collections::BTreeMap<usize, Affine>) -> Option<usize> {
        let rig = &self.objects[i].skeleton;
        (0..self.objects.len())
            .filter(|&k| k != i && self.objects[k].skeleton == *rig)
            .find(|k| !by.get(k).is_some_and(|b| same_move(a, b)))
    }

    /// The height and walking speed of an animal follow its size.
    fn scale_animals(&mut self, tx: &mut Vec<Saved>, moved: &Moved, r: &mut CommandResult) {
        for (i, a) in sum_moves(&moved.list) {
            let s = libm::cbrt(a.det());
            if self.objects[i].creature.is_none() || (s - 1.0).abs() < 1e-6 {
                continue;
            }
            let name = self.objects[i].name.clone();
            self.save_object(tx, &name);
            if let Some(c) = &mut self.obj_mut(i).creature {
                let c = Arc::make_mut(c);
                c.height_m = (f64::from(c.height_m) * s) as f32;
                c.walk_speed_mps = c.walk_speed_mps.map(|v| (f64::from(v) * s) as f32);
            }
            r.creature = self.creature_now(i);
        }
    }

    /// A far version has its animal's parent, transform and collections, so
    /// both are written with the same nodes.
    fn settle_far_versions(&mut self, tx: &mut Vec<Saved>) {
        for i in 0..self.objects.len() {
            let Some(k) = self.far_of(i) else { continue };
            // An animal hung on its own far version keeps its place alone.
            let mut up = self.objects[i].node().and_then(|n| n.parent.clone());
            let mut hung = false;
            while let Some(p) = up.as_deref().and_then(|p| self.object(p)) {
                hung |= p.name == self.objects[k].name;
                up = p.node().and_then(|n| n.parent.clone());
            }
            let place = |o: &SessionObject| {
                o.node().map(|n| (n.parent.clone(), n.frame, n.collections.clone()))
            };
            if hung || place(&self.objects[i]) == place(&self.objects[k]) {
                continue;
            }
            self.save_node(tx, k);
            self.obj_mut(k).node = None;
            let near = Arc::clone(&self.objects[i]);
            self.copy_placement(&near, k);
        }
    }

    /// Moves the skeletons of moved skinned objects with them. Joint keys
    /// and poses are relative to the bind pose, so they come along. Refused
    /// when an object that did not move the same way uses the skeleton.
    fn move_rigs(&mut self, tx: &mut Vec<Saved>, moved: &Moved, r: &mut CommandResult) -> Result<(), CommandError> {
        if moved.rigs.is_empty() {
            return Ok(());
        }
        let by = sum_moves(&moved.list);
        let mut done: Vec<String> = Vec::new();
        for &i in &moved.rigs {
            let Some(rig) = self.objects[i].skeleton.clone() else { continue };
            if done.contains(&rig) {
                continue;
            }
            let a = by.get(&i).copied().unwrap_or_default();
            // Joints turning under an uneven scale would shear, which no
            // joint (or glTF node) can hold.
            if !a.is_even() {
                return Err(CommandError::invalid_with(
                    "object",
                    format!("'{}' is skinned to the skeleton '{rig}', which can be moved, turned and scaled evenly, not stretched or mirrored", self.objects[i].name),
                    "a move with one scale for all axes",
                    if self.objects[i].creature.is_some() {
                        "for other proportions give animal its own fields (leg_length, body_length, girth, ...)"
                    } else {
                        "unparent it first, or scale the mesh before binding it (auto_weights)"
                    },
                ));
            }
            if let Some(k) = self.off_the_move(i, &a, &by) {
                let (o, n) = (&self.objects[k].name, &self.objects[i].name);
                return Err(CommandError::invalid_with(
                    "object",
                    format!("'{n}' is skinned to the skeleton '{rig}', which '{o}' uses too: moving only '{n}' would pull one of them off it"),
                    "every object on the skeleton moved together",
                    "parent all of them to one object (parent with keep_world) and move that, or unparent this one",
                ));
            }
            let Some(at) = self.find_skeleton(&rig) else { continue };
            let mut s = self.skeletons[at].skeleton.clone();
            for b in &mut s.bones {
                b.bind = a.mul(&Affine::from_mat4(&b.bind)).to_mat4();
            }
            if let Err(e) = s.validate() {
                return Err(CommandError::invalid_with(
                    "object",
                    format!("moving '{}' breaks its skeleton '{rig}': {e}", self.objects[i].name),
                    "a move with non-zero scales",
                    "",
                ));
            }
            tx.push(Saved::Skeleton {
                name: rig.clone(),
                index: at,
                state: Some(std::mem::replace(&mut self.skeletons[at].skeleton, s)),
            });
            self.move_constraints(tx, &rig, &a, |k| by.get(&k).is_some_and(|b| same_move(&a, b)));
            r.warnings.push(format!("the skeleton '{rig}' moved with '{}'", self.objects[i].name));
            done.push(rig);
        }
        Ok(())
    }

    /// Gives object `i` the frame `to`, moving its mesh and children.
    fn set_frame(&mut self, tx: &mut Vec<Saved>, i: usize, to: Affine, moved: &mut Moved) -> Result<(), CommandError> {
        if self.objects[i].node.is_none() {
            self.node_mut(tx, i);
        }
        let from = self.objects[i].frame();
        if from != to {
            let name = self.objects[i].name.clone();
            let a = to.mul(&inverse_of(&name, &from)?);
            if !(a.m == Affine::IDENTITY.m && a.t == [0.0; 3]) {
                self.move_one(tx, i, &a, moved)?;
                self.move_children(tx, &name, &a, &[], moved)?;
            }
            // The exact frame asked for, not the product's rounding.
            self.node_mut(tx, i).frame = to;
        }
        Ok(())
    }

    fn parent_frame(&self, i: usize) -> Affine {
        self.objects[i]
            .node()
            .and_then(|n| n.parent.as_deref())
            .and_then(|p| self.object(p))
            .map_or(Affine::IDENTITY, SessionObject::frame)
    }

    fn local_of(&self, i: usize) -> Affine {
        let p = self.parent_frame(i);
        let f = self.objects[i].frame();
        if p.is_identity() {
            f
        } else {
            p.inverse().map_or(f, |i| i.mul(&f))
        }
    }

    // ----- commands -----------------------------------------------------

    fn scene_result(&self, op: &str, i: usize) -> CommandResult {
        let mut r = self.base_result(op, i);
        r.node = Some(self.node_info(i));
        r.changed_objects = vec![self.objects[i].name.clone()];
        r
    }

    /// Frames must stay finite, within range and invertible ([`Affine::is_usable`]).
    fn check_frame(&self, field: &str, f: &Affine) -> Result<(), CommandError> {
        if !f.is_usable() {
            return Err(CommandError::invalid_with(
                field,
                "gives a transform that is not finite, is flat, or leaves ±1e9",
                "positions within ±1e9 and scales from 1e-30 to 1e30",
                COORD_HINT,
            ));
        }
        Ok(())
    }

    /// `parent` / `unparent`.
    #[inline(never)]
    pub(super) fn set_parent(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        objects: NameList,
        to: Option<String>,
        keep_world: bool,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.name_list("objects", &objects)?;
        if to.is_some() {
            let bad = idx.iter().find_map(|&i| self.objects[i].placeless().map(|what| (i, what)));
            if let Some((i, what)) = bad {
                return Err(CommandError::invalid_with(
                    "objects",
                    format!("'{}' is a {what}, which cannot be moved by a parent", self.objects[i].name),
                    "meshes, empties, cameras or lights",
                    "",
                ));
            }
        }
        if let Some(p) = &to {
            let pi = self.require(p)?;
            if let Some(what) = self.objects[pi].placeless() {
                return Err(CommandError::invalid("to", format!("'{p}' is a {what}, which has no transform")));
            }
            // Up from the new parent: none of the children may be on the way.
            let mut at = Some(pi);
            let mut steps = 0;
            while let Some(k) = at {
                if idx.contains(&k) {
                    let c = &self.objects[k].name;
                    let why = if k == pi {
                        format!("'{c}' cannot be its own parent")
                    } else {
                        format!("'{p}' is already below '{c}': that would be a cycle")
                    };
                    return Err(CommandError::invalid_with(
                        "to",
                        why,
                        "an object that is not below any of the children",
                        "unparent it first",
                    ));
                }
                steps += 1;
                if steps > self.objects.len() {
                    break;
                }
                at = self.objects[k].node().and_then(|n| n.parent.as_deref()).and_then(|n| self.find(n));
            }
        }
        let mut moved = Moved::default();
        let mut names = Vec::new();
        // From here on the parent's own moves are followed.
        if let Some(pi) = to.as_deref().and_then(|p| self.find(p)) {
            if self.objects[pi].node.is_none() {
                self.node_mut(tx, pi);
            }
        }
        for &i in &idx {
            let local = self.local_of(i);
            self.node_mut(tx, i).parent = to.clone();
            if !keep_world {
                let f = self.parent_frame(i).mul(&local);
                self.check_frame("keep_world", &f)?;
                self.set_frame(tx, i, f, &mut moved)?;
            }
            names.push(self.objects[i].name.clone());
        }
        let mut res = self.scene_result(op, idx[0]);
        moved.names.splice(0..0, names);
        self.finish_moves(tx, moved, &mut res)?;
        Ok(res)
    }

    /// A new object without a mesh.
    fn insert_node(&mut self, tx: &mut Vec<Saved>, name: String, node: ObjectNode) -> usize {
        self.insert_new_object(tx, name, Mesh::default(), None);
        let i = self.objects.len() - 1;
        self.obj_mut(i).node = Some(Box::new(node));
        i
    }

    fn new_or_unique(&self, name: Option<String>, base: &str) -> Result<String, CommandError> {
        match name {
            Some(n) => self.check_new_name(&n).map(|()| n),
            None => Ok(self.unique_name(base)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn add_empty(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        name: Option<String>,
        translate: Option<[f32; 3]>,
        rotate_deg: Option<[f32; 3]>,
        scl: Option<ScaleArg>,
        parent: Option<String>,
    ) -> Result<CommandResult, CommandError> {
        let name = self.new_or_unique(name, "empty")?;
        let t = finite3("translate", translate.unwrap_or_default())?;
        let r = angles3("rotate_deg", rotate_deg.unwrap_or_default())?;
        let s = finite3("scale", scl.map_or([1.0; 3], ScaleArg::factors))?;
        check_scale(s)?;
        let mut frame = trs_affine(d3(t), r, d3(s));
        if let Some(p) = &parent {
            let pi = self.require(p)?;
            if let Some(what) = self.objects[pi].placeless() {
                return Err(CommandError::invalid("parent", format!("'{p}' is a {what}, which has no transform")));
            }
            frame = self.objects[pi].frame().mul(&frame);
            if self.objects[pi].node.is_none() {
                self.node_mut(tx, pi);
            }
        }
        self.check_frame("translate", &frame)?;
        let i = self.insert_node(
            tx,
            name.clone(),
            ObjectNode { parent, frame, content: ObjectContent::Empty, ..Default::default() },
        );
        let mut res = self.scene_result(op, i);
        res.created_objects = vec![name];
        Ok(res)
    }

    fn require_movable(&self, name: &str) -> Result<usize, CommandError> {
        let i = self.require(name)?;
        if let Some(what) = self.objects[i].placeless() {
            let hint = if what == "curve object" { "curve_edit with \"translate\" moves a curve" } else { "" };
            return Err(CommandError::invalid_with(
                "object",
                format!("'{name}' is a {what}, which has no transform"),
                "a mesh, empty, camera or light",
                hint,
            ));
        }
        Ok(i)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn set_transform(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        translate: Option<[f32; 3]>,
        rotate_deg: Option<[f32; 3]>,
        quaternion: Option<[f32; 4]>,
        scl: Option<ScaleArg>,
        space: TransformSpace,
    ) -> Result<CommandResult, CommandError> {
        let i = self.require_movable(&object)?;
        if rotate_deg.is_some() && quaternion.is_some() {
            return Err(CommandError::invalid("quaternion", "give rotate_deg or quaternion, not both"));
        }
        if translate.is_none() && rotate_deg.is_none() && quaternion.is_none() && scl.is_none() {
            return Err(CommandError::invalid(
                "translate",
                "give at least one of translate, rotate_deg, quaternion, scale",
            ));
        }
        let cur = match space {
            TransformSpace::Local => self.local_of(i),
            TransformSpace::World => self.objects[i].frame(),
        };
        let mut new = cur;
        if rotate_deg.is_some() || quaternion.is_some() || scl.is_some() {
            let (now, _) = cur.decompose();
            let s = match scl {
                Some(s) => finite3("scale", s.factors())?,
                None => now.scale,
            };
            check_scale(s)?;
            new = match (rotate_deg, quaternion) {
                (Some(r), _) => trs_affine([0.0; 3], angles3("rotate_deg", r)?, d3(s)),
                (None, q) => {
                    let q = q.unwrap_or(now.rotation);
                    let l: f32 = q.iter().map(|x| x * x).sum();
                    if !(l.is_finite() && (0.25..=4.0).contains(&l)) {
                        return Err(CommandError::invalid_with(
                            "quaternion",
                            "must be a unit quaternion [x, y, z, w]",
                            "length 1",
                            "no rotation is [0, 0, 0, 1]",
                        ));
                    }
                    Affine::from_trs(&Trs { translation: [0.0; 3], rotation: q, scale: s })
                }
            };
        }
        new.t = match translate {
            Some(t) => d3(finite3("translate", t)?),
            None => cur.t,
        };
        if space == TransformSpace::Local {
            new = self.parent_frame(i).mul(&new);
        }
        self.check_frame("translate", &new)?;
        let mut moved = Moved::default();
        self.set_frame(tx, i, new, &mut moved)?;
        let mut res = self.scene_result(op, i);
        self.finish_moves(tx, moved, &mut res)?;
        Ok(res)
    }

    #[inline(never)]
    pub(super) fn set_origin(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        to: OriginArg,
        reset_axes: bool,
    ) -> Result<CommandResult, CommandError> {
        let i = self.require_movable(&object)?;
        let o = &self.objects[i];
        let at = match to {
            OriginArg::Point(p) => finite3("to", p)?,
            OriginArg::Named(OriginKind::World) => [0.0; 3],
            OriginArg::Named(k) => {
                let m = o.world_mesh(op, self.max_faces())?;
                let Some(b) = m.bounding_box() else {
                    return Err(CommandError::invalid_with(
                        "to",
                        format!("'{object}' has no geometry to take a point from"),
                        "a point [x, y, z] or \"world\"",
                        "set_transform moves an empty, camera or light",
                    ));
                };
                match k {
                    OriginKind::Centroid => vertex_mean(&m),
                    OriginKind::BboxCenter => b.center(),
                    _ => [b.center()[0], b.min[1], b.center()[2]],
                }
            }
        };
        let old = o.frame();
        let mut new = if reset_axes { Affine::IDENTITY } else { old };
        new.t = d3(at);
        self.check_frame("to", &new)?;
        if o.is_node_only() {
            return Err(CommandError::invalid_with(
                "object",
                format!("'{object}' is only a transform: moving its origin would move it"),
                "an object with geometry",
                "use set_transform",
            ));
        }
        let mut warnings = Vec::new();
        if let ObjectContent::Linked { shared, items, on_edit } = o.content().clone() {
            // The local mesh (or the copies) take up the change.
            let a = inverse_of(&object, &new)?.mul(&old);
            let content = match items {
                Some(items) => {
                    let mut out = Vec::with_capacity(items.len());
                    for x in items.iter() {
                        let (t, err) = a.mul(&Affine::from_trs(x)).decompose();
                        if err > SHEAR_TOLERANCE * 10.0 {
                            return Err(CommandError::invalid_with(
                                "reset_axes",
                                "would shear the instances, which only have a position, rotation and scale",
                                "false, or a uniform scale",
                                "",
                            ));
                        }
                        out.push(t);
                    }
                    ObjectContent::Linked { shared, items: Some(Arc::new(out)), on_edit }
                }
                None => {
                    let mut mesh = shared.mesh.clone();
                    transform_mesh(&mut mesh, &a);
                    let users = self.users(&shared);
                    if users > 1 {
                        warnings.push(format!(
                            "'{object}' no longer shares its mesh with {} other object(s): their origins stay",
                            users - 1
                        ));
                    }
                    let shared = Arc::new(SharedMesh { mesh, uv0_generated: shared.uv0_generated });
                    ObjectContent::Linked { shared, items: None, on_edit }
                }
            };
            self.save_object(tx, &object);
            self.obj_mut(i).node.as_mut().expect("linked").content = content;
        }
        self.node_mut(tx, i).frame = new;
        let mut res = self.scene_result(op, i);
        res.warnings = warnings;
        Ok(res)
    }

    /// Objects that use `shared`.
    pub(super) fn users(&self, shared: &Arc<SharedMesh>) -> usize {
        self.objects
            .iter()
            .filter(|o| o.shared().is_some_and(|(s, _)| Arc::ptr_eq(s, shared)))
            .count()
    }

    #[inline(never)]
    pub(super) fn collection(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        name: String,
        objects: NameList,
        action: CollectionAction,
    ) -> Result<CommandResult, CommandError> {
        if name.trim().is_empty() {
            return Err(CommandError::invalid("name", "must not be empty"));
        }
        let idx = self.name_list("objects", &objects)?;
        let mut res = CommandResult { op: op.into(), ..Default::default() };
        for i in idx {
            let has = self.objects[i].node().is_some_and(|n| n.collections.contains(&name));
            if has == (action == CollectionAction::Add) {
                continue;
            }
            let n = self.node_mut(tx, i);
            match action {
                CollectionAction::Add => {
                    n.collections.push(name.clone());
                    n.collections.sort();
                }
                CollectionAction::Remove => n.collections.retain(|c| *c != name),
            }
            res.changed_objects.push(self.objects[i].name.clone());
        }
        if res.changed_objects.is_empty() {
            res.warnings.push(format!(
                "collection: every object is already {} '{name}'; nothing changed",
                if action == CollectionAction::Add { "in" } else { "outside" }
            ));
        }
        Ok(res)
    }

    // ----- linked duplicates --------------------------------------------

    /// Makes plain object `i` a user of a shared mesh.
    pub(super) fn share_mesh(
        &mut self,
        tx: &mut Vec<Saved>,
        i: usize,
        on_edit: LinkedEdit,
    ) -> Result<Arc<SharedMesh>, CommandError> {
        if let Some((s, _)) = self.objects[i].shared() {
            return Ok(Arc::clone(s));
        }
        let o = &self.objects[i];
        let own = [
            (o.hair.is_some(), "is a hair object"),
            (o.curve.is_some(), "is a curve object"),
            (o.is_node_only(), "has no mesh"),
            (!o.modifiers.is_empty(), "has modifiers (apply_modifiers bakes them)"),
            (o.skeleton.is_some(), "is skinned"),
            (!o.shape_keys.is_empty(), "has shape keys"),
            (o.pose.is_some(), "has a pose"),
        ];
        if let Some((_, why)) = own.iter().find(|x| x.0) {
            return Err(CommandError::invalid_with(
                "object",
                format!("'{}' {why}, so its mesh cannot be shared", o.name),
                "a plain mesh object",
                "duplicate without linked makes an ordinary copy",
            ));
        }
        let name = o.name.clone();
        let inv = inverse_of(&name, &o.frame())?;
        self.save_object(tx, &name);
        let o = self.obj_mut(i);
        let mut mesh = std::mem::take(&mut o.mesh);
        transform_mesh(&mut mesh, &inv);
        let shared = Arc::new(SharedMesh {
            mesh,
            uv0_generated: std::mem::take(&mut o.uv0_generated),
        });
        o.node.get_or_insert_with(Default::default).content = ObjectContent::Linked {
            shared: Arc::clone(&shared),
            items: None,
            on_edit,
        };
        Ok(shared)
    }

    /// `duplicate` of a linked object, or with `linked`: the copy shares
    /// the mesh. `None`: an ordinary copy.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn duplicate_node(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        idx: usize,
        name: &str,
        linked: bool,
        on_edit: Option<LinkedEdit>,
        xf: Move,
    ) -> Result<Option<CommandResult>, CommandError> {
        if on_edit.is_some() && !linked {
            return Err(CommandError::invalid("on_edit", "only applies with linked true"));
        }
        let node_only = self.objects[idx].is_node_only();
        let set = matches!(self.objects[idx].shared(), Some((_, Some(_))));
        if !(linked || node_only || set) {
            return Ok(None);
        }
        let object = self.objects[idx].name.clone();
        if linked && !node_only {
            self.share_mesh(tx, idx, on_edit.unwrap_or_default())?;
            match on_edit.unwrap_or_default() {
                LinkedEdit::All => self.link_for_all(tx, idx),
                e => {
                    self.linked_edit(tx, idx, e);
                }
            }
        }
        let src = SessionObject::clone(&self.objects[idx]);
        self.insert_object(tx, name.to_string(), Mesh::default(), None);
        let new = self.objects.len() - 1;
        let o = self.obj_mut(new);
        o.node = src.node;
        o.selection = src.selection;
        o.hidden = src.hidden;
        let mut warnings = Vec::new();
        if xf.0.is_some() || xf.1.is_some() || xf.2.is_some() {
            warnings = self.transform_frame(tx, op, new, xf.0, xf.1, xf.2, xf.3)?.warnings;
        } else if xf.3.is_some() {
            return Err(CommandError::invalid("pivot", "only applies with translate, rotate_deg or scale"));
        }
        let mut res = self.scene_result(op, new);
        res.warnings = warnings;
        res.created_objects = vec![name.to_string()];
        if linked {
            res.changed_objects.push(object);
        }
        Ok(Some(res))
    }

    /// `transform` of a whole object that keeps no vertices of its own.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn transform_frame(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        i: usize,
        translate: Option<[f32; 3]>,
        rotate_deg: Option<[f32; 3]>,
        scl: Option<ScaleArg>,
        pivot: Option<Pivot>,
    ) -> Result<CommandResult, CommandError> {
        if translate.is_none() && rotate_deg.is_none() && scl.is_none() {
            return Err(CommandError::invalid(
                "transform",
                "give at least one of translate, rotate_deg, scale",
            ));
        }
        let t = finite3("translate", translate.unwrap_or_default())?;
        let r = angles3("rotate_deg", rotate_deg.unwrap_or_default())?;
        let s = finite3("scale", scl.map_or([1.0; 3], ScaleArg::factors))?;
        check_scale(s)?;
        let o = &self.objects[i];
        let linked = matches!(o.shared(), Some((_, None)));
        let pv = match pivot.unwrap_or(Pivot::Named(PivotKind::Centroid)) {
            Pivot::Point(p) => d3(finite3("pivot", p)?),
            Pivot::Named(PivotKind::Origin) => [0.0; 3],
            // Linked: as for a plain mesh. The rest turn about their origin.
            Pivot::Named(k) if linked && (r != [0.0; 3] || s != [1.0; 3]) => {
                let m = o.world_mesh(op, self.max_faces())?;
                d3(match k {
                    PivotKind::BboxCenter => m.bounding_box().map_or([0.0; 3], |b| b.center()),
                    _ => vertex_mean(&m),
                })
            }
            _ => o.frame().t,
        };
        let mut a = trs_affine([0.0; 3], r, d3(s));
        let back = a.vector(pv);
        a.t = std::array::from_fn(|k| pv[k] - back[k] + t[k] as f64);
        let f = a.mul(&o.frame());
        self.check_frame("translate", &f)?;
        let mut moved = Moved::default();
        self.set_frame(tx, i, f, &mut moved)?;
        let mut res = self.scene_result(op, i);
        self.finish_moves(tx, moved, &mut res)?;
        Ok(res)
    }

    /// Before the user adds a copy that follows edits of `i`: when `i` is one
    /// of several copies that split off on an edit (as `import_gltf` makes
    /// them), it leaves them for a shared mesh of its own.
    pub(super) fn link_for_all(&mut self, tx: &mut Vec<Saved>, i: usize) {
        let (shared, items) = match self.objects[i].content() {
            ObjectContent::Linked { shared, items, on_edit: LinkedEdit::SingleUser } => {
                (Arc::clone(shared), items.clone())
            }
            _ => return,
        };
        let shared = if self.users(&shared) > 1 { Arc::new(SharedMesh::clone(&shared)) } else { shared };
        self.node_mut(tx, i).content = ObjectContent::Linked { shared, items, on_edit: LinkedEdit::All };
    }

    fn linked_edit(&mut self, tx: &mut Vec<Saved>, i: usize, to: LinkedEdit) -> Vec<String> {
        let Some((s, _)) = self.objects[i].shared() else {
            return Vec::new();
        };
        let s = Arc::clone(s);
        let mut out = Vec::new();
        for k in 0..self.objects.len() {
            let uses = self.objects[k].shared().is_some_and(|(x, _)| Arc::ptr_eq(x, &s));
            if !uses {
                continue;
            }
            if let ObjectContent::Linked { on_edit, .. } = self.objects[k].content() {
                if *on_edit == to {
                    continue;
                }
            }
            if let ObjectContent::Linked { on_edit, .. } = &mut self.node_mut(tx, k).content {
                *on_edit = to;
            }
            out.push(self.objects[k].name.clone());
        }
        out
    }

    pub(super) fn set_linked_edit(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        on_edit: LinkedEdit,
    ) -> Result<CommandResult, CommandError> {
        let i = self.require(&object)?;
        if self.objects[i].shared().is_none() {
            return Err(CommandError::invalid_with(
                "object",
                format!("'{object}' does not share its mesh"),
                "a linked duplicate",
                "duplicate with \"linked\":true makes one",
            ));
        }
        let changed = self.linked_edit(tx, i, on_edit);
        let mut res = self.scene_result(op, i);
        if changed.is_empty() {
            res.warnings.push("set_linked_edit: already set; nothing changed".into());
        }
        res.changed_objects = changed;
        Ok(res)
    }

    #[inline(never)]
    pub(super) fn make_single_user(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        objects: NameList,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.name_list("objects", &objects)?;
        let mut res = CommandResult { op: op.into(), ..Default::default() };
        for i in idx {
            if self.objects[i].shared().is_none() {
                continue;
            }
            self.check_budget_faces(
                op,
                self.objects[i].world_faces(),
                Some("objects"),
                "the copies together have too many faces for one mesh; raise max_faces with set_limits, or keep them as instances",
            )?;
            let name = self.objects[i].name.clone();
            let mesh = self.objects[i].world_mesh(op, u64::MAX)?.into_owned();
            self.save_object(tx, &name);
            let o = self.obj_mut(i);
            o.uv0_generated = o.shared().is_some_and(|(s, _)| s.uv0_generated);
            if matches!(o.shared(), Some((_, Some(_)))) {
                o.selection = Selection::empty();
            }
            o.mesh = mesh;
            o.node.as_mut().expect("linked").content = ObjectContent::Mesh;
            res.changed_objects.push(name);
        }
        match res.changed_objects.as_slice() {
            [] => res
                .warnings
                .push("make_single_user: every object already has its own mesh; nothing changed".into()),
            [one] => {
                let i = self.require(one)?;
                res = self.scene_result(op, i);
            }
            _ => {}
        }
        Ok(res)
    }

    // ----- cameras and lights -------------------------------------------

    /// The camera or light to change (index), or the name of a new one.
    fn device(&self, name: Option<String>, kind: &str) -> Result<Result<usize, String>, CommandError> {
        let Some(n) = name else {
            return Ok(match self.find(kind) {
                Some(i) if self.objects[i].content().kind() == kind => Ok(i),
                _ => Err(self.unique_name(kind)),
            });
        };
        match self.find(&n) {
            Some(i) if self.objects[i].content().kind() == kind => Ok(Ok(i)),
            Some(i) => Err(CommandError::invalid_with(
                "name",
                format!("'{n}' is {} {}, not a {kind}", article(self.kind_of(i)), self.kind_of(i)),
                format!("a {kind}, or a new name"),
                "",
            )),
            None => self.check_new_name(&n).map(|()| Err(n)),
        }
    }

    pub(super) fn kind_of(&self, i: usize) -> &'static str {
        if self.objects[i].hair.is_some() {
            "hair"
        } else if self.objects[i].curve.is_some() {
            "curve"
        } else {
            self.objects[i].content().kind()
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn put_device(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        at: Result<usize, String>,
        content: ObjectContent,
        translate: Option<[f32; 3]>,
        rotate_deg: Option<[f32; 3]>,
        target: Option<[f32; 3]>,
    ) -> Result<CommandResult, CommandError> {
        if rotate_deg.is_some() && target.is_some() {
            return Err(CommandError::invalid("look_at", "give rotate_deg or look_at, not both"));
        }
        let mut f = match &at {
            Ok(i) => self.objects[*i].frame(),
            Err(_) => Affine::IDENTITY,
        };
        if let Some(t) = translate {
            f.t = d3(finite3("translate", t)?);
        }
        if let Some(r) = rotate_deg {
            f.m = trs_affine([0.0; 3], angles3("rotate_deg", r)?, [1.0; 3]).m;
        }
        if let Some(p) = target {
            f = look_at(f.t, d3(finite3("look_at", p)?)).ok_or_else(|| {
                CommandError::invalid_with(
                    "look_at",
                    "is the object's own position",
                    "another point",
                    "give translate too, to move it away from there",
                )
            })?;
        }
        self.check_frame("translate", &f)?;
        let mut moved = Moved::default();
        let (i, new) = match at {
            Ok(i) => {
                self.set_frame(tx, i, f, &mut moved)?;
                self.node_mut(tx, i).content = content;
                (i, false)
            }
            Err(name) => (
                self.insert_node(tx, name, ObjectNode { frame: f, content, ..Default::default() }),
                true,
            ),
        };
        let mut res = self.scene_result(op, i);
        self.finish_moves(tx, moved, &mut res)?;
        if new {
            res.created_objects = vec![self.objects[i].name.clone()];
        }
        Ok(res)
    }

    #[inline(never)]
    pub(super) fn set_camera(&mut self, tx: &mut Vec<Saved>, op: &str, cmd: Command) -> Result<CommandResult, CommandError> {
        let Command::SetCamera {
            name, projection, fov_deg, height, aspect, near, far, translate, rotate_deg, look_at,
        } = cmd
        else {
            unreachable!("dispatched on SetCamera")
        };
        let at = self.device(name, "camera")?;
        let old = at.as_ref().ok().map(|&i| match self.objects[i].content() {
            ObjectContent::Camera(c) => *c,
            _ => unreachable!("device checks the kind"),
        });
        let (was, o_near, o_far) = match old {
            Some(Camera::Perspective { znear, zfar, .. }) => (Some(CameraProjection::Perspective), znear, zfar),
            Some(Camera::Orthographic { znear, zfar, .. }) => (Some(CameraProjection::Orthographic), znear, Some(zfar)),
            None => (None, 0.1, Some(1000.0)),
        };
        let proj = projection.or(was).unwrap_or(CameraProjection::Perspective);
        let pos = |f: &str, v: Option<f32>| match v {
            Some(x) if !(x.is_finite() && x > 0.0 && in_coord_range(x)) => Err(CommandError::invalid_with(
                f,
                format!("must be a positive number, got {x}"),
                "> 0",
                "",
            )),
            v => Ok(v),
        };
        let znear = pos("near", near)?.unwrap_or(o_near);
        let zfar = pos("far", far)?.or(o_far);
        if zfar.is_some_and(|f| f <= znear) {
            return Err(CommandError::invalid_with(
                "far",
                format!("must be beyond near ({znear})"),
                format!("> {znear}"),
                "",
            ));
        }
        let aspect = pos("aspect", aspect)?;
        let height = pos("height", height)?;
        let cam = match proj {
            CameraProjection::Perspective => {
                if height.is_some() {
                    return Err(CommandError::invalid("height", "applies to an orthographic camera; use fov_deg"));
                }
                if let Some(d) = fov_deg {
                    if !(d > 0.0 && d < 180.0) {
                        return Err(CommandError::invalid_with("fov_deg", format!("must be between 0 and 180, got {d}"), "0..180, both excluded", "50 is a normal lens"));
                    }
                }
                let (y, a) = match old {
                    Some(Camera::Perspective { yfov, aspect, .. }) => (yfov, aspect),
                    _ => (radians(50.0), None),
                };
                Camera::Perspective {
                    yfov: fov_deg.map_or(y, radians),
                    aspect: aspect.or(a),
                    znear,
                    zfar,
                }
            }
            CameraProjection::Orthographic => {
                if fov_deg.is_some() {
                    return Err(CommandError::invalid("fov_deg", "applies to a perspective camera; use height"));
                }
                let (x, y) = match old {
                    Some(Camera::Orthographic { xmag, ymag, .. }) => (xmag, ymag),
                    _ => (2.5 * 16.0 / 9.0, 2.5),
                };
                let ymag = height.map_or(y, |h| h * 0.5);
                Camera::Orthographic {
                    xmag: ymag * aspect.unwrap_or(x / y),
                    ymag,
                    znear,
                    zfar: zfar.unwrap_or(1000.0f32.max(znear * 2.0)),
                }
            }
        };
        self.put_device(tx, op, at, ObjectContent::Camera(cam), translate, rotate_deg, look_at)
    }

    #[inline(never)]
    pub(super) fn set_light(&mut self, tx: &mut Vec<Saved>, op: &str, cmd: Command) -> Result<CommandResult, CommandError> {
        let Command::SetLight {
            name, kind, color, intensity, range, angle_deg, blend, translate, rotate_deg, look_at,
        } = cmd
        else {
            unreachable!("dispatched on SetLight")
        };
        let at = self.device(name, "light")?;
        let old = at.as_ref().ok().map(|&i| match self.objects[i].content() {
            ObjectContent::Light(l) => *l,
            _ => unreachable!("device checks the kind"),
        });
        let was = old.map(|l| light_kind(&l));
        let k = kind.or(was).unwrap_or(LightKindArg::Point);
        let same = was == Some(k);
        let color = match color {
            Some(c) => {
                if c.iter().any(|x| !(0.0..=1.0).contains(x)) {
                    return Err(CommandError::invalid_with("color", "must be three numbers from 0 to 1", "0..=1 each", "use intensity for brightness"));
                }
                c
            }
            None => old.map_or([1.0; 3], |l| l.color),
        };
        let intensity = match intensity {
            Some(x) if !(x.is_finite() && x >= 0.0) => {
                return Err(CommandError::invalid_with("intensity", format!("must be >= 0, got {x}"), ">= 0", ""));
            }
            Some(x) => x,
            None => match old {
                Some(l) if same || !(k == LightKindArg::Sun || was == Some(LightKindArg::Sun)) => l.intensity,
                _ if k == LightKindArg::Sun => 3.0,
                _ => 100.0,
            },
        };
        if k == LightKindArg::Sun && range.is_some() {
            return Err(CommandError::invalid("range", "a sun has no range"));
        }
        if let Some(x) = range {
            if !(x.is_finite() && x > 0.0) {
                return Err(CommandError::invalid_with("range", format!("must be > 0, got {x}"), "> 0", ""));
            }
        }
        if k != LightKindArg::Spot {
            for (f, given) in [("angle_deg", angle_deg.is_some()), ("blend", blend.is_some())] {
                if given {
                    return Err(CommandError::invalid(f, "only applies to a spot light"));
                }
            }
        }
        let light = Light {
            kind: match k {
                LightKindArg::Sun => LightKind::Directional,
                LightKindArg::Point => LightKind::Point,
                LightKindArg::Spot => {
                    if let Some(a) = angle_deg {
                        if !(a > 0.0 && a <= 180.0) {
                            return Err(CommandError::invalid_with("angle_deg", format!("must be above 0 and at most 180, got {a}"), "0..=180, 0 excluded", ""));
                        }
                    }
                    if let Some(b) = blend {
                        if !(0.0..=1.0).contains(&b) {
                            return Err(CommandError::invalid_with("blend", format!("must be in 0..=1, got {b}"), "0..=1", ""));
                        }
                    }
                    let (oi, oo) = match old.map(|l| l.kind) {
                        Some(LightKind::Spot { inner, outer }) => (inner, outer),
                        _ => (radians(22.5) * 0.85, radians(22.5)),
                    };
                    let outer = angle_deg.map_or(oo, |a| radians(a * 0.5));
                    let b = blend.unwrap_or(1.0 - oi / oo);
                    // glTF: inner strictly below outer.
                    let inner = (outer * (1.0 - b)).min(outer * 0.999).max(0.0);
                    LightKind::Spot { inner, outer }
                }
            },
            color,
            intensity,
            range: if k == LightKindArg::Sun { None } else { range.or(old.and_then(|l| l.range)) },
        };
        self.put_device(tx, op, at, ObjectContent::Light(light), translate, rotate_deg, look_at)
    }

    // ----- reports ------------------------------------------------------

    pub(super) fn node_info(&self, i: usize) -> NodeInfo {
        let o = &self.objects[i];
        let content = o.content();
        let (mut users, mut on_edit, mut instances) = (None, None, None);
        let device = match content {
            ObjectContent::Linked { shared, items, on_edit: e } => {
                users = Some(self.users(shared));
                on_edit = Some(*e);
                instances = items.as_ref().map(|x| x.len());
                None
            }
            ObjectContent::Camera(c) => Some(camera_info(c)),
            ObjectContent::Light(l) => Some(light_info(l)),
            _ => None,
        };
        NodeInfo {
            kind: self.kind_of(i),
            parent: o.node().and_then(|n| n.parent.clone()),
            children: self.children(&o.name).into_iter().map(|k| self.objects[k].name.clone()).collect(),
            local: trs_info(&self.local_of(i)),
            world: trs_info(&o.frame()),
            collections: o.node().map_or(Vec::new(), |n| n.collections.clone()),
            users,
            on_edit,
            instances,
            device,
        }
    }

    /// Children of `from` now name `to` as their parent (`rename_object`).
    pub(super) fn rename_parent(&mut self, tx: &mut Vec<Saved>, from: &str, to: &str) {
        for i in self.children(from) {
            self.node_mut(tx, i).parent = Some(to.to_string());
        }
    }

    /// Copies `from`'s parent, frame and collections to object `i` (just
    /// made: covered by its own undo item).
    pub(super) fn copy_placement(&mut self, from: &SessionObject, i: usize) {
        if let Some(n) = from.node() {
            self.obj_mut(i).node = Some(Box::new(ObjectNode {
                content: ObjectContent::Mesh,
                ..n.clone()
            }));
        }
    }
}

/// `transform` moves the frame only: the whole of an object without
/// vertices of its own.
pub(super) fn whole_frame(
    o: &SessionObject,
    target: &Option<Target>,
    faces: &Option<Vec<u32>>,
    vertices: &Option<Vec<u32>>,
) -> bool {
    if matches!(o.content(), ObjectContent::Mesh) {
        return false;
    }
    let whole = faces.is_none()
        && vertices.is_none()
        && match target {
            Some(Target::Object) => true,
            Some(Target::Selection) => false,
            None => o.selection.is_empty(),
        };
    whole || o.is_node_only()
}

/// Two moves that differ by rounding only.
fn same_move(a: &Affine, b: &Affine) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() <= 1e-6 * (1.0 + x.abs().max(y.abs()));
    (0..3).all(|i| near(a.t[i], b.t[i]) && (0..3).all(|j| near(a.m[i][j], b.m[i][j])))
}

pub(super) fn vertex_mean(m: &Mesh) -> [f32; 3] {
    let mut s = [0.0f64; 3];
    let mut n = 0usize;
    for v in m.vertices() {
        let p = m.position(v);
        (0..3).for_each(|k| s[k] += p[k] as f64);
        n += 1;
    }
    s.map(|x| (x / n.max(1) as f64) as f32)
}

pub(super) fn article(word: &str) -> &'static str {
    match word {
        "instances" => "a set of",
        "empty" => "an",
        _ => "a",
    }
}

/// `'a', 'b' and 3 more`.
pub(super) fn quoted(names: &[String]) -> String {
    let head: Vec<String> = names.iter().take(8).map(|n| format!("'{n}'")).collect();
    match names.len().saturating_sub(8) {
        0 => head.join(", "),
        k => format!("{} and {k} more", head.join(", ")),
    }
}

fn radians(deg: f32) -> f32 {
    (deg as f64 * (std::f64::consts::PI / 180.0)) as f32
}

fn degrees(rad: f32) -> f32 {
    // Four decimals: 50 degrees reads 50, not 50.000004.
    let d = rad as f64 * (180.0 / std::f64::consts::PI);
    ((d * 1e4).round() / 1e4) as f32
}

fn light_kind(l: &Light) -> LightKindArg {
    match l.kind {
        LightKind::Directional => LightKindArg::Sun,
        LightKind::Point => LightKindArg::Point,
        LightKind::Spot { .. } => LightKindArg::Spot,
    }
}

fn camera_info(c: &Camera) -> DeviceInfo {
    match *c {
        Camera::Perspective { yfov, aspect, znear, zfar } => DeviceInfo {
            projection: Some(CameraProjection::Perspective),
            fov_deg: Some(degrees(yfov)),
            aspect,
            near: Some(znear),
            far: zfar,
            ..Default::default()
        },
        Camera::Orthographic { xmag, ymag, znear, zfar } => DeviceInfo {
            projection: Some(CameraProjection::Orthographic),
            height: Some(ymag * 2.0),
            aspect: Some(xmag / ymag),
            near: Some(znear),
            far: Some(zfar),
            ..Default::default()
        },
    }
}

fn light_info(l: &Light) -> DeviceInfo {
    let (angle_deg, blend) = match l.kind {
        LightKind::Spot { inner, outer } => (
            Some(degrees(outer * 2.0)),
            Some(((1.0 - inner / outer) * 1e4).round() / 1e4),
        ),
        _ => (None, None),
    };
    DeviceInfo {
        kind: Some(light_kind(l)),
        color: Some(l.color),
        intensity: Some(l.intensity),
        range: l.range,
        angle_deg,
        blend,
        ..Default::default()
    }
}
