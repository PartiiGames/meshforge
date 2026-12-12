//! Garments on bodies, ours against Blender's (README "Garments on
//! bodies"). Z up, X forward. Scenes:
//!
//! - `dog_coat`: a procedural dog (capsules joined by meshforge's boolean
//!   union, `meshforge_bench::garment::Dog`) and a tube coat with four leg
//!   holes, pinned by the top quarter of its front ring at the neck. The
//!   coat starts 4 cm off the dog's back, falls and settles for
//!   `SETTLE` frames, then the dog trots on the spot (legs swing up to 25°,
//!   one stride) for `POSE` frames. The torso and neck do not move, so the
//!   pins stay where they are on both sides.
//!
//! The collider deforms: every frame's pose is written to the scene
//! (`collider.bin`), and both sides see the same surface, ours through
//! `step_frame_moving`, Blender's as one absolute shape key per posed frame
//! keyed linearly (frame f + 1 at 1, its neighbours at 0), so its surface
//! goes linearly from one pose to the next within a frame as ours does.
//!
//! ```sh
//! cloth-garment scenes <dir>                       # <dir>/<scene>/{scene.json,collider.bin}
//! cloth-garment run <dir> [--threads N] [--scene S] # ours: <dir>/<scene>/ours/{frames.bin,result.json}
//! blender -b --factory-startup --threads 4 --python bench-blender/cloth_garment.py -- <dir> blender_cq2 2 [scene]
//! cloth-garment measure <dir>                      # the table; exits 1 if a side is missing
//! ```
//!
//! Measured on every side with `garment::measure_frames`: garment vertices
//! inside the body by winding number (and by signed distance on a closed
//! body), at every frame end (most) and the last frame, and the deepest;
//! max edge strain (most and last); self-crossings (every 3rd frame and the
//! last); time (the frames' wall time); peak resident set of the process.

use meshforge::math::{length, sub, Point3};
use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim};
use meshforge::Mesh;
use meshforge_bench::garment::{dog_coat, measure_frames, peak_rss_mib, skirt_for, trot, Dog, HlabBody};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Instant;

const SCENES: [&str; 2] = ["dog_coat", "hlab_skirt"];
/// Body parts of an hlab character kept as the collider: the skin and its
/// base-layer clothes (never unclothed).
const HLAB_PARTS: [&str; 2] = ["skin", "clothes"];
const SETTLE: u32 = 36;
const POSE: u32 = 36;

struct Scene {
    name: String,
    frames: usize,
    fps: f32,
    cloth_v: Vec<Point3>,
    cloth_f: Vec<Vec<u32>>,
    col_f: Vec<[u32; 3]>,
    /// Collider vertices at frames 0..=frames.
    col: Vec<Vec<Point3>>,
    pins: Vec<u32>,
    /// Per collider triangle: part of an open layer (an hlab character's
    /// clothes over its skin); empty if none.
    shell: Vec<bool>,
    p: Value,
}

