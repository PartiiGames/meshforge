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
                    if let Some(every) = std::env::var("MF_SELFX_EVERY").ok().and_then(|v| v.parse::<usize>().ok()) {
                        let fr = frame_ms.len();
                        let rss_kib: u64 = std::fs::read_to_string("/proc/self/status")
                            .ok()
                            .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()))
                            .unwrap_or(0);
                        let dbg: Option<(u32, u32, u32, u32, usize)> = None;
                        let ms = frame_ms.iter().sum::<f64>();
                        let prof = (0.0f64, 0u64);
                        if fr % every == 0 || fr == frames || fr + 24 > frames {
                            let mut mm = m.clone();
                            mm.positions_mut().copy_from_slice(cur);
                            let si = meshforge::ops::self_intersections(&mm, usize::MAX);
                            let tag = if fr + 24 > frames { "SELFXT" } else { "SELFX" };
                            eprintln!("{tag} frame {fr} selfx {} (builds, contacts, pierced, crossed, cands) {:?} rss {} MiB ms {:.0} analyze_ms {:.0} walked {}", si.count, dbg, rss_kib / 1024, ms, prof.0, prof.1);
                        } else {
                            eprintln!("STAT frame {fr} {:?} rss {} MiB ms {:.0} analyze_ms {:.0} walked {}", dbg, rss_kib / 1024, ms, prof.0, prof.1);
                        }
                        if let Some((_, c, _, _, l)) = dbg {
                            if c > 5_000_000 || l > 200_000_000 || rss_kib > 6 << 20 {
                                return Err(format!("ABORT frame {fr}: contacts {c}, candidates {l}, rss {} MiB", rss_kib / 1024));
                            }
                        }
                    }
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

/// With `quality.converged`, the same case at 4x our substeps (untimed):
/// bench-quality measures our timed result against it.
pub fn converged(case: &Value, input: &Mesh) -> Result<Option<Mesh>, String> {
    if case["quality"]["converged"].as_bool() != Some(true) {
        return Ok(None);
    }
    let p = &case["op_params"];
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
