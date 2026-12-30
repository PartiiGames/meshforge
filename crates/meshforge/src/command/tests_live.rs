//! Random sequences of commands on objects with live remesh, skin and
//! decimate stages, under limits small enough that many are refused.
//!
//! Every command is checked for all that must hold after one (see
//! [`play`]), applied directly and as JSON side by side. A failure prints
//! its seed, the shortest sequence that began with that failure, and the few
//! commands of it that are enough. `MESHFORGE_LIVE_SEQUENCES` runs more of
//! them, `MESHFORGE_LIVE_SEED` starts elsewhere.
//!
//! What it finds by itself, in brackets how many sequences it took to the
//! first, with that fault put back or on the version that had it: a binding
//! left from another state (1), a copy left in the history when several
//! steps back are refused (453), stacks over `max_faces` (142) and live
//! stages over the total (204) when the last live stage goes, a refused
//! command that made a later `restore` an undo step (178). (Those were
//! measured with fewer kinds of modifiers and commands.) It has NOT found a
//! rollback that itself was cut or refused by a limit in 10,000: only
//! `an_array_over_the_limit_is_put_back_whole` and
//! `refused_steps_forward_are_all_taken_back` in `tests_remesh.rs` cover
//! that. Nor does it try fonts, animations, scatter sets, or deleting the
//! curve.

use super::{MaterialInfo, Mesh, NamedSkeleton, Saved, Session, SessionObject};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// What the unlimited stacks are counted as, by name.
type Counts = Vec<(String, Option<u64>)>;
/// The commands that were accepted, and the counts after each.
type Log = Vec<(Value, Counts)>;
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
    /// changes, 1 steps back and forth, 2 edits of meshes under modifiers,
    /// else nothing in particular.
    about: usize,
    /// The objects there are.
    on: Vec<String>,
    /// Commands that come next, the last one first.
    next: Vec<Value>,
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
            next: Vec::new(),
        };
        while r.modifiers.is_empty() {
            r.modifiers = (0..24).filter(|_| r.below(2) == 0).collect();
        }
        r.about = r.below(4);
        // Stacks and limits change in every sequence.
        let always: &[usize] = match r.about {
            0 => &[0, 4, 5, 18, 19, 20, 28, 29],
            1 => &[0, 4, 5, 16, 22, 23, 24, 25, 26, 27, 28, 29],
            2 => &[0, 4, 5, 9, 16, 28, 42, 43],
            _ => &[0, 4, 5, 28],
        };
        r.commands = (0..44)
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
            15 => json!({"type":"smooth"}),
            18 => {
                json!({"type":"bevel","width":0.01,"segments":self.of(&[1, 2, 3, 8, 64])})
            }
            19 | 20 => {
                json!({"type":"bevel","width":0.01,"segments":self.of(&[1, 2, 3, 8, 64]),"angle_deg":30})
            }
            21 => json!({"type":"solidify","thickness":0.02}),
            22 => json!({"type":"wireframe","thickness":0.02}),
            // (At this time the waves are everywhere; some are steep.)
            23 => {
                let (width, narrowness) = self.of(&[(0.2, 4.0), (0.05, 40.0), (0.03, 60.0)]);
                json!({"type":"wave","height":0.3,"width":width,"narrowness":narrowness,"time":100})
            }
            _ => {
                json!({"type":"boolean","with":other,"mode":self.of(&["difference", "union"])})
            }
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

    /// What steps back over a checkpoint need: the stack of `o` changes, a
    /// checkpoint, `o` changes as a whole, a lower limit, several steps
    /// back, room again, a step back, the checkpoint.
    fn over_a_checkpoint(&mut self, o: &str, stack: usize) {
        let edit = match self.below(3) {
            0 => json!({"op":"remesh","object":o,"voxel_size":0.1}),
            1 => json!({"op":"decimate","object":o,"ratio":0.5}),
            _ => json!({"op":"subdivide","object":o,"levels":1}),
        };
        let change = match self.below(3) {
            0 if stack > 0 => json!({"op":"remove_modifier","object":o,"index":0}),
            1 => json!({"op":"set_modifiers","object":o,"modifiers":self.modifiers()}),
            _ => json!({"op":"add_modifier","object":o,"index":0,"modifier":self.modifier()}),
        };
        self.next = vec![
            json!({"op":"restore","name":"cp"}),
            json!({"op":"undo","steps":1}),
            json!({"op":"set_limits","max_faces":100_000,"max_total_faces":200_000}),
            json!({"op":"undo","steps":2 + self.below(2)}),
            json!({"op":"set_limits","max_faces":o}),
            edit,
            json!({"op":"checkpoint","name":"cp"}),
            change,
        ];
    }

    fn command(&mut self, s: &Session) -> Value {
        if let Some(mut c) = self.next.pop() {
            // (About what that object has now.)
            if let Some(o) = c["max_faces"].as_str() {
                let n = s.object(o).map_or(0, |o| o.evaluated().num_faces());
                c["max_faces"] = json!(n + self.of(&[1, 20, 200]));
            }
            return c;
        }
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
        if self.about == 1 && self.below(12) == 0 {
            self.over_a_checkpoint(&o, stack);
            return self.command(s);
        }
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
            26 => json!({"op":"checkpoint","name":self.of(&["cp", "cq"])}),
            27 => json!({"op":"restore","name":self.of(&["cp", "cq"])}),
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
            30 => json!({"batch": s.batch_step.is_none()}),
            // A batch as `apply_json` gets it.
            31 if s.batch_step.is_none() => {
                let n = 2 + self.below(3);
                let mut all = Vec::new();
                while all.len() < n {
                    let c = self.command(s);
                    if c.get("op").is_some() {
                        all.push(c);
                    }
                }
                json!(all)
            }
            32 | 33 => {
                let mut c = json!({"op":"join","objects":[o, self.of(&on)]});
                if self.below(2) == 0 {
                    c["name"] = json!(self.of(&["a", "b", "c", "d"]));
                }
                c
            }
            34 => json!({"op":"separate","object":o,"faces":[0, 1],"name":self.free(&on)}),
            35 => json!({"op":"remesh","object":o,"voxel_size":self.of(&[0.05, 0.1, 0.25])}),
            36 => json!({"op":"decimate","object":o,"ratio":self.of(&[0.1, 0.5])}),
            37 => json!({"op":"skin_mesh","name":self.free(&on),
                "points":[[0,0,0],[self.of(&[0.5, 2.0]),0,0]],"radius":0.2}),
            38 => json!({"op":"set_visibility","object":o,"hidden":self.below(2) == 0}),
            39 => json!({"op":"drop_checkpoint","name":self.of(&["cp", "cq"])}),
            40 => json!({"op":"select","object":o,"select":{"faces":[self.below(6)]}}),
            42 => json!({"op":"extrude","object":o,"faces":[self.below(6)],"distance":0.1}),
            43 => json!({"op":"triangulate","object":o}),
            _ => json!({"op":"set_material","object":o,"name":self.of(&["red", "blue"]),
                "color":[self.of(&[0.2, 0.9]),0,0]}),
        }
    }
}

