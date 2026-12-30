//! Named checkpoints: `checkpoint`, `restore`, `list_checkpoints`,
//! `drop_checkpoint`.
//!
//! Objects live in the session as `Arc<SessionObject>` and every edit goes
//! through copy on write ([`Session::obj_mut`]), so a checkpoint is one
//! pointer per object: making one copies no geometry, and the first edit of
//! an object afterwards copies only that object. `restore` swaps the
//! pointers back (one undo step) and costs nothing for objects that did not
//! change since. Memory is bounded by `SessionOptions::checkpoint_memory_cap`
//! and `max_checkpoints`; going over is an error (`checkpoint_limit`), never
//! a silent eviction.

use super::types::*;
use super::{approx_mesh_bytes, MaterialInfo, NamedSkeleton, Saved, Session, SessionObject};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// One named checkpoint: the scene at the time it was made.
#[derive(Debug)]
pub(super) struct Checkpoint {
    name: String,
    pub(super) objects: Vec<Arc<SessionObject>>,
    skeletons: Vec<NamedSkeleton>,
    materials: Vec<MaterialInfo>,
    actions: Vec<super::SessionAction>,
}

/// Approximate bytes of one object (geometry, attributes, selection,
/// modifier definitions and the modifier stack's cached stage outputs).
pub(super) fn object_bytes(o: &SessionObject) -> usize {
    approx_mesh_bytes(&o.mesh)
        + super::node_bytes(o)
        + o.hair.as_ref().map_or(0, |h| h.approx_bytes())
        + o.curve.as_ref().map_or(0, |c| c.bytes())
        + o.modifiers
            .cached_meshes()
            .iter()
            .map(|m| approx_mesh_bytes(m) + 64)
            .sum::<usize>()
        + o.modifiers.cached_extra_bytes()
        + o.selection.ids.len() * 4
        + o.modifiers.entries().len() * 128
        + o.name.len()
        + 64
}

fn extra_bytes(skeletons: &[NamedSkeleton], materials: &[MaterialInfo]) -> usize {
    skeletons
        .iter()
        .map(|s| s.skeleton.len() * 96 + 64)
        .sum::<usize>()
        + materials.len() * 64
}

/// Bytes of the objects of `a` that `b` does not share (pointer equality).
pub(super) fn unshared_bytes(a: &[Arc<SessionObject>], b: &[Arc<SessionObject>]) -> usize {
    let held: HashSet<*const SessionObject> = b.iter().map(Arc::as_ptr).collect();
    a.iter()
        .filter(|o| !held.contains(&Arc::as_ptr(o)))
        .map(|o| object_bytes(o))
        .sum()
}

/// Names of objects that differ between `a` and `b`: in one only, or
/// both but not the same shared object.
pub(super) fn differing(a: &[Arc<SessionObject>], b: &[Arc<SessionObject>]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for o in a {
        match b.iter().find(|x| x.name == o.name) {
            Some(x) if Arc::ptr_eq(x, o) => {}
            _ => out.push(o.name.clone()),
        }
    }
    for o in b {
        if !a.iter().any(|x| x.name == o.name) {
            out.push(o.name.clone());
        }
    }
    out
}

/// Bytes held by a set of checkpoints together (shared objects once).
fn store_bytes<'a>(cps: impl Iterator<Item = &'a Checkpoint>) -> usize {
    let mut seen: HashSet<*const SessionObject> = HashSet::new();
    let mut total = 0;
    for c in cps {
        total += extra_bytes(&c.skeletons, &c.materials);
        for o in &c.objects {
            if seen.insert(Arc::as_ptr(o)) {
                total += object_bytes(o);
            }
        }
    }
    total
}

impl Session {
    /// The objects checkpoint `name` holds; none if there is none.
    pub(super) fn checkpoint_objects<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Arc<SessionObject>> {
        self.checkpoints.iter().filter(move |c| c.name == name).flat_map(|c| &c.objects)
    }

    /// Approximate bytes held by the named checkpoints (objects shared
    /// between checkpoints counted once).
    pub fn checkpoint_bytes(&self) -> usize {
        store_bytes(self.checkpoints.iter())
    }

    /// The checkpoint store, as `list_checkpoints` reports it. A
    /// checkpoint's `bytes` are what dropping it would free: its objects no
    /// other checkpoint holds.
    pub fn checkpoints_info(&self) -> CheckpointsInfo {
        // One pass: how many checkpoints hold each object, and its size.
        let mut held: HashMap<*const SessionObject, (usize, usize)> = HashMap::new();
        for c in &self.checkpoints {
            let mut mine: HashSet<*const SessionObject> = HashSet::new();
            for o in &c.objects {
                if mine.insert(Arc::as_ptr(o)) {
                    held.entry(Arc::as_ptr(o))
                        .or_insert_with(|| (0, object_bytes(o)))
                        .0 += 1;
                }
            }
        }
        let mut all: usize = held.values().map(|&(_, b)| b).sum();
        let list = self
            .checkpoints
            .iter()
            .map(|c| {
                let extra = extra_bytes(&c.skeletons, &c.materials);
                all += extra;
                let mut mine: HashSet<*const SessionObject> = HashSet::new();
                let own: usize = c
                    .objects
                    .iter()
                    .filter(|o| mine.insert(Arc::as_ptr(o)))
                    .filter_map(|o| held.get(&Arc::as_ptr(o)))
                    .filter(|&&(n, _)| n == 1)
                    .map(|&(_, b)| b)
                    .sum();
                CheckpointInfo {
                    name: c.name.clone(),
                    objects: c.objects.len(),
                    bytes: extra + own,
                }
            })
            .collect();
        CheckpointsInfo {
            list,
            bytes: all,
            memory_cap: self.opts.checkpoint_memory_cap,
            max_checkpoints: self.opts.max_checkpoints,
        }
    }

