//! The cloth cases of meshforge-bench (`op: "cloth"`): a cloth mesh (the
//! case input) simulated for a fixed number of frames against static
//! colliders, with some vertices pinned. Mirrors `Cloth` in
//! `bench-blender/blender_bench.py`; README "Cloth" says what is matched
//! (the physical setup: sizes, mass per area, gravity, simulated time,
//! collision distance, pins) and what is not (each solver's own knobs).
//!
//! Timed: building the colliders and the simulation, then every frame (what
//! Blender does in its first `frame_set` and the frames after it). Each
//! frame's time is also recorded, and the root-mean-square speed of the free
//! vertices from one frame to the next (the same rule on both sides) gives
//! the rest frame and the time to rest.

use crate::{f, gen_input, timed, Runner};
use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim};
use meshforge::{Mesh, Point3};
use serde_json::{json, Value};
use std::time::Instant;

/// Frames in a row below the rest speed that count as at rest.
pub const REST_FRAMES: usize = 3;

/// Pinned vertex ids of a case: `op_params.pins` is a list of ids, or
/// `{"radius_xy": r}` for every vertex with `x² + y² <= r²` (the Cusick
/// test's clamped centre).
pub fn pins(p: &Value, pos: &[Point3]) -> Result<Vec<u32>, String> {
    match p.get("pins") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| {
                v.as_u64()
                    .map(|x| x as u32)
                    .ok_or_else(|| format!("pins: bad id {v}"))
            })
            .collect(),
        Some(Value::Object(o)) => {
            let r = o
                .get("radius_xy")
                .and_then(Value::as_f64)
                .ok_or("pins: expected {\"radius_xy\": r}")?;
            let r2 = r * r * (1.0 + 1e-6);
            Ok((0..pos.len() as u32)
                .filter(|&i| {
                    let q = pos[i as usize];
                    (q[0] as f64).powi(2) + (q[1] as f64).powi(2) <= r2
                })
                .collect())
        }
        Some(v) => Err(format!("pins: expected a list of vertex ids, got {v}")),
    }
}

/// The collider meshes of a case (`op_params.colliders`: inputs in the same
/// form as `input`).
pub fn colliders(p: &Value) -> Result<Vec<Mesh>, String> {
    let Some(list) = p.get("colliders").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    list.iter().map(|c| gen_input(c)?.mesh()).collect()
}

/// Our solver's options for a case: the shared physical setup, plus our
/// own `meshforge` block (substeps, stiffness).
pub fn options(p: &Value) -> Result<ClothOptions, String> {
    let mut o = ClothOptions::default();
    if let Some(g) = p.get("gravity").and_then(Value::as_array) {
        if g.len() != 3 {
            return Err("gravity: expected [x, y, z]".into());
        }
        for (o, g) in o.gravity.iter_mut().zip(g) {
            *o = g.as_f64().ok_or("gravity: not a number")? as f32;
        }
    }
    o.density = f(p, "density", o.density as f64) as f32;
    o.thickness = f(p, "thickness", o.thickness as f64) as f32;
    o.fps = f(p, "fps", o.fps as f64) as f32;
    let m = p.get("meshforge").cloned().unwrap_or(json!({}));
    o.substeps = f(&m, "substeps", o.substeps as f64) as u32;
    o.stretch_iterations = f(&m, "stretch_iterations", o.stretch_iterations as f64) as u32;
    o.stretch = f(&m, "stretch", o.stretch as f64) as f32;
    o.shear = f(&m, "shear", o.shear as f64) as f32;
    o.bend = f(&m, "bend", o.bend as f64) as f32;
    o.damping = f(&m, "damping", o.damping as f64) as f32;
    o.friction = f(&m, "friction", o.friction as f64) as f32;
    o.validate().map_err(|e| e.to_string())?;
    Ok(o)
}

/// Blender's bending in the case, as our bending stiffness (N·m): the
/// same bending length for both. Measured black-box with a Peirce
/// cantilever (bench-blender/README.md, "Cloth bending"): Blender's cloth
/// with bending stiffness `s` (default 0.5), edge length `h` and vertex
/// mass `m` has a bending length `c` with `c³ ≈ 0.022·s·h³/m` (m, kg;
/// within about 20% over h 5 mm to 2 cm and m 3e-5 to 3e-3 kg). A cloth of
/// mass per area `ρ` has that bending length with `B = ρ·|g|·c³`. `h` is
/// the mesh's mean edge length. `None` when the case has no
/// `blender.vertex_mass` or sets `meshforge.bend` itself.
pub fn blender_bend(p: &Value, mesh: &Mesh, opts: &ClothOptions) -> Option<f32> {
    let m = p.get("blender")?.get("vertex_mass")?.as_f64()?;
    if p.get("meshforge").and_then(|b| b.get("bend")).is_some() || m <= 0.0 {
        return None;
    }
    let s = f(&p["blender"], "bending_stiffness", 0.5);
    let (mut sum, mut n) = (0.0f64, 0usize);
    for e in mesh.edges() {
        let (a, b) = mesh.edge_vertices(e);
        let (a, b) = (mesh.position(a), mesh.position(b));
        sum += (0..3).map(|k| ((b[k] - a[k]) as f64).powi(2)).sum::<f64>().sqrt();
        n += 1;
    }
    if n == 0 {
        return None;
    }
    let h = sum / n as f64;
    let c3 = 0.022 * s * h.powi(3) / m;
    let g = opts.gravity.iter().map(|&x| (x as f64).powi(2)).sum::<f64>().sqrt();
    Some((opts.density as f64 * g * c3) as f32)
}

