//! Boolean modifier operands in a session: each `boolean` modifier names
//! another object (`with`) and reads that object's evaluated mesh (its own
//! modifiers included). The session binds the names after every command
//! (and after undo/redo), operands before the objects that use them, so a
//! moved or edited operand shows in the host's evaluated mesh at once and
//! nothing is baked into the host's cage.
//!
//! Rules:
//! - `add_modifier`, `set_modifier` and `set_modifiers` refuse a boolean
//!   entry they add (or whose `with` they change) when `with` is the object
//!   itself, names no object, names a hair object, or would close a cycle
//!   (`a` uses `b` and `b` uses `a`, at any depth; disabled entries count
//!   too, so enabling one never makes a cycle). Entries already in the
//!   stack are not checked again.
//! - `rename_object` renames the operand in every stack that uses it.
//! - Deleting an operand (`delete_object`, or `join` without
//!   `keep_sources`), or making a cycle by a rename or a new object under a
//!   missing operand's name, does not fail: the boolean stage reports why
//!   (`modifiers.stages[i].error`) and passes its input through; the reply
//!   warns about each such stage on delete and join.
//! - Operands are read in bind pose (the object's mesh and modifiers; its
//!   `pose` is not applied).
//! - An operand that would take its host's predicted stack past
//!   `max_faces` is not read (the stage reports it; the reply warns), so an
//!   edit of the operand cannot grow the host past the budget.

use super::*;
use crate::modifiers::{mesh_content_hash, ModifierKind, Operand};
use std::collections::HashMap;

/// What [`Session::bind_operands`] changed.
#[derive(Default)]
pub(super) struct Bound {
    /// Objects whose bindings changed.
    pub changed: Vec<String>,
    /// One per operand refused for size.
    pub warnings: Vec<String>,
}

/// Faces and triangles of `m`.
pub(super) fn face_tris(m: &Mesh) -> (u64, u64) {
    let tris: usize = m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum();
    (m.num_faces() as u64, tris as u64)
}

