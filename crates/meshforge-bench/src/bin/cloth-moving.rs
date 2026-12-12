//! Cloth on moving colliders, ours against Blender's (README "Cloth on
//! moving colliders"). Two scenes, Z up like the board's cloth rows:
//!
//! - `ball_curtain`: a 0.8 m curtain (30 x 30 quads) pinned along its top
//!   edge; a 10 cm ball 0.3 m behind it waits 12 frames, then moves at
//!   4 m/s (17 cm a frame, more than its radius) until its centre is 5 cm
//!   past the curtain's plane, and stops: it pushes the curtain about as
//!   far as the cloth can give (pushed further, a pinned curtain that can
//!   stretch only so much must let the ball through on any solver).
//! - `skirt_turn`: a tube skirt (32 x 16 quads, radius 0.16) pinned by its
//!   top ring to a capped cylinder body (radius 0.15) that waits 6 frames,
//!   then turns at 180°/s about Z while moving 0.6 m/s along X.
//!
//! The colliders move rigidly (an angle about Z and a translation per
//! frame, written to the scene file), so both sides see the same surface:
//! ours from `step_frame_moving` with the posed vertices, Blender's from
//! keyframed object transforms (the skirt parented to the body, so its
//! pinned vertices follow it).
//!
//! ```sh
//! cloth-moving scenes <dir>             # writes <dir>/<scene>/scene.json
//! cloth-moving run <dir> [--threads N]  # ours: <dir>/<scene>/ours/{frames.bin,result.json}
//! blender -b --python bench-blender/cloth_moving.py -- <dir> blender_cq2 2   # Blender's
//! cloth-moving measure <dir>            # the table; exits 1 if a side is missing
//! ```
//!
//! Measured on every side with the same code:
//! - inside: the most cloth vertices inside the collider at a frame's end
//!   (cloth caught in it), and the deepest of them (mm);
//! - behind (the ball): the most cloth vertices in the ball's shadow behind
//!   it and off its surface (in its own frame: behind its centre along its
//!   motion, within its radius of the axis, more than two thicknesses from
//!   its surface): cloth the ball passed through, which can only get there
//!   through it (cloth draped over the ball's back in contact, or sliding
//!   around it, is not counted);
//! - crossings (diagnostic, not a verdict): (vertex, frame) pairs whose
//!   straight path from the previous frame, in the collider's own frame,
//!   crosses its surface. Cloth sliding around a curved surface in contact
//!   crosses it on the chord too, so this counts more than tunnelling;
//! - self-x: crossing face pairs of the cloth (most over the frames);
//! - pin drift: the largest distance of a pinned vertex from its place on
//!   the body (its closest point at frame 0, barycentric, carried along);
//! - time: the frames' wall time.

use meshforge::math::{add, cross, dot, length, normalize, scale, sub, Point3};
use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim};
use meshforge::ops::self_intersections;
use meshforge::weights::bvh::Bvh;
use meshforge::Mesh;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Instant;

const SCENES: [&str; 2] = ["ball_curtain", "skirt_turn"];

struct Scene {
    name: String,
    frames: usize,
    fps: f32,
    cloth_v: Vec<Point3>,
    cloth_f: Vec<Vec<u32>>,
    col_v: Vec<Point3>,
    col_f: Vec<Vec<u32>>,
    pins: Vec<u32>,
    pin_to_body: bool,
    /// Per frame 0..=frames: angle about Z (radians) and translation.
    motion: Vec<[f32; 4]>,
    /// The ball's motion direction and radius (its shadow), if any.
    shadow: Option<(Point3, f32)>,
    p: Value,
}

fn rz(p: Point3, m: &[f32; 4]) -> Point3 {
    let (s, c) = (m[0].sin(), m[0].cos());
    [c * p[0] - s * p[1] + m[1], s * p[0] + c * p[1] + m[2], p[2] + m[3]]
}

