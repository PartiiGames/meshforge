//! Stiff cloth: a modelled felt hat (crown + flat brim, ~5.3k vertices,
//! ~5 mm edges) dropped onto a head form (a sphere, radius 0.10 m), to see
//! how well a shape-holding fabric keeps its modelled shape.
//!
//! ```sh
//! cloth-hat run <out> [--bend B] [--substeps S] [--frames N] [--moving]
//!                     [--density D] [--stretch Y] [--shear S] [--damping C]
//! blender -b --python bench-blender/cloth_hat.py -- <out-of-ours> <out> <bending> <quality> ...
//! python3 bench-blender/cloth_hat_measure.py <dir>...   # brim droop, shape error
//! ```
//!
//! `run` writes `<out>/scene.json` (hat, rings, collider, motion, options),
//! `<out>/frames.bin` (frames 0..=N, every vertex, f32 LE) and
//! `<out>/result.json` (wall time of the frames, peak RSS).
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

const SEG: usize = 128;
const BAND_R: f32 = 0.094;
const BRIM_W: f32 = 0.065;
const CROWN_H: f32 = 0.10;
const DOME: f32 = 0.012;
const HEAD_R: f32 = 0.10;

pub struct Hat {
    pub v: Vec<Point3>,
    pub f: Vec<Vec<u32>>,
    pub brim_edge: Vec<u32>,
    pub band: Vec<u32>,
    pub top: u32,
}