fn mix(h: u64, x: u64) -> u64 {
    let mut z = (h ^ x).wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

impl Session {
    /// Object index by name, built once per call.
    fn name_index(&self) -> HashMap<&str, usize> {
        self.objects
            .iter()
            .enumerate()
            .map(|(i, o)| (o.name.as_str(), i))
            .collect()
    }

    /// True if object `from` reaches object `to` through boolean operands
    /// (`from` itself counts when `from == to`). `edges(i)` lists object
    /// `i`'s operand indices.
    fn operand_reaches(edges: &[Vec<usize>], from: usize, to: usize) -> bool {
        let mut seen = vec![false; edges.len()];
        let mut stack = vec![from];
        while let Some(i) = stack.pop() {
            if i == to {
                return true;
            }
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            stack.extend(edges[i].iter().copied());
        }
        false
    }

    /// Each object's operand indices (names that resolve), every entry.
    fn operand_edges(&self, index: &HashMap<&str, usize>) -> Vec<Vec<usize>> {
        self.objects
            .iter()
            .map(|o| {
                o.modifiers
                    .operand_names()
                    .into_iter()
                    .filter_map(|n| index.get(n).copied())
                    .collect()
            })
            .collect()
    }

    /// Binds every boolean modifier's operand to that object's evaluated
    /// mesh, operands before the objects that use them. A missing object, a
    /// hair object, a cycle, or an operand that would take the host's stack
    /// over `max_faces` binds the reason instead. Returns the objects whose
    /// bindings changed (their evaluated mesh may differ although they were
    /// not edited) and a warning for each operand refused for size.
    ///
    /// Cheap when nothing changed: a binding remembers a stamp of the
    /// operand's state (its [`Gen`] and its own bindings), so an unchanged
    /// operand is neither evaluated nor hashed again.
    pub(super) fn bind_operands(&mut self) -> Bound {
        let out = self.bind_all();
        for n in &out.changed {
            if !self.rebound.contains(n) {
                self.rebound.push(n.clone());
            }
        }
        out
    }

    fn bind_all(&self) -> Bound {
        let mut out = Bound::default();
        if !self.objects.iter().any(|o| o.modifiers.has_operands()) {
            return out;
        }
        let index = self.name_index();
        let edges = self.operand_edges(&index);
        for i in Self::bind_order(&edges) {
            self.bind_one(i, &index, &edges, &mut out);
        }
        out
    }

    /// Objects in an order where each comes after the objects it uses as
    /// operands (objects in a cycle in any order). Iterative: deep operand
    /// chains need no call stack.
    fn bind_order(edges: &[Vec<usize>]) -> Vec<usize> {
        let n = edges.len();
        let mut seen = vec![false; n];
        let mut order = Vec::with_capacity(n);
        let mut stack: Vec<(usize, usize)> = Vec::new();
        for root in 0..n {
            if std::mem::replace(&mut seen[root], true) {
                continue;
            }
            stack.push((root, 0));
            while let Some(top) = stack.last_mut() {
                let (i, k) = *top;
                if let Some(&j) = edges[i].get(k) {
                    top.1 += 1;
                    if !std::mem::replace(&mut seen[j], true) {
                        stack.push((j, 0));
                    }
                } else {
                    order.push(i);
                    stack.pop();
                }
            }
        }
        order
    }

    /// A stamp of object `j`'s state as an operand: its [`Gen`], its own
    /// bindings and the face limit (the size check below depends on it).
    fn operand_stamp(&self, j: usize) -> u64 {
        let o = &self.objects[j];
        let mut h = mix(0x6d66_6f70, o.gen.0);
        h = mix(h, self.max_faces());
        for n in o.modifiers.operand_names() {
            h = mix(h, o.modifiers.operand_key(n).unwrap_or(0));
        }
        h.max(1)
    }

    fn bind_one(
        &self,
        i: usize,
        index: &HashMap<&str, usize>,
        edges: &[Vec<usize>],
        out: &mut Bound,
    ) {
        let host = &self.objects[i];
        if !host.modifiers.has_operands() {
            return;
        }
        host.modifiers.retain_operands();
        let mut any = false;
        let names = host.modifiers.operand_names();
        for (at, name) in names.iter().copied().enumerate() {
            let j = match index.get(name).copied() {
                None => {
                    any |= host.modifiers.set_operand(
                        name,
                        Operand::Unavailable(format!(
                            "operand '{name}' does not exist (deleted or renamed?); the stage passed its input through"
                        )),
                    );
                    continue;
                }
                Some(j) => j,
            };
            if Self::operand_reaches(edges, j, i) {
                any |= host.modifiers.set_operand(
                    name,
                    Operand::Unavailable(format!(
                        "operand '{name}' uses '{}' through its own boolean modifiers (a cycle); the stage passed its input through",
                        host.name
                    )),
                );
                continue;
            }
            let o = &self.objects[j];
            if o.hair.is_some() {
                any |= host.modifiers.set_operand(
                    name,
                    Operand::Unavailable(format!(
                        "operand '{name}' is a hair object (strands, no faces); the stage passed its input through"
                    )),
                );
                continue;
            }
            let stamp = self.operand_stamp(j);
            if host.modifiers.operand_source(name) == Some(stamp) {
                continue;
            }
            let mesh = if o.modifiers.is_empty() {
                if host.modifiers.operand_key(name) == Some(mesh_content_hash(&o.mesh)) {
                    // Same content (an edit that changed nothing): keep
                    // the binding, note the new stamp.
                    if let Some(Operand::Mesh(m)) = host.modifiers.bound_operand(name) {
                        if self.operand_fits(host, &names[..at], name, &m).is_ok() {
                            host.modifiers
                                .set_operand_from(name, Operand::Mesh(m), stamp);
                            continue;
                        }
                    }
                }
                Arc::new(o.mesh.clone())
            } else {
                o.modifiers.evaluate(&o.mesh).mesh
            };
            let operand = match self.operand_fits(host, &names[..at], name, &mesh) {
                Ok(()) => Operand::Mesh(mesh),
                Err(est) => {
                    let why = format!(
                        "operand '{name}' would take '{}' to about {est} faces, over max_faces {}; the stage passed its input through (lower the operand's detail, or raise max_faces with set_limits)",
                        host.name,
                        self.max_faces()
                    );
                    out.warnings.push(why.clone());
                    any |= host.modifiers.set_operand(name, Operand::Unavailable(why));
                    continue;
                }
            };
            any |= host.modifiers.set_operand_from(name, operand, stamp);
        }
        if any {
            out.changed.push(host.name.clone());
        }
    }

    /// The size check for binding `mesh` as operand `name` of `host`: the
    /// host's predicted stack size (see [`Session::stack_faces`]) with
    /// `mesh` and the operands bound before it (`earlier`), later ones left
    /// out. `Err` gives the estimate when it is over `max_faces` and more
    /// than the stack would be without this operand.
    fn operand_fits(
        &self,
        host: &SessionObject,
        earlier: &[&str],
        name: &str,
        mesh: &Mesh,
    ) -> Result<(), u64> {
        let limit = self.max_faces();
        let st = host.modifiers.entries();
        let bound = |n: &str| -> Option<(u64, u64)> {
            if !earlier.contains(&n) {
                return None;
            }
            match host.modifiers.bound_operand(n) {
                Some(Operand::Mesh(m)) => Some(face_tris(&m)),
                _ => None,
            }
        };
        let this = face_tris(mesh);
        let with = super::budget::stack_faces(&host.mesh, st, &|n| {
            if n == name {
                Some(this)
            } else {
                bound(n)
            }
        });
        if with <= limit {
            return Ok(());
        }
        let without = super::budget::stack_faces(&host.mesh, st, &bound);
        if with > without {
            Err(with)
        } else {
            Ok(())
        }
    }

    /// Checks the boolean entries the command adds or changes in
    /// `entries`, the proposed stack of object `idx` (`fresh(i)`: entry `i`
    /// is one of them): `with` names another existing mesh object, and
    /// the entry closes no cycle. Entries already in the stack are not
    /// checked again (one whose operand was deleted stays a stage error),
    /// so a stack read back with `query` can always be set again.
    /// `field(i)` names entry `i`'s field prefix in errors (e.g.
    /// `"modifier"`, `"modifiers[2]"`).
    pub(super) fn check_boolean_entries(
        &self,
        idx: usize,
        entries: &[ModifierEntry],
        fresh: &dyn Fn(usize) -> bool,
        field: &dyn Fn(usize) -> String,
    ) -> Result<(), CommandError> {
        if !entries
            .iter()
            .enumerate()
            .any(|(k, e)| fresh(k) && matches!(e.kind, ModifierKind::Boolean { .. }))
        {
            return Ok(());
        }
        let index = self.name_index();
        let mut edges = self.operand_edges(&index);
        let me = &self.objects[idx].name;
        let others = || {
            let names: Vec<&str> = self
                .objects
                .iter()
                .filter(|o| o.name != *me && o.hair.is_none())
                .map(|o| o.name.as_str())
                .collect();
            if names.is_empty() {
                "the name of another object (there is none yet)".to_string()
            } else {
                format!("the name of another object: {}", names.join(", "))
            }
        };
        let mut mine = Vec::new();
        for (k, e) in entries.iter().enumerate() {
            let ModifierKind::Boolean { with, .. } = &e.kind else {
                continue;
            };
            if !fresh(k) {
                continue;
            }
            let f = format!("{}.with", field(k));
            if with == me {
                return Err(CommandError::invalid_with(
                    &f,
                    format!("'{me}' cannot be its own boolean operand"),
                    others(),
                    "make the cutter a separate object (create_primitive or duplicate), then name it in with",
                ));
            }
            let Some(&j) = index.get(with.as_str()) else {
                return Err(CommandError::invalid_with(
                    &f,
                    format!("no object named '{with}'"),
                    others(),
                    "create the operand object first, then add the modifier",
                ));
            };
            if self.objects[j].hair.is_some() {
                return Err(CommandError::invalid_with(
                    &f,
                    format!("'{with}' is a hair object (strands, no faces)"),
                    others(),
                    "a boolean operand must be a closed mesh",
                ));
            }
            mine.push((j, f));
        }
        // The proposed stack's operands (kept entries too: a new entry
        // may close a cycle through them).
        edges[idx] = entries
            .iter()
            .filter_map(|e| match &e.kind {
                ModifierKind::Boolean { with, .. } => index.get(with.as_str()).copied(),
                _ => None,
            })
            .collect();
        for (j, f) in &mine {
            if Self::operand_reaches(&edges, *j, idx) {
                return Err(CommandError::invalid_with(
                    f,
                    format!(
                        "'{}' already uses '{me}' through its boolean modifiers, so this would be a cycle",
                        self.objects[*j].name
                    ),
                    others(),
                    "an operand must not depend on the object it cuts; duplicate the operand and use the copy",
                ));
            }
        }
        Ok(())
    }

    /// `rename_object`: every boolean modifier naming `from` names `to`
    /// afterwards (recorded for undo).
    pub(super) fn rename_operands(&mut self, tx: &mut Vec<Saved>, from: &str, to: &str) {
        for i in 0..self.objects.len() {
            if !self.objects[i].modifiers.operand_names().contains(&from) {
                continue;
            }
            self.save_modifiers(tx, i);
            for e in self.obj_mut(i).modifiers.entries_mut() {
                if let ModifierKind::Boolean { with, .. } = &mut e.kind {
                    if with == from {
                        *with = to.to_string();
                    }
                }
            }
        }
    }

    /// Warnings for `delete_object`: each boolean stage that used `name`.
    pub(super) fn operand_users(&self, name: &str) -> Vec<String> {
        let mut out = Vec::new();
        for o in &self.objects {
            for (i, e) in o.modifiers.entries().iter().enumerate() {
                if matches!(&e.kind, ModifierKind::Boolean { with, .. } if with == name) {
                    out.push(format!(
                        "'{}' modifier {i} (boolean) used '{name}'; it now passes its input through (remove_modifier, or set_modifier with another operand)",
                        o.name
                    ));
                }
            }
        }
        out
    }

    /// The evaluated mesh of operand `name` for face budgets (`None`: no
    /// such mesh object). Borrowed when the object has no modifiers.
    pub(super) fn operand_mesh(&self, name: &str) -> Option<OperandRef<'_>> {
        let o = self.objects.iter().find(|o| o.name == name)?;
        if o.hair.is_some() {
            None
        } else if o.modifiers.is_empty() {
            Some(OperandRef::Cage(&o.mesh))
        } else {
            Some(OperandRef::Evaluated(o.evaluated()))
        }
    }
}

/// An operand's mesh for budgets: the cage itself or its evaluated stack.
pub(super) enum OperandRef<'a> {
    Cage(&'a Mesh),
    Evaluated(Arc<Mesh>),
}

impl std::ops::Deref for OperandRef<'_> {
    type Target = Mesh;
    fn deref(&self) -> &Mesh {
        match self {
            OperandRef::Cage(m) => m,
            OperandRef::Evaluated(m) => m,
        }
    }
}