/// The inverse of [`rz`]: world to the collider's own frame.
fn rz_inv(p: Point3, m: &[f32; 4]) -> Point3 {
    let q = [p[0] - m[1], p[1] - m[2], p[2] - m[3]];
    let (s, c) = (m[0].sin(), m[0].cos());
    [c * q[0] + s * q[1], -s * q[0] + c * q[1], q[2]]
}

fn grid_curtain(n: u32, size: f32, top: f32) -> (Vec<Point3>, Vec<Vec<u32>>) {
    let w = n + 1;
    let mut v = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            v.push([-0.5 * size + size * i as f32 / n as f32, 0.0, top - size * j as f32 / n as f32]);
        }
    }
    let mut f = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            f.push(vec![a, a + w, a + w + 1, a + 1]);
        }
    }
    (v, f)
}

fn tube(r: f32, top: f32, len: f32, seg: u32, rings: u32) -> (Vec<Point3>, Vec<Vec<u32>>) {
    let mut v = Vec::new();
    for j in 0..=rings {
        let z = top - len * j as f32 / rings as f32;
        for s in 0..seg {
            let t = std::f32::consts::TAU * s as f32 / seg as f32;
            v.push([r * t.cos(), r * t.sin(), z]);
        }
    }
    let mut f = Vec::new();
    for j in 0..rings {
        for s in 0..seg {
            let a = j * seg + s;
            let b = j * seg + (s + 1) % seg;
            f.push(vec![a, b, b + seg, a + seg]);
        }
    }
    (v, f)
}

fn mesh_parts(m: &Mesh) -> (Vec<Point3>, Vec<Vec<u32>>) {
    let v = m.positions().to_vec();
    let f = m.faces().map(|f| m.face_vertices(f).map(|v| v.raw()).collect()).collect();
    (v, f)
}

/// Y-up primitive to Z-up (x, y, z) -> (x, -z, y).
fn z_up(v: &mut [Point3]) {
    for p in v {
        *p = [p[0], -p[2], p[1]];
    }
}

fn make_scene(name: &str) -> Value {
    let (frames, cloth, col, pins, pin_to, motion): (usize, _, _, Vec<u32>, bool, Vec<[f32; 4]>) = match name {
        "ball_curtain" => {
            let (cv, cf) = grid_curtain(30, 0.8, 1.0);
            let (mut bv, bf) = mesh_parts(&Mesh::uv_sphere(0.1, 32, 16));
            z_up(&mut bv);
            let frames = 30;
            let motion = (0..=frames)
                .map(|f| {
                    let y = if f < 12 { -0.3 } else { (-0.3 + 4.0 * (f - 11) as f32 / 24.0).min(0.05) };
                    [0.0, 0.0, y, 0.6]
                })
                .collect();
            (frames, (cv, cf), (bv, bf), (0..=30).collect(), false, motion)
        }
        "skirt_turn" => {
            let (sv, sf) = tube(0.16, 0.3, 0.4, 32, 16);
            let (mut bv, bf) = mesh_parts(&Mesh::cylinder(0.15, 0.8, 32, true));
            z_up(&mut bv);
            let frames = 54;
            let motion = (0..=frames)
                .map(|f| {
                    let t = (f as f32 - 6.0).max(0.0) / 24.0;
                    [std::f32::consts::PI * t, 0.6 * t, 0.0, 0.0]
                })
                .collect();
            (frames, (sv, sf), (bv, bf), (0..32).collect(), true, motion)
        }
        _ => panic!("unknown scene {name}"),
    };
    json!({
        "name": name,
        "frames": frames,
        "fps": 24.0,
        "gravity": [0.0, 0.0, -9.81],
        "density": 0.15,
        "thickness": 0.005,
        "rest_speed": 0.01,
        "blender": {"quality": 5, "vertex_mass": 0.3},
        "cloth": {"verts": cloth.0, "faces": cloth.1},
        "collider": {"verts": col.0, "faces": col.1},
        "pins": pins,
        "pin_to_collider": pin_to,
        "motion": motion,
        "shadow": if name == "ball_curtain" { json!({"axis": [0.0, 1.0, 0.0], "radius": 0.1}) } else { Value::Null },
    })
}

