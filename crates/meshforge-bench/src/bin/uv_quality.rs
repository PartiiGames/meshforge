//! UV unwrap quality: meshforge vs Blender on the same inputs.
//!
//! ```sh
//! # 1. write the generated inputs (OBJ, positions + faces only)
//! target/release/uv_quality --dir /tmp/uvq --write-inputs
//! # 2. let Blender unwrap them (bench-blender/uv_quality.py writes blender_uvs.json)
//! Blender -b --factory-startup --python bench-blender/uv_quality.py -- --dir /tmp/uvq
//! # 3. measure both with the same metric code (meshforge::uv::metrics)
//! target/release/uv_quality --dir /tmp/uvq [--blender /tmp/uvq/blender_uvs.json] [--threads 4]
//! ```
//!
//! The CC0 MakeHuman body is read straight from
//! `testdata/cc0/makehuman/body_game.obj` by both sides (it is never written
//! out). Results are numbers only; no image of the body is produced.

use meshforge::attr::{AttrDomain, AttrKind};
use meshforge::uv::{measure, unwrap, ChartMode, UnwrapOptions, UvMetrics, UvQuality};
use meshforge::{FaceId, Mesh, Point3};
use serde_json::{json, Value};
use std::time::Instant;

const BODY: &str = "testdata/cc0/makehuman/body_game.obj";

struct Poly {
    pos: Vec<Point3>,
    faces: Vec<Vec<u32>>,
}

fn uv_sphere(s: u32, r: u32) -> Poly {
    use std::f64::consts::PI;
    let mut pos = vec![[0.0, 0.0, 1.0]];
    for k in 1..r {
        let th = PI * k as f64 / r as f64;
        for j in 0..s {
            let ph = 2.0 * PI * j as f64 / s as f64;
            pos.push([
                (th.sin() * ph.cos()) as f32,
                (th.sin() * ph.sin()) as f32,
                th.cos() as f32,
            ]);
        }
    }
    pos.push([0.0, 0.0, -1.0]);
    let south = 1 + s * (r - 1);
    let rv = |k: u32, j: u32| 1 + (k - 1) * s + (j % s);
    let mut faces = Vec::new();
    for j in 0..s {
        faces.push(vec![0, rv(1, j), rv(1, j + 1)]);
    }
    for k in 1..r - 1 {
        for j in 0..s {
            faces.push(vec![rv(k, j), rv(k + 1, j), rv(k + 1, j + 1), rv(k, j + 1)]);
        }
    }
    for j in 0..s {
        faces.push(vec![south, rv(r - 1, j + 1), rv(r - 1, j)]);
    }
    Poly { pos, faces }
}

fn cylinder(seg: u32, rows: u32, radius: f64, height: f64) -> Poly {
    use std::f64::consts::PI;
    let mut pos = Vec::new();
    for i in 0..=rows {
        let z = -height / 2.0 + height * i as f64 / rows as f64;
        for j in 0..seg {
            let a = 2.0 * PI * j as f64 / seg as f64;
            pos.push([
                (radius * a.cos()) as f32,
                (radius * a.sin()) as f32,
                z as f32,
            ]);
        }
    }
    let v = |i: u32, j: u32| i * seg + (j % seg);
    let mut faces = Vec::new();
    for i in 0..rows {
        for j in 0..seg {
            faces.push(vec![v(i, j), v(i, j + 1), v(i + 1, j + 1), v(i + 1, j)]);
        }
    }
    let bot = pos.len() as u32;
    pos.push([0.0, 0.0, (-height / 2.0) as f32]);
    let top = pos.len() as u32;
    pos.push([0.0, 0.0, (height / 2.0) as f32]);
    for j in 0..seg {
        faces.push(vec![bot, v(0, j + 1), v(0, j)]);
        faces.push(vec![top, v(rows, j), v(rows, j + 1)]);
    }
    Poly { pos, faces }
}

fn torus(n: u32, m: u32, big: f64, small: f64) -> Poly {
    use std::f64::consts::PI;
    let mut pos = Vec::new();
    for i in 0..n {
        let a = 2.0 * PI * i as f64 / n as f64;
        for j in 0..m {
            let b = 2.0 * PI * j as f64 / m as f64;
            let r = big + small * b.cos();
            pos.push([
                (r * a.cos()) as f32,
                (r * a.sin()) as f32,
                (small * b.sin()) as f32,
            ]);
        }
    }
    let v = |i: u32, j: u32| (i % n) * m + (j % m);
    let mut faces = Vec::new();
    for i in 0..n {
        for j in 0..m {
            faces.push(vec![v(i, j), v(i + 1, j), v(i + 1, j + 1), v(i, j + 1)]);
        }
    }
    Poly { pos, faces }
}

