//! `meshforge check`: is this model ready for a game? One JSON answer with a
//! fixed list of checks, each with the measured value, its limit and a fix
//! (shape: check_schema.json, printed by `check --schema`). `make` runs the
//! same checks on what it writes.

use crate::error::{CliError, CliResult};
use crate::load::{self, Format, ModelFile};
use crate::render::material::{corner_uvs, decode_image};
use crate::{run, Out};
use meshforge::attr::{AttrDomain, MATERIAL};
use meshforge::command::{AlphaModeArg, FloatingGroup, ObjectContent, PartIssue, Session};
use meshforge::io::gltf;
use meshforge::io::image::{sniff, ImageFormat};
use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
use meshforge::Mesh;
use serde_json::{json, Value};
use std::collections::HashMap;

pub const SCHEMA: &str = include_str!("check_schema.json");
pub const SCHEMA_VERSION: u64 = 2;
/// Exit code of a model that was read (or made) and failed a check.
pub const EXIT_FAILED: u8 = 3;

/// What a model may cost.
#[derive(Clone, Debug, PartialEq)]
pub struct Budget {
    pub name: &'static str,
    pub triangles: u64,
    pub bytes: u64,
    /// Longest side of a texture, pixels.
    pub texture: u64,
    pub materials: Option<u64>,
}

pub const BUDGET_NAMES: [&str; 3] = ["prop", "vehicle", "animal"];

impl Budget {
    pub fn named(s: &str) -> Option<Budget> {
        let (name, triangles, bytes, materials) = match s {
            "prop" => ("prop", 5_000, 1_000_000, None),
            "vehicle" => ("vehicle", 10_000, 2_000_000, None),
            "animal" => ("animal", 10_000, 2_000_000, Some(1)),
            _ => return None,
        };
        Some(Budget {
            name,
            triangles,
            bytes,
            texture: 1024,
            materials,
        })
    }

    /// Limits given by hand replace the budget's.
    pub fn with(mut self, limits: [Option<u64>; 4]) -> Budget {
        if limits.iter().any(Option::is_some) {
            self.name = "custom";
        }
        let [t, b, x, m] = limits;
        self.triangles = t.unwrap_or(self.triangles);
        self.bytes = b.unwrap_or(self.bytes);
        self.texture = x.unwrap_or(self.texture);
        self.materials = m.or(self.materials);
        self
    }
}

/// The far version of a model, as `make` reports it.
pub struct Far {
    pub triangles: u64,
    pub target: u64,
    pub bytes: u64,
    /// The checks of shape it fails.
    pub broken: Broken,
}

/// Failed checks: (id, what is wrong).
pub type Broken = Vec<(String, String)>;

/// The checks a far version must pass as the model does.
const SHAPE: [&str; 7] = [
    "uvs",
    "materials",
    "floating",
    "ground",
    "open_surfaces",
    "inside_out",
    "finite",
];

/// What the model itself has, which its far version may have too.
#[derive(Default)]
pub struct Near {
    /// The checks it fails.
    pub fails: Vec<String>,
    /// Shells that face inwards on purpose.
    pub cavities: Vec<PartIssue>,
}

/// The checks of [`SHAPE`] that a far version fails and the model passes:
/// (id, its fix); and the commands that may repair them. What the model has
/// too stays as it is, or the two would no longer match. No command moves a
/// part, or the model, further than is seen from afar. They are for the
/// file's own faces: import it first.
pub fn broken_shape(
    glb: &[u8],
    name: &str,
    budget: &Budget,
    model: &Near,
) -> CliResult<(Broken, Vec<Value>)> {
    let bytes = glb.len() as u64;
    let e = examine_as(FAR_READING, glb, bytes, name, budget, None, &model.cavities)?;
    let (reply, repairs, size) = (e.reply, e.repairs, e.size);
    let list = reply["checks"].as_array().into_iter().flatten();
    let broken: Broken = list
        .filter(|c| c["ok"] == json!(false))
        .filter_map(|c| Some((c["id"].as_str()?, c["fix"].as_str()?)))
        .filter(|(id, _)| SHAPE.contains(id) && !model.fails.iter().any(|n| n == id))
        .map(|(id, fix)| (id.to_string(), fix.to_string()))
        .collect();
    let near = |c: &Value| {
        let by = c["translate"].as_array().into_iter().flatten();
        let by: f64 = by.filter_map(Value::as_f64).map(|x| x * x).sum();
        by.sqrt() <= FAR_MOVE * f64::from(size)
    };
    let mut commands = Vec::new();
    for id in ["inside_out", "floating", "ground"] {
        if !broken.iter().any(|b| b.0 == id) {
            continue;
        }
        if let Some((_, c)) = repairs.iter().find(|r| r.0 == id) {
            if c.iter().all(near) {
                commands.extend(c.iter().cloned());
            }
        }
    }
    Ok((broken, commands))
}

