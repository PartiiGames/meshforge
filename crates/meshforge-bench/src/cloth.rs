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
use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothRest, ClothSim, SelfExclusion};
use meshforge::ops::fit::FitTarget;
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

/// Blender cloth stiffness keys a case may not set (see [`options`]).
pub const BLENDER_STIFFNESS_KEYS: [&str; 4] = [
    "tension_stiffness",
    "compression_stiffness",
    "shear_stiffness",
    "bending_stiffness",
];
/// Blender's default cloth bending stiffness.
const BLENDER_BENDING: f64 = 0.5;

/// Measured correction of the Peirce bending `ρ·|g|·0.022·s·h³/m` for the
/// bench's own cloth (Blender's default bending 0.5 at its 0.3 kg vertex
/// mass, our density 0.15 at the default 32 substeps), by mean edge length
/// `h` (m): the nominal `bend` is divided by it. Measured with the same
/// cantilever on both sides at each bench row's edge length (strip of
/// edge `h`, overhang 10 edges, gravity lowered to 0.00395 so the strip
/// bends 20° to 70° while the stiffness per substep stays the bench's):
/// `F = (c_ours / c_Blender)³` at the nominal `bend` (bench-blender/README.md,
/// "Cloth bending at the bench's own scale"). Two effects in one: our quad
/// strip bends about 3.9x stiffer than its nominal `bend`, and Blender's
/// bending length does not scale with `h` as `c³ ∝ h³` (at 2.7 mm it is
/// 0.37 of that, at 1 cm 1.41). The 1.143 cm point is the least sure: our
/// strip's own factor there was 3.06 at frame 7680 (3.00 at 3840), still
/// creeping, and was never re-run at 10x or 100x the bench's ratio, where
/// the other two edge lengths gave 3.7 to 4.3. Measured at Blender vertex mass 0.3 kg
/// only (other masses warn once). Between 2.7 mm and 1 cm the value is
/// interpolated, not measured (Blender's ratio to the formula is not
/// monotonic there). F was measured at reduced gravity and is applied at
/// full gravity: that transfer is assumed, and the only evidence for it is
/// the bench shapes getting closer on three of four rows.
const BEND_CORRECTION: [(f64, f64); 3] = [(0.0027, 10.4), (0.01, 2.73), (0.01143, 2.71)];

/// [`BEND_CORRECTION`] at edge length `h`: log-log interpolated between the
/// measured edge lengths, the nearest one's value outside them.
pub fn bend_correction(h: f64) -> f64 {
    let t = &BEND_CORRECTION;
    if h <= t[0].0 {
        return t[0].1;
    }
    for w in t.windows(2) {
        let ((h0, f0), (h1, f1)) = (w[0], w[1]);
        if h <= h1 {
            let a = (h / h0).ln() / (h1 / h0).ln();
            return (f0.ln() + a * (f1.ln() - f0.ln())).exp();
        }
    }
    t[t.len() - 1].1
}

/// Our solver's options for a case: the shared physical setup, plus our
/// own `meshforge` block (substeps, stiffness).
pub fn options(p: &Value) -> Result<ClothOptions, String> {
    let mut o = ClothOptions::default();
    // Blender's own stiffness stays at its defaults: our bending, stretch
    // and shear are calibrated against those (README "Cloth bending",
    // "Cloth membrane"), and blender_bench.py does not set them either.
    for k in BLENDER_STIFFNESS_KEYS {
        if p.get("blender").and_then(|b| b.get(k)).is_some() {
            return Err(format!(
                "blender.{k}: not supported (the cloth rows are calibrated at Blender's default stiffness)"
            ));
        }
    }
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
    // The cloth rows run self-collision on both sides by default (Blender's
    // `blender.self_collision` defaults to true too), whatever the library's
    // default: the board compares the two self-collisions.
    o.self_collision = true;
    if let Some(b) = m.get("self_collision") {
        o.self_collision = b.as_bool().ok_or("meshforge.self_collision: expected true or false")?;
    }
    o.validate().map_err(|e| e.to_string())?;
    Ok(o)
}

