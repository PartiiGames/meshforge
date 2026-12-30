//! Random sequences of commands on objects with live remesh, skin and
//! decimate stages, under limits small enough that many are refused.
//!
//! Every command is checked for all that must hold after one (see
//! [`play`]), applied directly and as JSON side by side. A failure prints its seed, the shortest sequence that began
//! with that failure, and the few commands of it that are enough.
//! `MESHFORGE_LIVE_SEQUENCES` runs more of them, `MESHFORGE_LIVE_SEED`
//! starts elsewhere.
//!
//! Run on three older versions of this code (2,000 sequences on two of
//! them), it found by itself: stacks over `max_faces` and live stages over
//! the total when the last live stage goes, limits that stayed after a
//! refusal, and a refused command that made a later `restore` an undo step
//! (each in 1 to 20 sequences). It did NOT find three faults of taking a
//! command back, which need more things at once than it brings together: an
//! operand of the refused state that stayed bound, and a rollback that
//! itself was cut or refused by a limit. Only the tests written for these in
//! `tests_remesh.rs` cover them: `operands_are_put_back_after_*`,
//! `an_array_over_the_limit_is_put_back_whole` and
//! `refused_steps_forward_are_all_taken_back`.

use super::{Mesh, Session};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// What went wrong: a short kind, and the details.
type Fault = (&'static str, String);

/// Random numbers, and what one sequence is made of.
struct Rng {
    state: u64,
    /// Kinds of modifiers and commands this sequence uses, about half of
    /// all: a fault that needs a few of them together shows up far more
    /// often than when every sequence has a little of everything.
    modifiers: Vec<usize>,
    commands: Vec<usize>,
    /// What it is about: 0 objects that read each other and a curve that
    /// changes, 1 steps back and forth, else nothing in particular.
    about: usize,
    /// The objects there are.
    on: Vec<String>,
}

impl Rng {
    fn new(seed: u64) -> Self {
        // SplitMix64, so that neighbouring seeds share nothing.
        let mut z = seed.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mut r = Rng {
            state: (z ^ (z >> 27)) | 1,
            modifiers: Vec::new(),
            commands: Vec::new(),
            about: 0,
            on: Vec::new(),
        };
        while r.modifiers.is_empty() {
            r.modifiers = (0..16).filter(|_| r.below(2) == 0).collect();
        }
        r.about = r.below(3);
        // Stacks and limits change in every sequence.
        let always: &[usize] = match r.about {
            0 => &[0, 4, 5, 18, 19, 20, 28, 29],
            1 => &[0, 4, 5, 22, 23, 24, 25, 28, 29],
            _ => &[0, 4, 5, 28],
        };
        r.commands = (0..32)
            .filter(|k| always.contains(k) || r.below(2) == 0)
            .collect();
        r
    }
    fn below(&mut self, n: usize) -> usize {
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        ((self.state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % n as u64) as usize
    }
    fn of<T: Clone>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())].clone()
    }

    /// A name for a new object: one of four that is not taken, if any.
    fn free(&mut self, taken: &[String]) -> &'static str {
        let mut names = vec!["a", "b", "c", "d"];
        names.retain(|n| !taken.iter().any(|t| t == n));
        names.push("a");
        self.of(&names)
    }

    fn path(&mut self) -> Value {
        json!([{"points":[[0,0,0],[self.of(&[0.3, 1.0, 3.0]),self.of(&[0.1, 1.0]),0]]}])
    }

    fn modifier(&mut self) -> Value {
        let on = self.on.clone();
        let other = self.of(&on);
        let kinds = self.modifiers.clone();
        match self.of(&kinds) {
            0..=2 => json!({"type":"remesh","voxel_size":self.of(&[0.05, 0.1, 0.25])}),
            3 => {
                json!({"type":"skin","points":[[0,0,0],[self.of(&[0.5, 1.0, 3.0]),0,0]],"radius":0.3})
            }
            4..=6 => json!({"type":"decimate","ratio":self.of(&[0.02, 0.3, 1.0])}),
            7..=9 => {
                // Now and then copies out of the coordinate range.
                let step = self.of(&[0.3, 2.0, 2.0, 2e8]);
                json!({"type":"array","count":self.of(&[2, 8, 30]),"offset":[step,0,0]})
            }
            10 => json!({"type":"subdivide","levels":1 + self.below(3)}),
            11 | 12 => json!({"type":"curve_deform","curve":"p","stretch":true,"bounds":true}),
            13 | 14 => json!({"type":"shrinkwrap","target":other}),
            _ => json!({"type":"smooth"}),
        }
    }

    fn modifiers(&mut self) -> Value {
        let mut all: Vec<Value> = (0..1 + self.below(4)).map(|_| self.modifier()).collect();
        // Often an object that reads two others, which may read the same
        // curve again: a change of it then reaches the object by two ways.
        let often = if self.about == 0 { 2 } else { 6 };
        if self.below(often) == 0 {
            let on = self.on.clone();
            let at = self.below(all.len() + 1);
            all.insert(at, json!({"type":"shrinkwrap","target":self.of(&on)}));
        }
        if self.below(often) == 0 {
            let curve = json!({"type":"curve_deform","curve":"p","stretch":true,"bounds":true});
            all.insert(0, curve);
        }
        json!(all)
    }

    fn command(&mut self, s: &Session) -> Value {
        let mut on: Vec<String> = s.objects().iter().map(|o| o.name.clone()).collect();
        on.retain(|n| n != "p");
        self.on = on.clone();
        if on.len() < 2 || (on.len() < 4 && self.below(12) == 0) {
            let new = self.free(&on);
            return match self.below(3) {
                0 => json!({"op":"create_primitive","kind":"cube","name":new,"size":0.4}),
                n => json!({"op":"create_primitive","kind":"uv_sphere","name":new,"radius":0.3,
                    "segments":8 * n,"rings":4 * n}),
            };
        }
        let o = self.of(&on);
        let stack = s.object(&o).map_or(0, |o| o.modifiers.len());
        // Now and then one past the end.
        let past = self.below(8) == 0 || stack == 0;
        let i = self.below(stack + usize::from(past));
        let kinds = self.commands.clone();
        let kind = match self.of(&kinds) {
            // (These need an entry.)
            9..=15 if stack == 0 => 4,
            k => k,
        };
        match kind {
            0..=3 => {
                json!({"op":"add_modifier","object":o,"index":self.below(stack + 1),"modifier":self.modifier()})
            }
            4..=8 => json!({"op":"set_modifiers","object":o,"modifiers":self.modifiers()}),
            9 => json!({"op":"set_modifier","object":o,"index":i,"enabled":self.below(3) == 0}),
            10 => json!({"op":"set_modifier","object":o,"index":i,"modifier":self.modifier()}),
            11 | 12 => json!({"op":"remove_modifier","object":o,"index":i}),
            13 => {
                json!({"op":"move_modifier","object":o,"from":i,"to":self.below(stack.max(1))})
            }
            14 => json!({"op":"apply_modifier","object":o,"index":i}),
            15 => json!({"op":"apply_modifier","object":o,"all":true}),
            16 => json!({"op":"subdivide","object":o,"levels":1}),
            17 => {
                json!({"op":"transform","object":o,"target":"object","scale":self.of(&[0.4, 1.5, 3.0])})
            }
            18..=20 => json!({"op":"curve_edit","object":"p","splines":self.path()}),
            21 => match self.below(3) {
                0 => json!({"op":"delete_object","object":o}),
                1 => {
                    json!({"op":"duplicate","object":o,"name":self.free(&on),"linked":self.below(3) == 0})
                }
                _ => json!({"op":"rename_object","object":o,"name":self.free(&on)}),
            },
            22..=24 => json!({"op":"undo","steps":1 + self.below(3)}),
            25 => json!({"op":"redo","steps":1 + self.below(3)}),
            26 => json!({"op":"checkpoint","name":"cp"}),
            27 => json!({"op":"restore","name":"cp"}),
            28 | 29 => {
                let mut c = json!({"op":"set_limits"});
                if self.below(2) == 0 {
                    c["max_faces"] = json!(match self.below(6) {
                        0 => 300,
                        1 => 3000,
                        2 => 20_000,
                        // About what one of the objects has now.
                        _ => {
                            let n = s.object(&o).map_or(0, |o| o.evaluated().num_faces());
                            (n + self.of(&[0, 20, 200])).saturating_sub(10).max(1)
                        }
                    });
                } else {
                    // Little room, or a lot.
                    let room = self.of(&[0, 50, 100, 500, 40_000]);
                    c["max_total_faces"] = json!(s.total_faces().max(1) + room);
                }
                c
            }
            _ => json!({"batch": s.batch_step.is_none()}),
        }
    }
}

