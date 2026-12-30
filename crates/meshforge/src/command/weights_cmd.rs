//! Weight editing: `weights_normalize`, `weights_limit`, `weights_clean`,
//! `weights_smooth` and the vertex-group basics `vertex_group_add`,
//! `vertex_group_rename`, `vertex_group_remove`, `vertex_group_assign` and
//! `vertex_group_remove_from` ([`crate::skin_edit`]).
//!
//! A group is a joint of the skeleton the object is bound to (its skin
//! weights), or a weight layer: a float vertex layer no joint deforms (made
//! by `vertex_group_add`; hair masks read the same layers). A name that is
//! both is the layer. Every command is one undo step.

use super::hints::nearest;
use super::types::*;
use super::{select, Saved, Session};
use crate::attr::{AttrData, AttrDomain};
use crate::handles::VertId;
use crate::skin::MAX_INFLUENCES;
use crate::skin_edit::{
    adjust_weights, assign_weight, clean_weights, flip_joint_name, limit_weights, mirror_layer,
    mirror_weights, normalize_weights, remove_weights, smooth_layer, smooth_weights, weight_stats,
    AssignMode, MirrorFrom, WeightCurve, WeightEditReport, MAX_WEIGHT_SMOOTH_REPEAT,
};

/// Longest group name.
const MAX_GROUP_NAME: usize = 128;
/// Most group names an unknown-group error lists.
const MAX_LISTED: usize = 64;

/// A resolved group.
enum Group {
    /// A joint index of the object's skeleton.
    Joint(u16),
    /// A float vertex layer of the object's mesh.
    Layer(String),
}

impl Session {
    /// The object a weight command acts on (a mesh, not hair).
    fn weights_object(&self, object: &str) -> Result<usize, CommandError> {
        let i = self.require(object)?;
        if self.objects[i].hair.is_some() {
            return Err(CommandError::invalid_with(
                "object",
                format!("'{object}' is a hair object: vertex groups need a mesh"),
                "a mesh object",
                "",
            ));
        }
        Ok(i)
    }

    /// Requires skin weights and a skeleton on object `i`.
    fn require_skinned(&self, i: usize) -> Result<(), CommandError> {
        let o = &self.objects[i];
        let bound = o
            .skeleton
            .as_deref()
            .is_some_and(|s| self.skeleton(s).is_some());
        if bound && o.mesh.skin_weights().is_some() {
            return Ok(());
        }
        Err(CommandError::invalid_with(
            "object",
            format!("'{}' has no skin weights", o.name),
            "a skinned object",
            format!(
                "weight it first: auto_weights, transfer_weights, or vertex_group_assign with \"skeleton\" (e.g. {{\"op\":\"auto_weights\",\"objects\":[\"{}\"],\"skeleton\":\"SKELETON\"}})",
                o.name
            ),
        ))
    }

    /// Group names of object `i`: weight layers, then the joints of its skeleton.
    fn group_names(&self, i: usize) -> Vec<String> {
        let o = &self.objects[i];
        let mut names: Vec<String> = o
            .mesh
            .attr_names(AttrDomain::Vertex)
            .filter(|n| matches!(o.mesh.attr(AttrDomain::Vertex, n), Some(AttrData::F32(_))))
            .map(String::from)
            .collect();
        if let Some(sk) = o.skeleton.as_deref().and_then(|s| self.skeleton(s)) {
            names.extend(sk.bones.iter().map(|b| b.name.clone()));
        }
        names
    }

    fn unknown_group(&self, i: usize, field: &str, name: &str) -> CommandError {
        let names = self.group_names(i);
        let o = &self.objects[i];
        let mut hint = String::new();
        let near = nearest(name, names.iter().map(|s| s.as_str()), 3);
        if !near.is_empty() {
            hint.push_str(&format!("did you mean '{}'? ", near.join("' or '")));
        }
        if names.is_empty() {
            hint.push_str(&format!(
                "'{}' has no groups: weight it (auto_weights) or add a weight layer (vertex_group_add)",
                o.name
            ));
        } else {
            let listed = &names[..names.len().min(MAX_LISTED)];
            hint.push_str(&format!("groups are: {}", listed.join(", ")));
            if names.len() > listed.len() {
                hint.push_str(&format!(" ... ({} more)", names.len() - listed.len()));
            }
        }
        CommandError::invalid_with(
            field,
            format!("'{}' has no group named '{name}'", o.name),
            "a joint of the object's skeleton, or a weight layer",
            hint,
        )
    }

