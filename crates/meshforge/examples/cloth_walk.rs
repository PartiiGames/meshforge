//! A T-shirt on an invisible capsule body that sways or walks in place, the
//! cloth following; one seamless cycle out (`ops::garment::walker`).
//!
//! ```sh
//! cargo run --release --example cloth_walk [--features rayon] -- [--motion sway|walk|still]
//!     [--frames-per-loop N (default: the motion's period, 5.5 s)] [--fps 30] [--cycles 3] [--settle 24] [--ramp 1] [--grow 0.4]
//!     [--blend B] [--blend-above MM] [--crossings]
//!     [--height H] [--chest C] [--waist W] [--shoulder S] [--arm-girth G]
//!     [--verts 6000 | --garment shirt.obj [--pins pins.txt]]
//!     [--substeps 64] [--friction 0.5] [--thickness 0.002] [--bend B] [--shear S] [--damping D]
//!     [--stretch K] [--density D] [--cap H (sleeve cap height)] [--ease M (chest ease)] [--flare M (hem out per side seam)]
//!     [--shoulder-inset R] [--rest input|pattern|pattern-bend] [--lower FRAMES] [--no-self] [--amp A] [--arm-swing DEG] [--hang DEG] [--form-arms DEG | --torso-only] [--timed] [--out DIR] [--rest-out DIR]
//! ```
//!
//! Cloth: the light jersey measured on hatlab's tee (cotton preset, density
//! 0.146, bend 3e-7, shear 60, damping 5, thickness 0.002, 64 substeps,
//! stretch_iterations 16, self-collision on). `--garment` takes a ready
//! shirt (OBJ: `v` and `f` lines; polygons are fanned) already placed on the
//! body at rest (arms 40° below horizontal); `--pins` a file of vertex
//! indices (else the vertices within 8 mm of the shoulders).
//!
//! Prints one JSON line: closure, strain, penetrations, slide, time per
//! frame (all frames and the kept cycle) and the 1-minute load at start and
//! end (the run's own threads raise the end load); `--timed` aborts if the
//! load is above 1 at the start. Times are `load-checked` when the start
//! load was at most 1, else `indicative`. `--out DIR` writes:
//! - `walk.bin`: the kept cycle, f32 little-endian, frame-major, x y z per
//!   vertex in metres, in the input vertex order (frames x vertices x 12 B);
//! - `body.bin`: the body's vertices per frame, the same layout;
//! - `walk.json`: the sidecar (provisional, `"version": 0`: dtype, byte
//!   order, components and byte lengths of both files, counts, fps,
//!   triangles, pins, body triangles and parts, per-frame reports, the
//!   blended frames, closure, parameters). Numbers that are not finite are
//!   written as `null`.
//!
//! `--rest-out DIR` writes the body at rest (`body_rest.obj`, one object
//! per part), the shirt as placed (`shirt_rest.obj`) and its pins, the
//! starting point for placing a ready shirt.

use meshforge::math::Point3;
use meshforge::ops::cloth::crossings_triangles;
use std::ops::ControlFlow;
use meshforge::ops::garment::walker::*;
use std::fmt::Write as _;
use std::time::Instant;

fn load1() -> f32 {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse().ok())
        .unwrap_or(f32::NAN)
}

/// A number for JSON: `null` if not finite.
fn num(x: f32, decimals: usize) -> String {
    if x.is_finite() {
        format!("{x:.decimals$}")
    } else {
        "null".into()
    }
}

/// `NaN`, `inf` and `-inf` values in formatted JSON as `null`.
fn nulls(s: String) -> String {
    s.replace(":NaN", ":null").replace(":-inf", ":null").replace(":inf", ":null")
}

fn read_obj(path: &str) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let s = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let (mut v, mut t) = (Vec::new(), Vec::new());
    for l in s.lines() {
        let mut w = l.split_whitespace();
        match w.next() {
            Some("v") => {
                let c: Vec<f32> = w.take(3).map(|x| x.parse().unwrap()).collect();
                v.push([c[0], c[1], c[2]]);
            }
            Some("f") => {
                let i: Vec<u32> = w.map(|x| x.split('/').next().unwrap().parse::<u32>().unwrap() - 1).collect();
                for k in 1..i.len() - 1 {
                    t.push([i[0], i[k], i[k + 1]]);
                }
            }
            _ => {}
        }
    }
    (v, t)
}