fn write_frames(path: &Path, frames: &[Vec<Point3>]) {
    let mut b = Vec::with_capacity(frames.len() * frames[0].len() * 12);
    for f in frames {
        for p in f {
            for c in p {
                b.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    std::fs::write(path, b).unwrap();
}

fn read_frames(path: &Path, n: usize) -> Option<Vec<Vec<Point3>>> {
    let b = std::fs::read(path).ok()?;
    let fl: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    Some(fl.chunks_exact(n * 3).map(|f| f.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect()).collect())
}

fn make_scene(dir: &Path, name: &str, hlab: Option<&Path>) {
    let (scene, col_frames) = match name {
        "hlab_skirt" => {
            // An hlab character (read from `--hlab <glb>`, never committed)
            // in its base layer, and a skirt cut here. Y up, facing +Z.
            let glb = std::fs::read(hlab.expect("hlab_skirt needs --hlab <glb>")).unwrap();
            let body = HlabBody::load(&glb, &HLAB_PARTS).unwrap();
            let waist = body.joint("mixamorig:Hips").unwrap()[1] + 0.05;
            let knee = body.joint("mixamorig:LeftLeg").unwrap()[1];
            let (cv, cf, pins) = skirt_for(&body.verts, &body.trunk_and_legs(), waist, knee, 0.012, 64, 24);
            let frames = SETTLE + POSE;
            // A stride: the thighs swing up to 25° forward and back (local
            // X turns a thigh forward), in opposite phase.
            let col: Vec<Vec<Point3>> = (0..=frames)
                .map(|f| {
                    if f <= SETTLE {
                        body.verts.clone()
                    } else {
                        let a = 25.0 * (2.0 * std::f32::consts::PI * (f - SETTLE) as f32 / POSE as f32).sin();
                        body.pose(&[("mixamorig:LeftUpLeg", [1.0, 0.0, 0.0], a), ("mixamorig:RightUpLeg", [1.0, 0.0, 0.0], -a)])
                    }
                })
                .collect();
            (
                json!({
                    "name": name,
                    "frames": frames,
                    "fps": 24.0,
                    "gravity": [0.0, -9.81, 0.0],
                    "density": 0.15,
                    "thickness": 0.005,
                    "blender": {"quality": 5, "vertex_mass": 0.3, "collider_thickness_outer": 0.001},
                    "cloth": {"verts": cv, "faces": cf},
                    "pins": pins,
                    "collider": {"faces": body.tris, "verts": col[0].len(), "parts": HLAB_PARTS, "shell": body.part.iter().map(|&k| k == 1).collect::<Vec<_>>()},
                    "note": "hlab data: never commit this scene. collider.bin: the collider's vertices at frames 0..=frames (float32 LE)",
                }),
                col,
            )
        }
        "dog_coat" => {
            let dog = Dog::new();
            let (cv, cf, pins) = dog_coat(0.19, 0.58, 64, 32);
            let frames = SETTLE + POSE;
            let col: Vec<Vec<Point3>> = (0..=frames)
                .map(|f| if f <= SETTLE { dog.verts.clone() } else { dog.pose(trot(f - SETTLE, POSE, 25f32.to_radians())) })
                .collect();
            (
                json!({
                    "name": name,
                    "frames": frames,
                    "fps": 24.0,
                    "gravity": [0.0, 0.0, -9.81],
                    "density": 0.15,
                    "thickness": 0.005,
                    "blender": {"quality": 5, "vertex_mass": 0.3, "collider_thickness_outer": 0.001},
                    "cloth": {"verts": cv, "faces": cf},
                    "pins": pins,
                    "collider": {"faces": dog.tris, "verts": col[0].len()},
                    "note": "collider.bin: the collider's vertices at frames 0..=frames (float32 LE)",
                }),
                col,
            )
        }
        _ => panic!("unknown scene {name}"),
    };
    let d = dir.join(name);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    write_frames(&d.join("collider.bin"), &col_frames);
}

fn load(dir: &Path, name: &str) -> Scene {
    let path = dir.join(name).join("scene.json");
    let p: Value = serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).unwrap();
    let pts = |v: &Value| -> Vec<Point3> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|q| {
                let a = q.as_array().unwrap();
                [0, 1, 2].map(|k| a[k].as_f64().unwrap() as f32)
            })
            .collect()
    };
    let faces = |v: &Value| -> Vec<Vec<u32>> {
        v.as_array().unwrap().iter().map(|f| f.as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u32).collect()).collect()
    };
    let frames = p["frames"].as_u64().unwrap() as usize;
    let nc = p["collider"]["verts"].as_u64().unwrap() as usize;
    let col = read_frames(&dir.join(name).join("collider.bin"), nc).expect("collider.bin");
    assert_eq!(col.len(), frames + 1, "collider.bin has every frame");
    Scene {
        name: name.into(),
        frames,
        fps: p["fps"].as_f64().unwrap() as f32,
        cloth_v: pts(&p["cloth"]["verts"]),
        cloth_f: faces(&p["cloth"]["faces"]),
        col_f: faces(&p["collider"]["faces"]).into_iter().map(|f| [f[0], f[1], f[2]]).collect(),
        col,
        pins: p["pins"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u32).collect(),
        shell: p["collider"]["shell"].as_array().map_or(Vec::new(), |a| a.iter().map(|x| x.as_bool().unwrap()).collect()),
        p,
    }
}

