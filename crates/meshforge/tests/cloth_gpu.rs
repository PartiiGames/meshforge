//! The GPU cloth path against the CPU (feature `gpu`): the same scene on
//! both, judged on the CPU bench's quality metrics, and the backend choice
//! on this machine's adapter. Runs on any adapter, software ones
//! (lavapipe) included; skips (passes) where there is none.
//! See docs/gpu-cloth.md.

#[path = "../../meshforge-bench/src/gpu_scene.rs"]
mod gpu_scene;

use gpu_scene::*;
use meshforge::gpu::{block_on, decide, shared_device, Backend};
use meshforge::math::{length, sub, Point3};
use meshforge::ops::cloth::gpu::{GpuCloth, GpuMode};
use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim};
use meshforge::ops::self_intersections;

fn device() -> Option<std::sync::Arc<meshforge::gpu::GpuDevice>> {
    match shared_device() {
        Ok(d) => Some(d),
        Err(e) => {
            // The GPU gate sets this: there a missing adapter is a failure,
            // not a skip.
            assert!(std::env::var_os("MESHFORGE_REQUIRE_GPU").is_none(), "MESHFORGE_REQUIRE_GPU is set but there is no GPU adapter: {e}");
            eprintln!("skipped: {e}");
            None
        }
    }
}

struct Out {
    x: Vec<Point3>,
    sim: ClothSim,
    cols: Vec<ClothCollider>,
}

fn run(s: &CapScene, frames: u32, gpu: Option<GpuMode>) -> Out {
    run_iters(s, frames, gpu, options().stretch_iterations)
}

fn run_iters(s: &CapScene, frames: u32, gpu: Option<GpuMode>, iters: u32) -> Out {
    let mut opts = options();
    opts.stretch_iterations = iters;
    let mut cols = colliders(s);
    let mut sim = sim(s, &cols, &opts);
    if let Some(mode) = gpu {
        let dev = shared_device().expect("device");
        let refs: Vec<&ClothCollider> = cols.iter().collect();
        let mut g = block_on(GpuCloth::new(dev, &sim, &refs, Some(mode))).expect("gpu cloth");
        for f in 1..=frames {
            let p = poses(s, &cols, f);
            let r: Vec<Option<&[Point3]>> = p.iter().map(|p| Some(p.as_slice())).collect();
            block_on(g.step_frame_moving(&mut cols, &r)).expect("gpu frame");
        }
        sim = g.into_sim().expect("no pending frame");
    } else {
        for f in 1..=frames {
            let p = poses(s, &cols, f);
            let r: Vec<Option<&[Point3]>> = p.iter().map(|p| Some(p.as_slice())).collect();
            sim.step_frame_moving(&mut cols, &r).expect("cpu frame");
        }
    }
    Out { x: sim.positions().to_vec(), sim, cols }
}

/// Surface (Hausdorff) distance between two results, largest and mean.
fn shape(a: &Out, b: &Out, s: &CapScene) -> (f32, f32) {
    surface_distance(&s.cloth, &a.x, &b.x)
}

fn check(cpu: &Out, gpu: &Out, spread: &Out, s: &CapScene, what: &str) {
    let refs_c: Vec<&ClothCollider> = cpu.cols.iter().collect();
    let refs_g: Vec<&ClothCollider> = gpu.cols.iter().collect();
    let rc = cpu.sim.report(&refs_c);
    let rg = gpu.sim.report(&refs_g);
    let xc = self_intersections(&cloth_at(s, &cpu.x), usize::MAX).count;
    let xg = self_intersections(&cloth_at(s, &gpu.x), usize::MAX).count;
    let (max, mean) = shape(cpu, gpu, s);
    // The CPU's own spread: its result at 6 stretch iterations instead of 8
    // (a setting as valid as the default).
    let (smax, smean) = shape(cpu, spread, s);
    eprintln!(
        "{what}: p95 strain cpu {:.4} gpu {:.4}; max strain cpu {:.4} gpu {:.4}; pen cpu {} gpu {} (deepest gpu {:.2} mm); crossings cpu {xc} gpu {xg}; surface gpu-cpu max {:.2} mm mean {:.2} mm (cpu 6 vs 8 iterations: max {:.2} mean {:.2}); drift gpu {:.3} mm",
        rc.p95_strain, rg.p95_strain, rc.max_strain, rg.max_strain, rc.penetrations, rg.penetrations,
        rg.max_penetration * 1e3, max * 1e3, mean * 1e3, smax * 1e3, smean * 1e3, gpu.sim.pin_drift(&refs_g) * 1e3
    );
    // Quality no worse than the CPU's (small absolute slack for noise).
    assert!(rg.p95_strain <= rc.p95_strain * 1.25 + 0.002, "{what}: p95 strain");
    assert!(rg.max_strain <= rc.max_strain * 1.5 + 0.01, "{what}: max strain");
    assert!(rg.penetrations <= rc.penetrations + 2, "{what}: penetrations");
    assert!(xg <= xc + 2, "{what}: crossings");
    assert!(gpu.sim.pin_drift(&refs_g) < 1e-4, "{what}: pins follow the head");
    // Shape: no further from the CPU's result than the CPU's own spread
    // (with slack: GPU stretch is coloured, the CPU's is swept in order).
    assert!(mean <= 1.5 * smean + 5e-4, "{what}: mean shape vs CPU {mean} (spread {smean})");
    assert!(max <= 3.0 * smax + 2e-3, "{what}: max shape vs CPU {max} (spread {smax})");
}

