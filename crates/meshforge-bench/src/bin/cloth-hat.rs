//! Stiff cloth: a modelled felt hat (crown + flat brim, ~5.3k vertices,
//! ~5 mm edges) dropped onto a head form (a sphere, radius 0.10 m), to see
//! how well a shape-holding fabric keeps its modelled shape; and a sweep
//! over stiffness settings of the hat or the caps (six- and five-panel,
//! `crates/meshforge/examples/support/cap_scene.rs`).
//!
//! ```sh
//! cloth-hat run <out> [--bend B] [--substeps S] [--frames N] [--moving]
//!                     [--density D] [--stretch Y] [--shear S] [--damping C]
//!                     [--preset NAME] [--iters N] [--stretch-iters N]
//!                     [--shape S] [--shape-radius R] [--shape-levels L]
//!                     [--cheb RHO] [--links K]
//! cloth-hat sweep [--scene hat|cap6|cap5] [--structured] [--frames N] [--threads T]
//!                 key=v1,v2,...  key=lo..hi:n  ...
//! blender -b --python bench-blender/cloth_hat.py -- <out-of-ours> <out> <bending> <quality> ...
//! python3 bench-blender/cloth_hat_measure.py <dir>...   # brim droop, shape error
//! ```
//!
//! `run` writes `<out>/scene.json` (hat, rings, collider, motion, options),
//! `<out>/frames.bin` (frames 0..=N, every vertex, f32 LE) and
//! `<out>/result.json` (wall time of the frames, peak RSS, shape measures).
//!
//! `sweep` runs every combination of the given values (`lo..hi:n`: `n`
//! values, log-spaced) headless on `--threads` threads (default 1) and
//! prints one table row per setting: ripples (smooth residual max, mm, and
//! curvature sign changes; `meshforge::ops::cloth::shape_metrics`), droop,
//! strain and ms per frame. Keys: bend, stretch, shear, density, damping,
//! substeps, iters, stretch_iters, shape, shape_front, shape_back,
//! shape_radius, shape_levels, front_bend, front_stretch.
//!
//! Scene (Z up): the hat's band (radius 0.094) starts 3 cm above where it
//! rests on the sphere. `--moving`: still for 48 frames, then the head turns
//! about Z by up to ±46° and sways ±4 cm along X over 72 frames (one full
//! cycle), then is still again for 24 frames.

use meshforge::math::Point3;
use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim};
use meshforge::Mesh;
use serde_json::json;
use std::f32::consts::PI;
use std::path::Path;
use std::time::Instant;

#[path = "../../../meshforge/examples/support/hat_scene.rs"]
mod hat_scene;
use hat_scene::*;
#[path = "../../../meshforge/examples/support/cap_scene.rs"]
mod cap_scene;

/// Head form: a sphere (Z up) at the origin.
fn head() -> Mesh {
    let mut m = Mesh::uv_sphere(HEAD_R, 64, 32);
    for p in m.positions_mut() {
        *p = [p[0], -p[2], p[1]];
    }
    m
}

fn rz(p: Point3, m: &[f32; 4]) -> Point3 {
    let (s, c) = (m[0].sin(), m[0].cos());
    [c * p[0] - s * p[1] + m[1], s * p[0] + c * p[1] + m[2], p[2] + m[3]]
}

/// Per frame 0..=frames: angle about Z and translation of the head.
fn motion(frames: usize, moving: bool) -> Vec<[f32; 4]> {
    (0..=frames)
        .map(|f| {
            if !moving || !(48..=120).contains(&f) {
                return [0.0; 4];
            }
            let t = (f - 48) as f32 / 72.0;
            let s = (2.0 * PI * t).sin();
            [0.8 * s, 0.04 * s, 0.0, 0.0]
        })
        .collect()
}

fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|x| x.parse().ok()))
        })
        .unwrap_or(0)
}

fn faces_of(m: &Mesh) -> Vec<Vec<u32>> {
    m.faces().map(|fc| m.face_vertices(fc).map(|v| v.index() as u32).collect()).collect()
}