/// All a refused command must leave as it was.
#[derive(PartialEq)]
struct State {
    /// Name, cage, evaluated mesh, stack, stage limit.
    objects: Vec<(String, Mesh, Mesh, Value, Option<usize>)>,
    skeletons: usize,
    limits: Value,
    /// Label and number of items of each step.
    history: Vec<(String, usize)>,
    /// Steps to undo and redo, checkpoints.
    counts: [usize; 3],
    total: u64,
    /// What each step of the history is taken to hold, and all together.
    bytes: (Vec<usize>, usize),
}

fn state(s: &Session) -> State {
    let objects = s.objects.iter().map(|o| {
        let m = serde_json::to_value(o.modifiers.entries()).unwrap();
        let limit = o.modifiers.face_limit();
        (
            o.name.clone(),
            o.mesh.clone(),
            (*o.evaluated()).clone(),
            m,
            limit,
        )
    });
    let steps = || s.undo.iter().chain(&s.redo);
    State {
        objects: objects.collect(),
        skeletons: s.skeletons.len(),
        limits: json!([
            s.max_faces(),
            s.max_total_faces(),
            format!("{:?}", s.opts.default_reply)
        ]),
        history: steps().map(|e| (e.label.clone(), e.items.len())).collect(),
        counts: [s.undo.len(), s.redo.len(), s.checkpoints.len()],
        total: s.total_faces(),
        bytes: (steps().map(|e| e.bytes).collect(), s.history_bytes),
    }
}

