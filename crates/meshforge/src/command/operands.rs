//! Boolean modifier operands in a session: each `boolean` modifier names
//! another object (`with`) and reads that object's evaluated mesh (its own
//! modifiers included). The session binds the names after every command
//! (and after undo/redo), operands before the objects that use them, so a
//! moved or edited operand shows in the host's evaluated mesh at once and
//! nothing is baked into the host's cage.
//!
//! Rules:
//! - `add_modifier`, `set_modifier` and `set_modifiers` refuse a boolean
//!   whose `with` is the object itself, names no object, names a hair
//!   object, or would close a cycle (`a` uses `b` and `b` uses `a`, at any
//!   depth; disabled entries count too, so enabling one never makes a
//!   cycle).
//! - `rename_object` renames the operand in every stack that uses it.
//! - Deleting an operand (or creating a cycle by naming a new object like a
//!   missing operand) does not fail: the boolean stage reports why
//!   (`modifiers.stages[i].error`) and passes its input through; the
//!   `delete_object` reply warns about each such stage.

use super::*;
use crate::modifiers::{mesh_content_hash, ModifierKind, Operand};
use std::collections::HashMap;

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
    /// mesh, operands first. A missing object, a hair object or a cycle
    /// binds the reason instead. Returns the objects whose bindings changed
    /// (their evaluated mesh may differ although they were not edited).
    pub(super) fn bind_operands(&self) -> Vec<String> {
        if !self.objects.iter().any(|o| o.modifiers.has_operands()) {
            return Vec::new();
        }
        let index = self.name_index();
        let edges = self.operand_edges(&index);
        let mut done = vec![false; self.objects.len()];
        let mut changed = Vec::new();
        for i in 0..self.objects.len() {
            self.bind_object(i, &index, &edges, &mut done, &mut changed);
        }
        changed
    }

    fn bind_object(
        &self,
        i: usize,
        index: &HashMap<&str, usize>,
        edges: &[Vec<usize>],
        done: &mut [bool],
        changed: &mut Vec<String>,
    ) {
        if std::mem::replace(&mut done[i], true) {
            return;
        }
        let host = &self.objects[i];
        if !host.modifiers.has_operands() {
            return;
        }
        host.modifiers.retain_operands();
        let mut any = false;
        for name in host.modifiers.operand_names() {
            let operand = match index.get(name).copied() {
                None => Operand::Unavailable(format!(
                    "operand '{name}' does not exist (deleted or renamed?); the stage passed its input through"
                )),
                Some(j) if Self::operand_reaches(edges, j, i) => Operand::Unavailable(format!(
                    "operand '{name}' uses '{}' through its own boolean modifiers (a cycle); the stage passed its input through",
                    host.name
                )),
                Some(j) if self.objects[j].hair.is_some() => Operand::Unavailable(format!(
                    "operand '{name}' is a hair object (strands, no faces); the stage passed its input through"
                )),
                Some(j) => {
                    // Its own operands first (no cycle reaches here).
                    self.bind_object(j, index, edges, done, changed);
                    let o = &self.objects[j];
                    if o.modifiers.is_empty() {
                        let key = mesh_content_hash(&o.mesh);
                        if host.modifiers.operand_key(name) == Some(key) {
                            continue;
                        }
                        Operand::Mesh(Arc::new(o.mesh.clone()))
                    } else {
                        Operand::Mesh(o.modifiers.evaluate(&o.mesh).mesh)
                    }
                }
            };
            any |= host.modifiers.set_operand(name, operand);
        }
        if any {
            changed.push(host.name.clone());
        }
    }

    /// Checks the boolean entries of `entries`, the proposed stack of
    /// object `idx`: `with` names another existing mesh object and adds no
    /// cycle. `field(i)` names entry `i`'s field prefix in errors (e.g.
    /// `"modifier"`, `"modifiers[2]"`).
    pub(super) fn check_boolean_entries(
        &self,
        idx: usize,
        entries: &[ModifierEntry],
        field: &dyn Fn(usize) -> String,
    ) -> Result<(), CommandError> {
        if !entries
            .iter()
            .any(|e| matches!(e.kind, ModifierKind::Boolean { .. }))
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
        edges[idx] = mine.iter().map(|(j, _)| *j).collect();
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