/// Root-mean-square speed (m/s) of the vertices not in `pinned` between two
/// frames `1/fps` apart.
pub fn rms_speed(a: &[Point3], b: &[Point3], pinned: &[bool], fps: f64) -> f64 {
    let mut s = 0.0f64;
    let mut n = 0usize;
    for i in 0..a.len().min(b.len()) {
        if pinned.get(i).copied().unwrap_or(false) {
            continue;
        }
        let d: f64 = (0..3).map(|k| ((b[i][k] - a[i][k]) as f64).powi(2)).sum();
        s += d;
        n += 1;
    }
    if n == 0 {
        0.0
    } else {
        (s / n as f64).sqrt() * fps
    }
}

/// First frame (1-based) of the first run of [`REST_FRAMES`] frames whose
/// speed is below `eps`.
pub fn rest_frame(speeds: &[f64], eps: f64) -> Option<usize> {
    let mut run = 0;
    for (i, &s) in speeds.iter().enumerate() {
        if s < eps {
            run += 1;
            if run == REST_FRAMES {
                return Some(i + 2 - REST_FRAMES);
            }
        } else {
            run = 0;
        }
    }
    None
}

pub fn prepare(op: &str, p: &Value, _input: &Value) -> Option<Result<(String, Runner), String>> {
    if op != "cloth" {
        return None;
    }
    Some((|| {
        let opts = options(p)?;
        let cols = colliders(p)?;
        let frames = f(p, "frames", 48.0) as usize;
        let rest_eps = f(p, "rest_speed", 0.01);
        let p = p.clone();
        let impl_name = format!(
            "meshforge::ops::cloth::ClothSim (XPBD, {} substeps/frame)",
            opts.substeps
        );
        let runner: Runner = Box::new(move |mut m: Mesh| {
            let pins = pins(&p, m.positions())?;
            let mut opts = opts.clone();
            if let Some(b) = blender_bend(&p, &m, &opts) {
                opts.bend = b;
            }
            let mut frame_ms = Vec::with_capacity(frames);
            let mut speeds = Vec::with_capacity(frames);
            let mut setup_ms = 0.0;
            let mut pinned = vec![false; m.vertex_slots()];
            for &v in &pins {
                if let Some(x) = pinned.get_mut(v as usize) {
                    *x = true;
                }
            }
            let (t, r) = timed(|| -> Result<(ClothSim, Vec<ClothCollider>), String> {
                let t0 = Instant::now();
                let cs: Vec<ClothCollider> = cols
                    .iter()
                    .map(|c| ClothCollider::new(c).ok_or("collider has no faces"))
                    .collect::<Result<_, _>>()?;
                let mut sim = ClothSim::new(&m, &pins, &opts).map_err(|e| e.to_string())?;
                let refs: Vec<&ClothCollider> = cs.iter().collect();
                setup_ms = t0.elapsed().as_secs_f64() * 1000.0;
                let mut last = sim.positions().to_vec();
                for _ in 0..frames {
                    let tf = Instant::now();
                    sim.step_frame(&refs).map_err(|e| e.to_string())?;
                    frame_ms.push(tf.elapsed().as_secs_f64() * 1000.0);
                    let cur = sim.positions();
                    speeds.push(rms_speed(&last, cur, &pinned, opts.fps as f64));
                    last.copy_from_slice(cur);
                }
                Ok((sim, cs))
            });
            let (sim, cs) = r?;
            sim.write_back(&mut m);
            let refs: Vec<&ClothCollider> = cs.iter().collect();
            let rep = sim.report(&refs);
            let rest = rest_frame(&speeds, rest_eps);
            let secs = frames as f64 / opts.fps as f64;
            let (ns, nb, na, nc) = sim.constraint_counts();
            let extra = json!({
                "frames": frames,
                "sim_seconds": secs,
                "ms_per_sim_s": t / secs,
                "setup_ms": setup_ms,
                "frame_ms": frame_ms,
                "rms_speed": speeds,
                "rest_frame": rest,
                "ms_to_rest": rest.map(|r| setup_ms + frame_ms[..r].iter().sum::<f64>()),
                "substeps": opts.substeps,
                "bend": opts.bend,
                "constraints": { "stretch_shear": ns, "bend": nb, "attach": na, "colours": nc },
                "self_report": {
                    "max_strain": rep.max_strain,
                    "p95_strain": rep.p95_strain,
                    "penetrations": rep.penetrations,
                    "max_penetration": rep.max_penetration,
                    "pins_moved": rep.pins_moved,
                },
            });
            Ok((t, m, extra))
        });
        Ok((impl_name, runner))
    })())
}

/// With `quality.converged`, the same case at 4x our substeps (untimed):
/// bench-quality measures our timed result against it.
pub fn converged(case: &Value, input: &Mesh) -> Result<Option<Mesh>, String> {
    if case["quality"]["converged"].as_bool() != Some(true) {
        return Ok(None);
    }
    let p = &case["op_params"];
    let mut opts = options(p)?;
    if let Some(b) = blender_bend(p, input, &opts) {
        opts.bend = b;
    }
    opts.substeps = (opts.substeps * 4).min(meshforge::ops::cloth::MAX_SUBSTEPS);
    let pins = pins(p, input.positions())?;
    let meshes = colliders(p)?;
    let cs: Vec<ClothCollider> = meshes
        .iter()
        .map(|c| ClothCollider::new(c).ok_or("collider has no faces"))
        .collect::<Result<_, _>>()?;
    let refs: Vec<&ClothCollider> = cs.iter().collect();
    let mut sim = ClothSim::new(input, &pins, &opts).map_err(|e| e.to_string())?;
    sim.run(f(p, "frames", 48.0) as u32, false, &refs)
        .map_err(|e| e.to_string())?;
    let mut m = input.clone();
    sim.write_back(&mut m);
    Ok(Some(m))
}
