//! GPU cloth spike (docs/gpu-cloth.md): the cap scene (`gpu_scene.rs`) on
//! the CPU and on the GPU.
//!
//! ```sh
//! gpu-cloth compare [--n 45] [--frames 60] [--mode one|phase]   # accuracy, any adapter
//! gpu-cloth time [--sizes 45,71,100,200] [--frames 20] [--warm 3] [--rounds 3] [--threads 1,4]
//!                [--modes one,phase] [--budget-s 840] [--one-max 12000] [--gpu-note TEXT] [--ignore-load]
//! gpu-cloth probe                                                # the adapter and auto's choice
//! ```
//!
//! `time` refuses to run on a software adapter (unless --allow-software), and
//! aborts if the 1-minute load average is above 1 at its start (unless
//! --ignore-load); it logs the load at the start, per run and at the end.

#[path = "../gpu_scene.rs"]
mod gpu_scene;

use gpu_scene::*;
use meshforge::gpu::{block_on, decide, shared_device, Backend, GpuDevice};
use meshforge::math::{length, sub, Point3};
use meshforge::ops::cloth::gpu::{GpuCloth, GpuMode};
use meshforge::ops::cloth::{ClothCollider, ClothSim};
use meshforge::ops::self_intersections;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;

fn arg(args: &[String], k: &str, d: &str) -> String {
    args.iter()
        .position(|a| a == k)
        .and_then(|i| args.get(i + 1).cloned())
        .unwrap_or_else(|| d.to_string())
}

fn load_avg() -> f64 {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|s| s.split_whitespace().next().and_then(|x| x.parse().ok()))
            .unwrap_or(f64::NAN)
    }
    #[cfg(not(target_os = "linux"))]
    {
        // macOS: "{ 0.52 0.61 0.70 }"
        std::process::Command::new("sysctl")
            .args(["-n", "vm.loadavg"])
            .output()
            .ok()
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .find_map(|t| t.parse::<f64>().ok())
            })
            .unwrap_or(f64::NAN)
    }
}

fn mode_of(s: &str) -> Option<GpuMode> {
    match s {
        "one" => Some(GpuMode::OneGroup),
        "phase" => Some(GpuMode::PerPhase),
        _ => None,
    }
}

struct Run {
    x: Vec<Point3>,
    sim: ClothSim,
    cols: Vec<ClothCollider>,
    ms: Vec<f64>,
}

fn run_cpu(s: &CapScene, frames: u32, jitter: f32) -> Run {
    run_cpu_iters(s, frames, jitter, options().stretch_iterations)
}

fn run_cpu_iters(s: &CapScene, frames: u32, jitter: f32, iters: u32) -> Run {
    let mut opts = options();
    opts.stretch_iterations = iters;
    let mut cols = colliders(s);
    let mut sc = CapScene { cloth: s.cloth.clone(), pins: s.pins.clone(), head: s.head.clone(), bill: s.bill.clone() };
    if jitter > 0.0 {
        // A tiny deterministic nudge of the free vertices: how far the
        // CPU's own result moves for a change far below any tolerance.
        let pins = sc.pins.clone();
        for (i, p) in sc.cloth.positions_mut().iter_mut().enumerate() {
            if pins.binary_search(&(i as u32)).is_err() {
                p[1] += jitter * (((i * 7919) % 13) as f32 / 13.0 - 0.5);
            }
        }
    }
    let mut sim = sim(&sc, &cols, &opts);
    let mut ms = Vec::new();
    for f in 1..=frames {
        let poses = poses(s, &cols, f);
        let refs: Vec<Option<&[Point3]>> = poses.iter().map(|p| Some(p.as_slice())).collect();
        let t = Instant::now();
        sim.step_frame_moving(&mut cols, &refs).expect("cpu frame");
        ms.push(t.elapsed().as_secs_f64() * 1e3);
        if std::env::var("GPU_VERBOSE").is_ok() && jitter == 0.0 {
            eprintln!("cpu frame {f}: {:.2} ms", ms[ms.len() - 1]);
        }
    }
    Run { x: sim.positions().to_vec(), sim, cols, ms }
}