/// Which part of the state differs.
fn difference(a: &State, b: &State) -> String {
    let mut out = Vec::new();
    for (x, y) in a.objects.iter().zip(&b.objects) {
        let (n, m) = (x.2.num_faces(), y.2.num_faces());
        for (same, what) in [
            (x.0 == y.0, "name"),
            (x.1 == y.1, "cage"),
            (x.2 == y.2, "evaluated mesh"),
            (x.3 == y.3, "stack"),
            (x.4 == y.4, "stage limit"),
        ] {
            if !same {
                out.push(format!(
                    "{what} of '{}' ({n}, now {m} faces, limits {:?}, {:?})",
                    x.0, x.4, y.4
                ));
            }
        }
    }
    for (same, what) in [
        (a.objects.len() == b.objects.len(), "number of objects"),
        (a.skeletons == b.skeletons, "skeletons"),
        (a.limits == b.limits, "limits"),
        (a.history == b.history, "history"),
        (a.counts == b.counts, "counts"),
        (a.total == b.total, "total"),
        (a.bytes == b.bytes, "bytes of the history"),
    ] {
        if !same {
            out.push(what.into());
        }
    }
    out.join(", ")
}

/// Live, evaluated faces, faces of the cage, by name.
fn sizes(s: &Session) -> BTreeMap<String, (bool, usize, usize)> {
    let one = |o: &super::SessionObject| {
        (
            o.modifiers.needs_face_limit(),
            o.evaluated().num_faces(),
            o.mesh.num_faces(),
        )
    };
    s.objects.iter().map(|o| (o.name.clone(), one(o))).collect()
}

fn start() -> Session {
    let mut s = Session::with_options(super::SessionOptions {
        batch_undo_step: true,
        max_faces: 3000,
        max_total_faces: 6000,
        ..Default::default()
    });
    let p = json!({"op":"curve_create","name":"p","splines":[{"points":[[0,0,0],[1,0,0]]}]});
    apply(&mut s, &p).unwrap();
    s
}