/// Our options: the shared setup plus Blender's default cloth in our units
/// (as `cloth-moving`: bend = ρ·|g|·0.022·0.5·h³/m, shear = 4.3·ρ·1610·h/m).
fn options(s: &Scene, cloth: &Mesh) -> ClothOptions {
    let p = &s.p;
    let mut o = ClothOptions::default();
    o.gravity = [0, 1, 2].map(|k| p["gravity"][k].as_f64().unwrap() as f32);
    o.density = p["density"].as_f64().unwrap() as f32;
    o.thickness = p["thickness"].as_f64().unwrap() as f32;
    o.fps = s.fps;
    let m = p["blender"]["vertex_mass"].as_f64().unwrap();
    let (mut sum, mut n) = (0.0f64, 0usize);
    for e in cloth.edges() {
        let (a, b) = cloth.edge_vertices(e);
        sum += length(sub(cloth.position(b), cloth.position(a))) as f64;
        n += 1;
    }
    let h = sum / n as f64;
    let rho = o.density as f64;
    o.bend = (rho * 9.81 * 0.022 * 0.5 * h.powi(3) / m) as f32;
    o.shear = (rho * 1610.0 * h / m * 4.3) as f32;
    o
}

fn run_ours(dir: &Path, s: &Scene) {
    let rss0 = peak_rss_mib();
    let cloth = Mesh::from_polygons(&s.cloth_v, &s.cloth_f).unwrap();
    let opts = options(s, &cloth);
    let t0 = Instant::now();
    let mut col = vec![ClothCollider::from_triangles_moving(s.col[0].clone(), s.col_f.clone()).unwrap()];
    let mut sim = ClothSim::new(&cloth, &s.pins, &opts).unwrap();
    let setup_ms = t0.elapsed().as_secs_f64() * 1e3;
    let mut frames = vec![sim.positions().to_vec()];
    let mut frame_ms = Vec::new();
    for f in 1..=s.frames {
        let t = Instant::now();
        let pose = (s.col[f] != s.col[f - 1]).then_some(s.col[f].as_slice());
        sim.step_frame_moving(&mut col, &[pose]).unwrap();
        frame_ms.push(t.elapsed().as_secs_f64() * 1e3);
        frames.push(sim.positions().to_vec());
    }
    let total: f64 = frame_ms.iter().sum();
    let rss = peak_rss_mib();
    let out = dir.join(&s.name).join("ours");
    std::fs::create_dir_all(&out).unwrap();
    write_frames(&out.join("frames.bin"), &frames);
    std::fs::write(
        out.join("result.json"),
        serde_json::to_vec_pretty(&json!({
            "impl": format!("meshforge ClothSim::step_frame_moving ({} substeps, bend {:.3e}, shear {:.2}, thickness {} m, self-collision off)", opts.substeps, opts.bend, opts.shear, opts.thickness),
            "setup_ms": setup_ms,
            "frames_ms": total,
            "frame_ms": frame_ms,
            "threads": rayon::current_num_threads(),
            "rss_before_mib": rss0,
            "peak_rss_mib": rss,
        }))
        .unwrap(),
    )
    .unwrap();
    println!("{}: ours {:.1} ms ({} frames), peak RSS {:.1} MiB", s.name, total, s.frames, rss.unwrap_or(f64::NAN));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: cloth-garment scenes|run|measure <dir> [--threads N] [--scene S]");
        std::process::exit(2);
    }
    let dir = PathBuf::from(&args[2]);
    let opt = |k: &str| args.iter().position(|a| a == k).map(|i| args[i + 1].clone());
    if let Some(n) = opt("--threads") {
        rayon::ThreadPoolBuilder::new().num_threads(n.parse().unwrap()).build_global().unwrap();
    }
    let only = opt("--scene");
    let scenes: Vec<&str> = SCENES.into_iter().filter(|n| only.as_deref().is_none_or(|o| o == *n)).collect();
    if scenes.is_empty() {
        eprintln!("no scene {only:?}");
        std::process::exit(2);
    }
    match args[1].as_str() {
        "probe-hlab" => {
            use meshforge_bench::garment::{is_closed, HlabBody};
            let glb = std::fs::read(&args[2]).unwrap();
            let b = HlabBody::load(&glb, &["skin", "clothes"]).unwrap();
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for p in &b.verts { for k in 0..3 { lo[k] = lo[k].min(p[k]); hi[k] = hi[k].max(p[k]); } }
            println!("verts {} tris {} (skin {}, clothes {}) bbox {lo:?} {hi:?}", b.verts.len(), b.tris.len(), b.part.iter().filter(|&&k| k == 0).count(), b.part.iter().filter(|&&k| k == 1).count());
            let skin: Vec<[u32; 3]> = b.tris.iter().zip(&b.part).filter(|q| *q.1 == 0).map(|q| *q.0).collect();
            println!("skin closed {} all closed {}", is_closed(&skin), is_closed(&b.tris));
            for n in ["mixamorig:Hips", "mixamorig:Spine", "mixamorig:LeftUpLeg", "mixamorig:LeftLeg", "mixamorig:LeftFoot", "mixamorig:RightUpLeg"] {
                println!("{n} {:?}", b.joint(n));
            }
            for ax in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
                let p = b.pose(&[("mixamorig:LeftUpLeg", ax, 30.0)]);
                // The lowest vertex on the left side (foot) moves where?
                let foot = (0..b.verts.len()).filter(|&i| b.verts[i][0] > 0.0).min_by(|&i, &j| b.verts[i][1].total_cmp(&b.verts[j][1])).unwrap();
                println!("LeftUpLeg {ax:?} 30deg: foot {:?} -> {:?}", b.verts[foot], p[foot]);
            }
            println!("bones {}", b.skel.bones.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(" "));
        }
        "scenes" => {
            // hlab_skirt only with --hlab <glb> (hlab data stays out of the repo).
            let hlab = opt("--hlab").map(PathBuf::from);
            for name in scenes {
                if name == "hlab_skirt" && hlab.is_none() {
                    continue;
                }
                make_scene(&dir, name, hlab.as_deref());
            }
        }
        "run" => {
            for name in scenes.into_iter().filter(|n| dir.join(n).join("scene.json").exists()) {
                run_ours(&dir, &load(&dir, name));
            }
        }
        "measure" => {
            let mut ok = true;
            let mut out = Vec::new();
            println!("| scene | side | inside, most (winding / signed dist.) | inside, last | deepest (mm), most / last | max strain %, most / last | self-x, most / last | time (ms) | peak RSS (MiB) |");
            println!("|---|---|---|---|---|---|---|---|---|");
            for name in scenes.into_iter().filter(|n| dir.join(n).join("scene.json").exists()) {
                let s = load(&dir, name);
                // The posed collider itself: crossing face pairs (a body
                // that folds into itself makes inside ambiguous there).
                let col_faces: Vec<Vec<u32>> = s.col_f.iter().map(|t| t.to_vec()).collect();
                match Mesh::from_polygons(&s.col[0], &col_faces) {
                    Ok(mut cm) => {
                        let col_x: Vec<usize> = s.col.iter().map(|p| {
                            cm.positions_mut().copy_from_slice(p);
                            meshforge::ops::self_intersections(&cm, 1 << 20).count
                        }).collect();
                        let worst = col_x.iter().enumerate().max_by_key(|q| *q.1).map(|q| (q.0, *q.1)).unwrap();
                        eprintln!("{name}: collider self-crossings: most {} (frame {}), frame 0: {}", worst.1, worst.0, col_x[0]);
                    }
                    Err(e) => eprintln!("{name}: collider is not one mesh ({e:?}); no self-crossing count"),
                }
                let mut sides: Vec<String> = std::fs::read_dir(dir.join(name))
                    .unwrap()
                    .filter_map(|e| e.ok())
                    .filter(|e| e.path().is_dir())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                sides.sort();
                if !sides.iter().any(|x| x == "ours") || !sides.iter().any(|x| x.starts_with("blender")) {
                    eprintln!("{name}: missing a side ({sides:?})");
                    ok = false;
                }
                for side in sides {
                    let d = dir.join(name).join(&side);
                    let (Some(frames), Some(res)) = (
                        read_frames(&d.join("frames.bin"), s.cloth_v.len()),
                        std::fs::read(d.join("result.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()),
                    ) else {
                        eprintln!("{name}/{side}: unreadable");
                        ok = false;
                        continue;
                    };
                    if frames.len() != s.frames + 1 {
                        eprintln!("{name}/{side}: {} frames, expected {}", frames.len(), s.frames + 1);
                        ok = false;
                        continue;
                    }
                    let m = measure_frames(&s.cloth_v, &s.cloth_f, &frames, &s.col_f, &s.shell, &s.col, 3);
                    let last = m.last().unwrap();
                    let most = |f: &dyn Fn(&meshforge_bench::garment::GarmentFrame) -> f64| m.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
                    let ins = most(&|g| g.inside as f64);
                    let ins_sd = m.iter().filter_map(|g| g.inside_sd).max();
                    let depth = most(&|g| g.depth as f64);
                    let strain = most(&|g| g.max_strain as f64);
                    let sx = m.iter().filter_map(|g| g.self_x).max().unwrap_or(0);
                    let ins_layer = m.iter().filter_map(|g| g.inside_layer).max();
                    let sd_txt = match (ins_sd, ins_layer) {
                        (Some(v), _) => v.to_string(),
                        (None, Some(l)) => format!("through clothes {l}"),
                        _ => "-".into(),
                    };
                    let ms = res["frames_ms"].as_f64().unwrap_or(f64::NAN);
                    let rss = res["peak_rss_mib"].as_f64().unwrap_or(f64::NAN);
                    println!(
                        "| {name} | {side} | {ins} / {sd_txt} | {} / {} | {:.2} / {:.2} | {:.2} / {:.2} | {sx} / {} | {ms:.1} | {rss:.1} |",
                        last.inside,
                        last.inside_sd.map_or("-".into(), |v| v.to_string()),
                        depth * 1e3,
                        last.depth * 1e3,
                        strain * 100.0,
                        last.max_strain * 100.0,
                        last.self_x.unwrap_or(0),
                    );
                    out.push(json!({
                        "scene": name, "side": side,
                        "inside_most": ins, "inside_sd_most": ins_sd, "inside_layer_most": ins_layer, "inside_last": last.inside, "inside_sd_last": last.inside_sd,
                        "depth_most_m": depth, "depth_last_m": last.depth,
                        "max_strain_most": strain, "max_strain_last": last.max_strain,
                        "self_x_most": sx, "self_x_last": last.self_x,
                        "inside_per_frame": m.iter().map(|g| g.inside).collect::<Vec<_>>(),
                        "ms": ms, "peak_rss_mib": rss, "rss_before_mib": res["rss_before_mib"],
                    }));
                }
            }
            std::fs::write(dir.join("measure.json"), serde_json::to_vec_pretty(&out).unwrap()).unwrap();
            if !ok {
                std::process::exit(1);
            }
        }
        other => {
            eprintln!("unknown mode {other}");
            std::process::exit(2);
        }
    }
}