#[test]
fn gpu_matches_cpu_one_group() {
    if device().is_none() {
        return;
    }
    let s = cap_scene(45);
    let cpu = run(&s, 30, None);
    let spread = run_iters(&s, 30, None, 6);
    let gpu = run(&s, 30, Some(GpuMode::OneGroup));
    check(&cpu, &gpu, &spread, &s, "one group");
}

#[test]
fn gpu_matches_cpu_per_phase() {
    if device().is_none() {
        return;
    }
    let s = cap_scene(45);
    let cpu = run(&s, 30, None);
    let spread = run_iters(&s, 30, None, 6);
    let gpu = run(&s, 30, Some(GpuMode::PerPhase));
    check(&cpu, &gpu, &spread, &s, "per phase");
    // Both GPU modes run the same arithmetic in the same order.
    let one = run(&s, 30, Some(GpuMode::OneGroup));
    let (max, _) = shape(&gpu, &one, &s);
    assert!(max < 1e-4, "per phase vs one group: {max}");
}

#[test]
fn gpu_static_sphere_drape() {
    // A sheet falling onto a static sphere, no pins: static contact path.
    let Some(dev) = device() else { return };
    let mut cloth = meshforge::Mesh::grid(20, 20, 0.6, 0.6);
    for p in cloth.positions_mut() {
        *p = [p[0], 0.25, -p[1]];
    }
    let ball = ClothCollider::new(&meshforge::Mesh::uv_sphere(0.15, 32, 16)).expect("ball");
    let opts = ClothOptions::default();
    let mut cpu = ClothSim::new(&cloth, &[], &opts).expect("sim");
    let mut o6 = opts.clone();
    o6.stretch_iterations = 6;
    let mut spread = ClothSim::new(&cloth, &[], &o6).expect("sim");
    let mut o12 = opts.clone();
    o12.stretch_iterations = 12;
    let mut spread12 = ClothSim::new(&cloth, &[], &o12).expect("sim");
    let mut g = block_on(GpuCloth::new(dev, &cpu, &[&ball], Some(GpuMode::PerPhase))).expect("gpu");
    for _ in 0..24 {
        cpu.step_frame(&[&ball]).expect("cpu");
        spread.step_frame(&[&ball]).expect("cpu");
        spread12.step_frame(&[&ball]).expect("cpu");
        block_on(g.step_frame(&[&ball])).expect("gpu");
    }
    let (rc, rg) = (cpu.report(&[&ball]), g.sim().report(&[&ball]));
    let d = |a: &[Point3], b: &[Point3]| {
        let d: Vec<f32> = a.iter().zip(b).map(|(p, q)| length(sub(*p, *q))).collect();
        (d.iter().copied().fold(0.0f32, f32::max), d.iter().sum::<f32>() / d.len() as f32)
    };
    let (vmax, vmean) = d(cpu.positions(), g.sim().positions());
    eprintln!("static: vertex to vertex gpu-cpu max {:.2} mean {:.2} mm", vmax * 1e3, vmean * 1e3);
    let sd = |a: &[Point3], b: &[Point3]| surface_distance(&cloth, a, b);
    let (max, mean) = sd(cpu.positions(), g.sim().positions());
    let (smax6, smean6) = sd(cpu.positions(), spread.positions());
    let (smax12, smean12) = sd(cpu.positions(), spread12.positions());
    // The CPU's own spread: the larger of its results at 6 and 12 stretch
    // iterations against the default 8.
    let (smax, smean) = (smax6.max(smax12), smean6.max(smean12));
    eprintln!(
        "static: p95 cpu {:.4} gpu {:.4}; pen cpu {} gpu {}; surface gpu-cpu max {:.2} mean {:.2} mm (cpu 6 / 12 vs 8 iterations: max {:.2} / {:.2} mean {:.2} / {:.2})",
        rc.p95_strain, rg.p95_strain, rc.penetrations, rg.penetrations, max * 1e3, mean * 1e3, smax6 * 1e3, smax12 * 1e3, smean6 * 1e3, smean12 * 1e3
    );
    assert!(rg.penetrations <= rc.penetrations);
    assert!(rg.p95_strain <= rc.p95_strain * 1.25 + 0.002);
    assert!(mean <= 1.5 * smean + 5e-4, "mean {mean} spread {smean}");
    assert!(max <= 3.0 * smax + 2e-3, "max {max} spread {smax}");
}