/// Turns the inside-out parts round, only their own faces: a cavity in the
/// same object stays as it is. A part inside another that is turned may be
/// its cavity, so it waits for the next look; one of the model's `cavities`,
/// which simplifying made stick out, is never turned.
fn turn_parts(parts: &[PartIssue], cavities: &[PartIssue]) -> Vec<Value> {
    let within = |a: &PartIssue, b: &PartIssue| {
        a.object == b.object
            && (0..3).all(|k| {
                let gap = 0.5 * (b.size[k] - a.size[k]);
                gap > 0.0 && (a.center[k] - b.center[k]).abs() <= gap
            })
    };
    // About the same box: corners within a tenth of its size.
    let same = |a: &PartIssue, b: &PartIssue| {
        let far = 0.1 * b.size.iter().map(|x| x * x).sum::<f32>().sqrt();
        a.object == b.object
            && (0..3).all(|k| {
                (a.center[k] - b.center[k]).abs() + 0.5 * (a.size[k] - b.size[k]).abs() <= far
            })
    };
    let turn: Vec<&PartIssue> = parts
        .iter()
        .filter(|a| !parts.iter().any(|b| within(a, b)))
        .filter(|a| !cavities.iter().any(|b| same(a, b)))
        .collect();
    turn.chunk_by(|a, b| a.object == b.object)
        .map(|run| {
            let faces: Vec<u32> = run.iter().flat_map(|p| p.faces.iter().copied()).collect();
            json!({"op": "recalculate_normals", "object": run[0].object, "faces": faces})
        })
        .collect()
}

fn r4(x: f32) -> f64 {
    let x = f64::from(x);
    (x * 1e4).round() / 1e4 + 0.0
}

/// What is wrong and what to do about it, in words; and commands that may
/// repair the model ([`offer`] tries them).
type Fix = (String, Vec<Value>);

/// Most commands a fix gives; a longer one is words with a count.
pub const MAX_FIX_COMMANDS: usize = 12;
/// Most a `decimate` in a fix may move the surface, as a share of the
/// smallest part's smallest side. Past it boxes turn into wedges.
const MAX_SHAPE_ERROR: f64 = 0.03;

/// The commands that may repair each failed check that has some. A check can
/// be in it more than once: the first that works is taken.
pub type Repairs = Vec<(String, Vec<Value>)>;

#[derive(Default)]
struct Checks {
    list: Vec<Value>,
    repairs: Repairs,
}

impl Checks {
    /// `fix` is made only when the check failed.
    fn add(&mut self, id: &str, ok: bool, value: Value, limit: Value, fix: impl FnOnce() -> Fix) {
        let fix = (!ok).then(|| {
            let (mut text, commands) = fix();
            match commands.len() {
                0 => {}
                1..=MAX_FIX_COMMANDS => self.repairs.push((id.to_string(), commands)),
                n => {
                    text += &format!(
                        " ({n} commands to try, too many to list: {} on each)",
                        commands[0]["op"].as_str().unwrap_or("one")
                    );
                }
            }
            text
        });
        self.list
            .push(json!({"id": id, "ok": ok, "value": value, "limit": limit, "fix": fix}));
    }

    /// At most `limit`.
    fn most(&mut self, id: &str, value: u64, limit: u64, fix: impl FnOnce() -> Fix) {
        self.add(id, value <= limit, json!(value), json!(limit), fix);
    }

    fn skip(&mut self, id: &str) {
        self.add(id, true, Value::Null, Value::Null, Fix::default);
    }
}

/// Ids of the failed checks.
pub fn failed(reply: &Value) -> Vec<String> {
    let f = reply["failed"].as_array().into_iter().flatten();
    f.filter_map(|x| x.as_str().map(str::to_string)).collect()
}

/// Whether `after` passes every check in `goal`, and no other check got
/// worse than in `before`.
pub fn better(before: &Value, after: &Value, goal: &[String]) -> bool {
    let list = |v: &Value| v["checks"].as_array().cloned().unwrap_or_default();
    list(before).iter().zip(&list(after)).all(|(b, a)| {
        let size = |v: &Value| v["value"].as_f64().unwrap_or(0.0).abs();
        a["ok"] == json!(true)
            || (b["ok"] == json!(false)
                && !goal.iter().any(|g| b["id"] == json!(g))
                && size(a) <= size(b))
    })
}

/// Adds to each fix the commands that repair its check, if they do: `after`
/// runs them on the model and checks it again.
pub fn offer(reply: &mut Value, repairs: &Repairs, after: &dyn Fn(&[Value]) -> Option<Value>) {
    let before = reply.clone();
    for c in reply["checks"].as_array_mut().into_iter().flatten() {
        let works = |x: &&(String, Vec<Value>)| {
            c["id"] == json!(x.0)
                && after(&x.1).is_some_and(|a| better(&before, &a, std::slice::from_ref(&x.0)))
        };
        if let Some((_, commands)) = repairs.iter().find(works) {
            let run: Vec<String> = commands.iter().map(Value::to_string).collect();
            let text = c["fix"].as_str().unwrap_or_default();
            c["fix"] = json!(format!("{text}. Run {}", run.join(" then ")));
        }
    }
}

/// Most pixels of images decoded to see that they are whole.
const MAX_READ_TEXELS: u64 = 1 << 28;
/// Most faces a fix names one by one.
const MAX_FACE_IDS: usize = 100;

/// Commands that give the faces without a material a new one, and only
/// them. None when they are too many to name.
pub fn paint_bare(s: &Session) -> Vec<Value> {
    let mats = s.materials();
    let mut name = "paint".to_string();
    let mut n = 1;
    while mats.iter().any(|m| m.name == name) {
        n += 1;
        name = format!("paint_{n}");
    }
    let mut out = Vec::new();
    for o in s.objects().iter().filter(|o| !o.hidden) {
        let mesh = o.stored_mesh();
        let layer = mesh.attr(AttrDomain::Face, MATERIAL);
        let layer = layer.and_then(|a| a.as_i32());
        let mut bare: Vec<usize> = mesh.faces().map(|f| f.index()).collect();
        let all = bare.len();
        bare.retain(|&f| {
            let k = layer.and_then(|l| usize::try_from(*l.get(f)?).ok());
            k.is_none_or(|k| k >= mats.len())
        });
        let mut c = json!({"op": "set_material", "object": o.name, "name": name, "color": [0.5, 0.3, 0.15]});
        match bare.len() {
            0 => continue,
            n if n == all => c["target"] = json!("object"),
            n if n <= MAX_FACE_IDS => c["faces"] = json!(bare),
            _ => return Vec::new(),
        }
        out.push(c);
    }
    out
}