/// `Err`: code and limit kind of the refusal.
fn apply(s: &mut Session, c: &Value) -> Result<(), String> {
    if let Some(on) = c.get("batch") {
        // As `apply_json` runs a batch, with checks between its commands.
        s.batch_step = (on == true).then_some(false);
        return Ok(());
    }
    let c = super::Command::from_json(c).map_err(|e| format!("parse {e}"))?;
    let Err(e) = s.apply(c) else { return Ok(()) };
    Err(short(&super::error_json(&e)))
}

/// The same through `apply_json`, which holds every object while it runs:
/// each edit works on a copy there, and on the object itself in [`apply`].
fn apply_as_json(s: &mut Session, c: &Value) -> Result<(), String> {
    if c.get("batch").is_some() {
        return apply(s, c);
    }
    let r: Value = serde_json::from_str(&s.apply_json(&c.to_string())).unwrap();
    if r["ok"] == true {
        return Ok(());
    }
    Err(short(&r["error"]))
}

fn short(e: &Value) -> String {
    let kind = e["limit_kind"].as_str().or(e["field"].as_str());
    format!(
        "{} {}",
        e["code"].as_str().unwrap_or("?"),
        kind.unwrap_or("")
    )
}

/// Runs `c` and checks what must hold after every command. `Ok(Some(_))`:
/// it was refused, which is fine. `twin` gets the same commands as JSON and
/// must always be in the same state.
fn play(s: &mut Session, twin: &mut Session, c: &Value) -> Result<Option<String>, Fault> {
    let (was, before) = (state(s), sizes(s));
    let live = |b: &BTreeMap<String, (bool, usize, usize)>| -> usize {
        b.values().filter(|x| x.0).map(|x| x.1).sum()
    };
    let refused = apply(s, c).err();
    if let Some(e) = &refused {
        // It ends a batch.
        s.batch_step = None;
        let now = state(s);
        if now != was {
            return Err((
                "a refused command left something behind",
                format!("{e}: {}", difference(&was, &now)),
            ));
        }
    }
    let as_json = apply_as_json(twin, c).err();
    if as_json.is_some() {
        twin.batch_step = None;
    }
    let (now, mut other) = (state(s), state(twin));
    // (Sizes in the history depend on what was shared when.)
    other.bytes = now.bytes.clone();
    if as_json != refused || now != other {
        let text = format!("{refused:?}, {as_json:?}: {}", difference(&now, &other));
        return Err(("apply and apply_json differ", text));
    }
    // One that changes nothing runs the same checks as any other.
    let none = json!({"op":"list_checkpoints"});
    if let Err(e) = apply(s, &none) {
        return Err((
            "the next command is refused",
            format!("{e}, after {refused:?}"),
        ));
    }
    let now = state(s);
    if refused.is_some() && now != was {
        return Err((
            "a refused command shows at the next one",
            difference(&was, &now),
        ));
    }
    let max = s.max_faces() as usize;
    let after = sizes(s);
    let mut lost = false;
    for (o, (name, &(is_live, n, cage))) in s.objects.iter().zip(sizes_in_order(s, &after)) {
        // (Not when a step back over a rename gave its name to another.)
        let moved = before.values().any(|b| !b.0 && b.1 == n);
        let was_live = before.get(name).is_some_and(|b| b.0) && !moved;
        lost |= was_live && !is_live;
        // (An input over a lowered limit passes through.)
        if n > max && n > cage && (is_live || was_live) {
            return Err(("a stack is over max_faces", format!("'{name}': {n} faces")));
        }
        let limited = is_live || o.modifiers.has_operands();
        if o.modifiers.face_limit() != limited.then_some(max) {
            return Err((
                "a wrong stage limit",
                format!("'{name}': {:?}", o.modifiers.face_limit()),
            ));
        }
    }
    let (total, limit) = (s.total_faces(), s.max_total_faces());
    if total > limit && total > was.total && (lost || live(&after) > live(&before)) {
        return Err((
            "live stages went over max_total_faces",
            format!("{total} of {limit}"),
        ));
    }
    Ok(refused)
}

fn sizes_in_order<'a>(
    s: &Session,
    of: &'a BTreeMap<String, (bool, usize, usize)>,
) -> Vec<(&'a String, &'a (bool, usize, usize))> {
    s.objects
        .iter()
        .map(|o| of.get_key_value(&o.name).unwrap())
        .collect()
}

