//! The agent command API: a [`Session`] of named objects driven by
//! [`Command`]s, with undo/redo.
//!
//! The same contract serves native callers and wasm:
//!
//! * [`Session::apply`] takes a typed [`Command`] and returns a
//!   [`CommandResult`] or a [`CommandError`];
//! * [`Session::apply_json`] takes the command as JSON (or a JSON array of
//!   commands) and returns JSON: `{"ok":true,"result":{...}}` or
//!   `{"ok":false,"error":{"code":...,"message":...}}`.
//!
//! Every result reports what changed (objects, new/deleted face and vertex
//! ids, counts, the selection), so an agent can chain the next command.
//! A failed command changes nothing. The JSON shapes are documented for
//! agents in `docs/command-api.md`.
//!
//! Edit ops that live in `crate::ops` (extrude, subdivide, mirror,
//! merge_by_distance, loop_cut) are dispatched through `command/edit_ops.rs`,
//! the single integration point for them.

mod anim_cmd;
mod animal_cmd;
mod asset_cmd;
mod vehicle_cmd;
mod bake_cmd;
mod budget;
mod checkpoints;
mod constraint_cmd;
mod constraint_types;
mod contact_geo;
mod edit_c;
mod edit_cut;
mod edit_dissolve;
mod edit_fill;
mod edit_b;

#[cfg(test)]
thread_local! {
    /// Test-only count of object-name steps: objects scanned by `find`,
    /// names probed by `unique_names`, map entries built.
    static NAME_STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn count_name_steps(n: usize) {
    NAME_STEPS.with(|c| c.set(c.get() + n as u64));
}

/// Test-only: name steps counted on this thread so far.
#[cfg(test)]
fn name_steps() -> u64 {
    NAME_STEPS.with(|c| c.get())
}
mod edit_ops;
pub(crate) mod cloth_cmd;
mod file_cmd;
mod fit_cmd;
mod garment_cmd;
mod hair_cards_cmd;
mod hair_fur_cmd;
mod curve_cmd;
mod hair_cmd;
mod hair_groom;
mod hair_texture;
pub mod hints;
mod import_names;
mod normals_cmd;
mod ops_ext;
mod parts;
mod place_cmd;
mod pose_cmd;
mod preview;
mod reply;
mod rig_cmd;
pub mod schema;
pub mod schema_export;
mod scatter_cmd;
mod scene_cmd;
mod select;
mod shapes;
mod remesh_cmd;
mod sweep_cmd;
mod tags;
mod weights_cmd;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_anim;
#[cfg(all(test, feature = "decimate", feature = "uv", feature = "weights"))]
mod tests_animal;
#[cfg(test)]
mod tests_asset;
#[cfg(test)]
mod tests_vehicle;
#[cfg(test)]
mod tests_garment;
#[cfg(test)]
mod tests_checkpoints;
#[cfg(test)]
mod tests_cloth;
#[cfg(test)]
mod tests_cloth_moving;
#[cfg(test)]
mod tests_constraints;
#[cfg(test)]
mod tests_curve;
#[cfg(test)]
mod tests_cut;
#[cfg(test)]
mod tests_edit_c;
#[cfg(test)]
mod tests_edit_tools;
#[cfg(test)]
mod tests_fit;
#[cfg(test)]
mod tests_hair;
#[cfg(all(test, feature = "png"))]
mod tests_hair_texture;
#[cfg(test)]
mod tests_hair_cards;
#[cfg(test)]
mod tests_hair_fur;
#[cfg(test)]
mod tests_edit_b;
#[cfg(test)]
mod tests_bases;
#[cfg(test)]
mod tests_live;
#[cfg(test)]
mod tests_remesh;
#[cfg(test)]
mod tests_followups;
#[cfg(test)]
mod tests_mod_wrap;
#[cfg(test)]
mod tests_modifiers;
#[cfg(all(test, feature = "boolean"))]
mod tests_mod_boolean;
#[cfg(test)]
mod tests_mod_weld;
#[cfg(test)]
mod tests_mod_deform;
#[cfg(test)]
mod tests_import_names;
#[cfg(test)]
mod tests_scene;
#[cfg(test)]
mod tests_scene_review;
#[cfg(test)]
mod tests_scatter;
#[cfg(test)]
mod tests_files;
#[cfg(test)]
mod tests_visibility;
#[cfg(test)]
mod tests_normals;
#[cfg(test)]
mod tests_place;
#[cfg(test)]
mod tests_pose;
#[cfg(test)]
mod tests_reply;
#[cfg(test)]
mod tests_rig;
#[cfg(test)]
mod tests_rig_multipart;
#[cfg(test)]
mod tests_weights;
#[cfg(test)]
mod tests_hints;
#[cfg(test)]
mod tests_shapes;
#[cfg(test)]
mod tests_sweep;
#[cfg(test)]
mod tests_tags;
#[cfg(test)]
mod tests_texgen;
#[cfg(test)]
mod tests_text;
#[cfg(all(test, feature = "uv"))]
mod tests_uv_edit;
#[cfg(test)]
mod tests_texture;
mod operands;
mod texgen_cmd;
#[cfg(all(test, feature = "bake"))]
mod tests_bake;
mod text_cmd;
mod texture_cmd;
mod types;
mod uv_cmd;

pub use anim_cmd::SessionAction;
use anim_cmd::{NamedChannel, NamedTarget};
pub use budget::{
    DEFAULT_MAX_FACES, DEFAULT_MAX_TOTAL_FACES, MAX_FACES_CEILING, MAX_TOTAL_FACES_CEILING,
};
pub use constraint_cmd::{JointConstraint, MAX_BAKE_SAMPLES, MAX_BAKE_WORK, MAX_CONSTRAINTS};
pub use constraint_types::*;
pub use hair_cmd::{HairKind, HairObject};
pub use parts::{FloatingGroup, PartIssue, PartReport};
pub use scene_cmd::{ObjectContent, ObjectNode, SharedMesh};
pub use pose_cmd::ObjectPose;
pub use preview::{preview_buffers, preview_buffers_view, PreviewBuffers};
pub use reply::{
    ReplyMode, BRIEF_MAX_ITEMS, BRIEF_MAX_LINES, BRIEF_MAX_OBJECTS, BRIEF_MAX_POINTS, GLB_ELIDED,
    TRUNCATED_HINT,
};
pub use select::Selection;
pub use types::*;

use crate::attr::{AttrData, AttrDomain, NORMAL};
use crate::io::{base64, gltf, obj};
use crate::math::{add, scale, sub, Aabb, Point3};
use crate::modifiers::{ModifierEntry, ModifierStack};
use crate::{FaceId, Mesh, Skeleton, VertId};
use budget::{
    DEF_CAPSULE_RINGS, DEF_SEGMENTS, DEF_SPHERE_RINGS, DEF_TORUS_RINGS, DEF_TORUS_SEGMENTS,
};
use edit_ops::OpResult;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Arc;

/// Session limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionOptions {
    /// Approximate bytes of undo/redo snapshots kept; oldest steps are
    /// dropped beyond this (default 256 MiB).
    pub undo_memory_cap: usize,
    /// Maximum undo steps kept (default 256).
    pub undo_max_steps: usize,
    /// Largest face count any op may produce for one object (default
    /// [`DEFAULT_MAX_FACES`], at most [`MAX_FACES_CEILING`]). Checked from
    /// the arguments before anything is allocated.
    pub max_faces: u64,
    /// Largest face count of all objects together (default
    /// [`DEFAULT_MAX_TOTAL_FACES`], at most [`MAX_TOTAL_FACES_CEILING`]; 0 =
    /// the default). Checked the same way.
    pub max_total_faces: u64,
    /// A JSON array given to [`Session::apply_json`] is one undo step (one
    /// transaction) instead of one step per command (default false; the
    /// browser runtime turns it on). Single commands are unchanged; an
    /// `undo` / `redo` inside a batch closes the step, and the commands
    /// after it start a new one.
    pub batch_undo_step: bool,
    /// Result form when a command has no `"reply"` key (default
    /// [`ReplyMode::Full`]; `set_limits` `default_reply` changes it).
    pub default_reply: ReplyMode,
    /// Approximate bytes all named checkpoints may hold together (objects
    /// shared between checkpoints count once; default 512 MiB). A
    /// `checkpoint` over it fails with `checkpoint_limit`; checkpoints are
    /// never dropped automatically.
    pub checkpoint_memory_cap: usize,
    /// Most named checkpoints kept (default 64).
    pub max_checkpoints: usize,
}

impl Default for SessionOptions {
    fn default() -> Self {
        SessionOptions {
            undo_memory_cap: 256 << 20,
            undo_max_steps: 256,
            max_faces: DEFAULT_MAX_FACES,
            max_total_faces: DEFAULT_MAX_TOTAL_FACES,
            batch_undo_step: false,
            default_reply: ReplyMode::Full,
            checkpoint_memory_cap: 512 << 20,
            max_checkpoints: 64,
        }
    }
}

/// A named object in a session.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionObject {
    /// Unique name.
    pub name: String,
    /// Geometry.
    pub mesh: Mesh,
    /// Name of the skeleton the mesh is skinned to.
    pub skeleton: Option<String>,
    /// Current selection.
    pub selection: Selection,
    /// Non-destructive modifiers evaluated on top of `mesh` for preview and
    /// export. Edit commands change `mesh` (the cage).
    pub modifiers: ModifierStack,
    /// `uv0` holds the UVs a primitive was created with (kept through edits,
    /// `duplicate`, and `join`/`boolean` of such objects), not an unwrap or an
    /// imported layout, so `uv_unwrap` replaces it without a warning. Cleared
    /// when `uv_unwrap` writes `uv0`; false for imported objects.
    pub(crate) uv0_generated: bool,
    /// `pose`: joint rotations shown by preview and query (`None` = bind
    /// pose). The mesh itself stays in bind pose.
    pub(crate) pose: Option<ObjectPose>,
    /// A hair object (`hair_generate`, `hair_interpolate`): its strands.
    /// Its `mesh` is then empty and mesh commands refuse it.
    pub hair: Option<Arc<HairObject>>,
    /// A curve object (`curve_create`): its splines. Its `mesh` is then
    /// empty and mesh commands refuse it.
    pub(crate) curve: Option<Arc<crate::curve::Curve>>,
    /// Shape keys in order (their offsets are vertex layers of `mesh`, see
    /// [`crate::shape_keys`]).
    pub(crate) shape_keys: Vec<crate::shape_keys::ShapeKey>,
    /// `animal` objects: what `creature.json` says about them.
    pub(crate) creature: Option<Arc<animal_cmd::CreatureInfo>>,
    /// Hidden from export (`set_visibility`): `export_glb` and
    /// `export_stl` leave the object out unless asked to include hidden
    /// objects. It stays a boolean operand and its stack still evaluates.
    pub hidden: bool,
    /// Parent, collections and transform, and what the object holds when
    /// that is not a mesh of its own (`None`: a root at the scene origin;
    /// see [`SessionObject::node`]).
    pub(crate) node: Option<Box<ObjectNode>>,
    /// The faces of its modifier stack as the last command that changed the
    /// object counted them, for `max_total_faces`: part of its state, so undo,
    /// checkpoints and copies carry it, and never made by looking at it.
    /// `None`: no modifiers, a stage has a limit of its own, or the command
    /// was one of 0.7.1 or older; then the total takes an estimate.
    pub(crate) built: Option<u64>,
    /// Stamp of this state (see [`Gen`]).
    pub(crate) gen: Gen,
}

/// A stamp for one state of an object: new objects and every
/// [`Session::obj_mut`] take a fresh value, so two objects with the same
/// stamp hold the same mesh and modifiers (a clone, an undo snapshot).
/// Boolean modifiers use it to skip rereading an operand that has not
/// changed. Always equal under `==`, so it never changes how objects
/// compare.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Gen {
    pub(crate) now: u64,
    /// For the plain copy that stands in for a linked object while a command
    /// runs: the linked object's stamp (0 for any other). Bindings made
    /// from that object hold for its copy.
    pub(crate) linked: u64,
}

impl Gen {
    /// A value no object has had (never 0).
    pub(crate) fn fresh() -> Gen {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Gen {
            now: NEXT.fetch_add(1, Ordering::Relaxed),
            linked: 0,
        }
    }
}

impl PartialEq for Gen {
    fn eq(&self, _: &Gen) -> bool {
        true
    }
}

impl SessionObject {
    /// The object's shape keys (settings; offsets are in `mesh`).
    pub fn shape_keys(&self) -> &[crate::shape_keys::ShapeKey] {
        &self.shape_keys
    }

    /// The mesh with the modifier stack evaluated (cached per stage). A
    /// linked duplicate gives its mesh in scene space; a scatter set gives
    /// an empty mesh (its copies are built only by
    /// [`world_mesh`](Self::world_mesh), within a face limit).
    pub fn evaluated(&self) -> Arc<Mesh> {
        if self.shared().is_some() {
            return Arc::new(self.one_copy().map_or_else(Mesh::default, |m| m.into_owned()));
        }
        if self.modifiers.is_empty() {
            return Arc::new(self.mesh.clone());
        }
        self.modifiers.evaluate(&self.mesh).mesh
    }

