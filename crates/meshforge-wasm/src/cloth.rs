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

use meshforge::ops::cloth::budget;
use meshforge::ops::cloth::presets::{shape_stiffness_of, SHAPE_PRESETS};
use meshforge::ops::cloth::{
    crossings_triangles_capped, fabric_preset, BendModel, ClothCollider, ClothError, ClothOptions, ClothReport,
    ClothRest, ClothSim, FabricPreset, RestBend, RestMetric, RestPanels, SelfExclusion, UntangleOptions,
    CROSSING_MAX_TESTS,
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

/// Presets [`ClothEngine::new`] accepts: the soft fabrics, then the stiff
/// ones (the last three: `SHAPE_PRESETS`), which turn shape matching on.
pub const PRESETS: [&str; 10] =
    ["cotton", "silk", "denim", "leather", "rubber", "wool", "jersey", "twill", "twill_structured", "felt"];

/// Most colliders one cloth takes.
const MAX_COLLIDERS: usize = 16;

/// Option keys [`ClothEngine::new`] accepts (snake_case JSON).
const OPTION_KEYS: [&str; 23] = [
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
    "self_exclusion",
    "edge_contact",
    "attachments",
    "attachment_slack",
    "solver_iterations",
    "shape_stiffness",
    "shape_radius",
    "shape_levels",
    "bend_scale",
    "stretch_scale",
];

/// What `parse_options` gives besides the solver options: the preset's
/// name, and the per-vertex fields, sized once the vertex count is known.
struct Parsed {
    opts: ClothOptions,
    preset: &'static str,
    /// `shape_stiffness` for every vertex (a number, or the preset's).
    shape_all: Option<f32>,
    /// Per-vertex `shape_stiffness`, `bend_scale`, `stretch_scale` arrays.
    /// Per-vertex fields as given (`None`: not given), checked against the
    /// vertex count in `ClothEngine::new`.
    per_vertex: [(&'static str, Option<Vec<f32>>); 3],
    /// `shape_radius` or `shape_levels` was given.
    shape_shape: bool,
}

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
    /// `shape_radius` or `shape_levels` was given (for the warning).
    shape_shape: bool,
    /// The colliders' triangles, for the memory and work budgets.
    collider_tris: u64,
    /// The rest set by `set_rest` (`None`: the start shape).
    rest: Option<ClothRest>,
}

fn err(field: &str, m: impl std::fmt::Display) -> JsError {
    JsError::new(&msg(field, m))
}

/// `field: message`, the error text the runtime reads the field from (a
/// `String`, so the option parsing is testable off wasm32, where a
/// `JsError` cannot be made).
fn msg(field: &str, m: impl std::fmt::Display) -> String {
    format!("{field}: {m}")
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

fn num(v: &Value, k: &str) -> Result<f32, String> {
    v.as_f64()
        .map(|x| x as f32)
        .filter(|x| x.is_finite())
        .ok_or_else(|| msg(k, format!("must be a finite number, got {v}")))
}

fn whole(v: &Value, k: &str) -> Result<u32, String> {
    v.as_u64()
        .and_then(|x| u32::try_from(x).ok())
        .ok_or_else(|| msg(k, format!("must be a whole number, got {v}")))
}

fn flag(v: &Value, k: &str) -> Result<bool, String> {
    v.as_bool().ok_or_else(|| msg(k, format!("must be true or false, got {v}")))
}

/// What a per-vertex field takes: only `shape_stiffness` also takes one
/// number for every vertex.
fn per_vertex_wanted(k: &str) -> &'static str {
    if k == "shape_stiffness" {
        "one number, or an array of numbers with one per vertex"
    } else {
        "an array of numbers with one per vertex"
    }
}

/// A per-vertex array of finite numbers.
fn numbers(v: &Value, k: &str) -> Result<Vec<f32>, String> {
    let a = v.as_array().ok_or_else(|| msg(k, format!("must be {}, got {v}", per_vertex_wanted(k))))?;
    a.iter()
        .enumerate()
        .map(|(i, x)| x.as_f64().map(|x| x as f32).filter(|x| x.is_finite()).ok_or_else(|| msg(k, format!("[{i}] must be a finite number, got {x}"))))
        .collect()
}

/// Options from JSON: a preset first, then explicit fields over it.
fn parse_options(json: &str) -> Result<Parsed, String> {
    let v: Value = if json.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(json).map_err(|e| msg("options", e))?
    };
    let o = v.as_object().ok_or_else(|| msg("options", "must be a JSON object"))?;
    if let Some(k) = o.keys().find(|k| !OPTION_KEYS.contains(&k.as_str())) {
        return Err(msg(k, format!("unknown cloth option; known: {}", OPTION_KEYS.join(", "))));
    }
    let mut opts = ClothOptions::default();
    let mut preset = "default";
    let mut shape_all = None;
    let mut per_vertex: [(&'static str, Option<Vec<f32>>); 3] = [("shape_stiffness", None), ("bend_scale", None), ("stretch_scale", None)];
    if let Some(p) = o.get("preset") {
        let name = p.as_str().ok_or_else(|| msg("preset", "must be a string"))?;
        let fp = if name == "jersey" {
            Some(JERSEY)
        } else if PRESETS.contains(&name) {
            fabric_preset(name)
        } else {
            None
        };
        let fp = fp.ok_or_else(|| msg("preset", format!("unknown preset '{name}'; one of {}", PRESETS.join(", "))))?;
        fp.apply(&mut opts);
        preset = PRESETS.iter().find(|&&n| n == name).copied().unwrap_or("default");
        // A stiff preset turns shape matching on, unless shape_stiffness
        // is given (as `cloth_simulate`).
        shape_all = shape_stiffness_of(name);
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
            "self_exclusion" => {
                opts.self_exclusion = match val.as_str() {
                    Some("rings") => SelfExclusion::Rings,
                    Some("rest") => SelfExclusion::Rest,
                    _ => return Err(msg(k, format!("must be \"rings\" or \"rest\", got {val}"))),
                }
            }
            "edge_contact" => opts.edge_contact = flag(val, k)?,
            "attachments" => opts.attachments = flag(val, k)?,
            "gravity" => {
                let a = val.as_array().filter(|a| a.len() == 3).ok_or_else(|| msg(k, "must be [x, y, z]"))?;
                opts.gravity = [num(&a[0], k)?, num(&a[1], k)?, num(&a[2], k)?];
            }
            "solver_iterations" => opts.solver_iterations = whole(val, k)?,
            "shape_radius" => opts.shape_radius = num(val, k)?,
            "shape_levels" => opts.shape_levels = whole(val, k)?,
            "shape_stiffness" if val.is_number() => {
                let v = num(val, k)?;
                if v < 0.0 {
                    return Err(msg(k, format!("must be 0 or more, got {v}")));
                }
                shape_all = Some(v);
                per_vertex[0].1 = None;
            }
            "shape_stiffness" => {
                shape_all = None;
                per_vertex[0].1 = Some(numbers(val, k)?);
            }
            "bend_scale" => per_vertex[1].1 = Some(numbers(val, k)?),
            "stretch_scale" => per_vertex[2].1 = Some(numbers(val, k)?),
            _ => unreachable!("checked above"),
        }
    }
    opts.validate().map_err(|e| e.to_string())?;
    let shape_shape = o.contains_key("shape_radius") || o.contains_key("shape_levels");
    Ok(Parsed { opts, preset, shape_all, per_vertex, shape_shape })
}

/// Refuses (field `max_rounds`) an untangle of a cloth of `verts`
/// vertices and `tris` triangles that may do more than `MAX_CLOTH_WORK`.
/// The untangle memory refusal (field `mesh`): `cloth` (the cloth's own
/// estimate, its rest and its rest exclusion) plus the untangle's copies
/// and scans (`budget::untangle_bytes`) past `MAX_CLOTH_BYTES`.
fn untangle_memory_refusal(cloth: u64, verts: u64, tris: u64) -> Result<(), String> {
    let total = cloth.saturating_add(budget::untangle_bytes(verts, tris));
    if total <= budget::MAX_CLOTH_BYTES {
        return Ok(());
    }
    Err(msg(
        "mesh",
        format!(
            "untangling {verts} cloth vertices needs about {} MiB with the cloth, over the {} MiB a cloth may use; use a coarser cloth",
            total >> 20,
            budget::MAX_CLOTH_BYTES >> 20
        ),
    ))
}

fn untangle_refusal(o: &UntangleOptions, verts: u64, tris: u64) -> Result<(), String> {
    let work = o.work(verts, tris);
    if work <= budget::MAX_CLOTH_WORK {
        return Ok(());
    }
    Err(msg(
        "max_rounds",
        format!(
            "{} rounds of untangling {tris} triangles ({} tests per triangle per scan) may be too much work for one call (about {work} vertex-substeps, at most {}); give fewer max_rounds or tests_per_triangle",
            o.max_rounds,
            o.tests_per_triangle,
            budget::MAX_CLOTH_WORK
        ),
    ))
}

/// `ClothEngine::untangle`'s options from JSON (unknown keys refused).
fn parse_untangle(json: &str) -> Result<UntangleOptions, String> {
    let v: Value = if json.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(json).map_err(|e| msg("options", e))?
    };
    let o = v.as_object().ok_or_else(|| msg("options", "must be a JSON object"))?;
    let mut u = UntangleOptions::default();
    for (k, val) in o {
        match k.as_str() {
            "max_rounds" => u.max_rounds = whole(val, k)?,
            "smooth" => u.smooth = whole(val, k)?,
            "restore" => u.restore = whole(val, k)?,
            "max_grow" => u.max_grow = whole(val, k)?,
            "tests_per_triangle" => u.tests_per_triangle = whole(val, k)? as u64,
            "separate" => u.separate = flag(val, k)?,
            "clearance" => u.clearance = num(val, k)?,
            _ => {
                return Err(msg(
                    k,
                    "unknown untangle option; known: max_rounds, smooth, restore, separate, max_grow, tests_per_triangle, clearance",
                ))
            }
        }
    }
    u.validate().map_err(|e| e.to_string())?;
    Ok(u)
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
    /// `stretch_iterations`, `gravity`, `self_collision`, `self_exclusion`
    /// (`"rings"`, the default, or `"rest"`: creases held apart, at most
    /// 64 candidate triangles a vertex, the nearest, so on a mesh with more
    /// in reach a layer can still pass through; see
    /// `meshforge::ops::cloth::SelfExclusion`), `edge_contact` (sharp
    /// collider edges and open borders kept off the cloth's triangles;
    /// static colliders only), `attachments`,
    /// `attachment_slack`, `solver_iterations`, `shape_stiffness`,
    /// `shape_radius`, `shape_levels`, `bend_scale`, `stretch_scale`), a
    /// preset first and the other fields over it. `shape_stiffness` is one
    /// number for every vertex or an array, one per vertex (as
    /// `bend_scale` and `stretch_scale`); the stiff presets (`twill`,
    /// `twill_structured`, `felt`) set it unless it is given.
    #[wasm_bindgen(constructor)]
    pub fn new(
        positions: &[f32],
        indices: &[u32],
        face_sizes: Option<Vec<u32>>,
        options_json: &str,
    ) -> Result<ClothEngine, JsError> {
        let Parsed { mut opts, preset, shape_all, per_vertex, shape_shape } = parse_options(options_json).map_err(|e| JsError::new(&e))?;
        let pos = points(positions, "positions")?;
        let n = pos.len();
        // Per-vertex fields: one value per vertex, in the input order.
        for (k, v) in per_vertex {
            let Some(v) = v else { continue };
            if v.len() != n {
                return Err(err(k, format!("has {} values; the mesh has {n} vertices: give {}", v.len(), per_vertex_wanted(k))));
            }
            match k {
                "shape_stiffness" => opts.shape_stiffness = v,
                "bend_scale" => opts.bend_scale = v,
                _ => opts.stretch_scale = v,
            }
        }
        if let Some(s) = shape_all.filter(|&s| s > 0.0) {
            opts.shape_stiffness = vec![s; n];
        }
        opts.validate().map_err(|e| JsError::new(&e.to_string()))?;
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
        let engine = ClothEngine {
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
            shape_shape,
            collider_tris: 0,
            rest: None,
        };
        engine.check_memory(0, 0)?;
        Ok(engine)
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
        // Before the collider is built (its BVH is most of its memory).
        self.check_memory(tris.len() as u64, 1)?;
        let tris_len = tris.len() as u64;
        let collider = ClothCollider::from_triangles_moving(pos.clone(), tris)
            .ok_or_else(|| err("collider indices", "has no triangles or an index out of range"))?;
        self.collider_tris += tris_len;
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

    /// Sets the cloth's rest apart from its start shape (as
    /// `ClothSim::with_rest`, and `cloth_simulate`'s `rest_from_pattern`,
    /// `rest_object`, `rest_bend`, `seam_bend_deg` and `bend_model_from`).
    /// Only before the first step; a later call replaces the rest.
    ///
    /// - `pattern`: `u, v` (metres) per corner of every triangle of
    ///   [`ClothEngine::indices`] (6 numbers per triangle; for a triangle
    ///   mesh, the triangles as given): the flat sewing pattern, so every
    ///   edge rests at its length in its panel (panels by pattern
    ///   continuity; a seam edge at the mean of its two sides). Triangle
    ///   meshes only.
    /// - `positions`: `x, y, z` per vertex, a rest shape of the same mesh
    ///   (its lengths and, by default, its angles; with `pattern`, only
    ///   its angles, so with `pattern` and `bend` `"flat"` or `"start"`
    ///   they are not used, as in `cloth_simulate`).
    /// - `options_json` (snake_case): `bend` (`"flat"`, `"start"` or
    ///   `"rest"`: the rest angles; default `"rest"` with `positions`,
    ///   else `"flat"` with `pattern`, else `"start"`), `seam_bend_deg`
    ///   (with `pattern`: the seams' rest angle, -180..=180, positive
    ///   convex seen from the side the faces face) and `bend_model_from`
    ///   (`"target"`, the default, or `"start"`; refused when the rest
    ///   angles are the start's and no `seam_bend_deg` is given).
    /// - `length_scale` (optional, may be left off): one factor in
    ///   `[0.25, 4]` per triangle of [`ClothEngine::indices`] (triangle
    ///   meshes only) on every rest length, as `ClothRest::length_scale`:
    ///   an edge inside one triangle takes its value, an edge between two
    ///   the mean; masses and bending are unchanged.
    ///
    /// Checked now (as the first step would), and counted in the memory
    /// budget (about 0.5 KiB per vertex).
    pub fn set_rest(
        &mut self,
        options_json: &str,
        pattern: Option<Vec<f32>>,
        positions: Option<Vec<f32>>,
        length_scale: Option<Vec<f32>>,
    ) -> Result<(), JsError> {
        self.try_set_rest_scaled(options_json, pattern.as_deref(), positions.as_deref(), length_scale.as_deref())
            .map_err(|e| JsError::new(&e))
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
        self.check_memory(0, 0)?;
        let mut all: Vec<u32> = self.pins.iter().flat_map(|p| p.verts.iter().copied()).collect();
        all.sort_unstable();
        all.dedup();
        let sim = match &self.rest {
            Some(r) => ClothSim::with_rest(&self.mesh, r, &all, &self.opts),
            None => ClothSim::new(&self.mesh, &all, &self.opts),
        };
        let mut sim = sim.map_err(|e| JsError::new(&e.to_string()))?;
        let mut bound = 0;
        for p in &self.pins {
            if let Some(ci) = p.collider {
                bound += sim
                    .bind_pins(&self.colliders[ci], ci, &p.verts)
                    .map_err(|e| JsError::new(&e.to_string()))?;
            }
        }
        // Only release inputs after binding succeeds so a failed build can
        // be retried. The GPU path can temporarily take the solver out.
        #[cfg(not(feature = "gpu"))]
        {
            self.mesh = Mesh::new();
            self.pins = Vec::new();
        }
        self.pins_bound = bound;
        self.sim = Some(sim);
        Ok(())
    }

    /// Refuses (field `frames`) a step of `frames` frames past the work
    /// budget, without running anything: for a caller that steps one frame
    /// at a time (`step(k, onFrame)` in the runtime) to check the whole
    /// call first.
    #[wasm_bindgen(js_name = check_work)]
    pub fn check_frames(&self, frames: u32) -> Result<(), JsError> {
        self.check_work(frames)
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
        self.check_work(frames)?;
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
                if let (Some(to), Some(from)) = (&m.target, &m.from) {
                    m.done += 1;
                    let t = m.done as f32 / span as f32;
                    let p = poses[k].get_or_insert_with(|| Vec::with_capacity(to.len()));
                    p.clear();
                    p.extend(from.iter().zip(to).map(|(a, b)| lerp(*a, *b, t)));
                    if m.done >= span {
                        m.target = None;
                        m.from = None;
                    }
                } else {
                    poses[k] = None;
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
    /// max_stretch, max_compression, worst_edges, pinned, pins_bound,
    /// pin_drift, penetrations, max_penetration, fast_collider_frames,
    /// vertices, substeps, fps, threads, shape_clusters, warnings}`;
    /// `worst_edges` is empty here; `report_json_with` lists them.
    pub fn report_json(&self) -> String {
        self.report_value(self.sim.as_ref(), ReportOpts::default()).to_string()
    }

    /// Untangles the cloth where it passes through itself
    /// (`meshforge::ops::cloth::ClothSim::untangle`): the crossing regions
    /// are pulled apart, smoothed and drawn back towards their rest
    /// lengths, then pushed out of the colliders; pins never move.
    /// `options_json`: a JSON object, every field optional (`max_rounds`,
    /// `smooth`, `restore`, `separate`, `max_grow`, `tests_per_triangle`,
    /// `clearance`; `UntangleOptions`). Builds the cloth first if it was
    /// never stepped. Returns `{before, before_complete, after, complete,
    /// rounds, moved, max_move}` (crossing triangle pairs before and
    /// after; a count is a lower bound when its `complete` is false).
    /// Refused (field `max_rounds`) past `MAX_CLOTH_WORK`
    /// (`UntangleOptions::work`: the scans and the passes of every round),
    /// or (field `mesh`) when its copies and scans
    /// (`budget::untangle_bytes`) would take the cloth past
    /// `MAX_CLOTH_BYTES`.
    pub fn untangle(&mut self, options_json: &str) -> Result<String, JsError> {
        let o = parse_untangle(options_json).map_err(|e| JsError::new(&e))?;
        let (verts, tris) = (self.start.len() as u64, self.tris.len() as u64 / 3);
        untangle_refusal(&o, verts, tris).map_err(|e| JsError::new(&e))?;
        // Its copies of the cloth and its scans, on top of the cloth.
        let (stiff, levels) = self.stiff_levels();
        let (c, k) = budget::estimate_bytes(verts, self.colliders.len() as u64, self.collider_tris, self.opts.self_collision, stiff, levels);
        let rest = if self.rest.is_some() { verts.saturating_mul(budget::CLOTH_REST_BYTES_PER_VERTEX) } else { 0 };
        let sel = if self.self_rest() { budget::self_rest_bytes(verts) } else { 0 };
        untangle_memory_refusal(c.saturating_add(k).saturating_add(rest).saturating_add(sel), verts, tris).map_err(|e| JsError::new(&e))?;
        if self.sim.is_none() {
            self.build()?;
        }
        let sim = self.sim.as_mut().expect("built above");
        // The render triangles: the mesh is released once the cloth is built.
        let tris: Vec<[u32; 3]> = self.tris.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
        let r = sim.untangle_triangles(&tris, &self.colliders, &o).map_err(|e| JsError::new(&e.to_string()))?;
        vertex_normals(sim.positions(), &self.tris, &mut self.normals);
        Ok(json!({
            "before": r.before,
            "before_complete": r.before_complete,
            "after": r.after,
            "complete": r.complete,
            "rounds": r.rounds,
            "moved": r.moved,
            "max_move": r.max_move,
        })
        .to_string())
    }

    /// `report_json` with `worst_edges` edges listed (0..=1024) and, with
    /// `crossings`, `crossings: {count, pairs, complete}`: the triangle
    /// pairs of `indices()` (triangle `t` is indices `3t..3t+3`) that pass
    /// through each other now (triangles sharing an edge are not tested;
    /// coplanar overlap does not count); the first 16 pairs, sorted;
    /// `complete` false if the scan stopped after `crossing_tests` tested
    /// pairs (1..=16,777,216; then `count` is a lower bound).
    pub fn report_json_with(&self, worst_edges: u32, crossings: bool, crossing_tests: u32) -> Result<String, JsError> {
        let o = ReportOpts::new(worst_edges, crossings, crossing_tests).map_err(|m| JsError::new(&m))?;
        Ok(self.report_value(self.sim.as_ref(), o).to_string())
    }
}

/// What a report lists beyond its fixed fields (by default nothing).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ReportOpts {
    worst_edges: usize,
    crossings: bool,
    /// Most pairs the crossing scan tests.
    crossing_tests: u32,
}

/// Most `worst_edges` a report may list (as `cloth_simulate`).
const MAX_WORST_EDGES: u32 = 1024;
/// Crossing pairs a report lists.
const CROSSING_PAIRS: usize = 16;

impl ReportOpts {
    pub(crate) fn new(worst_edges: u32, crossings: bool, crossing_tests: u32) -> Result<ReportOpts, String> {
        if worst_edges > MAX_WORST_EDGES {
            return Err(msg(
                "worst_edges",
                format!("must be in 0..={MAX_WORST_EDGES}, got {worst_edges}"),
            ));
        }
        if crossing_tests == 0 || u64::from(crossing_tests) > CROSSING_MAX_TESTS {
            return Err(msg(
                "crossing_tests",
                format!("must be in 1..={CROSSING_MAX_TESTS}, got {crossing_tests}"),
            ));
        }
        Ok(ReportOpts { worst_edges: worst_edges as usize, crossings, crossing_tests })
    }
}

impl ClothEngine {
    /// The report (see `report_json`) of `sim`: the engine's own solver, or
    /// the GPU engine's copy of it. One function for both, so the CPU and
    /// GPU reports have the same fields.
    fn report_value(&self, sim: Option<&ClothSim>, o: ReportOpts) -> serde_json::Value {
        let refs: Vec<&ClothCollider> = self.colliders.iter().collect();
        let rep = sim.map(|s| s.report_worst(&refs, o.worst_edges)).unwrap_or_default();
        let ClothReport {
            frames,
            seconds,
            rest_frame,
            rms_speed,
            max_speed,
            max_strain,
            p95_strain,
            max_stretch,
            max_compression,
            worst_edges,
            penetrations,
            max_penetration,
            pinned,
            ..
        } = rep;
        let worst_edges: Vec<Value> = worst_edges
            .iter()
            .map(|e| json!({"a": e.a, "b": e.b, "rest": e.rest, "length": e.length, "strain": e.strain}))
            .collect();
        let mut v = json!({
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
            "max_stretch": max_stretch,
            "max_compression": max_compression,
            "worst_edges": worst_edges,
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
            "shape_clusters": sim.map_or(0, |s| s.shape_clusters().0),
            "warnings": self.warnings(sim),
        });
        if o.crossings {
            let pos = sim.map_or(&self.start[..], |s| s.positions());
            let tris: Vec<[u32; 3]> = self.tris.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
            let c = crossings_triangles_capped(pos, &tris, u64::from(o.crossing_tests), CROSSING_PAIRS);
            v["crossings"] = json!({"count": c.count, "pairs": c.pairs, "complete": c.complete});
        }
        v
    }

    /// As `cloth_simulate`'s shape-matching warnings (after the first step:
    /// the clusters are built then).
    fn warnings(&self, sim: Option<&ClothSim>) -> Vec<String> {
        let mut w = Vec::new();
        let on = self.opts.shape_stiffness.iter().any(|&s| s > 0.0);
        if on {
            if let Some(sim) = sim {
                if sim.shape_clusters().0 == 0 {
                    w.push("shape matching was asked for but no cluster formed (each needs 3 free or pinned vertices within shape_radius), or no stiff vertex is free; it is off".to_string());
                }
                if sim.shape_capped() > 0 {
                    w.push(format!(
                        "more than 32 shape-matching clusters of one size reach some vertices at rest; {} cluster memberships were left out",
                        sim.shape_capped()
                    ));
                }
            }
        } else if self.shape_shape {
            w.push("shape_radius and shape_levels do nothing with shape matching off (set shape_stiffness, or use a twill or felt preset)".to_string());
        }
        w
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
/// `{name, density, stretch, shear, bend, damping}`, the stiff ones with
/// `shape_stiffness` too.
#[wasm_bindgen]
pub fn cloth_presets_json() -> String {
    let all = meshforge::ops::cloth::FABRIC_PRESETS.iter().chain(std::iter::once(&JERSEY)).chain(SHAPE_PRESETS.iter());
    Value::Array(
        all.map(|p| {
            let mut v = json!({"name": p.name, "density": p.density, "stretch": p.stretch, "shear": p.shear, "bend": p.bend, "damping": p.damping});
            if let Some(k) = shape_stiffness_of(p.name) {
                v["shape_stiffness"] = json!(k);
            }
            v
        })
        .collect(),
    )
    .to_string()
}

/// The budgets of `cloth_simulate` (`meshforge::ops::cloth::budget`),
/// applied before anything big is allocated or run: an allocation failure
/// would abort the wasm instance (every object on the page with it), and a
/// long step freezes the page.
impl ClothEngine {
    /// Whether the stiff state is kept (shape matching or more than one
    /// solver iteration), and the shape-matching levels (0 when it is off).
    fn stiff_levels(&self) -> (bool, u64) {
        let shape = self.opts.shape_stiffness.iter().any(|&s| s > 0.0);
        let levels = if shape { self.opts.shape_levels as u64 } else { 0 };
        (shape || self.opts.solver_iterations > 1, levels)
    }

    /// Refuses (field `mesh`, `shape_levels` or `colliders`) when the cloth
    /// with `more_colliders` more colliders of `more_tris` triangles would
    /// need more than `MAX_CLOTH_BYTES` (1 GiB).
    fn check_memory(&self, more_tris: u64, more_colliders: u64) -> Result<(), JsError> {
        self.memory_refusal(more_tris, more_colliders).map_err(|e| JsError::new(&e))
    }

    /// `check_memory`'s check, its refusal as a `String` (testable off
    /// wasm32). A rest set by `set_rest` adds `CLOTH_REST_BYTES_PER_VERTEX`
    /// per vertex, as in `cloth_simulate`; a refusal it causes names
    /// `rest`.
    fn memory_refusal(&self, more_tris: u64, more_colliders: u64) -> Result<(), String> {
        let (stiff, levels) = self.stiff_levels();
        memory_refusal_for(
            self.start.len() as u64,
            self.colliders.len() as u64 + more_colliders,
            self.collider_tris + more_tris,
            self.opts.self_collision,
            stiff,
            levels,
            self.rest.is_some(),
            self.self_rest(),
        )
    }

    /// Self-collision with the rest exclusion (its extra memory and work).
    fn self_rest(&self) -> bool {
        self.opts.self_collision && self.opts.self_exclusion == SelfExclusion::Rest
    }

    /// Refuses (field `frames`) a step of `frames` frames that would do more
    /// than `MAX_CLOTH_WORK` vertex-substeps (about 30 s on one core), as
    /// `cloth_simulate` does. Every collider is charged as moving.
    pub(crate) fn check_work(&self, frames: u32) -> Result<(), JsError> {
        let verts = self.start.len() as u64;
        let (_, levels) = self.stiff_levels();
        let substeps = (self.opts.substeps as u64).saturating_mul(self.opts.solver_iterations.max(1) as u64);
        let work = budget::estimate_work(
            verts,
            self.colliders.len() as u64,
            self.collider_tris,
            self.collider_tris,
            frames as u64,
            substeps,
            self.opts.self_collision,
            levels,
        );
        let work = if self.self_rest() {
            work.saturating_add(budget::self_rest_work(verts, frames as u64, substeps))
        } else {
            work
        };
        if work <= budget::MAX_CLOTH_WORK {
            return Ok(());
        }
        Err(err(
            "frames",
            format!(
                "{frames} frame(s) of {verts} vertices x {} collider(s) x {substeps} substeps (times solverIterations) is too much work for one call (about {work} vertex-substeps, at most {}); call step with fewer frames (the cloth carries on from where it is), or lower substeps or solverIterations",
                self.colliders.len(),
                budget::MAX_CLOTH_WORK
            ),
        ))
    }
}

/// [`ClothEngine::memory_refusal`] for a cloth of `verts` vertices with
/// `colliders` colliders of `tris` triangles (`stiff`, `levels`: as
/// `stiff_levels`) and, with `rest`, a rest set by `set_rest`.
#[allow(clippy::too_many_arguments)]
fn memory_refusal_for(verts: u64, colliders: u64, tris: u64, self_collision: bool, stiff: bool, levels: u64, rest: bool, self_rest: bool) -> Result<(), String> {
    let (cloth, coll) = budget::estimate_bytes(verts, colliders, tris, self_collision, stiff, levels);
    // With the rest exclusion, self-collision's candidate lists hold the
    // near triangles too.
    let cloth = if self_rest { cloth.saturating_add(budget::self_rest_bytes(verts)) } else { cloth };
    let rest = if rest { verts.saturating_mul(budget::CLOTH_REST_BYTES_PER_VERTEX) } else { 0 };
    let bytes = cloth.saturating_add(coll).saturating_add(rest);
    if bytes <= budget::MAX_CLOTH_BYTES {
        return Ok(());
    }
    if rest > 0 && cloth.saturating_add(coll) <= budget::MAX_CLOTH_BYTES {
        return Err(msg(
            "rest",
            format!(
                "{verts} cloth vertices need about {} MiB with the rest (a separate rest adds about {} MiB, about 0.5 KiB per vertex), over the {} MiB a cloth may use; use a coarser cloth or no rest",
                bytes >> 20,
                rest.div_ceil(1 << 20),
                budget::MAX_CLOTH_BYTES >> 20
            ),
        ));
    }
    let field = if coll > cloth {
        "colliders"
    } else if levels > 0 {
        let (no_shape, _) = budget::estimate_bytes(verts, colliders, tris, self_collision, stiff, 0);
        if no_shape.saturating_add(coll) <= budget::MAX_CLOTH_BYTES { "shape_levels" } else { "mesh" }
    } else {
        "mesh"
    };
    Err(msg(
        field,
        format!(
            "{verts} cloth vertices with {colliders} collider(s) of {tris} triangles need about {} MiB, over the {} MiB a cloth may use (shape matching adds up to 1.5 KiB per vertex per level); use a coarser cloth or colliders, fewer colliders, or fewer shapeLevels",
            bytes >> 20,
            budget::MAX_CLOTH_BYTES >> 20
        ),
    ))
}

/// Keys of [`ClothEngine::set_rest`]'s options (snake_case JSON).
const REST_KEYS: [&str; 3] = ["bend", "seam_bend_deg", "bend_model_from"];

/// The rest [`ClothEngine::set_rest`] gives, from its options and flat
/// arrays, for a cloth of `verts` vertices, `faces` faces and render
/// triangles `tris`: the shapes and choices checked here, the geometry by
/// `ClothRest::validate`. Errors are `rest...: why` (`String`s, so this is
/// testable off wasm32).
#[allow(clippy::too_many_arguments)]
fn parse_rest(
    json: &str,
    mesh: &Mesh,
    tris: &[u32],
    faces: usize,
    verts: usize,
    pattern: Option<&[f32]>,
    positions: Option<&[f32]>,
    length_scale: Option<&[f32]>,
) -> Result<ClothRest, String> {
    let v: Value = if json.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(json).map_err(|e| msg("rest", e))?
    };
    let o = v.as_object().ok_or_else(|| msg("rest", "options must be a JSON object"))?;
    if let Some(k) = o.keys().find(|k| !REST_KEYS.contains(&k.as_str())) {
        return Err(msg(&format!("rest.{k}"), format!("unknown rest option; known: pattern, positions, {}", REST_KEYS.join(", "))));
    }
    let text = |k: &str| -> Result<Option<&str>, String> {
        match o.get(k) {
            None => Ok(None),
            Some(x) => x.as_str().map(Some).ok_or_else(|| msg(&format!("rest.{k}"), format!("must be a string, got {x}"))),
        }
    };
    let bend = text("bend")?;
    let model = text("bend_model_from")?;
    let seam = o.get("seam_bend_deg").map(|x| num(x, "rest.seam_bend_deg")).transpose()?;
    if pattern.is_none() && positions.is_none() && bend.is_none() && seam.is_none() && model.is_none() && length_scale.is_none() {
        return Err(msg("rest", "gives no rest: give pattern, positions, bend or length_scale"));
    }
    let rest_pos: Option<Vec<Point3>> = match positions {
        Some(p) if p.len() != verts * 3 => {
            return Err(msg("rest.positions", format!("has {} numbers; the cloth has {verts} vertices: give x, y, z per vertex", p.len())))
        }
        Some(p) if p.iter().any(|c| !c.is_finite()) => return Err(msg("rest.positions", "has a non-finite coordinate")),
        Some(p) => Some(p.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()),
        None => None,
    };
    // The rest positions' angles: theirs as the metric's, or (with a
    // pattern) their own shape.
    let (metric, rest_angles) = match pattern {
        Some(uv) => {
            let n_tris = tris.len() / 3;
            if n_tris != faces {
                return Err(msg("rest.pattern", format!("needs a triangle mesh (the cloth has {faces} faces, {n_tris} triangles): triangulate it first")));
            }
            if uv.len() != n_tris * 6 {
                return Err(msg(
                    "rest.pattern",
                    format!("has {} numbers; the cloth has {n_tris} triangles: give u, v per corner (6 per triangle, in the order of indices)", uv.len()),
                ));
            }
            if uv.iter().any(|c| !c.is_finite()) {
                return Err(msg("rest.pattern", "has a non-finite coordinate"));
            }
            let t: Vec<[u32; 3]> = tris.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
            let c: Vec<[[f64; 2]; 3]> = uv.chunks_exact(6).map(|c| [0, 1, 2].map(|k| [f64::from(c[2 * k]), f64::from(c[2 * k + 1])])).collect();
            (RestMetric::Panels(RestPanels::new(t, c, Vec::new())), rest_pos.map(RestBend::Shape))
        }
        None => match rest_pos {
            Some(p) => (RestMetric::Positions(p), Some(RestBend::Rest)),
            None => (RestMetric::Start, None),
        },
    };
    let has_pattern = pattern.is_some();
    let bend = match bend {
        Some("flat") => RestBend::Flat,
        Some("start") => RestBend::Start,
        Some("rest") => rest_angles.ok_or_else(|| msg("rest.bend", "\"rest\" (the rest positions' angles) needs positions"))?,
        Some(b) => return Err(msg("rest.bend", format!("must be \"flat\", \"start\" or \"rest\", got \"{b}\""))),
        None => match rest_angles {
            Some(b) => b,
            None if has_pattern => RestBend::Flat,
            None => RestBend::Start,
        },
    };
    let seam = match seam {
        Some(d) if !has_pattern => {
            return Err(msg("rest.seam_bend_deg", format!("{d} given without a pattern (seams are where the pattern's panels meet)")))
        }
        Some(d) if !(-180.0..=180.0).contains(&d) => return Err(msg("rest.seam_bend_deg", format!("must be in [-180, 180], got {d}"))),
        Some(d) => Some(d.to_radians()),
        None => None,
    };
    let bend_model = match model {
        None | Some("target") => BendModel::Target,
        Some("start") => BendModel::Start,
        Some(m) => return Err(msg("rest.bend_model_from", format!("must be \"target\" or \"start\", got \"{m}\""))),
    };
    // As cloth_simulate: the choice only matters where the rest angles can
    // differ from the start's.
    if model.is_some() && matches!(bend, RestBend::Start) && seam.is_none() {
        return Err(msg(
            "rest.bend_model_from",
            "the rest angles are the start's, so both choices pick the same models: give a pattern, positions, bend \"flat\" or seam_bend_deg with it, or leave it out",
        ));
    }
    let mut r = ClothRest::default().with_bend(bend).with_bend_model(bend_model);
    r.metric = metric;
    r.seam_bend = seam;
    if let Some(sc) = length_scale {
        r = r.with_length_scale(face_scale(mesh, tris, faces, sc)?);
    }
    Ok(r)
}

/// `set_rest`'s `length_scale` (one per triangle of `tris`) per face slot
/// of `mesh` (each triangle's face found by its vertices). Triangles (or
/// faces) repeating a vertex set are refused, as a pattern's are, and each
/// value is checked here so a refusal names its triangle.
fn face_scale(mesh: &Mesh, tris: &[u32], faces: usize, sc: &[f32]) -> Result<Vec<f32>, String> {
    let n_tris = tris.len() / 3;
    if n_tris != faces {
        return Err(msg("rest.length_scale", format!("needs a triangle mesh (the cloth has {faces} faces, {n_tris} triangles): triangulate it first")));
    }
    if sc.len() != n_tris {
        return Err(msg("rest.length_scale", format!("has {} values; the cloth has {n_tris} triangles: give one per triangle of indices", sc.len())));
    }
    if let Some(i) = sc.iter().position(|&s| !ClothRest::length_scale_ok(s)) {
        return Err(msg(
            "rest.length_scale",
            format!("triangle {i}: the scale must be in [{}, {}], got {}", ClothRest::MIN_LENGTH_SCALE, ClothRest::MAX_LENGTH_SCALE, sc[i]),
        ));
    }
    let mut by_tri: std::collections::HashMap<[u32; 3], u32> = std::collections::HashMap::with_capacity(faces);
    for f in mesh.faces() {
        let mut t = [0u32; 3];
        for (k, v) in mesh.face_vertices(f).take(3).enumerate() {
            t[k] = v.raw();
        }
        t.sort_unstable();
        if by_tri.insert(t, f.raw()).is_some() {
            return Err(msg("rest.length_scale", format!("face {} repeats the vertices {t:?} of another face", f.raw())));
        }
    }
    let mut out = vec![1.0f32; mesh.face_slots()];
    let mut seen: std::collections::HashSet<[u32; 3]> = std::collections::HashSet::with_capacity(n_tris);
    for (i, t) in tris.chunks_exact(3).enumerate() {
        let mut k = [t[0], t[1], t[2]];
        k.sort_unstable();
        if !seen.insert(k) {
            return Err(msg("rest.length_scale", format!("triangle {i} repeats the vertices {t:?}")));
        }
        let f = by_tri.get(&k).ok_or_else(|| msg("rest.length_scale", format!("triangle {i} is not a face of the cloth")))?;
        out[*f as usize] = sc[i];
    }
    Ok(out)
}

/// A `ClothRest::validate` refusal in `set_rest`'s terms: the field as the
/// caller gave it (`rest.metric` is the pattern or the positions, and
/// `rest.bend` the positions whose angles it takes).
fn rest_refusal(e: &ClothError, has_pattern: bool, has_positions: bool) -> String {
    match e {
        ClothError::BadOption(k, why) => {
            let field = match *k {
                "rest.metric" if has_pattern => "rest.pattern",
                "rest.metric" => "rest.positions",
                // The rest angles set here come only from the positions
                // (`RestBend::Shape` with a pattern).
                "rest.bend" if has_positions => "rest.positions",
                "rest.seam_bend" => "rest.seam_bend_deg",
                k => k,
            };
            msg(field, why)
        }
        e => msg("rest", e),
    }
}

impl ClothEngine {
    /// `set_rest` without `length_scale`.
    #[cfg(test)]
    fn try_set_rest(&mut self, options_json: &str, pattern: Option<&[f32]>, positions: Option<&[f32]>) -> Result<(), String> {
        self.try_set_rest_scaled(options_json, pattern, positions, None)
    }

    /// `set_rest`, its refusal as a `String` (testable off wasm32).
    fn try_set_rest_scaled(
        &mut self,
        options_json: &str,
        pattern: Option<&[f32]>,
        positions: Option<&[f32]>,
        length_scale: Option<&[f32]>,
    ) -> Result<(), String> {
        if self.sim.is_some() {
            return Err(msg("rest", "set the rest before the first step"));
        }
        let r = parse_rest(
            options_json,
            &self.mesh,
            &self.tris,
            self.mesh.num_faces(),
            self.start.len(),
            pattern,
            positions,
            length_scale,
        )?;
        r.validate(&self.mesh).map_err(|e| rest_refusal(&e, pattern.is_some(), positions.is_some()))?;
        let old = self.rest.replace(r);
        if let Err(e) = self.memory_refusal(0, 0) {
            self.rest = old;
            return Err(e);
        }
        Ok(())
    }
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
    /// own: the same function (`report_value`), so both reports carry the
    /// same fields (`gpu_report_is_the_cpu_report`).
    pub(crate) fn report_value_for(&self, sim: Option<&ClothSim>, o: ReportOpts) -> serde_json::Value {
        self.report_value(sim, o)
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
        engine_with(n, r#"{"preset":"cotton","substeps":12,"fps":30}"#)
    }

    fn engine_with(n: u32, json: &str) -> ClothEngine {
        let (p, q, sizes) = grid(n, 0.4, 0.05);
        let mut e = ClothEngine::new(&p, &q, Some(sizes), json).unwrap_or_else(|_| panic!("engine"));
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
        assert_eq!(e.report_value_for(e.sim_ref(), ReportOpts::default()).to_string(), e.report_json());
        assert!(e.set_collider_transform(0, &rot_y(20.0, 0.03)).is_ok());
        assert!(e.advance(4, 4).is_ok());
        assert_eq!(e.report_value_for(e.sim_ref(), ReportOpts::default()).to_string(), e.report_json());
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
        let opts = parse_options(r#"{"preset":"cotton","substeps":12,"fps":30}"#).unwrap_or_else(|_| panic!("opts")).opts;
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
        let parse = |j: &str| parse_options(j).unwrap_or_else(|e| panic!("{j}: {e}"));
        let Parsed { opts: o, preset: p, .. } = parse(r#"{"preset":"denim","substeps":10,"gravity":[0,-5,0]}"#);
        assert_eq!(p, "denim");
        assert_eq!(o.substeps, 10);
        assert_eq!(o.gravity, [0.0, -5.0, 0.0]);
        assert_eq!(o.density, fabric_preset("denim").map_or(0.0, |d| d.density));
        let Parsed { opts: o, preset: p, shape_all, .. } = parse("");
        assert_eq!((o, p, shape_all), (ClothOptions::default(), "default", None));
        assert_eq!(parse(r#"{"preset":"jersey"}"#).opts.stretch, 300.0);
        let all: Value = serde_json::from_str(&cloth_presets_json()).unwrap_or(Value::Null);
        assert_eq!(all.as_array().map(|a| a.len()), Some(PRESETS.len()));
        assert_eq!(all[9]["name"], "felt");
        assert_eq!(all[9]["shape_stiffness"], 1e5);
        assert!(all[0].get("shape_stiffness").is_none());
        // The stiff presets turn shape matching on, unless it is given.
        let felt = parse(r#"{"preset":"felt"}"#);
        assert_eq!((felt.preset, felt.shape_all, felt.opts.shear), ("felt", Some(1e5), 11500.0));
        assert_eq!(parse(r#"{"preset":"twill"}"#).shape_all, Some(3e4));
        assert_eq!(parse(r#"{"preset":"felt","shape_stiffness":0}"#).shape_all, Some(0.0));
        let arr = parse(r#"{"preset":"felt","shape_stiffness":[1,2,3],"bend_scale":[4]}"#);
        assert_eq!(arr.shape_all, None);
        assert_eq!(arr.per_vertex[0].1, Some(vec![1.0, 2.0, 3.0]));
        assert_eq!(arr.per_vertex[1].1, Some(vec![4.0]));
        assert_eq!(parse(r#"{"bend_scale":[]}"#).per_vertex[1].1, Some(vec![]));
        let it = parse(r#"{"solver_iterations":3,"shape_radius":0.02,"shape_levels":2}"#);
        assert_eq!((it.opts.solver_iterations, it.opts.shape_radius, it.opts.shape_levels, it.shape_shape), (3, 0.02, 2, true));
        for (bad, field) in [
            (r#"{"shape_stiffness":-1}"#, "shape_stiffness"),
            (r#"{"shape_stiffness":"x"}"#, "shape_stiffness"),
            (r#"{"shape_stiffness":[1,null]}"#, "shape_stiffness"),
            (r#"{"solver_iterations":0}"#, "solver_iterations"),
            (r#"{"shape_levels":9}"#, "shape_levels"),
            (r#"{"bend_scale":2}"#, "bend_scale"),
            (r#"{"stretch_scale":0.5}"#, "stretch_scale"),
            (r#"{"self_exclusion":"near"}"#, "self_exclusion"),
        ] {
            match parse_options(bad) {
                // Only shape_stiffness also takes one number.
                Err(e) => assert!(e.starts_with(&format!("{field}: ")) && (field == "shape_stiffness" || !e.contains("one number,")), "{bad}: {e}"),
                Ok(_) => panic!("{bad} was taken"),
            }
        }
    }

    /// `untangle` through the engine: a folded strip with a patch pushed
    /// through its lower half ends free of crossings, and the options are
    /// checked.
    #[test]
    fn untangle_through_the_engine() {
        let (nu, nv, e) = (30u32, 10u32, 0.02f32);
        let w = nu + 1;
        // `flat`: the fold before the push, the rest.
        let (mut p, mut flat): (Vec<f32>, Vec<f32>) = (Vec::new(), Vec::new());
        for v in 0..=nv {
            for u in 0..=nu {
                let dent = (22..=24).contains(&u) && (4..=6).contains(&v);
                let q = if u <= 15 {
                    [u as f32 * e, 0.0, v as f32 * e]
                } else {
                    [(30 - u) as f32 * e + 0.0033, 0.04, v as f32 * e + 0.0071]
                };
                flat.extend_from_slice(&q);
                p.extend_from_slice(&if dent { [q[0], -0.015, q[2]] } else { q });
            }
        }
        let mut idx = Vec::new();
        for v in 0..nv {
            for u in 0..nu {
                let a = v * w + u;
                idx.extend_from_slice(&[a, a + 1, a + w + 1, a, a + w + 1, a + w]);
            }
        }
        let Ok(mut eng) = ClothEngine::new(&p, &idx, None, r#"{"self_collision":true,"self_exclusion":"rest"}"#) else {
            panic!("engine");
        };
        eng.try_set_rest("", None, Some(&flat)).unwrap_or_else(|e| panic!("{e}"));
        let Ok(r) = eng.untangle("") else { panic!("untangle") };
        let r: Value = serde_json::from_str(&r).unwrap_or(Value::Null);
        assert!(r["before"].as_u64().unwrap_or(0) > 0, "{r}");
        assert_eq!((r["after"].as_u64(), r["complete"].as_bool()), (Some(0), Some(true)), "{r}");
        assert!(parse_untangle(r#"{"max_rounds":3,"separate":false,"clearance":0.002}"#).is_ok());
        for (bad, field) in [(r#"{"rounds":3}"#, "rounds"), (r#"{"smooth":99}"#, "smooth"), (r#"{"clearance":-1}"#, "clearance")] {
            match parse_untangle(bad) {
                Err(e) => assert!(e.contains(field), "{bad}: {e}"),
                Ok(_) => panic!("{bad} was taken"),
            }
        }
        assert_eq!(parse_options(r#"{"self_exclusion":"rest"}"#).map(|p| p.opts.self_exclusion).ok(), Some(SelfExclusion::Rest));
        // The untangle work budget: the defaults fit a phone-sized cloth;
        // many rounds on a big one are refused.
        let small = UntangleOptions::default();
        assert!(untangle_refusal(&small, 3000, 6000).is_ok());
        match untangle_refusal(&parse_untangle(r#"{"max_rounds":1000}"#).unwrap_or_default(), 100_000, 200_000) {
            Err(e) => assert!(e.starts_with("max_rounds: "), "{e}"),
            Ok(()) => panic!("a 1000-round untangle of 200k triangles was taken"),
        }
    }

    /// The rest exclusion's memory: some cloth fits with the ring
    /// exclusion and is refused with the rest's.
    #[test]
    fn rest_exclusion_counts_in_the_memory_budget() {
        let fits = |v: u64, rest: bool| memory_refusal_for(v, 1, 0, true, false, 0, false, rest).is_ok();
        let v = budget::MAX_CLOTH_BYTES / (budget::CLOTH_BYTES_PER_VERTEX + budget::CLOTH_SELF_BYTES_PER_VERTEX + budget::CLOTH_PLANE_BYTES) - 10;
        assert!(fits(v, false));
        assert!(!fits(v, true));
    }

    /// The untangle memory refusal: field `mesh`, and only past the cap
    /// (a cloth that fits alone is refused once untangle's copies and
    /// scans join it).
    #[test]
    fn untangle_memory_refusal_names_the_mesh() {
        let (v, t) = (100_000u64, 200_000u64);
        assert!(untangle_memory_refusal(0, v, t).is_ok());
        let need = budget::untangle_bytes(v, t);
        assert!(untangle_memory_refusal(budget::MAX_CLOTH_BYTES - need, v, t).is_ok());
        match untangle_memory_refusal(budget::MAX_CLOTH_BYTES - need + 1, v, t) {
            Err(e) => assert!(e.starts_with("mesh: untangling 100000 cloth vertices"), "{e}"),
            Ok(()) => panic!("an untangle past the memory cap was taken"),
        }
    }

    /// Shape matching through the engine: on with a stiff preset or a
    /// number or per-vertex values, the same bits as `ClothSim` given the
    /// expanded `shape_stiffness`; off with `shape_stiffness` 0.
    #[test]
    fn stiff_presets_and_per_vertex_shape_run_like_the_solver() {
        let n = 10;
        let nv = ((n + 1) * (n + 1)) as usize;
        let run = |e: &mut ClothEngine| {
            for f in 1..=6 {
                assert!(e.set_collider_transform(0, &rot_y(3.0 * f as f32, 0.0)).is_ok());
                assert!(e.step(1).is_ok());
            }
            let rep: Value = serde_json::from_str(&e.report_json()).unwrap_or(Value::Null);
            (e.positions(), rep)
        };
        let (felt, rep) = run(&mut engine_with(n, r#"{"preset":"felt","substeps":8,"fps":30}"#));
        assert!(rep["shape_clusters"].as_u64().unwrap_or(0) > 0, "{rep}");
        assert_eq!(rep["preset"], "felt");
        assert_eq!(rep["warnings"], json!([]));
        let per: Vec<String> = (0..nv).map(|_| "1e5".to_string()).collect();
        let (same, _) = run(&mut engine_with(n, &format!(r#"{{"preset":"felt","substeps":8,"fps":30,"shape_stiffness":[{}]}}"#, per.join(","))));
        assert_eq!(felt, same, "per-vertex 1e5 everywhere is the preset's number");
        let (off, rep) = run(&mut engine_with(n, r#"{"preset":"felt","substeps":8,"fps":30,"shape_stiffness":0,"shape_levels":2}"#));
        assert_eq!(rep["shape_clusters"], 0);
        assert!(rep["warnings"].to_string().contains("shape matching off"), "{rep}");
        assert_ne!(felt, off);

        // The same run through ClothSim directly.
        let (p, q, sizes) = grid(n, 0.4, 0.05);
        let pts: Vec<Point3> = p.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        let mut offs = vec![0u32];
        for s in &sizes {
            offs.push(offs[offs.len() - 1] + s);
        }
        let (mesh, _) = Mesh::from_flat_polygons(&pts, &q, &offs).unwrap_or_else(|_| panic!("mesh"));
        let mut opts = parse_options(r#"{"preset":"felt","substeps":8,"fps":30}"#).unwrap_or_else(|_| panic!("opts")).opts;
        opts.shape_stiffness = vec![1e5; nv];
        let top: Vec<u32> = (0..=n).collect();
        let mut sim = ClothSim::new(&mesh, &top, &opts).unwrap_or_else(|_| panic!("sim"));
        let (cp, ct) = cube(0.05);
        let rest: Vec<Point3> = cp.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        let tris = ct.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
        let mut cs = vec![ClothCollider::from_triangles_moving(rest.clone(), tris).unwrap_or_else(|| panic!("collider"))];
        sim.bind_pins(&cs[0], 0, &top).unwrap_or_else(|_| panic!("bind"));
        for f in 1..=6 {
            let pose: Vec<Point3> = rest.iter().map(|&p| transform(&rot_y(3.0 * f as f32, 0.0), p)).collect();
            sim.step_frame_moving(&mut cs, &[Some(&pose)]).unwrap_or_else(|_| panic!("step"));
        }
        let direct: Vec<f32> = sim.positions().iter().flatten().copied().collect();
        assert_eq!(felt, direct);

        // A per-vertex array of the wrong length: web/test/cloth.test.mjs (a
        // JsError cannot be made off wasm32).
    }

    /// The 600-vertex T-shirt (built-in form), its engine (jersey, 8
    /// substeps, held at its shoulder pins) and its pattern.
    fn rest_shirt() -> (ClothEngine, Vec<f32>, meshforge::ops::garment::Garment) {
        use meshforge::ops::garment::{tshirt, TshirtParams};
        let mut p = TshirtParams::default();
        p.target_vertices = 600;
        let g = tshirt(&p, None).unwrap();
        let pos: Vec<f32> = g.positions.iter().flatten().copied().collect();
        let idx: Vec<u32> = g.triangles.iter().flatten().copied().collect();
        let mut e = ClothEngine::new(&pos, &idx, None, REST_SHIRT_OPTIONS).unwrap_or_else(|_| panic!("engine"));
        assert_eq!(e.indices(), idx, "the pattern follows indices(): the triangles as given");
        assert!(e.pin(&g.pins, -1).is_ok());
        let pat = crate::garment::pattern(&g);
        (e, pat, g)
    }

    const REST_SHIRT_OPTIONS: &str = r#"{"preset":"jersey","substeps":8,"fps":30}"#;

    fn fnv(p: &[f32]) -> String {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for x in p {
            for b in x.to_bits().to_le_bytes() {
                h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
            }
        }
        format!("{h:016x}")
    }

    /// Pinned with `REST_HASH` in web/test/cloth.test.mjs (the same shirt
    /// and rest through the runtime on the wasm build): re-pin both
    /// together, only on purpose.
    const REST_HASH: &str = "0d7f205d35afdbc1";

    /// A rest set through the engine (`set_rest`: the pattern from
    /// `GarmentMesh::pattern`, a 10 degree seam angle) runs as
    /// `ClothSim::with_rest` with the same rest, bit for bit, and differs
    /// from the run without one. The positions' hash is pinned (and in
    /// the runtime's test on wasm32).
    #[test]
    fn set_rest_runs_as_with_rest() {
        let (mut e, pat, g) = rest_shirt();
        let (mut plain, _, _) = rest_shirt();
        // The engine drops its mesh after the build (memory), so the
        // direct run starts from a fresh copy of the same shirt.
        let (fresh, _, _) = rest_shirt();
        e.try_set_rest(r#"{"seam_bend_deg":10}"#, Some(&pat), None).unwrap();
        assert!(e.step(8).is_ok() && plain.step(8).is_ok());
        let through = e.positions();
        let corners: Vec<[[f64; 2]; 3]> = pat.chunks_exact(6).map(|c| [0, 1, 2].map(|k| [f64::from(c[2 * k]), f64::from(c[2 * k + 1])])).collect();
        let rest = ClothRest::from_panels(RestPanels::new(g.triangles.clone(), corners, Vec::new())).with_seam_bend(10f32.to_radians());
        let opts = parse_options(REST_SHIRT_OPTIONS).unwrap().opts;
        let mut sim = ClothSim::with_rest(&fresh.mesh, &rest, &g.pins, &opts).unwrap();
        for _ in 0..8 {
            sim.step_frame_moving(&mut [], &[]).unwrap();
        }
        let direct: Vec<f32> = sim.positions().iter().flatten().copied().collect();
        assert!(through == direct, "set_rest and with_rest differ");
        assert!(through != plain.positions(), "the rest changed nothing");
        assert!(through.iter().all(|x| x.is_finite()));
        let h = fnv(&through);
        if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
            println!("REST_HASH {h}");
        }
        assert_eq!(h, REST_HASH, "REST_HASH {h}");
        // The engine's solver is the with_rest one, memory included.
        assert_eq!(e.memory_bytes(), sim.memory_bytes() as f64);
    }

    /// `set_rest`'s trailing `length_scale` (one per triangle of
    /// `indices`): left off, or all ones, it is the run without it bit for
    /// bit; given, it runs as `ClothRest::with_length_scale` by face slot;
    /// a wrong count or value is refused as `rest.length_scale`.
    #[test]
    fn set_rest_length_scale_is_optional_and_runs_as_with_rest() {
        let run = |scale: Option<&[f32]>, json: &str, pattern: bool| {
            let (mut e, pat, _) = rest_shirt();
            e.try_set_rest_scaled(json, if pattern { Some(&pat) } else { None }, None, scale).unwrap();
            assert!(e.step(6).is_ok());
            e.positions()
        };
        let (_, pat, g) = rest_shirt();
        let nt = g.triangles.len();
        let ones = vec![1.0f32; nt];
        let without = run(None, r#"{"seam_bend_deg":10}"#, true);
        assert!(without == run(Some(&ones), r#"{"seam_bend_deg":10}"#, true), "all ones differ from none");
        // Only a scale (no other rest option) is a rest by itself.
        let scale: Vec<f32> = (0..nt).map(|i| if i % 3 == 0 { 0.9 } else { 1.05 }).collect();
        let through = run(Some(&scale), "", false);
        let (fresh, _, _) = rest_shirt();
        let mut by_tri = std::collections::HashMap::new();
        for (i, t) in g.triangles.iter().enumerate() {
            let mut k = *t;
            k.sort_unstable();
            by_tri.insert(k, i);
        }
        let mut per_face = vec![1.0f32; fresh.mesh.face_slots()];
        for f in fresh.mesh.faces() {
            let mut k = [0u32; 3];
            for (j, v) in fresh.mesh.face_vertices(f).enumerate() {
                k[j] = v.raw();
            }
            k.sort_unstable();
            per_face[f.raw() as usize] = scale[by_tri[&k]];
        }
        let opts = parse_options(REST_SHIRT_OPTIONS).unwrap().opts;
        let mut sim = ClothSim::with_rest(&fresh.mesh, &ClothRest::default().with_length_scale(per_face), &g.pins, &opts).unwrap();
        for _ in 0..6 {
            sim.step_frame_moving(&mut [], &[]).unwrap();
        }
        let direct: Vec<f32> = sim.positions().iter().flatten().copied().collect();
        assert!(through == direct, "set_rest's length_scale and with_rest differ");
        assert!(through != run(None, r#"{"bend":"start"}"#, false), "the scale changed nothing");
        // Refusals.
        let field = |r: Result<(), String>| r.unwrap_err().split(':').next().unwrap_or("").to_string();
        let (mut e, _, _) = rest_shirt();
        assert_eq!(field(e.try_set_rest_scaled("", Some(&pat), None, Some(&ones[1..]))), "rest.length_scale");
        let mut nan = ones.clone();
        nan[7] = f32::NAN;
        assert_eq!(field(e.try_set_rest_scaled("", Some(&pat), None, Some(&nan))), "rest.length_scale");
        let mut big = ones.clone();
        big[7] = 4.5;
        assert_eq!(field(e.try_set_rest_scaled("", None, None, Some(&big))), "rest.length_scale");
        // Named by triangle index.
        let m = e.try_set_rest_scaled("", None, None, Some(&big)).unwrap_err();
        assert!(m.contains("triangle 7"), "{m}");
        // A good scale alone is taken.
        e.try_set_rest_scaled("", None, None, Some(&ones)).unwrap();

        // Repeated triangles are refused (as a pattern's are).
        let pos = [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]];
        let mesh = Mesh::from_triangles(&pos, &[0, 1, 2, 1, 3, 2]).unwrap();
        assert!(face_scale(&mesh, &[0, 1, 2, 1, 3, 2], 2, &[1.0, 2.0]).is_ok());
        let m = face_scale(&mesh, &[0, 1, 2, 2, 0, 1], 2, &[1.0, 2.0]).unwrap_err();
        assert!(m.starts_with("rest.length_scale") && m.contains("triangle 1 repeats"), "{m}");
        // A quad cloth has no per-triangle scale.
        let flat: Vec<f32> = pos.iter().flatten().copied().collect();
        let mut q = ClothEngine::new(&flat, &[0, 1, 3, 2], Some(vec![4]), "{}").unwrap_or_else(|_| panic!("engine"));
        let m = q.try_set_rest_scaled("", None, None, Some(&[1.0, 1.0])).unwrap_err();
        assert!(m.starts_with("rest.length_scale") && m.contains("triangle mesh"), "{m}");
    }

    /// The rest's 0.5 KiB per vertex can be what pushes a cloth over the
    /// memory budget: then the refusal names `rest`; one cloth vertex
    /// fewer fits.
    #[test]
    fn a_rest_over_the_memory_budget_is_refused_as_rest() {
        let fits = |v: u64, rest: bool| memory_refusal_for(v, 1, 1000, false, false, 0, rest, false);
        // The most vertices that fit without a rest, then with one.
        let most = |rest: bool| {
            let (mut lo, mut hi) = (1u64, 1u64 << 32);
            while lo + 1 < hi {
                let mid = (lo + hi) / 2;
                if fits(mid, rest).is_ok() { lo = mid } else { hi = mid }
            }
            lo
        };
        let (plain, with_rest) = (most(false), most(true));
        assert!(with_rest < plain, "{with_rest} {plain}");
        let m = fits(with_rest + 1, true).unwrap_err();
        assert!(m.starts_with("rest: ") && m.contains("0.5 KiB per vertex"), "{m}");
        assert!(fits(with_rest + 1, false).is_ok());
        assert!(fits(plain + 1, true).unwrap_err().starts_with("mesh: "));
        // The engine counts its rest: the same check on a set rest.
        let (mut e, pat, _) = rest_shirt();
        assert!(e.memory_refusal(0, 0).is_ok());
        e.try_set_rest("", Some(&pat), None).unwrap();
        assert!(e.memory_refusal(0, 0).is_ok());
    }

    /// `set_rest` checks its options and arrays when called, naming the
    /// field at fault (as `rest.<field>`), and only before the first step.
    #[test]
    fn set_rest_checks_its_input() {
        let (mut e, pat, g) = rest_shirt();
        let pos: Vec<f32> = g.positions.iter().flatten().copied().collect();
        let field = |r: Result<(), String>| {
            let m = r.expect_err("refused");
            m.split(": ").next().unwrap().to_string()
        };
        assert_eq!(field(e.try_set_rest("{}", None, None)), "rest");
        assert_eq!(field(e.try_set_rest("[1]", Some(&pat), None)), "rest");
        assert_eq!(field(e.try_set_rest(r#"{"sideways":1}"#, Some(&pat), None)), "rest.sideways");
        assert_eq!(field(e.try_set_rest("{}", Some(&pat[..6]), None)), "rest.pattern");
        let mut nan = pat.clone();
        nan[3] = f32::NAN;
        assert_eq!(field(e.try_set_rest("{}", Some(&nan), None)), "rest.pattern");
        // Past the solver's own checks (ClothRest::validate): far corners.
        let mut far = pat.clone();
        far[0] = 2e6;
        let m = e.try_set_rest("{}", Some(&far), None).unwrap_err();
        assert!(m.starts_with("rest.pattern: ") && m.contains("1e6"), "{m}");
        assert_eq!(field(e.try_set_rest("{}", None, Some(&pos[3..]))), "rest.positions");
        let mut far = pos.clone();
        far[4] = 2.0 * meshforge::MAX_COORDINATE;
        let m = e.try_set_rest("{}", None, Some(&far)).unwrap_err();
        assert!(m.starts_with("rest.positions: "), "{m}");
        assert_eq!(field(e.try_set_rest(r#"{"bend":"rest"}"#, Some(&pat), None)), "rest.bend");
        assert_eq!(field(e.try_set_rest(r#"{"bend":"curly"}"#, Some(&pat), None)), "rest.bend");
        assert_eq!(field(e.try_set_rest(r#"{"bend":3}"#, Some(&pat), None)), "rest.bend");
        assert_eq!(field(e.try_set_rest(r#"{"seam_bend_deg":5}"#, None, Some(&pos))), "rest.seam_bend_deg");
        assert_eq!(field(e.try_set_rest(r#"{"seam_bend_deg":200}"#, Some(&pat), None)), "rest.seam_bend_deg");
        assert_eq!(field(e.try_set_rest(r#"{"bend_model_from":"sideways"}"#, Some(&pat), None)), "rest.bend_model_from");
        // bend_model_from only where the rest angles can differ from the
        // start's (as cloth_simulate).
        assert_eq!(field(e.try_set_rest(r#"{"bend_model_from":"start"}"#, None, None)), "rest.bend_model_from");
        assert_eq!(field(e.try_set_rest(r#"{"bend_model_from":"start","bend":"start"}"#, Some(&pat), None)), "rest.bend_model_from");
        assert_eq!(field(e.try_set_rest(r#"{"bend_model_from":"start","bend":"start"}"#, None, Some(&pos))), "rest.bend_model_from");
        // Out-of-range positions with a pattern (their angles only): still
        // the positions at fault.
        let mut far = pos.clone();
        far[4] = 2.0 * meshforge::MAX_COORDINATE;
        let m = e.try_set_rest("", Some(&pat), Some(&far)).unwrap_err();
        assert!(m.starts_with("rest.positions: "), "{m}");
        assert_eq!(field(e.try_set_rest("", Some(&pat), Some(&pos[3..]))), "rest.positions");
        assert!(e.rest.is_none(), "a refused rest leaves none");
        e.try_set_rest(r#"{"bend_model_from":"start","bend":"start","seam_bend_deg":5}"#, Some(&pat), None).unwrap();
        e.try_set_rest(r#"{"bend_model_from":"start"}"#, Some(&pat), None).unwrap();
        e.try_set_rest(r#"{"bend":"flat"}"#, None, None).unwrap();
        e.try_set_rest("", None, Some(&pos)).unwrap();
        e.try_set_rest(r#"{"bend":"rest"}"#, Some(&pat), Some(&pos)).unwrap();
        assert!(e.rest.is_some());
        // A refusal keeps the rest set before it.
        assert!(e.try_set_rest(r#"{"bend":"curly"}"#, None, None).is_err());
        assert!(matches!(e.rest.as_ref().map(|r| &r.bend), Some(RestBend::Shape(_))));
        assert!(e.step(1).is_ok());
        assert_eq!(field(e.try_set_rest("", Some(&pat), None)), "rest");
        // A pattern needs triangles.
        let mut q = engine(4);
        let n_tris = q.indices().len() / 3;
        assert_eq!(field(q.try_set_rest("", Some(&vec![0.0; n_tris * 6]), None)), "rest.pattern");
    }
}