fn load(dir: &Path, name: &str) -> Scene {
    let path = dir.join(name).join("scene.json");
    let p: Value = serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).unwrap();
    let pts = |v: &Value| -> Vec<Point3> {
        v.as_array().unwrap().iter().map(|q| {
            let a = q.as_array().unwrap();
            [0, 1, 2].map(|k| a[k].as_f64().unwrap() as f32)
        }).collect()
    };
    let faces = |v: &Value| -> Vec<Vec<u32>> {
        v.as_array().unwrap().iter().map(|f| f.as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u32).collect()).collect()
    };
    Scene {
        name: name.into(),
        frames: p["frames"].as_u64().unwrap() as usize,
        fps: p["fps"].as_f64().unwrap() as f32,
        cloth_v: pts(&p["cloth"]["verts"]),
        cloth_f: faces(&p["cloth"]["faces"]),
        col_v: pts(&p["collider"]["verts"]),
        col_f: faces(&p["collider"]["faces"]),
        pins: p["pins"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u32).collect(),
        pin_to_body: p["pin_to_collider"].as_bool().unwrap(),
        motion: p["motion"].as_array().unwrap().iter().map(|m| {
            let a = m.as_array().unwrap();
            [0, 1, 2, 3].map(|k| a[k].as_f64().unwrap() as f32)
        }).collect(),
        shadow: p["shadow"].as_object().map(|o| {
            let a = o["axis"].as_array().unwrap();
            ([0, 1, 2].map(|k| a[k].as_f64().unwrap() as f32), o["radius"].as_f64().unwrap() as f32)
        }),
        p,
    }
}

/// Our options: the shared setup plus Blender's default cloth in our units
/// (bending and shear from the board's calibration, `cloth::blender_material`
/// in the bench: bend = ρ·|g|·0.022·0.5·h³/m, shear = 4.3·ρ·1610·h/m).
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

fn run_ours(dir: &Path, s: &Scene) {
    let cloth = Mesh::from_polygons(&s.cloth_v, &s.cloth_f).unwrap();
    let body = Mesh::from_polygons(&s.col_v, &s.col_f).unwrap();
    let opts = options(s, &cloth);
    let t0 = Instant::now();
    let pose = |f: usize| -> Vec<Point3> { s.col_v.iter().map(|&p| rz(p, &s.motion[f])).collect() };
    let mut start = body.clone();
    start.positions_mut().copy_from_slice(&pose(0));
    let mut col = vec![ClothCollider::new_moving(&start).unwrap()];
    let mut sim = ClothSim::new(&cloth, &s.pins, &opts).unwrap();
    if s.pin_to_body {
        sim.bind_pins(&col[0], 0, &s.pins).unwrap();
    }
    let setup_ms = t0.elapsed().as_secs_f64() * 1e3;
    let mut frames = vec![sim.positions().to_vec()];
    let mut frame_ms = Vec::new();
    for f in 1..=s.frames {
        let t = Instant::now();
        let p = pose(f);
        sim.step_frame_moving(&mut col, &[Some(&p)]).unwrap();
        frame_ms.push(t.elapsed().as_secs_f64() * 1e3);
        frames.push(sim.positions().to_vec());
    }
    let out = dir.join(&s.name).join("ours");
    std::fs::create_dir_all(&out).unwrap();
    write_frames(&out.join("frames.bin"), &frames);
    let total: f64 = frame_ms.iter().sum();
    std::fs::write(
        out.join("result.json"),
        serde_json::to_vec_pretty(&json!({
            "impl": format!("meshforge ClothSim::step_frame_moving ({} substeps, bend {:.3e}, shear {:.2})", opts.substeps, opts.bend, opts.shear),
            "setup_ms": setup_ms,
            "frames_ms": total,
            "frame_ms": frame_ms,
            "threads": rayon::current_num_threads(),
        }))
        .unwrap(),
    )
    .unwrap();
    println!("{}: ours {:.1} ms ({} frames)", s.name, total, s.frames);
}