/// Cube with a 3x3 grid per side, a two-step boss on top, a side boss and a pocket.
fn mechanical() -> Poly {
    use meshforge::ops::{extrude_faces, loop_cut};
    let mut m = Mesh::cube(2.0);
    for axis in 0..3 {
        let e = m
            .edges()
            .find(|&e| {
                let (a, b) = m.edge_vertices(e);
                let (p, q) = (m.position(a), m.position(b));
                (0..3).all(|k| (k == axis) == ((p[k] - q[k]).abs() > 1e-6))
            })
            .expect("axis edge");
        loop_cut(&mut m, e, 2, 0.5).expect("loop cut");
    }
    let find = |m: &Mesh, c: [f32; 3]| -> FaceId {
        m.faces()
            .min_by(|&a, &b| {
                let d = |f| {
                    let p = m.face_centroid(f);
                    (0..3).map(|k| (p[k] - c[k]).powi(2)).sum::<f32>()
                };
                d(a).total_cmp(&d(b))
            })
            .unwrap()
    };
    let top = find(&m, [0.0, 1.0, 0.0]);
    let r = extrude_faces(&mut m, &[top], 0.8).unwrap();
    extrude_faces(&mut m, &r.top_faces, 0.3).unwrap();
    let side = find(&m, [1.0, 0.0, 0.0]);
    extrude_faces(&mut m, &[side], 0.5).unwrap();
    let front = find(&m, [0.0, 0.0, 1.0]);
    extrude_faces(&mut m, &[front], -0.4).unwrap();
    m.compact();
    let pos = m.positions().to_vec();
    let faces = m
        .faces()
        .map(|f| m.face_vertices(f).map(|v| v.raw()).collect())
        .collect();
    Poly { pos, faces }
}

fn parse_obj(text: &str) -> Poly {
    let mut pos = Vec::new();
    let mut faces = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                let c: Vec<f32> = it.take(3).map(|x| x.parse().unwrap()).collect();
                pos.push([c[0], c[1], c[2]]);
            }
            Some("f") => {
                faces.push(
                    it.map(|t| t.split('/').next().unwrap().parse::<i64>().unwrap())
                        .map(|i| if i < 0 { pos.len() as i64 + i } else { i - 1 } as u32)
                        .collect(),
                );
            }
            _ => {}
        }
    }
    Poly { pos, faces }
}

fn write_obj(p: &Poly) -> String {
    let mut s = String::new();
    for v in &p.pos {
        s += &format!("v {} {} {}\n", v[0], v[1], v[2]);
    }
    for f in &p.faces {
        s += "f";
        for i in f {
            s += &format!(" {}", i + 1);
        }
        s += "\n";
    }
    s
}

/// Mesh plus, per flattened input corner, the half-edge holding it.
fn build(p: &Poly) -> (Mesh, Vec<u32>) {
    let mut corners = Vec::new();
    let mut offsets = vec![0u32];
    for f in &p.faces {
        corners.extend_from_slice(f);
        offsets.push(corners.len() as u32);
    }
    let (m, rep) = Mesh::from_flat_polygons(&p.pos, &corners, &offsets).expect("valid input");
    let mut he_of_corner = vec![u32::MAX; corners.len()];
    for (h, &c) in rep.corner_origin.iter().enumerate() {
        if c != u32::MAX {
            he_of_corner[c as usize] = h as u32;
        }
    }
    (m, he_of_corner)
}

fn row(name: &str, method: &str, m: &UvMetrics, ms: f64) -> Value {
    let rel_seam = m.seam_length / m.surface_area.sqrt();
    println!(
        "| {name} | {method} | {} | {:.4} | {:.2} | {:.2} | {:.2} | {:.3} | {} | {:.1}% | {:.2} | {:.2}% | {:.1} |",
        m.charts,
        m.l2_stretch,
        m.max_stretch,
        m.p99_stretch,
        m.angle_distortion_deg,
        m.conformal_mean,
        m.flipped,
        100.0 * m.pack_efficiency,
        rel_seam,
        100.0 * m.overlap,
        ms
    );
    json!({
        "input": name, "method": method, "charts": m.charts, "l2_stretch": m.l2_stretch,
        "max_stretch": m.max_stretch, "p99_stretch": m.p99_stretch,
        "angle_distortion_deg": m.angle_distortion_deg, "conformal_mean": m.conformal_mean,
        "flipped": m.flipped, "uv_degenerate": m.uv_degenerate, "pack_efficiency": m.pack_efficiency,
        "seam_length": m.seam_length, "seam_length_rel": rel_seam, "overlap": m.overlap,
        "out_of_bounds": m.out_of_bounds, "time_ms": ms, "triangles": m.triangles,
    })
}

