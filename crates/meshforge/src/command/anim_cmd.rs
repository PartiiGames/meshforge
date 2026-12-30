//! Shape keys (`shape_key_add`, `shape_key_set`, `shape_key_apply`,
//! `shape_key_remove`, `shape_key_mirror`) and actions (`keyframe`,
//! `sample_action`, `delete_action`).
//!
//! A shape key's offsets live in the object's mesh (vertex layers, see
//! [`crate::shape_keys`]); its settings on the object. Preview, `query` and
//! [`Session::display_mesh`] show the blend (before the modifier stack, as
//! Blender does); `export_glb` writes the keys as morph targets.
//!
//! Actions belong to the session and name what they drive: joints of a
//! skeleton (pose space: a transform in the joint's bind frame on top of
//! its bind, like `pose`), an object's transform (on top of its mesh) and
//! shape-key weights. `sample_action` poses everything an action drives at
//! a time through the same path as `pose`; `export_glb` writes the actions
//! as glTF animations and `import_gltf` reads them back.

use super::types::*;
use super::{Saved, Session, SessionObject};
use crate::anim::{quat_from_euler_xyz_degrees, quat_normalize, Curve, Interpolation, Path, Trs};
use crate::shape_keys::{self, ShapeKey, MAX_SHAPE_KEYS, MAX_SHAPE_KEY_OFFSETS};
use crate::scene_graph::Affine;
use std::collections::BTreeMap;

/// Longest shape-key or action name.
const MAX_NAME: usize = 128;
use crate::anim::{MAX_ACTIONS, MAX_KEYS, MAX_TIME};


/// What a session channel drives, by name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum NamedTarget {
    /// A joint of a skeleton.
    Joint { skeleton: String, joint: String },
    /// An object's transform.
    Object(String),
    /// A shape key's weight.
    ShapeKey { object: String, key: String },
}

impl NamedTarget {
    fn label(&self) -> String {
        match self {
            NamedTarget::Joint { skeleton, joint } => format!("{skeleton}:{joint}"),
            NamedTarget::Object(o) => o.clone(),
            NamedTarget::ShapeKey { object, key } => format!("{object}:{key}"),
        }
    }
}

/// [`Session::plan_join_keys`]: the joined object's keys; per part, the
/// keys it keeps as (its name, the joined name) (every other offset layer
/// of the part is stripped before joining); warnings and keys left out.
#[derive(Default)]
pub(super) struct JoinKeys {
    pub(super) keys: Vec<ShapeKey>,
    pub(super) parts: Vec<Vec<(String, String)>>,
    pub(super) warnings: Vec<String>,
    pub(super) dropped: usize,
}

/// `base.001`, `base.002`, ... : the first that `taken` refuses not, with
/// `base` shortened (at a character boundary) so the result stays within
/// [`MAX_NAME`] bytes.
fn unique_suffixed(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut i = 1u32;
    loop {
        let suffix = format!(".{i:03}");
        let mut cut = MAX_NAME.saturating_sub(suffix.len()).min(base.len());
        while !base.is_char_boundary(cut) {
            cut -= 1;
        }
        let c = format!("{}{suffix}", &base[..cut]);
        if !taken(&c) {
            return c;
        }
        i += 1;
    }
}

/// One animated property of a session action.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NamedChannel {
    pub(crate) target: NamedTarget,
    pub(crate) path: Path,
    pub(crate) curve: Curve,
    /// [`NamedTarget::Object`]: the frame the keys act in, the same for
    /// every channel of one object. The object shows `F K F⁻¹` on top of its
    /// mesh (`K` from the keys). It starts as the object's own
    /// ([`first_key_frame`]) and moves with the object (`set_transform`, its
    /// parent, ...), so its motion does too.
    /// Always one scale for all axes: with that, a glTF node holds `F K`
    /// exactly, between keys as well.
    pub(crate) frame: Affine,
}

/// A named clip in a session.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionAction {
    pub(crate) name: String,
    pub(crate) fps: f32,
    pub(crate) channels: Vec<NamedChannel>,
}

/// The frame the first transform key of `o` acts in: the object's own (the
/// scene's, when it has no transform). An uneven or mirrored one gives only
/// its place and rotation, as a node with keys must keep one scale.
fn first_key_frame(o: &SessionObject) -> Affine {
    let f = o.frame();
    if f.is_even() {
        return f;
    }
    let trs = Trs { scale: [1.0; 3], ..f.decompose().0 };
    Affine { t: f.t, ..Affine::from_trs(&trs) }
}

/// `actions` with the channels on object `from` moved to `to` (its
/// transform and shape keys), or `None` if none drive it.
pub(super) fn rename_targets(
    actions: &[SessionAction],
    from: &str,
    to: &str,
) -> Option<Vec<SessionAction>> {
    rename_where(actions, |t| match t {
        NamedTarget::Object(o) if o == from => Some(NamedTarget::Object(to.into())),
        NamedTarget::ShapeKey { object, key } if object == from => Some(NamedTarget::ShapeKey {
            object: to.into(),
            key: key.clone(),
        }),
        _ => None,
    })
}

/// `actions` with the channels on shape key `from` of `object` moved to
/// `to`, or `None` if none drive it.
fn rename_key_targets(
    actions: &[SessionAction],
    object: &str,
    from: &str,
    to: &str,
) -> Option<Vec<SessionAction>> {
    rename_where(actions, |t| match t {
        NamedTarget::ShapeKey { object: o, key } if o == object && key == from => {
            Some(NamedTarget::ShapeKey {
                object: o.clone(),
                key: to.into(),
            })
        }
        _ => None,
    })
}

fn rename_where(
    actions: &[SessionAction],
    f: impl Fn(&NamedTarget) -> Option<NamedTarget>,
) -> Option<Vec<SessionAction>> {
    let hit = actions
        .iter()
        .any(|a| a.channels.iter().any(|c| f(&c.target).is_some()));
    hit.then(|| {
        let mut out = actions.to_vec();
        for a in &mut out {
            for c in &mut a.channels {
                if let Some(t) = f(&c.target) {
                    c.target = t;
                }
            }
        }
        out
    })
}

impl SessionAction {
    /// Approximate bytes (undo accounting).
    pub(crate) fn approx_bytes(&self) -> usize {
        64 + self
            .channels
            .iter()
            .map(|c| 64 + c.curve.times.len() * 4 + c.curve.values.len() * 4)
            .sum::<usize>()
    }

    pub(super) fn info(&self, all: Vec<String>) -> ActionInfo {
        let mut targets: Vec<String> = self.channels.iter().map(|c| c.target.label()).collect();
        targets.sort();
        targets.dedup();
        ActionInfo {
            name: self.name.clone(),
            fps: self.fps,
            duration: self
                .channels
                .iter()
                .filter_map(|c| c.curve.range())
                .map(|r| r.1)
                .fold(0.0, f32::max),
            channels: self.channels.len(),
            keys: self.channels.iter().map(|c| c.curve.keys()).sum(),
            targets,
            time: None,
            posed: Vec::new(),
            actions: all,
        }
    }
}

impl From<InterpolationArg> for Interpolation {
    fn from(a: InterpolationArg) -> Self {
        match a {
            InterpolationArg::Linear => Interpolation::Linear,
            InterpolationArg::Step => Interpolation::Step,
            InterpolationArg::Cubic => Interpolation::CubicSpline,
        }
    }
}

fn interp_name(i: Interpolation) -> &'static str {
    match i {
        Interpolation::Linear => "linear",
        Interpolation::Step => "step",
        Interpolation::CubicSpline => "cubic",
    }
}

fn check_name(field: &str, name: &str) -> Result<(), CommandError> {
    if name.trim().is_empty() || name.len() > MAX_NAME {
        return Err(CommandError::invalid_with(
            field,
            format!("must be 1..={MAX_NAME} characters, got {}", name.len()),
            format!("a non-empty name of at most {MAX_NAME} characters"),
            "e.g. \"smile\"",
        ));
    }
    Ok(())
}

fn finite(field: &str, v: f32) -> Result<f32, CommandError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(CommandError::invalid(field, "must be a finite number"))
    }
}

/// Slider bounds Blender allows.
const SLIDER_LIMIT: f32 = 10.0;