/// The hat's default felt (the original bench settings).
fn hat_options() -> ClothOptions {
    let mut o = ClothOptions::default();
    o.gravity = [0.0, 0.0, -9.81];
    o.density = 0.5;
    o.stretch = 20000.0;
    o.shear = 5000.0;
    o.bend = 1e-3;
    o
}

struct HatRun {
    frames: Vec<Vec<Point3>>,
    frame_ms: Vec<f64>,
    setup_ms: f64,
    sim_bytes: usize,
    clusters: usize,
    max_strain: f32,
    p95_strain: f32,
    penetrations: usize,
    max_penetration: f32,
    rest_frame: Option<u32>,
    rms_speed: f32,
    failed: Option<String>,
    hat: Hat,
    mesh: Mesh,
    body: Mesh,
    motion: Vec<[f32; 4]>,
}

/// Drops the hat (band `drop` above its resting height) and runs `frames`.
/// `bind`: the band is pinned and bound to the head (`bind_pins`, as an
/// app keeps a hat on), and starts at rest (no drop).
fn run_hat(o: &ClothOptions, shape: f32, frames: usize, moving: bool, drop: f32, bind: bool) -> HatRun {
    let drop = if bind { 0.0 } else { drop };
    let mut o = o.clone();
    // The band rests where the sphere's radius plus the contact distance
    // reaches the band's radius.
    let rest_z = ((HEAD_R * HEAD_R) - (BAND_R - o.thickness).powi(2)).sqrt();
    let h = hat(rest_z + drop);
    let cloth = Mesh::from_polygons(&h.v, &h.f).expect("hat mesh");
    if shape > 0.0 {
        o.shape_stiffness = vec![shape; cloth.vertex_slots()];
    }
    let body = head();
    let mot = motion(frames, moving);
    let t0 = Instant::now();
    let pins: Vec<u32> = if bind { h.band.clone() } else { Vec::new() };
    let mut sim = ClothSim::new(&cloth, &pins, &o).expect("cloth");
    let moving = moving || bind;
    let mut col = vec![if moving { ClothCollider::new_moving(&body) } else { ClothCollider::new(&body) }.unwrap()];
    if bind {
        sim.bind_pins(&col[0], 0, &pins).expect("bind band");
    }
    let setup_ms = t0.elapsed().as_secs_f64() * 1e3;
    let mut out = vec![sim.positions().to_vec()];
    let mut frame_ms = Vec::with_capacity(frames);
    let mut failed = None;
    for (f, m) in mot.iter().enumerate().take(frames + 1).skip(1) {
        let t = Instant::now();
        let r = if moving {
            let p: Vec<Point3> = body.positions().iter().map(|&p| rz(p, m)).collect();
            sim.step_frame_moving(&mut col, &[Some(&p)])
        } else {
            let refs: Vec<&ClothCollider> = col.iter().collect();
            sim.step_frame(&refs)
        };
        frame_ms.push(t.elapsed().as_secs_f64() * 1e3);
        if let Err(e) = r {
            failed = Some(format!("frame {f}: {e}"));
            break;
        }
        out.push(sim.positions().to_vec());
    }
    let refs: Vec<&ClothCollider> = col.iter().collect();
    let rep = sim.report(&refs);
    HatRun {
        frames: out,
        frame_ms,
        setup_ms,
        sim_bytes: sim.memory_bytes(),
        clusters: sim.shape_clusters().0,
        max_strain: rep.max_strain,
        p95_strain: rep.p95_strain,
        penetrations: rep.penetrations,
        max_penetration: rep.max_penetration,
        rest_frame: rep.rest_frame,
        rms_speed: rep.rms_speed,
        failed,
        hat: h,
        mesh: cloth,
        body,
        motion: mot,
    }
}