    /// Resolves group `name` on object `i`: a float vertex layer first,
    /// then a joint of the object's skeleton.
    fn resolve_group(&self, i: usize, field: &str, name: &str) -> Result<Group, CommandError> {
        let o = &self.objects[i];
        if let Some(AttrData::F32(_)) = o.mesh.attr(AttrDomain::Vertex, name) {
            return Ok(Group::Layer(name.to_string()));
        }
        if let Some(sk) = o.skeleton.as_deref().and_then(|s| self.skeleton(s)) {
            if let Some(b) = sk.find(name) {
                return Ok(Group::Joint(b));
            }
        }
        Err(self.unknown_group(i, field, name))
    }

    /// The vertices `select` picks on object `i` (`None`: every vertex).
    fn weights_vertices(
        &self,
        i: usize,
        sel: Option<&Selector>,
    ) -> Result<Option<Vec<VertId>>, CommandError> {
        let o = &self.objects[i];
        Ok(match sel {
            None => None,
            Some(s) => Some(
                select::evaluate(&o.mesh, &o.name, &o.selection, s, SelectMode::Replace)?
                    .vertex_ids(&o.mesh)
                    .into_iter()
                    .map(VertId::new)
                    .collect(),
            ),
        })
    }

    /// The work cap of `weights_smooth` (checked with the budget, before
    /// dispatch): the object's live vertices x `repeat` passes over
    /// [`MAX_WEIGHT_SMOOTH_WORK`] is `budget_exceeded` on `repeat`. A
    /// `repeat` outside 1..=[`MAX_WEIGHT_SMOOTH_REPEAT`] or a `factor`
    /// outside 0..=1 (or NaN) is left to dispatch, so its range error comes
    /// first, and `factor` 0 (no passes) always passes.
    pub(super) fn check_weight_edit_work(&self, cmd: &Command) -> Result<(), CommandError> {
        let Command::WeightsSmooth {
            object,
            repeat,
            factor,
            ..
        } = cmd
        else {
            return Ok(());
        };
        let passes = repeat.unwrap_or(1);
        let f = factor.unwrap_or(0.5);
        // Out-of-range repeat or factor (NaN too) is left to dispatch's
        // range error; factor 0 does no passes.
        if !(1..=MAX_WEIGHT_SMOOTH_REPEAT).contains(&passes)
            || !(f.is_finite() && f > 0.0 && f <= 1.0)
        {
            return Ok(());
        }
        let Some(o) = self.object(object) else {
            return Ok(());
        };
        let verts = o.mesh.num_vertices() as u64;
        let passes = passes as u64;
        let work = verts.saturating_mul(passes);
        if work <= MAX_WEIGHT_SMOOTH_WORK {
            return Ok(());
        }
        Err(CommandError::BudgetExceeded {
            op: cmd.op_name().into(),
            estimated_faces: work,
            limit: MAX_WEIGHT_SMOOTH_WORK,
            limit_kind: Some("weights".into()),
            field: Some("repeat".into()),
            hint: format!(
                "{verts} vertices x {passes} passes is too much work for one call; lower repeat, or split the passes over several calls"
            ),
        })
    }

    /// The reply of a weight command on object `i`.
    fn weights_result(
        &self,
        op: &str,
        i: usize,
        group: Option<(&str, &Group)>,
        rep: &WeightEditReport,
    ) -> CommandResult {
        let o = &self.objects[i];
        let mut res = self.base_result(op, i);
        res.changed_objects = vec![o.name.clone()];
        let mut info = WeightsInfo {
            group: group.map(|g| g.0.to_string()),
            kind: group.map(|g| {
                match g.1 {
                    Group::Joint(_) => "joint",
                    Group::Layer(_) => "layer",
                }
                .to_string()
            }),
            vertices: rep.vertices,
            changed: rep.changed,
            removed: rep.removed,
            added: rep.added,
            skipped: rep.skipped,
            capped: rep.capped,
            ..Default::default()
        };
        if o.mesh.skin_weights().is_some() {
            let (most, off, none) = weight_stats(&o.mesh);
            info.max_influences = Some(most);
            info.unnormalized = Some(off);
            info.unweighted = Some(none);
        }
        if rep.vertices == 0 {
            res.warnings.push(format!(
                "{op}: no vertex of '{}' was chosen; nothing changed",
                o.name
            ));
        }
        res.weights = Some(info);
        res
    }

    fn check_unit(field: &str, x: f32, hint: &str) -> Result<f32, CommandError> {
        if !(x.is_finite() && (0.0..=1.0).contains(&x)) {
            return Err(CommandError::invalid_with(
                field,
                format!("must be in 0..=1, got {x}"),
                "0..=1",
                hint,
            ));
        }
        Ok(x)
    }

