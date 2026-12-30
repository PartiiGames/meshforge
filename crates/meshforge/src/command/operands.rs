//! Modifier operands in a session: each `boolean` modifier names another
//! object (`with`), each `shrinkwrap` modifier one (`target`), each
//! `curve_deform` modifier a curve object (`curve`), and reads
//! that object's evaluated mesh (its own modifiers included). The session binds the names after every command
//! (and after undo/redo), operands before the objects that use them, so a
//! moved or edited operand shows in the host's evaluated mesh at once and
//! nothing is baked into the host's cage.
//!
//! Rules:
//! - `add_modifier`, `set_modifier` and `set_modifiers` refuse a boolean or
//!   shrinkwrap entry they add (or whose `with` / `target` they change)
//!   when it names the object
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
    /// The count of live operands read so far.
    tally: Option<super::budget::Tally>,
    /// Why the command must be refused, if it must.
    pub stop: Stop,
}

/// Why binding found that the command must be refused.
#[derive(Clone, Copy, Default)]
pub(super) struct Stop {
    /// Live operands took the session to this many faces, over
    /// `max_total_faces`; binding stopped there.
    pub over: Option<u64>,
    /// Without its last live stage a stack would have this many faces, over
    /// `max_faces`; it keeps its stage limit.
    pub left: Option<u64>,
}

/// Faces and triangles of `m`.
pub(super) fn face_tris(m: &Mesh) -> (u64, u64) {
    let tris: usize = m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum();
    (m.num_faces() as u64, tris as u64)
}

/// One operand name of a host before binding: a fixed reason (with a code
/// for the host's stamp) or an object index and its state stamp.
enum Candidate {
    /// The code, the stamp of what the reason was found on
    /// ([`Session::reason_stamp`]), the reason.
    Fixed(u64, u64, String),
    Mesh(usize, u64),
    /// A curve object (never over a size limit).
    Curve(usize, u64),
}