/// Applies `key = value` to a hat or cap setup; false if the key is unknown.
fn set(o: &mut ClothOptions, cap: Option<&mut cap_scene::CapRun>, shape: &mut f32, key: &str, v: f32) -> bool {
    match key {
        "bend" => o.bend = v,
        "stretch" => o.stretch = v,
        "shear" => o.shear = v,
        "density" => o.density = v,
        "damping" => o.damping = v,
        "substeps" => o.substeps = v as u32,
        "iters" => o.solver_iterations = v as u32,
        "stretch_iters" => o.stretch_iterations = v as u32,
        "shape_radius" => o.shape_radius = v,
        "shape_levels" => o.shape_levels = v as u32,
        "cheb" => o.chebyshev_rho = v,
        "links" => o.bend_links = v,
        "shape" => {
            *shape = v;
            if let Some(c) = cap {
                c.shape_front = v;
                c.shape_back = v;
            }
        }
        _ => match (key, cap) {
            ("shape_front", Some(c)) => c.shape_front = v,
            ("shape_back", Some(c)) => c.shape_back = v,
            ("front_bend", Some(c)) => c.front_bend = v,
            ("front_stretch", Some(c)) => c.front_stretch = v,
            _ => return false,
        },
    }
    true
}

/// `lo..hi:n` (log-spaced) or `a,b,c`.
fn values(s: &str) -> Vec<f32> {
    if let Some((range, n)) = s.split_once(':') {
        if let Some((lo, hi)) = range.split_once("..") {
            let (lo, hi, n): (f32, f32, usize) = (lo.parse().unwrap(), hi.parse().unwrap(), n.parse().unwrap());
            if n <= 1 {
                return vec![lo];
            }
            return (0..n).map(|k| lo * (hi / lo).powf(k as f32 / (n - 1) as f32)).collect();
        }
    }
    s.split(',').map(|x| x.parse().unwrap()).collect()
}