/// Blender's default cloth in the case, in our units: bending and shear
/// stiffness (N·m, N/m), collider friction ([`blender_friction`]) and air
/// damping ([`BLENDER_AIR_DRAG`]) set on `opts`, each unless the case's
/// `meshforge` block sets it. Nothing when the case has no
/// `blender.vertex_mass`. All were measured black-box on Blender 5.0.1
/// at its default stiffness (bench-blender/README.md, "Cloth bending",
/// "Cloth membrane", "Cloth friction", "Cloth air drag"), with `h` the
/// mesh's mean edge length, `m` Blender's vertex mass and `ρ` our mass per
/// area:
///
/// - bending (Peirce cantilever, `cantilever.py`): bending length
///   `c³ ≈ 0.022·s·h³/m` at bending stiffness `s` = 0.5 (within about 20%
///   over h 5 mm to 2 cm, m 3e-5 to 3e-3 kg); the same `c` for us would be
///   `B = ρ·|g|·c³`, divided by [`bend_correction`] (measured: at the
///   bench's own edge lengths and substeps our strip with that `B` bends
///   2.7x to 10x stiffer than Blender's).
/// - stretch (`membrane.py tensile`, a strip hanging from its top row):
///   Blender's strip strains 0.253 % (1 cm edges); ours at the default
///   `stretch` 5000 strains 0.235 % (`membrane_debug`), so stretch stays at
///   the default. (A softer `stretch` meant to match Blender's stiffness
///   over weight, `k = ρ·T_B·h/m` with `T_B` ≈ 18,200 N, would not: our
///   effective stiffness is linear in `stretch` only below about 100 N/m
///   and is capped by the solver's iterations above it.)
/// - shear (`membrane.py shear`, a panel cantilevered in its own plane):
///   `S_B` ≈ 1,610 N (default shear 5), `G = ρ·S_B·h/m`; our effective shear
///   modulus is `shear / 4.3`, so `shear = 4.3·G`.
pub fn blender_material(p: &Value, mesh: &Mesh, opts: &mut ClothOptions) {
    let Some(m) = p
        .get("blender")
        .and_then(|b| b.get("vertex_mass"))
        .and_then(Value::as_f64)
        .filter(|&m| m > 0.0)
    else {
        return;
    };
    let (mut sum, mut n) = (0.0f64, 0usize);
    for e in mesh.edges() {
        let (a, b) = mesh.edge_vertices(e);
        let (a, b) = (mesh.position(a), mesh.position(b));
        sum += (0..3).map(|k| ((b[k] - a[k]) as f64).powi(2)).sum::<f64>().sqrt();
        n += 1;
    }
    if n == 0 {
        return;
    }
    let h = sum / n as f64;
    let rho = opts.density as f64;
    let g = opts.gravity.iter().map(|&x| (x as f64).powi(2)).sum::<f64>().sqrt();
    let ours = |k: &str| p.get("meshforge").and_then(|b| b.get(k)).is_some();
    if !ours("bend") {
        if (m - CALIBRATED_VERTEX_MASS).abs() > 1e-9 {
            static WARN: std::sync::Once = std::sync::Once::new();
            WARN.call_once(|| {
                eprintln!(
                    "warning: cloth bend correction is measured at Blender vertex mass {CALIBRATED_VERTEX_MASS} kg, this case has {m}"
                )
            });
        }
        opts.bend = (rho * g * 0.022 * BLENDER_BENDING * h.powi(3) / m / bend_correction(h)) as f32;
    }
    if !ours("shear") {
        opts.shear = (rho * BLENDER_SHEAR_N * h / m * OUR_SHEAR_PER_G) as f32;
    }
    if !ours("friction") {
        opts.friction = blender_friction(p) as f32;
    }
    if !ours("damping") {
        opts.damping = (BLENDER_AIR_DRAG * BLENDER_AIR_DAMPING / m) as f32;
    }
}

/// Blender's cloth air damping as a velocity decay rate (1/s):
/// `c = 0.239·air_damping / vertex mass`, measured black-box with free
/// falls (`bench-blender/airdrag.py`, README "Cloth air drag"): linear in
/// the speed (the fit dv/dt = A - c·v leaves under 1 % residual at 0.3 kg
/// and heavier; up to about 10 % at 0.15 kg), the same for a flat and an
/// edge-on patch, and independent of the edge length and the patch size,
/// over air damping 0.5 to 5 and vertex mass 0.15 to 1.2 kg (quality 2
/// within 4 % of quality 5; at 0.075 kg it falls 7.5 to 20 % short). Our
/// `damping` is that rate exactly. Blender's gravity response (0.576·|g|
/// in free fall) is not copied.
const BLENDER_AIR_DRAG: f64 = 0.239;
/// Blender's default cloth air damping (the rows do not set it).
const BLENDER_AIR_DAMPING: f64 = 1.0;