    pub(super) fn checkpoints_result(&self, op: &str) -> CommandResult {
        CommandResult {
            op: op.into(),
            checkpoints: Some(self.checkpoints_info()),
            ..Default::default()
        }
    }

    fn find_checkpoint(&self, name: &str) -> Result<usize, CommandError> {
        self.checkpoints
            .iter()
            .position(|c| c.name == name)
            .ok_or_else(|| CommandError::UnknownCheckpoint {
                name: name.into(),
                available: self.checkpoints.iter().map(|c| c.name.clone()).collect(),
            })
    }

    #[inline(never)]
    pub(super) fn checkpoint(
        &mut self,
        op: &str,
        name: String,
    ) -> Result<CommandResult, CommandError> {
        if name.trim().is_empty() {
            return Err(CommandError::invalid_with(
                "name",
                "must not be empty",
                "a non-empty string",
                "name it after what you are about to try, e.g. \"before_bevel\"",
            ));
        }
        let cp = Checkpoint {
            name: name.clone(),
            objects: self.objects.clone(),
            skeletons: self.skeletons.clone(),
            materials: self.materials.clone(),
            actions: self.actions.clone(),
        };
        let replacing = self.checkpoints.iter().position(|c| c.name == name);
        let count = self.checkpoints.len() + usize::from(replacing.is_none());
        let limit_err = |s: &Self, kind: &str, needed: usize, limit: usize| {
            let mut list = s.checkpoints_info().list;
            list.sort_by_key(|c| std::cmp::Reverse(c.bytes));
            CommandError::CheckpointLimit {
                name: name.clone(),
                limit_kind: kind.into(),
                would_hold: needed,
                limit,
                checkpoints: list,
            }
        };
        if count > self.opts.max_checkpoints {
            return Err(limit_err(self, "count", count, self.opts.max_checkpoints));
        }
        let needed = store_bytes(
            self.checkpoints
                .iter()
                .enumerate()
                .filter(|&(i, _)| Some(i) != replacing)
                .map(|(_, c)| c)
                .chain(std::iter::once(&cp)),
        );
        if needed > self.opts.checkpoint_memory_cap {
            return Err(limit_err(
                self,
                "memory",
                needed,
                self.opts.checkpoint_memory_cap,
            ));
        }
        let mut warnings = Vec::new();
        match replacing {
            Some(i) => {
                // Keep its place (the list stays oldest first by first save).
                self.checkpoints[i] = cp;
                warnings.push(format!("replaced the earlier checkpoint '{name}'"));
            }
            None => self.checkpoints.push(cp),
        }
        let mut res = self.checkpoints_result(op);
        res.warnings = warnings;
        Ok(res)
    }

    #[inline(never)]
    pub(super) fn restore(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        name: String,
    ) -> Result<CommandResult, CommandError> {
        let i = self.find_checkpoint(&name)?;
        let cp = &self.checkpoints[i];
        let same_objects = cp.objects.len() == self.objects.len()
            && cp
                .objects
                .iter()
                .zip(&self.objects)
                .all(|(a, b)| Arc::ptr_eq(a, b));
        let mut res = CommandResult {
            op: op.into(),
            ..Default::default()
        };
        if same_objects
            && cp.skeletons == self.skeletons
            && cp.materials == self.materials
            && cp.actions == self.actions
        {
            res.warnings.push(format!(
                "the scene already matches checkpoint '{name}'; nothing changed (no undo step)"
            ));
            res.checkpoints = Some(self.checkpoints_info());
            return Ok(res);
        }
        for o in &cp.objects {
            match self.objects.iter().find(|x| x.name == o.name) {
                None => res.created_objects.push(o.name.clone()),
                Some(x) if !Arc::ptr_eq(x, o) => res.changed_objects.push(o.name.clone()),
                Some(_) => {}
            }
        }
        for o in &self.objects {
            if !cp.objects.iter().any(|x| x.name == o.name) {
                res.deleted_objects.push(o.name.clone());
            }
        }
        let objects = std::mem::replace(&mut self.objects, cp.objects.clone());
        let skeletons = std::mem::replace(&mut self.skeletons, cp.skeletons.clone());
        let materials = std::mem::replace(&mut self.materials, cp.materials.clone());
        let actions = std::mem::replace(&mut self.actions, cp.actions.clone());
        let bytes = unshared_bytes(&objects, &self.objects);
        tx.push(Saved::Scene {
            objects,
            skeletons,
            materials,
            actions,
            bytes,
        });
        let l = self.limits();
        if l.total_faces > l.max_total_faces {
            res.warnings.push(format!(
                "the restored scene has {} faces, over max_total_faces {}: commands that add faces will fail until objects are removed or reduced (or raise it with set_limits)",
                l.total_faces, l.max_total_faces
            ));
        }
        res.checkpoints = Some(self.checkpoints_info());
        Ok(res)
    }

    pub(super) fn drop_checkpoint(
        &mut self,
        op: &str,
        name: String,
    ) -> Result<CommandResult, CommandError> {
        let i = self.find_checkpoint(&name)?;
        self.checkpoints.remove(i);
        Ok(self.checkpoints_result(op))
    }
}