/// A transform key from `a`: the parts given (`None` for parts left out).
type TrsParts = (Option<[f32; 3]>, Option<[f32; 4]>, Option<[f32; 3]>);

fn trs_parts(field: &str, a: &TrsArg) -> Result<TrsParts, CommandError> {
    if a.rotation.is_some() && a.euler.is_some() {
        return Err(CommandError::invalid_with(
            field,
            "give rotation or euler, not both",
            "rotation: [x, y, z, w] quaternion, or euler: [rx, ry, rz] degrees",
            "",
        ));
    }
    let t = match a.translation {
        Some(t) => Some(super::finite3(&format!("{field}.translation"), t)?),
        None => None,
    };
    let s = match a.scale {
        Some(s) => Some(super::finite3(&format!("{field}.scale"), s)?),
        None => None,
    };
    let r = match (&a.rotation, a.euler) {
        (Some(q), _) => {
            let Ok(q) = <[f32; 4]>::try_from(q.as_slice()) else {
                return Err(CommandError::invalid_with(
                    &format!("{field}.rotation"),
                    format!("has {} numbers", q.len()),
                    "a quaternion [x, y, z, w] of 4 numbers",
                    "or give euler: [rx, ry, rz] degrees",
                ));
            };
            if !q.iter().all(|x| x.is_finite()) {
                return Err(CommandError::invalid(&format!("{field}.rotation"), "must be finite numbers"));
            }
            let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
            if l <= 1e-6 {
                return Err(CommandError::invalid_with(
                    &format!("{field}.rotation"),
                    "has no length",
                    "a quaternion [x, y, z, w] of non-zero length (normalised)",
                    "[0, 0, 0, 1] is no rotation",
                ));
            }
            Some(quat_normalize(q))
        }
        (None, Some(e)) => Some(quat_from_euler_xyz_degrees(super::angles3(
            &format!("{field}.euler"),
            e,
        )?)),
        (None, None) => None,
    };
    Ok((t, r, s))
}

/// Offsets of `o`'s key `name` (cloned), or an error naming the keys.
fn key_index(o: &SessionObject, field: &str, name: &str) -> Result<usize, CommandError> {
    o.shape_keys.iter().position(|k| k.name == name).ok_or_else(|| {
        let names: Vec<&str> = o.shape_keys.iter().map(|k| k.name.as_str()).collect();
        CommandError::invalid_with(
            field,
            format!("'{}' has no shape key '{name}'", o.name),
            if names.is_empty() {
                "a shape key of the object (it has none)".to_string()
            } else {
                format!("one of: {}", names.join(", "))
            },
            format!(
                "add it first: {{\"op\":\"shape_key_add\",\"object\":\"{}\",\"name\":\"{name}\"}}",
                o.name
            ),
        )
    })
}

/// Whether making key `i` relative to `rel` makes a cycle.
fn makes_cycle(keys: &[ShapeKey], i: usize, rel: &str) -> bool {
    let mut cur = Some(rel.to_string());
    let mut steps = 0;
    while let Some(r) = cur {
        if r == keys[i].name {
            return true;
        }
        steps += 1;
        if steps > keys.len() {
            return true;
        }
        cur = keys
            .iter()
            .find(|k| k.name == r)
            .and_then(|k| k.relative_to.clone());
    }
    false
}