    #[inline(never)]
    pub(super) fn weights_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        match cmd {
            Command::WeightsNormalize {
                object,
                lock,
                select,
            } => {
                let i = self.weights_object(&object)?;
                self.require_skinned(i)?;
                let mut locked = Vec::new();
                for n in lock.iter().flatten() {
                    match self.resolve_group(i, "lock", n)? {
                        Group::Joint(b) => locked.push(b),
                        Group::Layer(_) => {
                            return Err(CommandError::invalid_with(
                                "lock",
                                format!("'{n}' is a weight layer, which normalize leaves alone"),
                                "joints of the object's skeleton",
                                "lock names joints only",
                            ))
                        }
                    }
                }
                let verts = self.weights_vertices(i, select.as_ref())?;
                self.save_object(tx, &object);
                let mesh = &mut self.obj_mut(i).mesh;
                let rep = normalize_weights(mesh, verts.as_deref(), &locked).unwrap_or_default();
                let mut res = self.weights_result(op, i, None, &rep);
                if rep.skipped > 0 {
                    res.warnings.push(format!(
                        "weights_normalize: {} vertices left as they were: all their weight is locked, or the locked weights sum to more than 1",
                        rep.skipped
                    ));
                }
                Ok(res)
            }
            Command::WeightsLimit {
                object,
                limit,
                normalize,
                select,
            } => {
                let i = self.weights_object(&object)?;
                let limit = limit.unwrap_or(4);
                if !(1..=MAX_INFLUENCES as u32).contains(&limit) {
                    return Err(CommandError::invalid_with(
                        "limit",
                        format!("must be in 1..={MAX_INFLUENCES}, got {limit}"),
                        format!("1..={MAX_INFLUENCES}"),
                        "4 is what glTF and most engines hold per vertex",
                    ));
                }
                self.require_skinned(i)?;
                let verts = self.weights_vertices(i, select.as_ref())?;
                self.save_object(tx, &object);
                let mesh = &mut self.obj_mut(i).mesh;
                let rep = limit_weights(
                    mesh,
                    verts.as_deref(),
                    limit as usize,
                    normalize.unwrap_or(true),
                )
                .unwrap_or_default();
                Ok(self.weights_result(op, i, None, &rep))
            }
            Command::WeightsClean {
                object,
                threshold,
                keep_single,
                group,
                normalize,
                select,
            } => {
                let i = self.weights_object(&object)?;
                let threshold = Self::check_unit(
                    "threshold",
                    threshold,
                    "weights at or below it are removed, e.g. 0.01",
                )?;
                let g = match &group {
                    Some(n) => Some(self.resolve_group(i, "group", n)?),
                    None => None,
                };
                if !matches!(g, Some(Group::Layer(_))) {
                    self.require_skinned(i)?;
                }
                let verts = self.weights_vertices(i, select.as_ref())?;
                self.save_object(tx, &object);
                let keep_single = keep_single.unwrap_or(false);
                let normalize = normalize.unwrap_or(false);
                let rep = match &g {
                    Some(Group::Layer(name)) => {
                        let mesh = &mut self.obj_mut(i).mesh;
                        layer_edit(mesh, name, verts.as_deref(), |x| {
                            if x <= threshold {
                                0.0
                            } else {
                                x
                            }
                        })
                    }
                    Some(Group::Joint(b)) => {
                        let mesh = &mut self.obj_mut(i).mesh;
                        clean_weights(
                            mesh,
                            verts.as_deref(),
                            threshold,
                            keep_single,
                            Some(*b),
                            normalize,
                        )
                        .unwrap_or_default()
                    }
                    None => {
                        let mesh = &mut self.obj_mut(i).mesh;
                        clean_weights(
                            mesh,
                            verts.as_deref(),
                            threshold,
                            keep_single,
                            None,
                            normalize,
                        )
                        .unwrap_or_default()
                    }
                };
                let gr = group.as_deref().zip(g.as_ref());
                let mut res = self.weights_result(op, i, gr, &rep);
                if let Some(Group::Layer(name)) = &g {
                    if keep_single || normalize {
                        res.warnings.push(format!(
                            "weights_clean: '{name}' is a weight layer: keep_single and normalize apply to joints only, so they were not used"
                        ));
                    }
                }
                if !keep_single && rep.unweighted > 0 && !matches!(g, Some(Group::Layer(_))) {
                    res.warnings.push(format!(
                        "weights_clean: {} chosen vertices have no weight now and will not follow the skeleton; \"keep_single\":true keeps each vertex's largest weight",
                        rep.unweighted
                    ));
                }
                Ok(res)
            }
            Command::WeightsAdjust {
                object,
                group,
                offset,
                gain,
                invert,
                steps,
                normalize,
                select,
            } => {
                let i = self.weights_object(&object)?;
                let range = |field: &str, v: Option<f32>, lo: f32, hi: f32, d: f32| {
                    let v = v.unwrap_or(d);
                    if v >= lo && v <= hi {
                        return Ok(v);
                    }
                    Err(CommandError::invalid_with(
                        field,
                        format!("must be in {lo}..={hi}, got {v}"),
                        format!("{lo}..={hi}"),
                        "",
                    ))
                };
                let curve = WeightCurve {
                    offset: range("offset", offset, -1.0, 1.0, 0.0)?,
                    gain: range("gain", gain, 0.0, 1000.0, 1.0)?,
                    invert: invert.unwrap_or(false),
                    steps,
                };
                if steps.is_some_and(|n| !(1..=1000).contains(&n)) {
                    return Err(CommandError::invalid_with(
                        "steps",
                        "must be in 1..=1000",
                        "1..=1000",
                        "1 makes every weight 0 or 1",
                    ));
                }
                if curve == WeightCurve::default() {
                    return Err(CommandError::invalid_with(
                        "gain",
                        "nothing to change",
                        "offset, gain, invert or steps",
                        "e.g. \"gain\":2 sharpens a falloff, \"steps\":4 rounds to quarters",
                    ));
                }
                if curve.invert && group.is_none() {
                    return Err(CommandError::invalid_with(
                        "invert",
                        "needs a group: with every joint inverted no vertex follows its own",
                        "invert with group",
                        "",
                    ));
                }
                let g = match &group {
                    Some(n) => Some(self.resolve_group(i, "group", n)?),
                    None => None,
                };
                if !matches!(g, Some(Group::Layer(_))) {
                    self.require_skinned(i)?;
                }
                let verts = self.weights_vertices(i, select.as_ref())?;
                self.save_object(tx, &object);
                let mesh = &mut self.obj_mut(i).mesh;
                let normalize = normalize.unwrap_or(false);
                let rep = match &g {
                    Some(Group::Layer(name)) => {
                        layer_edit(mesh, name, verts.as_deref(), |x| curve.apply(x))
                    }
                    Some(Group::Joint(b)) => {
                        adjust_weights(mesh, verts.as_deref(), Some(*b), &curve, normalize)
                            .unwrap_or_default()
                    }
                    None => adjust_weights(mesh, verts.as_deref(), None, &curve, normalize)
                        .unwrap_or_default(),
                };
                let gr = group.as_deref().zip(g.as_ref());
                let mut res = self.weights_result(op, i, gr, &rep);
                if normalize && matches!(g, Some(Group::Layer(_))) {
                    res.warnings.push(
                        "weights_adjust: normalize applies to joints only, so it was not used"
                            .into(),
                    );
                }
                if rep.skipped > 0 {
                    res.warnings.push(format!(
                        "weights_adjust: {} vertices already hold {MAX_INFLUENCES} other joints and could not take '{}'; weights_limit frees places",
                        rep.skipped,
                        group.as_deref().unwrap_or("")
                    ));
                }
                if rep.unweighted > 0 && !matches!(g, Some(Group::Layer(_))) {
                    res.warnings.push(format!(
                        "weights_adjust: {} chosen vertices have no weight and will not follow the skeleton",
                        rep.unweighted
                    ));
                }
                Ok(res)
            }
            Command::WeightsMirror {
                object,
                axis,
                from,
                group,
                tolerance,
                select,
            } => {
                let i = self.weights_object(&object)?;
                let tol = tolerance.unwrap_or(1e-4);
                if !(tol > 0.0 && tol <= 1.0) {
                    return Err(CommandError::invalid_with(
                        "tolerance",
                        format!("must be > 0 and <= 1, got {tol}"),
                        "0 < tolerance <= 1",
                        "about a thousandth of the object's size; 1e-4 for a model built symmetric",
                    ));
                }
                let layer = match &group {
                    Some(n) => match self.resolve_group(i, "group", n)? {
                        Group::Layer(l) => Some(l),
                        Group::Joint(_) => {
                            return Err(CommandError::invalid_with(
                                "group",
                                format!("'{n}' is a joint: joints are mirrored together, so that the sums stay 1"),
                                "a weight layer, or no group",
                                "leave group out",
                            ))
                        }
                    },
                    None => {
                        self.require_skinned(i)?;
                        None
                    }
                };
                let axis = match axis.unwrap_or(Axis::X) {
                    Axis::X => 0,
                    Axis::Y => 1,
                    Axis::Z => 2,
                };
                let from = match from {
                    None => MirrorFrom::Both,
                    Some(MirrorSideArg::Positive) => MirrorFrom::Positive,
                    Some(MirrorSideArg::Negative) => MirrorFrom::Negative,
                };
                // Left joints become right ones; a joint without a side, or
                // whose partner is missing, stays.
                let (mut flip, mut alone) = (Vec::new(), Vec::new());
                let skel = self.objects[i].skeleton.as_deref();
                if let Some(sk) = skel.and_then(|s| self.skeleton(s)).filter(|_| layer.is_none()) {
                    for (j, b) in sk.bones.iter().enumerate() {
                        let other = flip_joint_name(&b.name);
                        let to = other.as_deref().and_then(|n| sk.find(n));
                        if other.is_some() && to.is_none() {
                            alone.push(b.name.clone());
                        }
                        flip.push(to.unwrap_or(j as u16));
                    }
                }
                let verts = self.weights_vertices(i, select.as_ref())?;
                self.save_object(tx, &object);
                let mesh = &mut self.obj_mut(i).mesh;
                let (rep, unmatched) = match &layer {
                    Some(l) => mirror_layer(mesh, l, verts.as_deref(), axis, tol, from),
                    None => mirror_weights(mesh, verts.as_deref(), axis, tol, from, &flip),
                }
                .unwrap_or_default();
                let g = layer.map(Group::Layer);
                let gr = group.as_deref().zip(g.as_ref());
                let mut res = self.weights_result(op, i, gr, &rep);
                if let Some(w) = &mut res.weights {
                    w.unmatched = unmatched;
                }
                if unmatched > 0 {
                    res.warnings.push(format!(
                        "weights_mirror: {unmatched} vertices have no vertex at their mirrored position (within {tol}) and stayed as they were; raise tolerance, symmetrize the mesh, or move the object first (the plane goes through the scene's origin)"
                    ));
                }
                if !alone.is_empty() {
                    alone.truncate(8);
                    res.warnings.push(format!(
                        "weights_mirror: no partner on the other side for: {}; their weights were mirrored onto the same joint",
                        alone.join(", ")
                    ));
                }
                Ok(res)
            }
            Command::WeightsSmooth {
                object,
                group,
                factor,
                repeat,
                select,
            } => {
                let i = self.weights_object(&object)?;
                let factor = Self::check_unit(
                    "factor",
                    factor.unwrap_or(0.5),
                    "0.5 moves each weight half way to its neighbours' mean per pass",
                )?;
                let repeat = repeat.unwrap_or(1);
                if !(1..=MAX_WEIGHT_SMOOTH_REPEAT).contains(&repeat) {
                    return Err(CommandError::invalid_with(
                        "repeat",
                        format!("must be in 1..={MAX_WEIGHT_SMOOTH_REPEAT}, got {repeat}"),
                        format!("1..={MAX_WEIGHT_SMOOTH_REPEAT}"),
                        "a few passes (1-10) soften a joint's falloff",
                    ));
                }
                let g = match &group {
                    Some(n) => Some(self.resolve_group(i, "group", n)?),
                    None => None,
                };
                if !matches!(g, Some(Group::Layer(_))) {
                    self.require_skinned(i)?;
                }
                let verts = self.weights_vertices(i, select.as_ref())?;
                self.save_object(tx, &object);
                let mesh = &mut self.obj_mut(i).mesh;
                let rep = match &g {
                    Some(Group::Layer(name)) => {
                        smooth_layer(mesh, name, verts.as_deref(), factor, repeat)
                            .unwrap_or_default()
                    }
                    Some(Group::Joint(b)) => {
                        smooth_weights(mesh, verts.as_deref(), Some(*b), factor, repeat)
                            .unwrap_or_default()
                    }
                    None => smooth_weights(mesh, verts.as_deref(), None, factor, repeat)
                        .unwrap_or_default(),
                };
                let gr = group.as_deref().zip(g.as_ref());
                let mut res = self.weights_result(op, i, gr, &rep);
                if rep.capped > 0 {
                    res.warnings.push(match &g {
                        Some(Group::Joint(_)) => format!(
                            "weights_smooth: '{}' did not enter {} vertices that already hold {MAX_INFLUENCES} other joints (last pass); their weights stayed as they were",
                            group.as_deref().unwrap_or(""),
                            rep.capped
                        ),
                        _ => format!(
                            "weights_smooth: {} influences dropped where a vertex gathered more than {MAX_INFLUENCES} joints in the last pass (each kept its largest, with its weight sum); weights_limit trims to 4",
                            rep.capped
                        ),
                    });
                }
                Ok(res)
            }
            Command::VertexGroupAdd { object, group } => {
                let i = self.weights_object(&object)?;
                self.check_new_group(i, "group", &group)?;
                self.save_object(tx, &object);
                let n = self.objects[i].mesh.vertex_slots();
                let mesh = &mut self.obj_mut(i).mesh;
                let r = mesh.set_attr(AttrDomain::Vertex, &group, AttrData::F32(vec![0.0; n]));
                debug_assert!(r.is_ok());
                let rep = WeightEditReport {
                    vertices: self.objects[i].mesh.num_vertices(),
                    ..Default::default()
                };
                Ok(self.weights_result(op, i, Some((&group, &Group::Layer(group.clone()))), &rep))
            }
            Command::VertexGroupRename { object, group, to } => {
                let i = self.weights_object(&object)?;
                match self.resolve_group(i, "group", &group)? {
                    Group::Joint(_) => {
                        return Err(CommandError::invalid_with(
                            "group",
                            format!("'{group}' is a joint: a joint's group is named by the joint, for every object bound to the skeleton"),
                            "a weight layer (vertex_group_add)",
                            "to weight another joint, vertex_group_assign it and vertex_group_remove this one",
                        ))
                    }
                    Group::Layer(_) => {}
                }
                if to != group {
                    self.check_new_group(i, "to", &to)?;
                }
                self.save_object(tx, &object);
                let mesh = &mut self.obj_mut(i).mesh;
                if let Some(d) = mesh.remove_attr(AttrDomain::Vertex, &group) {
                    let r = mesh.set_attr(AttrDomain::Vertex, &to, d);
                    debug_assert!(r.is_ok());
                }
                let rep = WeightEditReport {
                    vertices: self.objects[i].mesh.num_vertices(),
                    ..Default::default()
                };
                Ok(self.weights_result(op, i, Some((&to, &Group::Layer(to.clone()))), &rep))
            }
            Command::VertexGroupRemove { object, group } => {
                let i = self.weights_object(&object)?;
                let g = self.resolve_group(i, "group", &group)?;
                self.save_object(tx, &object);
                let mesh = &mut self.obj_mut(i).mesh;
                let rep = match &g {
                    Group::Layer(name) => {
                        let removed = mesh
                            .remove_attr(AttrDomain::Vertex, name)
                            .and_then(|d| {
                                d.as_f32().map(|v| v.iter().filter(|x| **x != 0.0).count())
                            })
                            .unwrap_or(0);
                        WeightEditReport {
                            vertices: mesh.num_vertices(),
                            removed,
                            ..Default::default()
                        }
                    }
                    Group::Joint(b) => remove_weights(mesh, None, Some(*b)).unwrap_or_default(),
                };
                let mut res = self.weights_result(op, i, Some((&group, &g)), &rep);
                if let Group::Joint(_) = g {
                    let none = res.weights.as_ref().and_then(|w| w.unweighted).unwrap_or(0);
                    if none > 0 {
                        res.warnings.push(format!(
                            "vertex_group_remove: {none} vertices of '{object}' have no weight now and will not follow the skeleton; weights_normalize does not fix that: assign them to a joint"
                        ));
                    }
                }
                Ok(res)
            }
            Command::VertexGroupAssign {
                object,
                group,
                weight,
                mode,
                select,
                skeleton,
            } => {
                let i = self.weights_object(&object)?;
                let weight = Self::check_unit(
                    "weight",
                    weight.unwrap_or(1.0),
                    "1 binds the vertices fully to the group",
                )?;
                let mut res_warnings = Vec::new();
                if let Some(sk) = &skeleton {
                    if self.skeleton(sk).is_none() {
                        let names: Vec<&str> = self.skeleton_list();
                        return Err(CommandError::invalid_with(
                            "skeleton",
                            format!("no skeleton named '{sk}'"),
                            "a skeleton in the session",
                            if names.is_empty() {
                                "make one with create_skeleton, or import a rigged .glb".to_string()
                            } else {
                                format!("skeletons: {}", names.join(", "))
                            },
                        ));
                    }
                    match self.objects[i].skeleton.as_deref() {
                        Some(cur) if cur != sk => return Err(CommandError::invalid_with(
                            "skeleton",
                            format!("'{object}' is bound to skeleton '{cur}'"),
                            format!("'{cur}', or leave skeleton out"),
                            "auto_weights or transfer_weights rebind an object to another skeleton",
                        )),
                        _ => {}
                    }
                }
                // The group: a layer, a joint of the bound skeleton, or a
                // joint of `skeleton` when binding now.
                let o = &self.objects[i];
                let layer = matches!(
                    o.mesh.attr(AttrDomain::Vertex, &group),
                    Some(AttrData::F32(_))
                );
                let g = if layer {
                    Group::Layer(group.clone())
                } else {
                    let skel_name = o.skeleton.clone().or(skeleton.clone());
                    match skel_name
                        .as_deref()
                        .and_then(|s| self.skeleton(s).map(|k| (s, k)))
                    {
                        Some((sn, sk)) => match sk.find(&group) {
                            Some(b) => Group::Joint(b),
                            None => {
                                return Err(super::pose_cmd::unknown_joint_in(
                                    "group", &group, sn, sk,
                                ));
                            }
                        },
                        None => {
                            return Err(CommandError::invalid_with(
                                "group",
                                format!("'{object}' is not bound to a skeleton and has no weight layer '{group}'"),
                                "a joint of a skeleton, or a weight layer",
                                "pass \"skeleton\":NAME to bind it (e.g. a prop held by a hand joint), or vertex_group_add a weight layer first",
                            ));
                        }
                    }
                };
                if let (Group::Layer(_), Some(_)) = (&g, &skeleton) {
                    res_warnings.push(format!(
                        "vertex_group_assign: '{group}' is a weight layer, so skeleton was not used"
                    ));
                }
                let verts = self.weights_vertices(i, select.as_ref())?;
                self.save_object(tx, &object);
                let mode = match mode.unwrap_or(AssignModeArg::Replace) {
                    AssignModeArg::Replace => AssignMode::Replace,
                    AssignModeArg::Add => AssignMode::Add,
                    AssignModeArg::Subtract => AssignMode::Subtract,
                };
                let rep = match &g {
                    Group::Layer(name) => {
                        let mesh = &mut self.obj_mut(i).mesh;
                        layer_edit(mesh, name, verts.as_deref(), |x| match mode {
                            AssignMode::Replace => weight,
                            AssignMode::Add => (x + weight).min(1.0),
                            AssignMode::Subtract => (x - weight).max(0.0),
                        })
                    }
                    Group::Joint(_) if verts.as_ref().is_some_and(|v| v.is_empty()) => {
                        // Nothing chosen: no weights, and no binding either.
                        if self.objects[i].skeleton.is_none() {
                            res_warnings.push(format!(
                                "vertex_group_assign: no vertex was chosen, so '{object}' was not bound to skeleton '{}'",
                                skeleton.as_deref().unwrap_or("")
                            ));
                        }
                        WeightEditReport::default()
                    }
                    Group::Joint(b) => {
                        let bind = self.objects[i].skeleton.is_none();
                        let o = self.obj_mut(i);
                        if bind {
                            o.skeleton = skeleton.clone();
                        }
                        assign_weight(&mut o.mesh, verts.as_deref(), *b, weight, mode)
                    }
                };
                let mut res = self.weights_result(op, i, Some((&group, &g)), &rep);
                if rep.skipped > 0 || rep.capped > 0 {
                    res.warnings.push(format!(
                        "vertex_group_assign: {} vertices already held {MAX_INFLUENCES} joints: {} gave up their smallest weight, {} kept theirs (larger than {weight})",
                        rep.skipped + rep.capped,
                        rep.capped,
                        rep.skipped
                    ));
                }
                if matches!(g, Group::Joint(_)) {
                    let off = res
                        .weights
                        .as_ref()
                        .and_then(|w| w.unnormalized)
                        .unwrap_or(0);
                    if off > 0 {
                        res_warnings.push(format!(
                            "vertex_group_assign: {off} vertices' weights do not sum to 1; weights_normalize scales them (lock this joint to keep its weight)"
                        ));
                    }
                }
                res.warnings.extend(res_warnings);
                Ok(res)
            }
            Command::VertexGroupRemoveFrom {
                object,
                group,
                all,
                select,
            } => {
                let i = self.weights_object(&object)?;
                let all = all.unwrap_or(false);
                let g = match (&group, all) {
                    (Some(_), true) => {
                        return Err(CommandError::invalid_with(
                            "group",
                            "give group or all, not both",
                            "a group name, or \"all\":true",
                            "",
                        ))
                    }
                    (None, false) => {
                        return Err(CommandError::invalid_with(
                            "group",
                            "say which group: group, or \"all\":true for every joint",
                            "a group name, or \"all\":true",
                            "",
                        ))
                    }
                    (Some(n), false) => Some(self.resolve_group(i, "group", n)?),
                    (None, true) => None,
                };
                if !matches!(g, Some(Group::Layer(_))) {
                    self.require_skinned(i)?;
                }
                let verts = self.weights_vertices(i, select.as_ref())?;
                self.save_object(tx, &object);
                let mesh = &mut self.obj_mut(i).mesh;
                let rep = match &g {
                    Some(Group::Layer(name)) => layer_edit(mesh, name, verts.as_deref(), |_| 0.0),
                    Some(Group::Joint(b)) => {
                        remove_weights(mesh, verts.as_deref(), Some(*b)).unwrap_or_default()
                    }
                    None => remove_weights(mesh, verts.as_deref(), None).unwrap_or_default(),
                };
                let gr = group.as_deref().zip(g.as_ref());
                let mut res = self.weights_result(op, i, gr, &rep);
                if !matches!(g, Some(Group::Layer(_))) && rep.unweighted > 0 {
                    res.warnings.push(format!(
                        "vertex_group_remove_from: {} chosen vertices have no weight now and will not follow the skeleton",
                        rep.unweighted
                    ));
                }
                Ok(res)
            }
            _ => unreachable!("weights_cmd gets weight commands only"),
        }
    }

    /// Checks a new group name on object `i`: not empty, not too long, not
    /// a vertex layer or a joint of its skeleton already.
    fn check_new_group(&self, i: usize, field: &str, name: &str) -> Result<(), CommandError> {
        let o = &self.objects[i];
        let bad = |reason: String, hint: &str| {
            CommandError::invalid_with(
                field,
                reason,
                format!("a new name of 1..={MAX_GROUP_NAME} bytes"),
                hint,
            )
        };
        if name.trim().is_empty() {
            return Err(bad("must not be empty".into(), "e.g. \"hair_mask\""));
        }
        if name.len() > MAX_GROUP_NAME {
            return Err(bad(
                format!("{} bytes is over {MAX_GROUP_NAME}", name.len()),
                "use a shorter name",
            ));
        }
        if name.starts_with("shape_key:") {
            return Err(bad(
                "names starting with shape_key: are kept for shape keys".into(),
                "pick another name",
            ));
        }
        if o.mesh.attr(AttrDomain::Vertex, name).is_some() {
            return Err(bad(
                format!("'{}' already has a vertex layer named '{name}'", o.name),
                "pick another name, or vertex_group_remove the old one",
            ));
        }
        if o.skeleton
            .as_deref()
            .and_then(|s| self.skeleton(s))
            .is_some_and(|sk| sk.find(name).is_some())
        {
            return Err(bad(
                format!(
                    "'{name}' is a joint of '{}''s skeleton, so it is a group already",
                    o.name
                ),
                "assign weight to it with vertex_group_assign",
            ));
        }
        Ok(())
    }
}