/// All a refused command must leave as it was.
#[derive(PartialEq)]
struct State {
    /// Everything that is stored of each object.
    objects: Vec<SessionObject>,
    evaluated: Vec<Mesh>,
    stage_limits: Vec<Option<usize>>,
    skeletons: Vec<NamedSkeleton>,
    materials: Vec<MaterialInfo>,
    /// Images by name and size.
    images: Vec<(String, usize)>,
    limits: Value,
    /// Label and number of items of each step.
    history: Vec<(String, usize)>,
    /// Steps to undo and redo, checkpoints.
    counts: [usize; 3],
    /// Which objects of the scene, the checkpoints and the steps are the
    /// same one: for each in turn the first place it is in.
    shared: Vec<usize>,
    total: u64,
    /// What each step of the history is taken to hold, and all together.
    bytes: (Vec<usize>, usize),
}

fn state(s: &Session) -> State {
    let steps = || s.undo.iter().chain(&s.redo);
    let mut held: Vec<&Arc<SessionObject>> = s.objects.iter().collect();
    held.extend(s.checkpoints.iter().flat_map(|c| &c.objects));
    for i in steps().flat_map(|e| &e.items) {
        match i {
            Saved::Object { state, .. } => held.extend(state),
            Saved::Scene { objects, .. } => held.extend(objects),
            _ => {}
        }
    }
    let mut first = HashMap::new();
    let place = |(i, o): (usize, &Arc<SessionObject>)| *first.entry(Arc::as_ptr(o)).or_insert(i);
    State {
        // (Copies: one more reference would change what is run.)
        objects: s.objects.iter().map(|o| SessionObject::clone(o)).collect(),
        evaluated: s.objects.iter().map(|o| (*o.evaluated()).clone()).collect(),
        stage_limits: s.objects.iter().map(|o| o.modifiers.face_limit()).collect(),
        skeletons: s.skeletons.clone(),
        materials: s.materials.clone(),
        images: s
            .images
            .iter()
            .map(|i| (i.name.clone(), i.bytes()))
            .collect(),
        limits: json!([
            s.max_faces(),
            s.max_total_faces(),
            format!("{:?}", s.opts.default_reply)
        ]),
        history: steps().map(|e| (e.label.clone(), e.items.len())).collect(),
        counts: [s.undo.len(), s.redo.len(), s.checkpoints.len()],
        shared: held.into_iter().enumerate().map(place).collect(),
        total: s.total_faces(),
        bytes: (steps().map(|e| e.bytes).collect(), s.history_bytes),
    }
}

