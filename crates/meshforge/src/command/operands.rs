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
//!   `max_faces` is not read (the stage reports it; the reply warns once,
//!   undo and redo again), so an edit of the operand cannot grow the host
//!   past the budget. Every host stack also gets `max_faces` as its hard
//!   stage limit ([`crate::modifiers::ModifierStack::set_face_limit`]),
//!   which catches what the estimate misses (the reply warns about each
//!   stage it refuses); an object without operands has no limit.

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
    /// How much the rebound hosts' predicted sizes grew together (negative:
    /// shrank).
    pub grew: i128,
    /// Hosts one of whose operands grew (more faces than its previous
    /// binding, or newly refused for size).
    pub grown: Vec<String>,
}

/// Faces and triangles of `m`.
pub(super) fn face_tris(m: &Mesh) -> (u64, u64) {
    let tris: usize = m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum();
    (m.num_faces() as u64, tris as u64)
}

/// One operand name of a host before binding: a fixed reason (with a code
/// for the host's stamp) or an object index and its state stamp.
enum Candidate {
    Fixed(u64, String),
    Mesh(usize, u64),
}

/// Text every size refusal contains (see [`refusal`]).
const SIZE_MARK: &str = "over max_faces";

fn refusal(name: &str, host: &str, est: u64, limit: u64) -> String {
    format!(
        "operand '{name}' would take '{host}' to about {est} faces, {SIZE_MARK} {limit}; the stage passed its input through (lower the operand's detail, or raise max_faces with set_limits)"
    )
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
        for n in &out.grown {
            if !self.grown.contains(n) {
                self.grown.push(n.clone());
            }
        }
        for n in &out.changed {
            if !self.rebound.contains(n) {
                self.rebound.push(n.clone());
            }
        }
        out
    }

    fn bind_all(&self) -> Bound {
        let mut out = Bound::default();
        // An object whose last boolean was removed drops its stage limit
        // (the limit belongs to hosts only).
        let mut hosts = false;
        for o in &self.objects {
            if o.modifiers.has_operands() {
                hosts = true;
            } else if o.modifiers.face_limit().is_some() {
                o.modifiers.set_face_limit(None);
                out.changed.push(o.name.clone());
            }
        }
        if !hosts {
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

    /// A stamp of object `j`'s state as an operand: its [`Gen`], its stage
    /// limit and its own bindings.
    pub(super) fn operand_stamp(&self, j: usize) -> u64 {
        let o = &self.objects[j];
        let mut h = mix(0x6d66_6f70, o.gen.0);
        // Its stage limit changes what its stack makes (a nested host).
        h = mix(h, o.modifiers.face_limit().map_or(0, |l| l as u64 + 1));
        for n in o.modifiers.operand_names() {
            h = mix(h, o.modifiers.operand_key(n).unwrap_or(0));
        }
        h.max(1)
    }

    /// Binds object `i`'s operands. The whole host is skipped when nothing
    /// its bindings depend on changed (its own state, each operand's
    /// stamp, `max_faces`: the host's [`ModifierStack::bind_stamp`]);
    /// otherwise every operand is size-checked again, in stack order,
    /// against the ones accepted before it, so growing one operand
    /// re-checks the others.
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
        let limit = self.max_faces();
        let mut any = host
            .modifiers
            .set_face_limit(Some(limit.min(usize::MAX as u64) as usize));
        host.modifiers.retain_operands();
        let names = host.modifiers.operand_names();
        let mut hs = mix(mix(0x686f_7374, host.gen.0), limit);
        let mut cands: Vec<Candidate> = Vec::with_capacity(names.len());
        for name in names.iter().copied() {
            let c = match index.get(name).copied() {
                None => Candidate::Fixed(
                    1,
                    format!(
                        "operand '{name}' does not exist (deleted or renamed?); the stage passed its input through"
                    ),
                ),
                Some(j) if Self::operand_reaches(edges, j, i) => Candidate::Fixed(
                    2,
                    format!(
                        "operand '{name}' uses '{}' through its own boolean modifiers (a cycle); the stage passed its input through",
                        host.name
                    ),
                ),
                Some(j) if self.objects[j].hair.is_some() => Candidate::Fixed(
                    3,
                    format!(
                        "operand '{name}' is a hair object (strands, no faces); the stage passed its input through"
                    ),
                ),
                Some(j) => Candidate::Mesh(j, self.operand_stamp(j)),
            };
            hs = mix(
                hs,
                match &c {
                    Candidate::Fixed(code, _) => *code,
                    Candidate::Mesh(_, st) => *st,
                },
            );
            cands.push(c);
        }
        let hs = hs.max(1);
        if host.modifiers.bind_stamp() == hs {
            if any {
                out.changed.push(host.name.clone());
            }
            return;
        }
        let before = Self::host_faces(host);
        let mut grown = false;
        let mut accepted: Vec<(&str, (u64, u64))> = Vec::new();
        for (name, c) in names.iter().copied().zip(cands) {
            let (j, stamp) = match c {
                Candidate::Fixed(_, why) => {
                    any |= host.modifiers.set_operand(name, Operand::Unavailable(why));
                    continue;
                }
                Candidate::Mesh(j, stamp) => (j, stamp),
            };
            let mesh = self.read_operand(host, name, j, stamp);
            let ft = face_tris(&mesh);
            let had = match host.modifiers.bound_operand(name) {
                Some(Operand::Mesh(m)) => m.num_faces() as u64,
                _ => 0,
            };
            grown |= ft.0 > had;
            match Self::operand_fits(host, &accepted, name, ft, limit) {
                Ok(()) => {
                    accepted.push((name, ft));
                    any |= host
                        .modifiers
                        .set_operand_from(name, Operand::Mesh(mesh), stamp);
                }
                Err(est) => {
                    let why = refusal(name, &host.name, est, limit);
                    let changed = host
                        .modifiers
                        .set_operand(name, Operand::Unavailable(why.clone()));
                    if changed {
                        out.warnings.push(why);
                        grown = true;
                    }
                    any |= changed;
                }
            }
        }
        host.modifiers.set_bind_stamp(hs);
        if grown {
            out.grown.push(host.name.clone());
        }
        if any {
            out.grew = out
                .grew
                .saturating_add(Self::host_faces(host) as i128 - before as i128);
            out.changed.push(host.name.clone());
        }
    }

    /// `host`'s predicted size with its current bindings (a refused or
    /// missing binding counts as pass-through).
    fn host_faces(host: &SessionObject) -> u64 {
        super::budget::stack_faces(&host.mesh, host.modifiers.entries(), &|n| {
            match host.modifiers.bound_operand(n) {
                Some(Operand::Mesh(m)) => Some(face_tris(&m)),
                _ => None,
            }
        })
    }

    /// Operand `j`'s evaluated mesh for `host`'s binding `name`: the bound
    /// mesh again when it was read from the same state (`stamp`) or has
    /// the same content, else read now.
    fn read_operand(&self, host: &SessionObject, name: &str, j: usize, stamp: u64) -> Arc<Mesh> {
        let bound = match host.modifiers.bound_operand(name) {
            Some(Operand::Mesh(m)) => Some(m),
            _ => None,
        };
        if let Some(m) = &bound {
            if host.modifiers.operand_source(name) == Some(stamp) {
                return m.clone();
            }
        }
        let o = &self.objects[j];
        if o.modifiers.is_empty() {
            if let Some(m) = bound {
                if host.modifiers.operand_key(name) == Some(mesh_content_hash(&o.mesh)) {
                    return m;
                }
            }
            Arc::new(o.mesh.clone())
        } else {
            o.modifiers.evaluate(&o.mesh).mesh
        }
    }

    /// The size check for binding an operand of `ft` (faces, triangles) as
    /// `name` of `host`: the host's predicted stack size (see
    /// [`super::budget::stack_faces`]) with it and the operands accepted
    /// before it, others left out. `Err` gives the estimate when it is
    /// over `limit` and more than the stack would be without this
    /// operand.
    fn operand_fits(
        host: &SessionObject,
        accepted: &[(&str, (u64, u64))],
        name: &str,
        ft: (u64, u64),
        limit: u64,
    ) -> Result<(), u64> {
        let st = host.modifiers.entries();
        let earlier = |n: &str| accepted.iter().find(|(a, _)| *a == n).map(|(_, x)| *x);
        let with = super::budget::stack_faces(&host.mesh, st, &|n| {
            if n == name {
                Some(ft)
            } else {
                earlier(n)
            }
        });
        if with <= limit {
            return Ok(());
        }
        let without = super::budget::stack_faces(&host.mesh, st, &earlier);
        if with > without {
            Err(with)
        } else {
            Ok(())
        }
    }

    /// Warnings for each operand of the objects `names` that is refused
    /// for size now (undo and redo report them again).
    pub(super) fn size_refusals(&self, names: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for n in names {
            let Some(o) = self.objects.iter().find(|o| &o.name == n) else {
                continue;
            };
            for name in o.modifiers.operand_names() {
                if let Some(Operand::Unavailable(why)) = o.modifiers.bound_operand(name) {
                    if why.contains(SIZE_MARK) {
                        out.push(why);
                    }
                }
            }
        }
        out
    }

    /// True if object `idx`, changed only through a boolean binding, keeps
    /// its result within its inputs' bounds: every enabled stage from its
    /// first boolean on is a boolean, subdivide, merge or mirror (mirror
    /// reflects through the origin, so it keeps the same range; Catmull-Clark
    /// subdivide can extrapolate slightly at valence-2 vertices, far less
    /// than the margin between the ±1e9 range and f32's reach). The
    /// coordinate check can then skip evaluating it; any other kind (array,
    /// transform, solidify, bevel, custom, kinds added later) is evaluated.
    pub(super) fn bounded_by_inputs(&self, idx: usize) -> bool {
        let st = self.objects[idx].modifiers.entries();
        let Some(first) = st
            .iter()
            .position(|e| e.enabled && matches!(e.kind, ModifierKind::Boolean { .. }))
        else {
            return false;
        };
        st[first..].iter().filter(|e| e.enabled).all(|e| {
            matches!(
                e.kind,
                ModifierKind::Boolean { .. }
                    | ModifierKind::Subdivide { .. }
                    | ModifierKind::Merge { .. }
                    | ModifierKind::Mirror { .. }
            )
        })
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
