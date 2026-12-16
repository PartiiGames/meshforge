//! A six- or five-panel cap on a head form: a cloth crown sewn to a rigid bill.
//!
//! The crown (six panels, a button on top) is cloth; the bill is a rigid
//! slab that is also a collider. The crown's band in front (±65° about the
//! front) is pinned and bound to the bill (`ClothSim::bind_pins`), so it
//! follows the bill exactly; the rest of the band rests on the head form (a
//! sphere, radius 0.10 m). Head and bill move together: a settle, a slow
//! head turn (±40°) and a nod (25° down, 15° up). `--structured` stiffens the
//! two front panels (`ClothOptions::bend_scale`, `stretch_scale`), as a
//! buckram backing does; without it the whole crown is one soft twill.
//!
//! ```sh
//! cargo run --release --example cloth_cap [--features rayon] -- [--res P] [--substeps S]
//!     [--five] [--structured] [--still] [--frames N] [--bend B] [--shear S] [--stretch Y] [--density D]
//!     [--preset NAME] [--front-bend X] [--front-stretch X]
//!     [--iters N] [--stretch-iters N] [--shape S | --shape-front S --shape-back S]
//!     [--shape-radius R] [--shape-levels L] [--cheb RHO] [--links K] [--bill-gap M]
//!     [--ref DIR] [--out DIR]
//! ```
//!
//! `--res P`: P segments per panel around (6P around the band; 18 = 2.2k
//! vertices, 28 = 5.1k, 40 = 10.6k). Prints the time per frame (all
//! frames, and the moving part); `--out` also writes `scene.json`,
//! `frames.bin` (cloth, frames 0..=N, f32 LE) and `head.bin` / `bill.bin`
//! (the colliders' vertices per frame). `--five`: the five-panel cap (one
//! wide front panel folded at the centre). The summary line also has the
//! shape measures (`support/cap_scene.rs`: ripples of the back and front
//! panels, front droop, the fold's angle change) and, with `--ref DIR`, the
//! distance from another run's `frames.bin` (a 256-substep reference).
//! Builds for wasm32-wasip1 too.

use meshforge::math::Point3;
use meshforge::Mesh;
use std::fmt::Write as _;

#[path = "support/cap_scene.rs"]
mod cap_scene;
use cap_scene::*;