/// Blender's collider cloth friction (`collision.cloth_friction`) at its
/// default, 5, as our Coulomb coefficient. Measured black-box with the
/// incline test (`bench-blender/friction.py`, README "Cloth friction") at
/// Blender vertex mass 0.3 kg, the rows' (at 0.15 kg the breakaway angle is
/// about 18 % steeper; other masses were not measured, and a case with
/// another `blender.vertex_mass` gets a warning): a 10 cm patch on a tilted
/// plane breaks away at `tan θ = 0.026` with collision quality 2 and
/// `0.045` with 5 (the edge length does not change it), and above that
/// slides like our Coulomb friction at the same `tan θ` (speed against each
/// solver's frictionless slide at the same quality within about 0.1 from 3
/// to 45 degrees). The cloth's own `collision_settings.friction` changes
/// nothing there. Other collision qualities interpolate the measured ones,
/// per unit of friction: 1: 0.0046 and 3: 0.0080 (measured at friction 20
/// only), 2: 0.0052 and 5: 0.0090 (measured at friction 5 and 20).
pub fn blender_friction(p: &Value) -> f64 {
    if let Some(m) = p
        .get("blender")
        .and_then(|b| b.get("vertex_mass"))
        .and_then(Value::as_f64)
    {
        if (m - CALIBRATED_VERTEX_MASS).abs() > 1e-9 {
            static WARN: std::sync::Once = std::sync::Once::new();
            WARN.call_once(|| {
                eprintln!(
                    "warning: cloth friction is calibrated at Blender vertex mass {CALIBRATED_VERTEX_MASS} kg, this case has {m}"
                )
            });
        }
    }
    let cq = p
        .get("blender")
        .and_then(|b| b.get("collision_quality"))
        .and_then(Value::as_f64)
        .unwrap_or(2.0);
    const PER_UNIT: [(f64, f64); 4] = [(1.0, 0.0046), (2.0, 0.0052), (3.0, 0.0080), (5.0, 0.0090)];
    let k = if cq <= PER_UNIT[0].0 {
        PER_UNIT[0].1
    } else if cq >= PER_UNIT[3].0 {
        PER_UNIT[3].1
    } else {
        let i = PER_UNIT.iter().position(|&(q, _)| q >= cq).unwrap();
        let ((q0, k0), (q1, k1)) = (PER_UNIT[i - 1], PER_UNIT[i]);
        k0 + (k1 - k0) * (cq - q0) / (q1 - q0)
    };
    k * BLENDER_COLLIDER_FRICTION
}

/// Blender's default collider cloth friction (the rows do not set it).
const BLENDER_COLLIDER_FRICTION: f64 = 5.0;
/// The Blender vertex mass [`blender_friction`] was measured at.
const CALIBRATED_VERTEX_MASS: f64 = 0.3;

/// Blender's in-plane shear force per unit shear at its default shear (5),
/// measured with `membrane.py shear`.
const BLENDER_SHEAR_N: f64 = 1_610.0;
/// Our `shear` per unit effective shear modulus (`membrane_debug`).
const OUR_SHEAR_PER_G: f64 = 4.3;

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

/// The drape plan of wave 5 S1c (`op_params.meshforge.plan`, the poncho
/// row `cloth_drape_body_poncho_5k_cq5_plan`): a coarse proxy annulus
/// simulated instead of the case's fine one, and the fine one placed on it
/// at the end (bilinear in the proxy quad holding each fine rest point, then
/// pushed out of the first collider to the clearance). The proxy runs at
/// `substeps`, `damping` x `damping_scale`, self-collision with
/// [`SelfExclusion::Rest`] and the clearance as its thickness: the base
/// layer's p95 offset from the body (`clearance_from`: meshes as in
/// `colliders`, measured against the first collider), at least the case's
/// thickness. Bench code only: the library's defaults are unchanged.
/// `{"proxy": {"rings": R, "segments": S}, "substeps": 64, "damping_scale":
/// 4, "clearance_from": [...], "relax_frames": 0}`; the case input must be
/// an `annulus`, with no pins. `relax_frames` > 0: after the follow, the
/// fine mesh itself runs that many frames from the followed positions
/// (rest: its own rest shape; the plan's options calibrated on the fine
/// mesh), timed inside the row, to take out the follow's compression; 0
/// (the default) is the row without it, bit for bit.
struct Plan {
    rings: u32,
    segs: u32,
    r0: f64,
    r1: f64,
    c: [f64; 3],
    clearance: f32,
    body: FitTarget,
    proxy: Mesh,
    opts: ClothOptions,
    relax_frames: usize,
    /// The plan's options for the fine mesh (only with `relax_frames`).
    fine_opts: Option<ClothOptions>,
}

