//! Streaming cloth for the browser (`cloth` feature): the CPU backend of
//! the runtime's `meshforge.cloth()`.
//!
//! A [`ClothEngine`] is a garment (any polygon mesh) plus moving colliders
//! (a mannequin) and pins bound to them (shoulders, collar). JavaScript
//! sets each collider's pose or transform for the end of the next step and
//! calls [`ClothEngine::step`]; the positions are then readable in place:
//! [`ClothEngine::positions_ptr`] is the solver's own vertex array (no
//! copy) and [`ClothEngine::normals_ptr`] area-weighted vertex normals
//! written after each step, both `x, y, z` per vertex in the order of the
//! input positions. The runtime wraps them as `Float32Array` views over
//! the wasm memory for a three.js `BufferGeometry`.
//!
//! The solver is `meshforge::ops::cloth::ClothSim` (XPBD, deterministic:
//! the same bits native and wasm32, any thread count).

use meshforge::ops::cloth::{
    fabric_preset, ClothCollider, ClothOptions, ClothReport, ClothSim, FabricPreset,
};
use meshforge::{Mesh, Point3};
use serde_json::{json, Map, Value};
use wasm_bindgen::prelude::*;

/// Jersey knit, the command API's uncalibrated preset (same numbers).
const JERSEY: FabricPreset = FabricPreset {
    name: "jersey",
    density: 0.2,
    stretch: 300.0,
    shear: 100.0,
    bend: 5e-6,
    damping: 1.0,
};

/// Presets [`ClothEngine::new`] accepts.
pub const PRESETS: [&str; 7] = ["cotton", "silk", "denim", "leather", "rubber", "wool", "jersey"];

/// Most colliders one cloth takes.
const MAX_COLLIDERS: usize = 16;

/// Option keys [`ClothEngine::new`] accepts (snake_case JSON).
const OPTION_KEYS: [&str; 15] = [
    "preset",
    "density",
    "stretch",
    "shear",
    "bend",
    "damping",
    "thickness",
    "friction",
    "fps",
    "substeps",
    "stretch_iterations",
    "gravity",
    "self_collision",
    "attachments",
    "attachment_slack",
];

/// What the engine keeps beside each collider.
struct ColliderMeta {
    /// Rest positions (as given), the base of `set_collider_transform`.
    rest: Vec<Point3>,
    /// Pose to reach, if one was set and not reached yet.
    target: Option<Vec<Point3>>,
    /// Where the motion to `target` started, and frames of it done.
    from: Option<Vec<Point3>>,
    done: u32,
}

/// Pins as given before the first step: vertices, and the collider they
/// are bound to (`None`: held where they are).
struct PinSet {
    verts: Vec<u32>,
    collider: Option<usize>,
}

/// A cloth simulation stepped from JavaScript.
#[wasm_bindgen]
pub struct ClothEngine {
    mesh: Mesh,
    opts: ClothOptions,
    preset: &'static str,
    colliders: Vec<ClothCollider>,
    meta: Vec<ColliderMeta>,
    pins: Vec<PinSet>,
    /// Built at the first step (pins are fixed then).
    sim: Option<ClothSim>,
    /// Render triangles (input vertex ids), for the normals.
    tris: Vec<u32>,
    /// Positions before the first step (a view target until then).
    start: Vec<Point3>,
    normals: Vec<f32>,
    pins_bound: usize,
}

fn err(field: &str, msg: impl std::fmt::Display) -> JsError {
    JsError::new(&format!("{field}: {msg}"))
}