fn sweep(a: &[String]) {
    let (mut scene, mut structured, mut frames, mut threads) = ("hat".to_string(), false, 0usize, 1usize);
    let mut grid: Vec<(String, Vec<f32>)> = Vec::new();
    let mut k = 2;
    while k < a.len() {
        match a[k].as_str() {
            "--scene" => {
                scene = a[k + 1].clone();
                k += 1;
            }
            "--structured" => structured = true,
            "--frames" => {
                frames = a[k + 1].parse().unwrap();
                k += 1;
            }
            "--threads" => {
                threads = a[k + 1].parse().unwrap();
                k += 1;
            }
            kv => {
                let (key, v) = kv.split_once('=').unwrap_or_else(|| panic!("expected key=values, got {kv}"));
                grid.push((key.to_string(), values(v)));
            }
        }
        k += 1;
    }
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
    let total: usize = grid.iter().map(|g| g.1.len()).product();
    let keys: Vec<&str> = grid.iter().map(|g| g.0.as_str()).collect();
    println!(
        "# scene {scene}{}, {} settings, {threads} thread(s); ripple = smooth residual max (mm) / curvature sign changes (back panels for caps; brim / crown for the hat)",
        if structured { " structured" } else { "" },
        total
    );
    println!("| {} | ripple mm | sign changes | droop mm | max strain % | ms/frame |", keys.join(" | "));
    println!("|{}", "---|".repeat(keys.len() + 5));
    for idx in 0..total {
        let mut rem = idx;
        let mut setting = Vec::new();
        for (key, vs) in &grid {
            setting.push((key.as_str(), vs[rem % vs.len()]));
            rem /= vs.len();
        }
        let label: Vec<String> = setting.iter().map(|(_, v)| format!("{v:.3e}")).collect();
        let row = pool.install(|| {
            if scene == "hat" {
                let mut o = hat_options();
                let mut shape = 0.0;
                let mut bind = false;
                for &(key, v) in &setting {
                    if key == "bind" {
                        bind = v != 0.0;
                        continue;
                    }
                    assert!(set(&mut o, None, &mut shape, key, v), "unknown key {key}");
                }
                // An invalid combination (chebyshev_rho with fewer than 3
                // iterations, say) is a FAILED row, not a panic.
                if let Err(e) = o.validate() {
                    return format!("- | - | - | - | -  FAILED {e}");
                }
                let r = run_hat(&o, shape, if frames == 0 { 72 } else { frames }, false, 0.03, bind);
                let s = hat_shape(&r.hat, &r.mesh, &r.frames[0], r.frames.last().unwrap());
                format!(
                    "{:.2} / {:.2} | {} / {} | {:.1} | {:.1} | {:.2}{}",
                    s.brim_res_max,
                    s.crown_res_max,
                    s.brim_changes,
                    s.crown_changes,
                    s.droop_mean,
                    r.max_strain * 100.0,
                    r.frame_ms.iter().sum::<f64>() / r.frame_ms.len().max(1) as f64,
                    r.failed.map(|e| format!(" FAILED {e}")).unwrap_or_default()
                )
            } else {
                let mut c = cap_scene::CapRun {
                    panels: if scene == "cap5" { cap_scene::Panels::Five } else { cap_scene::Panels::Six },
                    res: 18,
                    frames: if frames == 0 { 72 } else { frames },
                    structured,
                    ..Default::default()
                };
                let mut o = c.opts.clone();
                let mut shape = 0.0;
                for &(key, v) in &setting {
                    assert!(set(&mut o, Some(&mut c), &mut shape, key, v), "unknown key {key}");
                }
                if let Err(e) = o.validate() {
                    return format!("- | - | - | - | -  FAILED {e}");
                }
                c.opts = o;
                let r = cap_scene::run_cap(&c);
                let s = cap_scene::cap_shape(&r);
                format!(
                    "{:.2} | {} | {:.1} | {:.1} | {:.2}{}",
                    s.back_res_max,
                    s.back_changes,
                    s.front_droop_max,
                    r.max_strain * 100.0,
                    r.frame_ms.iter().sum::<f64>() / r.frame_ms.len().max(1) as f64,
                    r.failed.map(|e| format!(" FAILED {e}")).unwrap_or_default()
                )
            }
        });
        println!("| {} | {row} |", label.join(" | "));
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() >= 2 && a[1] == "sweep" {
        sweep(&a);
        return;
    }
    if a.len() < 3 || a[1] != "run" {
        eprintln!("usage: cloth-hat run <out> [--bend B] [--substeps S] [--frames N] [--moving] [--density D] [--stretch Y] [--shear S] [--damping C] [--preset NAME] [--iters N] [--stretch-iters N] [--shape S] [--shape-radius R] [--shape-levels L] [--cheb RHO] [--links K] [--bind-band]\n       cloth-hat sweep [--scene hat|cap6|cap5] [--structured] [--frames N] [--threads T] key=v1,v2 key=lo..hi:n ...");
        std::process::exit(2);
    }
    let out = Path::new(&a[2]);
    let mut o = hat_options();
    let (mut frames, mut moving, mut drop, mut shape, mut bind) = (72usize, false, 0.03f32, 0.0f32, false);
    let mut k = 3;
    while k < a.len() {
        let val = || a[k + 1].parse::<f32>().unwrap();
        match a[k].as_str() {
            "--moving" => {
                moving = true;
                k += 1;
                continue;
            }
            "--bind-band" => {
                bind = true;
                k += 1;
                continue;
            }
            "--preset" => meshforge::ops::cloth::fabric_preset(&a[k + 1]).expect("preset").apply(&mut o),
            "--bend" => o.bend = val(),
            "--substeps" => o.substeps = val() as u32,
            "--frames" => frames = val() as usize,
            "--density" => o.density = val(),
            "--stretch" => o.stretch = val(),
            "--shear" => o.shear = val(),
            "--damping" => o.damping = val(),
            "--drop" => drop = val(),
            "--iters" => o.solver_iterations = val() as u32,
            "--stretch-iters" => o.stretch_iterations = val() as u32,
            "--shape" => shape = val(),
            "--shape-radius" => o.shape_radius = val(),
            "--shape-levels" => o.shape_levels = val() as u32,
            "--cheb" => o.chebyshev_rho = val(),
            "--links" => o.bend_links = val(),
            "--gravity" => o.gravity = [0.0, 0.0, -val()],
            x => panic!("unknown option {x}"),
        }
        k += 2;
    }
    if let Err(e) = o.validate() {
        eprintln!("cloth-hat: {e}");
        std::process::exit(2);
    }
    let r = run_hat(&o, shape, frames, moving, drop, bind);
    let s = hat_shape(&r.hat, &r.mesh, &r.frames[0], r.frames.last().unwrap());
    let total: f64 = r.frame_ms.iter().sum();
    std::fs::create_dir_all(out).unwrap();
    let h = &r.hat;
    let scene = json!({
        "name": "hat",
        "frames": frames,
        "fps": o.fps,
        "gravity": o.gravity,
        "thickness": o.thickness,
        "density": o.density,
        "cloth": {"verts": h.v, "faces": h.f},
        "brim_edge": h.brim_edge, "band": h.band, "top": h.top,
        "collider": {"verts": r.body.positions(), "faces": faces_of(&r.body)},
        "motion": r.motion,
        "pins": if bind { h.band.clone() } else { Vec::new() },
        "pin_to_collider": bind,
    });
    std::fs::write(out.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    let mut bin: Vec<u8> = Vec::with_capacity(r.frames.len() * h.v.len() * 12);
    for fr in &r.frames {
        for q in fr {
            for c in q {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    std::fs::write(out.join("frames.bin"), bin).unwrap();
    let res = json!({
        "stretch_iterations": o.stretch_iterations,
        "solver_iterations": o.solver_iterations,
        "shape_stiffness": shape, "shape_radius": o.shape_radius, "shape_levels": o.shape_levels, "clusters": r.clusters,
        "chebyshev_rho": o.chebyshev_rho, "bend_links": o.bend_links,
        "impl": format!("meshforge ClothSim ({} substeps, bend {:.3e} N·m, stretch {}, shear {}, density {}, damping {}){}",
            o.substeps, o.bend, o.stretch, o.shear, o.density, o.damping, if moving { ", step_frame_moving" } else { "" }),
        "verts": h.v.len(),
        "bend": o.bend, "substeps": o.substeps,
        "setup_ms": r.setup_ms, "frames_ms": total, "frame_ms": r.frame_ms,
        "threads": rayon::current_num_threads(),
        "peak_rss_kb": peak_rss_kb(),
        "sim_bytes": r.sim_bytes,
        "rest_frame": r.rest_frame, "rms_speed": r.rms_speed, "max_strain": r.max_strain,
        "p95_strain": r.p95_strain, "penetrations": r.penetrations, "max_penetration": r.max_penetration,
        "droop_mm_mean": s.droop_mean, "droop_mm_max": s.droop_max, "band_stretch": s.band_stretch,
        "brim_res_max_mm": s.brim_res_max, "brim_changes": s.brim_changes,
        "crown_res_max_mm": s.crown_res_max, "crown_changes": s.crown_changes,
        "failed": r.failed,
    });
    std::fs::write(out.join("result.json"), serde_json::to_vec_pretty(&res).unwrap()).unwrap();
    println!(
        "hat bend {:.2e} substeps {} iters {}x{} shape {:.0e}: {:.0} ms ({} frames, {:.2} ms/frame), rest {:?}, strain p95 {:.3}% max {:.3}%, droop {:.1} mm (max {:.1}), band +{:.1}%, ripples brim {:.2} mm / {} crown {:.2} mm / {}, rss {} kB{}",
        o.bend, o.substeps, o.solver_iterations, o.stretch_iterations, shape, total, frames, total / frames as f64, r.rest_frame, r.p95_strain * 100.0, r.max_strain * 100.0,
        s.droop_mean, s.droop_max, s.band_stretch * 100.0, s.brim_res_max, s.brim_changes, s.crown_res_max, s.crown_changes, peak_rss_kb(),
        r.failed.map(|e| format!(", FAILED {e}")).unwrap_or_default()
    );
}