/// Which part of the state differs.
fn difference(a: &State, b: &State) -> String {
    let mut out = Vec::new();
    for (i, (x, y)) in a.objects.iter().zip(&b.objects).enumerate() {
        let (m, n) = (a.evaluated.get(i), b.evaluated.get(i));
        for (same, what) in [
            (x.name == y.name, "name"),
            (x.mesh == y.mesh, "cage"),
            (m == n, "evaluated mesh"),
            (x.modifiers == y.modifiers, "stack"),
            (
                a.stage_limits.get(i) == b.stage_limits.get(i),
                "stage limit",
            ),
            (x.selection == y.selection, "selection"),
            (x.hidden == y.hidden, "visibility"),
            (x == y, "object"),
        ] {
            if !same {
                let faces = |m: Option<&Mesh>| m.map_or(0, |m| m.num_faces());
                out.push(format!(
                    "{what} of '{}' ({}, now {} faces)",
                    x.name,
                    faces(m),
                    faces(n)
                ));
            }
        }
    }
    for (same, what) in [
        (a.objects.len() == b.objects.len(), "number of objects"),
        (a.skeletons == b.skeletons, "skeletons"),
        (a.materials == b.materials, "materials"),
        (a.images == b.images, "images"),
        (a.limits == b.limits, "limits"),
        (a.history == b.history, "history"),
        (a.counts == b.counts, "counts"),
        (a.shared == b.shared, "which objects are shared"),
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

/// The live objects before `c`, under the names they have after it: steps
/// back and forth follow each rename, as every other command keeps names.
fn live_after_renames(s: &Session, c: &Value) -> BTreeSet<String> {
    let mut live: BTreeSet<String> = sizes(s)
        .into_iter()
        .filter(|x| x.1 .0)
        .map(|x| x.0)
        .collect();
    let mut rename = |from: &str, to: &str| {
        if live.remove(from) {
            live.insert(to.into());
        } else {
            live.remove(to);
        }
    };
    let n = c["steps"].as_u64().unwrap_or(1) as usize;
    let of = |i: &Saved| match i {
        Saved::Rename { from, to, .. } => Some((to.clone(), from.clone())),
        _ => None,
    };
    let renames: Vec<_> = match c["op"].as_str() {
        Some("undo") => {
            let steps = s.undo.iter().rev().take(n);
            steps
                .flat_map(|e| e.items.iter().rev())
                .filter_map(of)
                .collect()
        }
        Some("redo") => {
            let steps = s.redo.iter().rev().take(n);
            steps.flat_map(|e| &e.items).filter_map(of).collect()
        }
        Some("rename_object") => {
            let name = |k: &str| c[k].as_str().unwrap_or("").to_string();
            vec![(name("object"), name("name"))]
        }
        _ => Vec::new(),
    };
    for (from, to) in renames {
        rename(&from, &to);
    }
    live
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

fn apply(s: &mut Session, c: &Value) -> Result<(), String> {
    reply(s, c).map(|_| ())
}

/// The result as JSON; `Err`: code and limit kind of the refusal.
fn reply(s: &mut Session, c: &Value) -> Result<Value, String> {
    if let Some(on) = c.get("batch") {
        // As `apply_json` runs a batch, with checks between its commands.
        s.batch_step = (on == true).then_some(false);
        return Ok(Value::Null);
    }
    let c = super::Command::from_json(c).map_err(|e| format!("parse {e}"))?;
    match s.apply(c) {
        // (By way of text, as `apply_json` answers: reading a number back can
        // change its last digit.)
        Ok(r) => Ok(serde_json::from_str(&json!(r).to_string()).unwrap()),
        Err(e) => Err(short(&super::error_json(&e))),
    }
}

/// The same through `apply_json`, which holds every object while it runs:
/// each edit works on a copy there, and on the object itself in [`apply`].
fn apply_as_json(s: &mut Session, c: &Value) -> Result<Value, String> {
    if c.get("batch").is_some() {
        return reply(s, c);
    }
    let r: Value = serde_json::from_str(&s.apply_json(&c.to_string())).unwrap();
    if r["ok"] == true {
        return Ok(r["result"].clone());
    }
    Err(short(&r["error"]))
}

/// What a reply says of the scene.
const SAID: [&str; 7] = [
    "object",
    "created_objects",
    "changed_objects",
    "counts",
    "stats",
    "modifiers",
    "warnings",
];

fn short(e: &Value) -> String {
    let kind = e["limit_kind"].as_str().or(e["field"].as_str());
    format!(
        "{} {}",
        e["code"].as_str().unwrap_or("?"),
        kind.unwrap_or("")
    )
}

/// Runs `c` (a command, a batch, or the start or end of one) on `s` and as
/// JSON on `twin`, which must always be in the same state, and checks what
/// must hold after every command. `Ok(Some(_))`: it was refused, which is
/// fine. What was accepted goes to `log`.
fn play(
    s: &mut Session,
    twin: &mut Session,
    log: &mut Log,
    c: &Value,
) -> Result<Option<String>, Fault> {
    if s.batch_step.is_none() && log.len() % 2 == 0 {
        look(s, log.len() / 2);
    }
    let mut said = Value::Null;
    let refused = if let Some(all) = c.as_array() {
        let (on, off) = (json!({"batch":true}), json!({"batch":false}));
        let mut refused = step(s, log, &on, &mut said)?;
        for c in all {
            refused = step(s, log, c, &mut said)?;
            if refused.is_some() {
                break;
            }
        }
        step(s, log, &off, &mut said)?;
        refused
    } else {
        step(s, log, c, &mut said)?
    };
    let answer = apply_as_json(twin, c);
    if let (Ok(a), None, false) = (&answer, &refused, c.is_array()) {
        if let Some(k) = SAID.iter().find(|k| a.get(**k) != said.get(**k)) {
            let text = format!("{k}: {:?}, {:?}", said.get(*k), a.get(*k));
            return Err(("apply and apply_json answer differently", text));
        }
    }
    let as_json = answer.err();
    if as_json.is_some() {
        twin.batch_step = None;
    }
    if !twin.bindings_are_current() {
        return Err(("a binding is left from another state", "as JSON".into()));
    }
    let (now, mut other) = (state(s), state(twin));
    // (Sizes in the history depend on what was shared when.)
    other.bytes = now.bytes.clone();
    if as_json != refused || now != other {
        let text = format!("{refused:?}, {as_json:?}: {}", difference(&now, &other));
        return Err(("apply and apply_json differ", text));
    }
    Ok(refused)
}

/// `said`: what it was answered.
fn step(
    s: &mut Session,
    log: &mut Log,
    c: &Value,
    said: &mut Value,
) -> Result<Option<String>, Fault> {
    let (was, before) = (state(s), sizes(s));
    let live_before = live_after_renames(s, c);
    let live = |b: &BTreeMap<String, (bool, usize, usize)>| -> usize {
        b.values().filter(|x| x.0).map(|x| x.1).sum()
    };
    let triangles = |s: &Session| -> BTreeMap<String, usize> {
        let one = |o: &super::SessionObject| super::mesh_tris(&o.evaluated());
        s.objects.iter().map(|o| (o.name.clone(), one(o))).collect()
    };
    let decimated = (c["op"] == "decimate").then(|| triangles(s));
    // What the stacks have built. (An operand is evaluated again for the
    // others when a command is taken back.)
    let built = |s: &Session| -> Option<usize> {
        let alone = !s.objects.iter().any(|o| o.modifiers.has_operands());
        alone.then(|| s.objects.iter().map(|o| super::checkpoints::object_bytes(o)).sum())
    };
    let bytes = built(s);
    let refused = match reply(s, c) {
        Ok(r) => {
            *said = r;
            None
        }
        Err(e) => Some(e),
    };
    if let Some(e) = &refused {
        let now = built(s);
        if now > bytes {
            return Err((
                "a refused command left what it built",
                format!("{e}: {bytes:?} bytes, now {now:?}"),
            ));
        }
        // It ends a batch.
        s.batch_step = None;
        log.push((json!({"batch":false}), counted(s)));
        let now = state(s);
        if now != was {
            return Err((
                "a refused command left something behind",
                format!("{e}: {}", difference(&was, &now)),
            ));
        }
    } else {
        log.push((c.clone(), counted(s)));
    }
    if !s.bindings_are_current() {
        return Err((
            "a binding is left from another state",
            format!("after {refused:?}"),
        ));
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
    let back = matches!(c["op"].as_str(), Some("undo" | "redo" | "restore"));
    let mut lost = false;
    for o in &s.objects {
        let (is_live, n, cage) = after[&o.name];
        // (A step back may take a live stage off, whatever that leaves.)
        let was_live = refused.is_none() && !back && live_before.contains(&o.name);
        lost |= was_live && !is_live;
        // (An input over a lowered limit passes through.)
        if n > max && n > cage && (is_live || was_live) {
            return Err((
                "a stack is over max_faces",
                format!("'{}': {n} faces", o.name),
            ));
        }
        let limited = is_live || o.modifiers.has_operands();
        if o.modifiers.face_limit() != limited.then_some(max) {
            return Err((
                "a wrong stage limit",
                format!("'{}': {:?}", o.name, o.modifiers.face_limit()),
            ));
        }
        let counted = (!limited && !o.modifiers.is_empty()).then_some(n as u64);
        if o.built != counted {
            return Err((
                "a stack is counted as it is not",
                format!("'{}': {:?}, not {counted:?}", o.name, o.built),
            ));
        }
    }
    // Edits, new objects and new stacks; steps back and forth only go to
    // what was accepted once.
    let edit = !matches!(
        c["op"].as_str(),
        None | Some("undo" | "redo" | "restore" | "rename_object")
    );
    // (Triangles of quads: more faces, but not a larger model.)
    let after_decimate = decimated.filter(|_| refused.is_none()).map(|was| (was, triangles(s)));
    let smaller = |n: &String| {
        after_decimate
            .as_ref()
            .is_some_and(|(was, now)| now.get(n) < was.get(n))
    };
    let mut grew = false;
    for o in s.objects.iter().filter(|_| refused.is_none() && edit) {
        if smaller(&o.name) {
            continue;
        }
        // (A part that `separate` made comes from its object, not from nothing.)
        let from = match c["op"].as_str() {
            Some("separate") => before.get(c["object"].as_str().unwrap_or("")),
            _ => None,
        };
        let had = before.get(&o.name).or(from).map_or(0, |x| x.1);
        let (is_live, n, cage) = after[&o.name];
        if o.modifiers.is_empty() || is_live || o.modifiers.has_operands() || n <= had {
            continue;
        }
        grew = true;
        if n > max && n > cage {
            return Err((
                "a mesh was edited to more than max_faces under its modifiers",
                format!("'{}': {had}, now {n} faces, {cage} on the mesh", o.name),
            ));
        }
    }
    let (total, limit) = (s.total_faces(), s.max_total_faces());
    if grew && total > limit && total > was.total {
        return Err((
            "a mesh was edited to more than max_total_faces under its modifiers",
            format!("{total} of {limit}"),
        ));
    }
    if total > limit && total > was.total && (lost || live(&after) > live(&before)) {
        return Err((
            "live stages went over max_total_faces",
            format!("{total} of {limit}"),
        ));
    }
    Ok(refused)
}

fn counted(s: &Session) -> Counts {
    s.objects
        .iter()
        .map(|o| (o.name.clone(), o.built))
        .collect()
}

/// Reads objects as a program that shows them does, between commands: none of
/// it may show in what follows.
fn look(s: &mut Session, k: usize) {
    let Some(o) = s.objects.get(k % s.objects.len().max(1)) else {
        return;
    };
    let name = o.name.clone();
    let _ = s.preview_buffers(&name, k % 2 == 0);
    let _ = s.apply_json(&json!({"op":"query","object":name}).to_string());
    let _ = s.apply_json(r#"{"op":"set_limits"}"#);
}

/// The commands that were accepted, run again without anything looked at in
/// between, make the same scene, and each counts it the same.
fn replay(s: &Session, accepted: &[(Value, Counts)]) -> Result<(), Fault> {
    let mut again = start();
    for (c, was) in accepted {
        if let Err(e) = apply(&mut again, c) {
            return Err(("the replay is refused", format!("{e}: {c}")));
        }
        let now = counted(&again);
        if *was != now {
            return Err((
                "the replay counts otherwise",
                format!("{was:?}, now {now:?}: {c}"),
            ));
        }
    }
    let (mut a, b) = (state(s), state(&again));
    // (Sizes in the history depend on what was shared when.)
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
        if let Err(f) = play(&mut s, &mut twin, &mut accepted, c) {
            return Some((i + 1, f));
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
    // Of all counts: the same with any number of threads.
    let mut digest = std::hash::DefaultHasher::new();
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
            match play(&mut s, &mut twin, &mut accepted, &c) {
                Err(f) => {
                    fault = Some(f);
                    break;
                }
                Ok(None) => good += 1,
                Ok(Some(e)) => *refusals.entry(e).or_default() += 1,
            }
        }
        std::hash::Hash::hash(&(counted(&s), s.total_faces()), &mut digest);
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
    println!("counts {:016x}", std::hash::Hasher::finish(&digest));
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