struct Metrics {
    behind_max: usize,
    behind_last: usize,
    tunnel: usize,
    inside_max: usize,
    /// Deepest a cloth vertex was inside the collider at a frame end (m).
    depth_max: f32,
    self_x_max: usize,
    self_x_last: usize,
    pin_drift: f32,
    ms: f64,
}

fn measure(dir: &Path, s: &Scene, side: &str) -> Option<Metrics> {
    let n = s.cloth_v.len();
    let frames = read_frames(&dir.join(&s.name).join(side).join("frames.bin"), n)?;
    let res: Value = serde_json::from_slice(&std::fs::read(dir.join(&s.name).join(side).join("result.json")).ok()?).ok()?;
    if frames.len() != s.frames + 1 {
        eprintln!("{}/{side}: {} frames, expected {}", s.name, frames.len(), s.frames + 1);
        return None;
    }
    // The collider in its own frame (it never moves there).
    let tris: Vec<[u32; 3]> = s.col_f.iter().flat_map(|f| (1..f.len() - 1).map(move |k| [f[0], f[k], f[k + 1]])).collect();
    let bvh = Bvh::new(&s.col_v, &tris);
    let rest = ClothCollider::from_triangles(s.col_v.clone(), tris.clone()).unwrap();
    let depth = |p: Point3| rest.query(p, f32::INFINITY).map_or(0.0, |h| (-h.signed_distance).max(0.0));
    let inside = |p: Point3| depth(p) > 0.0;
    let mut tunnel = 0;
    let mut inside_max = 0;
    let mut depth_max = 0.0f32;
    let (mut behind_max, mut behind_last) = (0, 0);
    for f in 1..frames.len() {
        let mut ins = 0;
        let mut behind = 0;
        for (i, (&pa, &pb)) in frames[f - 1].iter().zip(&frames[f]).enumerate().take(n) {
            if s.pins.contains(&(i as u32)) {
                continue;
            }
            let a = rz_inv(pa, &s.motion[f - 1]);
            let b = rz_inv(pb, &s.motion[f]);
            let d = depth(b);
            depth_max = depth_max.max(d);
            ins += (d > 0.0) as usize;
            if !inside(a) && bvh.intersect_any(a, sub(b, a), 0.0, 1.0) {
                tunnel += 1;
            }
            if let Some((axis, r)) = s.shadow {
                let along = dot(b, axis);
                let off = sub(b, scale(axis, along));
                let th = s.p["thickness"].as_f64().unwrap() as f32;
                if along < 0.0 && dot(off, off) < r * r && length(b) > r + 2.0 * th {
                    behind += 1;
                }
            }
        }
        inside_max = inside_max.max(ins);
        behind_max = behind_max.max(behind);
        behind_last = behind;
    }
    // Self-intersections of the cloth over the frames (every 3rd and the last).
    let mut cloth = Mesh::from_polygons(&s.cloth_v, &s.cloth_f).unwrap();
    let mut self_x_max = 0;
    let mut self_x_last = 0;
    for f in (0..frames.len()).filter(|f| f % 3 == 0 || *f == frames.len() - 1) {
        cloth.positions_mut().copy_from_slice(&frames[f]);
        let c = self_intersections(&cloth, 1 << 20).count;
        self_x_max = self_x_max.max(c);
        if f == frames.len() - 1 {
            self_x_last = c;
        }
    }
    // Pin drift against a barycentric binding at frame 0, on the posed
    // collider (rigid: the binding in the collider's own frame).
    let mut pin_drift = 0.0f32;
    if s.pin_to_body {
        for &v in &s.pins {
            let p0 = rz_inv(frames[0][v as usize], &s.motion[0]);
            let h = bvh.closest_point(p0, f32::INFINITY).unwrap();
            let t = tris[h.tri as usize].map(|i| s.col_v[i as usize]);
            let frame = |q: [Point3; 3]| {
                let o = add(scale(q[0], h.bary[0]), add(scale(q[1], h.bary[1]), scale(q[2], h.bary[2])));
                let e1 = normalize(sub(q[1], q[0]));
                let nn = normalize(cross(sub(q[1], q[0]), sub(q[2], q[0])));
                (o, e1, nn, cross(nn, e1))
            };
            let (o, e1, nn, e2) = frame(t);
            let d = sub(p0, o);
            let off = [dot(d, e1), dot(d, nn), dot(d, e2)];
            for (f, fr) in frames.iter().enumerate() {
                let q = t.map(|p| rz(p, &s.motion[f]));
                let (o, e1, nn, e2) = frame(q);
                let target = add(o, add(scale(e1, off[0]), add(scale(nn, off[1]), scale(e2, off[2]))));
                pin_drift = pin_drift.max(length(sub(fr[v as usize], target)));
            }
        }
    }
    Some(Metrics {
        behind_max,
        behind_last,
        tunnel,
        inside_max,
        depth_max,
        self_x_max,
        self_x_last,
        pin_drift,
        ms: res["frames_ms"].as_f64().unwrap_or(f64::NAN),
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: cloth-moving scenes|run|measure <dir> [--threads N]");
        std::process::exit(2);
    }
    let dir = PathBuf::from(&args[2]);
    if let Some(i) = args.iter().position(|a| a == "--threads") {
        let n: usize = args[i + 1].parse().unwrap();
        rayon::ThreadPoolBuilder::new().num_threads(n).build_global().unwrap();
    }
    match args[1].as_str() {
        "scenes" => {
            for name in SCENES {
                let d = dir.join(name);
                std::fs::create_dir_all(&d).unwrap();
                std::fs::write(d.join("scene.json"), serde_json::to_vec(&make_scene(name)).unwrap()).unwrap();
            }
        }
        "run" => {
            // CLOTH_MOVING_SCENE=<name> runs one scene (profiling).
            let only = std::env::var("CLOTH_MOVING_SCENE").ok();
            for name in SCENES.into_iter().filter(|n| only.as_deref().is_none_or(|o| o == *n)) {
                run_ours(&dir, &load(&dir, name));
            }
        }
        "measure" => {
            let mut ok = true;
            let mut out = Vec::new();
            println!("| scene | side | most inside at a frame end | deepest inside (mm) | behind the ball (most / last) | self-x (most / last) | pin drift (mm) | time (ms) | path crossings (diag.) |");
            println!("|---|---|---|---|---|---|---|---|---|");
            for name in SCENES {
                let s = load(&dir, name);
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
                    match measure(&dir, &s, &side) {
                        Some(m) => {
                            let behind = if s.shadow.is_some() { format!("{} / {}", m.behind_max, m.behind_last) } else { "-".into() };
                            println!(
                                "| {name} | {side} | {} | {:.2} | {behind} | {} / {} | {:.3} | {:.1} | {} |",
                                m.inside_max, m.depth_max * 1e3, m.self_x_max, m.self_x_last, m.pin_drift * 1e3, m.ms, m.tunnel
                            );
                            out.push(json!({"scene": name, "side": side, "crossings": m.tunnel, "inside_max": m.inside_max, "depth_max_m": m.depth_max,
                                "behind_max": m.behind_max, "behind_last": m.behind_last,
                                "self_x_max": m.self_x_max, "self_x_last": m.self_x_last, "pin_drift_m": m.pin_drift, "ms": m.ms}));
                        }
                        None => {
                            eprintln!("{name}/{side}: unreadable");
                            ok = false;
                        }
                    }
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