/// The hat with its band at height `zb`: rings along one path from the brim
/// edge to the crown's centre, so every face has the same winding.
pub fn hat(zb: f32) -> Hat {
    // (radius, z, segments) of each ring along the path.
    let mut rings: Vec<(f32, f32, usize)> = Vec::new();
    let nb = 12;
    for i in 0..=nb {
        rings.push((BAND_R + BRIM_W * (1.0 - i as f32 / nb as f32), zb, SEG));
    }
    let nc = 18;
    for i in 1..=nc {
        rings.push((BAND_R, zb + CROWN_H * i as f32 / nc as f32, SEG));
    }
    let zt = zb + CROWN_H;
    let nt = 16;
    for i in 1..nt {
        let r = BAND_R * (1.0 - i as f32 / nt as f32);
        let t = r / BAND_R;
        let seg = if t > 0.5 {
            SEG
        } else if t > 0.25 {
            SEG / 2
        } else if t > 0.13 {
            SEG / 4
        } else {
            SEG / 8
        };
        rings.push((r, zt + DOME * (1.0 - t * t), seg));
    }
    let mut v = Vec::new();
    let mut start = Vec::new();
    for &(r, z, n) in &rings {
        start.push(v.len() as u32);
        for j in 0..n {
            let a = 2.0 * PI * j as f32 / n as f32;
            v.push([r * a.cos(), r * a.sin(), z]);
        }
    }
    let top = v.len() as u32;
    v.push([0.0, 0.0, zt + DOME]);
    let mut f: Vec<Vec<u32>> = Vec::new();
    for k in 0..rings.len() - 1 {
        let (n0, n1) = (rings[k].2, rings[k + 1].2);
        let o = |j: usize| start[k] + (j % n0) as u32;
        let i = |j: usize| start[k + 1] + (j % n1) as u32;
        if n0 == n1 {
            for j in 0..n0 {
                f.push(vec![o(j), o(j + 1), i(j + 1), i(j)]);
            }
        } else {
            assert_eq!(n0, 2 * n1);
            for j in 0..n1 {
                f.push(vec![o(2 * j), o(2 * j + 1), i(j)]);
                f.push(vec![o(2 * j + 1), o(2 * j + 2), i(j + 1)]);
                f.push(vec![o(2 * j + 1), i(j + 1), i(j)]);
            }
        }
    }
    let k = rings.len() - 1;
    let n = rings[k].2;
    for j in 0..n {
        f.push(vec![
            start[k] + j as u32,
            start[k] + ((j + 1) % n) as u32,
            top,
        ]);
    }
    Hat {
        brim_edge: (0..SEG as u32).map(|j| start[0] + j).collect(),
        band: (0..SEG as u32).map(|j| start[nb] + j).collect(),
        v,
        f,
        top,
    }
}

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
    [
        c * p[0] - s * p[1] + m[1],
        s * p[0] + c * p[1] + m[2],
        p[2] + m[3],
    ]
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
    m.faces()
        .map(|fc| m.face_vertices(fc).map(|v| v.index() as u32).collect())
        .collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 || a[1] != "run" {
        eprintln!("usage: cloth-hat run <out> [--bend B] [--substeps S] [--frames N] [--moving] [--density D] [--stretch Y] [--shear S] [--damping C]");
        std::process::exit(2);
    }
    let out = Path::new(&a[2]);
    let mut o = ClothOptions::default();
    o.gravity = [0.0, 0.0, -9.81];
    o.density = 0.5;
    o.stretch = 20000.0;
    o.shear = 5000.0;
    o.bend = 1e-3;
    let (mut frames, mut moving, mut drop) = (72usize, false, 0.03f32);
    let mut k = 3;
    while k < a.len() {
        let val = || a[k + 1].parse::<f32>().unwrap();
        match a[k].as_str() {
            "--moving" => {
                moving = true;
                k += 1;
                continue;
            }
            "--bend" => o.bend = val(),
            "--substeps" => o.substeps = val() as u32,
            "--frames" => frames = val() as usize,
            "--density" => o.density = val(),
            "--stretch" => o.stretch = val(),
            "--shear" => o.shear = val(),
            "--damping" => o.damping = val(),
            "--drop" => drop = val(),
            "--iters" => o.stretch_iterations = val() as u32,
            "--gravity" => o.gravity = [0.0, 0.0, -val()],
            x => panic!("unknown option {x}"),
        }
        k += 2;
    }
    // The band rests where the sphere's radius plus the contact distance
    // reaches the band's radius; start `--drop` above (default 3 cm).
    let rest_z = ((HEAD_R * HEAD_R) - (BAND_R - o.thickness).powi(2)).sqrt();
    let h = hat(rest_z + drop);
    let cloth = Mesh::from_polygons(&h.v, &h.f).expect("hat mesh");
    let body = head();
    let mot = motion(frames, moving);
    let t0 = Instant::now();
    let mut sim = ClothSim::new(&cloth, &[], &o).expect("cloth");
    let mut col = vec![if moving {
        ClothCollider::new_moving(&body)
    } else {
        ClothCollider::new(&body)
    }
    .unwrap()];
    let setup_ms = t0.elapsed().as_secs_f64() * 1e3;
    let mut bin: Vec<u8> = Vec::with_capacity((frames + 1) * h.v.len() * 12);
    let push = |bin: &mut Vec<u8>, ps: &[Point3]| {
        for q in ps {
            for c in q {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
    };
    push(&mut bin, sim.positions());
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
        push(&mut bin, sim.positions());
    }
    let total: f64 = frame_ms.iter().sum();
    let refs: Vec<&ClothCollider> = col.iter().collect();
    let rep = sim.report(&refs);
    std::fs::create_dir_all(out).unwrap();
    let scene = json!({
        "name": "hat",
        "frames": frames,
        "fps": o.fps,
        "gravity": o.gravity,
        "thickness": o.thickness,
        "density": o.density,
        "cloth": {"verts": h.v, "faces": h.f},
        "brim_edge": h.brim_edge, "band": h.band, "top": h.top,
        "collider": {"verts": body.positions(), "faces": faces_of(&body)},
        "motion": mot,
        "pins": [],
        "pin_to_collider": false,
    });
    std::fs::write(out.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    std::fs::write(out.join("frames.bin"), bin).unwrap();
    let res = json!({
        "stretch_iterations": o.stretch_iterations,
        "impl": format!("meshforge ClothSim ({} substeps, bend {:.3e} N·m, stretch {}, shear {}, density {}, damping {}){}",
            o.substeps, o.bend, o.stretch, o.shear, o.density, o.damping, if moving { ", step_frame_moving" } else { "" }),
        "verts": h.v.len(),
        "bend": o.bend, "substeps": o.substeps,
        "setup_ms": setup_ms, "frames_ms": total, "frame_ms": frame_ms,
        "threads": rayon::current_num_threads(),
        "peak_rss_kb": peak_rss_kb(),
        "sim_bytes": sim.memory_bytes(),
        "rest_frame": rep.rest_frame, "rms_speed": rep.rms_speed, "max_strain": rep.max_strain,
        "p95_strain": rep.p95_strain, "penetrations": rep.penetrations, "max_penetration": rep.max_penetration,
        "failed": failed,
    });
    std::fs::write(
        out.join("result.json"),
        serde_json::to_vec_pretty(&res).unwrap(),
    )
    .unwrap();
    println!(
        "hat bend {:.2e} substeps {} iters {}: {:.0} ms ({} frames), rest {:?}, strain p95 {:.3}% max {:.3}%, rss {} kB{}",
        o.bend, o.substeps, o.stretch_iterations, total, frames, rep.rest_frame, rep.p95_strain * 100.0, rep.max_strain * 100.0, peak_rss_kb(),
        failed.map(|e| format!(", FAILED {e}")).unwrap_or_default()
    );
}