fn read_frames(path: &str, nv: usize) -> Vec<Vec<Point3>> {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let f: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    f.chunks_exact(nv * 3).map(|fr| fr.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect()).collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut r = CapRun::default();
    let mut out: Option<String> = None;
    let mut reference: Option<String> = None;
    let mut preset: Option<String> = None;
    let mut k = 1;
    while k < a.len() {
        let val = || a[k + 1].parse::<f32>().unwrap();
        let o = &mut r.opts;
        match a[k].as_str() {
            "--structured" => r.structured = true,
            "--still" => r.still = true,
            "--five" => r.panels = Panels::Five,
            "--probe-bill" => {}
            x => {
                match x {
                    "--res" => r.res = val() as usize,
                    "--substeps" => o.substeps = val() as u32,
                    "--frames" => r.frames = val() as usize,
                    "--bend" => o.bend = val(),
                    "--shear" => o.shear = val(),
                    "--stretch" => o.stretch = val(),
                    "--density" => o.density = val(),
                    "--damping" => o.damping = val(),
                    "--thickness" => o.thickness = val(),
                    "--front-bend" => r.front_bend = val(),
                    "--front-stretch" => r.front_stretch = val(),
                    "--iters" => o.solver_iterations = val() as u32,
                    "--stretch-iters" => o.stretch_iterations = val() as u32,
                    "--shape" => {
                        r.shape_front = val();
                        r.shape_back = val();
                    }
                    "--shape-front" => r.shape_front = val(),
                    "--shape-back" => r.shape_back = val(),
                    "--shape-radius" => o.shape_radius = val(),
                    "--shape-levels" => o.shape_levels = val() as u32,
                    "--cheb" => o.chebyshev_rho = val(),
                    "--links" => o.bend_links = val(),
                    "--bill-gap" => r.bill_gap = val(),
                    "--preset" => preset = Some(a[k + 1].clone()),
                    "--out" => out = Some(a[k + 1].clone()),
                    "--ref" => reference = Some(a[k + 1].clone()),
                    _ => panic!("unknown option {x}"),
                }
                k += 1;
            }
        }
        k += 1;
    }
    if a.iter().any(|x| x == "--probe-bill") {
        probe_bill(r.bill_gap);
        return;
    }
    if let Some(p) = &preset {
        meshforge::ops::cloth::fabric_preset(p).unwrap_or_else(|| panic!("no preset {p}")).apply(&mut r.opts);
    }
    if let Err(e) = r.opts.validate() {
        eprintln!("cloth_cap: {e}");
        std::process::exit(2);
    }
    let res = run_cap(&r);
    let o = &r.opts;
    let fm = &res.frame_ms;
    let total: f64 = fm.iter().sum();
    let mut sorted = fm.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
    let sh = cap_shape(&res);
    let mut refcmp = String::new();
    if let Some(d) = &reference {
        let rf = read_frames(&format!("{d}/frames.bin"), res.cap.v.len());
        let (mean, max) = vs_reference(&res.frames, &rf);
        refcmp = format!(",\"ref_mean_worst_mm\":{mean:.2},\"ref_max_worst_mm\":{max:.2}");
    }
    let summary = format!(
        "{{\"panels\":\"{}\",\"verts\":{},\"res\":{},\"substeps\":{},\"iters\":{},\"stretch_iters\":{},\"shape_front\":{:e},\"shape_back\":{:e},\"shape_radius\":{},\"shape_levels\":{},\"clusters\":{},\"cheb\":{},\"links\":{},\"structured\":{},\"bend\":{:e},\"shear\":{},\"stretch\":{},\"density\":{},\"bill_gap\":{},\"frames\":{},\"setup_ms\":{:.2},\"frames_ms\":{:.1},\"ms_mean\":{:.3},\"ms_median\":{:.3},\"ms_p95\":{:.3},\"ms_max\":{:.3},\"sim_bytes\":{},\"peak_rss_kb\":{},\"p95_strain\":{:.5},\"max_strain\":{:.5},\"pen_head\":{},\"pen_bill\":{},\"pin_drift\":{:e},\"failed\":{:?},\"back_res_rms_mm\":{:.3},\"back_res_max_mm\":{:.3},\"back_changes\":{},\"back_changes_worst\":{},\"back_dev_max_mm\":{:.2},\"front_res_max_mm\":{:.3},\"front_changes\":{},\"front_droop_mean_mm\":{:.2},\"front_droop_max_mm\":{:.2},\"front_droop_worst_mm\":{:.2},\"all_dev_max_mm\":{:.2},\"fold_mean_deg\":{:.2},\"fold_max_deg\":{:.2},\"fold_rest_deg\":{:.2},\"max_jump_mm\":{:.2},\"back_changes_spaced\":{},\"back_changes_spaced_worst\":{}{}}}",
        if r.panels == Panels::Five { "five" } else { "six" }, res.cap.v.len(), r.res, o.substeps, o.solver_iterations, o.stretch_iterations, r.shape_front, r.shape_back, o.shape_radius, o.shape_levels, res.clusters, o.chebyshev_rho, o.bend_links,
        r.structured, o.bend, o.shear, o.stretch, o.density, r.bill_gap, fm.len(), res.setup_ms, total, total / fm.len().max(1) as f64, pct(0.5), pct(0.95),
        pct(1.0), res.sim_bytes, peak_rss_kb(), res.p95_strain, res.max_strain, res.pen_head, res.pen_bill, res.pin_drift, res.failed.clone().unwrap_or_default(),
        sh.back_res_rms, sh.back_res_max, sh.back_changes, sh.back_changes_worst, sh.back_dev_max, sh.front_res_max, sh.front_changes,
        sh.front_droop_mean, sh.front_droop_max, sh.front_droop_worst, sh.all_dev_max, sh.fold_mean_deg, sh.fold_max_deg, sh.fold_rest_deg, sh.max_jump, sh.back_changes_spaced, sh.back_changes_spaced_worst, refcmp
    );
    println!("{summary}");
    if let Some(dir) = out {
        std::fs::create_dir_all(&dir).unwrap();
        let faces = |m: &Mesh| -> Vec<Vec<u32>> { m.faces().map(|fc| m.face_vertices(fc).map(|v| v.index() as u32).collect()).collect() };
        let c = &res.cap;
        let mut s = String::new();
        write!(
            s,
            "{{\"fps\":{},\"frames\":{},\"nv\":{},\"cloth\":{{\"verts\":{:?},\"faces\":{:?},\"look\":{:?}}},\"band_front\":{:?},\"head\":{{\"nverts\":{},\"faces\":{:?}}},\"bill\":{{\"nverts\":{},\"faces\":{:?}}},\"bill_collide\":{{\"verts\":{:?},\"faces\":{:?}}},\"poses\":{:?},\"head_r\":{},\"result\":{}}}",
            o.fps, res.frames.len() - 1, c.v.len(), c.v, c.f, c.look, c.band_front, res.head.num_vertices(), faces(&res.head), res.bill_look.num_vertices(), faces(&res.bill_look),
            res.bill_collide.positions(), faces(&res.bill_collide), res.poses.iter().map(|&(y, n)| [y, n]).collect::<Vec<_>>(), HEAD_R, summary
        )
        .unwrap();
        std::fs::write(format!("{dir}/scene.json"), s).unwrap();
        let mut bins: [Vec<u8>; 3] = Default::default();
        let push = |b: &mut Vec<u8>, ps: &[Point3]| {
            for q in ps {
                for x in q {
                    b.extend_from_slice(&x.to_le_bytes());
                }
            }
        };
        for (f, fr) in res.frames.iter().enumerate() {
            push(&mut bins[0], fr);
            let ps = res.poses[f];
            let hp: Vec<Point3> = res.head.positions().iter().map(|&p| posed(p, ps)).collect();
            let lp: Vec<Point3> = res.bill_look.positions().iter().map(|&p| posed(p, ps)).collect();
            push(&mut bins[1], &hp);
            push(&mut bins[2], &lp);
        }
        for (name, b) in ["frames.bin", "head.bin", "bill.bin"].iter().zip(&bins) {
            std::fs::write(format!("{dir}/{name}"), b).unwrap();
        }
    }
}