    /// The modifier stack evaluated on the mesh, read in place
    /// ([`ModifierStack::evaluate_view`]): the same result as
    /// [`evaluated`](Self::evaluated) without building it as a mesh of its
    /// own. Borrows the object, so it cannot outlive or see an edit of it.
    pub fn evaluated_view(&self) -> crate::modifiers::EvaluationView<'_> {
        self.modifiers.evaluate_view(&self.mesh)
    }

    /// Stack report: definition, per-stage results and evaluated counts.
    pub fn modifiers_info(&self) -> ModifiersInfo {
        let ev = self.evaluated_view();
        ModifiersInfo {
            stack: self.modifiers.entries().to_vec(),
            evaluated: counts(ev.topology()),
            stages: ev.stages,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct NamedSkeleton {
    name: String,
    skeleton: Skeleton,
}

/// Saved state of one object or skeleton, swapped in on undo/redo/rollback.
#[derive(Debug)]
enum Saved {
    /// Whole object (`None` = it did not exist).
    Object {
        name: String,
        index: usize,
        state: Option<Arc<SessionObject>>,
    },
    /// Positions and selection only (topology unchanged).
    Positions {
        name: String,
        positions: Vec<Point3>,
        selection: Selection,
        built: Option<u64>,
    },
    /// Whole skeleton (`None` = it did not exist).
    Skeleton {
        name: String,
        index: usize,
        state: Option<Skeleton>,
    },
    /// An object's modifier stack only.
    Modifiers {
        name: String,
        entries: Vec<ModifierEntry>,
        built: Option<u64>,
    },
    /// An object's pose only.
    Pose {
        name: String,
        pose: Option<ObjectPose>,
    },
    /// An object's shape-key settings only (values, sliders, ...).
    ShapeKeys {
        name: String,
        keys: Vec<crate::shape_keys::ShapeKey>,
    },
    /// An object's place in the scene graph only.
    Node {
        name: String,
        node: Option<Box<ObjectNode>>,
    },
    /// The whole action list.
    Actions(Vec<SessionAction>),
    /// The whole material list.
    Materials(Vec<MaterialInfo>),
    /// A rename (`rename_object`): the object now called `to` is called
    /// `from` again. Only the name changes, so nothing else is kept;
    /// `copied` counts the bytes of the copy the rename made when the
    /// object was shared with an undo step or a checkpoint (copy on write),
    /// so the history's memory cap sees it.
    Rename {
        from: String,
        to: String,
        copied: usize,
    },
    /// `set_visibility`: the object's `hidden` flag before the change.
    /// `copied` as for [`Saved::Rename`].
    Visibility {
        name: String,
        hidden: bool,
        copied: usize,
    },
    /// The whole scene (`restore`): objects are shared, so this costs one
    /// pointer per object. `bytes`: objects not shared with the live scene.
    Scene {
        objects: Vec<Arc<SessionObject>>,
        skeletons: Vec<NamedSkeleton>,
        materials: Vec<MaterialInfo>,
        actions: Vec<SessionAction>,
        bytes: usize,
    },
}

#[derive(Debug)]
struct UndoEntry {
    label: String,
    items: Vec<Saved>,
    bytes: usize,
    /// Commands recorded in this step (more than 1 for a batch step).
    commands: usize,
}

impl UndoEntry {
    /// The whole objects the step holds, in a fixed order.
    fn objects_mut(&mut self) -> impl Iterator<Item = &mut Arc<SessionObject>> {
        self.items.iter_mut().flat_map(|i| match i {
            Saved::Object { state: Some(o), .. } => std::slice::from_mut(o),
            Saved::Scene { objects, .. } => objects.as_mut_slice(),
            _ => Default::default(),
        })
    }
}

/// `o`, if a checkpoint, an undo step or the session holds it as well. (Of
/// one held in a single place there is nothing to keep, and one more
/// reference would make every edit copy it.)
fn if_shared(o: &Arc<SessionObject>) -> Option<Arc<SessionObject>> {
    (Arc::strong_count(o) > 1).then(|| o.clone())
}

/// The pictures commands painted, by what they were painted from, for
/// sessions that paint the same ones ([`Session::share_pictures`]). The
/// sessions and this share the bytes. It holds up to 16 MB until it and all
/// sessions that share it are dropped; what no longer fits is painted again.
#[cfg(feature = "texgen")]
#[derive(Clone, Debug, Default)]
pub struct Pictures(std::sync::Arc<std::sync::Mutex<Vec<(String, Painted)>>>);

/// Most bytes that [`Pictures`] keeps, keys included.
#[cfg(feature = "texgen")]
const MAX_PICTURES: usize = 16 << 20;

/// Maps: name, width, height, PNG.
#[cfg(feature = "texgen")]
type Painted = Vec<(&'static str, u32, u32, std::sync::Arc<[u8]>)>;

/// A modelling session: named objects and skeletons, per-object selections,
/// and a bounded undo/redo history.
#[derive(Debug, Default)]
pub struct Session {
    /// Shared with undo entries and checkpoints: an edit copies an object
    /// only when something else still holds it (copy on write through
    /// [`Session::obj_mut`]).
    objects: Vec<Arc<SessionObject>>,
    skeletons: Vec<NamedSkeleton>,
    undo: VecDeque<UndoEntry>,
    redo: Vec<UndoEntry>,
    history_bytes: usize,
    opts: SessionOptions,
    /// Whole-object moves of the running command (see `scene_cmd`).
    moves: Vec<(String, crate::scene_graph::Affine)>,
    /// Linked objects the running command reads as empty (over the budget).
    left_out: Vec<String>,
    /// [`Session::total_faces`] before the running command.
    faces_before: u64,
    /// The live stacks before the running command
    /// ([`Session::live_before`]): what the checks of their growth compare
    /// with. `None` outside a command and while one is taken back, and then
    /// none of these checks can run.
    live: Option<budget::Live>,
    /// The objects before the running command, where they are shared
    /// ([`if_shared`]), and each one's
    /// [bind stamp](crate::modifiers::ModifierStack::bind_stamp) and
    /// [`times_built`](crate::modifiers::ModifierStack::times_built).
    shared: Vec<(Option<Arc<SessionObject>>, u64, u64)>,
    materials: Vec<MaterialInfo>,
    /// While a batch runs with `batch_undo_step`: `Some(true)` once the
    /// batch has opened its undo step (later commands join it).
    batch_step: Option<bool>,
    /// Fonts from `load_font`, by name (not part of the undo history).
    fonts: Vec<(String, crate::text::Font)>,
    /// Texture images from `load_image` and imports, by name (not part of
    /// the undo history).
    images: Vec<texture_cmd::SessionImage>,
    /// Where pictures that commands paint are kept ([`Session::share_pictures`]).
    #[cfg(feature = "texgen")]
    painted: Option<Pictures>,
    /// Named checkpoints, oldest first.
    checkpoints: Vec<checkpoints::Checkpoint>,
    /// Actions (keyframed clips), in creation order.
    actions: Vec<SessionAction>,
    /// Objects whose boolean operands were rebound since the current
    /// [`Session::apply_json`] call began: changed although their own
    /// state was not (the brief summary lists them).
    rebound: Vec<String>,
    /// True while [`Session::apply_json`] runs (`rebound` then collects
    /// over the whole call; a direct [`Session::apply`] starts it afresh).
    in_json: bool,
    /// See [`Session::set_replay_060`].
    #[cfg(feature = "replay-060")]
    replay_060: bool,
    /// See [`Session::set_replay_070`].
    #[cfg(feature = "replay-060")]
    replay_070: bool,
}

const MAX_SEGMENTS: u32 = 4096;
const MAX_GRID: u32 = 2048;

fn approx_mesh_bytes(m: &Mesh) -> usize {
    let mut b = m.vertex_slots() * 16 + m.halfedge_slots() * 16 + m.face_slots() * 4;
    for layers in [&m.vattrs, &m.cattrs, &m.fattrs] {
        for (_, d) in &layers.layers {
            let w = match d {
                AttrData::F32(_) | AttrData::I32(_) => 4,
                AttrData::Vec2(_) => 8,
                AttrData::Vec3(_) => 12,
                AttrData::Vec4(_) => 16,
            };
            b += d.len() * w;
        }
    }
    if let Some(w) = m.skin_weights() {
        b += w.len() * (8 + 6 * w.max_influences());
    }
    b
}

fn saved_bytes(s: &Saved) -> usize {
    match s {
        Saved::Object { state, .. } => state.as_ref().map_or(64, |o| {
            approx_mesh_bytes(&o.mesh)
                + node_bytes(o)
                + o.hair.as_ref().map_or(0, |h| h.approx_bytes())
                + o.curve.as_ref().map_or(0, |c| c.bytes())
                + o.selection.ids.len() * 4
                + 64
        }),
        Saved::Positions {
            positions,
            selection,
            ..
        } => positions.len() * 12 + selection.ids.len() * 4 + 64,
        Saved::Skeleton { state, .. } => state.as_ref().map_or(64, |s| s.len() * 96 + 64),
        Saved::Modifiers { entries, .. } => entries.len() * 128 + 64,
        Saved::Materials(m) => m.len() * 64 + 64,
        Saved::Pose { pose, .. } => pose.as_ref().map_or(64, |p| {
            (p.rotations.len() + p.joints.len()) * 64 + p.constraints.len() * 512 + 64
        }),
        Saved::ShapeKeys { keys, .. } => keys.len() * 96 + 64,
        Saved::Node { node, .. } => 128 + node.as_ref().map_or(0, |n| n.collections.len() * 32),
        Saved::Actions(a) => a.iter().map(SessionAction::approx_bytes).sum::<usize>() + 64,
        Saved::Scene { bytes, .. } => *bytes,
        Saved::Rename { from, to, copied } => from.len() + to.len() + 64 + copied,
        Saved::Visibility { name, copied, .. } => name.len() + 64 + copied,
    }
}

/// Bytes of a linked object's share of its mesh, and of its copies.
pub(super) fn node_bytes(o: &SessionObject) -> usize {
    o.shared().map_or(0, |(s, items)| {
        approx_mesh_bytes(&s.mesh) / Arc::strong_count(s)
            + items.map_or(0, |x| x.len() * 40 / Arc::strong_count(x))
    })
}

fn counts(m: &Mesh) -> Counts {
    Counts {
        vertices: m.num_vertices(),
        edges: m.num_edges(),
        faces: m.num_faces(),
    }
}

/// Hint for a number beyond [`crate::MAX_COORDINATE`].
pub(crate) const COORD_HINT: &str = "sizes, offsets, scales and positions are in scene units (1 = 1 metre) and must stay within ±1e9; use a smaller value, or build at a smaller scale";

/// `x` finite and within ±[`crate::MAX_COORDINATE`].
pub(crate) fn in_coord_range(x: f32) -> bool {
    x.abs() <= crate::MAX_COORDINATE
}

/// Hint for an angle beyond ±1e9 degrees.
const ANGLE_HINT: &str =
    "angles are in degrees (360 is a full turn); give a value within ±1e9, e.g. 45";

fn finite3(field: &str, v: [f32; 3]) -> Result<[f32; 3], CommandError> {
    finite3_hint(field, v, COORD_HINT)
}

/// [`finite3`] for angles in degrees.
fn angles3(field: &str, v: [f32; 3]) -> Result<[f32; 3], CommandError> {
    finite3_hint(field, v, ANGLE_HINT)
}

fn finite3_hint(field: &str, v: [f32; 3], hint: &str) -> Result<[f32; 3], CommandError> {
    if !v.iter().all(|x| x.is_finite()) {
        return Err(CommandError::invalid(field, "must be finite numbers"));
    }
    match v.iter().find(|x| !in_coord_range(**x)) {
        None => Ok(v),
        Some(x) => Err(CommandError::invalid_with(
            field,
            format!("{x} is outside ±1e9"),
            "-1e9..=1e9 each",
            hint,
        )),
    }
}

fn positive(field: &str, v: Option<f32>, default: f32) -> Result<f32, CommandError> {
    let x = v.unwrap_or(default);
    if !(x.is_finite() && x > 0.0) {
        Err(CommandError::invalid_with(
            field,
            format!("must be > 0, got {x}"),
            "> 0",
            "",
        ))
    } else if !in_coord_range(x) {
        Err(CommandError::invalid_with(
            field,
            format!("must be at most 1e9, got {x}"),
            "> 0 and <= 1e9",
            COORD_HINT,
        ))
    } else {
        Ok(x)
    }
}

/// The first coordinate of a live vertex of `m` that is not finite or
/// beyond [`crate::MAX_COORDINATE`] (deleted slots keep stale positions and
/// are skipped).
fn out_of_range(m: &Mesh) -> Option<f32> {
    m.vertices()
        .flat_map(|v| m.position(v))
        .find(|x| !in_coord_range(*x))
}

fn in_range(
    field: &str,
    v: Option<u32>,
    default: u32,
    lo: u32,
    hi: u32,
) -> Result<u32, CommandError> {
    let x = v.unwrap_or(default);
    if (lo..=hi).contains(&x) {
        Ok(x)
    } else {
        Err(CommandError::invalid_with(
            field,
            format!("must be in {lo}..={hi}, got {x}"),
            format!("{lo}..={hi}"),
            "",
        ))
    }
}

/// Signed enclosed volume and surface area of `m`, summed in f64 over its
/// triangulation and rounded to 9 significant digits (f32 positions carry
/// no more).
fn volume_area(m: &Mesh) -> (f64, f64) {
    let p = m.positions();
    let (mut v, mut a) = (0.0f64, 0.0f64);
    for t in m.to_triangles() {
        let [x, y, z] = t.map(|i| p[i as usize].map(f64::from));
        let (u, w) = (
            [y[0] - x[0], y[1] - x[1], y[2] - x[2]],
            [z[0] - x[0], z[1] - x[1], z[2] - x[2]],
        );
        let c = [
            u[1] * w[2] - u[2] * w[1],
            u[2] * w[0] - u[0] * w[2],
            u[0] * w[1] - u[1] * w[0],
        ];
        a += 0.5 * (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        v += (x[0] * (y[1] * z[2] - y[2] * z[1]) - x[1] * (y[0] * z[2] - y[2] * z[0])
            + x[2] * (y[0] * z[1] - y[1] * z[0]))
            / 6.0;
    }
    let r = |x: f64| {
        if x.abs() < 1e-300 || !x.is_finite() {
            return x;
        }
        let k = 10f64.powi(8 - x.abs().log10().floor() as i32);
        (x * k).round() / k
    };
    (r(v), r(a))
}

fn mesh_tris(m: &Mesh) -> usize {
    m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum()
}

/// Triangles, vertices, faces and bounding box of a mesh.
fn mesh_stats(m: &Mesh) -> Stats {
    view_stats(&crate::MeshView::of(m))
}

/// [`mesh_stats`] of a mesh view.
fn view_stats(v: &crate::MeshView<'_>) -> Stats {
    let m = v.topology();
    Stats {
        tris: mesh_tris(m),
        vertices: m.num_vertices(),
        faces: Some(m.num_faces()),
        bbox: v.bounding_box().map(bbox_info),
        ..Default::default()
    }
}

/// (`bbox`, `cage_bbox`) of an object: the evaluated mesh's box and the
/// cage's when it has modifiers (the stack's stage cache makes this cheap
/// after the first evaluation), else the mesh's box and `None`.
fn object_bboxes(o: &SessionObject) -> (Option<BBox>, Option<BBox>) {
    if let Some((_, items)) = o.shared() {
        let b = match items {
            Some(_) => o.set_bounds(),
            None => o.one_copy().and_then(|m| m.bounding_box()),
        };
        return (b.map(bbox_info), None);
    }
    let cage = o.mesh.bounding_box().map(bbox_info);
    if o.modifiers.is_empty() {
        (cage, None)
    } else {
        (o.evaluated_view().bounding_box().map(bbox_info), cage)
    }
}

/// Stats of what export writes for an object: its mesh, or with a
/// modifier stack the evaluated mesh plus the cage's counts and box in the
/// `cage_*` fields.
fn object_stats(o: &SessionObject) -> Stats {
    if let Some(s) = o.shared_stats() {
        return s;
    }
    if o.modifiers.is_empty() {
        return mesh_stats(&o.mesh);
    }
    let cage = mesh_stats(&o.mesh);
    Stats {
        cage_tris: Some(cage.tris),
        cage_vertices: Some(cage.vertices),
        cage_faces: cage.faces,
        cage_bbox: cage.bbox,
        ..view_stats(&o.evaluated_view().mesh_view())
    }
}

/// Live counts of an object's mesh (of every copy, for instances).
fn object_counts(o: &SessionObject) -> Counts {
    match o.shared() {
        None => counts(&o.mesh),
        Some((s, items)) => {
            let (c, n) = (counts(&s.mesh), items.map_or(1, |x| x.len()));
            Counts {
                vertices: c.vertices * n,
                edges: c.edges * n,
                faces: c.faces * n,
            }
        }
    }
}

/// Counts of an object's evaluated stack (`None` without modifiers).
fn evaluated_counts(o: &SessionObject) -> Option<EvaluatedCounts> {
    if o.modifiers.is_empty() {
        return None;
    }
    let ev = o.evaluated_view();
    let ev = ev.topology();
    Some(EvaluatedCounts {
        vertices: ev.num_vertices(),
        edges: ev.num_edges(),
        faces: ev.num_faces(),
        triangles: mesh_tris(ev),
    })
}

fn bbox_info(b: Aabb) -> BBox {
    BBox {
        min: b.min,
        max: b.max,
        center: b.center(),
        size: b.size(),
    }
}

fn capped(ids: Vec<u32>, truncated: &mut bool) -> Vec<u32> {
    if ids.len() > MAX_LISTED_IDS {
        *truncated = true;
        ids[..MAX_LISTED_IDS].to_vec()
    } else {
        ids
    }
}

/// Removes stored normals after a geometry edit so they are recomputed from
/// the new shape (stale normals would shade and export wrongly). Stored
/// tangents go too: they belong to the old normals.
fn strip_normals(m: &mut Mesh) {
    m.remove_attr(AttrDomain::Corner, NORMAL);
    m.remove_attr(AttrDomain::Vertex, NORMAL);
    m.remove_attr(AttrDomain::Corner, crate::attr::TANGENT);
    m.remove_attr(AttrDomain::Vertex, crate::attr::TANGENT);
}

fn has_normals(m: &Mesh) -> bool {
    m.attr(AttrDomain::Corner, NORMAL).is_some() || m.attr(AttrDomain::Vertex, NORMAL).is_some()
}

fn decode_b64(field: &str, data: &str) -> Result<Vec<u8>, CommandError> {
    let s = data.trim();
    let s = match (s.starts_with("data:"), s.find("base64,")) {
        (true, Some(i)) => &s[i + 7..],
        _ => s,
    };
    base64::decode(s).ok_or_else(|| CommandError::invalid(field, "is not valid base64"))
}

/// State needed to report changes and track seams across an edit.
struct EditSnapshot {
    slots: SlotSnapshot,
    tags: std::collections::BTreeMap<String, usize>,
    seam_pairs: Vec<(VertId, VertId)>,
    /// Sharp edges as vertex pairs with their end positions.
    sharp: Vec<SharpPair>,
    /// Edges (vertex pairs, lower id first) whose two ends both had a
    /// sharp edge: when the op removes the sharp vertices between two such
    /// ends, the edge between them is not their join.
    sharp_spans: Vec<(VertId, VertId)>,
}

/// A sharp edge before an edit: its vertices and their positions.
type SharpPair = (VertId, VertId, Point3, Point3);

impl EditSnapshot {
    fn capture(mesh: &Mesh) -> Self {
        // Every edge between two vertices that each have a sharp edge:
        // the ends of a sharp chain a dissolve removes the middle of may
        // already share one.
        let mut sharp_spans = Vec::new();
        if mesh.has_sharp() {
            let mut on = vec![false; mesh.vertex_slots()];
            for e in mesh.sharp_edges() {
                let (a, b) = mesh.edge_vertices(e);
                on[a.index()] = true;
                on[b.index()] = true;
            }
            for v in mesh.vertices() {
                if !on[v.index()] {
                    continue;
                }
                for h in mesh.vertex_outgoing(v) {
                    let w = mesh.to_vertex(h);
                    if v < w && on[w.index()] {
                        sharp_spans.push((v, w));
                    }
                }
            }
            sharp_spans.sort_unstable();
            sharp_spans.dedup();
        }
        Self {
            sharp_spans,
            slots: SlotSnapshot::capture(mesh),
            tags: tags::counts(mesh),
            seam_pairs: mesh.seam_edges().into_iter().map(|e| mesh.edge_vertices(e)).collect(),
            sharp: mesh
                .sharp_edges()
                .into_iter()
                .map(|e| {
                    let (a, b) = mesh.edge_vertices(e);
                    (a, b, mesh.position(a), mesh.position(b))
                })
                .collect(),
        }
    }
}

/// Alive bitmaps before an edit, to diff slots afterwards.
struct SlotSnapshot {
    faces: Vec<bool>,
    verts: Vec<bool>,
}

impl SlotSnapshot {
    fn capture(m: &Mesh) -> Self {
        SlotSnapshot {
            faces: (0..m.face_slots() as u32)
                .map(|f| m.is_face_alive(FaceId::new(f)))
                .collect(),
            verts: (0..m.vertex_slots() as u32)
                .map(|v| m.is_vertex_alive(VertId::new(v)))
                .collect(),
        }
    }

    /// (new, deleted) ids.
    fn diff(old: &[bool], now_slots: usize, alive: impl Fn(u32) -> bool) -> (Vec<u32>, Vec<u32>) {
        let new = (old.len()..now_slots)
            .map(|i| i as u32)
            .filter(|&i| alive(i))
            .collect();
        let deleted = old
            .iter()
            .enumerate()
            .filter(|&(i, &was)| was && !alive(i as u32))
            .map(|(i, _)| i as u32)
            .collect();
        (new, deleted)
    }
}

impl Session {
    /// An empty session with default limits.
    pub fn new() -> Self {
        Session::default()
    }

    /// An empty session with custom limits.
    pub fn with_options(opts: SessionOptions) -> Self {
        let mut s = Session {
            opts,
            ..Session::default()
        };
        if opts.max_faces == 0 {
            s.opts.max_faces = DEFAULT_MAX_FACES;
        } else {
            s.set_max_faces(opts.max_faces);
        }
        if opts.max_total_faces == 0 {
            s.opts.max_total_faces = DEFAULT_MAX_TOTAL_FACES;
        } else {
            s.set_max_total_faces(opts.max_total_faces);
        }
        s
    }

    /// The face budget: the largest face count an op may produce for one
    /// object.
    pub fn max_faces(&self) -> u64 {
        if self.opts.max_faces == 0 {
            DEFAULT_MAX_FACES
        } else {
            self.opts.max_faces
        }
    }

    /// Sets the face budget, clamped to `1..=MAX_FACES_CEILING`. Same as
    /// `{"op":"set_limits","max_faces":n}`.
    pub fn set_max_faces(&mut self, n: u64) {
        self.opts.max_faces = n.clamp(1, MAX_FACES_CEILING);
    }

    /// The session-wide face budget: the largest face count of all objects
    /// together (see [`Session::total_faces`]).
    pub fn max_total_faces(&self) -> u64 {
        if self.opts.max_total_faces == 0 {
            DEFAULT_MAX_TOTAL_FACES
        } else {
            self.opts.max_total_faces
        }
    }

    /// Sets the session-wide face budget, clamped to
    /// `1..=MAX_TOTAL_FACES_CEILING`. Same as
    /// `{"op":"set_limits","max_total_faces":n}`.
    pub fn set_max_total_faces(&mut self, n: u64) {
        self.opts.max_total_faces = n.clamp(1, MAX_TOTAL_FACES_CEILING);
    }

    fn limits(&self) -> Limits {
        Limits {
            max_faces: self.max_faces(),
            max_total_faces: self.max_total_faces(),
            total_faces: self.total_faces(),
        }
    }

    /// The session's materials; a face's `material` layer value indexes this.
    pub fn materials(&self) -> &[MaterialInfo] {
        &self.materials
    }

    /// Objects in creation order.
    pub fn objects(&self) -> &[Arc<SessionObject>] {
        &self.objects
    }

    /// The object called `name`.
    pub fn object(&self, name: &str) -> Option<&SessionObject> {
        self.objects.iter().find(|o| o.name == name).map(|o| &**o)
    }

    /// Names of the session's skeletons, oldest first.
    pub fn skeleton_list(&self) -> Vec<&str> {
        self.skeletons.iter().map(|s| s.name.as_str()).collect()
    }

    /// The skeleton called `name`.
    pub fn skeleton(&self, name: &str) -> Option<&Skeleton> {
        self.skeletons
            .iter()
            .find(|s| s.name == name)
            .map(|s| &s.skeleton)
    }

    /// Render buffers for object `name` with its modifiers evaluated and
    /// its pose applied (see [`preview_buffers`] and
    /// [`Session::display_mesh`]). Face ids index the evaluated mesh.
    /// `None`: no such object, or a set of instances with more faces
    /// together than the session's `max_total_faces`
    /// ([`Session::check_copies`] says which).
    pub fn preview_buffers(&self, name: &str, flat: bool) -> Option<PreviewBuffers> {
        let _rule = crate::mesh::triangles::Rule::Today.enter();
        let o = self.object(name)?;
        Some(match self.posed_of(o) {
            Some(m) => preview_buffers(&m, flat),
            // The evaluated stack read in place: no mesh built for it.
            None if o.shared().is_some() => {
                preview_buffers(&*o.world_mesh("preview", self.max_total_faces()).ok()?, flat)
            }
            None => preview_buffers_view(o.evaluated_view().mesh_view(), flat),
        })
    }

    /// Render buffers for object `name`'s own mesh (the cage edit commands
    /// act on), ignoring modifiers. `None` as [`Session::preview_buffers`].
    pub fn cage_preview_buffers(&self, name: &str, flat: bool) -> Option<PreviewBuffers> {
        let m = self.object(name)?.world_mesh("preview", self.max_total_faces()).ok()?;
        Some(preview_buffers(&m, flat))
    }

    /// Result form of commands without a `"reply"` key.
    pub fn reply_mode(&self) -> ReplyMode {
        self.opts.default_reply
    }

    /// Sets the result form of commands without a `"reply"` key. Same as
    /// `{"op":"set_limits","default_reply":"brief"}`.
    pub fn set_reply_mode(&mut self, mode: ReplyMode) {
        self.opts.default_reply = mode;
    }

    /// Runs the following commands by meshforge 0.6.0's rules where later
    /// versions changed what a command does or refuses, until it is turned
    /// off again. For replaying a command log that 0.6.0 (or an older
    /// version) recorded, so it gives what 0.6.0 gives for it:
    ///
    /// * whole-object moves leave the object's transform keys about the
    ///   scene's origin, and may stretch or mirror an object they turn;
    /// * they leave the skeleton of a skinned object where it is;
    /// * deleted and joined objects leave their keys behind, for the next
    ///   object of that name;
    /// * `asset` builds the props of 0.6.0, without textures;
    /// * `dissolve` leaves vertices with three or more edges on open borders,
    ///   and it and `limited_dissolve` lose the corner values (UVs, colours),
    ///   seams and sharp marks of merged faces along open borders;
    /// * a hair object named as an occluder, or in another field 0.6.0 did
    ///   not check, counts as an empty mesh.
    ///
    /// `import_gltf` needs `"keep_nodes":false` for the flat import 0.6.0 had.
    /// `bisect` with `fill` always follows today's rules.
    /// Undo works across the switch.
    #[cfg(feature = "replay-060")]
    pub fn set_replay_060(&mut self, on: bool) {
        let old = self.as_070();
        self.replay_060 = on;
        self.rebind_if(old != self.as_070());
    }

    /// After a change of the rule for triangles: operands were bound to what
    /// their stacks made by the other one.
    #[cfg(feature = "replay-060")]
    fn rebind_if(&mut self, changed: bool) {
        if changed {
            let _rule = self.triangle_rule().enter();
            self.bind_operands();
        }
    }

    /// Whether commands run by 0.6.0's rules ([`Session::set_replay_060`]).
    pub(crate) fn as_060(&self) -> bool {
        #[cfg(feature = "replay-060")]
        {
            self.replay_060
        }
        #[cfg(not(feature = "replay-060"))]
        {
            false
        }
    }

    /// As [`Session::set_replay_060`], by the rules of meshforge 0.7.0, for
    /// the commands of a log that 0.7.0 ran:
    ///
    /// * `import_gltf` with a node tree gives nodes that share a mesh each
    ///   other's names;
    /// * with or without one, a name that it changes or makes up can take
    ///   that of a later node;
    /// * `animal` without a `version` is version 1, the look of 0.7.0;
    /// * `asset` builds the staircase, bridge, potion bottle, sword, axe, rock
    ///   and lantern of 0.7.0 (the other kinds have not changed);
    /// * `recalculate_normals` and `flip_normals` keep a seam or sharp edge
    ///   that comes to lie on two borders on one of them at most;
    /// * `cloth_simulate` with `self_collision` takes any number of near pairs,
    ///   and the memory for them;
    /// * a boolean modifier added again is measured against the limits by its
    ///   operand as it was when the modifier was removed;
    /// * an edit of a mesh is measured against the limits without the
    ///   modifiers on it, also when they make it larger than `max_faces`;
    /// * modifiers that read no other object count as an estimate made from
    ///   the mesh, not as the faces they really make (until a command without
    ///   this setting changes the object).
    /// * faces with corners in line can be split into triangles one of which
    ///   is reversed, for every command that works on triangles, modifiers
    ///   that it reads or applies included. Modifiers still on an object, and
    ///   what is drawn and exported, are today's once this is off: in this
    ///   case the evaluated model can differ from the one 0.7.1 showed.
    ///   (The rule belongs to the thread that runs the command. If other
    ///   threads of the same rayon pool replay such a session meanwhile, work
    ///   that waits in that pool can be done by one of them, by its rule. The
    ///   exports and previews of this crate say theirs, so they are safe; for
    ///   other calls in a pool of your own, such as `Mesh::triangulate`,
    ///   replay in a pool apart.)
    ///
    /// Of these only the second and the last six hold by 0.6.0's rules: its
    /// import was flat, and every node with a mesh kept its name. With both
    /// on, 0.6.0's rules hold.
    #[cfg(feature = "replay-060")]
    pub fn set_replay_070(&mut self, on: bool) {
        let old = self.as_070();
        self.replay_070 = on;
        self.rebind_if(old != self.as_070());
    }

    /// Pictures that `asset`, `vehicle` and `generate_texture` paint are
    /// taken from `from` when a session that shares it has painted the same
    /// one, and kept there. (Of `generate_texture` only a `preset` that is not
    /// `triplanar`.) Every result stays the same; only the time to paint them
    /// again is saved.
    #[cfg(feature = "texgen")]
    pub fn share_pictures(&mut self, from: &Pictures) {
        self.painted = Some(from.clone());
    }

    /// What `paint` makes, or made before for the same `key`.
    #[cfg(feature = "texgen")]
    fn painted<E>(&self, key: impl FnOnce() -> String, paint: impl FnOnce() -> Result<Painted, E>) -> Result<Painted, E> {
        let Some(Pictures(all)) = &self.painted else {
            return paint();
        };
        let key = key();
        let lock = || all.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(p) = lock().iter().find(|p| p.0 == key) {
            return Ok(p.1.clone());
        }
        let made = paint()?;
        let mut all = lock();
        all.push((key, made.clone()));
        let bytes: usize = all.iter().map(|(k, p)| k.len() + p.iter().map(|p| p.3.len()).sum::<usize>()).sum();
        if bytes > MAX_PICTURES {
            all.pop();
        }
        Ok(made)
    }

    /// Whether commands run by the rules 0.7.0 still had
    /// ([`Session::set_replay_070`]).
    pub(crate) fn as_070(&self) -> bool {
        #[cfg(feature = "replay-060")]
        {
            self.replay_060 || self.replay_070
        }
        #[cfg(not(feature = "replay-060"))]
        {
            false
        }
    }

    /// Which triangles the commands make now.
    fn triangle_rule(&self) -> crate::mesh::triangles::Rule {
        #[cfg(feature = "replay-060")]
        if self.as_070() {
            return crate::mesh::triangles::Rule::Old;
        }
        crate::mesh::triangles::Rule::Today
    }

    /// Undo / redo depths.
    pub fn history(&self) -> HistoryInfo {
        HistoryInfo {
            undo: self.undo.len(),
            redo: self.redo.len(),
        }
    }

    /// Approximate bytes held by the undo/redo history.
    pub fn history_bytes(&self) -> usize {
        self.history_bytes
    }

    /// Applies one JSON command, or a JSON array of commands (applied in
    /// order, stopping at the first failure), and returns JSON:
    ///
    /// * single: `{"ok":true,"result":{..}}` / `{"ok":false,"error":{..}}`
    /// * array: `{"ok":bool,"results":[..],"error":{..},"failed_index":n}`
    ///
    /// With brief replies (a command's `"reply":"brief"`, or
    /// [`SessionOptions::default_reply`]) each result is one short line, a
    /// batch drops the lines that only echo the request (keeping a count in
    /// `"applied"`), and the reply adds `"objects"` (a summary of every
    /// object touched); errors stay full. See `reply.rs`.
    pub fn apply_json(&mut self, input: &str) -> String {
        let mut touched = Vec::new();
        let mut any_brief = false;
        // The objects as the call found them (shared, so this copies
        // pointers): the brief summary lists only what changed.
        let before = self.objects.clone();
        self.rebound.clear();
        self.in_json = true;
        // Object names the commands gave (`"name"`): a made-and-deleted
        // object is listed only when the caller named it.
        let mut named: Vec<String> = Vec::new();
        let mut summary = None;
        let mut out = match serde_json::from_str::<Value>(input) {
            Err(e) => {
                json!({"ok": false, "error": error_json(&CommandError::Parse { detail: e.to_string(), field: None, expected: None })})
            }
            Ok(Value::Array(cmds)) => {
                let mut results = Vec::with_capacity(cmds.len());
                let mut brief = Vec::with_capacity(cmds.len());
                let mut failure = None;
                if self.opts.batch_undo_step {
                    self.batch_step = Some(false);
                }
                for (i, c) in cmds.into_iter().enumerate() {
                    if let Some(n) = c.get("name").and_then(Value::as_str) {
                        named.push(n.to_string());
                    }
                    let mut b = false;
                    let r = self.apply_value(c, &mut touched, &mut b);
                    any_brief |= b;
                    match r {
                        Ok(r) => {
                            results.push(r);
                            brief.push(b);
                        }
                        Err(e) => {
                            failure = Some((i, e));
                            break;
                        }
                    }
                }
                self.batch_step = None;
                let applied = results.len();
                let mut cut = Vec::new();
                if any_brief {
                    let (objs, c) = self.brief_summary(&touched, &before, &named);
                    for (l, _) in results.iter_mut().zip(&brief).filter(|(_, b)| **b) {
                        reply::drop_summarized_bbox(l, &objs);
                    }
                    summary = Some(objs);
                    cut = c;
                }
                let collapsed = any_brief && reply::collapse_lines(&mut results, &brief, &cut);
                let mut out = match failure {
                    None => json!({"ok": true}),
                    Some((i, e)) => json!({
                        "ok": false,
                        "failed_index": i, "error": error_json(&e)
                    }),
                };
                // Move replies (including any base64 exports) into the envelope.
                // json! would serialize every Value into another tree.
                out["results"] = Value::Array(results);
                if collapsed {
                    out["applied"] = json!(applied);
                }
                out
            }
            Ok(v) => {
                if let Some(n) = v.get("name").and_then(Value::as_str) {
                    named.push(n.to_string());
                }
                match self.apply_value(v, &mut touched, &mut any_brief) {
                    Ok(r) => {
                        let mut out = json!({"ok": true});
                        out["result"] = r;
                        out
                    }
                    Err(e) => json!({"ok": false, "error": error_json(&e)}),
                }
            }
        };
        // A taken name: offer one that is free ("crate.1", "crate.2", ...),
        // so a hint can suggest something that works.
        if out["error"]["code"] == "object_exists" {
            if let Some(n) = out["error"]["name"].as_str() {
                let free = (1..)
                    .map(|k| format!("{n}.{k}"))
                    .find(|c| self.find(c).is_none())
                    .expect("finitely many objects");
                out["error"]["free_name"] = json!(free);
            }
        }
        if any_brief {
            let objs = summary.unwrap_or_else(|| self.brief_summary(&touched, &before, &named).0);
            if let Some(r) = out.get_mut("result") {
                reply::drop_summarized_bbox(r, &objs);
            }
            if let Value::Object(m) = &mut out {
                // A failed batch keeps what ran before the failing command
                // (`undo` reverts it; the CLI does not save it): say so.
                if m.contains_key("failed_index") {
                    m.insert("rolled_back".into(), json!(false));
                }
                // Only objects the call changed; none when it changed none.
                if !objs.is_empty() {
                    m.insert("objects".into(), Value::Array(objs));
                }
                let h = self.history();
                if h.redo > 0 {
                    m.insert("redo".into(), json!(h.redo));
                }
            }
        }
        self.in_json = false;
        out.to_string()
    }

    /// One JSON command: its `"reply"` key (`"full"` / `"brief"`, default
    /// [`SessionOptions::default_reply`]) picks the result's form.
    fn apply_value(
        &mut self,
        mut v: Value,
        touched: &mut Vec<String>,
        any_brief: &mut bool,
    ) -> Result<Value, CommandError> {
        let mode = match v.as_object_mut().and_then(|m| m.remove("reply")) {
            None => self.opts.default_reply,
            Some(r) => ReplyMode::deserialize(&r).map_err(|_| {
                CommandError::invalid_with(
                    "reply",
                    format!("must be \"full\" or \"brief\", got {r}"),
                    "\"full\" | \"brief\"",
                    "\"brief\" returns one short line per command plus a final per-object summary; errors are always full",
                )
            })?,
        };
        let r = self.apply_command_value(v)?;
        reply::touched(&r, touched);
        Ok(if mode == ReplyMode::Brief {
            *any_brief = true;
            reply::brief_line(&r)
        } else {
            serde_json::to_value(r).unwrap_or(Value::Null)
        })
    }

    fn apply_command_value(&mut self, v: Value) -> Result<CommandResult, CommandError> {
        let cmd = match Command::from_json(&v) {
            Ok(c) => c,
            Err(e) => {
                let detail = e.to_string();
                let (field, expected) = schema::locate_parse_error(&v, &detail);
                return Err(CommandError::Parse {
                    detail,
                    field,
                    expected,
                });
            }
        };
        self.apply(cmd)
    }

    /// Applies one command. On error nothing changes.
    pub fn apply(&mut self, cmd: Command) -> Result<CommandResult, CommandError> {
        let _rule = self.triangle_rule().enter();
        self.live = self.live_before(&cmd);
        let kept = |o: &Arc<SessionObject>| (if_shared(o), o.modifiers.bind_stamp(), o.modifiers.times_built());
        self.shared.clear();
        self.shared.extend(self.objects.iter().map(kept));
        // (Those of a checkpoint are held by it anyway: no edit copies more.)
        let checkpoint: Vec<_> = match &cmd {
            Command::Restore { name } => self.checkpoint_objects(name).map(|o| (o.clone(), o.modifiers.times_built())).collect(),
            _ => Vec::new(),
        };
        let r = self.apply_live(cmd);
        if r.is_err() {
            for (o, built) in checkpoint {
                o.modifiers.clear_if_built_since(built);
            }
        }
        self.live = None;
        self.shared.clear();
        r
    }

    fn apply_live(&mut self, cmd: Command) -> Result<CommandResult, CommandError> {
        if !self.in_json {
            self.rebound.clear();
        }
        // Hosts rebound by a command that then fails are not reported.
        let mark = self.rebound.len();
        let mut res = match cmd {
            Command::Undo { steps } => self.undo_redo(true, steps)?,
            Command::Redo { steps } => self.undo_redo(false, steps)?,
            cmd => {
                let label = match command_object(&cmd) {
                    Some(o) => format!("{} {o}", cmd.op_name()),
                    None => cmd.op_name().to_string(),
                };
                check_supported(&cmd)?;
                self.check_hair_operands(&cmd)?;
                self.moves.clear();
                self.left_out.clear();
                // Not in the undo history, so kept here.
                let (opts, images) = (self.opts, self.images.clone());
                let (lifted, left_out) = self.lift_links(&cmd)?;
                if let Err(e) = self.check_budget(&cmd) {
                    self.restore_lifted(lifted);
                    // (`apply_modifier` with `all` was built to be counted.)
                    self.derive_afresh(mark);
                    return Err(e);
                }
                let mut tx = Vec::new();
                let op = cmd.op_name();
                // A join named like a source other than the first: a new
                // object at the first one's place, not where that name's
                // keys act.
                let remade = match &cmd {
                    Command::Join { objects, name: Some(n), .. } if objects.iter().skip(1).any(|o| o == n) => {
                        Some(n.clone())
                    }
                    _ => None,
                };
                // Boolean modifier operands are rebound before the
                // coordinate check reads evaluated meshes.
                match self.dispatch(cmd, &mut tx).and_then(|mut r| {
                    self.settle_scene(&mut tx, &mut r, &lifted)?;
                    self.drop_keys(&mut tx, &mut r, remade);
                    // Before anything else reads the evaluated stacks.
                    let stack_grew = self.check_bases(op, &tx)?;
                    if !left_out.is_empty() {
                        // Said once, and with the real reason.
                        r.warnings.retain(|w| {
                            !lifted.iter().any(|l| {
                                l.left_out() && *w == format!("check_contacts: '{}' has no faces; skipped", l.name())
                            })
                        });
                    }
                    r.warnings.extend(left_out);
                    let b = self.bind_operands();
                    let grew = b.grew;
                    for n in b.changed {
                        if !r.changed_objects.contains(&n) {
                            r.changed_objects.push(n);
                        }
                    }
                    r.warnings.extend(b.warnings);
                    // Before anything else reads every evaluated stack.
                    self.check_live(op, b.stop)?;
                    if stack_grew {
                        self.check_bases_total(op, &tx)?;
                    }
                    if let (None, Some(o)) = (&r.stats, r.object.as_ref().and_then(|n| self.object(n))) {
                        // It was over the limit before, and still is.
                        if self.is_over(o) {
                            r.stats = Some(object_stats(o));
                        }
                    }
                    if self.live.is_some() && r.limits.is_some() {
                        r.limits = Some(self.limits());
                    }
                    r.warnings.extend(self.total_after_operands(grew));
                    // Objects changed only through an operand are checked
                    // too (their boolean stage read a new mesh); a stage
                    // the face limit refused there is reported.
                    let mut w = Vec::new();
                    self.check_coordinates(op, &tx, &r.changed_objects, &mut w)?;
                    for x in w {
                        // A modifier command already lists its own
                        // object's failed stages ("modifier i (T) failed
                        // and was skipped"); keep one line per stage.
                        let skipped = format!(
                            "modifier {} ({}) failed and was skipped",
                            x.stage, x.type_name
                        );
                        let listed = r.object.as_deref() == Some(x.host.as_str())
                            && r.warnings.iter().any(|w| w.starts_with(&skipped));
                        if !listed && !r.warnings.contains(&x.text) {
                            r.warnings.push(x.text);
                        }
                    }
                    Ok(r)
                }) {
                    Ok(r) => {
                        if !tx.is_empty() {
                            self.push_undo(label, tx);
                        }
                        r
                    }
                    Err(e) => {
                        self.opts = opts;
                        self.images = images;
                        for item in tx.into_iter().rev() {
                            self.swap(item);
                        }
                        self.restore_lifted(lifted);
                        self.derive_afresh(mark);
                        return Err(e);
                    }
                }
            }
        };
        res.history = self.history();
        Ok(res)
    }

    /// Every object `tx` changed, and every object in `also` (hosts the
    /// command rebound), keeps finite coordinates within
    /// ±[`crate::MAX_COORDINATE`], on its cage and its evaluated stack.
    /// Catches what no single argument check can (a scale applied twice,
    /// an array of many copies far apart, noise on a huge grid). Each
    /// stage the face limit refused in an evaluated stack goes to
    /// `warnings`.
    fn check_coordinates(
        &self,
        op: &str,
        tx: &[Saved],
        also: &[String],
        warnings: &mut Vec<LimitRefusal>,
    ) -> Result<(), CommandError> {
        // Many items (a separate into thousands of parts): look names up
        // in a map built once, not one scan per item.
        let map: Option<std::collections::HashMap<&str, usize>> = (tx.len() + also.len() > 8).then(|| {
            #[cfg(test)]
            count_name_steps(self.objects.len());
            self.objects
                .iter()
                .enumerate()
                .map(|(i, o)| (o.name.as_str(), i))
                .collect()
        });
        let mut seen = std::collections::HashSet::new();
        let names = tx
            .iter()
            .flat_map(|item| self.saved_names(item))
            .chain(also.iter().cloned());
        for name in names {
            if !seen.insert(name.clone()) {
                continue;
            }
            let found = match &map {
                Some(m) => m.get(name.as_str()).copied(),
                None => self.find(&name),
            };
            let Some(i) = found else { continue };
            let o = &self.objects[i];
            let hair_bad = o.hair.as_ref().and_then(|h| {
                h.curves
                    .positions
                    .iter()
                    .flatten()
                    .find(|x| !(x.is_finite() && in_coord_range(**x)))
                    .copied()
            });
            if o.shared().is_some() {
                // Every copy's box corners: no mesh is built.
                let far = o.set_bounds().and_then(|b| {
                    b.min.into_iter().chain(b.max).find(|x| !(x.is_finite() && in_coord_range(*x)))
                });
                if let Some(x) = far {
                    return Err(CommandError::invalid_with(
                        "result",
                        format!("{op} would give object {name} a coordinate of {x}, outside ±1e9"),
                        "every coordinate within -1e9..=1e9",
                        COORD_HINT,
                    ));
                }
                continue;
            }
            let bad = hair_bad.or_else(|| out_of_range(&o.mesh)).or_else(|| {
                if o.modifiers.is_empty() {
                    return None;
                }
                let ev = o.modifiers.evaluate(&o.mesh);
                if o.modifiers.face_limit().is_some() {
                    warnings.extend(limit_refusals(&o.name, &ev));
                }
                out_of_range(&ev.mesh)
            });
            if let Some(x) = bad {
                return Err(CommandError::invalid_with(
                    "result",
                    format!("{op} would give object {name} a coordinate of {x}, outside ±1e9"),
                    "every coordinate within -1e9..=1e9",
                    COORD_HINT,
                ));
            }
        }
        Ok(())
    }

    /// Objects an undo item covers.
    fn saved_names(&self, item: &Saved) -> Vec<String> {
        match item {
            Saved::Object { name, .. }
            | Saved::Positions { name, .. }
            | Saved::Modifiers { name, .. }
            | Saved::Pose { name, .. }
            | Saved::ShapeKeys { name, .. }
            | Saved::Node { name, .. }
            | Saved::Visibility { name, .. } => vec![name.clone()],
            Saved::Scene { objects, .. } => checkpoints::differing(objects, &self.objects),
            Saved::Rename { from, to, .. } => vec![to.clone(), from.clone()],
            Saved::Skeleton { .. } | Saved::Materials(_) | Saved::Actions(_) => Vec::new(),
        }
    }

    // ----- undo machinery ---------------------------------------------

    /// Object `idx` for writing: copied first if an undo entry or a
    /// checkpoint still shares it.
    fn obj_mut(&mut self, idx: usize) -> &mut SessionObject {
        // Copy on write. A fresh copy starts with an empty modifier cache:
        // the edit about to happen makes the old stages stale, and the
        // checkpoint or undo step holding the original keeps its own.
        let shared = Arc::strong_count(&self.objects[idx]) > 1;
        let o = Arc::make_mut(&mut self.objects[idx]);
        if shared {
            o.modifiers.clear_cache();
        }
        o.gen = Gen::fresh();
        o
    }

    fn find(&self, name: &str) -> Option<usize> {
        #[cfg(test)]
        count_name_steps(self.objects.len());
        self.objects.iter().position(|o| o.name == name)
    }

    fn find_skeleton(&self, name: &str) -> Option<usize> {
        self.skeletons.iter().position(|s| s.name == name)
    }

    fn require(&self, name: &str) -> Result<usize, CommandError> {
        self.find(name).ok_or_else(|| CommandError::UnknownObject {
            name: name.into(),
            available: self.objects.iter().map(|o| o.name.clone()).collect(),
        })
    }

    /// Records the full current state of object `name` (or its absence).
    fn save_object(&self, tx: &mut Vec<Saved>, name: &str) {
        let idx = self.find(name);
        tx.push(Saved::Object {
            name: name.into(),
            index: idx.unwrap_or(self.objects.len()),
            state: idx.map(|i| Arc::clone(&self.objects[i])),
        });
    }

    fn save_positions(&self, tx: &mut Vec<Saved>, idx: usize) {
        let o = &self.objects[idx];
        tx.push(Saved::Positions {
            name: o.name.clone(),
            positions: o.mesh.positions().to_vec(),
            selection: o.selection.clone(),
            built: o.built,
        });
    }

    /// Swaps a saved state with the current one and returns the current one.
    fn swap(&mut self, item: Saved) -> Saved {
        match item {
            Saved::Object { name, index, state } => {
                let cur_idx = self.find(&name);
                let cur = cur_idx.map(|i| self.objects.remove(i));
                if let Some(o) = state {
                    let at = index.min(self.objects.len());
                    self.objects.insert(at, o);
                }
                Saved::Object {
                    name,
                    index: cur_idx.unwrap_or(index),
                    state: cur,
                }
            }
            Saved::Positions {
                name,
                positions,
                selection,
                built,
            } => {
                let i = self.find(&name).expect("history is linear: object exists");
                let o = self.obj_mut(i);
                debug_assert_eq!(o.mesh.pos.len(), positions.len());
                let p = std::mem::replace(&mut o.mesh.pos, positions);
                let s = std::mem::replace(&mut o.selection, selection);
                let built = std::mem::replace(&mut o.built, built);
                Saved::Positions {
                    name,
                    positions: p,
                    selection: s,
                    built,
                }
            }
            Saved::Modifiers { name, entries, built } => {
                let i = self.find(&name).expect("history is linear: object exists");
                let o = self.obj_mut(i);
                let entries = std::mem::replace(o.modifiers.entries_mut(), entries);
                let built = std::mem::replace(&mut o.built, built);
                Saved::Modifiers { name, entries, built }
            }
            Saved::Materials(m) => Saved::Materials(std::mem::replace(&mut self.materials, m)),
            Saved::Rename { from, to, .. } => {
                let i = self.find(&to).expect("history is linear: object exists");
                let copied = self.rename_at(i, &from);
                Saved::Rename {
                    from: to,
                    to: from,
                    copied,
                }
            }
            Saved::Visibility { name, hidden, .. } => {
                let i = self.find(&name).expect("history is linear: object exists");
                let was = self.objects[i].hidden;
                let copied = self.set_hidden_at(i, hidden);
                Saved::Visibility {
                    name,
                    hidden: was,
                    copied,
                }
            }
            Saved::Pose { name, pose } => {
                let i = self.find(&name).expect("history is linear: object exists");
                let cur = std::mem::replace(&mut self.obj_mut(i).pose, pose);
                Saved::Pose { name, pose: cur }
            }
            Saved::ShapeKeys { name, keys } => {
                let i = self.find(&name).expect("history is linear: object exists");
                let cur = std::mem::replace(&mut self.obj_mut(i).shape_keys, keys);
                Saved::ShapeKeys { name, keys: cur }
            }
            Saved::Node { name, node } => {
                let i = self.find(&name).expect("history is linear: object exists");
                let cur = std::mem::replace(&mut self.obj_mut(i).node, node);
                Saved::Node { name, node: cur }
            }
            Saved::Actions(a) => Saved::Actions(std::mem::replace(&mut self.actions, a)),
            Saved::Scene {
                objects,
                skeletons,
                materials,
                actions,
                ..
            } => {
                let objects = std::mem::replace(&mut self.objects, objects);
                let skeletons = std::mem::replace(&mut self.skeletons, skeletons);
                let materials = std::mem::replace(&mut self.materials, materials);
                let actions = std::mem::replace(&mut self.actions, actions);
                let bytes = checkpoints::unshared_bytes(&objects, &self.objects);
                Saved::Scene {
                    objects,
                    skeletons,
                    materials,
                    actions,
                    bytes,
                }
            }
            Saved::Skeleton { name, index, state } => {
                let cur_idx = self.find_skeleton(&name);
                let cur = cur_idx.map(|i| self.skeletons.remove(i).skeleton);
                if let Some(s) = state {
                    let at = index.min(self.skeletons.len());
                    self.skeletons.insert(
                        at,
                        NamedSkeleton {
                            name: name.clone(),
                            skeleton: s,
                        },
                    );
                }
                Saved::Skeleton {
                    name,
                    index: cur_idx.unwrap_or(index),
                    state: cur,
                }
            }
        }
    }

    /// The end of taking a refused command back, when all it changed has
    /// been put back as it was. An object that was shared with a checkpoint
    /// is that one again and no copy of it, as `restore` makes no step when
    /// it finds the same objects. What the stacks derive from that (stage
    /// limits and operands) is made again from nothing but the state now, and
    /// what the command built of them is dropped: it could be large, and
    /// nothing would push it out of a stack that has no modifiers now. (The
    /// callers do that for the objects of undo steps and checkpoints.)
    ///
    /// This cannot fail or refuse: binding has no error, and each check
    /// that can stop it, or keep a limit, compares with `self.live`, which
    /// is gone. `mark`: [`Session::rebound`]'s length before the command.
    fn derive_afresh(&mut self, mark: usize) {
        self.live = None;
        for (o, (was, stamp, built)) in self.objects.iter_mut().zip(self.shared.drain(..)) {
            if let Some(was) = was {
                *o = was;
            }
            // Bound since: again. (Not the others: reading every operand of
            // a large scene again would make each refusal slow.)
            if o.modifiers.bind_stamp() != stamp {
                o.modifiers.set_bind_stamp(0);
            }
            o.modifiers.clear_if_built_since(built);
        }
        self.bind_operands();
        self.rebound.truncate(mark);
    }

    /// Moves the newest step of one history to the other by swapping its
    /// items with the session's; returns the names it touched. Nothing here
    /// checks a limit or can fail, so the same step the other way (it is
    /// the newest there now) always takes it back.
    fn swap_step(&mut self, undo: bool) -> Vec<String> {
        let e = if undo { self.undo.pop_back() } else { self.redo.pop() };
        let mut e = e.expect("the caller counted the steps");
        self.history_bytes -= e.bytes;
        // Items are stored in the order they were recorded. Undo swaps
        // them back newest first; redo replays them oldest first (this
        // matters for a batch step, where later commands depend on
        // earlier ones).
        if undo {
            e.items.reverse();
        }
        let mut names = Vec::new();
        let mut back = Vec::with_capacity(e.items.len());
        for item in e.items {
            names.extend(self.saved_names(&item));
            back.push(self.swap(item));
        }
        if undo {
            back.reverse();
        }
        e.items = back;
        e.bytes = e.items.iter().map(saved_bytes).sum();
        self.history_bytes += e.bytes;
        if undo {
            self.redo.push(e);
        } else {
            self.undo.push_back(e);
        }
        names
    }

    /// The newest `n` steps to undo (or redo), newest first.
    fn newest(&mut self, undo: bool, n: usize) -> impl Iterator<Item = &mut UndoEntry> {
        let (undone, redone) = if undo { (n, 0) } else { (0, n) };
        let undo = self.undo.iter_mut().rev().take(undone);
        undo.chain(self.redo.iter_mut().rev().take(redone))
    }

    fn push_undo(&mut self, label: String, items: Vec<Saved>) {
        let bytes = items.iter().map(saved_bytes).sum();
        for e in self.redo.drain(..) {
            self.history_bytes -= e.bytes;
        }
        self.history_bytes += bytes;
        match (self.batch_step, self.undo.back_mut()) {
            // A later command of a batch: join the batch's step. Undo swaps
            // items back in reverse, so appending keeps the order right.
            (Some(true), Some(step)) => {
                step.items.extend(items);
                step.bytes += bytes;
                step.commands += 1;
            }
            _ => {
                self.undo.push_back(UndoEntry {
                    label,
                    items,
                    bytes,
                    commands: 1,
                });
                if self.batch_step.is_some() {
                    self.batch_step = Some(true);
                }
            }
        }
        self.trim_history();
        // Trimming drops the oldest steps first, so the batch's step goes
        // only when nothing else is left: the next command opens a new one.
        if self.undo.is_empty() && self.batch_step.is_some() {
            self.batch_step = Some(false);
        }
    }

    /// An undo label: `"transform box"`, or for a batch step
    /// `"create_primitive drill (+2 more)"`.
    fn step_label(e: &UndoEntry) -> String {
        if e.commands > 1 {
            format!("{} (+{} more)", e.label, e.commands - 1)
        } else {
            e.label.clone()
        }
    }

    fn trim_history(&mut self) {
        while self.undo.len() > self.opts.undo_max_steps
            || (self.history_bytes > self.opts.undo_memory_cap && !self.undo.is_empty())
        {
            let e = self.undo.pop_front().expect("non-empty");
            self.history_bytes -= e.bytes;
        }
        while self.history_bytes > self.opts.undo_memory_cap && !self.redo.is_empty() {
            let e = self.redo.remove(0);
            self.history_bytes -= e.bytes;
        }
    }

    /// Limits are not part of the history, so a step can bring live stages
    /// back over lower ones: it is refused then, and changes nothing.
    fn undo_redo(&mut self, undo: bool, steps: Option<u32>) -> Result<CommandResult, CommandError> {
        let action = if undo { "undo" } else { "redo" };
        let mark = self.rebound.len();
        let steps = steps.unwrap_or(1);
        if steps == 0 {
            return Err(CommandError::invalid("steps", "must be >= 1"));
        }
        let available = if undo {
            self.undo.len()
        } else {
            self.redo.len()
        };
        if available == 0 {
            return Err(if undo {
                CommandError::NothingToUndo
            } else {
                CommandError::NothingToRedo
            });
        }
        // Inside a batch, undo/redo closes the batch's step.
        let batch_step = self.batch_step;
        if self.batch_step.is_some() {
            self.batch_step = Some(false);
        }
        let mut res = CommandResult {
            op: action.into(),
            ..Default::default()
        };
        // For taking the steps back: how the history was, objects it shares
        // with checkpoints included (a swapped object can be changed by the
        // next step, on a copy then).
        let n = (steps as usize).min(available);
        let history_bytes = self.history_bytes;
        let mut bytes = Vec::new();
        let stored: Vec<_> = self.newest(undo, n).flat_map(UndoEntry::objects_mut).map(|o| (if_shared(o), o.modifiers.times_built())).collect();
        for _ in 0..steps.min(available as u32) {
            let e = if undo { self.undo.back() } else { self.redo.last() };
            let e = e.expect("checked");
            bytes.push(e.bytes);
            let label = Self::step_label(e);
            for n in self.swap_step(undo) {
                if !res.changed_objects.contains(&n) {
                    res.changed_objects.push(n);
                }
            }
            if undo {
                res.reverted.push(label);
            } else {
                res.reapplied.push(label);
            }
        }
        if steps as usize > available {
            res.warnings
                .push(format!("only {available} step(s) could be {action}ne"));
        }
        let b = self.bind_operands();
        for n in b.changed {
            if !res.changed_objects.contains(&n) {
                res.changed_objects.push(n);
            }
        }
        if let Err(e) = self.check_live(action, b.stop) {
            self.live = None;
            for b in bytes.into_iter().rev() {
                self.swap_step(!undo);
                // (Counted anew, it depends on what is shared now.)
                let e = if undo { self.undo.back_mut() } else { self.redo.last_mut() };
                e.expect("just put back").bytes = b;
            }
            for (o, (was, built)) in self.newest(undo, n).flat_map(UndoEntry::objects_mut).zip(stored) {
                if let Some(was) = was {
                    *o = was;
                }
                o.modifiers.clear_if_built_since(built);
            }
            self.history_bytes = history_bytes;
            self.batch_step = batch_step;
            self.derive_afresh(mark);
            return Err(e);
        }
        res.warnings.extend(self.total_after_operands(b.grew));
        // Operands refused for size are reported again (the restored
        // bindings may match, so binding alone would not warn).
        for w in b
            .warnings
            .into_iter()
            .chain(self.size_refusals(&res.changed_objects))
        {
            if !res.warnings.contains(&w) {
                res.warnings.push(w);
            }
        }
        // Stages the face limit refuses in the restored state are reported
        // as after any command (the limit may have changed since).
        for n in &res.changed_objects {
            let Some(o) = self.object(n) else { continue };
            if o.modifiers.face_limit().is_none() {
                continue;
            }
            for x in limit_refusals(n, &o.modifiers.evaluate(&o.mesh)) {
                if !res.warnings.contains(&x.text) {
                    res.warnings.push(x.text);
                }
            }
        }
        for n in &res.changed_objects {
            if self.find(n).is_none() {
                res.deleted_objects.push(n.clone());
            }
        }
        self.trim_history();
        Ok(res)
    }

    // ----- helpers ------------------------------------------------------

    fn unique_name(&self, base: &str) -> String {
        if self.find(base).is_none() {
            return base.to_string();
        }
        (1..)
            .map(|i| format!("{base}.{i}"))
            .find(|n| self.find(n).is_none())
            .expect("unbounded")
    }

    /// `count` distinct names not in the session, like [`Self::unique_name`]
    /// (`base` itself first if free, then `base.1`, `base.2`, ...), in
    /// one pass over the objects plus one step per name.
    fn unique_names(&self, base: &str, count: usize) -> Vec<String> {
        #[cfg(test)]
        count_name_steps(self.objects.len());
        let taken: std::collections::HashSet<&str> =
            self.objects.iter().map(|o| o.name.as_str()).collect();
        let mut out = Vec::with_capacity(count);
        if count > 0 && !taken.contains(base) {
            out.push(base.to_string());
        }
        let mut i = 1usize;
        while out.len() < count {
            #[cfg(test)]
            count_name_steps(1);
            let n = format!("{base}.{i}");
            if !taken.contains(n.as_str()) {
                out.push(n);
            }
            i += 1;
        }
        out
    }

    fn unique_skeleton_name(&self, base: &str) -> String {
        if self.find_skeleton(base).is_none() {
            return base.to_string();
        }
        (1..)
            .map(|i| format!("{base}.{i}"))
            .find(|n| self.find_skeleton(n).is_none())
            .expect("unbounded")
    }

    fn check_new_name(&self, name: &str) -> Result<(), CommandError> {
        if name.trim().is_empty() {
            return Err(CommandError::invalid("name", "must not be empty"));
        }
        if self.find(name).is_some() {
            return Err(CommandError::ObjectExists { name: name.into() });
        }
        Ok(())
    }

    /// Renames object `idx`. The name lives inside the shared object, so
    /// when something else holds it the object is copied (copy on write;
    /// the modifier cache is kept, the geometry is unchanged). Returns the
    /// bytes of that copy when the original stays alive in the undo
    /// history or a checkpoint (it is then memory the history keeps), for
    /// the history's memory cap; 0 otherwise (a call's own short-lived
    /// snapshot for the brief reply does not count).
    fn rename_at(&mut self, idx: usize, name: &str) -> usize {
        let cur = &self.objects[idx];
        let retained = Arc::strong_count(cur) > 1 && self.history_holds(cur);
        let copied = if retained {
            checkpoints::object_bytes(cur) + cur.selection.ids.len() * 4 + 64
        } else {
            0
        };
        Arc::make_mut(&mut self.objects[idx]).name = name.to_string();
        copied
    }

    /// Sets object `idx`'s `hidden` flag (no geometry change, so its
    /// stamp and modifier cache stay); returns the bytes copied when an
    /// undo step or checkpoint shares it (copy on write), as
    /// [`Self::rename_at`].
    fn set_hidden_at(&mut self, idx: usize, hidden: bool) -> usize {
        let cur = &self.objects[idx];
        let retained = Arc::strong_count(cur) > 1 && self.history_holds(cur);
        let copied = if retained {
            checkpoints::object_bytes(cur) + cur.selection.ids.len() * 4 + 64
        } else {
            0
        };
        Arc::make_mut(&mut self.objects[idx]).hidden = hidden;
        copied
    }

    /// `set_visibility`: hides the object from export or shows it again.
    /// Nothing else changes (not its stamp: hosts that use it as a boolean
    /// operand read the same mesh).
    #[inline(never)]
    fn set_visibility(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        hidden: bool,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let mut res;
        if self.objects[idx].hidden == hidden {
            res = self.base_result(op, idx);
            res.warnings.push(format!(
                "set_visibility: '{object}' is already {}; nothing changed",
                if hidden { "hidden" } else { "visible" }
            ));
        } else {
            let copied = self.set_hidden_at(idx, hidden);
            tx.push(Saved::Visibility {
                name: object.clone(),
                hidden: !hidden,
                copied,
            });
            res = self.base_result(op, idx);
            res.changed_objects = vec![object];
        }
        res.hidden = Some(hidden);
        Ok(res)
    }

    /// Whether an undo/redo step or a checkpoint holds this very object.
    fn history_holds(&self, o: &Arc<SessionObject>) -> bool {
        let in_saved = |s: &Saved| match s {
            Saved::Object { state: Some(a), .. } => Arc::ptr_eq(a, o),
            Saved::Scene { objects, .. } => objects.iter().any(|a| Arc::ptr_eq(a, o)),
            _ => false,
        };
        self.undo
            .iter()
            .chain(self.redo.iter())
            .any(|e| e.items.iter().any(in_saved))
            || self
                .checkpoints
                .iter()
                .any(|c| c.objects.iter().any(|a| Arc::ptr_eq(a, o)))
    }

    /// `rename_object`: the name changes, and so does every `boolean`
    /// modifier's `with` that named it (the one place another object holds
    /// a name; recorded for undo). Materials, tags, selections and skins
    /// live on the object itself, a skin names its skeleton (not the other
    /// way round), and ops that take a second object (the `boolean`
    /// command's `with`, `transfer_weights`' `from`, `join`) read it when
    /// they run.
    /// Checkpoints keep the name the object had when they were made (a
    /// `restore` brings that name back), and older undo steps are reached
    /// only after this rename is undone.
    #[inline(never)]
    fn rename_object(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        name: String,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        if name == object {
            let mut res = self.base_result(op, idx);
            res.warnings.push(format!(
                "rename_object: the object is already called '{name}'; nothing changed"
            ));
            return Ok(res);
        }
        self.check_new_name(&name)?;
        // Actions follow the object (undo restores them with the name).
        if let Some(renamed) = anim_cmd::rename_targets(&self.actions, &object, &name) {
            tx.push(Saved::Actions(std::mem::replace(&mut self.actions, renamed)));
        }
        let copied = self.rename_at(idx, &name);
        tx.push(Saved::Rename {
            from: object.clone(),
            to: name.clone(),
            copied,
        });
        // Boolean modifiers follow their operand.
        self.rename_operands(tx, &object, &name);
        self.rename_constraint_targets(tx, &object, &name);
        self.rename_parent(tx, &object, &name);
        self.rename_far(tx, &object, &name);
        let mut res = self.base_result(op, idx);
        // Under the old name the object is gone, under the new one it is
        // new: a viewer drops the old mesh and draws the new one.
        res.created_objects = vec![name.clone()];
        res.deleted_objects = vec![object];
        res.changed_objects = vec![name];
        Ok(res)
    }

    fn base_result(&self, op: &str, idx: usize) -> CommandResult {
        let o = &self.objects[idx];
        CommandResult {
            op: op.into(),
            object: Some(o.name.clone()),
            counts: Some(object_counts(o)),
            selection: Some(o.selection.info()),
            // (Not of a stack that is too large to build: `check_bases`
            // refuses the command, or asks for them.)
            stats: (!self.is_over(o)).then(|| object_stats(o)),
            ..Default::default()
        }
    }

    /// Face ids from an explicit list (checked) or the face selection.
    fn resolve_faces(
        &self,
        idx: usize,
        explicit: Option<Vec<u32>>,
    ) -> Result<Vec<u32>, CommandError> {
        let o = &self.objects[idx];
        match explicit {
            Some(ids) => {
                if ids.is_empty() {
                    return Err(CommandError::invalid("faces", "must not be empty"));
                }
                select::check_faces(&o.mesh, &o.name, &ids)?;
                Ok(Selection::new(Domain::Faces, ids).ids)
            }
            None if o.selection.domain == Domain::Faces && !o.selection.is_empty() => {
                Ok(o.selection.ids.clone())
            }
            None => Err(CommandError::EmptySelection {
                object: o.name.clone(),
                needed: Domain::Faces,
                current: o.selection.domain,
            }),
        }
    }

    /// Adds a generated mesh (with generated `uv0`) as a new object named
    /// `name` (checked) or `base` made unique.
    fn add_generated(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        name: Option<String>,
        base: &str,
        mesh: Mesh,
    ) -> Result<CommandResult, CommandError> {
        let name = match name {
            Some(n) => {
                self.check_new_name(&n)?;
                n
            }
            None => self.unique_name(base),
        };
        self.insert_object(tx, name.clone(), mesh, None);
        let new = self.objects.len() - 1;
        self.obj_mut(new).uv0_generated = true;
        let mut res = self.base_result(op, new);
        res.created_objects = vec![name.clone()];
        res.changed_objects = vec![name];
        Ok(res)
    }

    fn insert_object(
        &mut self,
        tx: &mut Vec<Saved>,
        name: String,
        mesh: Mesh,
        skeleton: Option<String>,
    ) {
        self.save_object(tx, &name);
        self.objects.push(Arc::new(SessionObject {
            name,
            mesh,
            skeleton,
            selection: Selection::empty(),
            modifiers: ModifierStack::new(),
            uv0_generated: false,
            pose: None,
            hair: None,
            curve: None,
            shape_keys: Vec::new(),
            creature: None,
            hidden: false,
            node: None,
            built: None,
            gen: Gen::fresh(),
        }));
    }

    /// [`Self::insert_object`] for a name known not to be in the session
    /// (no lookup: constant time).
    fn insert_new_object(
        &mut self,
        tx: &mut Vec<Saved>,
        name: String,
        mesh: Mesh,
        skeleton: Option<String>,
    ) {
        tx.push(Saved::Object {
            name: name.clone(),
            index: self.objects.len(),
            state: None,
        });
        self.objects.push(Arc::new(SessionObject {
            name,
            mesh,
            skeleton,
            selection: Selection::empty(),
            modifiers: ModifierStack::new(),
            uv0_generated: false,
            pose: None,
            hair: None,
            curve: None,
            shape_keys: Vec::new(),
            creature: None,
            hidden: false,
            node: None,
            built: None,
            gen: Gen::fresh(),
        }));
    }

    fn save_modifiers(&self, tx: &mut Vec<Saved>, idx: usize) {
        let o = &self.objects[idx];
        tx.push(Saved::Modifiers {
            name: o.name.clone(),
            entries: o.modifiers.entries().to_vec(),
            built: o.built,
        });
    }

    /// Runs a topology-changing edit on object `idx` with snapshot, rollback,
    /// validation (debug builds) and change reporting.
    fn run_edit(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        idx: usize,
        f: impl FnOnce(&mut Mesh) -> OpResult,
    ) -> Result<CommandResult, CommandError> {
        self.run_edit_tagged(tx, op, idx, tags::TagRule::Inherit, f)
    }

    /// [`Session::run_edit`], then tags the faces the op made per `rule`
    /// and reports tags the object did not have before in `new_tags`.
    fn run_edit_tagged(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        idx: usize,
        rule: tags::TagRule,
        f: impl FnOnce(&mut Mesh) -> OpResult,
    ) -> Result<CommandResult, CommandError> {
        self.save_object(tx, &self.objects[idx].name);
        let o = self.obj_mut(idx);
        let before = EditSnapshot::capture(&o.mesh);
        let outcome = f(&mut o.mesh)?;
        self.finish_edit(op, idx, before, rule, outcome)
    }

    // Share the bookkeeping across the many per-operation closure types.
    #[inline(never)]
    fn finish_edit(
        &mut self,
        op: &str,
        idx: usize,
        snapshot: EditSnapshot,
        rule: tags::TagRule,
        mut outcome: edit_ops::OpOutcome,
    ) -> Result<CommandResult, CommandError> {
        let EditSnapshot { slots: before, tags: tags_before, seam_pairs, sharp, sharp_spans } = snapshot;
        let o = self.obj_mut(idx);
        if !sharp.is_empty() && outcome.shading.is_none() {
            outcome.warnings.extend(carry_sharp(
                op,
                &mut o.mesh,
                &sharp,
                &sharp_spans,
                &before.verts,
                outcome.remap.as_ref(),
            ));
        }
        if !seam_pairs.is_empty() && outcome.seams.is_none() {
            outcome.warnings.extend(seam_drop_warning(
                op,
                &o.mesh,
                &seam_pairs,
                outcome.remap.as_ref(),
            ));
        }
        if cfg!(debug_assertions) {
            if let Err(errs) = o.mesh.validate() {
                return Err(CommandError::Internal {
                    reason: format!(
                        "{op} left an invalid mesh: {:?}",
                        &errs[..errs.len().min(4)]
                    ),
                });
            }
        }
        if !outcome.keep_normals {
            strip_normals(&mut o.mesh);
        }
        let mut truncated = false;
        let (mut new_faces, mut new_vertices, mut deleted_faces, mut deleted_vertices) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let renumbered = outcome.remap.is_some();
        if let Some(remap) = &outcome.remap {
            let ids: Vec<u32> = o
                .selection
                .ids
                .iter()
                .filter_map(|&i| match o.selection.domain {
                    Domain::Faces => remap.face(FaceId::new(i)).map(|f| f.raw()),
                    Domain::Vertices => remap.vertex(VertId::new(i)).map(|v| v.raw()),
                })
                .collect();
            o.selection = Selection::new(o.selection.domain, ids);
        } else {
            let m = &o.mesh;
            (new_faces, deleted_faces) = SlotSnapshot::diff(&before.faces, m.face_slots(), |i| {
                m.is_face_alive(FaceId::new(i))
            });
            (new_vertices, deleted_vertices) =
                SlotSnapshot::diff(&before.verts, m.vertex_slots(), |i| {
                    m.is_vertex_alive(VertId::new(i))
                });
        }
        let selected: Vec<u32> = match outcome.select_faces {
            Some(fs) => {
                o.selection = Selection::new(Domain::Faces, fs.iter().map(|f| f.raw()).collect());
                o.selection.ids.clone()
            }
            None => {
                o.selection.retain_alive(&o.mesh);
                Vec::new()
            }
        };
        tags::apply(&mut o.mesh, rule, &new_faces, &selected);
        let new_tags = tags::added(&tags_before, &tags::counts(&o.mesh));
        let mut res = self.base_result(op, idx);
        res.changed_objects = vec![self.objects[idx].name.clone()];
        res.new_tags = new_tags;
        for (k, v) in [
            ("new_faces", &new_faces),
            ("new_vertices", &new_vertices),
            ("deleted_faces", &deleted_faces),
            ("deleted_vertices", &deleted_vertices),
        ] {
            if v.len() > MAX_LISTED_IDS {
                res.id_counts.insert(k.into(), v.len());
            }
        }
        res.new_faces = capped(new_faces, &mut truncated);
        res.new_vertices = capped(new_vertices, &mut truncated);
        res.deleted_faces = capped(deleted_faces, &mut truncated);
        res.deleted_vertices = capped(deleted_vertices, &mut truncated);
        res.ids_truncated = truncated;
        res.renumbered = renumbered;
        res.warnings = outcome.warnings;
        res.uv = outcome.uv;
        res.edges = outcome.edges;
        res.seams = outcome.seams;
        res.shading = outcome.shading;
        res.udim = outcome.udim;
        res.pins = outcome.pins;
        Ok(res)
    }

    fn check_modifier_index(&self, field: &str, idx: usize, i: usize) -> Result<(), CommandError> {
        let n = self.objects[idx].modifiers.len();
        if i >= n {
            return Err(CommandError::invalid(
                field,
                if n == 0 {
                    format!(
                        "{i} is out of range; '{}' has no modifiers",
                        self.objects[idx].name
                    )
                } else {
                    format!(
                        "{i} is out of range; the stack has {n} modifiers (0..{})",
                        n - 1
                    )
                },
            ));
        }
        Ok(())
    }

    /// The operands of the boolean entries in `entries` that object
    /// `idx`'s stack does not use yet (each once, in order).
    fn newly_bound(&self, idx: usize, entries: &[ModifierEntry]) -> Vec<String> {
        let old = boolean_operands(self.objects[idx].modifiers.entries());
        let mut bound = boolean_operands(entries);
        bound.retain(|n| !old.contains(n));
        bound
    }

    /// A tip for boolean operands a modifier command just bound that still
    /// export (not hidden): hide them with `set_visibility`. Operands that
    /// do not exist (the stage reports those) are skipped.
    fn visible_operand_tip(&self, bound: &[String]) -> Option<String> {
        let shown: Vec<&String> = bound
            .iter()
            .filter(|n| self.object(n).is_some_and(|o| !o.hidden))
            .collect();
        let first = serde_json::to_string(shown.first()?).unwrap_or_default();
        let names: Vec<String> = shown.iter().map(|n| format!("'{n}'")).collect();
        Some(format!(
            "boolean operand {} still exports with the scene; hide it with {{\"op\":\"set_visibility\",\"object\":{first},\"hidden\":true}} (it stays an operand)",
            names.join(", ")
        ))
    }

    #[inline(never)]
    fn modifier_result(
        &mut self,
        tx: &[Saved],
        op: &str,
        idx: usize,
    ) -> Result<CommandResult, CommandError> {
        // (Binding evaluates it when another object reads it.)
        self.check_bases(op, tx)?;
        // A new or changed boolean entry reads its operand now; objects
        // that use this one as an operand change with it.
        let users = self.bind_operands();
        // (The total reads every live stack: not when they are too large.)
        let total = match self.check_live(op, users.stop) {
            Ok(()) => self.total_after_operands(users.grew),
            Err(_) => None,
        };
        let o = &self.objects[idx];
        let mut res = self.base_result(op, idx);
        res.changed_objects = vec![o.name.clone()];
        res.warnings.extend(users.warnings);
        res.warnings.extend(total);
        for n in users.changed {
            if !res.changed_objects.contains(&n) {
                res.changed_objects.push(n);
            }
        }
        let info = o.modifiers_info();
        for (i, st) in info.stages.iter().enumerate() {
            if let Some(e) = &st.error {
                res.warnings.push(format!(
                    "modifier {i} ({}) failed and was skipped: {e}",
                    st.type_name
                ));
            }
        }
        res.modifiers = Some(info);
        Ok(res)
    }

    /// Resolves `bevel`'s target to edges or vertices.
    #[inline(never)]
    fn bevel_target(
        &self,
        idx: usize,
        edges: Option<Vec<[u32; 2]>>,
        faces: Option<Vec<u32>>,
        vertices: Option<Vec<u32>>,
        select: Option<EdgeSelect>,
        affect: BevelAffect,
    ) -> Result<edit_ops::BevelTargetSpec, CommandError> {
        use crate::{ops, EdgeId};
        let o = &self.objects[idx];
        let m = &o.mesh;
        let given: Vec<&str> = [
            ("edges", edges.is_some()),
            ("faces", faces.is_some()),
            ("vertices", vertices.is_some()),
            ("select", select.is_some()),
        ]
        .iter()
        .filter(|x| x.1)
        .map(|x| x.0)
        .collect();
        if given.len() > 1 {
            return Err(CommandError::invalid(
                given[1],
                format!(
                    "give one of edges, faces, vertices or select, not {}",
                    given.join(" and ")
                ),
            ));
        }
        let mut warnings = Vec::new();
        let edge_list: Vec<EdgeId>;
        let mut vert_list: Option<Vec<VertId>> = None;
        if let Some(es) = edges {
            let mut v = Vec::with_capacity(es.len());
            for e in es {
                select::check_vertices(m, &o.name, &e)?;
                let h = m
                    .find_halfedge(VertId::new(e[0]), VertId::new(e[1]))
                    .ok_or_else(|| CommandError::EdgeNotFound {
                        object: o.name.clone(),
                        edge: e,
                    })?;
                v.push(h.edge());
            }
            if v.is_empty() {
                warnings.push("edges is empty; nothing was bevelled".into());
            }
            edge_list = v;
        } else if let Some(fs) = faces {
            select::check_faces(m, &o.name, &fs)?;
            let fs: Vec<FaceId> = fs.into_iter().map(FaceId::new).collect();
            edge_list = ops::region_border_edges(m, &fs);
            if edge_list.is_empty() {
                warnings.push(if fs.is_empty() {
                    "faces is empty; nothing was bevelled".into()
                } else {
                    "the face region has no border edges; nothing was bevelled".into()
                });
            }
        } else if let Some(vs) = vertices {
            select::check_vertices(m, &o.name, &vs)?;
            let vs: Vec<VertId> = vs.into_iter().map(VertId::new).collect();
            edge_list = edges_between(m, &vs);
            if vs.is_empty() {
                warnings.push("vertices is empty; nothing was bevelled".into());
            } else if affect == BevelAffect::Edges && edge_list.is_empty() {
                warnings.push(
                    "no edge joins two of the given vertices; nothing was bevelled (use affect: vertices to cut off the vertices)"
                        .into(),
                );
            }
            vert_list = Some(vs);
        } else if let Some(sel) = select {
            edge_list = select::evaluate_edges(m, &o.name, &o.selection, &sel, "select")?;
            if edge_list.is_empty() {
                warnings.push(match sel {
                    EdgeSelect::SharperThan(a) => {
                        format!("no edges are sharper than {a} degrees; nothing was bevelled")
                    }
                    _ => "the edge selector matched no edges; nothing was bevelled".into(),
                });
            }
        } else if o.selection.is_empty() {
            warnings.push(
                "nothing is selected; nothing was bevelled (pass edges, faces, vertices or select)"
                    .into(),
            );
            edge_list = Vec::new();
        } else if o.selection.domain == Domain::Faces {
            let fs: Vec<FaceId> = o.selection.ids.iter().map(|&f| FaceId::new(f)).collect();
            edge_list = ops::region_border_edges(m, &fs);
            if edge_list.is_empty() {
                warnings.push(
                    "the selected face region has no border edges; nothing was bevelled".into(),
                );
            }
        } else {
            let vs: Vec<VertId> = o.selection.ids.iter().map(|&v| VertId::new(v)).collect();
            edge_list = edges_between(m, &vs);
            if affect == BevelAffect::Edges && edge_list.is_empty() {
                warnings.push("no edge joins two selected vertices; nothing was bevelled".into());
            }
            vert_list = Some(vs);
        }
        let kind = match affect {
            BevelAffect::Edges => {
                let open = edge_list.iter().filter(|&&e| m.is_boundary_edge(e)).count();
                if open > 0 && open == edge_list.len() {
                    warnings.push(format!(
                        "all {open} edges are open boundary edges, which cannot be bevelled; nothing was bevelled"
                    ));
                    edit_ops::BevelTarget::Edges(Vec::new())
                } else {
                    edit_ops::BevelTarget::Edges(edge_list)
                }
            }
            BevelAffect::Vertices => {
                let vs = vert_list.unwrap_or_else(|| {
                    let mut v: Vec<VertId> = edge_list
                        .iter()
                        .flat_map(|&e| {
                            let h = e.halfedge(0);
                            [m.from_vertex(h), m.to_vertex(h)]
                        })
                        .collect();
                    v.sort();
                    v.dedup();
                    v
                });
                edit_ops::BevelTarget::Vertices(vs)
            }
        };
        Ok(edit_ops::BevelTargetSpec { kind, warnings })
    }

    /// One edge per quad ring that `sel`'s edges lie on (rings are
    /// disjoint), plus notes when that is none.
    #[inline(never)]
    pub(crate) fn loop_cut_rings(
        &self,
        idx: usize,
        sel: &EdgeSelect,
    ) -> Result<(Vec<crate::EdgeId>, Vec<String>), CommandError> {
        let o = &self.objects[idx];
        let m = &o.mesh;
        let edges = select::evaluate_edges(m, &o.name, &o.selection, sel, "select")?;
        let mut seen = vec![false; m.halfedge_slots() / 2];
        let mut reps = Vec::new();
        for e in &edges {
            if seen[e.index()] {
                continue;
            }
            let (ring, _) = crate::ops::edge_ring(m, e.halfedge(0).raw());
            for &h in &ring {
                seen[(h >> 1) as usize] = true;
            }
            let crosses_quad = ring.iter().any(|&h| {
                [h, h ^ 1].iter().any(|&x| {
                    m.face(crate::HalfEdgeId::new(x))
                        .is_some_and(|f| m.face_degree(f) == 4)
                })
            });
            if crosses_quad {
                reps.push(*e);
            }
        }
        let mut warnings = Vec::new();
        if edges.is_empty() {
            warnings.push("the edge selector matched no edges; nothing was cut".into());
        } else if reps.is_empty() {
            warnings
                .push("none of the selected edges lies on a ring of quads; nothing was cut".into());
        }
        Ok((reps, warnings))
    }

    /// `tag` (`on`) / `untag`.
    #[inline(never)]
    fn tag(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        name: String,
        faces: Option<Vec<u32>>,
        on: bool,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        if on {
            tags::check_name(&name)?;
            if let Some(e) = tags::check_room(&self.objects[idx].mesh, &object, &name) {
                return Err(e);
            }
        } else if tags::mask(&self.objects[idx].mesh, &name).is_none() {
            return Err(tags::unknown(
                &self.objects[idx].mesh,
                &object,
                "name",
                &name,
            ));
        }
        let faces = self.resolve_faces(idx, faces)?;
        self.save_object(tx, &object);
        let m = &mut self.obj_mut(idx).mesh;
        let before = tags::counts(m);
        let n = tags::set(m, &faces, &name, on);
        let new_tags = tags::added(&before, &tags::counts(m));
        let mut res = self.base_result(op, idx);
        res.new_tags = new_tags;
        res.tagged_faces = Some(n);
        if n == 0 {
            res.warnings.push(if on {
                format!("every given face already has tag '{name}'; nothing changed")
            } else {
                format!("no given face has tag '{name}'; nothing changed")
            });
        }
        Ok(res)
    }

    // ----- dispatch -------------------------------------------------------

    /// An arm of 7 or more lines is a method of its own, `#[inline(never)] fn
    /// op_<name>(&mut self, op, tx, cmd)`, and longer methods an arm calls are
    /// `#[inline(never)]` too: as one function this was half a megabyte in a
    /// browser build, which engines compile slowly
    /// (`scripts/wasm-functions.mjs`).
    fn dispatch(
        &mut self,
        cmd: Command,
        tx: &mut Vec<Saved>,
    ) -> Result<CommandResult, CommandError> {
        let op = cmd.op_name();
        match cmd {
            cmd @ Command::CreatePrimitive { .. } => self.op_create_primitive(op, tx, cmd),
            cmd @ Command::DeleteObject { .. } => self.op_delete_object(op, tx, cmd),
            Command::Parent { objects, to, keep_world } => {
                self.set_parent(tx, op, objects, Some(to), keep_world.unwrap_or(true))
            }
            Command::Unparent { objects, keep_world } => {
                self.set_parent(tx, op, objects, None, keep_world.unwrap_or(true))
            }
            Command::AddEmpty { name, translate, rotate_deg, scale, parent } => {
                self.add_empty(tx, op, name, translate, rotate_deg, scale, parent)
            }
            Command::SetTransform { object, translate, rotate_deg, scale, quaternion, space } => self
                .set_transform(tx, op, object, translate, rotate_deg, quaternion, scale, space.unwrap_or_default()),
            Command::SetOrigin { object, to, reset_axes } => {
                self.set_origin(tx, op, object, to, reset_axes.unwrap_or(false))
            }
            Command::Collection { name, objects, action } => {
                self.collection(tx, op, name, objects, action.unwrap_or_default())
            }
            Command::MakeSingleUser { objects } => self.make_single_user(tx, op, objects),
            Command::SetLinkedEdit { object, on_edit } => self.set_linked_edit(tx, op, object, on_edit),
            cmd @ Command::Scatter { .. } => self.scatter(tx, op, cmd),
            cmd @ Command::SetCamera { .. } => self.set_camera(tx, op, cmd),
            cmd @ Command::SetLight { .. } => self.set_light(tx, op, cmd),
            cmd @ Command::ExportObj { .. } => self.export_obj_cmd(op, cmd),
            cmd @ Command::ExportPly { .. } => self.export_ply_cmd(op, cmd),
            cmd @ Command::Export3mf { .. } => self.export_3mf_cmd(op, cmd),
            Command::ImportPly { data, name, z_up } => {
                self.import_ply_cmd(tx, op, data, name, z_up.unwrap_or(false))
            }
            Command::RenameObject { object, name } => self.rename_object(tx, op, object, name),
            Command::SetVisibility { object, hidden } => {
                self.set_visibility(tx, op, object, hidden)
            }
            cmd @ Command::Extrude { .. } => self.op_extrude(op, tx, cmd),
            Command::Subdivide { object, levels } => {
                let idx = self.require(&object)?;
                let levels = in_range("levels", levels, 1, 1, 4)?;
                self.run_edit(tx, op, idx, |m| edit_ops::subdivide(m, levels))
            }
            cmd @ Command::Mirror { .. } => self.op_mirror(op, tx, cmd),
            cmd @ Command::MergeByDistance { .. } => self.op_merge_by_distance(op, tx, cmd),
            cmd @ Command::LoopCut { .. } => self.op_loop_cut(op, tx, cmd),
            c @ (Command::Sweep { .. } | Command::Pipe { .. }) => self.sweep_cmd(tx, op, c),
            c @ (Command::HairGenerate { .. } | Command::HairInterpolate { .. }) => {
                self.hair_cmd(tx, op, c)
            }
            c @ (Command::HairTrim { .. } | Command::HairSmooth { .. } | Command::HairStraighten { .. } | Command::HairClump { .. } | Command::HairFrizz { .. } | Command::HairCurl { .. } | Command::HairComb { .. } | Command::HairSetAttributes { .. }) => self.hair_groom_cmd(tx, op, c),
            c @ Command::HairStroke { .. } => self.hair_stroke_cmd(tx, op, c),
            c @ Command::HairCards { .. } => self.hair_cards_cmd(tx, op, c),
            c @ Command::HairFur { .. } => self.hair_fur_cmd(tx, op, c),
            Command::ShadeSmooth {
                object,
                faces,
                target,
                keep_sharp_edges,
            } => self.shade(
                tx,
                op,
                object,
                faces,
                target,
                false,
                keep_sharp_edges.unwrap_or(true),
            ),
            Command::ShadeFlat {
                object,
                faces,
                target,
            } => self.shade(tx, op, object, faces, target, true, true),
            Command::ShadeAutoSmooth {
                object,
                angle_deg,
                keep_sharp_edges,
            } => {
                self.shade_auto_smooth(tx, op, object, angle_deg, keep_sharp_edges.unwrap_or(true))
            }
            Command::MarkSharp {
                object,
                edges,
                select,
                from_seams,
                angle_deg,
                clear,
            } => self.mark_sharp(
                tx,
                op,
                object,
                edges,
                select,
                from_seams.unwrap_or(false),
                angle_deg,
                clear.unwrap_or(false),
                false,
            ),
            Command::ClearSharp {
                object,
                edges,
                select,
                from_seams,
                angle_deg,
                all,
            } => self.mark_sharp(
                tx,
                op,
                object,
                edges,
                select,
                from_seams.unwrap_or(false),
                angle_deg,
                true,
                all.unwrap_or(false),
            ),
            Command::WeightedNormals {
                object,
                mode,
                weight,
                threshold,
                keep_sharp,
                faces,
                target,
            } => self.weighted_normals_cmd(
                tx,
                op,
                object,
                mode,
                weight,
                threshold,
                keep_sharp.unwrap_or(false),
                faces,
                target,
            ),
            Command::RecalculateNormals {
                object,
                inside,
                faces,
                target,
            } => self.orient(tx, op, object, Some(inside.unwrap_or(false)), faces, target),
            Command::FlipNormals {
                object,
                faces,
                target,
            } => self.orient(tx, op, object, None, faces, target),
            Command::SetNormals {
                object,
                direction,
                from_object,
                clear,
                faces,
                target,
            } => self.set_normals(
                tx,
                op,
                object,
                direction,
                from_object,
                clear.unwrap_or(false),
                faces,
                target,
            ),
            cmd @ Command::Revolve { .. } => self.op_revolve(op, tx, cmd),
            Command::Loft {
                sections,
                name,
                caps,
            } => self.loft_cmd(tx, op, &sections, name, caps),
            c @ Command::Animal { .. } => self.animal_cmd(tx, op, &c),
            c @ Command::Asset { .. } => self.asset_cmd(tx, op, &c),
            c @ Command::Vehicle { .. } => self.vehicle_cmd(tx, op, &c),
            c @ Command::Garment { .. } => self.garment_cmd(tx, op, &c),
            #[cfg(not(feature = "boolean"))]
            Command::Boolean { .. } => Err(CommandError::unsupported("boolean", "boolean")),
            #[cfg(feature = "boolean")]
            cmd @ Command::Boolean { .. } => self.op_boolean(op, tx, cmd),
            cmd @ Command::DeleteFaces { .. } => self.op_delete_faces(op, tx, cmd),
            #[cfg(not(feature = "decimate"))]
            Command::Decimate { .. } => Err(CommandError::unsupported("decimate", "decimate")),
            #[cfg(feature = "decimate")]
            cmd @ Command::Decimate { .. } => self.op_decimate(op, tx, cmd),
            Command::Transform {
                object,
                target,
                faces,
                vertices,
                translate,
                rotate_deg,
                scale: scl,
                pivot,
                proportional,
            } => self.transform(
                tx,
                op,
                object,
                target,
                faces,
                vertices,
                translate,
                rotate_deg,
                scl,
                pivot,
                proportional,
            ),
            cmd @ Command::Bevel { .. } => self.op_bevel(op, tx, cmd),
            cmd @ Command::Array { .. } => self.op_array(op, tx, cmd),
            cmd @ Command::Solidify { .. } => self.op_solidify(op, tx, cmd),
            cmd @ Command::AddModifier { .. } => self.op_add_modifier(op, tx, cmd),
            cmd @ Command::SetModifier { .. } => self.op_set_modifier(op, tx, cmd),
            Command::RemoveModifier { object, index } => {
                let idx = self.require(&object)?;
                self.check_modifier_index("index", idx, index)?;
                self.save_modifiers(tx, idx);
                self.obj_mut(idx).modifiers.entries_mut().remove(index);
                self.modifier_result(tx, op, idx)
            }
            cmd @ Command::MoveModifier { .. } => self.op_move_modifier(op, tx, cmd),
            cmd @ Command::SetModifiers { .. } => self.op_set_modifiers(op, tx, cmd),
            cmd @ Command::ApplyModifier { .. } => self.op_apply_modifier(op, tx, cmd),
            #[cfg(not(feature = "uv"))]
            Command::UvUnwrap { .. } => Err(CommandError::unsupported("uv_unwrap", "uv")),
            #[cfg(feature = "uv")]
            cmd @ Command::UvUnwrap { .. } => self.op_uv_unwrap(op, tx, cmd),
            Command::MarkSeam {
                object,
                edges,
                select,
                from_uv,
                clear,
            } => self.mark_seam(tx, op, object, edges, select, from_uv, clear),
            #[cfg(not(feature = "uv"))]
            Command::UvPin { .. } => Err(CommandError::unsupported("uv_pin", "uv")),
            #[cfg(feature = "uv")]
            Command::UvPin {
                object,
                layer,
                vertices,
                all,
                clear,
            } => self.uv_pin(tx, op, object, layer, vertices, all, clear),
            #[cfg(not(feature = "uv"))]
            Command::UvUdim { .. } => Err(CommandError::unsupported("uv_udim", "uv")),
            #[cfg(feature = "uv")]
            Command::UvUdim {
                object,
                layer,
                tiles,
                assign,
                margin,
            } => self.uv_udim(tx, op, object, layer, tiles, assign, margin),
            #[cfg(not(feature = "uv"))]
            Command::UvTexel { .. } => Err(CommandError::unsupported("uv_texel", "uv")),
            #[cfg(feature = "uv")]
            Command::UvTexel {
                object,
                objects,
                layer,
                mode,
                density,
                resolution,
            } => self.uv_texel(tx, op, object, objects, layer, mode, density, resolution),
            #[cfg(not(feature = "uv"))]
            Command::UvStitch { .. } => Err(CommandError::unsupported("uv_stitch", "uv")),
            #[cfg(feature = "uv")]
            Command::UvStitch {
                object,
                layer,
                edges,
                select,
                snap_islands,
                clear_seams,
            } => self.uv_stitch(
                tx,
                op,
                object,
                layer,
                edges,
                select,
                snap_islands,
                clear_seams,
            ),
            #[cfg(not(feature = "uv"))]
            Command::UvAlign { .. } => Err(CommandError::unsupported("uv_align", "uv")),
            #[cfg(feature = "uv")]
            Command::UvAlign {
                object,
                layer,
                mode,
                axis,
                selected_only,
            } => self.uv_align(tx, op, object, layer, mode, axis, selected_only),
            #[cfg(not(feature = "uv"))]
            Command::UvLightmap { .. } => Err(CommandError::unsupported("uv_lightmap", "uv")),
            #[cfg(feature = "uv")]
            Command::UvLightmap {
                object,
                layer,
                resolution,
                padding,
                islands,
                quality,
            } => self.uv_lightmap(tx, op, object, layer, resolution, padding, islands, quality),
            #[cfg(not(feature = "uv"))]
            Command::UvRelax { .. } => Err(CommandError::unsupported("uv_relax", "uv")),
            #[cfg(feature = "uv")]
            Command::UvRelax {
                object,
                layer,
                iterations,
                selected_only,
            } => self.uv_relax(tx, op, object, layer, iterations, selected_only),
            cmd @ Command::Select { .. } => self.op_select(op, cmd),
            Command::Query {
                object,
                objects,
                include,
                faces,
                vertices,
                limit,
            } => match (object, objects, include) {
                (None, objects, include)
                    if objects.is_some()
                        || !include
                            .as_ref()
                            .is_some_and(|i| i.contains(&QueryItem::Objects)) =>
                {
                    self.scene_query(objects, include)
                }
                (Some(_), Some(_), _) => Err(CommandError::invalid(
                    "objects",
                    "give object (one object's detail) or objects (a scene table), not both",
                )),
                (object, _, include) => self.query(object, include, faces, vertices, limit),
            },
            cmd @ Command::ImportGltf { .. } => self.op_import_gltf(op, tx, cmd),
            cmd @ Command::ImportObj { .. } => self.op_import_obj(op, tx, cmd),
            cmd @ Command::ImportStl { .. } => self.op_import_stl(op, tx, cmd),
            cmd @ Command::Helix { .. } => self.op_helix(op, tx, cmd),
            cmd @ Command::Thread { .. } => self.op_thread(op, tx, cmd),
            Command::ExportStl {
                objects,
                apply_modifiers,
                z_up,
                path,
                posed,
                include_hidden,
            } => self.export_stl(
                op,
                objects,
                apply_modifiers.unwrap_or(true),
                z_up.unwrap_or(false),
                path,
                posed.unwrap_or(false),
                include_hidden.unwrap_or(false),
            ),
            Command::ExportGlb {
                objects,
                apply_modifiers,
                normals,
                angle_deg,
                path,
                pose_clip,
                animations,
                morph_normals,
                max_influences,
                include_hidden,
                instancing,
            } => self.export(
                op,
                objects,
                normals,
                angle_deg,
                path,
                apply_modifiers.unwrap_or(true),
                pose_clip.unwrap_or(false),
                animations.unwrap_or(true),
                morph_normals.unwrap_or(true),
                max_influences,
                include_hidden.unwrap_or(false),
                instancing.unwrap_or_default(),
            ),
            cmd @ Command::SetLimits { .. } => self.op_set_limits(op, cmd),
            Command::Inset {
                object,
                faces,
                thickness,
                depth,
                individual,
            } => self.inset(tx, op, object, faces, thickness, depth, individual),
            Command::Displace {
                object,
                noise,
                faces,
                vertices,
            } => self.displace(tx, op, object, noise, faces, vertices),
            Command::SetMaterial {
                object,
                name,
                color,
                metallic,
                roughness,
                target,
                faces,
                base_color_texture,
                metallic_roughness_texture,
                normal_texture,
                occlusion_texture,
                emissive_texture,
                anisotropy_texture,
                anisotropy_strength,
                anisotropy_rotation,
                clear_textures,
                emissive,
                emissive_strength,
                alpha_mode,
                alpha_cutoff,
                double_sided,
            } => self.set_material(
                tx,
                op,
                object,
                name,
                color,
                metallic,
                roughness,
                target,
                faces,
                texture_cmd::MaterialExtras {
                    textures: [
                        base_color_texture,
                        metallic_roughness_texture,
                        normal_texture,
                        occlusion_texture,
                        emissive_texture,
                        anisotropy_texture,
                    ]
                    .map(|t| t.map(|b| *b)),
                    anisotropy_strength,
                    anisotropy_rotation,
                    clear: clear_textures.unwrap_or_default(),
                    emissive,
                    emissive_strength,
                    alpha_mode,
                    alpha_cutoff,
                    double_sided,
                },
            ),
            Command::LoadImage {
                name,
                data,
                path,
                uri,
            } => self.load_image(name, data, path, uri),
            #[cfg(not(feature = "bake"))]
            Command::BakeAo { .. } => Err(CommandError::unsupported("bake_ao", "bake")),
            #[cfg(not(feature = "bake"))]
            Command::BakeNormal { .. } => Err(CommandError::unsupported("bake_normal", "bake")),
            #[cfg(not(feature = "bake"))]
            Command::BakeCurvature { .. } => Err(CommandError::unsupported("bake_curvature", "bake")),
            #[cfg(not(feature = "bake"))]
            Command::BakeThickness { .. } => Err(CommandError::unsupported("bake_thickness", "bake")),
            #[cfg(not(feature = "bake"))]
            Command::BakeLightmap { .. } => Err(CommandError::unsupported("bake_lightmap", "bake")),
            #[cfg(feature = "bake")]
            Command::BakeLightmap {
                objects,
                lights,
                size,
                samples,
                bounces,
                denoise,
                seed,
                margin,
                uv,
                exposure,
                bit_depth,
                apply_modifiers,
            } => self.bake_lightmap(bake_cmd::BakeLightmapArgs {
                objects,
                lights,
                size,
                samples,
                bounces,
                denoise,
                seed,
                margin,
                uv,
                exposure,
                bit_depth,
                apply_modifiers,
            }),
            #[cfg(feature = "bake")]
            Command::BakeCurvature {
                object,
                image,
                size,
                width,
                height,
                mode,
                scale,
                margin,
                uv,
                bit_depth,
                apply_modifiers,
            } => self.bake_curvature(
                bake_cmd::BakeCommon {
                    object,
                    image,
                    size,
                    width,
                    height,
                    samples: None,
                    seed: None,
                    margin,
                    uv,
                    normals: None,
                    bit_depth,
                    apply_modifiers,
                },
                mode,
                scale,
            ),
            #[cfg(feature = "bake")]
            Command::BakeThickness {
                object,
                image,
                size,
                width,
                height,
                samples,
                distance,
                seed,
                normals,
                margin,
                uv,
                bit_depth,
                apply_modifiers,
            } => self.bake_thickness(
                bake_cmd::BakeCommon {
                    object,
                    image,
                    size,
                    width,
                    height,
                    samples,
                    seed,
                    margin,
                    uv,
                    normals,
                    bit_depth,
                    apply_modifiers,
                },
                distance,
            ),
            #[cfg(feature = "bake")]
            Command::BakeAo {
                object,
                image,
                size,
                width,
                height,
                samples,
                distance,
                denoise,
                seed,
                margin,
                uv,
                normals,
                occluders,
                bit_depth,
                apply_modifiers,
            } => self.bake_ao(
                bake_cmd::BakeCommon {
                    object,
                    image,
                    size,
                    width,
                    height,
                    samples,
                    seed,
                    margin,
                    uv,
                    normals,
                    bit_depth,
                    apply_modifiers,
                },
                bake_cmd::BakeAoArgs { distance, occluders, denoise },
            ),
            #[cfg(feature = "bake")]
            Command::BakeNormal {
                object,
                source,
                image,
                size,
                width,
                height,
                space,
                extrusion,
                max_distance,
                samples,
                seed,
                margin,
                uv,
                normals,
                height_image,
                height_range,
                bit_depth,
                apply_modifiers,
            } => self.bake_normal(
                bake_cmd::BakeCommon {
                    object,
                    image,
                    size,
                    width,
                    height,
                    samples,
                    seed,
                    margin,
                    uv,
                    normals,
                    bit_depth,
                    apply_modifiers,
                },
                bake_cmd::BakeNormalArgs {
                    source,
                    space,
                    extrusion,
                    max_distance,
                    height_image,
                    height_range,
                },
            ),
            Command::PaintVertexColors {
                object,
                color,
                gradient,
                target,
                faces,
                vertices,
                remove,
            } => self.paint_vertex_colors(
                tx, op, object, color, gradient, target, faces, vertices, remove,
            ),
            cmd @ Command::Duplicate { .. } => self.op_duplicate(op, tx, cmd),
            Command::Join {
                objects,
                name,
                keep_sources,
            } => self.join(tx, op, objects, name, keep_sources),
            Command::Checkpoint { name } => self.checkpoint(op, name),
            Command::Restore { name } => self.restore(tx, op, name),
            Command::ListCheckpoints {} => Ok(self.checkpoints_result(op)),
            Command::DropCheckpoint { name } => self.drop_checkpoint(op, name),
            Command::Tag {
                object,
                name,
                faces,
            } => self.tag(tx, op, object, name, faces, true),
            Command::Untag {
                object,
                name,
                faces,
            } => self.tag(tx, op, object, name, faces, false),
            c @ (Command::CurveCreate { .. }
            | Command::CurveEdit { .. }
            | Command::CurveToMesh { .. }) => self.curve_cmd(tx, op, c),
            c @ Command::CreateText { .. } => {
                let args = text_cmd::TextArgs::of(&c).expect("create_text");
                self.create_text(args, tx)
            }
            #[cfg(feature = "texgen")]
            cmd @ Command::GenerateTexture { .. } => self.op_generate_texture(op, tx, cmd),
            #[cfg(not(feature = "texgen"))]
            Command::GenerateTexture { .. } => {
                Err(CommandError::unsupported("generate_texture", "texgen"))
            }
            #[cfg(feature = "ttf")]
            Command::LoadFont { name, data, path } => self.load_font(name, data, path),
            #[cfg(not(feature = "ttf"))]
            Command::LoadFont { .. } => Err(CommandError::unsupported("load_font", "ttf")),
            Command::CreateSkeleton { name, joints } => self.create_skeleton(tx, op, name, joints),
            #[cfg(feature = "weights")]
            Command::AutoWeights {
                objects,
                skeleton,
                joints,
                profile,
                shoulder_style,
            } => self.auto_weights(tx, op, objects, skeleton, joints, profile, shoulder_style),
            #[cfg(feature = "weights")]
            Command::TransferWeights {
                object,
                from,
                exclude_joints,
            } => self.transfer_weights(tx, op, object, from, exclude_joints),
            #[cfg(not(feature = "weights"))]
            Command::AutoWeights { .. } => {
                Err(CommandError::unsupported("auto_weights", "weights"))
            }
            #[cfg(not(feature = "weights"))]
            Command::TransferWeights { .. } => {
                Err(CommandError::unsupported("transfer_weights", "weights"))
            }
            Command::Shrinkwrap {
                object,
                target,
                offset,
                select,
                mode,
                smooth,
            } => self.shrinkwrap(tx, op, object, target, offset, select, mode, smooth),
            Command::SnapToSurface {
                object,
                target,
                anchor,
                align_normal,
                axis,
                offset,
            } => self.snap_to_surface(tx, op, object, target, anchor, align_normal, axis, offset),
            Command::CheckPokeThrough {
                object,
                against,
                clearance,
                limit,
            } => self.check_poke_through(op, object, against, clearance, limit),
            Command::ClothSimulate {
                object,
                colliders,
                pin,
                frames,
                until_rest,
                preset,
                material,
                density,
                stretch,
                shear,
                bend,
                damping,
                thickness,
                friction,
                self_collision,
                self_exclusion,
                gravity,
                fps,
                substeps,
                look,
                collider_motion,
                pin_to,
                union_colliders,
                regions,
                solver_iterations,
                shape_stiffness,
                shape_radius,
                shape_levels,
                rest_object,
                rest_from_pattern,
                rest_bend,
                seam_bend_deg,
                bend_model_from,
                worst_edges,
                check_crossings,
                untangle,
                target_object,
                target_strength,
                target_max_dist,
                target_regions,
                #[cfg(feature = "gpu")]
                backend,
            } => self.cloth_simulate(
                tx,
                op,
                cloth_cmd::ClothArgs {
                    object,
                    colliders,
                    pin,
                    frames,
                    until_rest,
                    preset,
                    material,
                    density,
                    stretch,
                    shear,
                    bend,
                    damping,
                    thickness,
                    friction,
                    self_collision,
                    self_exclusion,
                    gravity,
                    fps,
                    substeps,
                    look,
                    collider_motion,
                    pin_to,
                    union_colliders,
                    regions,
                    solver_iterations,
                    shape_stiffness,
                    shape_radius,
                    shape_levels,
                    rest_object,
                    rest_from_pattern,
                    rest_bend,
                    seam_bend_deg,
                    bend_model_from,
                    worst_edges,
                    check_crossings,
                    untangle,
                    target_object,
                    target_strength,
                    target_max_dist,
                    target_regions,
                    #[cfg(feature = "gpu")]
                    backend,
                },
            ),
            Command::Place {
                object,
                on,
                at,
                sink,
                align_normal,
                direction,
                contact,
                with,
            } => self.place(
                tx,
                op,
                object,
                on,
                at,
                sink,
                align_normal,
                direction,
                contact,
                with,
            ),
            Command::Align {
                object,
                to,
                axis,
                mode,
                target_mode,
                offset,
                with,
            } => self.align(tx, op, object, to, axis, mode, target_mode, offset, with),
            Command::CheckContacts {
                objects,
                ground,
                tolerance,
                require,
                limit,
            } => self.check_contacts(op, objects, ground, tolerance, require, limit),
            Command::Pose {
                object,
                skeleton,
                rotations,
                degrees,
                merge,
                reset,
            } => self.pose(
                tx,
                op,
                object,
                skeleton,
                rotations,
                degrees.unwrap_or(true),
                merge.unwrap_or(false),
                reset.unwrap_or(false),
            ),
            c @ Command::Bisect { .. } => self.cut_cmd(tx, op, c),
            c @ (Command::Bridge { .. } | Command::Fill { .. } | Command::GridFill { .. }) => {
                self.fill_cmd(tx, op, c)
            }
            c @ (Command::EdgeSlide { .. } | Command::VertexSlide { .. }) => {
                self.slide_cmd(tx, op, c)
            }
            c @ (Command::Dissolve { .. } | Command::LimitedDissolve { .. }) => {
                self.dissolve_cmd(tx, op, c)
            }
            Command::ShapeKeyAdd {
                object,
                name,
                from,
                from_object,
                value,
                relative_to,
                slider_min,
                slider_max,
            } => self.shape_key_add(
                tx,
                op,
                object,
                name,
                from,
                from_object,
                value,
                relative_to,
                slider_min,
                slider_max,
            ),
            Command::ShapeKeySet {
                object,
                name,
                value,
                relative_to,
                slider_min,
                slider_max,
                mute,
                rename,
            } => self.shape_key_set(
                tx,
                op,
                object,
                name,
                value,
                relative_to,
                slider_min,
                slider_max,
                mute,
                rename,
            ),
            Command::ShapeKeyApply { object, name } => self.shape_key_apply(tx, op, object, name),
            Command::ShapeKeyRemove { object, name, all } => {
                self.shape_key_remove(tx, op, object, name, all.unwrap_or(false))
            }
            Command::ShapeKeyMirror {
                object,
                name,
                axis,
                tolerance,
                new_name,
            } => self.shape_key_mirror(tx, op, object, name, axis, tolerance, new_name),
            Command::Keyframe {
                action,
                object,
                skeleton,
                time,
                frame,
                fps,
                interpolation,
                joints,
                shape_keys,
                transform,
                remove,
            } => self.keyframe(
                tx,
                op,
                action,
                object,
                skeleton,
                time,
                frame,
                fps,
                interpolation,
                joints,
                shape_keys,
                transform,
                remove.unwrap_or(false),
            ),
            Command::SampleAction {
                action,
                time,
                frame,
            } => self.sample_action(tx, op, action, time, frame),
            Command::DeleteAction { action } => self.delete_action(tx, op, action),
            Command::ConstraintAdd {
                object,
                skeleton,
                joint,
                constraint,
                name,
                index,
            } => self.constraint_add(tx, op, object, skeleton, joint, constraint, name, index),
            Command::ConstraintSet {
                object,
                skeleton,
                name,
                set,
                rename,
                index,
            } => self.constraint_set(tx, op, object, skeleton, name, set, rename, index),
            Command::ConstraintRemove {
                object,
                skeleton,
                name,
                all,
            } => self.constraint_remove(tx, op, object, skeleton, name, all.unwrap_or(false)),
            Command::ConstraintBake {
                object,
                skeleton,
                action,
                from,
                start,
                end,
                step,
                fps,
                remove,
            } => self.constraint_bake(
                tx,
                op,
                object,
                skeleton,
                action,
                from,
                start,
                end,
                step,
                fps,
                remove.unwrap_or(false),
            ),
            c @ (Command::WeightsNormalize { .. }
            | Command::WeightsLimit { .. }
            | Command::WeightsClean { .. }
            | Command::WeightsAdjust { .. }
            | Command::WeightsMirror { .. }
            | Command::WeightsSmooth { .. }
            | Command::VertexGroupAdd { .. }
            | Command::VertexGroupRename { .. }
            | Command::VertexGroupRemove { .. }
            | Command::VertexGroupAssign { .. }
            | Command::VertexGroupRemoveFrom { .. }) => self.weights_cmd(tx, op, c),
            c @ (Command::Smooth { .. }
            | Command::Separate { .. }
            | Command::Triangulate { .. }
            | Command::TrisToQuads { .. }
            | Command::Symmetrize { .. }
            | Command::ConvexHull { .. }
            | Command::Spin { .. }
            | Command::Screw { .. }) => self.edit_b_cmd(tx, op, c),
            c @ (Command::Remesh { .. } | Command::SkinMesh { .. }) => {
                self.remesh_cmd(tx, op, c)
            }
            Command::Undo { .. } | Command::Redo { .. } => unreachable!("handled in apply"),
        }
    }

    /// `create_primitive`.
    #[inline(never)]
    fn op_create_primitive(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::CreatePrimitive {
            kind,
            name,
            size,
            radius,
            minor_radius,
            height,
            segments,
            rings,
            capped,
            nx,
            ny,
            size_x,
            size_y,
            center,
            subdivisions,
            fill,
        } = cmd else {
            unreachable!()
        };
        let given = [
            ("size", size.is_some()),
            ("radius", radius.is_some()),
            ("minor_radius", minor_radius.is_some()),
            ("height", height.is_some()),
            ("segments", segments.is_some()),
            ("rings", rings.is_some()),
            ("capped", capped.is_some()),
            ("nx", nx.is_some()),
            ("ny", ny.is_some()),
            ("size_x", size_x.is_some()),
            ("size_y", size_y.is_some()),
            ("subdivisions", subdivisions.is_some()),
            ("fill", fill.is_some()),
        ];
        let allowed: &[&str] = match kind {
            PrimitiveKind::Cube => &["size"],
            PrimitiveKind::Grid => &["nx", "ny", "size_x", "size_y"],
            PrimitiveKind::UvSphere => &["radius", "segments", "rings"],
            PrimitiveKind::Cylinder | PrimitiveKind::Cone => {
                &["radius", "height", "segments", "capped"]
            }
            PrimitiveKind::Torus => &["radius", "minor_radius", "segments", "rings"],
            PrimitiveKind::Capsule => &["radius", "height", "segments", "rings"],
            PrimitiveKind::IcoSphere => &["radius", "subdivisions"],
            PrimitiveKind::Circle => &["radius", "segments", "fill"],
        };
        if let Some((k, _)) = given.iter().find(|(k, g)| *g && !allowed.contains(k)) {
            return Err(CommandError::invalid(
                k,
                format!(
                    "{} does not take {k}; it takes {}",
                    kind.as_str(),
                    allowed.join(", ")
                ),
            ));
        }
        let mut mesh = match kind {
            PrimitiveKind::Cube => match size {
                Some(ScaleArg::PerAxis(s)) => {
                    let s = finite3("size", s)?;
                    for (i, &x) in s.iter().enumerate() {
                        if x <= 0.0 {
                            return Err(CommandError::invalid_with(
                                "size",
                                format!("size[{i}] must be > 0, got {x}"),
                                "> 0 on every axis",
                                "size is the box's [x, y, z] extent; every axis must be positive",
                            ));
                        }
                    }
                    let mut m = Mesh::cube(1.0);
                    for p in m.positions_mut() {
                        *p = [p[0] * s[0], p[1] * s[1], p[2] * s[2]];
                    }
                    m
                }
                Some(ScaleArg::Uniform(s)) => Mesh::cube(positive("size", Some(s), 1.0)?),
                None => Mesh::cube(1.0),
            },
            PrimitiveKind::Grid => Mesh::grid(
                in_range("nx", nx, 1, 1, MAX_GRID)?,
                in_range("ny", ny, 1, 1, MAX_GRID)?,
                positive("size_x", size_x, 1.0)?,
                positive("size_y", size_y, 1.0)?,
            ),
            PrimitiveKind::UvSphere => Mesh::uv_sphere(
                positive("radius", radius, 0.5)?,
                in_range("segments", segments, DEF_SEGMENTS, 3, MAX_SEGMENTS)?,
                in_range("rings", rings, DEF_SPHERE_RINGS, 2, MAX_SEGMENTS)?,
            ),
            PrimitiveKind::Cylinder => Mesh::cylinder(
                positive("radius", radius, 0.5)?,
                positive("height", height, 1.0)?,
                in_range("segments", segments, DEF_SEGMENTS, 3, MAX_SEGMENTS)?,
                capped.unwrap_or(true),
            ),
            PrimitiveKind::Cone => Mesh::cone(
                positive("radius", radius, 0.5)?,
                positive("height", height, 1.0)?,
                in_range("segments", segments, DEF_SEGMENTS, 3, MAX_SEGMENTS)?,
                capped.unwrap_or(true),
            ),
            PrimitiveKind::Torus => {
                let r = positive("radius", radius, 0.5)?;
                let mr = positive("minor_radius", minor_radius, 0.15)?;
                if mr >= r {
                    return Err(CommandError::invalid_with(
                        "minor_radius",
                        format!("must be below radius ({r}), got {mr}"),
                        format!("0 < minor_radius < {r}"),
                        "the tube would pass through the centre and intersect itself; lower minor_radius or raise radius",
                    ));
                }
                Mesh::torus(
                    r,
                    mr,
                    in_range("segments", segments, DEF_TORUS_SEGMENTS, 3, MAX_SEGMENTS)?,
                    in_range("rings", rings, DEF_TORUS_RINGS, 3, MAX_SEGMENTS)?,
                )
            }
            PrimitiveKind::Capsule => {
                let r = positive("radius", radius, 0.25)?;
                let h = positive("height", height, 1.0)?;
                if h < 2.0 * r {
                    return Err(CommandError::invalid_with(
                        "height",
                        format!("must be at least 2 x radius ({}), got {h}", 2.0 * r),
                        format!(">= {}", 2.0 * r),
                        "height is the full length, tip to tip, including both rounded ends",
                    ));
                }
                Mesh::capsule(
                    r,
                    h,
                    in_range("segments", segments, DEF_SEGMENTS, 3, MAX_SEGMENTS)?,
                    in_range("rings", rings, DEF_CAPSULE_RINGS, 1, MAX_SEGMENTS)?,
                )
            }
            PrimitiveKind::IcoSphere => Mesh::ico_sphere(
                positive("radius", radius, 0.5)?,
                in_range(
                    "subdivisions",
                    subdivisions,
                    budget::DEF_ICO_SUBDIVISIONS,
                    1,
                    10,
                )?,
            ),
            PrimitiveKind::Circle => Mesh::circle(
                positive("radius", radius, 0.5)?,
                in_range(
                    "segments",
                    segments,
                    budget::DEF_CIRCLE_VERTICES,
                    3,
                    MAX_SEGMENTS,
                )?,
                fill.unwrap_or_default() == CircleFill::TriangleFan,
            ),
        };
        if let Some(c) = center {
            let c = finite3("center", c)?;
            for p in mesh.positions_mut() {
                *p = add(*p, c);
            }
        }
        tags::tag_primitive(&mut mesh, kind);
        let name = match name {
            Some(n) => {
                self.check_new_name(&n)?;
                n
            }
            None => self.unique_name(kind.as_str()),
        };
        self.insert_object(tx, name.clone(), mesh, None);
        let new = self.objects.len() - 1;
        self.obj_mut(new).uv0_generated = true;
        let mut res = self.base_result(op, new);
        // The positional tags every primitive gets are documented,
        // not listed: replies stay short.
        res.created_objects = vec![name.clone()];
        res.changed_objects = vec![name];
        Ok(res)
    }

    /// `delete_object`.
    #[inline(never)]
    fn op_delete_object(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::DeleteObject { object } = cmd else {
            unreachable!()
        };
        self.require(&object)?;
        self.save_object(tx, &object);
        let i = self.require(&object)?;
        let gone = self.objects.remove(i);
        let mut res = CommandResult {
            op: op.into(),
            object: Some(object.clone()),
            warnings: [self.operand_users(&object), self.constraint_users(&object)].concat(),
            deleted_objects: vec![object.clone()],
            changed_objects: vec![object],
            ..Default::default()
        };
        self.delete_animal(tx, &gone, &mut res);
        Ok(res)
    }

    /// `extrude`.
    #[inline(never)]
    fn op_extrude(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Extrude {
            object,
            faces,
            distance,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        let faces = self.resolve_faces(idx, faces)?;
        if !distance.is_finite() {
            return Err(CommandError::invalid("distance", "must be a finite number"));
        }
        if !in_coord_range(distance) {
            return Err(CommandError::invalid_with(
                "distance",
                format!("{distance} is outside ±1e9"),
                "-1e9..=1e9",
                COORD_HINT,
            ));
        }
        if budget::region_border_edges(&self.objects[idx].mesh, &faces) == 0 {
            let mut res = self.base_result(op, idx);
            res.warnings.push(
                "extrude: selection covers the whole closed surface; nothing to extrude. Did you mean inset or scale?".into(),
            );
            return Ok(res);
        }
        let fs: Vec<FaceId> = faces.into_iter().map(FaceId::new).collect();
        let mut res = self.run_edit_tagged(tx, op, idx, tags::TagRule::Extrude, |m| {
            edit_ops::extrude(m, &fs, distance)
        })?;
        if distance == 0.0 {
            res.warnings.push(
                "extrude: distance is 0, so the new side faces have zero area until the caps move; transform the selected caps next, or use inset".into(),
            );
        }
        Ok(res)
    }

    /// `mirror`.
    #[inline(never)]
    fn op_mirror(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Mirror {
            object,
            axis,
            merge_distance,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        let d = merge_distance.unwrap_or(1e-4);
        if !d.is_finite() || d < 0.0 {
            return Err(CommandError::invalid("merge_distance", "must be >= 0"));
        }
        self.run_edit_tagged(tx, op, idx, tags::TagRule::Mirror(axis), |m| {
            edit_ops::mirror(m, axis, d)
        })
    }

    /// `merge_by_distance`.
    #[inline(never)]
    fn op_merge_by_distance(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::MergeByDistance {
            object,
            distance,
            vertices,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        let distance = positive("distance", Some(distance), 0.0)?;
        let o = &self.objects[idx];
        let vs: Option<Vec<VertId>> = match vertices {
            Some(ids) => {
                select::check_vertices(&o.mesh, &o.name, &ids)?;
                Some(ids.into_iter().map(VertId::new).collect())
            }
            None if !o.selection.is_empty() => Some(
                o.selection
                    .vertex_ids(&o.mesh)
                    .into_iter()
                    .map(VertId::new)
                    .collect(),
            ),
            None => None,
        };
        self.run_edit(tx, op, idx, |m| {
            edit_ops::merge_by_distance(m, distance, vs.as_deref())
        })
    }

    /// `loop_cut`.
    #[inline(never)]
    fn op_loop_cut(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::LoopCut {
            object,
            edge,
            select,
            cuts,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        let cuts = in_range("cuts", cuts, 1, 1, 64)?;
        let edge = match (edge, select) {
            (Some(e), None) => e,
            (None, Some(sel)) => {
                let (reps, warnings) = self.loop_cut_rings(idx, &sel)?;
                if reps.is_empty() {
                    let mut res = self.base_result(op, idx);
                    res.warnings = warnings;
                    return Ok(res);
                }
                let mut res = self.run_edit(tx, op, idx, |m| {
                    for &e in &reps {
                        crate::ops::loop_cut(m, e, cuts, 0.5)
                            .map_err(|e| edit_ops::failed("loop_cut", e))?;
                    }
                    Ok(Default::default())
                })?;
                res.warnings.extend(warnings);
                return Ok(res);
            }
            (e, _) => {
                return Err(CommandError::invalid_with(
                    "edge",
                    if e.is_some() {
                        "give edge or select, not both"
                    } else {
                        "give edge (two vertex ids) or select (edges by rule)"
                    },
                    "edge or select",
                    "e.g. \"select\":{\"edges\":\"vertical\"} cuts across every vertical edge's ring",
                ))
            }
        };
        let o = &self.objects[idx];
        select::check_vertices(&o.mesh, &o.name, &edge)?;
        let h = o
            .mesh
            .find_halfedge(VertId::new(edge[0]), VertId::new(edge[1]))
            .ok_or_else(|| CommandError::EdgeNotFound {
                object: o.name.clone(),
                edge,
            })?;
        self.run_edit(tx, op, idx, |m| edit_ops::loop_cut(m, h, cuts))
    }

    /// `revolve`.
    #[inline(never)]
    fn op_revolve(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Revolve {
            mut profile,
            name,
            segments,
            angle_deg,
            axis,
            mut closed,
            caps,
            mut sharp,
            center,
        } = cmd else {
            unreachable!()
        };
        let repeat = shapes::close_repeated_start(&mut profile, &mut closed, &mut sharp);
        let opts = shapes::revolve_options(
            segments,
            angle_deg,
            axis,
            closed,
            caps,
            sharp.as_deref(),
        );
        let mut r = self.revolve_cmd(tx, op, &profile, name, opts, center)?;
        if let Some(w) = repeat {
            r.warnings.push(w.into());
        }
        Ok(r)
    }

    /// `boolean`.
    #[cfg(feature = "boolean")]
    #[inline(never)]
    fn op_boolean(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Boolean { object, with, mode } = cmd else {
            unreachable!()
        };
        // The face budget was checked in `predict` before dispatch;
        // the op also enforces it strictly, stopping the intersection pass
        // as soon as it is exceeded.
        let idx = self.require(&object)?;
        let widx = self.require(&with)?;
        let mut other = self.objects[widx].mesh.clone();
        crate::ops::boolean::cutter_takes_target_material(&self.objects[idx].mesh, &mut other);
        tags::mark_cutter(&mut other, mode);
        let other_generated = self.objects[widx].uv0_generated;
        let limit = usize::try_from(self.max_faces()).unwrap_or(usize::MAX);
        let res = self.run_edit_tagged(tx, op, idx, tags::TagRule::Boolean(mode), |m| {
            edit_ops::boolean(m, &other, mode, limit)
        })?;
        // The result carries the operand's UVs too.
        self.obj_mut(idx).uv0_generated &= other_generated;
        Ok(res)
    }

    /// `delete_faces`.
    #[inline(never)]
    fn op_delete_faces(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::DeleteFaces {
            object,
            faces,
            keep_isolated_vertices,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        let faces = self.resolve_faces(idx, faces)?;
        self.run_edit(tx, op, idx, |m| {
            for f in faces {
                m.delete_face(FaceId::new(f), !keep_isolated_vertices)
                    .map_err(|e| edit_ops::failed("delete_faces", e))?;
            }
            Ok(Default::default())
        })
    }

    /// `decimate`.
    #[cfg(feature = "decimate")]
    #[inline(never)]
    fn op_decimate(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Decimate {
            object,
            ratio,
            triangles,
            error,
            lock_vertices,
            lock_selection,
            feature_angle,
            lock_boundary,
            keep_shells,
            preserve_seams,
        } = cmd else {
            unreachable!()
        };
        use crate::ops::{DecimateOptions, DecimateTarget};
        let idx = self.require(&object)?;
        let target = match (ratio, triangles, error) {
            (Some(r), None, None) => {
                if !(r > 0.0 && r <= 1.0) {
                    return Err(CommandError::invalid("ratio", "must be in (0, 1]"));
                }
                DecimateTarget::Ratio(r)
            }
            (None, Some(t), None) => DecimateTarget::Triangles(t as usize),
            (None, None, Some(e)) => {
                if !(e.is_finite() && e >= 0.0) {
                    return Err(CommandError::invalid("error", "must be >= 0"));
                }
                DecimateTarget::Error(e)
            }
            _ => {
                return Err(CommandError::invalid(
                    "ratio",
                    "give exactly one of ratio, triangles, error",
                ))
            }
        };
        if let Some(a) = feature_angle {
            if !(a.is_finite() && (0.0..=180.0).contains(&a)) {
                return Err(CommandError::invalid(
                    "feature_angle",
                    "must be in [0, 180]",
                ));
            }
        }
        let o = &self.objects[idx];
        let mut locked: Vec<VertId> = Vec::new();
        if let Some(ids) = lock_vertices {
            select::check_vertices(&o.mesh, &o.name, &ids)?;
            locked.extend(ids.into_iter().map(VertId::new));
        }
        if lock_selection {
            locked.extend(o.selection.vertex_ids(&o.mesh).into_iter().map(VertId::new));
        }
        let opts = DecimateOptions {
            locked_vertices: locked,
            feature_angle_deg: feature_angle,
            lock_boundary,
            keep_shells,
            preserve_seams: preserve_seams.unwrap_or(true),
            ..Default::default()
        };
        self.run_edit(tx, op, idx, |m| edit_ops::decimate(m, target, &opts))
    }

    /// `bevel`.
    #[inline(never)]
    fn op_bevel(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Bevel {
            object,
            edges,
            faces,
            vertices,
            select,
            affect,
            width,
            width_mode,
            segments,
            profile,
            clamp,
            harden_normals,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        let segments =
            in_range("segments", segments, 1, 1, crate::ops::MAX_BEVEL_SEGMENTS)?;
        if !(0.0..=crate::ops::MAX_BEVEL_WIDTH).contains(&width) {
            return Err(CommandError::invalid_with(
                "width",
                format!("must be a finite number in 0..=1000000, got {width}"),
                "0..=1000000",
                BEVEL_WIDTH_HINT,
            ));
        }
        let profile = profile.unwrap_or(0.5);
        if !(profile.is_finite() && profile > 0.0 && profile < 1.0) {
            return Err(CommandError::invalid(
                "profile",
                "must be in (0, 1); 0.5 is circular, 0.25 a straight chamfer",
            ));
        }
        let width_mode = width_mode.unwrap_or_default();
        if width_mode == crate::ops::WidthMode::Percent && width > 100.0 {
            return Err(CommandError::invalid(
                "width",
                "a percent width must be <= 100",
            ));
        }
        let affect = affect.unwrap_or_default();
        let target = self.bevel_target(idx, edges, faces, vertices, select, affect)?;
        let opts = crate::ops::BevelOptions {
            width_mode,
            clamp_overlap: clamp.unwrap_or(true),
            harden_normals: harden_normals.unwrap_or(false),
        };
        let mut warnings = target.warnings;
        let empty = match &target.kind {
            edit_ops::BevelTarget::Edges(e) => e.is_empty(),
            edit_ops::BevelTarget::Vertices(v) => v.is_empty(),
        };
        if width == 0.0 {
            warnings.push("width is 0; nothing was bevelled".into());
        }
        if empty || width == 0.0 {
            let mut res = self.base_result(op, idx);
            res.warnings = warnings;
            return Ok(res);
        }
        let kind = target.kind;
        let mut res = self.run_edit_tagged(tx, op, idx, tags::TagRule::Bevel, |m| {
            edit_ops::bevel(m, &kind, width, segments, profile, &opts)
        })?;
        warnings.append(&mut res.warnings);
        res.warnings = warnings;
        Ok(res)
    }

    /// `array`.
    #[inline(never)]
    fn op_array(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Array {
            object,
            count,
            offset,
            axis,
            angle_deg,
            center,
            merge_distance,
            count2,
            offset2,
            count3,
            offset3,
            rotate_copies,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        let opts = crate::modifiers::array_options(
            count,
            offset,
            axis,
            angle_deg,
            center,
            merge_distance.unwrap_or(0.0),
            crate::modifiers::ArrayExtra {
                count2,
                offset2,
                count3,
                offset3,
                rotate_copies,
            },
        )
        .map_err(|e| CommandError::invalid(e.field, e.reason))?;
        if opts.total_copies() == 1 {
            let mut res = self.base_result(op, idx);
            res.warnings.push("count is 1; nothing was copied".into());
            return Ok(res);
        }
        self.run_edit(tx, op, idx, |m| edit_ops::array(m, &opts))
    }

    /// `solidify`.
    #[inline(never)]
    fn op_solidify(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Solidify {
            object,
            thickness,
            offset,
            even_thickness,
            fill_rim,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        if !(thickness.is_finite() && thickness >= 0.0) {
            return Err(CommandError::invalid(
                "thickness",
                "must be a finite number >= 0",
            ));
        }
        let offset = offset.unwrap_or(-1.0);
        if !(offset.is_finite() && (-1.0..=1.0).contains(&offset)) {
            return Err(CommandError::invalid("offset", "must be in [-1, 1]"));
        }
        let opts = crate::modifiers::SolidifyOptions {
            thickness,
            offset,
            even_thickness: even_thickness.unwrap_or(false),
            fill_rim: fill_rim.unwrap_or(true),
        };
        let m = &self.objects[idx].mesh;
        if thickness == 0.0 || m.num_faces() == 0 {
            let mut res = self.base_result(op, idx);
            res.warnings.push(if thickness == 0.0 {
                "thickness is 0; nothing was done".into()
            } else {
                "the object has no faces; nothing was done".into()
            });
            return Ok(res);
        }
        self.run_edit(tx, op, idx, |m| edit_ops::solidify(m, &opts))
    }

    /// `add_modifier`.
    #[inline(never)]
    fn op_add_modifier(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::AddModifier {
            object,
            modifier,
            index,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        check_modifier(&modifier)?;
        let n = self.objects[idx].modifiers.len();
        let at = index.unwrap_or(n);
        if at > n {
            return Err(CommandError::invalid(
                "index",
                format!("{at} is past the end of the stack ({n} modifiers)"),
            ));
        }
        {
            let mut st = self.objects[idx].modifiers.entries().to_vec();
            st.insert(at, modifier.clone());
            self.check_boolean_entries(idx, &st, &|k| k == at, &|k| {
                if k == at {
                    "modifier".into()
                } else {
                    format!("modifiers[{k}]")
                }
            })?;
        }
        let bound = self.newly_bound(idx, std::slice::from_ref(&modifier));
        self.save_modifiers(tx, idx);
        self.obj_mut(idx)
            .modifiers
            .entries_mut()
            .insert(at, modifier);
        let mut res = self.modifier_result(tx, op, idx)?;
        res.warnings.extend(self.visible_operand_tip(&bound));
        Ok(res)
    }

    /// `set_modifier`.
    #[inline(never)]
    fn op_set_modifier(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::SetModifier {
            object,
            index,
            modifier,
            set,
            enabled,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        self.check_modifier_index("index", idx, index)?;
        if modifier.is_none() && set.is_none() && enabled.is_none() {
            return Err(CommandError::invalid_with(
                "set",
                "give set (the keys to change), modifier (a whole new definition) and/or enabled",
                "set, modifier or enabled",
                "e.g. \"set\":{\"count\":5}",
            ));
        }
        let partial = set.is_some();
        let modifier = match (modifier, set) {
            (Some(_), Some(_)) => return Err(CommandError::invalid_with(
                "set",
                "give either set (some keys) or modifier (the whole definition), not both",
                "set or modifier",
                "",
            )),
            (Some(m), None) => Some(m),
            (None, Some(keys)) => Some(merge_modifier(
                &self.objects[idx].modifiers.entries()[index],
                &keys,
            )?),
            (None, None) => None,
        };
        if let Some(m) = &modifier {
            check_modifier(m).map_err(|e| match e {
                // A partial change names the key as given: set.count.
                CommandError::InvalidArgument {
                    field,
                    reason,
                    valid_range,
                    hint,
                } if partial => CommandError::InvalidArgument {
                    field: field.replacen("modifier.", "set.", 1),
                    reason,
                    valid_range,
                    hint,
                },
                e => e,
            })?;
            let mut st = self.objects[idx].modifiers.entries().to_vec();
            // An entry that keeps its operand (a new mode, or
            // enabling it) is not checked again.
            let same_with = matches!(
                (st[index].kind.operand_name(), m.kind.operand_name()),
                (Some(a), Some(b)) if a == b
            );
            st[index] = m.clone();
            let key = if partial { "set" } else { "modifier" };
            self.check_boolean_entries(idx, &st, &|k| k == index && !same_with, &|k| {
                if k == index {
                    key.into()
                } else {
                    format!("modifiers[{k}]")
                }
            })?;
        }
        // A boolean entry given an operand the stack did not use.
        let bound = match &modifier {
            Some(m) => self.newly_bound(idx, std::slice::from_ref(m)),
            None => Vec::new(),
        };
        self.save_modifiers(tx, idx);
        let e = &mut self.obj_mut(idx).modifiers.entries_mut()[index];
        if let Some(m) = modifier {
            *e = m;
        }
        if let Some(b) = enabled {
            e.enabled = b;
        }
        let mut res = self.modifier_result(tx, op, idx)?;
        res.warnings.extend(self.visible_operand_tip(&bound));
        Ok(res)
    }

    /// `move_modifier`.
    #[inline(never)]
    fn op_move_modifier(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::MoveModifier { object, from, to } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        self.check_modifier_index("from", idx, from)?;
        self.check_modifier_index("to", idx, to)?;
        self.save_modifiers(tx, idx);
        self.obj_mut(idx).modifiers.move_entry(from, to);
        self.modifier_result(tx, op, idx)
    }

    /// `set_modifiers`.
    #[inline(never)]
    fn op_set_modifiers(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::SetModifiers { object, modifiers } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        for (i, m) in modifiers.iter().enumerate() {
            check_modifier(m).map_err(|e| match e {
                CommandError::InvalidArgument {
                    field,
                    reason,
                    valid_range,
                    hint,
                } => CommandError::InvalidArgument {
                    field: format!("modifiers[{i}].{field}"),
                    reason,
                    valid_range,
                    hint,
                },
                e => e,
            })?;
        }
        {
            // Entries naming an operand the stack already uses are
            // not checked again (a stack read back with query can
            // always be set again).
            let old = self.objects[idx].modifiers.operand_names();
            let fresh = |k: usize| {
                modifiers[k]
                    .kind
                    .operand_name()
                    .is_some_and(|w| !old.contains(&w))
            };
            self.check_boolean_entries(idx, &modifiers, &fresh, &|k| {
                format!("modifiers[{k}]")
            })?;
        }
        let bound = self.newly_bound(idx, &modifiers);
        self.save_modifiers(tx, idx);
        *self.obj_mut(idx).modifiers.entries_mut() = modifiers;
        let mut res = self.modifier_result(tx, op, idx)?;
        res.warnings.extend(self.visible_operand_tip(&bound));
        Ok(res)
    }

    /// `apply_modifier`.
    #[inline(never)]
    fn op_apply_modifier(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::ApplyModifier { object, index, all } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        if all && index.is_some() {
            return Err(CommandError::invalid(
                "index",
                "give index or all, not both",
            ));
        }
        let n = self.objects[idx].modifiers.len();
        if n == 0 {
            return Err(CommandError::invalid(
                "object",
                format!("'{object}' has no modifiers to apply"),
            ));
        }
        let index = index.unwrap_or(0);
        if !all {
            self.check_modifier_index("index", idx, index)?;
        }
        let one = if all { None } else { self.one_entry(op, idx, index)? };
        let mut stack = self.objects[idx].modifiers.clone();
        let mut warnings = Vec::new();
        let mut renumbered = false;
        self.save_object(tx, &object);
        let o = self.obj_mut(idx);
        let before = EditSnapshot::capture(&o.mesh);
        if all {
            for st in stack.apply_all(&mut o.mesh) {
                if let Some(e) = st.error {
                    warnings.push(format!("{} was skipped: {e}", st.type_name));
                }
                warnings.extend(st.warnings);
            }
            renumbered = true;
        } else {
            if index > 0 {
                warnings.push(format!(
                    "modifier {index} was applied on its own; the {index} modifier(s) before it are not baked in"
                ));
            }
            let out = match one {
                Some((m, out)) => {
                    o.mesh = m;
                    stack.entries_mut().remove(index);
                    out
                }
                None => stack
                    .apply_entry(&mut o.mesh, index)
                    .map_err(|e| edit_ops::failed("apply_modifier", e))?,
            };
            renumbered |= out.renumbered;
            warnings.extend(out.warnings);
        }
        // The baked entries go before the reply reads the object:
        // its stats evaluate the stack, so they would be evaluated
        // a second time.
        *o.modifiers.entries_mut() = stack.entries().to_vec();
        // (The reply builds what is left of the stack.)
        self.check_bases(op, tx)?;
        let outcome = edit_ops::OpOutcome {
            keep_normals: true,
            ..Default::default()
        };
        let mut res = self.finish_edit(op, idx, before, tags::TagRule::Inherit, outcome)?;
        let o = self.obj_mut(idx);
        if renumbered {
            o.selection = Selection::empty();
            res.renumbered = true;
            res.new_faces.clear();
            res.new_vertices.clear();
            res.deleted_faces.clear();
            res.deleted_vertices.clear();
            res.selection = Some(o.selection.info());
        }
        res.warnings.extend(warnings);
        res.modifiers = Some(o.modifiers_info());
        Ok(res)
    }

    /// `uv_unwrap`.
    #[cfg(feature = "uv")]
    #[inline(never)]
    fn op_uv_unwrap(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::UvUnwrap {
            object,
            method,
            seams,
            seams_select,
            keep_seams,
            margin,
            layer,
            flatten,
            rotate,
            max_deviation_deg,
            angle_limit_deg,
            area_weight,
            quality,
            use_marked_seams,
            use_pins,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        let o = &self.objects[idx];
        let mut opts = crate::uv::UnwrapOptions {
            use_marked_seams: use_marked_seams.unwrap_or(true),
            use_pins: use_pins.unwrap_or(true),
            ..Default::default()
        };
        if let Some(q) = quality {
            opts.quality = match q {
                UvQualityLevel::Standard => crate::uv::UvQuality::Standard,
                UvQualityLevel::High => crate::uv::UvQuality::High,
            };
        }
        if let Some(mth) = method {
            opts.charts = match mth {
                UvMethod::Auto => crate::uv::ChartMode::Auto,
                UvMethod::Seams => crate::uv::ChartMode::Seams,
                UvMethod::Project => crate::uv::ChartMode::Project,
            };
        }
        for pair in seams.unwrap_or_default() {
            select::check_vertices(&o.mesh, &o.name, &pair)?;
            let h = o
                .mesh
                .find_halfedge(VertId::new(pair[0]), VertId::new(pair[1]))
                .ok_or_else(|| CommandError::EdgeNotFound {
                    object: o.name.clone(),
                    edge: pair,
                })?;
            opts.seams.push(h.edge());
        }
        let mut seam_warning = None;
        if let Some(sel) = seams_select {
            let es = select::evaluate_edges(
                &o.mesh,
                &o.name,
                &o.selection,
                &sel,
                "seams_select",
            )?;
            if es.is_empty() {
                seam_warning = Some(
                    "seams_select matched no edges; no seams were added from it"
                        .to_string(),
                );
            }
            opts.seams.extend(es);
        }
        opts.keep_existing_seams = keep_seams.unwrap_or(false);
        if let Some(mg) = margin {
            if !mg.is_finite() || !(0.0..=0.2).contains(&mg) {
                return Err(CommandError::invalid("margin", "must be in 0 ..= 0.2"));
            }
            opts.margin = mg;
        }
        if let Some(l) = layer {
            if l.is_empty() || l == NORMAL {
                return Err(CommandError::invalid(
                    "layer",
                    "must be a UV layer name such as uv0 or uv1",
                ));
            }
            opts.layer = l;
        }
        if let Some(fl) = flatten {
            opts.flatten = match fl {
                UvFlatten::Isometric => crate::uv::Flatten::Isometric,
                UvFlatten::Conformal => crate::uv::Flatten::Conformal,
            };
        }
        if let Some(r) = rotate {
            opts.rotation = match r {
                UvRotate::None => crate::uv::PackRotation::None,
                UvRotate::Ninety => crate::uv::PackRotation::Ninety,
                UvRotate::Arbitrary => crate::uv::PackRotation::Arbitrary,
            };
        }
        if let Some(d) = max_deviation_deg {
            #[allow(clippy::nonminimal_bool)] // older clippy (1.95) flags the NaN-safe form
            if !d.is_finite() || !(d > 0.0 && d <= 90.0) {
                return Err(CommandError::invalid(
                    "max_deviation_deg",
                    "must be in (0, 90]",
                ));
            }
            opts.max_deviation_deg = d;
        }
        if let Some(a) = angle_limit_deg {
            #[allow(clippy::nonminimal_bool)] // older clippy (1.95) flags the NaN-safe form
            if !a.is_finite() || !(a > 0.0 && a <= 180.0) {
                return Err(CommandError::invalid(
                    "angle_limit_deg",
                    "must be in (0, 180]",
                ));
            }
            opts.angle_limit_deg = a;
        }
        if let Some(w) = area_weight {
            if !w.is_finite() || !(0.0..=1.0).contains(&w) {
                return Err(CommandError::invalid("area_weight", "must be in 0 ..= 1"));
            }
            opts.area_weight = w;
        }
        if let Some(a) = o.mesh.attr(AttrDomain::Corner, &opts.layer) {
            if a.kind() != crate::attr::AttrKind::Vec2 {
                return Err(CommandError::invalid(
                    "layer",
                    "exists and is not a Vec2 layer",
                ));
            }
        }
        // Replacing a primitive's generated uv0 is expected: no warning.
        let generated = opts.layer == crate::attr::UV0 && o.uv0_generated;
        let mut res =
            self.run_edit(tx, op, idx, |m| edit_ops::uv_unwrap(m, &opts, generated))?;
        res.warnings.extend(seam_warning);
        if opts.layer == crate::attr::UV0 {
            self.obj_mut(idx).uv0_generated = false;
        }
        Ok(res)
    }

    /// `select`.
    #[inline(never)]
    fn op_select(
        &mut self,
        op: &'static str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Select {
            object,
            select,
            mode,
        } = cmd else {
            unreachable!()
        };
        let idx = self.require(&object)?;
        let o = &self.objects[idx];
        let sel = select::evaluate(&o.mesh, &o.name, &o.selection, &select, mode)?;
        let empty = sel.is_empty() && select != Selector::None;
        let tag_note = match &select {
            Selector::Tag(t) if empty => {
                let present: Vec<String> = tags::counts(&o.mesh).into_keys().collect();
                Some(format!(
                    "select: no face of '{object}' has tag '{t}'; the selection is now empty. Tags here: {}",
                    if present.is_empty() { "none".to_string() } else { present.join(", ") }
                ))
            }
            _ => None,
        };
        self.obj_mut(idx).selection = sel;
        let mut res = self.base_result(op, idx);
        if let Some(n) = tag_note {
            res.warnings.push(n);
        } else if empty {
            res.warnings.push(format!(
                "select: matched nothing on '{object}'; the selection is now empty, so edits that use it will fail. Check the direction / box; query bbox shows the object's (cage_bbox when it has modifiers: selectors act on the cage)"
            ));
        }
        Ok(res)
    }

    /// `import_gltf`.
    #[inline(never)]
    fn op_import_gltf(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::ImportGltf { data, name, keep_nodes } = cmd else {
            unreachable!()
        };
        let bytes = decode_b64("data", &data)?;
        // With its node tree a shared mesh is stored once.
        let outline = gltf::outline(&bytes).unwrap_or_default();
        let keep = keep_nodes.unwrap_or(true) && outline.tree;
        let copies = outline.instances;
        // Flattened, each instanced mesh is read once.
        if keep && copies > self.max_total_faces() {
            return Err(CommandError::BudgetExceeded {
                op: op.into(),
                estimated_faces: copies,
                limit: self.max_total_faces(),
                limit_kind: Some("total".into()),
                field: Some("data".into()),
                hint: "each instance in the file counts as one face; thin the instances out first, or raise max_total_faces with set_limits".into(),
            });
        }
        let tris = if keep {
            Ok(outline.stored_triangles)
        } else {
            gltf::estimate_triangles(&bytes)
        };
        if let Ok(tris) = tris {
            self.check_budget_faces(
                op,
                tris,
                Some("data"),
                "the file is too large for this session; decimate it first",
            )?;
        }
        let (read, from) =
            gltf::import_with_nodes(&bytes, keep).map_err(|e| CommandError::Import {
                format: "gltf".into(),
                reason: e.to_string(),
            })?;
        let gltf::NodeImport { scene, stats, warnings: import_warnings, tree } = read;
        if scene.objects.is_empty() && tree.as_ref().is_none_or(|t| t.nodes.is_empty()) {
            return Err(CommandError::Import {
                format: "gltf".into(),
                reason: "the file has no triangle meshes".into(),
            });
        }
        let single = scene.objects.len() == 1;
        // Materials never fail an import that read its geometry: a
        // problem reading them is a warning (faces keep placeholders).
        let (file_set, set_error) = match gltf::read_material_set(&bytes, None) {
            Ok(s) => (s, None),
            Err(e) => (
                gltf::MaterialSet::default(),
                Some(format!("materials not read ({e}); faces keep placeholder materials")),
            ),
        };
        let plan = (!self.as_070())
            .then(|| self.import_names(&scene.objects, tree.as_ref(), &from, name.as_deref()));
        // (Where nodes share the one mesh, nothing is called just `name`.)
        let exact = plan.as_ref().is_none_or(|p| p.exact);
        if let Some(n) = name.as_ref().filter(|n| single && (exact || n.trim().is_empty())) {
            self.check_new_name(n)?;
        }
        let mut skel_names = Vec::new();
        for s in scene.skeletons {
            let n = self.unique_skeleton_name(name.as_deref().unwrap_or("skeleton"));
            tx.push(Saved::Skeleton {
                name: n.clone(),
                index: self.skeletons.len(),
                state: None,
            });
            self.skeletons.push(NamedSkeleton {
                name: n.clone(),
                skeleton: s,
            });
            skel_names.push(n);
        }
        let mut res = CommandResult {
            op: op.into(),
            ..Default::default()
        };
        res.warnings.extend(file_set.warnings.iter().cloned());
        res.warnings.extend(set_error);
        res.warnings.extend(import_warnings);
        if copies > 0 && !keep {
            res.warnings.push(format!(
                "the file has {copies} instances (EXT_mesh_gpu_instancing), and keep_nodes false reads each instanced mesh once: import with keep_nodes true to keep them as a set"
            ));
        }
        let scene_actions = scene.actions;
        // Scene object -> session name and shape key names.
        let mut imported: Vec<(String, Vec<String>)> = Vec::new();
        // File image index -> session image name (interned on first use).
        let mut file_images: Vec<Option<Option<String>>> =
            vec![None; file_set.images.len()];
        for (i, (o, st)) in scene
            .objects
            .into_iter()
            .zip(stats.iter().map(Some).chain(std::iter::repeat(None)))
            .enumerate()
        {
            let n = match (&plan, &name, single) {
                (Some(p), _, _) => p.objects[i].clone(),
                // 0.7.0's names.
                (None, Some(n), true) => self.unique_name(n),
                (None, Some(n), false) => self.unique_name(&format!("{n}/{}", o.name)),
                (None, None, _) if o.name.is_empty() => self.unique_name("object"),
                (None, None, _) => self.unique_name(&o.name),
            };
            if let Some(st) = st {
                if st.split_vertices + st.nonmanifold_edges + st.dropped_faces > 0 {
                    res.warnings.push(format!(
                        "{n}: repaired on import ({} non-manifold edges cut, {} vertices split, {} degenerate faces dropped)",
                        st.nonmanifold_edges, st.split_vertices, st.dropped_faces
                    ));
                }
            }
            let sk = o.skeleton.and_then(|i| skel_names.get(i).cloned());
            let mut mesh = o.mesh;
            self.adopt_file_materials(
                tx,
                &mut mesh,
                &file_set,
                &mut file_images,
                &mut res.warnings,
            );
            self.insert_object(tx, n.clone(), mesh, sk);
            imported.push((
                n.clone(),
                o.shape_keys.iter().map(|k| k.name.clone()).collect(),
            ));
            if !o.shape_keys.is_empty() {
                let last = self.objects.len() - 1;
                self.obj_mut(last).shape_keys = o.shape_keys;
            }
            res.created_objects.push(n);
        }
        // The objects the file's animations drive.
        let mut keyed = imported.clone();
        if let Some(t) = tree {
            let names: Vec<String> = imported.iter().map(|x| x.0.clone()).collect();
            for (o, set) in self.place_tree(tx, t, name.as_deref(), &names, plan.as_ref(), &mut res) {
                keyed[o].0 = set;
            }
        }
        if res.created_objects.is_empty() {
            return Err(CommandError::Import {
                format: "gltf".into(),
                reason: "every node with a mesh is scaled to nothing or placed out of range".into(),
            });
        }
        let added =
            self.add_imported_actions(tx, scene_actions, &skel_names, &keyed, &mut res.warnings);
        res.action = self.imported_actions_info(&added);
        res.changed_objects = res.created_objects.clone();
        // The mesh, not an empty made for a node above it.
        let only = keyed.first().filter(|_| single).and_then(|x| self.find(&x.0));
        if let Some(i) = only {
            let r = self.base_result(op, i);
            res.object = r.object;
            res.counts = r.counts;
        }
        Ok(res)
    }

    /// `import_obj`.
    #[inline(never)]
    fn op_import_obj(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::ImportObj { data, name } = cmd else {
            unreachable!()
        };
        let bytes = decode_b64("data", &data)?;
        let faces = bytes
            .split(|&b| b == b'\n')
            .filter(|l| l.starts_with(b"f ") || l.starts_with(b"f\t"))
            .count();
        self.check_budget_faces(
            op,
            faces as u64,
            Some("data"),
            "the file is too large for this session; decimate it first",
        )?;
        let (mesh, report) =
            obj::import_obj_with_report(&bytes).map_err(|e| CommandError::Import {
                format: "obj".into(),
                reason: e.to_string(),
            })?;
        let name = match name {
            Some(n) => {
                self.check_new_name(&n)?;
                n
            }
            None => self.unique_name("obj"),
        };
        self.insert_object(tx, name.clone(), mesh, None);
        let mut res = self.base_result(op, self.objects.len() - 1);
        if !report.is_clean() {
            res.warnings.push(format!(
                "repaired on import ({} non-manifold edges cut, {} vertices split, {} degenerate faces dropped)",
                report.nonmanifold_edges, report.split_vertices, report.dropped_faces.len()
            ));
        }
        res.created_objects = vec![name.clone()];
        res.changed_objects = vec![name];
        Ok(res)
    }

    /// `import_stl`.
    #[inline(never)]
    fn op_import_stl(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::ImportStl {
            data,
            name,
            weld_distance,
            z_up,
        } = cmd else {
            unreachable!()
        };
        let bytes = decode_b64("data", &data)?;
        let weld = weld_distance.unwrap_or(crate::io::stl::DEFAULT_WELD_DISTANCE);
        if !(weld.is_finite() && weld >= 0.0) {
            return Err(CommandError::invalid_with(
                "weld_distance",
                format!("must be a finite number >= 0, got {weld}"),
                ">= 0",
                "1e-5 welds float noise; 0 joins only identical corners",
            ));
        }
        let import_err = |e: crate::io::stl::StlError| CommandError::Import {
            format: "stl".into(),
            reason: e.to_string(),
        };
        let (_, tris) = crate::io::stl::stl_triangle_count(&bytes).map_err(import_err)?;
        self.check_budget_faces(
            op,
            tris,
            Some("data"),
            "the file is too large for this session; decimate it first or raise max_faces",
        )?;
        let opts = crate::io::stl::StlOptions {
            weld_distance: weld,
            z_up: z_up.unwrap_or(false),
            ..Default::default()
        };
        let (mesh, rep) =
            crate::io::stl::import_stl_owned(bytes, &opts).map_err(import_err)?;
        let name = match name {
            Some(n) => {
                self.check_new_name(&n)?;
                n
            }
            None => self.unique_name("stl"),
        };
        self.insert_object(tx, name.clone(), mesh, None);
        let mut res = self.base_result(op, self.objects.len() - 1);
        if let Some(p) = rep.problems() {
            res.warnings.push(format!(
                "input is not a clean closed mesh: {p}; booleans need a closed shell (try a larger weld_distance, or merge_by_distance)"
            ));
        }
        res.import = Some(ImportInfo {
            format: rep.format.into(),
            triangles: rep.triangles,
            vertices: rep.vertices,
            watertight: rep.is_watertight(),
            degenerate: rep.degenerate,
            nonmanifold_edges: rep.nonmanifold_edges,
            split_vertices: rep.split_vertices,
            boundary_edges: rep.boundary_edges,
        });
        res.created_objects = vec![name.clone()];
        res.changed_objects = vec![name];
        Ok(res)
    }

    /// `helix`.
    #[inline(never)]
    fn op_helix(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Helix {
            name,
            radius,
            pitch,
            turns,
            taper,
            handedness,
            segments_per_turn,
            center,
            tube_radius,
            tube_segments,
            capped,
            output,
        } = cmd else {
            unreachable!()
        };
        let o = crate::helix::HelixOptions {
            radius: radius.unwrap_or(0.5),
            pitch: pitch.unwrap_or(0.25),
            turns: turns.unwrap_or(3.0),
            taper: taper.unwrap_or(1.0),
            left_handed: handedness == Some(Handedness::Left),
            segments_per_turn: segments_per_turn.unwrap_or(32),
        };
        let c = finite3("center", center.unwrap_or([0.0; 3]))?;
        let helix_err =
            |e: crate::helix::HelixError| CommandError::invalid(e.field, e.reason);
        if output == Some(HelixOutput::Path) {
            for (f, given) in [
                ("name", name.is_some()),
                ("tube_radius", tube_radius.is_some()),
                ("tube_segments", tube_segments.is_some()),
                ("capped", capped.is_some()),
            ] {
                if given {
                    return Err(CommandError::invalid(
                        f,
                        format!("output \"path\" makes no object, so {f} does not apply; drop it or use output \"tube\""),
                    ));
                }
            }
            let pts: Vec<[f32; 3]> = crate::helix::helix_points(&o)
                .map_err(helix_err)?
                .into_iter()
                .map(|p| add(p, c))
                .collect();
            return Ok(CommandResult {
                op: op.into(),
                path_length: Some(crate::helix::polyline_length(&pts)),
                points: Some(pts),
                ..Default::default()
            });
        }
        let (mut mesh, len) = crate::helix::helix_tube_with_length(
            &o,
            tube_radius.unwrap_or(0.05),
            tube_segments.unwrap_or(8),
            capped.unwrap_or(true),
        )
        .map_err(helix_err)?;
        for p in mesh.positions_mut() {
            *p = add(*p, c);
        }
        tags::tag_generated(
            &mut mesh,
            tags::Generated::HelixTube {
                capped: capped.unwrap_or(true),
            },
        );
        let mut res = self.add_generated(tx, op, name, "helix", mesh)?;
        res.path_length = Some(len);
        Ok(res)
    }

    /// `thread`.
    #[inline(never)]
    fn op_thread(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Thread {
            name,
            radius,
            length,
            pitch,
            depth,
            segments,
            rows_per_pitch,
            handedness,
            runout,
            center,
        } = cmd else {
            unreachable!()
        };
        let pitch = pitch.unwrap_or(0.1);
        let o = crate::helix::ThreadOptions {
            radius: radius.unwrap_or(0.25),
            length: length.unwrap_or(1.0),
            pitch,
            depth: depth.unwrap_or(0.6 * pitch),
            segments: segments.unwrap_or(32),
            rows_per_pitch: rows_per_pitch.unwrap_or(12),
            left_handed: handedness == Some(Handedness::Left),
            runout: runout.unwrap_or(true),
        };
        let c = finite3("center", center.unwrap_or([0.0; 3]))?;
        let mut mesh = crate::helix::screw_thread(&o).map_err(|e| {
            let mut reason = e.reason;
            if e.field == "depth" && depth.is_none() {
                reason.push_str(&format!(
                    " (depth was not given: the default is 0.6 x pitch = {}; give a smaller depth or pitch)",
                    0.6 * pitch
                ));
            }
            CommandError::invalid(e.field, reason)
        })?;
        for p in mesh.positions_mut() {
            *p = add(*p, c);
        }
        tags::tag_generated(&mut mesh, tags::Generated::Thread);
        self.add_generated(tx, op, name, "thread", mesh)
    }

    /// `set_limits`.
    #[inline(never)]
    fn op_set_limits(
        &mut self,
        op: &'static str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::SetLimits {
            max_faces,
            max_total_faces,
            default_reply,
        } = cmd else {
            unreachable!()
        };
        if let Some(n) = max_faces {
            if !(1..=MAX_FACES_CEILING).contains(&n) {
                return Err(CommandError::invalid_with(
                    "max_faces",
                    format!("must be in 1..={MAX_FACES_CEILING}, got {n}"),
                    format!("1..={MAX_FACES_CEILING}"),
                    "",
                ));
            }
        }
        if let Some(n) = max_total_faces {
            if !(1..=MAX_TOTAL_FACES_CEILING).contains(&n) {
                return Err(CommandError::invalid_with(
                    "max_total_faces",
                    format!("must be in 1..={MAX_TOTAL_FACES_CEILING}, got {n}"),
                    format!("1..={MAX_TOTAL_FACES_CEILING}"),
                    "",
                ));
            }
        }
        if let Some(m) = default_reply {
            self.opts.default_reply = m;
        }
        if let Some(n) = max_faces {
            self.set_max_faces(n);
        }
        if let Some(n) = max_total_faces {
            self.set_max_total_faces(n);
        }
        let mut res = CommandResult {
            op: op.into(),
            limits: Some(self.limits()),
            ..Default::default()
        };
        let l = self.limits();
        if l.total_faces > l.max_total_faces {
            res.warnings.push(format!(
                "the session already has {} faces, over max_total_faces {}: commands that add faces will fail until objects are removed or reduced",
                l.total_faces, l.max_total_faces
            ));
        }
        Ok(res)
    }

    /// `duplicate`.
    #[inline(never)]
    fn op_duplicate(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Duplicate {
            object,
            name,
            translate,
            rotate_deg,
            scale: scl,
            pivot,
            linked,
            on_edit,
        } = cmd else {
            unreachable!()
        };
        let linked = linked.unwrap_or(false);
        self.duplicate(tx, op, object, name, translate, rotate_deg, scl, pivot, linked, on_edit)
    }

    /// `generate_texture`.
    #[cfg(feature = "texgen")]
    #[inline(never)]
    fn op_generate_texture(
        &mut self,
        op: &'static str,
        tx: &mut Vec<Saved>,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::GenerateTexture {
            name,
            preset,
            recipe,
            size,
            seed,
            tileable,
            object,
            material,
            uv_scale,
            target,
            faces,
            projection,
            scale,
            sharpness,
        } = cmd else {
            unreachable!()
        };
        let recipe = match recipe {
            Some(v) => Some(Box::new(
                serde_json::from_value::<crate::texture::Recipe>(v).map_err(|e| {
                    CommandError::invalid_with(
                        "recipe",
                        e.to_string(),
                        "a recipe object (fields, base_color, roughness, metallic, height, normal, ao, wear)",
                        "start from a preset, or see generate_texture in docs/command-api.md",
                    )
                })?,
            )),
            None => None,
        };
        self.generate_texture(
            tx,
            op,
            texgen_cmd::GenArgs {
                name,
                preset,
                recipe,
                size,
                seed,
                tileable,
                object,
                material,
                uv_scale,
                target,
                faces,
                projection: projection.unwrap_or_default(),
                scale,
                sharpness,
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn transform(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        target: Option<Target>,
        faces: Option<Vec<u32>>,
        vertices: Option<Vec<u32>>,
        translate: Option<[f32; 3]>,
        rotate_deg: Option<[f32; 3]>,
        scl: Option<ScaleArg>,
        pivot: Option<Pivot>,
        proportional: Option<Proportional>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        if let Some(p) = &proportional {
            edit_c::proportional_radius(p)?;
        }
        if scene_cmd::whole_frame(&self.objects[idx], &target, &faces, &vertices) {
            let mut res = self.transform_frame(tx, op, idx, translate, rotate_deg, scl, pivot)?;
            if proportional.is_some() {
                res.warnings.push(edit_c::WHOLE_PROPORTIONAL.into());
            }
            return Ok(res);
        }
        if translate.is_none() && rotate_deg.is_none() && scl.is_none() {
            return Err(CommandError::invalid(
                "transform",
                "give at least one of translate, rotate_deg, scale",
            ));
        }
        let o = &self.objects[idx];
        let m = &o.mesh;
        let mut whole_object = false;
        // An animal keeps the normals it was made with.
        let mut kept = None;
        let named_object = target == Some(Target::Object) && faces.is_none() && vertices.is_none();
        let verts: Vec<u32> = match (faces, vertices) {
            (Some(_), Some(_)) => {
                return Err(CommandError::invalid(
                    "faces",
                    "give faces or vertices, not both",
                ))
            }
            (Some(f), None) => {
                select::check_faces(m, &o.name, &f)?;
                select::face_vertices(m, &f)
            }
            (None, Some(v)) => {
                select::check_vertices(m, &o.name, &v)?;
                Selection::new(Domain::Vertices, v).ids
            }
            // No target and nothing selected: the whole object, with a
            // warning (an explicit "target":"selection" still fails).
            (None, None) if target.is_none() && o.selection.is_empty() => {
                whole_object = true;
                m.vertices().map(|v| v.raw()).collect()
            }
            (None, None) => match target.unwrap_or(Target::Selection) {
                Target::Object => m.vertices().map(|v| v.raw()).collect(),
                Target::Selection => {
                    if o.selection.is_empty() {
                        return Err(CommandError::EmptySelection {
                            object: o.name.clone(),
                            needed: o.selection.domain,
                            current: o.selection.domain,
                        });
                    }
                    o.selection.vertex_ids(m)
                }
            },
        };
        let t = finite3("translate", translate.unwrap_or([0.0; 3]))?;
        let r = angles3("rotate_deg", rotate_deg.unwrap_or([0.0; 3]))?;
        let s = finite3("scale", scl.map_or([1.0; 3], ScaleArg::factors))?;
        check_scale(s)?;
        let mut warnings = Vec::new();
        if whole_object {
            warnings.push(format!(
                "transform: '{object}' has no selection, so the whole object moved (\"target\":\"object\" says so; \"target\":\"selection\" requires a selection)"
            ));
        }
        if t == [0.0; 3] && r == [0.0; 3] && s == [1.0; 3] {
            warnings.push(
                "transform: identity (no translation, rotation or scale); nothing moved"
                    .to_string(),
            );
        } else if o.creature.is_some() && !(whole_object || named_object) && verts.len() == m.num_vertices() {
            warnings.push(format!(
                "transform: '{object}' is an animal, and only its vertices moved: its skeleton, clips and far version stayed. \"target\":\"object\" moves all of it"
            ));
        }
        if s.iter().filter(|&&x| x < 0.0).count() % 2 == 1 {
            warnings.push("transform: an odd number of negative scale factors mirrors the geometry and turns its faces inside out".to_string());
        }
        let pts = || verts.iter().map(|&v| m.positions()[v as usize]);
        let pv = match pivot.unwrap_or(Pivot::Named(PivotKind::Centroid)) {
            Pivot::Point(p) => finite3("pivot", p)?,
            Pivot::Named(PivotKind::Origin) => [0.0; 3],
            Pivot::Named(PivotKind::BboxCenter) => {
                Aabb::from_points(pts()).map_or([0.0; 3], |b| b.center())
            }
            Pivot::Named(PivotKind::Centroid) => {
                let sum = pts().fold([0.0; 3], add);
                scale(sum, 1.0 / verts.len().max(1) as f32)
            }
        };
        // Every vertex moves fully: an ordinary move, which the object's
        // frame and children follow.
        let whole = whole_object || named_object;
        if whole && proportional.is_some() {
            warnings.push(edit_c::WHOLE_PROPORTIONAL.into());
        }
        if let Some(p) = proportional.filter(|_| !whole) {
            let moved = self.transform_proportional(tx, idx, &verts, &p, pv, s, r, t)?;
            let mut res = self.base_result(op, idx);
            res.moved_vertices = Some(moved);
            res.changed_objects = vec![object];
            res.warnings = warnings;
            return Ok(res);
        }
        let rot = euler_xyz_deg(r);
        let mut lin = [[0.0f32; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                lin[i][j] = rot[i][j] * s[j];
            }
        }
        if whole {
            // The object's frame, children and skeleton follow.
            let m = lin.map(|r| r.map(f64::from));
            let mut a = crate::scene_graph::Affine { m, t: [0.0; 3] };
            let back = a.vector(pv.map(f64::from));
            a.t = std::array::from_fn(|i| pv[i] as f64 - back[i] + t[i] as f64);
            kept = o.creature.is_some().then_some(a);
            self.moves.push((object.clone(), a));
        }
        let keyed = crate::shape_keys::has_offsets(&self.objects[idx].mesh);
        if kept.is_some() || keyed || has_normals(&self.objects[idx].mesh) {
            self.save_object(tx, &object);
        } else {
            self.save_positions(tx, idx);
        }
        let mesh = &mut self.obj_mut(idx).mesh;
        if let Some(a) = kept {
            crate::scene_graph::transform_mesh(mesh, &a);
        } else {
            let pos = mesh.positions_mut();
            for &v in &verts {
                let d = sub(pos[v as usize], pv);
                let mut q = [0.0; 3];
                for i in 0..3 {
                    q[i] = pv[i] + lin[i][0] * d[0] + lin[i][1] * d[1] + lin[i][2] * d[2] + t[i];
                }
                pos[v as usize] = q;
            }
            if keyed {
                // Shape-key offsets turn and scale with their vertices (a
                // translation moves basis and key alike).
                crate::shape_keys::transform_offsets(mesh, &lin, Some(&verts));
            }
            strip_normals(mesh);
        }
        let mut res = self.base_result(op, idx);
        res.moved_vertices = Some(verts.len());
        res.changed_objects = vec![object];
        res.warnings = warnings;
        Ok(res)
    }

    /// A scene table: one [`SceneRow`] per object (`objects`: `"*"` or
    /// absent for all, else the names), with what `include` asks for
    /// (default bbox and closed).
    #[inline(never)]
    fn scene_query(
        &self,
        objects: Option<NameList>,
        include: Option<Vec<QueryItem>>,
    ) -> Result<CommandResult, CommandError> {
        let include = include.unwrap_or_else(|| vec![QueryItem::Bbox, QueryItem::Closed]);
        if let Some(bad) = include.iter().find(|i| {
            !matches!(
                i,
                QueryItem::Bbox
                    | QueryItem::Counts
                    | QueryItem::Volume
                    | QueryItem::Area
                    | QueryItem::Closed
                    | QueryItem::Validate
                    | QueryItem::Tags
                    | QueryItem::Transform
            )
        }) {
            let name = serde_json::to_value(bad).unwrap_or(Value::Null);
            return Err(CommandError::invalid(
                "include",
                format!(
                    "a scene query (objects, or no object) reports bbox, counts, volume, area, closed, validate, tags and transform per object; {name} needs one object"
                ),
            ));
        }
        let idx: Vec<usize> = match objects {
            None => (0..self.objects.len()).collect(),
            Some(NameList::One(n)) if n == "*" => (0..self.objects.len()).collect(),
            Some(NameList::One(n)) => vec![self.require(&n)?],
            Some(NameList::Many(ns)) => ns
                .iter()
                .map(|n| self.require(n))
                .collect::<Result<_, _>>()?,
        };
        let has = |i: QueryItem| include.contains(&i);
        let mut rows = Vec::with_capacity(idx.len());
        for i in idx {
            let o = &self.objects[i];
            let node = has(QueryItem::Transform).then(|| self.node_info(i));
            if let Some(c) = &o.curve {
                rows.push(SceneRow {
                    name: o.name.clone(),
                    node,
                    splines: Some(c.splines.len()),
                    hidden: o.hidden,
                    bbox: has(QueryItem::Bbox)
                        .then(|| curve_cmd::curve_info(c).1.map(|b| [b.min, b.max]))
                        .flatten(),
                    ..Default::default()
                });
                continue;
            }
            if let Some(h) = &o.hair {
                rows.push(SceneRow {
                    name: o.name.clone(),
                    node,
                    strands: Some(h.curves.len()),
                    hidden: o.hidden,
                    bbox: has(QueryItem::Bbox)
                        .then(|| h.curves.bounding_box().map(|b| [b.min, b.max]))
                        .flatten(),
                    ..Default::default()
                });
                continue;
            }
            let mut row = SceneRow {
                name: o.name.clone(),
                hidden: o.hidden,
                node,
                ..Default::default()
            };
            if o.is_node_only() {
                rows.push(row);
                continue;
            }
            if let Some((s, Some(items))) = o.shared() {
                // Instances: from the stored mesh, without building copies.
                if has(QueryItem::Bbox) {
                    row.bbox = object_bboxes(o).0.map(|b| [b.min, b.max]);
                }
                if has(QueryItem::Counts) {
                    row.tris = Some(mesh_tris(&s.mesh) * items.len());
                    row.shells = Some(s.mesh.shell_ids().1 * items.len());
                }
                if has(QueryItem::Closed) || has(QueryItem::Volume) || has(QueryItem::Area) {
                    row.closed = Some(s.mesh.boundary_loops().is_empty());
                }
                if has(QueryItem::Validate) {
                    row.valid = Some(ops_ext::validate_info(&s.mesh).valid);
                }
                if has(QueryItem::Tags) {
                    row.tags = Some(tags::counts(&s.mesh));
                }
                rows.push(row);
                continue;
            }
            let ev = o.evaluated();
            if has(QueryItem::Bbox) {
                row.bbox = object_bboxes(o).0.map(|b| [b.min, b.max]);
            }
            if has(QueryItem::Counts) {
                row.tris = Some(mesh_tris(&ev));
                row.shells = Some(ev.shell_ids().1);
            }
            let closed = ev.boundary_loops().is_empty();
            if has(QueryItem::Volume) || has(QueryItem::Area) {
                let (v, a) = volume_area(&ev);
                row.volume = closed.then_some(v);
                row.area = Some(a);
            }
            if has(QueryItem::Volume) || has(QueryItem::Area) || has(QueryItem::Closed) {
                row.closed = Some(closed);
            }
            if has(QueryItem::Validate) {
                row.valid = Some(ops_ext::validate_info(&ev).valid);
            }
            if has(QueryItem::Tags) {
                // The cage's tags, like the one-object query (selectors
                // act on the cage).
                row.tags = Some(tags::counts(o.shared().map_or(&o.mesh, |(s, _)| &s.mesh)));
            }
            rows.push(row);
        }
        Ok(CommandResult {
            op: "query".into(),
            query: Some(QueryOutput {
                scene: Some(rows),
                actions: (!self.actions.is_empty()).then(|| self.action_names()),
                ..Default::default()
            }),
            ..Default::default()
        })
    }

    #[inline(never)]
    fn query(
        &self,
        object: Option<String>,
        include: Option<Vec<QueryItem>>,
        faces: Option<Vec<u32>>,
        vertices: Option<Vec<u32>>,
        limit: Option<usize>,
    ) -> Result<CommandResult, CommandError> {
        let include = include.unwrap_or_else(|| match object {
            Some(_) => vec![QueryItem::Counts, QueryItem::Bbox, QueryItem::Selection],
            None => vec![QueryItem::Objects],
        });
        let limit = limit.unwrap_or(256);
        let mut q = QueryOutput::default();
        let mut res = CommandResult {
            op: "query".into(),
            ..Default::default()
        };
        let idx = match &object {
            Some(n) => Some(self.require(n)?),
            None => None,
        };
        if let Some(c) = idx.and_then(|i| self.objects[i].curve.as_ref()) {
            // A curve object has splines, not faces.
            if let Some(bad) = include
                .iter()
                .find(|i| !matches!(i, QueryItem::Counts | QueryItem::Bbox | QueryItem::Selection | QueryItem::Transform))
            {
                let name = serde_json::to_value(bad).unwrap_or(Value::Null);
                return Err(CommandError::invalid_with(
                    "include",
                    format!("{} is a curve object; {name} applies to meshes", object.unwrap_or_default()),
                    "counts, bbox (a curve object reports its splines)",
                    "drop include to get the curve summary; curve_to_mesh makes a mesh",
                ));
            }
            let i = idx.expect("curve object");
            let node = include.contains(&QueryItem::Transform).then(|| self.node_info(i));
            if self.objects[i].hidden || node.is_some() {
                res.query = Some(QueryOutput {
                    hidden: self.objects[i].hidden,
                    node,
                    ..Default::default()
                });
            }
            let (info, bbox) = curve_cmd::curve_info(c);
            res.object = object;
            res.curve = Some(info);
            res.stats = Some(Stats {
                bbox: bbox.map(bbox_info),
                ..Default::default()
            });
            return Ok(res);
        }
        if let Some(h) = idx.and_then(|i| self.objects[i].hair.as_ref()) {
            // A hair object has strands, not faces: its summary and box.
            if let Some(bad) = include
                .iter()
                .find(|i| !matches!(i, QueryItem::Counts | QueryItem::Bbox | QueryItem::Selection | QueryItem::Transform))
            {
                let name = serde_json::to_value(bad).unwrap_or(Value::Null);
                return Err(CommandError::invalid_with(
                    "include",
                    format!("{} is a hair object; {name} applies to meshes", object.unwrap_or_default()),
                    "counts, bbox (a hair object reports its hair summary)",
                    "drop include to get the hair summary",
                ));
            }
            let i = idx.expect("hair object");
            let node = include.contains(&QueryItem::Transform).then(|| self.node_info(i));
            if self.objects[i].hidden || node.is_some() {
                res.query = Some(QueryOutput {
                    hidden: self.objects[i].hidden,
                    node,
                    ..Default::default()
                });
            }
            res.object = object;
            res.hair = Some(h.info());
            res.stats = Some(Stats {
                bbox: h.curves.bounding_box().map(bbox_info),
                ..Default::default()
            });
            return Ok(res);
        }
        // Linked objects are read as one scene-space mesh. Of a set of
        // instances only the items about places need that; the others read
        // the mesh stored once.
        let set = idx
            .and_then(|i| self.objects[i].shared())
            .and_then(|(s, items)| items.map(|x| (Arc::clone(s), x.len())));
        let placed = |i: &QueryItem| {
            matches!(
                i,
                QueryItem::Faces | QueryItem::Vertices | QueryItem::Volume | QueryItem::Area
            )
        };
        let needs_mesh = include.iter().any(|i| set.is_none() || placed(i));
        let mesh = match idx {
            Some(i) if needs_mesh => {
                let o = &self.objects[i];
                let n = o.world_faces();
                if set.is_some() && n > self.max_faces() {
                    return Err(CommandError::invalid_with(
                        "include",
                        format!("'{}' is a set of instances with {n} faces together, over max_faces {}", o.name, self.max_faces()),
                        "bbox, transform, or a scene query (objects)",
                        "query the source object for its faces, or raise max_faces with set_limits",
                    ));
                }
                Some(o.world_mesh("query", self.max_faces().max(n))?)
            }
            _ => None,
        };
        for item in include {
            if item == QueryItem::Objects {
                q.objects = Some(
                    self.objects
                        .iter()
                        .map(|o| ObjectSummary {
                            name: o.name.clone(),
                            counts: object_counts(o),
                            skeleton: o.skeleton.clone(),
                            selected: o.selection.ids.len(),
                            strands: o.hair.as_ref().map(|h| h.curves.len()),
                            splines: o.curve.as_ref().map(|c| c.splines.len()),
                            hidden: o.hidden,
                            kind: Some(o.content().kind()).filter(|k| *k != "mesh"),
                            parent: o.node().and_then(|n| n.parent.clone()),
                            collections: o.node().map_or(Vec::new(), |n| n.collections.clone()),
                        })
                        .collect(),
                );
                q.skeletons = Some(
                    self.skeletons
                        .iter()
                        .map(|s| SkeletonSummary {
                            name: s.name.clone(),
                            bones: s.skeleton.len(),
                        })
                        .collect(),
                );
                if !self.actions.is_empty() {
                    q.actions = Some(self.action_names());
                }
                continue;
            }
            let Some(i) = idx else {
                return Err(CommandError::invalid(
                    "include",
                    "counts, bbox, selection, faces, vertices, validate, modifiers, tags, volume, area and transform need an object",
                ));
            };
            let o = &self.objects[i];
            let m: &Mesh = match (&set, &mesh) {
                (Some((s, _)), _) if !placed(&item) => &s.mesh,
                (_, Some(m)) => m,
                _ => &o.mesh,
            };
            match item {
                QueryItem::Transform => q.node = Some(self.node_info(i)),
                QueryItem::Counts => {
                    // Instances: every copy counted.
                    let n = set.as_ref().map_or(1, |x| x.1);
                    q.counts = Some(QueryCounts {
                        vertices: m.num_vertices() * n,
                        edges: m.num_edges() * n,
                        faces: m.num_faces() * n,
                        triangles: mesh_tris(m) * n,
                        vertex_slots: m.vertex_slots() * n,
                        face_slots: m.face_slots() * n,
                        shells: m.shell_ids().1 * n,
                        boundary_loops: m.boundary_loops().len() * n,
                        evaluated: evaluated_counts(o),
                    })
                }
                QueryItem::Bbox => {
                    (q.bbox, q.cage_bbox) = object_bboxes(o);
                    q.pose = self.pose_info(o);
                    q.constraints = self.constraints_info(o);
                    q.shape_keys = self.shape_keys_info(o);
                    q.animal = o.creature.as_deref().map(|c| animal_cmd::AnimalMade {
                        species: c.species.clone(),
                        spec_version: c.spec_version,
                    });
                    res.warnings.extend(self.pose_unshown_warning(o));
                }
                QueryItem::Selection => q.selection = Some(o.selection.info()),
                QueryItem::Faces => {
                    let ids: Vec<u32> = match &faces {
                        Some(f) => {
                            select::check_faces(m, &o.name, f)?;
                            f.clone()
                        }
                        None if o.selection.domain == Domain::Faces && !o.selection.is_empty() => {
                            o.selection.ids.clone()
                        }
                        None => m.faces().map(|f| f.raw()).collect(),
                    };
                    q.truncated |= ids.len() > limit;
                    let users = tags::user_names(m);
                    q.faces = Some(
                        ids.iter()
                            .take(limit)
                            .map(|&f| {
                                let f = FaceId::new(f);
                                FaceInfo {
                                    id: f.raw(),
                                    centroid: m.face_centroid(f),
                                    normal: m.face_normal(f),
                                    area: m.face_area(f),
                                    vertices: m.face_vertices(f).map(|v| v.raw()).collect(),
                                    tags: tags::face_tags(m, f, &users),
                                }
                            })
                            .collect(),
                    );
                }
                QueryItem::Vertices => {
                    let ids: Vec<u32> = match &vertices {
                        Some(v) => {
                            select::check_vertices(m, &o.name, v)?;
                            v.clone()
                        }
                        None if !o.selection.is_empty() => o.selection.vertex_ids(m),
                        None => m.vertices().map(|v| v.raw()).collect(),
                    };
                    q.truncated |= ids.len() > limit;
                    q.vertices = Some(
                        ids.iter()
                            .take(limit)
                            .map(|&v| VertexInfo {
                                id: v,
                                position: m.positions()[v as usize],
                            })
                            .collect(),
                    );
                }
                QueryItem::Validate => q.validate = Some(ops_ext::validate_info(m)),
                QueryItem::Modifiers => q.modifiers = Some(o.modifiers_info()),
                QueryItem::Tags => q.tags = Some(tags::counts(m)),
                QueryItem::Shading => {
                    let (info, cut) = normals_cmd::query_info(m, limit);
                    q.truncated |= cut;
                    q.shading = Some(info);
                }
                QueryItem::Seams => {
                    let edges = m.seam_edges();
                    q.truncated |= edges.len() > limit;
                    let mut pinned = std::collections::BTreeMap::new();
                    for name in m.attr_names(AttrDomain::Corner) {
                        let Some(layer) = name.strip_suffix("_pin") else {
                            continue;
                        };
                        let Some(p) = m.attr(AttrDomain::Corner, name).and_then(|a| a.as_i32())
                        else {
                            continue;
                        };
                        let n = m
                            .faces()
                            .flat_map(|f| m.face_halfedges(f))
                            .filter(|h| p[h.index()] != 0)
                            .count();
                        if n > 0 {
                            pinned.insert(layer.to_string(), n);
                        }
                    }
                    q.seams = Some(SeamsInfo {
                        count: edges.len(),
                        edges: edges
                            .iter()
                            .take(limit)
                            .map(|&e| {
                                let (a, b) = m.edge_vertices(e);
                                [a.raw(), b.raw()]
                            })
                            .collect(),
                        pinned,
                    });
                }
                QueryItem::Volume | QueryItem::Area => {
                    let ev = match &mesh {
                        Some(m) if o.shared().is_some() => Arc::new(m.clone().into_owned()),
                        _ => o.evaluated(),
                    };
                    let (v, a) = volume_area(&ev);
                    let closed = ev.boundary_loops().is_empty();
                    // An open surface encloses nothing: no volume.
                    q.volume = closed.then_some(v);
                    q.area = Some(a);
                    q.closed = Some(closed);
                }
                QueryItem::Closed => {
                    q.closed = Some(if o.shared().is_some() {
                        m.boundary_loops().is_empty()
                    } else {
                        o.evaluated_view().topology().boundary_loops().is_empty()
                    });
                }
                QueryItem::Objects => unreachable!("handled above"),
            }
        }
        if let Some(i) = idx {
            res.object = Some(self.objects[i].name.clone());
            res.counts = Some(object_counts(&self.objects[i]));
            q.hidden = self.objects[i].hidden;
        }
        res.query = Some(q);
        Ok(res)
    }
}

/// Rejects scale factors that would collapse geometry into zero-area faces.
fn check_scale(s: [f32; 3]) -> Result<(), CommandError> {
    if let Some(k) = s.iter().position(|x| x.abs() < 1e-12) {
        return Err(CommandError::invalid_with(
            "scale",
            format!(
                "component {} ({}) is 0, which flattens the geometry into zero-area faces",
                k,
                ["x", "y", "z"][k]
            ),
            "non-zero on every axis (negative mirrors)",
            "to flatten, use a small factor such as 0.001; to remove geometry, use delete_faces",
        ));
    }
    Ok(())
}

/// A stage of `host`'s evaluation that its face limit refused
/// ([`crate::modifiers::ModifierStack::set_face_limit`]).
struct LimitRefusal {
    host: String,
    stage: usize,
    type_name: String,
    text: String,
}

/// The stages of `name`'s evaluation that its face limit refused.
fn limit_refusals(name: &str, ev: &crate::modifiers::Evaluation) -> Vec<LimitRefusal> {
    ev.stages
        .iter()
        .enumerate()
        .filter_map(|(i, st)| {
            let e = st.error.as_deref()?;
            // The stage limit's own refusals; an operand refused at
            // binding was warned about when it was refused.
            crate::modifiers::is_limit_refusal(e).then(|| LimitRefusal {
                host: name.to_string(),
                stage: i,
                type_name: st.type_name.to_string(),
                text: format!("'{name}' modifier {i} ({}): {e}", st.type_name),
            })
        })
        .collect()
}

/// The operand names of the boolean entries in `entries`, in order, each
/// once.
fn boolean_operands(entries: &[ModifierEntry]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in entries {
        if let crate::modifiers::ModifierKind::Boolean { with, .. } = &e.kind {
            if !out.contains(with) {
                out.push(with.clone());
            }
        }
    }
    out
}

fn command_object(cmd: &Command) -> Option<&str> {
    match cmd {
        Command::CreatePrimitive { name, .. }
        | Command::Revolve { name, .. }
        | Command::Loft { name, .. }
        | Command::Animal { name, .. }
        | Command::Asset { name, .. }
        | Command::Vehicle { name, .. }
        | Command::Garment { name, .. } => name.as_deref(),
        Command::DeleteObject { object }
        | Command::RenameObject { object, .. }
        | Command::SetVisibility { object, .. }
        | Command::Extrude { object, .. }
        | Command::Subdivide { object, .. }
        | Command::Mirror { object, .. }
        | Command::MergeByDistance { object, .. }
        | Command::LoopCut { object, .. }
        | Command::DeleteFaces { object, .. }
        | Command::Decimate { object, .. }
        | Command::Transform { object, .. }
        | Command::Bevel { object, .. }
        | Command::Array { object, .. }
        | Command::Solidify { object, .. }
        | Command::AddModifier { object, .. }
        | Command::SetModifier { object, .. }
        | Command::RemoveModifier { object, .. }
        | Command::MoveModifier { object, .. }
        | Command::ApplyModifier { object, .. }
        | Command::SetModifiers { object, .. }
        | Command::Select { object, .. }
        | Command::UvUnwrap { object, .. }
        | Command::MarkSeam { object, .. }
        | Command::UvPin { object, .. }
        | Command::UvRelax { object, .. }
        | Command::UvLightmap { object, .. }
        | Command::UvStitch { object, .. }
        | Command::UvAlign { object, .. }
        | Command::UvUdim { object, .. }
        | Command::Inset { object, .. }
        | Command::Displace { object, .. }
        | Command::SetMaterial { object, .. }
        | Command::PaintVertexColors { object, .. }
        | Command::BakeAo { object, .. }
        | Command::BakeNormal { object, .. }
        | Command::BakeCurvature { object, .. }
        | Command::BakeThickness { object, .. }
        | Command::Duplicate { object, .. }
        | Command::Boolean { object, .. }
        | Command::Tag { object, .. }
        | Command::Untag { object, .. }
        | Command::TransferWeights { object, .. }
        | Command::Shrinkwrap { object, .. }
        | Command::SnapToSurface { object, .. }
        | Command::CheckPokeThrough { object, .. }
        | Command::ClothSimulate { object, .. }
        | Command::Place { object, .. }
        | Command::Align { object, .. }
        | Command::Bisect { object, .. }
        | Command::Bridge { object, .. }
        | Command::Fill { object, .. }
        | Command::GridFill { object, .. }
        | Command::Dissolve { object, .. }
        | Command::LimitedDissolve { object, .. }
        | Command::EdgeSlide { object, .. }
        | Command::VertexSlide { object, .. }
        | Command::Smooth { object, .. }
        | Command::Separate { object, .. }
        | Command::Triangulate { object, .. }
        | Command::TrisToQuads { object, .. }
        | Command::Symmetrize { object, .. }
        | Command::ConvexHull { object, .. }
        | Command::Remesh { object, .. }
        | Command::Spin { object, .. }
        | Command::Screw { object, .. } => Some(object),
        Command::Pose {
            object, skeleton, ..
        }
        | Command::ConstraintAdd {
            object, skeleton, ..
        }
        | Command::ConstraintSet {
            object, skeleton, ..
        }
        | Command::ConstraintRemove {
            object, skeleton, ..
        } => object.as_deref().or(skeleton.as_deref()),
        Command::ConstraintBake { action, .. } => Some(action),
        Command::ShapeKeyAdd { object, .. }
        | Command::ShapeKeySet { object, .. }
        | Command::ShapeKeyApply { object, .. }
        | Command::ShapeKeyRemove { object, .. }
        | Command::ShapeKeyMirror { object, .. }
        | Command::WeightsNormalize { object, .. }
        | Command::WeightsLimit { object, .. }
        | Command::WeightsClean { object, .. }
        | Command::WeightsAdjust { object, .. }
        | Command::WeightsMirror { object, .. }
        | Command::WeightsSmooth { object, .. }
        | Command::VertexGroupAdd { object, .. }
        | Command::VertexGroupRename { object, .. }
        | Command::VertexGroupRemove { object, .. }
        | Command::VertexGroupAssign { object, .. }
        | Command::VertexGroupRemoveFrom { object, .. } => Some(object),
        Command::Keyframe { action, .. }
        | Command::SampleAction { action, .. }
        | Command::DeleteAction { action } => Some(action),
        Command::GenerateTexture { object, .. } => object.as_deref(),
        Command::AutoWeights { objects, .. } => objects.first().map(|s| s.as_str()),
        Command::CreateSkeleton { name, .. } => Some(name),
        Command::UvTexel {
            object, objects, ..
        } => object
            .as_deref()
            .or(objects.as_ref().and_then(|o| o.first()).map(|s| s.as_str())),
        Command::Join { name, objects, .. } => {
            name.as_deref().or(objects.first().map(|s| s.as_str()))
        }
        Command::ImportGltf { name, .. }
        | Command::ImportObj { name, .. }
        | Command::ImportStl { name, .. }
        | Command::Helix { name, .. }
        | Command::Thread { name, .. }
        | Command::Sweep { name, .. }
        | Command::Pipe { name, .. }
        | Command::CurveCreate { name, .. }
        | Command::SkinMesh { name, .. }
        | Command::CreateText { name, .. } => name.as_deref(),
        Command::CurveToMesh { name, object, .. } => name.as_deref().or(Some(object)),
        Command::CurveEdit { object, .. } => Some(object),
        Command::HairGenerate { name, object, .. }
        | Command::HairInterpolate { name, object, .. }
        | Command::HairCards { name, object, .. }
        | Command::HairFur { name, object, .. } => name.as_deref().or(Some(object)),
        Command::ShadeSmooth { object, .. }
        | Command::ShadeFlat { object, .. }
        | Command::ShadeAutoSmooth { object, .. }
        | Command::MarkSharp { object, .. }
        | Command::ClearSharp { object, .. }
        | Command::WeightedNormals { object, .. }
        | Command::RecalculateNormals { object, .. }
        | Command::FlipNormals { object, .. }
        | Command::SetNormals { object, .. } => Some(object),
        Command::HairTrim { object, .. }
        | Command::HairSmooth { object, .. }
        | Command::HairStraighten { object, .. }
        | Command::HairClump { object, .. }
        | Command::HairFrizz { object, .. }
        | Command::HairCurl { object, .. }
        | Command::HairComb { object, .. }
        | Command::HairSetAttributes { object, .. }
        | Command::HairStroke { object, .. } => Some(object),
        Command::Query { .. }
        | Command::CheckContacts { .. }
        | Command::LoadFont { .. }
        | Command::LoadImage { .. }
        | Command::BakeLightmap { .. }
        | Command::ExportGlb { .. }
        | Command::ExportStl { .. }
        | Command::ExportObj { .. }
        | Command::ExportPly { .. }
        | Command::Export3mf { .. }
        | Command::Parent { .. }
        | Command::Unparent { .. }
        | Command::MakeSingleUser { .. }
        | Command::SetLimits { .. }
        | Command::Undo { .. }
        | Command::Redo { .. }
        | Command::ListCheckpoints {} => None,
        Command::AddEmpty { name, .. }
        | Command::Scatter { name, .. }
        | Command::SetCamera { name, .. }
        | Command::SetLight { name, .. }
        | Command::ImportPly { name, .. } => name.as_deref(),
        Command::SetTransform { object, .. }
        | Command::SetOrigin { object, .. }
        | Command::SetLinkedEdit { object, .. } => Some(object),
        Command::Collection { name, .. }
        | Command::Checkpoint { name }
        | Command::Restore { name }
        | Command::DropCheckpoint { name } => Some(name),
    }
}

/// Rotation matrix (row-major) for Euler angles in degrees, applied X, then Y, then Z.
fn euler_xyz_deg(r: [f32; 3]) -> [[f32; 3]; 3] {
    let (sx, cx) = r[0].to_radians().sin_cos();
    let (sy, cy) = r[1].to_radians().sin_cos();
    let (sz, cz) = r[2].to_radians().sin_cos();
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    mat3_mul(&rz, &mat3_mul(&ry, &rx))
}

fn mat3_mul(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut o = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            o[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    o
}

/// What happened to the marked seams `before` (vertex pairs before the op)
/// through an op that did not manage seams itself: edges kept without
/// their seam flag (an op that forgot to carry it), seams of a rebuilt mesh
/// that cannot be followed, and seam edges removed with their geometry.
/// Split edges (loop cut, subdivide) carry their flag and are not counted.
fn seam_drop_warning(
    op: &str,
    m: &Mesh,
    before: &[(VertId, VertId)],
    remap: Option<&crate::mesh::Remap>,
) -> Option<String> {
    let total = before.len();
    let left = m.num_seams();
    let (mut cleared, mut lost, mut removed) = (0usize, 0usize, 0usize);
    for &(a, b) in before {
        let map = |v: VertId| match remap {
            Some(r) => r.vertex(v),
            None => m.is_vertex_alive(v).then_some(v),
        };
        match (map(a), map(b)) {
            (Some(a), Some(b)) => match m.find_halfedge(a, b) {
                Some(h) if !m.is_seam(h.edge()) => cleared += 1,
                Some(_) => {}
                None => removed += 1,
            },
            _ => lost += 1,
        }
    }
    if cleared > 0 {
        return Some(format!(
            "{op} kept {cleared} edges that were marked UV seams but dropped their seam flag; mark them again (mark_seam) before uv_unwrap"
        ));
    }
    if left >= total {
        return None;
    }
    let gone = total - left;
    if lost > 0 {
        Some(format!(
            "{op} rebuilt the mesh and dropped {gone} of the {total} marked UV seams; mark them again (mark_seam) before uv_unwrap"
        ))
    } else if removed > 0 {
        Some(format!(
            "{op} removed {gone} marked UV seam edges along with their geometry ({left} remain)"
        ))
    } else {
        None
    }
}

/// Carries the sharp edges `before` through an op that did not manage
/// them (the shading commands do): an edge that is still there (its
/// vertices followed through the remap, or, for a rebuilt mesh, found again
/// at exactly the same two positions) gets its flag back; the rest are
/// reported. Two cases count as carried, not lost: an edge split by the
/// op (loop cut, subdivide, bisect), whose ends are now joined by a chain
/// of sharp edges through vertices the op added; and a sharp chain
/// a-m1-...-mk-b whose inner vertices the op all removed (dissolve; each
/// mi had just the two sharp edges of the chain), now one sharp edge (or
/// such a chain) a-b that was not an edge before (`spans` lists the pairs
/// that were). An edge whose end the op gave to a copy of its vertex, at the
/// same place (bisect, where parts touch at a point), is carried too.
/// `old_verts` is the vertex alive bitmap before the op.
fn carry_sharp(
    op: &str,
    m: &mut Mesh,
    before: &[SharpPair],
    spans: &[(VertId, VertId)],
    old_verts: &[bool],
    remap: Option<&crate::mesh::Remap>,
) -> Option<String> {
    let total = before.len();
    let key = |p: Point3| p.map(|x| (x + 0.0).to_bits());
    let mut at: Option<std::collections::HashMap<[u32; 3], VertId, crate::hash::FxBuild>> = None;
    // Vertices that existed before the op (images through the remap).
    let old: Vec<bool> = match remap {
        None => (0..m.vertex_slots())
            .map(|i| old_verts.get(i).copied().unwrap_or(false))
            .collect(),
        Some(r) => {
            let mut o = vec![false; m.vertex_slots()];
            for (i, &was) in old_verts.iter().enumerate() {
                if was {
                    if let Some(v) = r.vertex(VertId::new(i as u32)) {
                        if let Some(x) = o.get_mut(v.index()) {
                            *x = true;
                        }
                    }
                }
            }
            o
        }
    };
    let map = |m: &Mesh, v: VertId| match remap {
        Some(r) => r.vertex(v).filter(|&v| m.is_vertex_alive(v)),
        None => m.is_vertex_alive(v).then_some(v),
    };
    let mut missing = 0usize;
    // Sharp edges with a new end, by the positions of both ends: made when
    // first needed.
    type Ends = [[u32; 3]; 2];
    let ends = |a: Point3, b: Point3| -> Ends {
        let (a, b) = (key(a), key(b));
        [a.min(b), a.max(b)]
    };
    let mut at_new: Option<std::collections::HashSet<Ends, crate::hash::FxBuild>> = None;
    // Sharp edges that lost one end: the removed (old) vertex -> the other
    // ends (old ids).
    let mut lost_mid: std::collections::BTreeMap<u32, Vec<VertId>> = Default::default();
    // Sharp edges that lost both ends (old ids).
    let mut lost_both: Vec<(u32, u32)> = Vec::new();
    for &(a, b, pa, pb) in before {
        let (ma, mb) = (map(m, a), map(m, b));
        let mut edge = match (ma, mb) {
            (Some(a), Some(b)) => m.find_halfedge(a, b).map(|h| h.edge()),
            _ => None,
        };
        if edge.is_none() {
            // Moved or renumbered: look for an edge at the same positions.
            let at = at.get_or_insert_with(|| {
                let mut h = std::collections::HashMap::default();
                for v in m.vertices() {
                    h.entry(key(m.position(v))).or_insert(v);
                }
                h
            });
            if let (Some(&a), Some(&b)) = (at.get(&key(pa)), at.get(&key(pb))) {
                edge = m.find_halfedge(a, b).map(|h| h.edge());
            }
        }
        match edge {
            Some(e) => {
                m.set_sharp(e, true);
            }
            None => match (ma, mb) {
                (Some(x), Some(y)) if sharp_chain(m, x, y, &old) => {}
                // Still there, but at a copy of its vertex.
                (Some(_), Some(_))
                    if at_new
                        .get_or_insert_with(|| {
                            let new = |v: VertId| !old.get(v.index()).copied().unwrap_or(false);
                            (m.sharp_edges().iter())
                                .map(|e| (m.from_vertex(e.halfedge(0)), m.to_vertex(e.halfedge(0))))
                                .filter(|&(a, b)| new(a) || new(b))
                                .map(|(a, b)| ends(m.position(a), m.position(b)))
                                .collect()
                        })
                        .contains(&ends(pa, pb)) => {}
                (Some(_), None) => lost_mid.entry(b.0).or_default().push(a),
                (None, Some(_)) => lost_mid.entry(a.0).or_default().push(b),
                (None, None) => lost_both.push((a.0, b.0)),
                _ => missing += 1,
            },
        }
    }
    // Removed vertices joined by lost sharp edges form runs: each run with
    // its surviving ends and the sharp edges it lost. Dense ids, then a
    // union-find with union by size and path halving (linear in practice
    // whatever order the edges come in).
    let mut ids: Vec<u32> = lost_mid.keys().copied().collect();
    ids.extend(lost_both.iter().flat_map(|&(a, b)| [a, b]));
    ids.sort_unstable();
    ids.dedup();
    let at = |v: u32| ids.binary_search(&v).expect("a removed vertex");
    let mut parent: Vec<usize> = (0..ids.len()).collect();
    let mut size = vec![1usize; ids.len()];
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for &(a, b) in &lost_both {
        let (ra, rb) = (find(&mut parent, at(a)), find(&mut parent, at(b)));
        if ra != rb {
            let (big, small) = if size[ra] >= size[rb] { (ra, rb) } else { (rb, ra) };
            parent[small] = big;
            size[big] += size[small];
        }
    }
    let root: Vec<usize> = (0..ids.len()).map(|i| find(&mut parent, i)).collect();
    // Per run (indexed by its root): removed vertices, sharp edges lost
    // inside it, and its surviving ends (old ids); per removed vertex, its
    // lost sharp edges.
    let mut runs: Vec<(usize, usize, Vec<VertId>)> = vec![(0, 0, Vec::new()); ids.len()];
    let mut degree = vec![0usize; ids.len()];
    for &r in &root {
        runs[r].0 += 1;
    }
    for &(a, b) in &lost_both {
        let (ia, ib) = (at(a), at(b));
        runs[root[ia]].1 += 1;
        degree[ia] += 1;
        degree[ib] += 1;
    }
    for (&v, ends) in &lost_mid {
        let i = at(v);
        runs[root[i]].2.extend_from_slice(ends);
        degree[i] += ends.len();
    }
    let mut simple = vec![true; ids.len()];
    for (i, &d) in degree.iter().enumerate() {
        simple[root[i]] &= d == 2;
    }
    for (r, (verts, inner, ends)) in runs.iter().enumerate() {
        if *verts == 0 {
            continue;
        }
        // A path: every removed vertex has two sharp edges, and the run
        // has one edge fewer than vertices inside it.
        let path = simple[r] && *inner + 1 == *verts;
        let joined = path
            && match ends.as_slice() {
                // Not when the two ends were already an edge (a triangle's
                // third side): that edge is not the join.
                [x, y] if spans.binary_search(&((*x).min(*y), (*x).max(*y))).is_ok() => false,
                [x, y] => match (map(m, *x), map(m, *y)) {
                    (Some(x), Some(y)) => {
                        m.find_halfedge(x, y).is_some_and(|h| m.is_sharp(h.edge()))
                            || sharp_chain(m, x, y, &old)
                    }
                    _ => false,
                },
                _ => false,
            };
        if !joined {
            missing += ends.len() + inner;
        }
    }
    // The lost ones, counted directly (an op that splits an edge may leave
    // more sharp edges than it had, and still lose some).
    if missing == 0 {
        return None;
    }
    let left = m.num_sharp();
    Some(format!(
        "{op} dropped {missing} of the {total} sharp edges (their edges are gone or moved; {left} remain); mark them again (mark_sharp, e.g. with angle_deg) to keep those edges hard"
    ))
}

/// A path of sharp edges from `a` to `b` whose inner vertices are all new
/// (not in `old`): what an edge split by the op leaves.
fn sharp_chain(m: &Mesh, a: VertId, b: VertId, old: &[bool]) -> bool {
    let is_new = |v: VertId| !old.get(v.index()).copied().unwrap_or(false);
    let mut stack = vec![a];
    let mut seen = std::collections::HashSet::new();
    seen.insert(a);
    while let Some(v) = stack.pop() {
        for h in m.vertex_outgoing(v) {
            if !m.is_sharp(h.edge()) {
                continue;
            }
            let w = m.to_vertex(h);
            if w == b {
                return true;
            }
            if is_new(w) && seen.insert(w) {
                stack.push(w);
            }
        }
    }
    false
}

/// Edges whose two ends are both in `vs`.
fn edges_between(m: &Mesh, vs: &[VertId]) -> Vec<crate::EdgeId> {
    let mut sel = vec![false; m.vertex_slots()];
    for v in vs {
        sel[v.index()] = true;
    }
    m.edges()
        .filter(|&e| {
            let h = e.halfedge(0);
            sel[m.from_vertex(h).index()] && sel[m.to_vertex(h).index()]
        })
        .collect()
}

/// Rejects an op whose cargo feature is off with `unsupported_op`, before the
/// budget check or anything else looks at it. Every such op also has a
/// `#[cfg(not(feature = ...))]` arm in `dispatch` and in `budget::predict`.
fn check_supported(cmd: &Command) -> Result<(), CommandError> {
    let op = cmd.op_name();
    match unavailable_feature(op) {
        Some(feature) => Err(CommandError::unsupported(op, feature)),
        None => Ok(()),
    }
}

/// Hint for a bevel width outside 0..=`ops::MAX_BEVEL_WIDTH`.
const BEVEL_WIDTH_HINT: &str =
    "widths are in scene units, 0..=1000000; scale the object for a bigger bevel";

fn check_modifier(m: &ModifierEntry) -> Result<(), CommandError> {
    m.kind.validate().map_err(|e| {
        // The accepted range comes from the field's own schema bound; the
        // bound the value breaks when it is a number (count >= 1).
        let value = serde_json::to_value(m)
            .ok()
            .and_then(|v| v.get(e.field).and_then(Value::as_f64));
        let range = schema::modifier_field(crate::modifiers::Modifier::type_name(&m.kind), e.field)
            .and_then(|f| f.range)
            .map(|r| match value {
                Some(x) => r.violated(e.field, x),
                None => r.text(e.field),
            });
        let ty = crate::modifiers::Modifier::type_name(&m.kind);
        CommandError::InvalidArgument {
            field: format!("modifier.{}", e.field),
            reason: e.reason,
            valid_range: range,
            hint: (ty == "bevel" && e.field == "width").then(|| BEVEL_WIDTH_HINT.to_string()),
        }
    })
}

/// `entry` with the keys of `set` changed (`set_modifier`'s `set`). Errors
/// name the offending key as `set.<key>`.
pub(crate) fn merge_modifier(
    entry: &ModifierEntry,
    set: &serde_json::Map<String, Value>,
) -> Result<ModifierEntry, CommandError> {
    let base = serde_json::to_value(entry).map_err(|e| {
        CommandError::invalid_with(
            "set",
            format!("this modifier cannot be changed key by key ({e})"),
            "a built-in modifier",
            "pass the whole definition in modifier instead",
        )
    })?;
    let ty = base.get("type").cloned().unwrap_or(Value::Null);
    if let Some(t) = set.get("type") {
        if *t != ty {
            return Err(CommandError::invalid_with(
                "set.type",
                format!("set changes parameters of the existing {ty} modifier and cannot change its type to {t}"),
                format!("{ty}"),
                "pass the whole new definition in modifier instead, or add_modifier",
            ));
        }
    }
    let merged = |keys: &mut dyn Iterator<Item = (&String, &Value)>| {
        let mut v = base.clone();
        if let Some(o) = v.as_object_mut() {
            for (k, x) in keys {
                o.insert(k.clone(), x.clone());
            }
        }
        ModifierEntry::deserialize(&v)
    };
    match merged(&mut set.iter()) {
        Ok(e) => Ok(e),
        Err(err) => {
            // Name the first key that fails on its own.
            let bad = set
                .iter()
                .find(|kv| merged(&mut std::iter::once(*kv)).is_err());
            let key = bad.map_or("set".to_string(), |(k, _)| format!("set.{k}"));
            // A known key with a bad value: say what that field accepts,
            // from its own schema type and bound (`count >= 1`).
            let field = bad.and_then(|(k, _)| schema::modifier_field(ty.as_str()?, k));
            if let (Some((_, v)), Some(f)) = (bad, field) {
                let (reason, range) = match (f.range, v.as_f64()) {
                    (Some(r), Some(x)) => {
                        let want = r.violated(f.name, x);
                        let whole = if f.ty == "int" {
                            "a whole number with "
                        } else {
                            ""
                        };
                        (format!("must be {whole}{want}, got {v}"), want)
                    }
                    _ => (format!("must be {}, got {v}", f.ty), f.ty.to_string()),
                };
                return Err(CommandError::invalid_with(&key, reason, range, ""));
            }
            Err(CommandError::invalid_with(
                &key,
                err.to_string(),
                format!("the {ty} modifier's keys (meshforge ops set_modifier, or the schema's \"modifier\" types)"),
                "",
            ))
        }
    }
}

/// JSON form of an error: its fields, `code`, and a readable `message`.
pub fn error_json(e: &CommandError) -> Value {
    let mut v = serde_json::to_value(e).unwrap_or_else(|_| json!({}));
    if let Value::Object(map) = &mut v {
        map.insert("message".into(), Value::String(e.to_string()));
    }
    v
}