fn parent(o: &meshforge::command::SessionObject) -> Option<&str> {
    o.node()?.parent.as_deref()
}

/// Whether an object above `o` in `s` is one of those that are moved: `o`
/// follows it.
fn follows(s: &Session, o: &str, moved: &dyn Fn(&str) -> bool) -> bool {
    let up = |n: &str| s.object(n).and_then(parent);
    let mut at = up(o);
    while let Some(p) = at {
        if moved(p) {
            return true;
        }
        at = up(p);
    }
    false
}

/// What a floating group is, and the commands that move it until it touches
/// in session `s`.
fn move_group(g: &FloatingGroup, s: &Session) -> (String, Vec<Value>) {
    let mut t = g.parts.first().map(place).unwrap_or_default();
    if g.parts.len() > 1 {
        t.push_str(&format!(" with {} parts on it", g.parts.len() - 1));
    }
    let Some(offset) = g
        .offset
        .filter(|_| g.separable || g.whole.len() == g.parts.len())
    else {
        return (t, Vec::new());
    };
    let offset = offset.map(r4);
    // What is under another object of the group follows that one.
    let whole = |n: &str| g.whole.iter().any(|w| w == n);
    let mut out: Vec<Value> = g
        .whole
        .iter()
        .filter(|o| !follows(s, o, &whole))
        .map(|o| json!({"op": "transform", "object": o, "target": "object", "translate": offset}))
        .collect();
    let mut picked: Vec<&str> = Vec::new();
    for p in g.parts.iter().filter(|p| !g.whole.contains(&p.object)) {
        let edge = |side: f32| -> [f64; 3] {
            std::array::from_fn(|k| r4(p.center[k] + side * (0.5 * p.size[k] + 0.001)))
        };
        let mut c = json!({"op": "select", "object": p.object, "select": {"in_box": {"min": edge(-1.0), "max": edge(1.0)}}});
        if picked.contains(&p.object.as_str()) {
            c["mode"] = json!("add");
        } else {
            picked.push(&p.object);
        }
        out.push(c);
    }
    for o in picked {
        out.push(
            json!({"op": "transform", "object": o, "target": "selection", "translate": offset}),
        );
    }
    (t, out)
}