/// The commands that were accepted, run again, make the same scene.
fn replay(s: &Session, accepted: &[Value]) -> Result<(), Fault> {
    let mut again = start();
    for c in accepted {
        if let Err(e) = apply(&mut again, c) {
            return Err(("the replay is refused", format!("{e}: {c}")));
        }
    }
    let (mut a, b) = (state(s), state(&again));
    // What is shared with a checkpoint may differ: not part of the scene.
    a.bytes = b.bytes.clone();
    if a != b {
        return Err(("the replay differs", difference(&a, &b)));
    }
    Ok(())
}

/// The first fault of a fixed sequence, and how many commands it took.
fn faults(commands: &[Value]) -> Option<(usize, Fault)> {
    let (mut s, mut twin, mut accepted) = (start(), start(), Vec::new());
    for (i, c) in commands.iter().enumerate() {
        match play(&mut s, &mut twin, c) {
            Err(f) => return Some((i + 1, f)),
            Ok(None) => accepted.push(c.clone()),
            Ok(Some(_)) => accepted.push(json!({"batch":false})),
        }
    }
    replay(&s, &accepted).err().map(|f| (commands.len(), f))
}

fn env(name: &str, or: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(or)
}

#[test]
fn random_sequences_keep_live_stages_in_their_limits() {
    let first = env("MESHFORGE_LIVE_SEED", 0);
    let count = env("MESHFORGE_LIVE_SEQUENCES", 200);
    let start_time = std::time::Instant::now();
    let mut refusals = BTreeMap::<String, usize>::new();
    let mut good = 0;
    // By kind: how many failed so, seed, commands and details of the
    // shortest, and how many sequences it took to find the first.
    let mut bad = BTreeMap::<&str, (usize, u64, Vec<Value>, String, u64)>::new();
    for seed in first..first + count {
        let mut r = Rng::new(seed);
        let (mut s, mut twin) = (start(), start());
        let (mut commands, mut accepted) = (Vec::new(), Vec::new());
        let mut fault = None;
        for _ in 0..30 {
            let c = r.command(&s);
            commands.push(c.clone());
            match play(&mut s, &mut twin, &c) {
                Err(f) => {
                    fault = Some(f);
                    break;
                }
                Ok(None) => {
                    good += 1;
                    accepted.push(c);
                }
                Ok(Some(e)) => {
                    *refusals.entry(e).or_default() += 1;
                    accepted.push(json!({"batch":false}));
                }
            }
        }
        if let Some((kind, text)) = fault.or_else(|| replay(&s, &accepted).err()) {
            let b = bad.entry(kind).or_insert((
                0,
                seed,
                commands.clone(),
                text.clone(),
                seed - first + 1,
            ));
            b.0 += 1;
            if commands.len() < b.2.len() {
                (b.1, b.2, b.3) = (seed, commands, text);
            }
        }
    }
    println!(
        "{count} sequences in {:?}: {good} commands accepted; refused: {refusals:?}",
        start_time.elapsed()
    );
    let mut report = String::new();
    for (kind, (n, seed, commands, text, needed)) in &bad {
        // Which of the commands are enough: drop one after the other.
        let mut few = commands.clone();
        let mut i = few.len();
        while i > 0 {
            i -= 1;
            let mut less = few.clone();
            less.remove(i);
            if faults(&less).is_some_and(|(_, f)| f.0 == *kind) {
                few = less;
            }
        }
        report += &format!(
            "\n{n} of {count} sequences (the first is number {needed}): {kind}; shortest: seed {seed}, {} commands: {text}\n",
            commands.len()
        );
        for c in commands {
            report += &format!("  {} {c}\n", if few.contains(c) { '*' } else { ' ' });
        }
    }
    assert!(bad.is_empty(), "{report}(* is enough)");
    // The limits must have been reached in every way.
    if cfg!(feature = "decimate") && count >= 200 {
        let least = [
            "budget_exceeded total",
            "budget_exceeded object",
            "invalid_argument result",
        ];
        for e in least {
            assert!(refusals.get(e).is_some_and(|&n| n > 3), "{e}: {refusals:?}");
        }
        assert!(good > 1500, "{good}");
    }
}