fn points(flat: &[f32], what: &str) -> Result<Vec<Point3>, JsError> {
    if flat.is_empty() || flat.len() % 3 != 0 {
        return Err(err(what, format!("needs x, y, z per vertex; got {} numbers", flat.len())));
    }
    if flat.iter().any(|c| !c.is_finite()) {
        return Err(err(what, "has a non-finite coordinate"));
    }
    Ok(flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
}

fn num(v: &Value, k: &str) -> Result<f32, JsError> {
    v.as_f64()
        .map(|x| x as f32)
        .filter(|x| x.is_finite())
        .ok_or_else(|| err(k, format!("must be a finite number, got {v}")))
}

fn whole(v: &Value, k: &str) -> Result<u32, JsError> {
    v.as_u64()
        .and_then(|x| u32::try_from(x).ok())
        .ok_or_else(|| err(k, format!("must be a whole number, got {v}")))
}

fn flag(v: &Value, k: &str) -> Result<bool, JsError> {
    v.as_bool().ok_or_else(|| err(k, format!("must be true or false, got {v}")))
}

/// Options from JSON: a preset first, then explicit fields over it.
fn parse_options(json: &str) -> Result<(ClothOptions, &'static str), JsError> {
    let v: Value = if json.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(json).map_err(|e| err("options", e))?
    };
    let o = v.as_object().ok_or_else(|| err("options", "must be a JSON object"))?;
    if let Some(k) = o.keys().find(|k| !OPTION_KEYS.contains(&k.as_str())) {
        return Err(err(k, format!("unknown cloth option; known: {}", OPTION_KEYS.join(", "))));
    }
    let mut opts = ClothOptions::default();
    let mut preset = "default";
    if let Some(p) = o.get("preset") {
        let name = p.as_str().ok_or_else(|| err("preset", "must be a string"))?;
        // `fabric_preset` also knows the stiff hat fabrics (twill, felt),
        // which need shape matching this engine does not take yet: only
        // the listed presets.
        let fp = if name == "jersey" {
            Some(JERSEY)
        } else if PRESETS.contains(&name) {
            fabric_preset(name)
        } else {
            None
        };
        let fp = fp.ok_or_else(|| {
            if fabric_preset(name).is_some() {
                err(
                    "preset",
                    format!(
                        "preset '{name}' needs shape matching, which this engine does not support yet; use cloth_simulate, or one of {}",
                        PRESETS.join(", ")
                    ),
                )
            } else {
                err("preset", format!("unknown preset '{name}'; one of {}", PRESETS.join(", ")))
            }
        })?;
        fp.apply(&mut opts);
        preset = PRESETS.iter().find(|&&n| n == name).copied().unwrap_or("default");
    }
    for (k, val) in o {
        match k.as_str() {
            "preset" => {}
            "density" => opts.density = num(val, k)?,
            "stretch" => opts.stretch = num(val, k)?,
            "shear" => opts.shear = num(val, k)?,
            "bend" => opts.bend = num(val, k)?,
            "damping" => opts.damping = num(val, k)?,
            "thickness" => opts.thickness = num(val, k)?,
            "friction" => opts.friction = num(val, k)?,
            "fps" => opts.fps = num(val, k)?,
            "attachment_slack" => opts.attachment_slack = num(val, k)?,
            "substeps" => opts.substeps = whole(val, k)?,
            "stretch_iterations" => opts.stretch_iterations = whole(val, k)?,
            "self_collision" => opts.self_collision = flag(val, k)?,
            "attachments" => opts.attachments = flag(val, k)?,
            "gravity" => {
                let a = val.as_array().filter(|a| a.len() == 3).ok_or_else(|| err(k, "must be [x, y, z]"))?;
                opts.gravity = [num(&a[0], k)?, num(&a[1], k)?, num(&a[2], k)?];
            }
            _ => unreachable!("checked above"),
        }
    }
    opts.validate().map_err(|e| JsError::new(&e.to_string()))?;
    Ok((opts, preset))
}

/// How far a collider matrix's last row may be from 0, 0, 0, 1.
const AFFINE_TOLERANCE: f32 = 1e-5;

/// The most frames one `step`/`advance` call runs (the JS wrapper checks
/// `frames` against this before it queues a step).
#[wasm_bindgen]
pub fn cloth_max_frames() -> u32 {
    meshforge::ops::cloth::MAX_FRAMES
}