/// The case's plan, if it has one.
fn plan_of(p: &Value, input: &Value) -> Result<Option<Plan>, String> {
    let Some(pl) = p.get("meshforge").and_then(|m| m.get("plan")) else {
        return Ok(None);
    };
    if input["generator"].as_str() != Some("annulus") {
        return Err("meshforge.plan: the input must be an annulus".into());
    }
    if p.get("pins").is_some() {
        return Err("meshforge.plan: pins are not supported".into());
    }
    let ip = &input["params"];
    let u = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64).map(|x| x as u32).ok_or(format!("meshforge.plan: {k} missing"));
    let (rings, segs) = (u(&pl["proxy"], "rings")?, u(&pl["proxy"], "segments")?);
    let (r0, r1) = (f(ip, "r_in", 0.1), f(ip, "r_out", 0.5));
    let c = crate::center(ip);
    let proxy_in = json!({"rings": rings, "segments": segs, "r_in": r0, "r_out": r1, "center": [c[0], c[1], c[2]]});
    let proxy = crate::drape::gen("annulus", &proxy_in).ok_or("annulus generator")??.mesh()?;
    let cols = colliders(p)?;
    let body = cols.first().and_then(FitTarget::new).ok_or("meshforge.plan: needs a body (first collider)")?;
    let layers = colliders(&json!({"colliders": pl.get("clearance_from").cloned().unwrap_or(json!([]))}))?;
    let mut d: Vec<f32> = layers
        .iter()
        .flat_map(|l| l.positions().iter().filter_map(|&q| body.signed_distance(q).map(|x| x.0)).collect::<Vec<_>>())
        .collect();
    d.sort_by(f32::total_cmp);
    let base = options(p)?;
    let p95 = if d.is_empty() { 0.0 } else { d[(d.len() - 1) * 95 / 100] };
    let clearance = p95.max(base.thickness);
    let planned = |m: &Mesh| -> Result<ClothOptions, String> {
        let mut o = base.clone();
        blender_material(p, m, &mut o);
        o.substeps = f(pl, "substeps", 64.0) as u32;
        o.damping *= f(pl, "damping_scale", 4.0) as f32;
        o.self_exclusion = SelfExclusion::Rest;
        o.thickness = clearance;
        o.validate().map_err(|e| e.to_string())?;
        Ok(o)
    };
    let opts = planned(&proxy)?;
    let relax_frames = pl.get("relax_frames").map_or(Ok(0), |v| v.as_u64().filter(|&x| x <= 240).ok_or("meshforge.plan.relax_frames: an integer 0..=240"))? as usize;
    let fine_opts = if relax_frames > 0 {
        let fine = crate::drape::gen("annulus", ip).ok_or("annulus generator")??.mesh()?;
        Some(planned(&fine)?)
    } else {
        None
    };
    Ok(Some(Plan { rings, segs, r0, r1, c, clearance, body, proxy, opts, relax_frames, fine_opts }))
}

impl Plan {
    /// The fine mesh's positions on the proxy's `cpos` (`rest`: the fine
    /// rest positions); returns them and how many were pushed out.
    fn follow(&self, rest: &[Point3], cpos: &[Point3]) -> (Vec<Point3>, usize) {
        let (cs, n) = (self.segs, self.rings);
        let v = |k: u32, j: u32| (k * cs + (j % cs)) as usize;
        let tau = 2.0 * std::f64::consts::PI;
        let mut out: Vec<Point3> = rest
            .iter()
            .map(|&q| {
                let (x, y) = (q[0] as f64 - self.c[0], q[1] as f64 - self.c[1]);
                let mut ph = y.atan2(x);
                if ph < 0.0 {
                    ph += tau;
                }
                let rr = ((x.hypot(y) - self.r0) / (self.r1 - self.r0) * n as f64).clamp(0.0, n as f64);
                let k = (rr.floor() as u32).min(n - 1);
                let t = rr - k as f64;
                let jf = ph / tau * cs as f64;
                let j = (jf.floor() as u32) % cs;
                let s = jf - jf.floor();
                let c = [cpos[v(k, j)], cpos[v(k + 1, j)], cpos[v(k + 1, j + 1)], cpos[v(k, j + 1)]];
                let w = [(1.0 - t) * (1.0 - s), t * (1.0 - s), t * s, (1.0 - t) * s];
                std::array::from_fn(|a| (0..4).map(|i| w[i] * c[i][a] as f64).sum::<f64>() as f32)
            })
            .collect();
        let mut pushed = 0;
        for q in out.iter_mut() {
            if let Some((sd, sp)) = self.body.signed_distance(*q) {
                if sd < self.clearance {
                    *q = std::array::from_fn(|k| q[k] + sp.normal[k] * (self.clearance - sd));
                    pushed += 1;
                }
            }
        }
        (out, pushed)
    }
}