#[test]
fn self_collision_stays_on_cpu() {
    let Some(dev) = device() else { return };
    let cloth = meshforge::Mesh::grid(8, 8, 0.3, 0.3);
    let mut opts = ClothOptions::default();
    opts.self_collision = true;
    let sim = ClothSim::new(&cloth, &[], &opts).expect("sim");
    let r = block_on(GpuCloth::new(dev, &sim, &[], None));
    assert!(matches!(r, Err(meshforge::gpu::GpuError::Unsupported(_))));
}

#[test]
fn auto_skips_software_adapters_forced_gpu_runs_them() {
    let Some(dev) = device() else { return };
    let a = dev.summary().clone();
    eprintln!("adapter: {} ({}), software: {}", a.name, a.backend, a.software);
    let auto = decide(Backend::Auto, true, Some(&a), 1 << 20, Some(1));
    let forced = decide(Backend::Gpu, true, Some(&a), 1, Some(1 << 20));
    assert!(forced.gpu());
    if a.software {
        assert_eq!(auto.label(), "cpu (software adapter)");
    } else {
        assert!(auto.gpu());
    }
    // On this project's Linux box the only adapter is lavapipe.
    if a.name.to_ascii_lowercase().contains("llvmpipe") {
        assert!(a.software);
    }
}

#[test]
fn gpu_hanging_sheet() {
    // A sheet hung from its two top corners, no colliders: the drape is
    // determined (no contact, no folds), so GPU and CPU must agree closely.
    let Some(dev) = device() else { return };
    let n = 24u32;
    let cloth = meshforge::Mesh::grid(n, n, 0.5, 0.5);
    let w = n + 1;
    let pins = [n * w, n * w + n]; // top row (+Y) corners
    let opts = ClothOptions::default();
    let mut cpu = ClothSim::new(&cloth, &pins, &opts).expect("sim");
    let mut cpu16 = {
        let mut o = opts.clone();
        o.stretch_iterations = 16;
        ClothSim::new(&cloth, &pins, &o).expect("sim")
    };
    let mut g = block_on(GpuCloth::new(dev, &cpu, &[], Some(GpuMode::OneGroup))).expect("gpu");
    for _ in 0..72 {
        cpu.step_frame(&[]).expect("cpu");
        cpu16.step_frame(&[]).expect("cpu");
        block_on(g.step_frame(&[])).expect("gpu");
    }
    let d = |a: &[Point3], b: &[Point3]| a.iter().zip(b).map(|(p, q)| length(sub(*p, *q))).fold(0.0f32, f32::max);
    let (rc, rg) = (cpu.report(&[]), g.sim().report(&[]));
    let gap = d(cpu.positions(), g.sim().positions());
    let spread = d(cpu.positions(), cpu16.positions());
    eprintln!(
        "hanging: p95 cpu {:.4} gpu {:.4} (cpu16 {:.4}); max strain cpu {:.4} gpu {:.4}; gpu-cpu max {:.2} mm, cpu16-cpu max {:.2} mm",
        rc.p95_strain, rg.p95_strain, cpu16.report(&[]).p95_strain, rc.max_strain, rg.max_strain, gap * 1e3, spread * 1e3
    );
    assert!(rg.p95_strain <= rc.p95_strain * 1.25 + 0.002);
    assert!(gap <= 2.0 * spread + 2e-3, "gap {gap} spread {spread}");
}