/// UV layout as SVG (never used for the body).
fn svg(m: &Mesh) -> String {
    let uv = m
        .attr(AttrDomain::Corner, "uv0")
        .unwrap()
        .as_vec2()
        .unwrap();
    let mut s = String::from("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1000 1000' width='1000' height='1000'><rect width='1000' height='1000' fill='white'/>");
    for t in m.triangulate() {
        let f = m.face(t[0]).unwrap().raw();
        let col = format!("hsl({},60%,60%)", (f.wrapping_mul(2654435761) >> 8) % 360);
        let _ = col;
        s += "<polygon fill='#7ab' stroke='#246' stroke-width='0.3' points='";
        for h in t {
            let p = uv[h.index()];
            s += &format!("{:.2},{:.2} ", p[0] * 1000.0, p[1] * 1000.0);
        }
        s += "'/>";
    }
    s + "</svg>"
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let get = |k: &str| {
        args.iter()
            .position(|a| a == k)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let dir = get("--dir").unwrap_or_else(|| "uvq".into());
    let threads: usize = get("--threads").and_then(|t| t.parse().ok()).unwrap_or(4);
    let repeat: usize = get("--repeat").and_then(|t| t.parse().ok()).unwrap_or(3);
    let only = get("--only");
    let margin: f32 = get("--margin")
        .and_then(|t| t.parse().ok())
        .unwrap_or(0.005);
    let dev: Option<f32> = get("--deviation").and_then(|t| t.parse().ok());
    // `--method auto|project|both` (default both: every input runs each).
    let method = get("--method").unwrap_or_else(|| "both".into());
    let methods: Vec<&str> = match method.as_str() {
        "auto" => vec!["auto"],
        "project" => vec!["project"],
        "both" => vec!["auto", "project"],
        m => panic!("--method {m}: expected auto, project or both"),
    };
    let angle: Option<f32> = get("--angle").and_then(|t| t.parse().ok());
    // `--quality high`: UvQuality::High (default: standard).
    let high = get("--quality").as_deref() == Some("high");
    std::fs::create_dir_all(&dir).unwrap();
    let body_path = get("--body").unwrap_or_else(|| BODY.into());
    let obj = |p: &str| parse_obj(&std::fs::read_to_string(p).expect("obj input"));
    // `--set big`: larger inputs (8k to 131k faces) for the patch-segmentation
    // threshold; the CC0 meshes are read from testdata by both sides.
    let big = get("--set").as_deref() == Some("big");
    // `--set board`: the UV spheres of the benchmark board's
    // `uv_unwrap_pack*` rows (bench-blender/cases.json).
    let board = get("--set").as_deref() == Some("board");
    let mut paths: Vec<(&str, &str)> = vec![("body_game", body_path.as_str())];
    let inputs: Vec<(&str, Poly)> = if board {
        paths.clear();
        vec![
            ("uv_sphere_63x64", uv_sphere(63, 64)),
            ("uv_sphere_65x64", uv_sphere(65, 64)),
            ("uv_sphere_127x64", uv_sphere(127, 64)),
            ("uv_sphere_129x64", uv_sphere(129, 64)),
            ("uv_sphere_256x128_b", uv_sphere(256, 128)),
        ]
    } else if big {
        paths = vec![
            ("cc0_base", "testdata/cc0/makehuman/base.obj"),
            ("cc0_body_full", "testdata/cc0/makehuman/body_full.obj"),
        ];
        vec![
            ("cc0_base", obj("testdata/cc0/makehuman/base.obj")),
            ("cc0_body_full", obj("testdata/cc0/makehuman/body_full.obj")),
            ("uv_sphere_64x32_b", uv_sphere(64, 32)),
            ("uv_sphere_90x45", uv_sphere(90, 45)),
            ("uv_sphere_100x50", uv_sphere(100, 50)),
            ("uv_sphere_128x64", uv_sphere(128, 64)),
            ("uv_sphere_181x91", uv_sphere(181, 91)),
            ("uv_sphere_222x111", uv_sphere(222, 111)),
            ("uv_sphere_362x181", uv_sphere(362, 181)),
            ("uv_sphere_512x256", uv_sphere(512, 256)),
            ("torus_64x32", torus(64, 32, 1.0, 0.35)),
            ("torus_90x45", torus(90, 45, 1.0, 0.35)),
            ("torus_100x50", torus(100, 50, 1.0, 0.35)),
            ("torus_128x64", torus(128, 64, 1.0, 0.35)),
            ("torus_181x91", torus(181, 91, 1.0, 0.35)),
            ("torus_222x111", torus(222, 111, 1.0, 0.35)),
            ("torus_256x128", torus(256, 128, 1.0, 0.35)),
            ("torus_362x181", torus(362, 181, 1.0, 0.35)),
            ("cylinder_256x96", cylinder(256, 96, 0.5, 2.0)),
        ]
    } else {
        vec![
            ("uv_sphere_64x32", uv_sphere(64, 32)),
            (
                "body_game",
                parse_obj(&std::fs::read_to_string(&body_path).expect("body obj")),
            ),
            ("cylinder_48x12", cylinder(48, 12, 0.5, 2.0)),
            ("torus_64x24", torus(64, 24, 1.0, 0.35)),
            ("mechanical", mechanical()),
            ("uv_sphere_256x128", uv_sphere(256, 128)),
        ]
    };
    if args.iter().any(|a| a == "--write-inputs") {
        let mut list = Vec::new();
        for (name, p) in &inputs {
            if let Some((_, path)) = paths.iter().find(|(n, _)| n == name) {
                list.push(json!({"name": name, "path": path}));
                continue;
            }
            let path = format!("{dir}/{name}.obj");
            std::fs::write(&path, write_obj(p)).unwrap();
            list.push(json!({"name": name, "path": path}));
        }
        std::fs::write(
            format!("{dir}/inputs.json"),
            serde_json::to_string_pretty(&list).unwrap(),
        )
        .unwrap();
        println!("wrote {} inputs to {dir}", list.len());
        return;
    }
    let blender: Option<Value> = get("--blender")
        .map(|p| serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap());
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap();
    println!("| input | method | charts | L2 stretch | max stretch | p99 stretch | angle err deg | conformal | flipped | pack eff | seam/sqrt(A) | overlap | ms |");
    println!("|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    let mut out = Vec::new();
    for (name, p) in &inputs {
        if only.as_deref().is_some_and(|o| o != *name) {
            continue;
        }
        let (base, he_of_corner) = build(p);
        for &meth in &methods {
            let mut opts = UnwrapOptions {
                margin,
                ..Default::default()
            };
            if meth == "project" {
                opts.charts = ChartMode::Project;
            }
            if let Some(d) = dev {
                opts.max_deviation_deg = d;
            }
            if high {
                opts.quality = UvQuality::High;
            }
            if let Some(a) = angle {
                opts.angle_limit_deg = a;
            }
            let mut times = Vec::new();
            let mut last = None;
            for _ in 0..repeat.max(1) {
                let mut m = base.clone();
                let t = Instant::now();
                let rep = pool.install(|| unwrap(&mut m, &opts)).expect("unwrap");
                times.push(t.elapsed().as_secs_f64() * 1000.0);
                last = Some((m, rep));
            }
            times.sort_by(f64::total_cmp);
            let (m, rep) = last.unwrap();
            m.validate().expect("valid");
            if args.iter().any(|a| a == "--svg") && *name != "body_game" {
                std::fs::write(format!("{dir}/{name}-{meth}.svg"), svg(&m)).unwrap();
            }
            let met = measure(&m, "uv0").unwrap();
            let label = if meth == "auto" {
                "meshforge".to_string()
            } else {
                format!("meshforge {meth}")
            };
            let mut r = row(name, &label, &met, times[times.len() / 2]);
            r["splits"] = json!(rep.splits);
            r["topology_cuts"] = json!(rep.topology_cuts);
            eprintln!(
                "  {name} {meth}: splits {} topology cuts {} warnings {:?} min {:.2} ms",
                rep.splits, rep.topology_cuts, rep.warnings, times[0]
            );
            out.push(r);
        }
        if let Some(b) = &blender {
            for res in b["results"].as_array().into_iter().flatten() {
                if res["input"].as_str() != Some(*name) {
                    continue;
                }
                let uv: Vec<f32> = res["uv"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_f64().unwrap() as f32)
                    .collect();
                let mut bm = base.clone();
                let layer = bm
                    .add_attr(AttrDomain::Corner, "uv0", AttrKind::Vec2)
                    .as_vec2_mut()
                    .unwrap();
                for (c, &h) in he_of_corner.iter().enumerate() {
                    // Blender UVs are v-up; store glTF v-down.
                    layer[h as usize] = [uv[2 * c], 1.0 - uv[2 * c + 1]];
                }
                let met = measure(&bm, "uv0").unwrap();
                let method = format!("blender {}", res["method"].as_str().unwrap_or("?"));
                out.push(row(
                    name,
                    &method,
                    &met,
                    res["time_ms"].as_f64().unwrap_or(f64::NAN),
                ));
            }
        }
    }
    std::fs::write(
        format!("{dir}/uv_quality.json"),
        serde_json::to_string_pretty(&out).unwrap(),
    )
    .unwrap();
}