/// The plan's run (untimed callers): the proxy simulated `frames` frames
/// against `refs`; `each(frame, proxy positions)` after every frame.
fn plan_run(pl: &Plan, frames: usize, refs: &[&ClothCollider], mut each: impl FnMut(usize, &[Point3])) -> Result<(), String> {
    let mut sim = ClothSim::new(&pl.proxy, &[], &pl.opts).map_err(|e| e.to_string())?;
    for fr in 0..frames {
        sim.step_frame(refs).map_err(|e| e.to_string())?;
        each(fr, sim.positions());
    }
    Ok(())
}

pub fn prepare(op: &str, p: &Value, input: &Value) -> Option<Result<(String, Runner), String>> {
    if op != "cloth" {
        return None;
    }
    Some((|| {
        if let Some(pl) = plan_of(p, input)? {
            return plan_runner(p, pl);
        }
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
            blender_material(&p, &m, &mut opts);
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
                "stretch": opts.stretch,
                "shear": opts.shear,
                "friction": opts.friction,
                "damping": opts.damping,
                "self_collision": opts.self_collision,
                "self_radius": sim.self_collision_radius(),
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

/// The timed runner of a plan case: building the colliders and the proxy's
/// simulation, every proxy frame, and the follow at the end.
fn plan_runner(p: &Value, pl: Plan) -> Result<(String, Runner), String> {
    let cols = colliders(p)?;
    let frames = f(p, "frames", 48.0) as usize;
    let rest_eps = f(p, "rest_speed", 0.01);
    let impl_name = format!(
        "meshforge::ops::cloth::ClothSim drape plan (proxy {} vertices, {} substeps/frame, follow)",
        pl.proxy.vertex_slots(),
        pl.opts.substeps
    );
    let runner: Runner = Box::new(move |mut m: Mesh| {
        let opts = pl.opts.clone();
        let rest = m.positions().to_vec();
        let mut frame_ms = Vec::with_capacity(frames);
        let mut speeds = Vec::with_capacity(frames);
        let (mut setup_ms, mut follow_ms, mut pushed, mut relax_ms) = (0.0, 0.0, 0usize, 0.0);
        let pinned = vec![false; pl.proxy.vertex_slots()];
        let (t, r) = timed(|| -> Result<(ClothSim, Vec<ClothCollider>, Vec<Point3>), String> {
            let t0 = Instant::now();
            let cs: Vec<ClothCollider> = cols
                .iter()
                .map(|c| ClothCollider::new(c).ok_or("collider has no faces"))
                .collect::<Result<_, _>>()?;
            let mut sim = ClothSim::new(&pl.proxy, &[], &opts).map_err(|e| e.to_string())?;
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
            let tf = Instant::now();
            let (mut fine, n) = pl.follow(&rest, sim.positions());
            follow_ms = tf.elapsed().as_secs_f64() * 1000.0;
            pushed = n;
            if let Some(fo) = &pl.fine_opts {
                let tr = Instant::now();
                let mut start = m.clone();
                start.positions_mut().copy_from_slice(&fine);
                let mut fs = ClothSim::with_rest(&start, &ClothRest::from_positions(rest.clone()), &[], fo).map_err(|e| e.to_string())?;
                let fine_pinned = vec![false; rest.len()];
                let mut last = fine.clone();
                for _ in 0..pl.relax_frames {
                    let tf = Instant::now();
                    fs.step_frame(&refs).map_err(|e| e.to_string())?;
                    frame_ms.push(tf.elapsed().as_secs_f64() * 1000.0);
                    let cur = fs.positions();
                    speeds.push(rms_speed(&last, cur, &fine_pinned, fo.fps as f64));
                    last.copy_from_slice(cur);
                }
                fine.copy_from_slice(fs.positions());
                relax_ms = tr.elapsed().as_secs_f64() * 1000.0;
            }
            Ok((sim, cs, fine))
        });
        let (sim, cs, fine) = r?;
        m.positions_mut().copy_from_slice(&fine);
        let refs: Vec<&ClothCollider> = cs.iter().collect();
        let rep = sim.report(&refs);
        let rest_f = rest_frame(&speeds, rest_eps);
        let secs = frames as f64 / opts.fps as f64;
        let (ns, nb, na, nc) = sim.constraint_counts();
        let mut extra = json!({
            "frames": frames,
            "sim_seconds": secs,
            "ms_per_sim_s": t / secs,
            "setup_ms": setup_ms,
            "frame_ms": frame_ms,
            "rms_speed": speeds,
            "rest_frame": rest_f,
            "ms_to_rest": rest_f.map(|r| setup_ms + frame_ms[..r].iter().sum::<f64>()),
            "plan": {
                "proxy_vertices": pl.proxy.vertex_slots(),
                "clearance_m": pl.clearance,
                "follow_ms": follow_ms,
                "pushed_out": pushed,
                "note": "frame_ms, rms_speed, rest_frame, self_report (so p95_strain) and constraints are the proxy's; the result is the fine mesh placed on it",
            },
            "substeps": opts.substeps,
            "bend": opts.bend,
            "stretch": opts.stretch,
            "shear": opts.shear,
            "friction": opts.friction,
            "damping": opts.damping,
            "self_collision": opts.self_collision,
            "self_exclusion": "rest",
            "self_radius": sim.self_collision_radius(),
            "constraints": { "stretch_shear": ns, "bend": nb, "attach": na, "colours": nc },
            "self_report": {
                "max_strain": rep.max_strain,
                "p95_strain": rep.p95_strain,
                "penetrations": rep.penetrations,
                "max_penetration": rep.max_penetration,
                "pins_moved": rep.pins_moved,
            },
        });
        if pl.relax_frames > 0 {
            extra["plan"]["relax_frames"] = json!(pl.relax_frames);
            extra["plan"]["relax_ms"] = json!(relax_ms);
            extra["plan"]["note"] = json!("frame_ms and rms_speed: the proxy's frames, then the fine mesh's relax_frames; rest_frame over both; self_report (so p95_strain) and constraints are the proxy's; the result is the fine mesh placed on the proxy, then relaxed");
        }
        Ok((t, m, extra))
    });
    Ok((impl_name, runner))
}

/// With `quality.converged`, the same case at 4x our substeps (untimed):
/// bench-quality measures our timed result against it.
pub fn converged(case: &Value, input: &Mesh) -> Result<Option<Mesh>, String> {
    if case["quality"]["converged"].as_bool() != Some(true) {
        return Ok(None);
    }
    let p = &case["op_params"];
    if plan_of(p, &case["input"])?.is_some() {
        return Err("quality.converged: not supported with meshforge.plan".into());
    }
    let mut opts = options(p)?;
    blender_material(p, input, &mut opts);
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

/// Frames at the end of a run whose crossing pairs bench-quality averages
/// (`<case>.tail.f32`, both sides): one frame's count jumps by 2x from
/// frame to frame while folds slide.
pub const TAIL_FRAMES: usize = 24;

/// The positions of the timed run's last [`TAIL_FRAMES`] frames, from an
/// untimed re-run (the solver is deterministic, so it is the same run).
pub fn tail(case: &Value, input: &Mesh) -> Result<Vec<Vec<Point3>>, String> {
    let p = &case["op_params"];
    if let Some(pl) = plan_of(p, &case["input"])? {
        let meshes = colliders(p)?;
        let cs: Vec<ClothCollider> = meshes
            .iter()
            .map(|c| ClothCollider::new(c).ok_or("collider has no faces"))
            .collect::<Result<_, _>>()?;
        let refs: Vec<&ClothCollider> = cs.iter().collect();
        let frames = f(p, "frames", 48.0) as usize;
        let rest = input.positions().to_vec();
        let mut out = Vec::new();
        let mut last = Vec::new();
        let total = frames + pl.relax_frames;
        plan_run(&pl, frames, &refs, |fr, cpos| {
            if fr + TAIL_FRAMES >= total {
                out.push(pl.follow(&rest, cpos).0);
            }
            if fr + 1 == frames {
                last = cpos.to_vec();
            }
        })?;
        if let Some(fo) = &pl.fine_opts {
            let mut start = input.clone();
            start.positions_mut().copy_from_slice(&pl.follow(&rest, &last).0);
            let mut fs = ClothSim::with_rest(&start, &ClothRest::from_positions(rest.clone()), &[], fo).map_err(|e| e.to_string())?;
            for fr in 0..pl.relax_frames {
                fs.step_frame(&refs).map_err(|e| e.to_string())?;
                if frames + fr + TAIL_FRAMES >= total {
                    out.push(fs.positions().to_vec());
                }
            }
        }
        return Ok(out);
    }
    let mut opts = options(p)?;
    blender_material(p, input, &mut opts);
    let pins = pins(p, input.positions())?;
    let meshes = colliders(p)?;
    let cs: Vec<ClothCollider> = meshes
        .iter()
        .map(|c| ClothCollider::new(c).ok_or("collider has no faces"))
        .collect::<Result<_, _>>()?;
    let refs: Vec<&ClothCollider> = cs.iter().collect();
    let mut sim = ClothSim::new(input, &pins, &opts).map_err(|e| e.to_string())?;
    let frames = f(p, "frames", 48.0) as usize;
    let mut out = Vec::new();
    for fr in 0..frames {
        sim.step_frame(&refs).map_err(|e| e.to_string())?;
        if fr + TAIL_FRAMES >= frames {
            out.push(sim.positions().to_vec());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tail re-run is the timed run: its last frame is the timed
    /// result (a small drape, 30 frames).
    #[test]
    fn tail_matches_the_run() {
        // A 6 x 6-quad sheet hung from two corners, 30 frames.
        let mut pos = Vec::new();
        for j in 0..7 {
            for i in 0..7 {
                pos.push([i as f32 * 0.05, j as f32 * 0.05, 1.0]);
            }
        }
        let mut faces = Vec::new();
        for j in 0..6u32 {
            for i in 0..6u32 {
                let a = j * 7 + i;
                faces.push([a, a + 1, a + 8, a + 7]);
            }
        }
        let m = Mesh::from_polygons(&pos, &faces).unwrap();
        let case = json!({"op_params": {"frames": 30, "pins": [0, 6]}});
        let t = tail(&case, &m).unwrap();
        assert_eq!(t.len(), TAIL_FRAMES);
        let p = &case["op_params"];
        let mut opts = options(p).unwrap();
        blender_material(p, &m, &mut opts);
        let mut sim = ClothSim::new(&m, &[0, 6], &opts).unwrap();
        sim.run(30, false, &[]).unwrap();
        assert_eq!(t.last().unwrap(), &sim.positions().to_vec());
        assert_ne!(t[0], t[TAIL_FRAMES - 1], "the frames move");
    }

    /// The plan's follow on an undisturbed proxy puts the fine annulus
    /// back on its rest positions (nothing near a body to push out of), and
    /// a case without a plan has none; a plan on a non-annulus input is
    /// refused.
    #[test]
    fn plan_follow_is_the_identity_on_the_rest_proxy() {
        let input = json!({"generator": "annulus", "params": {"rings": 8, "segments": 40, "r_in": 0.1, "r_out": 0.5, "center": [0.0, 0.0, 1.0]}});
        let far_box = json!({"generator": "box", "params": {"size": [0.1, 0.1, 0.1], "center": [5.0, 5.0, 5.0]}});
        let p = json!({"colliders": [far_box], "meshforge": {"plan": {"proxy": {"rings": 4, "segments": 20}}}});
        let pl = plan_of(&p, &input).unwrap().unwrap();
        assert_eq!(pl.proxy.vertex_slots(), 5 * 20);
        assert_eq!(pl.opts.substeps, 64);
        let fine = crate::drape::gen("annulus", &input["params"]).unwrap().unwrap().mesh().unwrap();
        let (out, pushed) = pl.follow(fine.positions(), pl.proxy.positions());
        assert_eq!(pushed, 0);
        for (a, b) in out.iter().zip(fine.positions()) {
            // Bilinear in a polar cell: the radius is exact, the angle
            // is a chord (within (1 - cos(pi / 20)) of the radius).
            let d = (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt();
            assert!(d < 0.5 * (1.0 - (std::f32::consts::PI / 20.0).cos()) + 1e-5, "{a:?} {b:?}");
        }
        assert!(plan_of(&json!({"colliders": []}), &input).unwrap().is_none());
        let grid = json!({"generator": "grid", "params": {"n": 4}});
        assert!(plan_of(&p, &grid).is_err());
    }

    /// `relax_frames` 0 is the row without it, bit for bit (mesh and
    /// extra); more frames change the result, stay finite, append their
    /// speeds, and the tail re-run still ends on the timed result.
    #[test]
    fn plan_relax_zero_is_the_plain_row_and_tail_matches() {
        let input = json!({"generator": "annulus", "params": {"rings": 4, "segments": 24, "r_in": 0.1, "r_out": 0.3, "center": [0.0, 0.0, 1.0]}});
        let far_box = json!({"generator": "box", "params": {"size": [0.2, 0.2, 0.2], "center": [0.0, 0.0, 0.5]}});
        let case = |relax: Option<u64>| {
            let mut plan = json!({"proxy": {"rings": 2, "segments": 12}, "substeps": 8});
            if let Some(n) = relax {
                plan["relax_frames"] = json!(n);
            }
            json!({"input": input, "op_params": {"frames": 3, "colliders": [far_box], "gravity": [0.0, 0.0, -9.81], "meshforge": {"plan": plan}}})
        };
        let fine = crate::drape::gen("annulus", &input["params"]).unwrap().unwrap().mesh().unwrap();
        let run = |c: &Value| {
            let (_, runner) = prepare("cloth", &c["op_params"], &c["input"]).unwrap().unwrap();
            let (_, m, extra) = runner(fine.clone()).unwrap();
            (m.positions().to_vec(), extra)
        };
        let (plain, ep) = run(&case(None));
        let (zero, ez) = run(&case(Some(0)));
        assert_eq!(plain, zero);
        let strip = |mut e: Value| {
            for k in ["setup_ms", "frame_ms", "ms_per_sim_s", "ms_to_rest"] {
                e[k] = Value::Null;
            }
            e["plan"]["follow_ms"] = Value::Null;
            e
        };
        let (ep, ez) = (strip(ep), strip(ez));
        assert_eq!(ep, ez);
        assert!(ep["plan"].get("relax_frames").is_none());
        let c2 = case(Some(2));
        let (relaxed, e2) = run(&c2);
        assert_ne!(relaxed, plain);
        assert!(relaxed.iter().all(|q| q.iter().all(|x| x.is_finite())));
        assert_eq!(e2["rms_speed"].as_array().unwrap().len(), 5);
        assert_eq!(e2["plan"]["relax_frames"], 2);
        let t = tail(&c2, &fine).unwrap();
        assert_eq!(t.len(), 5);
        assert_eq!(t.last().unwrap(), &relaxed);
        assert_eq!(tail(&case(None), &fine).unwrap().last().unwrap(), &plain);
        // Out of range is refused.
        assert!(plan_of(&case(Some(241))["op_params"], &input).is_err());
    }

    fn quad() -> Mesh {
        let p = [[0.0, 0.0, 0.0], [0.01, 0.0, 0.0], [0.01, 0.01, 0.0], [0.0, 0.01, 0.0]];
        Mesh::from_polygons(&p, &[[0u32, 1, 2, 3]]).unwrap()
    }

    /// The rows' Blender default cloth (air damping 1, vertex mass 0.3 kg)
    /// becomes our `damping` 0.239 / 0.3; a case's own `meshforge.damping`
    /// wins.
    #[test]
    fn blender_material_sets_calibrated_damping_unless_overridden() {
        let m = quad();
        let p = json!({"blender": {"vertex_mass": 0.3}});
        let mut o = options(&p).unwrap();
        blender_material(&p, &m, &mut o);
        assert!((o.damping - 0.797).abs() < 1e-3, "damping {}", o.damping);
        assert!((o.friction - 0.026).abs() < 1e-6, "friction {}", o.friction);

        let p = json!({"blender": {"vertex_mass": 0.3}, "meshforge": {"damping": 2.5}});
        let mut o = options(&p).unwrap();
        blender_material(&p, &m, &mut o);
        assert_eq!(o.damping, 2.5);

        // No Blender vertex mass: nothing is calibrated, our default stays.
        let p = json!({});
        let mut o = options(&p).unwrap();
        blender_material(&p, &m, &mut o);
        assert_eq!(o.damping, ClothOptions::default().damping);
    }
}

#[cfg(test)]
mod bend_tests {
    use super::*;

    #[test]
    fn bend_correction_hits_the_measured_points_and_clamps() {
        for (h, f) in BEND_CORRECTION {
            assert!((bend_correction(h) - f).abs() < 1e-9);
        }
        assert_eq!(bend_correction(0.001), BEND_CORRECTION[0].1);
        assert_eq!(bend_correction(0.05), BEND_CORRECTION[2].1);
        let mid = bend_correction(0.005);
        assert!(mid < 10.4 && mid > 2.73, "{mid}");
    }
}