/// `make` for each object the parts belong to, once.
fn per_object(parts: &[PartIssue], make: impl Fn(&str) -> Value) -> Vec<Value> {
    let mut names: Vec<&str> = parts.iter().map(|p| p.object.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    names.into_iter().map(make).collect()
}

fn place(p: &PartIssue) -> String {
    format!(
        "'{}': a part of {} triangles, {} x {} x {} m, centred at {}",
        p.object,
        p.triangles,
        r4(p.size[0]),
        r4(p.size[1]),
        r4(p.size[2]),
        json!(p.center.map(r4))
    )
}

/// The first few of a list of parts, one sentence each.
fn places(list: &[PartIssue]) -> String {
    let mut s: Vec<String> = list.iter().take(3).map(place).collect();
    if list.len() > 3 {
        s.push(format!("and {} more", list.len() - 3));
    }
    s.join("; ")
}

fn triangle_area(p: [[f32; 3]; 3]) -> f64 {
    let e =
        |i: usize| -> [f64; 3] { std::array::from_fn(|k| f64::from(p[i][k]) - f64::from(p[0][k])) };
    let (a, b) = (e(1), e(2));
    let c = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt() * 0.5
}

/// Surface area, and the area whose triangles have no usable UVs in one of
/// `sets` (missing, not a number, or squeezed to a line or point).
fn uv_areas(m: &Mesh, sets: &[u32]) -> (f64, f64) {
    let layers: Vec<Option<Vec<[f32; 2]>>> = sets.iter().map(|&n| corner_uvs(m, n)).collect();
    let (mut all, mut bad) = (0.0, 0.0);
    for t in m.triangulate() {
        let a = triangle_area(t.map(|h| m.position(m.from_vertex(h))));
        if !a.is_finite() {
            continue;
        }
        all += a;
        let good = layers.iter().all(|l| {
            l.as_ref().is_some_and(|l| {
                let [p, q, r] = t.map(|h| l[h.index()].map(f64::from));
                let d = (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
                d.is_finite() && d.abs() > 1e-12
            })
        });
        if !good {
            bad += a;
        }
    }
    (all, bad)
}

/// The first names of a list, and how many more there are.
fn names<S: AsRef<str>>(list: &[S]) -> String {
    let first: Vec<&str> = list.iter().take(8).map(AsRef::as_ref).collect();
    match list.len().saturating_sub(8) {
        0 => first.join(", "),
        n => format!("{} and {n} more", first.join(", ")),
    }
}

/// How many separate parts a mesh has (vertices at one position are one),
/// and the smallest side of the smallest one's box. A flat part has two.
fn smallest_part(m: &Mesh) -> (usize, f64) {
    fn root(up: &mut [usize], mut i: usize) -> usize {
        while up[i] != i {
            up[i] = up[up[i]];
            i = up[i];
        }
        i
    }
    let mut at: HashMap<[u32; 3], usize> = HashMap::new();
    let mut up: Vec<usize> = (0..m.positions().len()).collect();
    for v in m.vertices() {
        let i = v.index();
        // + 0.0: -0 is 0.
        let first = *at
            .entry(m.position(v).map(|x| (x + 0.0).to_bits()))
            .or_insert(i);
        up[i] = first;
    }
    for f in m.faces() {
        let mut first = None;
        for v in m.face_vertices(f) {
            let r = root(&mut up, v.index());
            up[r] = *first.get_or_insert(r);
        }
    }
    let mut boxes: HashMap<usize, ([f32; 3], [f32; 3])> = HashMap::new();
    for f in m.faces() {
        for v in m.face_vertices(f) {
            let p = m.position(v);
            let b = boxes.entry(root(&mut up, v.index())).or_insert((p, p));
            for (k, x) in p.into_iter().enumerate() {
                b.0[k] = b.0[k].min(x);
                b.1[k] = b.1[k].max(x);
            }
        }
    }
    let side = |b: &([f32; 3], [f32; 3])| {
        let e: [f64; 3] = std::array::from_fn(|k| f64::from(b.1[k]) - f64::from(b.0[k]));
        let long = e.iter().fold(0.0, |a: f64, &x| a.max(x));
        let e = e.iter().filter(|&&x| x > 1e-3 * long);
        e.fold(f64::INFINITY, |a, &x| a.min(x))
    };
    let least = boxes.values().map(side).fold(f64::INFINITY, f64::min);
    (boxes.len(), least)
}

/// Whether `decimate` brings the mesh down to `n` triangles and it still
/// looks the same: no part lost, and the surface moved by little.
fn can_simplify(m: &Mesh, n: usize) -> bool {
    let (parts, side) = smallest_part(m);
    let Some(b) = m.bounding_box() else {
        return false;
    };
    let size = (0..3).map(|k| f64::from(b.max[k] - b.min[k]).powi(2));
    let size = size.sum::<f64>().sqrt();
    let mut m = m.clone();
    let r = decimate(
        &mut m,
        DecimateTarget::Triangles(n),
        &DecimateOptions::default(),
    );
    r.is_ok_and(|r| {
        r.triangles_after <= n
            && f64::from(r.max_error) * size <= MAX_SHAPE_ERROR * side
            && smallest_part(&m).0 == parts
    })
}

/// Positions, normals and UVs that are not finite numbers.
fn not_finite(m: &Mesh) -> u64 {
    let bad = |v: &[f32]| u64::from(v.iter().any(|x| !x.is_finite()));
    let mut n: u64 = m.vertices().map(|v| bad(&m.position(v))).sum();
    let live: Vec<usize> = m
        .halfedges()
        .filter(|&h| m.face(h).is_some())
        .map(|h| h.index())
        .collect();
    for name in m.attr_names(AttrDomain::Corner) {
        let Some(a) = m.attr(AttrDomain::Corner, name) else {
            continue;
        };
        for &i in &live {
            n += a.as_vec2().map_or(0, |a| bad(&a[i]))
                + a.as_vec3().map_or(0, |a| bad(&a[i]))
                + a.as_vec4().map_or(0, |a| bad(&a[i]));
        }
    }
    n
}

/// How close parts must be to touch, as a share of the model's size and
/// within what limits, metres.
type Touch = (f32, f32, f32);
const TOUCH: Touch = (0.003, 0.0005, 0.02);
/// In a far version, which is a few hundred pixels high at most: a gap of
/// 1% is not seen.
const FAR_TOUCH: Touch = (0.01, 0.0005, f32::MAX);

/// How a file is read for its checks.
struct Reading {
    touch: Touch,
    /// `make` wrote it: its objects have the names of its nodes, as in the
    /// session the fixes run in.
    own: bool,
}
const FAR_READING: Reading = Reading {
    touch: FAR_TOUCH,
    own: true,
};

/// Most faces a model may draw, every linked copy and instance counted: the
/// checks look at each.
const MAX_DRAWN_FACES: u64 = 20_000_000;

/// Most that repairing a far version may move something, as a share of the
/// model's size (its bounding box's diagonal).
const FAR_MOVE: f64 = 0.02;

/// Checks one binary glTF. `disk`: what it takes on disk. `file_name`
/// names a single object. The reply's `files` is null (`make` fills it).
/// The fixes are words; also returns commands that may repair the model
/// (see [`offer`]). `source`: the session those commands will run in, when it
/// is not the file itself.
pub fn examine(
    glb: &[u8],
    disk: u64,
    file_name: &str,
    budget: &Budget,
    source: Option<&Session>,
) -> CliResult<Examined> {
    let reading = Reading {
        touch: TOUCH,
        own: source.is_some(),
    };
    examine_as(reading, glb, disk, file_name, budget, source, &[])
}

/// What [`examine`] found.
pub struct Examined {
    pub reply: Value,
    pub repairs: Repairs,
    /// The model's size: its bounding box's diagonal.
    size: f32,
    /// Closed parts that face inwards inside a bigger one.
    pub cavities: Vec<PartIssue>,
}

/// Adds the far version to a check result. `far.broken`: only what the model
/// itself passes.
pub fn add_far(reply: &mut Value, far: &Far) {
    let lost: Vec<&str> = far.broken.iter().map(|x| x.1.as_str()).collect();
    let ok = far.triangles <= far.target && lost.is_empty();
    let fix = if ok {
        Value::Null
    } else if lost.is_empty() {
        json!("the far version could not be made this simple without losing parts: build the model from fewer separate parts, or with rounder shapes that can be simplified")
    } else {
        json!(format!("made this simple, the far version breaks: {}. Build the model from fewer or thicker parts", lost.join("; ")))
    };
    for c in reply["checks"].as_array_mut().into_iter().flatten() {
        if c["id"] == json!("far_triangles") {
            *c = json!({"id": "far_triangles", "ok": ok, "value": far.triangles, "limit": far.target, "fix": fix});
        }
    }
    reply["far"] = json!({"triangles": far.triangles, "target": far.target, "bytes": far.bytes});
    if !ok {
        reply["ok"] = json!(false);
        if let Some(f) = reply["failed"].as_array_mut() {
            f.push(json!("far_triangles"));
        }
    }
}

fn examine_as(
    Reading { touch, own }: Reading,
    glb: &[u8],
    disk: u64,
    file_name: &str,
    budget: &Budget,
    source: Option<&Session>,
    cavities: &[PartIssue],
) -> CliResult<Examined> {
    let file = ModelFile {
        path: file_name.to_string(),
        format: Format::Glb,
        bytes: glb.to_vec(),
    };
    let mut s = Session::new();
    crate::limits::apply(&mut s, Some(u64::MAX), Some(u64::MAX));
    let read = if own {
        load::load_own(&mut s, &file, file_name)?
    } else {
        load::load_into(&mut s, &file, file_name)?
    };
    let mut warnings: Vec<Value> = read["warnings"].as_array().cloned().unwrap_or_default();
    let bad_file = |e: gltf::GltfError| CliError::io(format!("cannot read '{file_name}': {e}"));
    let mut triangles = gltf::estimate_triangles(glb).map_err(bad_file)?;
    let set = gltf::read_material_set(glb, None).map_err(bad_file)?;
    let mut c = Checks::default();

    // Cost.
    let count = |m: &Mesh| -> usize { m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum() };
    // Linked copies and instances share one mesh, which is stored without
    // its place: the checks look at each copy where it stands.
    let linked =
        |o: &meshforge::command::SessionObject| matches!(o.content(), ObjectContent::Linked { .. });
    if s.objects().iter().any(|o| linked(o)) {
        let drawn = s.objects().iter().map(|o| o.world_faces());
        let drawn = drawn.fold(0, u64::saturating_add);
        if drawn > MAX_DRAWN_FACES {
            return Err(CliError::command(
                "too_much_work",
                format!("'{file_name}' draws {drawn} faces with its copies, more than the {MAX_DRAWN_FACES} that can be checked"),
            )
            .hint("use fewer copies, or a simpler mesh for them"));
        }
        let r = run::apply_reply(&mut s, &json!({"op": "make_single_user", "objects": "*"}))?;
        if r["ok"] != json!(true) {
            let m = r["error"]["message"].as_str().unwrap_or("");
            return Err(CliError::command(
                "check",
                format!("cannot read the copies in '{file_name}': {m}"),
            ));
        }
        // Instances of one node are in the file once.
        let all: usize = s.objects().iter().map(|o| count(&o.mesh)).sum();
        triangles = triangles.max(all as u64);
    }
    // The commands of a fix run here. The file has keyed and skinned objects
    // without their parents.
    let runs_in = source.unwrap_or(&s);
    // Every object down by the same share, with a little to spare; words
    // when that would change how it looks.
    let simplify = |share: f64| -> Fix {
        let goal = |m: &Mesh| ((count(m) as f64 * share.clamp(0.0, 1.0) * 0.95) as usize).max(4);
        let o: Vec<_> = s.objects().iter().filter(|o| !o.is_node_only()).collect();
        if o.len() <= MAX_FIX_COMMANDS && o.iter().all(|o| can_simplify(&o.mesh, goal(&o.mesh))) {
            let commands = o
                .iter()
                .map(|o| json!({"op": "decimate", "object": o.name, "triangles": goal(&o.mesh)}))
                .collect();
            return ("use fewer segments or parts, or simplify".into(), commands);
        }
        let most = o.iter().max_by_key(|o| count(&o.mesh));
        let most = most.map_or(String::new(), |o| {
            let (n, parts) = (count(&o.mesh), smallest_part(&o.mesh).0);
            format!(
                ". Most are in '{}': {n} triangles in {parts} separate part(s)",
                o.name
            )
        });
        (
            format!("make fewer parts (a lower \"count\", fewer panels), or parts with fewer segments; decimate would bend the shapes{most}"),
            vec![],
        )
    };
    c.most("triangles", triangles, budget.triangles, || {
        simplify(budget.triangles as f64 / triangles as f64)
    });
    let image_bytes: usize = set
        .images
        .iter()
        .filter_map(|i| i.data.as_ref())
        .map(|d| d.len())
        .sum();
    c.most("file_size", disk, budget.bytes, || {
        if image_bytes as u64 * 2 > disk {
            (format!("textures take {image_bytes} of the {disk} bytes: make them smaller or fewer (512 pixels is plenty for a small prop), or JPEG/WebP"), vec![])
        } else {
            let mesh = (disk - image_bytes as u64) as f64;
            let room = budget.bytes.saturating_sub(image_bytes as u64) as f64;
            let (text, commands) = simplify(room / mesh);
            (format!("fewer triangles make it smaller: {text}"), commands)
        }
    });

    // Textures.
    let mut largest = (0u64, String::new());
    let mut seen = 0u64;
    let mut unreadable: Vec<String> = Vec::new();
    for i in &set.images {
        let Some(d) = &i.data else {
            unreadable.push(match &i.uri {
                Some(u) => format!("'{}' is outside the file ({u}): embed it", i.name),
                None => format!("'{}' has no data", i.name),
            });
            continue;
        };
        let h = sniff(d);
        if let Some(h) = &h {
            let side = u64::from(h.width.max(h.height));
            if side > largest.0 {
                largest = (side, i.name.clone());
            }
        }
        let texels = h
            .as_ref()
            .map_or(0, |h| u64::from(h.width) * u64::from(h.height));
        seen = seen.saturating_add(texels);
        let r = match h {
            _ if seen > MAX_READ_TEXELS => {
                warnings.push(json!(format!(
                    "image '{}' was not read: the images have more than {} million pixels in all",
                    i.name,
                    MAX_READ_TEXELS / 1_000_000
                )));
                Ok(())
            }
            // Engines read KTX2; this tool only reads its header.
            Some(h) if h.format == ImageFormat::Ktx2 && h.width > 0 => Ok(()),
            _ => decode_image(d).map(|_| ()),
        };
        if let Err(e) = r {
            unreadable.push(format!("'{}': {e}", i.name));
        }
    }
    if set.images.is_empty() {
        c.skip("texture_size");
        c.skip("textures_readable");
    } else {
        c.most("texture_size", largest.0, budget.texture, || {
            let t = format!(
                "make image '{}' at most {} pixels on its longest side",
                largest.1, budget.texture
            );
            (t, vec![])
        });
        c.most("textures_readable", unreadable.len() as u64, 0, || {
            let t = format!(
                "replace these images with PNG, JPEG or WebP ones: {}",
                unreadable.join("; ")
            );
            (t, vec![])
        });
    }

    // UVs and materials.
    let mats = s.materials();
    let (mut area, mut bad_area) = (0.0, 0.0);
    let mut no_uv: Vec<&str> = Vec::new();
    // Objects that show an image: new UVs would move it on every face.
    let mut pictured: Vec<&str> = Vec::new();
    let mut bare = 0u64;
    let mut bare_objects: Vec<&str> = Vec::new();
    let mut used = vec![false; mats.len()];
    let mut nan = 0;
    let mut nan_objects: Vec<&str> = Vec::new();
    for o in s.objects() {
        let m = &o.mesh;
        let layer = m.attr(AttrDomain::Face, MATERIAL).and_then(|a| a.as_i32());
        let mut mine = vec![false; mats.len()];
        let mut n = 0;
        for f in m.faces() {
            let k = layer.and_then(|l| usize::try_from(*l.get(f.index())?).ok());
            match k.filter(|&k| k < mats.len()) {
                Some(k) => mine[k] = true,
                None => n += m.face_degree(f).saturating_sub(2) as u64,
            }
        }
        if n > 0 {
            bare += n;
            bare_objects.push(&o.name);
        }
        let mut sets = vec![0u32];
        for (k, mat) in mats.iter().enumerate().filter(|(k, _)| mine[*k]) {
            used[k] = true;
            for t in [
                &mat.base_color_texture,
                &mat.metallic_roughness_texture,
                &mat.normal_texture,
                &mat.occlusion_texture,
                &mat.emissive_texture,
            ]
            .into_iter()
            .flatten()
            {
                sets.push(t.transform_uv.unwrap_or(t.uv));
            }
        }
        if sets.len() > 1 {
            pictured.push(&o.name);
        }
        sets.sort_unstable();
        sets.dedup();
        let (a, b) = uv_areas(m, &sets);
        area += a;
        bad_area += b;
        if b > 0.01 * a {
            no_uv.push(&o.name);
        }
        let k = not_finite(m);
        if k > 0 {
            nan += k;
            nan_objects.push(&o.name);
        }
    }
    let share = if area > 0.0 { bad_area / area } else { 1.0 };
    c.add(
        "uvs",
        share <= 0.01,
        json!((share * 1e4).round() / 1e4),
        json!(0.01),
        || match no_uv.len() {
            0 => ("the model has no surface".into(), vec![]),
            _ if no_uv.iter().any(|o| pictured.contains(o)) => (
                format!(
                    "this share of the surface has no UVs or squashed ones ({}), and an image is on it: unwrap before the image is made or set, or build those faces so that they have UVs (uv_unwrap now would move the image on every face of the object)",
                    names(&no_uv)
                ),
                vec![],
            ),
            _ => (
                format!(
                    "this share of the surface has no UVs or squashed ones ({}): unwrap it",
                    names(&no_uv)
                ),
                no_uv
                    .iter()
                    .map(|o| json!({"op": "uv_unwrap", "object": o}))
                    .collect(),
            ),
        },
    );
    c.most("materials", bare, 0, || {
        (
            format!(
                "triangles without a material (in {}): give them one",
                names(&bare_objects)
            ),
            paint_bare(runs_in),
        )
    });
    let n_mats = used.iter().filter(|&&u| u).count() as u64;
    match budget.materials {
        Some(max) => c.most("material_count", n_mats, max, || {
            (format!("use at most {max} material(s): put the colours in one texture, or in vertex colours"), vec![])
        }),
        None => c.add("material_count", true, json!(n_mats), Value::Null, Fix::default),
    }

    // Shape. Parts closer than a hair touch, scaled with the model.
    let size = s
        .objects()
        .iter()
        .filter_map(|o| o.mesh.bounding_box())
        .fold(None, |a: Option<([f32; 3], [f32; 3])>, b| {
            let (lo, hi) = a.unwrap_or((b.min, b.max));
            Some((
                std::array::from_fn(|k| lo[k].min(b.min[k])),
                std::array::from_fn(|k| hi[k].max(b.max[k])),
            ))
        })
        .map_or(0.0, |(lo, hi)| {
            (0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f32>().sqrt()
        });
    let size = if size.is_finite() { size } else { 1.0 };
    let r = s.part_report((size * touch.0).clamp(touch.1, touch.2), &|k| {
        // Leaf cards and the like: both sides drawn, or cut out by alpha.
        k.is_some_and(|k| {
            mats[k].double_sided
                || matches!(
                    mats[k].alpha_mode,
                    Some(AlphaModeArg::Mask | AlphaModeArg::Blend)
                )
        })
    });
    match &r.floating {
        Some(f) => c.most("floating", f.len() as u64, 0, || {
            let groups: Vec<(String, Vec<Value>)> =
                f.iter().take(3).map(|g| move_group(g, runs_in)).collect();
            let mut t: Vec<&str> = groups.iter().map(|g| g.0.as_str()).collect();
            let more = format!("and {} more groups of parts", f.len().saturating_sub(3));
            if f.len() > 3 {
                t.push(&more);
            }
            // All of them, or the check would still fail.
            let known = f.len() <= 3 && groups.iter().all(|g| !g.1.is_empty());
            (
                format!(
                    "nothing holds these up: {}. Move each until it touches, or connect it",
                    t.join("; ")
                ),
                if known {
                    groups.into_iter().flat_map(|g| g.1).collect()
                } else {
                    vec![]
                },
            )
        }),
        None => {
            c.skip("floating");
            warnings.push(json!(format!(
                "{} separate parts are too many to look for floating ones",
                r.parts
            )));
        }
    }
    let ground = (size * 0.005).max(0.005);
    c.add(
        "ground",
        r.lowest.abs() <= ground,
        json!(r4(r.lowest)),
        json!(r4(ground)),
        || {
            let up = [0.0, r4(-r.lowest), 0.0];
            (
                format!("the lowest point is at y = {}: move every object by {up:?}", r4(r.lowest)),
                // What is under something that is moved follows it.
                s.objects()
                    .iter()
                    .filter(|o| !follows(runs_in, &o.name, &|n| s.object(n).is_some()))
                    .map(|o| json!({"op": "transform", "object": o.name, "target": "object", "translate": up}))
                    .collect(),
            )
        },
    );
    let (flipped, open): (Vec<PartIssue>, Vec<PartIssue>) =
        r.open.iter().cloned().partition(|p| p.flipped);
    let mut close = per_object(
        &flipped,
        |o| json!({"op": "recalculate_normals", "object": o}),
    );
    close.extend(per_object(&open, |o| json!({"op": "fill", "object": o})));
    c.most("open_surfaces", r.open.len() as u64, 0, || {
        let mut t = Vec::new();
        if !open.is_empty() {
            t.push(format!("holes show the inside: {}. Close them (thin sheets: solidify them, or make their material double-sided)", places(&open)));
            if open.iter().any(|p| pictured.contains(&p.object.as_str())) {
                t.push("If no command follows, do it before the image is made or set: new UVs now would move the image on every face".into());
            }
        }
        if !flipped.is_empty() {
            t.push(format!("some faces are turned against their neighbours: {}. Turn them round", places(&flipped)));
        }
        (t.join(". "), close.clone())
    });
    // `fill` gives the new faces the UVs around them. Where that squashes
    // them, the object is unwrapped again, unless an image is on it.
    if !open.is_empty() && !open.iter().any(|p| pictured.contains(&p.object.as_str())) {
        close.extend(per_object(
            &open,
            |o| json!({"op": "uv_unwrap", "object": o}),
        ));
        if close.len() <= MAX_FIX_COMMANDS {
            c.repairs.push(("open_surfaces".into(), close));
        }
    }
    match &r.inside_out {
        Some(i) => c.most("inside_out", i.len() as u64, 0, || {
            (
                format!("faces point inwards: {}. Turn them", places(i)),
                if touch == FAR_TOUCH {
                    turn_parts(i, cavities)
                } else {
                    per_object(i, |o| json!({"op": "recalculate_normals", "object": o}))
                },
            )
        }),
        None => {
            c.skip("inside_out");
            warnings.push(json!(format!(
                "{} separate parts are too many to look for inside-out ones",
                r.parts
            )));
        }
    }
    c.most("finite", nan, 0, || {
        (
            format!(
                "numbers that are not finite (NaN) in {}: rebuild it",
                names(&nan_objects)
            ),
            vec![],
        )
    });

    // Skin.
    let (mut skinned, mut bad_sum, mut most) = (Vec::new(), 0u64, 0u64);
    for o in s.objects() {
        let Some(w) = o.mesh.skin_weights() else {
            continue;
        };
        for v in o.mesh.vertices() {
            let i = w.get(v.index());
            let sum: f32 = i.iter().map(|i| i.weight).sum();
            if !sum.is_finite() || (sum - 1.0).abs() > 1e-3 {
                bad_sum += 1;
            }
            most = most.max(i.iter().filter(|i| i.weight > 0.0).count() as u64);
        }
        skinned.push(&o.name);
    }
    match skinned.len() {
        1.. => {
            c.most("skin_weights", bad_sum, 0, || {
                (
                    "vertices whose weights do not sum to 1: normalize them, or weight the mesh again with auto_weights".into(),
                    skinned.iter().map(|o| json!({"op": "weights_normalize", "object": o})).collect(),
                )
            });
            c.most("skin_influences", most, 4, || {
                (
                    "at most 4 joints per vertex".into(),
                    skinned
                        .iter()
                        .map(|o| json!({"op": "weights_limit", "object": o, "limit": 4}))
                        .collect(),
                )
            });
        }
        0 => {
            c.skip("skin_weights");
            c.skip("skin_influences");
        }
    }
    // `make` fills it in ([`add_far`]).
    c.skip("far_triangles");

    let failed: Vec<Value> = c
        .list
        .iter()
        .filter(|x| x["ok"] == json!(false))
        .map(|x| x["id"].clone())
        .collect();
    let reply = json!({
        "schema_version": SCHEMA_VERSION,
        "ok": failed.is_empty(),
        "name": file_name,
        "budget": budget.name,
        "triangles": triangles,
        "bytes": disk,
        "far": null,
        "failed": failed,
        "checks": c.list,
        "warnings": warnings,
        "creature": null,
        "files": null,
    });
    Ok(Examined {
        reply,
        repairs: c.repairs,
        size,
        cavities: r.cavities,
    })
}

/// A result for people.
pub fn text(j: &Value) -> String {
    let mut t = format!(
        "{}: {} ({} budget)\n",
        j["name"].as_str().unwrap_or(""),
        if j["ok"] == json!(true) {
            "pass"
        } else {
            "FAIL"
        },
        j["budget"].as_str().unwrap_or("")
    );
    for c in j["checks"].as_array().into_iter().flatten() {
        let of = match &c["limit"] {
            Value::Null => String::new(),
            l => format!(" (limit {l})"),
        };
        let value = match &c["value"] {
            Value::Null => "does not apply".to_string(),
            v => v.to_string(),
        };
        let ok = if c["ok"] == json!(true) {
            "ok  "
        } else {
            "FAIL"
        };
        t.push_str(&format!(
            "  {ok} {}: {value}{of}\n",
            c["id"].as_str().unwrap_or("")
        ));
        if let Some(f) = c["fix"].as_str() {
            t.push_str(&format!("       fix: {f}\n"));
        }
    }
    for w in j["warnings"].as_array().into_iter().flatten() {
        t.push_str(&format!("  warning: {}\n", w.as_str().unwrap_or("")));
    }
    t
}

/// The reply and its exit code.
pub fn finish(j: Value) -> (Out, u8) {
    let code = if j["ok"] == json!(true) {
        0
    } else {
        EXIT_FAILED
    };
    let text = text(&j);
    (Out { json: j, text }, code)
}

/// `meshforge check FILE`.
pub fn check(path: &str, budget: &Budget) -> CliResult<(Out, u8)> {
    let name = load::stem(path);
    // Before the export, which splits the faces.
    let mut crossed = Vec::new();
    let mut export = |s: &mut Session| {
        for o in s.objects() {
            let w = o.mesh.crossed_outlines();
            crossed.extend(w.map(|w| json!(format!("{}: {w}", o.name))));
        }
        run::export_glb(s)
    };
    let (glb, disk) = if path.to_ascii_lowercase().ends_with(".mfs") {
        if !std::path::Path::new(path).exists() {
            return Err(CliError::io(format!("session '{path}' does not exist"))
                .hint("create it with 'meshforge apply --session FILE.mfs -e <command>'"));
        }
        let mut s = crate::session_file::SessionFile::open(path)?.1;
        let glb = export(&mut s)?.0;
        let n = glb.len() as u64;
        (glb, n)
    } else {
        let f = load::read_model(path)?;
        match f.format {
            Format::Glb => {
                let n = f.bytes.len() as u64;
                (f.bytes, n)
            }
            // The .gltf with the files it names; read_model has put them
            // into one document.
            Format::Gltf => {
                let n = load::size_on_disk(path);
                (f.bytes, n)
            }
            Format::Obj | Format::Ply | Format::Stl => {
                let mut s = Session::new();
                load::load_into(&mut s, &f, &name)?;
                let n = f.bytes.len() as u64;
                (export(&mut s)?.0, n)
            }
        }
    };
    let Examined {
        mut reply, repairs, ..
    } = examine(&glb, disk, &name, budget, None)?;
    if let Some(all) = reply["warnings"].as_array_mut() {
        all.append(&mut crossed);
    }
    // Runs a fix on the file as `apply --in` would, and checks the result.
    let after = |fix: &[Value]| -> Option<Value> {
        let file = ModelFile {
            path: name.clone(),
            format: Format::Glb,
            bytes: glb.clone(),
        };
        let mut s = Session::new();
        crate::limits::apply(&mut s, Some(u64::MAX), Some(u64::MAX));
        load::load_into(&mut s, &file, &name).ok()?;
        let r = run::apply_reply(&mut s, &json!(fix)).ok()?;
        if r["ok"] != json!(true) {
            return None;
        }
        let glb = run::export_glb(&mut s).ok()?.0;
        let n = glb.len() as u64;
        Some(examine(&glb, n, &name, budget, None).ok()?.reply)
    };
    offer(&mut reply, &repairs, &after);
    Ok(finish(reply))
}