/// Applies `f` to the float layer `name` on the chosen vertices (`None`:
/// every live vertex); counts the changed values.
/// Most vertex-passes one `weights_smooth` may run (live vertices x
/// `repeat`): about 10 s on a laptop core.
pub const MAX_WEIGHT_SMOOTH_WORK: u64 = 1 << 27;

fn layer_edit(
    mesh: &mut crate::Mesh,
    name: &str,
    verts: Option<&[VertId]>,
    f: impl Fn(f32) -> f32,
) -> WeightEditReport {
    let ids: Vec<usize> = match verts {
        None => mesh.vertices().map(|v| v.index()).collect(),
        Some(v) => {
            let mut ids: Vec<usize> = v
                .iter()
                .filter(|v| v.index() < mesh.vertex_slots() && mesh.is_vertex_alive(**v))
                .map(|v| v.index())
                .collect();
            ids.sort_unstable();
            ids.dedup();
            ids
        }
    };
    let mut rep = WeightEditReport {
        vertices: ids.len(),
        ..Default::default()
    };
    if let Some(AttrData::F32(vals)) = mesh.attr_mut(AttrDomain::Vertex, name) {
        for v in ids {
            let old = vals[v];
            let new = f(old);
            if new.to_bits() != old.to_bits() {
                vals[v] = new;
                rep.changed += 1;
                if old != 0.0 && new == 0.0 {
                    rep.removed += 1;
                } else if old == 0.0 && new != 0.0 {
                    rep.added += 1;
                }
            }
        }
    }
    rep
}