/// `M · p` for a column-major 4x4 matrix (three.js `Matrix4.elements`),
/// affine (checked by `set_collider_transform`), so w is 1.
fn transform(m: &[f32], p: Point3) -> Point3 {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

fn lerp(a: Point3, b: Point3, t: f32) -> Point3 {
    if t >= 1.0 {
        b
    } else {
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
    }
}

/// Area-weighted vertex normals of `tris` over `x` into `out`.
pub(crate) fn vertex_normals(x: &[Point3], tris: &[u32], out: &mut [f32]) {
    out.fill(0.0);
    for t in tris.chunks_exact(3) {
        let (a, b, c) = (x[t[0] as usize], x[t[1] as usize], x[t[2] as usize]);
        let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        for &i in t {
            let o = &mut out[i as usize * 3..i as usize * 3 + 3];
            o[0] += n[0];
            o[1] += n[1];
            o[2] += n[2];
        }
    }
    for o in out.chunks_exact_mut(3) {
        let l = (o[0] * o[0] + o[1] * o[1] + o[2] * o[2]).sqrt();
        if l > 0.0 {
            let s = 1.0 / l;
            o[0] *= s;
            o[1] *= s;
            o[2] *= s;
        }
    }
}

#[wasm_bindgen]
impl ClothEngine {
    /// A cloth from `positions` (`x, y, z` per vertex) and faces: `indices`
    /// are triangles, or polygons of `face_sizes` corners each when given
    /// (quads get shear springs across both diagonals). `options_json`: a
    /// JSON object, snake_case (`preset`, `density`, `stretch`, `shear`,
    /// `bend`, `damping`, `thickness`, `friction`, `fps`, `substeps`,
    /// `stretch_iterations`, `gravity`, `self_collision`, `attachments`,
    /// `attachment_slack`), a preset first and the other fields over it.
    #[wasm_bindgen(constructor)]
    pub fn new(
        positions: &[f32],
        indices: &[u32],
        face_sizes: Option<Vec<u32>>,
        options_json: &str,
    ) -> Result<ClothEngine, JsError> {
        let (opts, preset) = parse_options(options_json)?;
        let pos = points(positions, "positions")?;
        let n = pos.len();
        let offsets: Vec<u32> = match &face_sizes {
            Some(sizes) => {
                let mut o = Vec::with_capacity(sizes.len() + 1);
                o.push(0u32);
                for &s in sizes {
                    if s < 3 {
                        return Err(err("faceSizes", format!("a face needs 3 or more corners, got {s}")));
                    }
                    let next = o[o.len() - 1].checked_add(s).ok_or_else(|| err("faceSizes", "too many corners"))?;
                    o.push(next);
                }
                o
            }
            None => {
                if indices.len() % 3 != 0 {
                    return Err(err("indices", "triangles need 3 indices each (or give faceSizes)"));
                }
                (0..=indices.len() as u32 / 3).map(|f| f * 3).collect()
            }
        };
        if offsets[offsets.len() - 1] as usize != indices.len() {
            return Err(err("faceSizes", format!("add up to {} corners, indices has {}", offsets[offsets.len() - 1], indices.len())));
        }
        if let Some(&i) = indices.iter().find(|&&i| i as usize >= n) {
            return Err(err("indices", format!("index {i} is out of range ({n} vertices)")));
        }
        let (mesh, rep) = Mesh::from_flat_polygons(&pos, indices, &offsets).map_err(|e| err("mesh", e))?;
        if mesh.vertex_slots() != n || !rep.is_clean() {
            return Err(err(
                "mesh",
                format!(
                    "needs repair ({} vertices split, {} faces dropped, {} edges cut): weld seams, fix fans, remove degenerate faces (a corner repeated) and wind every face the same way (an edge used once in each direction) first, so positions keep the input's order and every face and seam is simulated",
                    rep.split_vertices,
                    rep.dropped_faces.len(),
                    rep.nonmanifold_edges
                ),
            ));
        }
        if mesh.num_faces() == 0 {
            return Err(err("mesh", "has no faces"));
        }
        let tris: Vec<u32> = mesh.to_triangles().into_iter().flatten().collect();
        let mut normals = vec![0.0; n * 3];
        vertex_normals(&pos, &tris, &mut normals);
        Ok(ClothEngine {
            mesh,
            opts,
            preset,
            colliders: Vec::new(),
            meta: Vec::new(),
            pins: Vec::new(),
            sim: None,
            tris,
            start: pos,
            normals,
            pins_bound: 0,
        })
    }

    /// Adds a collider (a closed surface such as a mannequin, or a floor
    /// facing the cloth) from triangles; returns its index. It can move:
    /// see [`ClothEngine::set_collider_transform`] and
    /// [`ClothEngine::set_collider_pose`]. Only before the first step.
    pub fn add_collider(&mut self, positions: &[f32], indices: &[u32]) -> Result<u32, JsError> {
        if self.sim.is_some() {
            return Err(err("colliders", "add colliders before the first step"));
        }
        if self.colliders.len() >= MAX_COLLIDERS {
            return Err(err("colliders", format!("at most {MAX_COLLIDERS}; join small colliders into one mesh")));
        }
        let pos = points(positions, "collider positions")?;
        if indices.is_empty() || indices.len() % 3 != 0 {
            return Err(err("collider indices", "needs 3 indices per triangle"));
        }
        let tris: Vec<[u32; 3]> = indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
        let collider = ClothCollider::from_triangles_moving(pos.clone(), tris)
            .ok_or_else(|| err("collider indices", "has no triangles or an index out of range"))?;
        self.colliders.push(collider);
        self.meta.push(ColliderMeta { rest: pos, target: None, from: None, done: 0 });
        Ok(self.colliders.len() as u32 - 1)
    }

    /// Pins `vertices`: held where they are (`collider` < 0), or bound to
    /// collider `collider`'s surface at its closest point now (a collar on
    /// a mannequin), following it exactly as it moves. Only before the
    /// first step. Returns the number of vertices.
    pub fn pin(&mut self, vertices: &[u32], collider: i32) -> Result<u32, JsError> {
        if self.sim.is_some() {
            return Err(err("pins", "pin vertices before the first step"));
        }
        let n = self.start.len();
        if let Some(&v) = vertices.iter().find(|&&v| v as usize >= n) {
            return Err(err("pins", format!("vertex {v} is out of range ({n} vertices)")));
        }
        let collider = if collider < 0 {
            None
        } else if (collider as usize) < self.colliders.len() {
            Some(collider as usize)
        } else {
            return Err(err("pins", format!("collider {collider} does not exist ({} added)", self.colliders.len())));
        };
        self.pins.push(PinSet { verts: vertices.to_vec(), collider });
        Ok(vertices.len() as u32)
    }

    /// Sets collider `index`'s pose at the end of the next step to its
    /// rest positions transformed by `matrix` (16 numbers, column-major:
    /// three.js `Matrix4.elements`).
    pub fn set_collider_transform(&mut self, index: u32, matrix: &[f32]) -> Result<(), JsError> {
        if matrix.len() != 16 || matrix.iter().any(|m| !m.is_finite()) {
            return Err(err("matrix", "needs 16 finite numbers (column-major)"));
        }
        // An affine transform: the last row (elements 3, 7, 11, 15 in
        // column-major order) is 0, 0, 0, 1, within AFFINE_TOLERANCE (float32
        // matrix pipelines give 0.99999994). A projective one would divide
        // by w, which a pose of a rigid body never needs; w is taken as 1.
        let t = AFFINE_TOLERANCE;
        if matrix[3].abs() > t || matrix[7].abs() > t || matrix[11].abs() > t || (matrix[15] - 1.0).abs() > t {
            return Err(err(
                "matrix",
                format!(
                    "the last row must be 0, 0, 0, 1 (an affine transform), got {}, {}, {}, {}: is it row-major? pass THREE.Matrix4.elements",
                    matrix[3], matrix[7], matrix[11], matrix[15]
                ),
            ));
        }
        let c = self
            .meta
            .get_mut(index as usize)
            .ok_or_else(|| err("collider", format!("{index} does not exist")))?;
        c.target = Some(c.rest.iter().map(|&p| transform(matrix, p)).collect());
        c.from = None;
        Ok(())
    }

    /// Sets collider `index`'s pose at the end of the next step: one
    /// `x, y, z` per collider vertex (a deformed body).
    pub fn set_collider_pose(&mut self, index: u32, positions: &[f32]) -> Result<(), JsError> {
        let pos = points(positions, "pose")?;
        let c = self
            .meta
            .get_mut(index as usize)
            .ok_or_else(|| err("collider", format!("{index} does not exist")))?;
        if pos.len() != c.rest.len() {
            return Err(err("pose", format!("has {} vertices, the collider {}", pos.len(), c.rest.len())));
        }
        c.target = Some(pos);
        c.from = None;
        Ok(())
    }

    fn build(&mut self) -> Result<(), JsError> {
        let mut all: Vec<u32> = self.pins.iter().flat_map(|p| p.verts.iter().copied()).collect();
        all.sort_unstable();
        all.dedup();
        let mut sim = ClothSim::new(&self.mesh, &all, &self.opts).map_err(|e| JsError::new(&e.to_string()))?;
        let mut bound = 0;
        for p in &self.pins {
            if let Some(ci) = p.collider {
                bound += sim
                    .bind_pins(&self.colliders[ci], ci, &p.verts)
                    .map_err(|e| JsError::new(&e.to_string()))?;
            }
        }
        self.pins_bound = bound;
        self.sim = Some(sim);
        Ok(())
    }

    /// Simulates `frames` frames (at `fps`, `substeps` each). Colliders
    /// with a pose set go linearly from where they are to it over the
    /// frames; the others hold still. Then the positions and normals hold
    /// the last frame. Returns the frames run.
    pub fn step(&mut self, frames: u32) -> Result<u32, JsError> {
        self.advance(frames, frames)
    }

    /// Like `step`, for a pose set to be reached `span` frames after it
    /// was set, of which this call runs `frames` (`span` 4 and four calls
    /// of 1 frame give the same result as one `step(4)`, with the cloth
    /// readable after each frame). A collider holds its pose once reached.
    pub fn advance(&mut self, frames: u32, span: u32) -> Result<u32, JsError> {
        if frames == 0 || frames > meshforge::ops::cloth::MAX_FRAMES {
            return Err(err("frames", format!("must be in 1..={}", meshforge::ops::cloth::MAX_FRAMES)));
        }
        if span == 0 {
            return Err(err("span", "must be at least 1"));
        }
        if self.sim.is_none() {
            self.build()?;
        }
        let sim = self.sim.as_mut().expect("built above");
        for (m, c) in self.meta.iter_mut().zip(&self.colliders) {
            if m.target.is_some() && m.from.is_none() {
                m.from = Some(c.positions().unwrap_or(&m.rest).to_vec());
                m.done = 0;
            }
        }
        let mut poses: Vec<Option<Vec<Point3>>> = vec![None; self.colliders.len()];
        let mut result = Ok(());
        for _ in 0..frames {
            for (k, m) in self.meta.iter_mut().enumerate() {
                poses[k] = None;
                if let (Some(to), Some(from)) = (&m.target, &m.from) {
                    m.done += 1;
                    let t = m.done as f32 / span as f32;
                    let p = poses[k].insert(Vec::with_capacity(to.len()));
                    p.extend(from.iter().zip(to).map(|(a, b)| lerp(*a, *b, t)));
                    if m.done >= span {
                        m.target = None;
                        m.from = None;
                    }
                }
            }
            let refs: Vec<Option<&[Point3]>> = poses.iter().map(|p| p.as_deref()).collect();
            if let Err(e) = sim.step_frame_moving(&mut self.colliders, &refs) {
                result = Err(JsError::new(&e.to_string()));
                break;
            }
        }
        result?;
        vertex_normals(sim.positions(), &self.tris, &mut self.normals);
        Ok(frames)
    }

    /// The current positions (`x, y, z` per vertex, input order).
    fn current(&self) -> &[Point3] {
        self.sim.as_ref().map_or(&self.start, |s| s.positions())
    }

    /// Byte offset in wasm memory of the positions: `vertex_count() * 3`
    /// `f32`s, the solver's own array (no copy). Valid until the next
    /// `step` or `free`; a view over it must be rebuilt when the memory
    /// grows (its buffer changes).
    pub fn positions_ptr(&self) -> u32 {
        self.current().as_ptr() as usize as u32
    }

    /// Byte offset of the vertex normals (`vertex_count() * 3` `f32`s,
    /// unit, area-weighted), updated by each `step`.
    pub fn normals_ptr(&self) -> u32 {
        self.normals.as_ptr() as usize as u32
    }

    /// A copy of the positions (`Float32Array`).
    pub fn positions(&self) -> Vec<f32> {
        self.current().iter().flatten().copied().collect()
    }

    /// A copy of the normals (`Float32Array`).
    pub fn normals(&self) -> Vec<f32> {
        self.normals.clone()
    }

    /// Vertices of the cloth (as given).
    pub fn vertex_count(&self) -> u32 {
        self.start.len() as u32
    }

    /// Render triangles (`Uint32Array`, 3 vertex ids each, CCW front): the
    /// faces as given, polygons fanned.
    pub fn indices(&self) -> Vec<u32> {
        self.tris.clone()
    }

    /// Frames simulated so far.
    pub fn frame(&self) -> u32 {
        self.sim.as_ref().map_or(0, |s| s.frame())
    }

    /// Colliders added.
    pub fn collider_count(&self) -> u32 {
        self.colliders.len() as u32
    }

    /// Heap bytes of the simulation (0 before the first step).
    pub fn memory_bytes(&self) -> f64 {
        self.sim.as_ref().map_or(0, |s| s.memory_bytes()) as f64
    }

    /// The backend that runs this engine: always `"cpu"`.
    pub fn backend(&self) -> String {
        "cpu".into()
    }

    /// The simulation so far as JSON: `{backend, preset, frames, seconds,
    /// at_rest, rest_frame, rms_speed, max_speed, max_strain, p95_strain,
    /// pinned, pins_bound, pin_drift, penetrations, max_penetration,
    /// fast_collider_frames, vertices, substeps, fps, threads}`.
    pub fn report_json(&self) -> String {
        let refs: Vec<&ClothCollider> = self.colliders.iter().collect();
        let rep = self.sim.as_ref().map(|s| s.report(&refs)).unwrap_or_default();
        let ClothReport {
            frames,
            seconds,
            rest_frame,
            rms_speed,
            max_speed,
            max_strain,
            p95_strain,
            penetrations,
            max_penetration,
            pinned,
            ..
        } = rep;
        json!({
            "backend": "cpu",
            "preset": self.preset,
            "frames": frames,
            "seconds": seconds,
            "at_rest": rest_frame.is_some(),
            "rest_frame": rest_frame,
            "rms_speed": rms_speed,
            "max_speed": max_speed,
            "max_strain": max_strain,
            "p95_strain": p95_strain,
            "pinned": pinned,
            "pins_bound": self.pins_bound,
            "pin_drift": self.sim.as_ref().map_or(0.0, |s| s.pin_drift(&refs)),
            "penetrations": penetrations,
            "max_penetration": max_penetration,
            "fast_collider_frames": self.sim.as_ref().map_or(0, |s| s.fast_collider_frames()),
            "vertices": self.start.len(),
            "substeps": self.opts.substeps,
            "fps": self.opts.fps,
            "threads": threads(),
        })
        .to_string()
    }
}

/// Threads the solver may use (1 without the `threads` build).
fn threads() -> usize {
    #[cfg(feature = "threads")]
    {
        rayon::current_num_threads()
    }
    #[cfg(not(feature = "threads"))]
    {
        1
    }
}

/// Cloth presets ([`ClothEngine::new`]'s `preset`) as a JSON array of
/// `{name, density, stretch, shear, bend, damping}`.
#[wasm_bindgen]
pub fn cloth_presets_json() -> String {
    let all = meshforge::ops::cloth::FABRIC_PRESETS.iter().chain(std::iter::once(&JERSEY));
    Value::Array(
        all.map(|p| {
            json!({"name": p.name, "density": p.density, "stretch": p.stretch, "shear": p.shear, "bend": p.bend, "damping": p.damping})
        })
        .collect(),
    )
    .to_string()
}

/// Hooks for the GPU engine (feature `gpu`, gpu_cloth.rs): the same setup,
/// collider motion and report as the CPU path, and the hand-over to the
/// CPU after a GPU failure.
#[cfg(feature = "gpu")]
impl ClothEngine {
    /// Builds the solver (pins fixed) if not yet built; returns it.
    pub(crate) fn prepare(&mut self) -> Result<&ClothSim, JsError> {
        if self.sim.is_none() {
            self.build()?;
        }
        Ok(self.sim.as_ref().expect("built above"))
    }

    /// The solver, once built.
    pub(crate) fn sim_ref(&self) -> Option<&ClothSim> {
        self.sim.as_ref()
    }

    pub(crate) fn colliders(&self) -> &[ClothCollider] {
        &self.colliders
    }

    pub(crate) fn colliders_mut(&mut self) -> &mut [ClothCollider] {
        &mut self.colliders
    }

    pub(crate) fn render_triangles(&self) -> &[u32] {
        &self.tris
    }

    pub(crate) fn options(&self) -> &ClothOptions {
        &self.opts
    }

    /// As `advance` does before its frames (the same code: kept apart so
    /// the build without `gpu` compiles exactly as before;
    /// `gpu_hooks_step_like_advance` checks they agree).
    pub(crate) fn start_motion(&mut self) {
        for (m, c) in self.meta.iter_mut().zip(&self.colliders) {
            if m.target.is_some() && m.from.is_none() {
                m.from = Some(c.positions().unwrap_or(&m.rest).to_vec());
                m.done = 0;
            }
        }
    }

    /// As `advance` does before each frame.
    pub(crate) fn next_poses(&mut self, span: u32, poses: &mut [Option<Vec<Point3>>]) {
        for (k, m) in self.meta.iter_mut().enumerate() {
            poses[k] = None;
            if let (Some(to), Some(from)) = (&m.target, &m.from) {
                m.done += 1;
                let t = m.done as f32 / span as f32;
                let p = poses[k].insert(Vec::with_capacity(to.len()));
                p.extend(from.iter().zip(to).map(|(a, b)| lerp(*a, *b, t)));
                if m.done >= span {
                    m.target = None;
                    m.from = None;
                }
            }
        }
    }

    /// Takes `sim` as this engine's state (the GPU's, to report on it or
    /// to carry on here on the CPU) and refreshes the normals.
    pub(crate) fn take_sim(&mut self, sim: ClothSim) {
        vertex_normals(sim.positions(), &self.tris, &mut self.normals);
        self.sim = Some(sim);
    }

    /// One frame on the CPU with `poses` already worked out (the frame a
    /// GPU failure left to run).
    pub(crate) fn cpu_frame(&mut self, poses: &[Option<&[Point3]>]) -> Result<(), JsError> {
        let sim = self.sim.as_mut().ok_or_else(|| JsError::new("cloth: not built"))?;
        sim.step_frame_moving(&mut self.colliders, poses).map_err(|e| JsError::new(&e.to_string()))?;
        vertex_normals(sim.positions(), &self.tris, &mut self.normals);
        Ok(())
    }

    /// Hands the solver over (to the GPU, which then holds the only copy).
    pub(crate) fn take_sim_out(&mut self) -> Option<ClothSim> {
        self.sim.take()
    }

    /// `report_json` on `sim` (the GPU's state) instead of the engine's
    /// own: the same code, kept apart so the build without `gpu` compiles
    /// as before (`gpu_report_is_the_cpu_report` keeps them equal).
    pub(crate) fn report_value_for(&self, sim: Option<&ClothSim>) -> serde_json::Value {
        let refs: Vec<&ClothCollider> = self.colliders.iter().collect();
        let rep = sim.map(|s| s.report(&refs)).unwrap_or_default();
        let ClothReport {
            frames,
            seconds,
            rest_frame,
            rms_speed,
            max_speed,
            max_strain,
            p95_strain,
            penetrations,
            max_penetration,
            pinned,
            ..
        } = rep;
        json!({
            "backend": "cpu",
            "preset": self.preset,
            "frames": frames,
            "seconds": seconds,
            "at_rest": rest_frame.is_some(),
            "rest_frame": rest_frame,
            "rms_speed": rms_speed,
            "max_speed": max_speed,
            "max_strain": max_strain,
            "p95_strain": p95_strain,
            "pinned": pinned,
            "pins_bound": self.pins_bound,
            "pin_drift": sim.map_or(0.0, |s| s.pin_drift(&refs)),
            "penetrations": penetrations,
            "max_penetration": max_penetration,
            "fast_collider_frames": sim.map_or(0, |s| s.fast_collider_frames()),
            "vertices": self.start.len(),
            "substeps": self.opts.substeps,
            "fps": self.opts.fps,
            "threads": threads(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `n x n` quad grid of `size` m in the xy plane, top edge at `top`.
    fn grid(n: u32, size: f32, top: f32) -> (Vec<f32>, Vec<u32>, Vec<u32>) {
        let mut p = Vec::new();
        for j in 0..=n {
            for i in 0..=n {
                p.extend([i as f32 / n as f32 * size - size / 2.0, top - j as f32 / n as f32 * size, 0.05]);
            }
        }
        let mut q = Vec::new();
        for j in 0..n {
            for i in 0..n {
                let a = j * (n + 1) + i;
                q.extend([a, a + n + 1, a + n + 2, a + 1]);
            }
        }
        let sizes = vec![4; (n * n) as usize];
        (p, q, sizes)
    }

    /// A closed box `[-h, h]^3` around the origin (12 triangles, outward).
    fn cube(h: f32) -> (Vec<f32>, Vec<u32>) {
        let mut p = Vec::new();
        for k in 0..8 {
            p.extend([if k & 1 == 0 { -h } else { h }, if k & 2 == 0 { -h } else { h }, if k & 4 == 0 { -h } else { h }]);
        }
        let quads = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
        let t = quads.iter().flat_map(|q| [q[0], q[1], q[2], q[0], q[2], q[3]]).collect();
        (p, t)
    }

    fn rot_y(deg: f32, tx: f32) -> [f32; 16] {
        let (s, c) = deg.to_radians().sin_cos();
        [c, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, c, 0.0, tx, 0.0, 0.0, 1.0]
    }

    fn engine(n: u32) -> ClothEngine {
        let (p, q, sizes) = grid(n, 0.4, 0.05);
        let mut e = ClothEngine::new(&p, &q, Some(sizes), r#"{"preset":"cotton","substeps":12,"fps":30}"#)
            .unwrap_or_else(|_| panic!("engine"));
        let (cp, ct) = cube(0.05);
        assert_eq!(e.add_collider(&cp, &ct).ok(), Some(0));
        let top: Vec<u32> = (0..=n).collect();
        assert_eq!(e.pin(&top, 0).ok(), Some(n + 1));
        e
    }

    /// The GPU engine's hooks (start_motion, next_poses, cpu_frame) step
    /// the cloth exactly as `advance`: the motion code is kept twice so the
    /// build without `gpu` compiles as before, and this keeps them equal.
    #[cfg(feature = "gpu")]
    #[test]
    fn gpu_hooks_step_like_advance() {
        let n = 8;
        let (mut a, mut b) = (engine(n), engine(n));
        b.prepare().unwrap_or_else(|_| panic!("prepare"));
        let mut poses: Vec<Option<Vec<Point3>>> = vec![None; 1];
        for k in 1..=3u32 {
            // A pose spread over 4 frames, stepped 2 then 2.
            let m = rot_y(10.0 * k as f32, 0.02 * k as f32);
            assert!(a.set_collider_transform(0, &m).is_ok() && b.set_collider_transform(0, &m).is_ok());
            for _ in 0..2 {
                assert!(a.advance(2, 4).is_ok());
                b.start_motion();
                for _ in 0..2 {
                    b.next_poses(4, &mut poses);
                    let refs: Vec<Option<&[Point3]>> = poses.iter().map(|p| p.as_deref()).collect();
                    assert!(b.cpu_frame(&refs).is_ok());
                }
            }
        }
        let bits = |e: &ClothEngine| e.positions().iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(a.frame(), 12);
        assert_eq!(b.frame(), 12);
        assert_eq!(bits(&a), bits(&b));
        assert_eq!(a.normals(), b.normals());
    }

    /// The GPU engine's report (`report_value_for`) is `report_json`'s,
    /// before and after steps.
    #[cfg(feature = "gpu")]
    #[test]
    fn gpu_report_is_the_cpu_report() {
        let mut e = engine(6);
        assert_eq!(e.report_value_for(e.sim_ref()).to_string(), e.report_json());
        assert!(e.set_collider_transform(0, &rot_y(20.0, 0.03)).is_ok());
        assert!(e.advance(4, 4).is_ok());
        assert_eq!(e.report_value_for(e.sim_ref()).to_string(), e.report_json());
    }

    /// Positions read through the pointer (what the JS view sees) are the
    /// copy's, pins follow the turning box, and the run is the same as
    /// `ClothSim` driven directly with the same poses.
    #[test]
    fn streams_the_solver_positions() {
        let n = 12;
        let mut e = engine(n);
        assert_eq!(e.frame(), 0);
        assert_eq!(e.positions().len(), (n as usize + 1).pow(2) * 3);
        let start = e.positions();
        for f in 1..=10 {
            assert!(e.set_collider_transform(0, &rot_y(3.0 * f as f32, 0.01 * f as f32)).is_ok());
            assert!(e.step(1).is_ok());
        }
        assert_eq!(e.frame(), 10);
        let pos = e.positions();
        assert!(pos.iter().all(|c| c.is_finite()));
        assert_ne!(pos, start);
        // The pointer is the solver's array (truncated to 32 bits off wasm32).
        assert_eq!(e.positions_ptr(), e.sim.as_ref().map(|s| s.positions().as_ptr() as usize as u32).unwrap_or(0));
        let n3 = e.normals();
        assert!(n3.chunks_exact(3).all(|v| ((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() - 1.0).abs() < 1e-3));
        let rep: Value = serde_json::from_str(&e.report_json()).unwrap_or(Value::Null);
        assert_eq!(rep["backend"], "cpu");
        assert_eq!(rep["pins_bound"], n + 1);
        assert_eq!(rep["frames"], 10);
        assert!(rep["pin_drift"].as_f64().unwrap_or(1.0) < 1e-4, "{rep}");

        // The same run through ClothSim directly.
        let (p, q, sizes) = grid(n, 0.4, 0.05);
        let pts: Vec<Point3> = p.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        let mut offs = vec![0u32];
        for s in &sizes {
            offs.push(offs[offs.len() - 1] + s);
        }
        let (mesh, _) = Mesh::from_flat_polygons(&pts, &q, &offs).unwrap_or_else(|_| panic!("mesh"));
        let (opts, _) = parse_options(r#"{"preset":"cotton","substeps":12,"fps":30}"#).unwrap_or_else(|_| panic!("opts"));
        let top: Vec<u32> = (0..=n).collect();
        let mut sim = ClothSim::new(&mesh, &top, &opts).unwrap_or_else(|_| panic!("sim"));
        let (cp, ct) = cube(0.05);
        let rest: Vec<Point3> = cp.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        let tris = ct.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
        let mut cs = vec![ClothCollider::from_triangles_moving(rest.clone(), tris).unwrap_or_else(|| panic!("collider"))];
        sim.bind_pins(&cs[0], 0, &top).unwrap_or_else(|_| panic!("bind"));
        for f in 1..=10 {
            let m = rot_y(3.0 * f as f32, 0.01 * f as f32);
            let pose: Vec<Point3> = rest.iter().map(|&p| transform(&m, p)).collect();
            sim.step_frame_moving(&mut cs, &[Some(&pose)]).unwrap_or_else(|_| panic!("step"));
        }
        let direct: Vec<f32> = sim.positions().iter().flatten().copied().collect();
        assert_eq!(pos, direct);
    }

    /// `step(k)` with one pose goes there linearly over the k frames: the
    /// same as k one-frame steps with the interpolated poses.
    #[test]
    fn multi_frame_step_interpolates_the_pose() {
        let mut a = engine(8);
        let mut b = engine(8);
        assert!(a.set_collider_transform(0, &rot_y(0.0, 0.04)).is_ok());
        assert!(a.step(4).is_ok());
        for f in 1..=4 {
            assert!(b.set_collider_transform(0, &rot_y(0.0, 0.01 * f as f32)).is_ok());
            assert!(b.step(1).is_ok());
        }
        let mut c = engine(8);
        assert!(c.set_collider_transform(0, &rot_y(0.0, 0.04)).is_ok());
        for _ in 0..4 {
            assert!(c.advance(1, 4).is_ok());
        }
        assert_eq!(a.positions(), c.positions());
        assert_eq!(a.frame(), 4);
        let (pa, pb) = (a.positions(), b.positions());
        let d = pa.iter().zip(&pb).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max);
        assert!(d < 1e-5, "{d}");
        // Without a new pose the collider holds still.
        assert!(a.step(2).is_ok());
        assert_eq!(a.colliders[0].positions().map(|p| p[7]), b.colliders[0].positions().map(|p| p[7]));
    }

    #[test]
    fn options_parse_presets_and_overrides() {
        let (o, p) = parse_options(r#"{"preset":"denim","substeps":10,"gravity":[0,-5,0]}"#).unwrap_or_else(|_| panic!());
        assert_eq!(p, "denim");
        assert_eq!(o.substeps, 10);
        assert_eq!(o.gravity, [0.0, -5.0, 0.0]);
        assert_eq!(o.density, fabric_preset("denim").map_or(0.0, |d| d.density));
        let (o, p) = parse_options("").unwrap_or_else(|_| panic!());
        assert_eq!((o, p), (ClothOptions::default(), "default"));
        let (o, _) = parse_options(r#"{"preset":"jersey"}"#).unwrap_or_else(|_| panic!());
        assert_eq!(o.stretch, 300.0);
        let all: Value = serde_json::from_str(&cloth_presets_json()).unwrap_or(Value::Null);
        assert_eq!(all.as_array().map(|a| a.len()), Some(PRESETS.len()));
    }
}