fn push(b: &mut Vec<u8>, ps: &[Point3]) {
    for q in ps {
        for x in q {
            b.extend_from_slice(&x.to_le_bytes());
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut bp = BodyParams::default();
    let mut lp = LoopParams::default();
    let mut o = knit_jersey();
    let (mut motion, mut verts, mut out, mut garment, mut pins_file) = ("sway".to_string(), 6000u32, None, None, None);
    let (mut amp, mut arm_swing, mut timed, mut rest_out) = (1.0f32, None::<f32>, false, None::<String>);
    let (mut cap, mut hang, mut form_arms, mut torso_only) = (None::<f32>, None::<f32>, None::<f32>, false);
    let (mut ease, mut flare) = (None::<f32>, None::<f32>);
    let mut rest_kind = String::from("input");
    let mut k = 1;
    while k < a.len() {
        let flag = a[k].as_str();
        match flag {
            "--crossings" => lp.crossings = true,
            "--no-self" => o.self_collision = false,
            "--timed" => timed = true,
            "--torso-only" => torso_only = true,
            _ => {
                let v = a.get(k + 1).unwrap_or_else(|| panic!("{flag} needs a value")).clone();
                let f = || v.parse::<f32>().unwrap_or_else(|_| panic!("{flag}: not a number: {v}"));
                match flag {
                    "--motion" => motion = v.clone(),
                    "--frames-per-loop" => lp.frames_per_loop = f() as u32,
                    "--fps" => lp.fps = f(),
                    "--cycles" => lp.cycles = f() as u32,
                    "--settle" => lp.settle_frames = f() as u32,
                    "--ramp" => lp.ramp_cycles = f() as u32,
                    "--lower" => lp.lower_frames = f() as u32,
                    "--grow" => lp.grow_from = f(),
                    "--blend" => lp.blend_frames = f() as u32,
                    "--blend-above" => lp.blend_above_mm = f(),
                    "--height" => bp.height = f(),
                    "--chest" => bp.chest = f(),
                    "--waist" => bp.waist = f(),
                    "--shoulder" => bp.shoulder_width = f(),
                    "--arm-girth" => bp.arm_girth = f(),
                    "--shoulder-inset" => bp.shoulder_inset = f(),
                    "--verts" => verts = f() as u32,
                    "--garment" => garment = Some(v.clone()),
                    "--pins" => pins_file = Some(v.clone()),
                    "--substeps" => o.substeps = f() as u32,
                    "--friction" => o.friction = f(),
                    "--thickness" => o.thickness = f(),
                    "--bend" => o.bend = f(),
                    "--shear" => o.shear = f(),
                    "--damping" => o.damping = f(),
                    "--stretch" => o.stretch = f(),
                    "--density" => o.density = f(),
                    "--cap" => cap = Some(f()),
                    "--ease" => ease = Some(f()),
                    "--flare" => flare = Some(f()),
                    "--hang" => hang = Some(f()),
                    "--form-arms" => form_arms = Some(f()),
                    "--amp" => amp = f(),
                    "--arm-swing" => arm_swing = Some(f()),
                    "--out" => out = Some(v.clone()),
                    "--rest-out" => rest_out = Some(v.clone()),
                    "--rest" => rest_kind = v.clone(),
                    _ => panic!("unknown option {flag}"),
                }
                k += 1;
            }
        }
        k += 1;
    }
    let load_start = load1();
    if timed && (load_start.is_nan() || load_start > 1.0) {
        eprintln!("cloth_walk: 1-minute load {load_start} is above 1: not timing");
        std::process::exit(3);
    }
    let m = match motion.as_str() {
        "still" => Motion::Still,
        "sway" => {
            let mut p = SwayParams::default();
            p.amplitude = amp;
            if let Some(s) = arm_swing {
                p.arm_swing_deg = s;
            }
            if let Some(h) = hang {
                p.arm_hang_deg = h;
            }
            Motion::Sway(p)
        }
        "walk" => {
            let mut p = WalkParams::default();
            p.amplitude = amp;
            if let Some(s) = arm_swing {
                p.arm_swing_deg = s;
            }
            if let Some(h) = hang {
                p.arm_hang_deg = h;
            }
            Motion::Walk(p)
        }
        x => panic!("unknown motion {x}"),
    };
    let t0 = Instant::now();
    let mut body = CapsuleBody::new(&bp).unwrap_or_else(|e| panic!("{e}"));
    let (wg, fit) = match &garment {
        Some(path) => {
            let (v, t) = read_obj(path);
            let mut g = WornGarment::new(v, t);
            if let Some(pf) = &pins_file {
                let s = std::fs::read_to_string(pf).unwrap();
                g = g.with_pins(s.split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).map(|x| x.parse().unwrap()).collect());
            }
            (g, String::new())
        }
        None => {
            let mut tp = bp.tshirt_params(verts);
            if let Some(c) = cap {
                tp.cap_height = c;
            }
            if let Some(e) = ease {
                tp.chest = bp.chest + e;
            }
            if let Some(fl) = flare {
                tp.hem_flare = fl;
            }
            let g = if torso_only {
                // The placement on the torso alone (the arms then aimed at
                // the cuffs), for comparison.
                meshforge::ops::garment::tshirt(&tp, Some(body.torso())).map_err(|e| e.to_string())
            } else {
                // Sewn around the body's upper arms, which start there.
                let deg = form_arms.unwrap_or(REST_ARM_DEG);
                body.set_rest_arms(deg);
                meshforge::ops::garment::walker::tshirt_on(&body, &tp, deg).map_err(|e| e.to_string())
            }
            .unwrap_or_else(|e| panic!("{e}"));
            let fit = format!(",\"shirt_p95_strain\":{:.5},\"shirt_max_strain\":{:.5}", g.p95_strain, g.max_strain);
            let wg = WornGarment::from_tshirt(&g);
            let wg = match rest_kind.as_str() {
                "input" => wg,
                "pattern" => wg.with_rest(RestShape::pattern(&g, false)),
                "pattern-bend" => wg.with_rest(RestShape::pattern(&g, true)),
                k => panic!("--rest {k}: input, pattern or pattern-bend"),
            };
            (wg, format!("{fit},\"rest\":\"{rest_kind}\""))
        }
    };
    let mut input_crossings = String::new();
    if lp.crossings {
        let pairs = crossings_triangles(&wg.positions, &wg.triangles);
        input_crossings = format!(",\"input_crossings\":{}", pairs.len());
        let c = |t: u32| wg.triangles[t as usize].iter().fold([0.0f32; 3], |a, &v| [0, 1, 2].map(|k| a[k] + wg.positions[v as usize][k] / 3.0));
        eprintln!("input crossings, examples: {:?}", pairs.iter().take(8).map(|p| (c(p[0]), c(p[1]))).collect::<Vec<_>>());
        if garment.is_none() {
            // The same shirt on the built-in dress form, for comparison.
            let mut tp = bp.tshirt_params(verts);
            tp.target_vertices = verts;
            let g = meshforge::ops::garment::tshirt(&tp, None).unwrap();
            let n = crossings_triangles(&g.positions, &g.triangles).len();
            write!(input_crossings, ",\"dress_form_shirt_crossings\":{n}").unwrap();
        }
    }
    // A ready garment or the torso-only placement: aim the arms at the cuffs.
    let cuffs = if garment.is_some() || torso_only {
        body.aim_arms_at_sleeves(&wg.positions, &wg.triangles).unwrap_or_else(|e| panic!("{e}"))
    } else {
        [None, None]
    };
    let rj = body.rest_joints();
    eprintln!(
        "arms aimed at the cuffs {cuffs:?}: out {:.1}/{:.1} deg, forward {:.1}/{:.1} deg",
        rj.shoulder_abd[0].to_degrees(), rj.shoulder_abd[1].to_degrees(), rj.shoulder_flex[0].to_degrees(), rj.shoulder_flex[1].to_degrees()
    );
    let setup_ms = t0.elapsed().as_secs_f64() * 1e3;
    if let Some(dir) = &rest_out {
        // The body at rest (arms 40 deg below horizontal, full size) and the
        // shirt as placed, as OBJ; and which part each shirt vertex inside
        // the body is in.
        std::fs::create_dir_all(dir).unwrap();
        let posed = body.posed(&body.rest_joints(), 1.0);
        let mut s = String::new();
        let mut off = 1;
        for (p, x) in body.parts().iter().zip(&posed) {
            writeln!(s, "o {}", p.name).unwrap();
            for q in x {
                writeln!(s, "v {} {} {}", q[0], q[1], q[2]).unwrap();
            }
            for t in &p.triangles {
                writeln!(s, "f {} {} {}", t[0] + off, t[1] + off, t[2] + off).unwrap();
            }
            off += x.len() as u32;
            let g = body.posed(&body.rest_joints(), lp.grow_from);
            let c = meshforge::ops::cloth::ClothCollider::from_triangles(g[posed.iter().position(|y| std::ptr::eq(y, x)).unwrap()].clone(), p.triangles.clone()).unwrap();
            let inside: Vec<usize> = (0..wg.positions.len())
                .filter(|&i| c.query(wg.positions[i], f32::INFINITY).is_some_and(|h| h.signed_distance < 0.0))
                .collect();
            if !inside.is_empty() {
                eprintln!("{}: {} shirt vertices inside (limbs at {} of their radius), e.g. {:?}", p.name, inside.len(), lp.grow_from, inside.iter().take(4).map(|&i| wg.positions[i]).collect::<Vec<_>>());
            }
        }
        std::fs::write(format!("{dir}/body_rest.obj"), s).unwrap();
        let mut s = String::new();
        for q in &wg.positions {
            writeln!(s, "v {} {} {}", q[0], q[1], q[2]).unwrap();
        }
        for t in &wg.triangles {
            writeln!(s, "f {} {} {}", t[0] + 1, t[1] + 1, t[2] + 1).unwrap();
        }
        std::fs::write(format!("{dir}/shirt_rest.obj"), s).unwrap();
        std::fs::write(format!("{dir}/pins.txt"), format!("{:?}", wg.pins.clone().unwrap_or_default())).unwrap();
    }
    let mut times: Vec<f64> = Vec::new();
    let mut last = Instant::now();
    let r = run_loop(&body, &wg, &m, &o, &lp, &mut |_, _| {
        let now = Instant::now();
        times.push((now - last).as_secs_f64() * 1e3);
        last = now;
        ControlFlow::Continue(())
    })
    .unwrap_or_else(|e| panic!("{e}"));
    if r.pins.is_empty() {
        eprintln!("cloth_walk: warning: no pins: nothing holds the garment up");
    } else if r.pins_bound < r.pins.len() {
        eprintln!("cloth_walk: warning: only {} of {} pins bound to the torso", r.pins_bound, r.pins.len());
    }
    let load_end = load1();
    let stats = |v: &[f64]| {
        let mut s = v.to_vec();
        s.sort_by(f64::total_cmp);
        let q = |p: f64| s[((s.len() - 1) as f64 * p).round() as usize];
        (s.iter().sum::<f64>() / s.len() as f64, q(0.5), q(0.95))
    };
    let (all_mean, all_med, all_p95) = stats(&times);
    let kept = &times[times.len() - r.frames_per_loop as usize..];
    let (kept_mean, _, _) = stats(kept);
    let rep = &r.reports;
    let max_strain = rep.iter().map(|x| x.max_strain).fold(0.0, f32::max);
    let p95_strain = rep.iter().map(|x| x.p95_strain).fold(0.0, f32::max);
    let pen_frames = rep.iter().filter(|x| x.penetrations > 0).count();
    let pen_max = rep.iter().map(|x| x.penetrations).max().unwrap_or(0);
    let pen_depth = rep.iter().map(|x| x.max_penetration).fold(0.0, f32::max);
    let speed = rep.iter().map(|x| x.body_speed).fold(0.0, f32::max);
    let crossings = rep.iter().filter_map(|x| x.crossings).max();
    let wrist = {
        // Fastest wrist over the kept cycle (m/s).
        let f = r.frames_per_loop as usize;
        (0..f)
            .map(|i| {
                let j0 = m.joints(i as f32 / f as f32);
                let j1 = m.joints((i + 1) as f32 / f as f32);
                let (w0, w1) = (body.wrists(&j0), body.wrists(&j1));
                (0..2).map(|s| meshforge::math::length(meshforge::math::sub(w1[s], w0[s])) * lp.fps).fold(0.0, f32::max)
            })
            .fold(0.0, f32::max)
    };
    let c = &r.closure;
    let summary = format!(
        "{{\"motion\":\"{motion}\",\"verts\":{},\"body_verts\":{},\"frames_per_loop\":{},\"fps\":{},\"cycles\":{},\"substeps\":{},\"friction\":{},\"thickness\":{},\"self\":{},\"pins\":{},\"pins_bound\":{},\"start_inside\":{},\"closure_max_mm\":{:.3},\"closure_rms_mm\":{:.3},\"closure_median_mm\":{:.3},\"closure_vel_max_mm_s\":{:.1},\"closure_vel_rms_mm_s\":{:.1},\"blended\":{},\"blend_frames\":{},\"blended_frames\":{:?},\"blend_max_mm\":{:.3},\"max_strain\":{:.5},\"p95_strain\":{:.5},\"pen_frames\":{pen_frames},\"pen_max\":{pen_max},\"pen_depth_mm\":{:.2},\"fast_collider_frames\":{},\"crossings_max\":{},\"body_speed_max\":{:.3},\"wrist_speed_max\":{:.3},\"slide_vertices\":{},\"slide_median_mm\":{:.2},\"slide_p95_mm\":{:.2},\"pin_offset_mm\":{:.2},\"total_frames\":{},\"setup_ms\":{:.1},\"ms_mean\":{:.1},\"ms_median\":{:.1},\"ms_p95\":{:.1},\"ms_kept_mean\":{:.1},\"load_start\":{},\"load_end\":{},\"times\":\"{}\"{fit}{input_crossings}}}",
        r.frames[0].len(), body.vertex_count(), r.frames_per_loop, lp.fps, lp.cycles, o.substeps, o.friction, o.thickness, o.self_collision, r.pins.len(), r.pins_bound, r.start_inside,
        c.max_mm, c.rms_mm, c.median_mm, c.vel_max_mm_s, c.vel_rms_mm_s, c.blended, c.blend_frames, c.changed_frames, c.blend_max_mm, max_strain, p95_strain, pen_depth * 1000.0,
        r.fast_collider_frames, crossings.map_or("null".to_string(), |x| x.to_string()), speed, wrist, r.slide.vertices, r.slide.median_mm, r.slide.p95_mm, r.pin_offset * 1000.0,
        r.total_frames, setup_ms, all_mean, all_med, all_p95, kept_mean, num(load_start, 2), num(load_end, 2), if load_start <= 1.0 { "load-checked" } else { "indicative" }
    );
    let summary = nulls(summary);
    println!("{summary}");
    if let Some(dir) = out {
        std::fs::create_dir_all(&dir).unwrap();
        let (mut wb, mut bb) = (Vec::new(), Vec::new());
        for f in &r.frames {
            push(&mut wb, f);
        }
        for f in &r.body_frames {
            push(&mut bb, f);
        }
        std::fs::write(format!("{dir}/walk.bin"), &wb).unwrap();
        std::fs::write(format!("{dir}/body.bin"), &bb).unwrap();
        let mut parts = String::new();
        let mut body_tris: Vec<[u32; 3]> = Vec::new();
        let mut off = 0u32;
        for (i, p) in body.parts().iter().enumerate() {
            let n = p.vertex_count() as u32;
            write!(parts, "{}{{\"name\":\"{}\",\"first_vertex\":{off},\"vertices\":{n}}}", if i > 0 { "," } else { "" }, p.name).unwrap();
            body_tris.extend(p.triangles.iter().map(|t| t.map(|v| v + off)));
            off += n;
        }
        let reports: Vec<String> = r
            .reports
            .iter()
            .map(|x| {
                format!(
                    "{{\"max_strain\":{:.5},\"p95_strain\":{:.5},\"penetrations\":{},\"by_part\":{:?},\"max_penetration_mm\":{:.2},\"fast_collider\":{},\"crossings\":{},\"body_speed\":{:.3}}}",
                    x.max_strain, x.p95_strain, x.penetrations, x.penetrations_by_part, x.max_penetration * 1000.0, x.fast_collider,
                    x.crossings.map_or("null".to_string(), |c| c.to_string()), x.body_speed
                )
            })
            .map(nulls)
            .collect();
        let s = format!(
            "{{\"format\":\"meshforge-cloth-frames\",\"version\":0,\"provisional\":true,\"units\":\"m\",\"up\":\"+Y\",\"front\":\"+Z\",\"dtype\":\"f32\",\"byte_order\":\"little\",\"components\":3,\"layout\":\"frame-major, x y z per vertex, input vertex order\",\"file\":\"walk.bin\",\"byte_length\":{},\"vertex_count\":{},\"frame_count\":{},\"fps\":{},\"loop\":true,\"blended_frames\":{:?},\"triangles\":{:?},\"pins\":{:?},\"pins_bound\":{},\"body\":{{\"file\":\"body.bin\",\"byte_length\":{},\"vertex_count\":{},\"parts\":[{parts}],\"triangles\":{:?}}},\"frames\":[{}],\"result\":{summary}}}",
            wb.len(), r.frames[0].len(), r.frames.len(), lp.fps, r.closure.changed_frames, wg.triangles, r.pins, r.pins_bound, bb.len(), body.vertex_count(), body_tris, reports.join(",")
        );
        std::fs::write(format!("{dir}/walk.json"), s).unwrap();
    }
}