fn run_gpu(dev: &Arc<GpuDevice>, s: &CapScene, frames: u32, mode: Option<GpuMode>) -> (Run, GpuMode, (usize, usize), (usize, usize, usize)) {
    let opts = options();
    let mut cols = colliders(s);
    let cpu = sim(s, &cols, &opts);
    let refs: Vec<&ClothCollider> = cols.iter().collect();
    let mut g = block_on(GpuCloth::new(dev.clone(), &cpu, &refs, mode)).expect("gpu cloth");
    // GPU_ITERS: stretch iterations on the GPU (default 1.5x the CPU's).
    if let Some(k) = std::env::var("GPU_ITERS").ok().and_then(|v| v.parse().ok()) {
        g.set_stretch_iterations(k);
    }
    let mut ms = Vec::new();
    for f in 1..=frames {
        let poses = poses(s, &cols, f);
        let refs: Vec<Option<&[Point3]>> = poses.iter().map(|p| Some(p.as_slice())).collect();
        let t = Instant::now();
        block_on(g.step_frame_moving(&mut cols, &refs)).expect("gpu frame");
        ms.push(t.elapsed().as_secs_f64() * 1e3);
        if std::env::var("GPU_VERBOSE").is_ok() {
            let x = g.sim().positions();
            let mx = x.iter().flatten().fold(0.0f32, |a, b| a.max(b.abs()));
            let refs: Vec<&ClothCollider> = cols.iter().collect();
            let r = g.sim().report(&refs);
            eprintln!("gpu frame {f}: {:.1} ms max|x| {mx:.3} rms {:.3} max speed {:.3} pen {} strain {:.4}", ms[ms.len() - 1], r.rms_speed, r.max_speed, r.penetrations, r.max_strain);
        }
    }
    let (m, tr, c) = (g.mode(), g.last_transfer(), g.colours());
    let sim = g.into_sim().expect("no pending frame");
    (Run { x: sim.positions().to_vec(), sim, cols, ms }, m, tr, c)
}

fn metrics(s: &CapScene, r: &Run, reference: Option<&Run>) -> Value {
    let refs: Vec<&ClothCollider> = r.cols.iter().collect();
    let rep = r.sim.report(&refs);
    let crossings = self_intersections(&cloth_at(s, &r.x), usize::MAX).count;
    let mut v = json!({
        "p95_strain": rep.p95_strain,
        "max_strain": rep.max_strain,
        "penetrations": rep.penetrations,
        "max_penetration_mm": rep.max_penetration * 1e3,
        "crossings": crossings,
        "pin_drift_mm": r.sim.pin_drift(&refs) * 1e3,
        "rms_speed": rep.rms_speed,
    });
    // Cloth vertices touching each collider (within 2x thickness) and the
    // cloth's centroid: where the drape settled.
    let th = options().thickness;
    let touching: Vec<usize> = r
        .cols
        .iter()
        .map(|c| r.x.iter().filter(|p| c.query(**p, 2.0 * th).is_some()).count())
        .collect();
    let n = r.x.len() as f32;
    let centroid: Vec<f32> = (0..3).map(|k| r.x.iter().map(|p| p[k]).sum::<f32>() / n).collect();
    v["touching"] = json!(touching);
    v["centroid"] = json!(centroid);
    if let Some(b) = reference {
        let d: Vec<f32> = r.x.iter().zip(&b.x).map(|(p, q)| length(sub(*p, *q))).collect();
        let max = d.iter().copied().fold(0.0f32, f32::max);
        let mean = d.iter().sum::<f32>() / d.len().max(1) as f32;
        v["vs_cpu_vertex_max_mm"] = json!(max * 1e3);
        v["vs_cpu_vertex_mean_mm"] = json!(mean * 1e3);
        let (hmax, hmean) = surface_distance(&s.cloth, &r.x, &b.x);
        v["vs_cpu_hausdorff_mm"] = json!(hmax * 1e3);
        v["vs_cpu_surface_mean_mm"] = json!(hmean * 1e3);
    }
    v
}

fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    if s.is_empty() { f64::NAN } else { s[s.len() / 2] }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("probe");
    match cmd {
        "probe" => {
            let dev = shared_device();
            let summary = dev.as_ref().ok().map(|d| d.summary().clone());
            let auto = decide(Backend::Auto, true, summary.as_ref(), 10_000, Some(1));
            let forced = decide(Backend::Gpu, true, summary.as_ref(), 10_000, Some(1));
            println!("{}", json!({
                "adapter": summary.as_ref().map(|s| &s.name),
                "api": summary.as_ref().map(|s| &s.backend),
                "software": summary.as_ref().map(|s| s.software),
                "error": dev.as_ref().err().map(|e| e.to_string()),
                "auto": auto.label(),
                "forced_gpu": forced.label(),
            }));
        }
        "compare" => {
            let n: u32 = arg(&args, "--n", "45").parse().expect("--n");
            let frames: u32 = arg(&args, "--frames", "60").parse().expect("--frames");
            let mode = mode_of(&arg(&args, "--mode", "auto"));
            let dev = shared_device().expect("a GPU adapter (software is fine here)");
            let s = cap_scene(n);
            let cpu = run_cpu(&s, frames, 0.0);
            let jit = run_cpu(&s, frames, 1e-6);
            let it6 = run_cpu_iters(&s, frames, 0.0, 6);
            let it16 = run_cpu_iters(&s, frames, 0.0, 16);
            let (gpu, m, tr, c) = run_gpu(&dev, &s, frames, mode);
            println!("{}", serde_json::to_string_pretty(&json!({
                "adapter": dev.summary().name,
                "n": n, "vertices": s.cloth.num_vertices(), "pins": s.pins.len(), "frames": frames,
                "substeps": options().substeps, "gpu_mode": format!("{m:?}"),
                "gpu_stretch_iterations": std::env::var("GPU_ITERS").ok().and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(meshforge::ops::cloth::gpu::gpu_stretch_iterations(options().stretch_iterations)), "colours": [c.0, c.1, c.2],
                "transfer_bytes_per_frame": {"up": tr.0, "down": tr.1},
                "cpu": metrics(&s, &cpu, None),
                "cpu_jitter_1um": metrics(&s, &jit, Some(&cpu)),
                "cpu_iters6": metrics(&s, &it6, Some(&cpu)),
                "cpu_iters16": metrics(&s, &it16, Some(&cpu)),
                "gpu": metrics(&s, &gpu, Some(&cpu)),
            })).unwrap());
        }
        "time" => {
            // Interleaved: every round runs each configuration once, in a
            // rotated order, so CPU and GPU see the same machine state; the
            // result per configuration is the median over rounds of the
            // per-run median frame time. One JSON line per run (flushed), a
            // row line per size and a summary line at the end, so a run cut
            // short still leaves comparable numbers. `--budget-s` skips runs
            // that would end past the budget (estimated from the previous
            // run of that configuration, per vertex).
            use std::collections::HashMap;
            use std::io::Write;
            let sizes: Vec<u32> = arg(&args, "--sizes", "45,71,100,200").split(',').map(|x| x.parse().expect("--sizes")).collect();
            let threads: Vec<usize> = arg(&args, "--threads", "1,4").split(',').map(|x| x.parse().expect("--threads")).collect();
            let modes: Vec<String> = arg(&args, "--modes", "one,phase").split(',').map(String::from).collect();
            let frames: u32 = arg(&args, "--frames", "20").parse().expect("--frames");
            let warm: u32 = arg(&args, "--warm", "3").parse().expect("--warm");
            let rounds: u32 = arg(&args, "--rounds", "3").parse().expect("--rounds");
            let budget = arg(&args, "--budget-s", "840").parse::<f64>().expect("--budget-s");
            let one_max: usize = arg(&args, "--one-max", "12000").parse().expect("--one-max");
            let gpu_note = arg(&args, "--gpu-note", "");
            let allow_sw = args.iter().any(|a| a == "--allow-software");
            let out = |v: Value| {
                let mut o = std::io::stdout().lock();
                writeln!(o, "{v}").ok();
                o.flush().ok();
            };
            let t0 = Instant::now();
            let load0 = load_avg();
            eprintln!("load1 at start: {load0:.2}");
            let calm = load0 <= 1.0;
            if !calm && !args.iter().any(|a| a == "--ignore-load") {
                out(json!({"aborted": "1-minute load average above 1 at start", "load1_start": load0}));
                std::process::exit(3);
            }
            let dev = shared_device().ok();
            if let Some(d) = &dev {
                if d.summary().software && !allow_sw {
                    eprintln!("software adapter ({}): not a timing device", d.summary().name);
                    std::process::exit(4);
                }
            }
            out(json!({
                "event": "start", "load1_start": load0, "load_check": if calm { "calm" } else { "ignored (--ignore-load)" },
                "adapter": dev.as_ref().map(|d| d.summary().name.clone()),
                "api": dev.as_ref().map(|d| d.summary().backend.clone()),
                "frames": frames, "warm": warm, "rounds": rounds, "budget_s": budget, "substeps": options().substeps,
                "cpu_stretch_iterations": options().stretch_iterations,
                "gpu_stretch_iterations": meshforge::ops::cloth::gpu::gpu_stretch_iterations(options().stretch_iterations),
                "gpu_note": gpu_note,
                "note": "ms per frame; GPU includes the collider/pin upload and the position+velocity readback every frame",
            }));
            let pools: Vec<(usize, rayon::ThreadPool)> =
                threads.iter().map(|&t| (t, rayon::ThreadPoolBuilder::new().num_threads(t).build().expect("pool"))).collect();
            // (vertices, seconds) of each finished run, per configuration: a
            // run's cost is estimated from the same size if it ran, else a
            // straight line through the last two sizes, else (one size so
            // far) per vertex on the CPU and the same time on the GPU.
            let mut cost: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
            let estimate = |pts: Option<&Vec<(f64, f64)>>, v: f64, gpu: bool| -> f64 {
                let Some(pts) = pts else { return 0.0 };
                if let Some(p) = pts.iter().rev().find(|p| p.0 == v) {
                    return p.1;
                }
                let mut sizes: Vec<(f64, f64)> = Vec::new();
                for p in pts.iter().rev() {
                    if !sizes.iter().any(|q| q.0 == p.0) {
                        sizes.push(*p);
                    }
                }
                match sizes.as_slice() {
                    [] => 0.0,
                    [a] => if gpu { a.1 } else { a.1 * v / a.0 },
                    [a, b, ..] => {
                        let slope = ((a.1 - b.1) / (a.0 - b.0)).max(0.0);
                        (a.1 + slope * (v - a.0)).max(a.1)
                    }
                }
            };
            let mut rows = Vec::new();
            for &n in &sizes {
                let s = cap_scene(n);
                let verts = s.cloth.num_vertices();
                let mut configs: Vec<String> = threads.iter().map(|t| format!("cpu_{t}t")).collect();
                if dev.is_some() {
                    for m in &modes {
                        if m == "one" && verts > one_max {
                            continue;
                        }
                        configs.push(format!("gpu_{m}"));
                    }
                }
                let mut meds: HashMap<String, Vec<f64>> = HashMap::new();
                let mut transfer = (0usize, 0usize);
                let mut skipped = Vec::new();
                for round in 0..rounds {
                    for k in 0..configs.len() {
                        let c = &configs[(k + round as usize) % configs.len()];
                        let est = estimate(cost.get(c), verts as f64, c.starts_with("gpu_"));
                        if t0.elapsed().as_secs_f64() + est > budget {
                            skipped.push(format!("{c}#{round}"));
                            continue;
                        }
                        let tr0 = Instant::now();
                        let load = load_avg();
                        let ms = if let Some(t) = c.strip_prefix("cpu_").and_then(|x| x.strip_suffix('t')) {
                            let t: usize = t.parse().expect("threads");
                            let pool = &pools.iter().find(|p| p.0 == t).expect("pool").1;
                            pool.install(|| run_cpu(&s, warm + frames, 0.0)).ms
                        } else {
                            let m = c.strip_prefix("gpu_").expect("gpu config");
                            let (r, _, tr, _) = run_gpu(dev.as_ref().expect("device"), &s, warm + frames, mode_of(m));
                            transfer = tr;
                            r.ms
                        };
                        let secs = tr0.elapsed().as_secs_f64();
                        cost.entry(c.clone()).or_default().push((verts as f64, secs));
                        let timed = &ms[warm as usize..];
                        let med = median(timed);
                        meds.entry(c.clone()).or_default().push(med);
                        let mut line = json!({
                            "event": "run", "n": n, "vertices": verts, "config": c, "round": round,
                            "median_ms": med, "min_ms": timed.iter().cloned().fold(f64::INFINITY, f64::min),
                            "max_ms": timed.iter().cloned().fold(0.0, f64::max), "run_s": secs, "estimated_s": est, "load1": load,
                        });
                        if c.starts_with("gpu_") {
                            line["gpu_note"] = json!(gpu_note);
                        }
                        out(line);
                    }
                }
                let mut row = json!({"event": "row", "n": n, "vertices": verts,
                    "transfer_up_bytes": transfer.0, "transfer_down_bytes": transfer.1, "skipped": skipped});
                for c in &configs {
                    if let Some(v) = meds.get(c) {
                        row[format!("{c}_ms")] = json!(median(v));
                        row[format!("{c}_rounds")] = json!(v);
                        if c.starts_with("gpu_") {
                            row[format!("{c}_note")] = json!(gpu_note);
                        }
                    }
                }
                out(row.clone());
                rows.push(row);
            }
            out(json!({"event": "end", "load1_start": load0, "load1_end": load_avg(), "elapsed_s": t0.elapsed().as_secs_f64(), "rows": rows}));
        }
        _ => {
            eprintln!("usage: gpu-cloth probe | compare [--n N] [--frames F] [--mode one|phase] | time [...]");
            std::process::exit(2);
        }
    }
}