/// The source stamp of a binding to a name no object has.
const NO_OPERAND: u64 = 0x6e6f_6e65;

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
    pub(super) fn name_index(&self) -> HashMap<&str, usize> {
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
        // An object whose last boolean was removed drops its stage limit
        // (the limit belongs to hosts, and to stacks that can outgrow the
        // estimate made from their base).
        let limit = self.max_faces().min(usize::MAX as u64) as usize;
        let mut hosts = false;
        for o in &self.objects {
            if o.modifiers.has_operands() {
                hosts = true;
                continue;
            }
            // (`as_070`: see `operand_now`.)
            if !self.as_070() {
                o.modifiers.retain_operands();
            }
            if !self.fits_without_live(o, &mut out) {
                continue;
            } else if o.modifiers.needs_face_limit() {
                if o.modifiers.set_face_limit(Some(limit)) {
                    out.changed.push(o.name.clone());
                }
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
        // Hosts' sizes can still change, so they are left out of this count:
        // it is never more than the session will have.
        out.tally = self.tally(|o| !o.modifiers.has_operands());
        for i in Self::bind_order(&edges) {
            self.bind_one(i, &index, &edges, &mut out);
            if out.stop.over.is_some() {
                return out;
            }
        }
        for o in self.objects.iter().filter(|o| o.modifiers.has_operands()) {
            self.fits_without_live(o, &mut out);
        }
        out
    }

    /// False when `o` lost its last live stage and what is left of its stack
    /// would be over `max_faces` on the mesh it has now: only the stage
    /// limit held it back, so that stays until the refused command is taken
    /// back. Always true without a running command (`self.live`).
    fn fits_without_live(&self, o: &SessionObject, out: &mut Bound) -> bool {
        if !self.lost_live(o) {
            return true;
        }
        let faces = self.stack_prediction(&o.mesh, o.modifiers.entries(), &o.modifiers).faces;
        let fits = faces <= self.max_faces() || faces <= o.mesh.num_faces() as u64;
        if !fits {
            out.stop.left = Some(faces);
        }
        fits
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
    /// limit, its own bindings and the rule for triangles.
    pub(super) fn operand_stamp(&self, j: usize) -> u64 {
        Self::state_stamp(&self.objects[j])
    }

    /// [`operand_stamp`](Self::operand_stamp) of an object.
    pub(super) fn state_stamp(o: &SessionObject) -> u64 {
        Self::state_stamp_at(o, o.gen.now)
    }

    fn state_stamp_at(o: &SessionObject, gen: u64) -> u64 {
        let mut h = mix(0x6d66_6f70, gen);
        // Its stage limit changes what its stack makes (a nested host).
        h = mix(h, o.modifiers.face_limit().map_or(0, |l| l as u64 + 1));
        for n in o.modifiers.operand_names() {
            h = mix(h, o.modifiers.operand_key(n).unwrap_or(0));
        }
        if crate::mesh::triangles::Rule::here().is_old() {
            h = mix(h, 1);
        }
        h.max(1)
    }

    /// A stamp of an object that is refused as an operand for what it is,
    /// not for its size. Without its bindings: in a cycle they come and go
    /// while the cycle is bound.
    fn reason_stamp(o: &SessionObject) -> u64 {
        Self::reason_stamp_at(o.gen.now)
    }

    fn reason_stamp_at(gen: u64) -> u64 {
        mix(0x7768_7900, gen).max(1)
    }

    /// Whether binding `b`, made from `source`, is what `o` (`None`: no
    /// object of that name) gives as an operand now.
    fn is_current(b: &Operand, source: Option<u64>, o: Option<&SessionObject>) -> bool {
        let Some(o) = o else {
            return source == Some(NO_OPERAND);
        };
        let at = |gen: u64| {
            source == Some(Self::state_stamp_at(o, gen))
                || matches!(b, Operand::Unavailable(_)) && source == Some(Self::reason_stamp_at(gen))
        };
        at(o.gen.now) || o.gen.linked != 0 && at(o.gen.linked)
    }

    /// Faces and triangles that operand `name` brings into a stack of the
    /// object whose stack is `bound` now; `None` when its stage passes its
    /// input through. The one way to judge a size by a binding: bindings
    /// are derived, and one can be left from an earlier state (its entry
    /// was removed, the operand edited since). So it counts only if it was
    /// made from the operand as it is now; otherwise the operand itself is
    /// read. `at`: the operand's index, if there is one.
    pub(super) fn operand_now(
        &self,
        bound: &crate::modifiers::ModifierStack,
        name: &str,
        at: Option<usize>,
    ) -> Option<(u64, u64)> {
        let o = at.map(|j| &*self.objects[j]);
        let current = |b: &Operand| {
            // A reason is about the stack it was found for, so not about
            // an entry that is new in it.
            let about_it = !matches!(b, Operand::Unavailable(_)) || bound.operand_names().contains(&name);
            // (A log of 0.7.0 holds what its budgets accepted, and they took
            // any binding they found.)
            self.as_070() || about_it && Self::is_current(b, bound.operand_source(name), o)
        };
        match bound.bound_operand(name).filter(current) {
            Some(Operand::Mesh(m)) => Some(face_tris(&m)),
            // A curve deform moves vertices only.
            Some(Operand::Curve(_)) => Some((0, 0)),
            Some(Operand::Unavailable(_)) => None,
            None => self.operand_mesh(at?).map(|m| face_tris(&m)),
        }
    }

    /// Whether every binding is the one the session as it is now asks for:
    /// none without an entry, each made from its operand's present state.
    #[cfg(test)]
    pub(super) fn bindings_are_current(&self) -> bool {
        let index = self.name_index();
        self.objects.iter().all(|o| {
            let names = o.modifiers.operand_names();
            o.modifiers.num_bound() == names.len()
                && names.iter().all(|n| {
                    let b = o.modifiers.bound_operand(n);
                    let now = index.get(n).map(|&j| &*self.objects[j]);
                    b.is_some_and(|b| Self::is_current(&b, o.modifiers.operand_source(n), now))
                })
        })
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
        let mut hs = mix(mix(0x686f_7374, host.gen.now), limit);
        let mut cands: Vec<Candidate> = Vec::with_capacity(names.len());
        for name in names.iter().copied() {
            let c = match index.get(name).copied() {
                None => Candidate::Fixed(
                    1,
                    NO_OPERAND,
                    format!(
                        "operand '{name}' does not exist (deleted or renamed?); the stage passed its input through"
                    ),
                ),
                Some(j) if Self::operand_reaches(edges, j, i) => Candidate::Fixed(
                    2,
                    Self::reason_stamp(&self.objects[j]),
                    format!(
                        "operand '{name}' uses '{}' through its own boolean or shrinkwrap modifiers (a cycle); the stage passed its input through",
                        host.name
                    ),
                ),
                Some(j) if self.objects[j].hair.is_some() => Candidate::Fixed(
                    3,
                    Self::reason_stamp(&self.objects[j]),
                    format!(
                        "operand '{name}' is a hair object (strands, no faces); the stage passed its input through"
                    ),
                ),
                Some(j) if self.objects[j].curve.is_some() => {
                    Candidate::Curve(j, self.operand_stamp(j))
                }
                Some(j)
                    if self.objects[j].is_node_only()
                        || matches!(self.objects[j].shared(), Some((_, Some(_)))) =>
                {
                    Candidate::Fixed(
                        4,
                        Self::reason_stamp(&self.objects[j]),
                        format!(
                            "operand '{name}' has no mesh of its own ({}); the stage passed its input through",
                            self.objects[j].content().kind()
                        ),
                    )
                }
                Some(j) => Candidate::Mesh(j, self.operand_stamp(j)),
            };
            hs = mix(
                hs,
                match &c {
                    Candidate::Fixed(code, st, _) => mix(*code, *st),
                    Candidate::Mesh(_, st) | Candidate::Curve(_, st) => *st,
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
        // Not bound until the end: a stop half way must not pass for done.
        host.modifiers.set_bind_stamp(0);
        let mut accepted: Vec<(&str, (u64, u64))> = Vec::new();
        for (name, c) in names.iter().copied().zip(cands) {
            let (j, stamp) = match c {
                Candidate::Fixed(_, stamp, why) => {
                    any |= host.modifiers.set_operand_from(
                        name,
                        Operand::Unavailable(why),
                        stamp,
                    );
                    continue;
                }
                Candidate::Curve(j, stamp) => {
                    if host.modifiers.operand_source(name) != Some(stamp) {
                        if let Some(c) = &self.objects[j].curve {
                            any |= host.modifiers.set_operand_from(
                                name,
                                Operand::Curve(c.clone()),
                                stamp,
                            );
                        }
                    }
                    continue;
                }
                Candidate::Mesh(j, stamp) => (j, stamp),
            };
            if let Some(t) = &mut out.tally {
                if self.count_live(t, j) {
                    out.stop.over = Some(t.total);
                    return;
                }
            }
            let mesh = self.read_operand(host, name, j, stamp);
            let ft = face_tris(&mesh);
            match Self::operand_fits(host, &accepted, name, ft, limit) {
                Ok(()) => {
                    accepted.push((name, ft));
                    any |= host
                        .modifiers
                        .set_operand_from(name, Operand::Mesh(mesh), stamp);
                }
                Err(est) => {
                    let why = refusal(name, &host.name, est, limit);
                    let changed = host.modifiers.set_operand_from(
                        name,
                        Operand::Unavailable(why.clone()),
                        stamp,
                    );
                    if changed {
                        out.warnings.push(why);
                    }
                    any |= changed;
                }
            }
        }
        host.modifiers.set_bind_stamp(hs);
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
            let mesh = o.one_copy().unwrap_or(std::borrow::Cow::Borrowed(&o.mesh));
            if let Some(m) = bound {
                if host.modifiers.operand_key(name) == Some(mesh_content_hash(&mesh)) {
                    return m;
                }
            }
            Arc::new(mesh.into_owned())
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

    /// Checks the boolean entries the command adds or changes in
    /// `entries`, the proposed stack of object `idx` (`fresh(i)`: entry `i`
    /// is one of them): `with` names another existing mesh object, and
    /// the entry closes no cycle. Entries already in the stack are not
    /// checked again (one whose operand was deleted stays a stage error),
    /// so a stack read back with `query` can always be set again.
    /// `field(i)` names entry `i`'s field prefix in errors (e.g.
    /// `"modifier"`, `"modifiers[2]"`).
    #[inline(never)]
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
            .any(|(k, e)| fresh(k) && e.kind.operand_name().is_some())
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
                .filter(|o| o.name != *me && o.hair.is_none() && o.curve.is_none())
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
            let (Some(with), Some(key)) = (e.kind.operand_name(), e.kind.operand_field()) else {
                continue;
            };
            if !fresh(k) {
                continue;
            }
            let boolean = matches!(e.kind, ModifierKind::Boolean { .. });
            let follows = matches!(e.kind, ModifierKind::CurveDeform(_));
            let f = format!("{}.{key}", field(k));
            if with == me {
                return Err(CommandError::invalid_with(
                    &f,
                    if boolean {
                        format!("'{me}' cannot be its own boolean operand")
                    } else {
                        format!("'{me}' cannot be its own shrinkwrap target")
                    },
                    others(),
                    if boolean {
                        "make the cutter a separate object (create_primitive or duplicate), then name it in with"
                    } else {
                        "name the object to wrap onto (another object), e.g. the body under a garment"
                    },
                ));
            }
            if follows {
                // Only a curve object, which has no modifiers: no cycle.
                self.curve_named(&f, with)?;
                continue;
            }
            let Some(&j) = index.get(with) else {
                return Err(CommandError::invalid_with(
                    &f,
                    format!("no object named '{with}'"),
                    others(),
                    if boolean {
                        "create the operand object first, then add the modifier"
                    } else {
                        "create or import the target object first, then add the modifier"
                    },
                ));
            };
            if self.objects[j].curve.is_some() {
                return Err(CommandError::invalid_with(
                    &f,
                    format!("'{with}' is a curve object (no faces)"),
                    others(),
                    "make a mesh of it first with curve_to_mesh, and name that",
                ));
            }
            if self.objects[j].hair.is_some() {
                return Err(CommandError::invalid_with(
                    &f,
                    format!("'{with}' is a hair object (strands, no faces)"),
                    others(),
                    if boolean {
                        "a boolean operand must be a closed mesh"
                    } else {
                        "a shrinkwrap target must be a mesh object"
                    },
                ));
            }
            mine.push((j, f));
        }
        // The proposed stack's operands (kept entries too: a new entry
        // may close a cycle through them).
        edges[idx] = entries
            .iter()
            .filter_map(|e| e.kind.operand_name().and_then(|w| index.get(w).copied()))
            .collect();
        for (j, f) in &mine {
            if Self::operand_reaches(&edges, *j, idx) {
                return Err(CommandError::invalid_with(
                    f,
                    format!(
                        "'{}' already uses '{me}' through its boolean or shrinkwrap modifiers, so this would be a cycle",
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
                if let Some(with) = e.kind.operand_name_mut() {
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
                if e.kind.operand_name() == Some(name) {
                    out.push(format!(
                        "'{}' modifier {i} ({}) used '{name}'; it now passes its input through (remove_modifier, or set_modifier with another {})",
                        o.name,
                        crate::modifiers::Modifier::type_name(&e.kind),
                        match e.kind {
                            ModifierKind::Boolean { .. } => "operand",
                            ModifierKind::CurveDeform(_) => "curve",
                            _ => "target",
                        }
                    ));
                }
            }
        }
        out
    }

    /// The evaluated mesh of operand `name` for face budgets (`None`: no
    /// such mesh object). Borrowed when the object has no modifiers.
    fn operand_mesh(&self, j: usize) -> Option<OperandRef<'_>> {
        let o = &self.objects[j];
        if o.hair.is_some() || o.curve.is_some() {
            None
        } else if o.modifiers.is_empty() {
            Some(OperandRef::Cage(o.stored_mesh()))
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