impl Session {
    /// `o`'s shape keys as a reply (`None` when it has none).
    pub(super) fn shape_keys_info(&self, o: &SessionObject) -> Option<ShapeKeysInfo> {
        if o.shape_keys.is_empty() {
            return None;
        }
        let m = &o.mesh;
        let keys = o
            .shape_keys
            .iter()
            .map(|k| {
                let (mut max, mut moved) = (0.0f32, 0usize);
                if let Some(d) = shape_keys::offsets(m, &k.name) {
                    for v in m.vertices() {
                        let x = d[v.index()];
                        let l = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
                        max = max.max(l);
                        if l > 1e-6 {
                            moved += 1;
                        }
                    }
                }
                ShapeKeyInfo {
                    name: k.name.clone(),
                    value: k.value,
                    relative_to: k.relative_to.clone(),
                    slider: [k.slider_min, k.slider_max],
                    mute: k.mute,
                    max_offset: max,
                    moved_vertices: moved,
                }
            })
            .collect();
        let blend = shape_keys::blend(m, &o.shape_keys);
        let blend_max_offset = m
            .vertices()
            .map(|v| {
                let (p, q) = (m.positions()[v.index()], blend[v.index()]);
                ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2) + (q[2] - p[2]).powi(2)).sqrt()
            })
            .fold(0.0, f32::max);
        Some(ShapeKeysInfo {
            keys,
            blend_max_offset,
            mirrored: None,
            unmatched: None,
        })
    }

    /// The shape-key budget (from [`super::budget`]'s check, before
    /// dispatch): `shape_key_add` and `shape_key_mirror` store one offset
    /// per vertex slot per key, so vertex slots x keys after the op over
    /// [`MAX_SHAPE_KEY_OFFSETS`] is `budget_exceeded` with `limit_kind`
    /// `"shape_keys"`. `from_object` also reads that object's positions,
    /// counted with them. Unknown names are left to dispatch.
    pub(super) fn check_shape_key_work(&self, cmd: &Command) -> Result<(), CommandError> {
        let (object, field, extra, adds) = match cmd {
            Command::ShapeKeyAdd {
                object, from_object, ..
            } => {
                let extra = from_object
                    .as_deref()
                    .and_then(|n| self.object(n))
                    .map_or(0, |o| o.mesh.vertex_slots() as u64);
                (object, "name", extra, 1u64)
            }
            Command::ShapeKeyMirror {
                object, new_name, ..
            } => (object, "new_name", 0, u64::from(new_name.is_some())),
            Command::Join { objects, .. } => {
                // join keeps only these keys' layers on each part (dropped
                // and stray ones are stripped first), so the joined mesh
                // holds exactly slots x keys offsets.
                let plan = self.plan_join_keys(objects);
                let keys = plan.keys.len() as u64;
                if keys == 0 {
                    return Ok(());
                }
                let slots: u64 = objects
                    .iter()
                    .filter_map(|n| self.object(n))
                    .map(|o| o.mesh.vertex_slots() as u64)
                    .sum();
                let work = slots.saturating_mul(keys);
                if work <= MAX_SHAPE_KEY_OFFSETS {
                    return Ok(());
                }
                return Err(CommandError::BudgetExceeded {
                    op: cmd.op_name().into(),
                    estimated_faces: work,
                    limit: MAX_SHAPE_KEY_OFFSETS,
                    limit_kind: Some("shape_keys".into()),
                    field: Some("objects".into()),
                    hint: format!(
                        "the joined object would hold {slots} vertices x {keys} shape keys, more offsets than one object holds; remove or apply keys on the parts first (shape_key_remove, shape_key_apply)"
                    ),
                });
            }
            _ => return Ok(()),
        };
        let Some(o) = self.object(object) else {
            return Ok(());
        };
        let slots = o.mesh.vertex_slots() as u64;
        let keys = o.shape_keys.len() as u64 + adds;
        // A mirror also builds a partner map (about one more key's worth).
        let mirror = u64::from(matches!(cmd, Command::ShapeKeyMirror { .. }));
        let work = slots
            .saturating_mul(keys + mirror)
            .saturating_add(extra);
        if work <= MAX_SHAPE_KEY_OFFSETS {
            return Ok(());
        }
        Err(CommandError::BudgetExceeded {
            op: cmd.op_name().into(),
            estimated_faces: work,
            limit: MAX_SHAPE_KEY_OFFSETS,
            limit_kind: Some("shape_keys".into()),
            field: Some(field.into()),
            hint: format!(
                "{slots} vertices x {keys} shape keys is more offsets than one object holds; remove keys you no longer need (shape_key_remove, shape_key_apply) or decimate the mesh"
            ),
        })
    }

    /// How `join` merges the shape keys of `objects`: by name, in part
    /// order. A key whose settings (value, relative key, mute, slider)
    /// differ from the same-named key of an earlier part, or whose relative
    /// key was renamed, is renamed (`smile.001`) in its part, so no part
    /// changes shape; past [`MAX_SHAPE_KEYS`] keys are left out. Unknown
    /// names are skipped. Linear in the keys (name maps, one pass per part
    /// in relative-key order).
    pub(super) fn plan_join_keys(&self, objects: &[String]) -> JoinKeys {
        use crate::hash::{FxHashMap, FxHashSet};
        let mut plan = JoinKeys::default();
        // Final name -> index into plan.keys.
        let mut merged: FxHashMap<String, usize> = FxHashMap::default();
        for n in objects {
            let Some(o) = self.object(n) else {
                plan.parts.push(Vec::new());
                continue;
            };
            let keys = &o.shape_keys;
            let own: FxHashMap<&str, usize> =
                keys.iter().enumerate().map(|(i, k)| (k.name.as_str(), i)).collect();
            // Final name per key of this part, decided in relative-key
            // order (a key after its relative key; references are acyclic).
            let mut fin: Vec<Option<String>> = vec![None; keys.len()];
            let mut on_stack = vec![false; keys.len()];
            let mut taken: FxHashSet<String> = FxHashSet::default();
            for start in 0..keys.len() {
                let mut stack = vec![start];
                on_stack[start] = true;
                while let Some(&i) = stack.last() {
                    if fin[i].is_some() {
                        on_stack[i] = false;
                        stack.pop();
                        continue;
                    }
                    let rel_idx = keys[i]
                        .relative_to
                        .as_deref()
                        .and_then(|r| own.get(r).copied())
                        .filter(|&j| j != i);
                    if let Some(j) = rel_idx {
                        if fin[j].is_none() && !on_stack[j] {
                            on_stack[j] = true;
                            stack.push(j);
                            continue;
                        }
                    }
                    let k = &keys[i];
                    let rel = match rel_idx {
                        Some(j) => fin[j].clone().or_else(|| k.relative_to.clone()),
                        None => k.relative_to.clone(),
                    };
                    let same = merged.get(&k.name).is_none_or(|&m| {
                        let x = &plan.keys[m];
                        x.value == k.value
                            && x.mute == k.mute
                            && x.slider_min == k.slider_min
                            && x.slider_max == k.slider_max
                            && x.relative_to == rel
                    });
                    let name = if same {
                        k.name.clone()
                    } else {
                        let new = unique_suffixed(&k.name, |c| {
                            merged.contains_key(c) || own.contains_key(c) || taken.contains(c)
                        });
                        plan.warnings.push(format!(
                            "join: shape key '{}' of '{n}' differs from the same-named key of an earlier part (value, relative_to, mute or slider, or its relative key was renamed), so it was kept as '{new}' and no part changes shape",
                            k.name
                        ));
                        new
                    };
                    taken.insert(name.clone());
                    fin[i] = Some(name);
                    on_stack[i] = false;
                    stack.pop();
                }
            }
            let mut kept = Vec::new();
            for (i, k) in keys.iter().enumerate() {
                let name = fin[i].clone().expect("every key decided");
                if merged.contains_key(&name) {
                    // Same name and settings: shared.
                    kept.push((k.name.clone(), name));
                    continue;
                }
                if plan.keys.len() >= MAX_SHAPE_KEYS {
                    plan.dropped += 1;
                    continue;
                }
                let mut nk = k.clone();
                nk.relative_to = match k.relative_to.as_deref().and_then(|r| own.get(r)) {
                    Some(&j) => fin[j].clone(),
                    None => k.relative_to.clone(),
                };
                nk.name = name.clone();
                merged.insert(name.clone(), plan.keys.len());
                plan.keys.push(nk);
                kept.push((k.name.clone(), name));
            }
            plan.parts.push(kept);
        }
        plan
    }

    /// The object a shape-key command acts on (not a hair object).
    fn shape_key_object(&self, object: &str) -> Result<usize, CommandError> {
        let i = self.require(object)?;
        if self.objects[i].hair.is_some() {
            return Err(CommandError::invalid_with(
                "object",
                format!("'{object}' is a hair object: shape keys need a mesh"),
                "a mesh object",
                "",
            ));
        }
        Ok(i)
    }

    fn shape_key_result(&self, op: &str, i: usize) -> CommandResult {
        let mut res = self.base_result(op, i);
        res.changed_objects = vec![self.objects[i].name.clone()];
        res.shape_keys = Some(self.shape_keys_info(&self.objects[i]).unwrap_or_default());
        res
    }

    fn check_slider(min: f32, max: f32) -> Result<(), CommandError> {
        for (f, v) in [("slider_min", min), ("slider_max", max)] {
            if !v.is_finite() || v.abs() > SLIDER_LIMIT {
                return Err(CommandError::invalid_with(
                    f,
                    format!("must be within ±{SLIDER_LIMIT}, got {v}"),
                    format!("-{SLIDER_LIMIT}..={SLIDER_LIMIT}"),
                    "",
                ));
            }
        }
        if min > max {
            return Err(CommandError::invalid_with(
                "slider_min",
                format!("{min} is above slider_max {max}"),
                "slider_min <= slider_max",
                "",
            ));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn shape_key_add(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        name: String,
        from: Option<ShapeKeySource>,
        from_object: Option<String>,
        value: Option<f32>,
        relative_to: Option<String>,
        slider_min: Option<f32>,
        slider_max: Option<f32>,
    ) -> Result<CommandResult, CommandError> {
        let i = self.shape_key_object(&object)?;
        check_name("name", &name)?;
        let o = &self.objects[i];
        if o.shape_keys.iter().any(|k| k.name == name) {
            return Err(CommandError::invalid_with(
                "name",
                format!("'{object}' already has a shape key '{name}'"),
                "a new key name",
                "shape_key_set changes an existing key; shape_key_remove drops it",
            ));
        }
        if o.shape_keys.len() >= MAX_SHAPE_KEYS {
            return Err(CommandError::invalid_with(
                "name",
                format!("'{object}' has {MAX_SHAPE_KEYS} shape keys, the most allowed"),
                format!("at most {MAX_SHAPE_KEYS} keys per object"),
                "remove or apply keys first",
            ));
        }
        if from.is_some() && from_object.is_some() {
            return Err(CommandError::invalid_with(
                "from_object",
                "give from or from_object, not both",
                "one of from, from_object",
                "",
            ));
        }
        let mut key = ShapeKey::new(&name);
        key.slider_min = finite("slider_min", slider_min.unwrap_or(0.0))?;
        key.slider_max = finite("slider_max", slider_max.unwrap_or(1.0))?;
        Self::check_slider(key.slider_min, key.slider_max)?;
        let mut warnings = Vec::new();
        if let Some(v) = value {
            let v = finite("value", v)?;
            key.value = shape_keys::clamp_value(&key, v);
            if key.value != v {
                warnings.push(format!(
                    "value {v} is outside the slider range {}..={}: set to {}",
                    key.slider_min, key.slider_max, key.value
                ));
            }
        }
        if let Some(r) = relative_to.filter(|r| !r.is_empty()) {
            key_index(o, "relative_to", &r)?;
            key.relative_to = Some(r);
        }
        let m = &o.mesh;
        let offsets: Vec<[f32; 3]> = match (&from_object, from) {
            (Some(src), _) => {
                let j = self.require(src)?;
                let sm = &self.objects[j].mesh;
                let same = sm.vertex_slots() == m.vertex_slots()
                    && sm.num_vertices() == m.num_vertices()
                    && m.vertices().all(|v| sm.is_vertex_alive(v));
                if self.objects[j].hair.is_some() || !same {
                    return Err(CommandError::invalid_with(
                        "from_object",
                        format!(
                            "'{src}' has {} vertices ({} slots), '{object}' {} ({} slots): a key needs the same vertices",
                            sm.num_vertices(),
                            sm.vertex_slots(),
                            m.num_vertices(),
                            m.vertex_slots()
                        ),
                        "an object with the same vertex count and order",
                        format!(
                            "duplicate '{object}', move its vertices (transform, displace, ...) without adding or deleting any, then add the key from the copy"
                        ),
                    ));
                }
                let all = shape_keys::offsets_to(m, sm.positions());
                let mut d = vec![[0.0; 3]; m.vertex_slots()];
                for v in m.vertices() {
                    d[v.index()] = all[v.index()];
                }
                d
            }
            (None, Some(ShapeKeySource::Mix)) => {
                let b = shape_keys::blend(m, &o.shape_keys);
                shape_keys::offsets_to(m, &b)
            }
            (None, _) => vec![[0.0; 3]; m.vertex_slots()],
        };
        self.save_object(tx, &object);
        let ob = self.obj_mut(i);
        let ok = shape_keys::set_offsets(&mut ob.mesh, &name, offsets);
        debug_assert!(ok);
        ob.shape_keys.push(key);
        let mut res = self.shape_key_result(op, i);
        res.warnings = warnings;
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn shape_key_set(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        name: String,
        value: Option<f32>,
        relative_to: Option<String>,
        slider_min: Option<f32>,
        slider_max: Option<f32>,
        mute: Option<bool>,
        rename: Option<String>,
    ) -> Result<CommandResult, CommandError> {
        let i = self.shape_key_object(&object)?;
        let o = &self.objects[i];
        let k = key_index(o, "name", &name)?;
        if value.is_none()
            && relative_to.is_none()
            && slider_min.is_none()
            && slider_max.is_none()
            && mute.is_none()
            && rename.is_none()
        {
            return Err(CommandError::invalid_with(
                "value",
                "nothing to change",
                "one of value, relative_to, slider_min, slider_max, mute, rename",
                format!("e.g. {{\"op\":\"shape_key_set\",\"object\":\"{object}\",\"name\":\"{name}\",\"value\":1}}"),
            ));
        }
        let mut keys = o.shape_keys.clone();
        let mut key = keys[k].clone();
        if let Some(v) = slider_min {
            key.slider_min = finite("slider_min", v)?;
        }
        if let Some(v) = slider_max {
            key.slider_max = finite("slider_max", v)?;
        }
        Self::check_slider(key.slider_min, key.slider_max)?;
        let mut warnings = Vec::new();
        if let Some(v) = value {
            let v = finite("value", v)?;
            key.value = shape_keys::clamp_value(&key, v);
            if key.value != v {
                warnings.push(format!(
                    "value {v} is outside the slider range {}..={}: set to {} (widen it with slider_min / slider_max)",
                    key.slider_min, key.slider_max, key.value
                ));
            }
        } else {
            key.value = shape_keys::clamp_value(&key, key.value);
        }
        if let Some(m) = mute {
            key.mute = m;
        }
        if let Some(r) = &relative_to {
            if r.is_empty() {
                key.relative_to = None;
            } else {
                key_index(o, "relative_to", r)?;
                if makes_cycle(&keys, k, r) {
                    return Err(CommandError::invalid_with(
                        "relative_to",
                        format!("'{name}' relative to '{r}' makes a cycle"),
                        "a key that is not (through its own relative keys) relative to this one",
                        "\"\" makes it relative to the basis",
                    ));
                }
                key.relative_to = Some(r.clone());
            }
        }
        let renamed = match &rename {
            Some(n) if *n != name => {
                check_name("rename", n)?;
                if keys.iter().any(|x| x.name == *n) {
                    return Err(CommandError::invalid_with(
                        "rename",
                        format!("'{object}' already has a shape key '{n}'"),
                        "a new key name",
                        "",
                    ));
                }
                key.name = n.clone();
                for x in keys.iter_mut() {
                    if x.relative_to.as_deref() == Some(name.as_str()) {
                        x.relative_to = Some(n.clone());
                    }
                }
                true
            }
            _ => false,
        };
        keys[k] = key;
        if renamed {
            // The offsets layer is renamed too: the mesh changes.
            self.save_object(tx, &object);
            let new = rename.as_deref().expect("renamed");
            let actions = rename_key_targets(&self.actions, &object, &name, new);
            let ob = self.obj_mut(i);
            if !shape_keys::rename_offsets(&mut ob.mesh, &name, new) {
                // No layer (an edit dropped it): an empty key under the new name.
                let n = ob.mesh.vertex_slots();
                shape_keys::set_offsets(&mut ob.mesh, new, vec![[0.0; 3]; n]);
            }
            ob.shape_keys = keys;
            if let Some(a) = actions {
                tx.push(Saved::Actions(std::mem::replace(&mut self.actions, a)));
            }
        } else {
            tx.push(Saved::ShapeKeys {
                name: object.clone(),
                keys: self.objects[i].shape_keys.clone(),
            });
            self.obj_mut(i).shape_keys = keys;
        }
        let mut res = self.shape_key_result(op, i);
        res.warnings = warnings;
        Ok(res)
    }

    #[inline(never)]
    pub(super) fn shape_key_apply(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        name: Option<String>,
    ) -> Result<CommandResult, CommandError> {
        let i = self.shape_key_object(&object)?;
        let o = &self.objects[i];
        if o.shape_keys.is_empty() {
            return Err(CommandError::invalid_with(
                "object",
                format!("'{object}' has no shape keys"),
                "an object with shape keys",
                "",
            ));
        }
        match name {
            None => {
                let b = shape_keys::blend(&o.mesh, &o.shape_keys);
                let names: Vec<String> = o.shape_keys.iter().map(|k| k.name.clone()).collect();
                self.save_object(tx, &object);
                let ob = self.obj_mut(i);
                ob.mesh.positions_mut().copy_from_slice(&b);
                for n in &names {
                    shape_keys::remove_offsets(&mut ob.mesh, n);
                }
                ob.shape_keys.clear();
                super::strip_normals(&mut ob.mesh);
            }
            Some(n) => {
                let k = key_index(o, "name", &n)?;
                let Some(eff) = shape_keys::effective_offsets(&o.mesh, &o.shape_keys, k) else {
                    return Err(CommandError::invalid_with(
                        "name",
                        format!("shape key '{n}' lost its offsets (an edit that rebuilt the mesh dropped them)"),
                        "a key with offsets",
                        "remove it and add it again",
                    ));
                };
                let rel = o.shape_keys[k].relative_to.clone();
                self.save_object(tx, &object);
                let ob = self.obj_mut(i);
                for (p, d) in ob.mesh.positions_mut().iter_mut().zip(&eff) {
                    *p = [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
                }
                shape_keys::remove_offsets(&mut ob.mesh, &n);
                ob.shape_keys.remove(k);
                for x in ob.shape_keys.iter_mut() {
                    if x.relative_to.as_deref() == Some(n.as_str()) {
                        x.relative_to = rel.clone();
                    }
                }
                super::strip_normals(&mut ob.mesh);
            }
        }
        let mut res = self.shape_key_result(op, i);
        res.moved_vertices = Some(self.objects[i].mesh.num_vertices());
        Ok(res)
    }

    #[inline(never)]
    pub(super) fn shape_key_remove(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        name: Option<String>,
        all: bool,
    ) -> Result<CommandResult, CommandError> {
        let i = self.shape_key_object(&object)?;
        let o = &self.objects[i];
        let names: Vec<String> = match (name, all) {
            (Some(_), true) => {
                return Err(CommandError::invalid_with(
                    "all",
                    "give name or all, not both",
                    "name, or all: true",
                    "",
                ))
            }
            (None, false) => {
                return Err(CommandError::invalid_with(
                    "name",
                    "names no key",
                    "name, or all: true",
                    format!("e.g. {{\"op\":\"shape_key_remove\",\"object\":\"{object}\",\"all\":true}}"),
                ))
            }
            (Some(n), false) => {
                key_index(o, "name", &n)?;
                vec![n]
            }
            (None, true) => o.shape_keys.iter().map(|k| k.name.clone()).collect(),
        };
        self.save_object(tx, &object);
        let ob = self.obj_mut(i);
        for n in &names {
            shape_keys::remove_offsets(&mut ob.mesh, n);
            let rel = ob
                .shape_keys
                .iter()
                .find(|k| k.name == *n)
                .and_then(|k| k.relative_to.clone());
            ob.shape_keys.retain(|k| k.name != *n);
            for x in ob.shape_keys.iter_mut() {
                if x.relative_to.as_deref() == Some(n.as_str()) {
                    x.relative_to = rel.clone();
                }
            }
        }
        Ok(self.shape_key_result(op, i))
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn shape_key_mirror(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        name: String,
        axis: Option<Axis>,
        tolerance: Option<f32>,
        new_name: Option<String>,
    ) -> Result<CommandResult, CommandError> {
        let i = self.shape_key_object(&object)?;
        let o = &self.objects[i];
        let k = key_index(o, "name", &name)?;
        let tol = tolerance.unwrap_or(1e-4);
        if !(tol.is_finite() && tol > 0.0 && tol <= 1.0) {
            return Err(CommandError::invalid_with(
                "tolerance",
                format!("must be > 0 and <= 1, got {tol}"),
                "0 < tolerance <= 1",
                "about a thousandth of the object's size; 1e-4 for a model built symmetric",
            ));
        }
        if let Some(n) = &new_name {
            check_name("new_name", n)?;
            if o.shape_keys.iter().any(|x| x.name == *n) {
                return Err(CommandError::invalid_with(
                    "new_name",
                    format!("'{object}' already has a shape key '{n}'"),
                    "a new key name (or leave new_name out to mirror in place)",
                    "",
                ));
            }
            if o.shape_keys.len() >= MAX_SHAPE_KEYS {
                return Err(CommandError::invalid(
                    "new_name",
                    format!("'{object}' has {MAX_SHAPE_KEYS} shape keys, the most allowed"),
                ));
            }
        }
        let axis = match axis.unwrap_or(Axis::X) {
            Axis::X => 0,
            Axis::Y => 1,
            Axis::Z => 2,
        };
        let d = shape_keys::offsets(&o.mesh, &name)
            .map(|d| d.to_vec())
            .unwrap_or_else(|| vec![[0.0; 3]; o.mesh.vertex_slots()]);
        let (map, unmatched) = shape_keys::mirror_map(&o.mesh, axis, tol);
        let mirrored = o.mesh.num_vertices() - unmatched;
        let md = shape_keys::mirror_offsets(&d, &map, axis);
        let mut settings = o.shape_keys[k].clone();
        self.save_object(tx, &object);
        let ob = self.obj_mut(i);
        match &new_name {
            Some(n) => {
                shape_keys::set_offsets(&mut ob.mesh, n, md);
                settings.name = n.clone();
                settings.value = 0.0;
                ob.shape_keys.push(settings);
            }
            None => {
                shape_keys::set_offsets(&mut ob.mesh, &name, md);
            }
        }
        let mut res = self.shape_key_result(op, i);
        if let Some(s) = &mut res.shape_keys {
            s.mirrored = Some(mirrored);
            s.unmatched = Some(unmatched);
        }
        if unmatched > 0 {
            res.warnings.push(format!(
                "{unmatched} vertices have no mirror partner within {tol} (they keep their own offset); the basis is not symmetric there, or raise tolerance"
            ));
        }
        Ok(res)
    }

    // ----- actions ------------------------------------------------------

    fn action_index(&self, name: &str) -> Result<usize, CommandError> {
        self.action_index_in("action", name)
    }

    /// The action called `name`, or an error on `field`.
    pub(super) fn action_index_in(&self, field: &str, name: &str) -> Result<usize, CommandError> {
        self.actions.iter().position(|a| a.name == name).ok_or_else(|| {
            let names = self.action_names();
            CommandError::invalid_with(
                field,
                format!("no action named '{name}'"),
                if names.is_empty() {
                    "an action in the session (there are none)".to_string()
                } else {
                    format!("one of: {}", names.join(", "))
                },
                "keyframe creates an action on first use",
            )
        })
    }

    /// Names of the session's actions.
    pub fn action_names(&self) -> Vec<String> {
        self.actions.iter().map(|a| a.name.clone()).collect()
    }

    fn time_of(
        time: Option<f32>,
        frame: Option<f32>,
        fps: f32,
        required: bool,
    ) -> Result<f32, CommandError> {
        let t = match (time, frame) {
            (Some(_), Some(_)) => {
                return Err(CommandError::invalid_with(
                    "frame",
                    "give time or frame, not both",
                    "time (seconds) or frame",
                    "",
                ))
            }
            (Some(t), None) => finite("time", t)?,
            (None, Some(f)) => finite("frame", f)? / fps,
            (None, None) if required => {
                return Err(CommandError::invalid_with(
                    "time",
                    "names no time",
                    "time (seconds) or frame",
                    "e.g. \"frame\":12 (at 24 fps: 0.5 s)",
                ))
            }
            (None, None) => 0.0,
        };
        if !(0.0..=MAX_TIME).contains(&t) {
            return Err(CommandError::invalid_with(
                if frame.is_some() { "frame" } else { "time" },
                format!("time {t} s is outside 0..={MAX_TIME}"),
                format!("0..={MAX_TIME} seconds"),
                "glTF animations start at time 0 or later",
            ));
        }
        Ok(t)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn keyframe(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        action: String,
        object: Option<String>,
        skeleton: Option<String>,
        time: Option<f32>,
        frame: Option<f32>,
        fps: Option<f32>,
        interpolation: Option<InterpolationArg>,
        joints: Option<BTreeMap<String, TrsArg>>,
        shape_keys_in: Option<BTreeMap<String, f32>>,
        transform: Option<TrsArg>,
        remove: bool,
    ) -> Result<CommandResult, CommandError> {
        check_name("action", &action)?;
        let existing = self.actions.iter().position(|a| a.name == action);
        if let Some(f) = fps {
            if !(f.is_finite() && f > 0.0 && f <= 1000.0) {
                return Err(CommandError::invalid_with(
                    "fps",
                    format!("must be > 0 and <= 1000, got {f}"),
                    "0 < fps <= 1000",
                    "24, 25, 30 or 60",
                ));
            }
            if let Some(a) = existing.map(|i| &self.actions[i]) {
                if a.fps != f {
                    return Err(CommandError::invalid_with(
                        "fps",
                        format!("action '{action}' runs at {} fps", a.fps),
                        format!("{} (or leave fps out)", a.fps),
                        "fps is set when the action is made; give time in seconds to key between frames",
                    ));
                }
            }
        }
        if existing.is_none() && remove {
            return Err(self.action_index(&action).unwrap_err());
        }
        if existing.is_none() && self.actions.len() >= MAX_ACTIONS {
            return Err(CommandError::invalid(
                "action",
                format!("the session has {MAX_ACTIONS} actions, the most allowed"),
            ));
        }
        let rate = existing.map(|i| self.actions[i].fps).or(fps).unwrap_or(24.0);
        let t = Self::time_of(time, frame, rate, true)?;
        if joints.is_none() && shape_keys_in.is_none() && transform.is_none() {
            return Err(CommandError::invalid_with(
                "joints",
                "names nothing to key",
                "joints, shape_keys or transform",
                "e.g. \"joints\":{\"knee\":{\"euler\":[60,0,0]}}, \"shape_keys\":{\"smile\":1} or \"transform\":{\"translation\":[0,1,0]}",
            ));
        }
        // Resolve targets.
        let obj_idx = match &object {
            Some(o) => Some(self.require(o)?),
            None => None,
        };
        let mut keys: Vec<(NamedTarget, Path, Vec<f32>)> = Vec::new();
        if let Some(js) = &joints {
            let skel_name = match (&skeleton, obj_idx) {
                (Some(s), _) => s.clone(),
                (None, Some(i)) => self.objects[i].skeleton.clone().ok_or_else(|| {
                    CommandError::invalid_with(
                        "joints",
                        format!("'{}' is not bound to a skeleton", self.objects[i].name),
                        "an object bound to a skeleton, or skeleton",
                        "weight it first (auto_weights), or give \"skeleton\"",
                    )
                })?,
                (None, None) => {
                    return Err(CommandError::invalid_with(
                        "skeleton",
                        "joints need a skeleton",
                        "skeleton, or an object bound to one",
                        "e.g. \"skeleton\":\"rig\"",
                    ))
                }
            };
            let Some(skel) = self.skeleton(&skel_name) else {
                return Err(CommandError::invalid_with(
                    "skeleton",
                    format!(
                        "no skeleton named '{skel_name}'; skeletons: {}",
                        self.skeleton_list().join(", ")
                    ),
                    "a skeleton in the session",
                    "{\"op\":\"query\"} lists skeletons",
                ));
            };
            if js.is_empty() {
                return Err(CommandError::invalid("joints", "names no joint"));
            }
            for (j, a) in js {
                if skel.find(j).is_none() {
                    return Err(super::pose_cmd::unknown_joint_in("joints", j, &skel_name, skel));
                }
                let (tr, ro, sc) = trs_parts(&format!("joints.{j}"), a)?;
                let target = NamedTarget::Joint {
                    skeleton: skel_name.clone(),
                    joint: j.clone(),
                };
                let all = remove && tr.is_none() && ro.is_none() && sc.is_none();
                if let Some(v) = tr {
                    keys.push((target.clone(), Path::Translation, v.to_vec()));
                }
                if let Some(v) = ro {
                    keys.push((target.clone(), Path::Rotation, v.to_vec()));
                }
                if let Some(v) = sc {
                    keys.push((target.clone(), Path::Scale, v.to_vec()));
                }
                if all {
                    keys.push((target.clone(), Path::Translation, Vec::new()));
                    keys.push((target.clone(), Path::Rotation, Vec::new()));
                    keys.push((target, Path::Scale, Vec::new()));
                } else if tr.is_none() && ro.is_none() && sc.is_none() {
                    return Err(CommandError::invalid_with(
                        &format!("joints.{j}"),
                        "keys nothing",
                        "translation, rotation or euler, scale",
                        "e.g. {\"euler\":[0,0,30]}",
                    ));
                }
            }
        }
        if shape_keys_in.is_some() || transform.is_some() {
            let Some(i) = obj_idx else {
                return Err(CommandError::invalid_with(
                    "object",
                    "shape_keys and transform need an object",
                    "object",
                    "",
                ));
            };
            let o = &self.objects[i];
            if let Some(sk) = &shape_keys_in {
                if sk.is_empty() {
                    return Err(CommandError::invalid("shape_keys", "names no shape key"));
                }
                for (k, v) in sk {
                    key_index(o, "shape_keys", k)?;
                    let v = finite(&format!("shape_keys.{k}"), *v)?;
                    keys.push((
                        NamedTarget::ShapeKey {
                            object: o.name.clone(),
                            key: k.clone(),
                        },
                        Path::Weight,
                        vec![v],
                    ));
                }
            }
            if let Some(a) = &transform {
                let (tr, ro, sc) = trs_parts("transform", a)?;
                let target = NamedTarget::Object(o.name.clone());
                let none = tr.is_none() && ro.is_none() && sc.is_none();
                if none && !remove {
                    return Err(CommandError::invalid_with(
                        "transform",
                        "keys nothing",
                        "translation, rotation or euler, scale",
                        "",
                    ));
                }
                for (p, v) in [
                    (Path::Translation, tr.map(|x| x.to_vec())),
                    (Path::Rotation, ro.map(|x| x.to_vec())),
                    (Path::Scale, sc.map(|x| x.to_vec())),
                ] {
                    match v {
                        Some(v) => keys.push((target.clone(), p, v)),
                        None if none => keys.push((target.clone(), p, Vec::new())),
                        None => {}
                    }
                }
            }
        }
        // Keys join the object's others, in the frame those moved to.
        let frames = self.key_frames();
        let mut warnings = Vec::new();
        if let Some((o, f)) = keys.iter().find_map(|(t, ..)| match t {
            NamedTarget::Object(o) if !remove => Some((o, frames.get(t)?)),
            _ => None,
        }) {
            // Elsewhere than a first key would.
            let own = self.object(o).map(first_key_frame).unwrap_or_default();
            let near = |a: f64, b: f64| (a - b).abs() <= 1e-5 * (1.0 + a.abs());
            let pairs = |a: &Affine| a.m.into_iter().flatten().chain(a.t).collect::<Vec<f64>>();
            if !pairs(f).iter().zip(pairs(&own)).all(|(a, b)| near(*a, b)) {
                warnings.push(format!(
                    "'{o}' was moved with its transform keys: they act about [{}, {}, {}], with the axes and scale they moved to, not in the frame a first key would take",
                    f.t[0] as f32, f.t[1] as f32, f.t[2] as f32
                ));
            }
        }
        let interp: Option<Interpolation> = interpolation.map(Into::into);
        let mut actions = self.actions.clone();
        let ai = match existing {
            Some(i) => i,
            None => {
                actions.push(SessionAction {
                    name: action.clone(),
                    fps: rate,
                    channels: Vec::new(),
                });
                actions.len() - 1
            }
        };
        let a = &mut actions[ai];
        let mut removed = 0usize;
        for (target, path, v) in keys {
            let frame = frames.get(&target).copied().unwrap_or_else(|| match &target {
                NamedTarget::Object(o) => self.object(o).map(first_key_frame).unwrap_or_default(),
                _ => Affine::IDENTITY,
            });
            let ci = a
                .channels
                .iter()
                .position(|c| c.target == target && c.path == path);
            if remove {
                if let Some(ci) = ci {
                    if a.channels[ci].curve.remove_key(t) {
                        removed += 1;
                        if path == Path::Rotation {
                            a.channels[ci].curve.make_quat_continuous();
                        }
                    }
                    if a.channels[ci].curve.keys() == 0 {
                        a.channels.remove(ci);
                    }
                }
                continue;
            }
            let ci = match ci {
                Some(ci) => {
                    let have = a.channels[ci].curve.interpolation;
                    if let Some(want) = interp.filter(|w| *w != have) {
                        return Err(CommandError::invalid_with(
                            "interpolation",
                            format!(
                                "{} {:?} is keyed {} in action '{action}', not {}",
                                target.label(),
                                path,
                                interp_name(have),
                                interp_name(want)
                            ),
                            interp_name(have),
                            "a channel has one interpolation; leave interpolation out to add keys to it",
                        ));
                    }
                    ci
                }
                None => {
                    a.channels.push(NamedChannel {
                        target,
                        path,
                        curve: Curve::new(interp.unwrap_or_default(), path.width()),
                        frame,
                    });
                    a.channels.len() - 1
                }
            };
            let c = &mut a.channels[ci].curve;
            if c.keys() >= MAX_KEYS {
                return Err(CommandError::invalid(
                    "time",
                    format!("a channel holds at most {MAX_KEYS} keys"),
                ));
            }
            c.set_key(t, &v);
            if path == Path::Rotation {
                // Every key in the hemisphere of the one before it (over
                // the whole curve: a key set before others can flip them),
                // so no segment takes the long way round.
                c.make_quat_continuous();
            }
        }
        if remove && removed == 0 {
            return Err(CommandError::invalid_with(
                "time",
                format!("no key of those channels at {t} s in action '{action}'"),
                "the exact time (or frame) of a key",
                "",
            ));
        }
        tx.push(Saved::Actions(std::mem::replace(&mut self.actions, actions)));
        let info = self.actions[ai].info(self.action_names());
        Ok(CommandResult {
            op: op.into(),
            object,
            action: Some(info),
            warnings,
            ..Default::default()
        })
    }

    pub(super) fn delete_action(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        action: String,
    ) -> Result<CommandResult, CommandError> {
        let i = self.action_index(&action)?;
        let mut actions = self.actions.clone();
        actions.remove(i);
        tx.push(Saved::Actions(std::mem::replace(&mut self.actions, actions)));
        Ok(CommandResult {
            op: op.into(),
            action: Some(ActionInfo {
                name: action,
                actions: self.action_names(),
                ..Default::default()
            }),
            ..Default::default()
        })
    }

    /// The frame of every keyed object's transform keys
    /// ([`NamedChannel::frame`]).
    fn key_frames(&self) -> BTreeMap<NamedTarget, Affine> {
        self.actions
            .iter()
            .flat_map(|a| &a.channels)
            .filter(|c| matches!(c.target, NamedTarget::Object(_)))
            .map(|c| (c.target.clone(), c.frame))
            .collect()
    }

    /// Removes the transform and shape-key channels of the objects a command
    /// deleted, so that a new object of the same name does not get them.
    /// `remade`: an object replaced by a new one of its name. Undo brings the
    /// keys back with the object.
    pub(super) fn drop_keys(&mut self, tx: &mut Vec<Saved>, r: &mut CommandResult, remade: Option<String>) {
        // (0.6.0 kept them, for a new object of that name.)
        if self.actions.is_empty() || self.as_060() {
            return;
        }
        let gone: std::collections::BTreeSet<String> = tx
            .iter()
            .filter_map(|s| match s {
                Saved::Object { name, state: Some(_), .. } if self.find(name).is_none() => Some(name.clone()),
                _ => None,
            })
            .chain(remade)
            .collect();
        let of_gone = |c: &NamedChannel| match &c.target {
            NamedTarget::Object(o) | NamedTarget::ShapeKey { object: o, .. } => gone.contains(o),
            NamedTarget::Joint { .. } => false,
        };
        let n = self.actions.iter().flat_map(|a| &a.channels).filter(|c| of_gone(c)).count();
        if n == 0 {
            return;
        }
        let mut actions = self.actions.clone();
        for a in &mut actions {
            a.channels.retain(|c| !of_gone(c));
        }
        tx.push(Saved::Actions(std::mem::replace(&mut self.actions, actions)));
        let names: Vec<String> = gone.into_iter().collect();
        r.warnings.push(format!(
            "the transform and shape-key keys of {} ({n} channel(s)) were removed with the object; undo brings them back",
            super::scene_cmd::quoted(&names)
        ));
    }

    /// Moves the transform keys (and the sampled transform) of moved objects
    /// with them. Refused when the move is uneven and the keys turn or scale
    /// the object: no keys of a rotation and a scale give that motion.
    pub(super) fn move_keys(&mut self, tx: &mut Vec<Saved>, moved: &[(usize, Affine)]) -> Result<(), CommandError> {
        if self.as_060() {
            // 0.6.0 left the keys where they were, whatever the move.
            return Ok(());
        }
        // An object moved twice (itself, then with its parent) adds up.
        let mut by: BTreeMap<usize, Affine> = BTreeMap::new();
        for (i, a) in moved {
            by.entry(*i).and_modify(|x| *x = a.mul(x)).or_insert(*a);
        }
        // Per object with keys: an action that does more than move it.
        let mut keyed: BTreeMap<String, Option<String>> = BTreeMap::new();
        if self.actions.iter().any(|a| a.channels.iter().any(|c| matches!(c.target, NamedTarget::Object(_)))) {
            let names: std::collections::HashSet<&str> =
                by.keys().map(|&i| self.objects[i].name.as_str()).collect();
            for a in &self.actions {
                for c in &a.channels {
                    let NamedTarget::Object(o) = &c.target else { continue };
                    if names.contains(o.as_str()) {
                        let k = keyed.entry(o.clone()).or_insert(None);
                        if c.path != Path::Translation {
                            k.get_or_insert_with(|| a.name.clone());
                        }
                    }
                }
            }
        }
        // An uneven move of keys that only move the object: the frame's
        // origin comes along, its axes and scale stay (one scale for all
        // axes), and the keys take the stretch.
        struct Next {
            frame: Affine,
            keys: Option<Affine>,
        }
        let next = |a: &Affine, f: &Affine, name: &str| -> Result<Next, CommandError> {
            let to = a.mul(f);
            let next = if a.is_even() {
                Next { frame: to, keys: None }
            } else {
                let lin = Affine { t: [0.0; 3], ..*f };
                let back = lin.inverse().unwrap_or_default();
                let keys = back.mul(&Affine { t: [0.0; 3], ..to });
                Next { frame: Affine { m: f.m, t: to.t }, keys: Some(keys) }
            };
            if !next.frame.is_usable() {
                return Err(CommandError::invalid_with(
                    "object",
                    format!("moves the transform keys of '{name}' out of range"),
                    "positions within ±1e9 and scales from 1e-30 to 1e30",
                    super::COORD_HINT,
                ));
            }
            Ok(next)
        };
        let mut moves: BTreeMap<String, Affine> = BTreeMap::new();
        for (i, a) in by {
            let o = &self.objects[i];
            let pose = o.pose.as_ref().and_then(|p| Some((p.transform?, p.frame)));
            let keys = keyed.get(&o.name);
            if pose.is_none() && keys.is_none() {
                continue;
            }
            if !a.is_even() {
                let posed = pose.is_some_and(|(t, _)| t.rotation != Trs::IDENTITY.rotation || t.scale != [1.0; 3]);
                let by_what = match keys.and_then(|k| k.as_ref()) {
                    Some(action) => Some(format!("the action '{action}' turns or scales '{}'", o.name)),
                    None if posed => Some(format!("'{}' shows a sampled turn or scale", o.name)),
                    None => None,
                };
                if let Some(what) = by_what {
                    return Err(CommandError::invalid_with(
                        "object",
                        format!("{what}, which cannot be stretched or mirrored: its keys could not hold that motion"),
                        "a move with one positive scale for all axes",
                        match keys.and_then(|k| k.as_ref()) {
                            Some(action) => format!("{{\"op\":\"delete_action\",\"action\":\"{action}\"}} if the motion is not needed; else unparent '{}' first, or select all its faces and transform the selection (that edits the mesh alone)", o.name),
                            None => format!("{{\"op\":\"pose\",\"object\":\"{}\",\"reset\":true}} clears it", o.name),
                        },
                    ));
                }
            }
            if keys.is_some() {
                moves.insert(o.name.clone(), a);
            }
            if let Some((mut t, f)) = pose {
                let Next { frame, keys } = next(&a, &f, &o.name)?;
                if let Some(l) = keys {
                    t.translation = l.vector(t.translation.map(f64::from)).map(|x| x as f32);
                }
                tx.push(Saved::Pose { name: o.name.clone(), pose: o.pose.clone() });
                let p = self.obj_mut(i).pose.as_mut().expect("has one");
                (p.transform, p.frame) = (Some(t), frame);
            }
        }
        if moves.is_empty() {
            return Ok(());
        }
        let mut actions = self.actions.clone();
        for c in actions.iter_mut().flat_map(|a| &mut a.channels) {
            let NamedTarget::Object(o) = &c.target else { continue };
            let Some(a) = moves.get(o) else { continue };
            let Next { frame, keys } = next(a, &c.frame, o)?;
            c.frame = frame;
            if let Some(l) = keys {
                for v in c.curve.values.chunks_exact_mut(3) {
                    let x = l.vector([v[0], v[1], v[2]].map(f64::from));
                    v.iter_mut().zip(x).for_each(|(v, x)| *v = x as f32);
                }
                if c.curve.values.iter().any(|v| !v.is_finite()) {
                    return Err(CommandError::invalid("object", format!("moves the transform keys of '{o}' out of range")));
                }
            }
        }
        tx.push(Saved::Actions(std::mem::replace(&mut self.actions, actions)));
        Ok(())
    }

    #[inline(never)]
    pub(super) fn sample_action(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        action: String,
        time: Option<f32>,
        frame: Option<f32>,
    ) -> Result<CommandResult, CommandError> {
        let ai = self.action_index(&action)?;
        let a = &self.actions[ai];
        let t = Self::time_of(time, frame, a.fps, false)?;
        let mut joints: BTreeMap<String, BTreeMap<String, Trs>> = BTreeMap::new();
        let mut xforms: BTreeMap<String, (Trs, Affine)> = BTreeMap::new();
        let mut weights: BTreeMap<String, Vec<(String, f32)>> = BTreeMap::new();
        let mut missing: Vec<String> = Vec::new();
        let mut buf = [0.0f32; 4];
        for c in &a.channels {
            c.curve.sample(t, c.path == Path::Rotation, &mut buf);
            let put = |trs: &mut Trs| match c.path {
                Path::Translation => trs.translation = [buf[0], buf[1], buf[2]],
                Path::Rotation => trs.rotation = quat_normalize(buf),
                Path::Scale => trs.scale = [buf[0], buf[1], buf[2]],
                Path::Weight => {}
            };
            match &c.target {
                NamedTarget::Joint { skeleton, joint } => {
                    if self.skeleton(skeleton).is_none_or(|s| s.find(joint).is_none()) {
                        missing.push(c.target.label());
                        continue;
                    }
                    put(joints
                        .entry(skeleton.clone())
                        .or_default()
                        .entry(joint.clone())
                        .or_default());
                }
                NamedTarget::Object(o) => {
                    if self.find(o).is_none() {
                        missing.push(c.target.label());
                        continue;
                    }
                    let x = xforms.entry(o.clone()).or_default();
                    x.1 = c.frame;
                    put(&mut x.0);
                }
                NamedTarget::ShapeKey { object, key } => {
                    let ok = self
                        .object(object)
                        .is_some_and(|o| o.shape_keys.iter().any(|k| k.name == *key));
                    if !ok {
                        missing.push(c.target.label());
                        continue;
                    }
                    weights
                        .entry(object.clone())
                        .or_default()
                        .push((key.clone(), buf[0]));
                }
            }
        }
        let mut posed: Vec<String> = Vec::new();
        let mut keyed_joints: Vec<String> = Vec::new();
        for i in 0..self.objects.len() {
            let o = &self.objects[i];
            let skel = o
                .skeleton
                .as_ref()
                .filter(|_| o.mesh.skin_weights().is_some())
                .and_then(|s| joints.get(s));
            let xf = xforms.get(&o.name);
            if skel.is_none() && xf.is_none() {
                continue;
            }
            let mut pose = o.pose.clone().unwrap_or_default();
            if let Some(js) = skel {
                pose.rotations.clear();
                pose.joints = js.clone();
                if keyed_joints.is_empty() {
                    keyed_joints = js.keys().cloned().collect();
                }
            }
            if let Some((x, frame)) = xf {
                (pose.transform, pose.frame) = (Some(*x), *frame);
            }
            let new = (!pose.is_empty()).then_some(pose);
            if new != o.pose {
                let name = o.name.clone();
                tx.push(Saved::Pose {
                    name: name.clone(),
                    pose: o.pose.clone(),
                });
                self.obj_mut(i).pose = new;
                posed.push(name);
            }
        }
        for (obj, ws) in &weights {
            let i = self.find(obj).expect("checked above");
            let mut keys = self.objects[i].shape_keys.clone();
            for (k, v) in ws {
                if let Some(x) = keys.iter_mut().find(|x| x.name == *k) {
                    x.value = shape_keys::clamp_value(x, *v);
                }
            }
            if keys != self.objects[i].shape_keys {
                tx.push(Saved::ShapeKeys {
                    name: obj.clone(),
                    keys: self.objects[i].shape_keys.clone(),
                });
                self.obj_mut(i).shape_keys = keys;
                if !posed.contains(obj) {
                    posed.push(obj.clone());
                }
            }
        }
        let mut res = CommandResult {
            op: op.into(),
            ..Default::default()
        };
        if !missing.is_empty() {
            missing.sort();
            missing.dedup();
            res.warnings.push(format!(
                "{} channel target(s) are not in the session and were skipped: {}",
                missing.len(),
                missing.join(", ")
            ));
        }
        let mut info = self.actions[ai].info(self.action_names());
        info.time = Some(t);
        info.posed = posed.clone();
        res.changed_objects = posed;
        if let Some(first) = res.changed_objects.first() {
            if let Some(o) = self.object(first) {
                if let Some(mut p) = self.pose_info(o) {
                    p.keyed_joints = keyed_joints;
                    res.pose = Some(p);
                }
            }
        }
        res.action = Some(info);
        Ok(res)
    }

    /// The session's actions as scene actions for an export: `skel_map`
    /// (session skeleton name -> scene index), `objects` (session object
    /// name per scene object, in scene order) and their shape keys. Returns
    /// the actions and how many channels target something not exported.
    pub(super) fn scene_actions(
        &self,
        skel_map: &[(String, usize)],
        objects: &[(String, Vec<ShapeKey>)],
    ) -> (Vec<crate::anim::Action>, usize) {
        use crate::anim::{Action, Channel, Target};
        let mut skipped = 0;
        let mut out = Vec::new();
        for a in &self.actions {
            let mut channels = Vec::new();
            for c in &a.channels {
                let target = match &c.target {
                    NamedTarget::Joint { skeleton, joint } => skel_map
                        .iter()
                        .find(|(n, _)| n == skeleton)
                        .and_then(|(_, k)| {
                            let j = self.skeleton(skeleton)?.find(joint)?;
                            Some(Target::Joint {
                                skeleton: *k,
                                joint: j as usize,
                            })
                        }),
                    NamedTarget::Object(o) => objects
                        .iter()
                        .position(|(n, _)| n == o)
                        .map(Target::Object),
                    NamedTarget::ShapeKey { object, key } => {
                        objects.iter().position(|(n, _)| n == object).and_then(|oi| {
                            let k = objects[oi].1.iter().position(|x| x.name == *key)?;
                            Some(Target::ShapeKey { object: oi, key: k })
                        })
                    }
                };
                match target {
                    Some(target) => channels.push(Channel {
                        target,
                        path: c.path,
                        // As the node `export_tree` puts at the frame moves.
                        curve: if c.frame.is_identity() {
                            c.curve.clone()
                        } else {
                            crate::io::gltf::rest_to_node(c.path, &c.frame.decompose().0, &c.curve)
                        },
                    }),
                    None => skipped += 1,
                }
            }
            if !channels.is_empty() {
                out.push(Action {
                    name: a.name.clone(),
                    channels,
                });
            }
        }
        (out, skipped)
    }

    /// Adds imported scene actions: `skels` (scene skeleton -> session
    /// name), `objects` (scene object -> session name and shape key names).
    /// Returns the names given (unique in the session).
    #[inline(never)]
    pub(super) fn add_imported_actions(
        &mut self,
        tx: &mut Vec<Saved>,
        actions: Vec<crate::anim::Action>,
        skels: &[String],
        objects: &[(String, Vec<String>)],
        warnings: &mut Vec<String>,
    ) -> Vec<String> {
        use crate::anim::Target;
        if actions.is_empty() {
            return Vec::new();
        }
        let mut list = self.actions.clone();
        let mut names = Vec::new();
        let total = actions.len();
        let mut taken: crate::hash::FxHashSet<String> =
            list.iter().map(|x| x.name.clone()).collect();
        for (ai, a) in actions.into_iter().enumerate() {
            if list.len() >= MAX_ACTIONS {
                warnings.push(format!(
                    "{} imported action(s) were dropped: the session holds at most {MAX_ACTIONS} actions",
                    total - ai
                ));
                break;
            }
            let mut channels = Vec::new();
            for c in a.channels {
                let target = match c.target {
                    Target::Joint { skeleton, joint } => skels.get(skeleton).and_then(|s| {
                        let j = self.skeleton(s)?.bones.get(joint)?.name.clone();
                        Some(NamedTarget::Joint {
                            skeleton: s.clone(),
                            joint: j,
                        })
                    }),
                    Target::Object(o) => objects
                        .get(o)
                        .filter(|x| self.find(&x.0).is_some())
                        .map(|x| NamedTarget::Object(x.0.clone())),
                    Target::ShapeKey { object, key } => objects.get(object).and_then(|x| {
                        Some(NamedTarget::ShapeKey {
                            object: x.0.clone(),
                            key: x.1.get(key)?.clone(),
                        })
                    }),
                };
                if let Some(target) = target {
                    // Read relative to the object's own transform.
                    let frame = match &target {
                        NamedTarget::Object(o) => self.object(o).map_or(Affine::IDENTITY, SessionObject::frame),
                        _ => Affine::IDENTITY,
                    };
                    channels.push(NamedChannel {
                        target,
                        frame,
                        path: c.path,
                        curve: c.curve,
                    });
                }
            }
            let base = if a.name.trim().is_empty() || a.name.len() > MAX_NAME {
                "action".to_string()
            } else {
                a.name.clone()
            };
            let mut name = base.clone();
            let mut k = 1;
            while taken.contains(&name) {
                name = format!("{base}.{k}");
                k += 1;
            }
            taken.insert(name.clone());
            list.push(SessionAction {
                name: name.clone(),
                fps: 24.0,
                channels,
            });
            names.push(name);
        }
        tx.push(Saved::Actions(std::mem::replace(&mut self.actions, list)));
        names
    }

    /// `import_gltf`'s reply for the actions it added.
    pub(super) fn imported_actions_info(&self, names: &[String]) -> Option<ActionInfo> {
        let first = names.first()?;
        let a = self.actions.iter().find(|a| a.name == *first)?;
        Some(a.info(self.action_names()))
    }
}