/// Checks the bill collider's inside test (`ClothCollider::query` with an
/// unbounded reach, as `ClothSim::report` uses for closed colliders)
/// against the generalized winding number on a grid of points around the
/// cap, and prints the disagreements.
fn probe_bill(gap: f32) {
    use meshforge::ops::cloth::ClothCollider;
    let zb = (HEAD_R * HEAD_R - (BAND_R - 0.005f32).powi(2)).sqrt();
    let b = bill(zb, gap);
    let tris = b.to_triangles();
    let pos = b.positions();
    let wind = |p: Point3| -> f32 {
        let mut w = 0.0f64;
        for t in &tris {
            let [a, bb, c] = t.map(|i| {
                let q = pos[i as usize];
                [(q[0] - p[0]) as f64, (q[1] - p[1]) as f64, (q[2] - p[2]) as f64]
            });
            let l = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let det = a[0] * (bb[1] * c[2] - bb[2] * c[1]) - a[1] * (bb[0] * c[2] - bb[2] * c[0]) + a[2] * (bb[0] * c[1] - bb[1] * c[0]);
            let d = |u: [f64; 3], v: [f64; 3]| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
            let den = l(a) * l(bb) * l(c) + d(a, bb) * l(c) + d(bb, c) * l(a) + d(c, a) * l(bb);
            w += 2.0 * det.atan2(den);
        }
        (w / (4.0 * std::f64::consts::PI)) as f32
    };
    for moving in [false, true] {
        let mut col = if moving { ClothCollider::new_moving(&b) } else { ClothCollider::new(&b) }.unwrap();
        if moving {
            let ps = pose(60);
            let to: Vec<Point3> = pos.iter().map(|&p| posed(p, ps)).collect();
            col.begin_motion(&to, 1.0 / 24.0);
            let _ = col.positions();
        }
        let (mut wrong_in, mut wrong_out, mut n) = (0, 0, 0);
        let mut first = Vec::new();
        for i in 0..40 {
            for j in 0..40 {
                for k in 0..30 {
                    let p = [-0.12 + 0.3 * i as f32 / 39.0, -0.15 + 0.3 * j as f32 / 39.0, zb - 0.03 + 0.15 * k as f32 / 29.0];
                    let Some(h) = col.query(p, f32::INFINITY) else { continue };
                    n += 1;
                    let inside_q = h.signed_distance < 0.0;
                    let inside_w = !moving && wind(p) > 0.5;
                    if moving {
                        continue;
                    }
                    if inside_q && !inside_w {
                        wrong_in += 1;
                        if first.len() < 5 {
                            first.push((p, h.signed_distance, h.point, h.normal));
                        }
                    } else if !inside_q && inside_w {
                        wrong_out += 1;
                    }
                }
            }
        }
        println!("bill gap {gap} moving {moving}: {n} points, query says inside but outside: {wrong_in}, says outside but inside: {wrong_out}");
        for f in first {
            println!("  p {:?} sd {:.5} closest {:?} normal {:?}", f.0, f.1, f.2, f.3);
        }
    }
}
