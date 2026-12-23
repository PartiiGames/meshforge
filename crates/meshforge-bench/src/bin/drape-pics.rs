//! Picture scenes of the drape rows (wave 5, S1): for one cloth case, a GLB
//! of each side's rest result (`<case>-meshforge.glb`, `<case>-blender.glb`)
//! with its colliders, turned back to Y up, ready for `meshforge preview
//! --views front,side,back`. Untimed, after the bench run, from the meshes
//! the run kept (`KEEP_MESHES=1`).
//!
//! Bodies are colliders only. The CC0 MakeHuman body (an `obj_zup` collider
//! from `testdata/cc0/makehuman/`) is drawn as a plain grey stand-in and
//! always with its base layer (`shorts.obj`, `top.obj`, moved the same way);
//! any other OBJ collider is left out of the picture (the cloth alone).
//! Boxes, tables and other generated colliders are drawn grey.
//!
//! Usage: drape-pics --cases bench-blender/cases.json --case NAME
//!        --meshes DIR (with meshforge/ and blender/) --out DIR [--repo DIR]

use meshforge::attr::{AttrDomain, AttrKind, MATERIAL};
use meshforge::io::gltf::{export_glb_with, ExportOptions, Material};
use meshforge::{Mesh, Point3, Scene};
use meshforge_bench::meshfile::MeshFile;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const CC0_DIR: &str = "testdata/cc0/makehuman/";
/// The CC0 base layer drawn on the body (and skipped when it is a collider itself).
const LAYERS: [&str; 2] = ["shorts.obj", "top.obj"];

fn arg(args: &[String], k: &str) -> Option<String> {
    args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).cloned())
}

/// Z up (the bench's frame) to Y up (glTF): (x, y, z) -> (x, z, -y).
fn y_up(p: Point3) -> Point3 {
    [p[0], p[2], -p[1]]
}

fn with_material(mut m: Mesh, k: i32) -> Mesh {
    let a = m.add_attr(AttrDomain::Face, MATERIAL, AttrKind::I32);
    if let Some(s) = a.as_i32_mut() {
        s.fill(k);
    }
    m
}

fn file_mesh(f: &MeshFile) -> Result<Mesh, String> {
    let pos: Vec<Point3> = f.pos.iter().map(|&p| y_up(p)).collect();
    f.to_mesh(&pos)
}

/// A repository OBJ (Y up) moved by a Z-up `offset`: in Y up, + (ox, oz, -oy).
fn obj_mesh(path: &Path, o: [f64; 3]) -> Result<Mesh, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (mut pos, mut corners, mut offsets) = (Vec::<Point3>::new(), Vec::new(), vec![0u32]);
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                let c: Vec<f64> = it.take(3).filter_map(|x| x.parse().ok()).collect();
                if c.len() != 3 {
                    return Err(format!("{}: short vertex line", path.display()));
                }
                pos.push([(c[0] + o[0]) as f32, (c[1] + o[2]) as f32, (c[2] - o[1]) as f32]);
            }
            Some("f") => {
                let n = pos.len() as i64;
                for w in it {
                    let i: i64 = w.split('/').next().unwrap_or("").parse().map_err(|_| format!("{}: bad face", path.display()))?;
                    corners.push((if i < 0 { n + i } else { i - 1 }) as u32);
                }
                offsets.push(corners.len() as u32);
            }
            _ => {}
        }
    }
    Mesh::from_flat_polygons(&pos, &corners, &offsets)
        .map(|(m, _)| m)
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let cases = arg(&args, "--cases").ok_or("--cases missing")?;
    let name = arg(&args, "--case").ok_or("--case missing")?;
    let meshes = PathBuf::from(arg(&args, "--meshes").ok_or("--meshes missing")?);
    let out = PathBuf::from(arg(&args, "--out").ok_or("--out missing")?);
    let repo = PathBuf::from(arg(&args, "--repo").unwrap_or_else(|| ".".into()));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&cases).map_err(|e| format!("{cases}: {e}"))?)
        .map_err(|e| format!("{cases}: {e}"))?;
    let case = all["cases"]
        .as_array()
        .and_then(|a| a.iter().find(|c| c["name"].as_str() == Some(&name)))
        .ok_or(format!("no case {name}"))?;
    let cols = case["op_params"]["colliders"].as_array().cloned().unwrap_or_default();
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    // Materials: 0 stand-in grey, 1 cloth, 2 base layer.
    let mat = |n: &str, c: [f32; 3]| Material {
        name: n.into(),
        base_color: [c[0], c[1], c[2], 1.0],
        metallic: 0.0,
        roughness: 0.8,
        ..Default::default()
    };
    let opts = ExportOptions {
        materials: vec![
            mat("stand-in", [0.55, 0.55, 0.57]),
            mat("cloth", [0.62, 0.22, 0.12]),
            mat("base layer", [0.16, 0.22, 0.34]),
        ],
        ..Default::default()
    };
    for side in ["meshforge", "blender"] {
        let d = meshes.join(side);
        let cloth = MeshFile::read(&d.join(format!("{name}.mfbq"))).map_err(|e| format!("{side} cloth: {e}"))?;
        let mut scene = Scene::from_mesh("cloth", with_material(file_mesh(&cloth)?, 1));
        // Colliders as dumped by meshforge (the same inputs on both sides).
        let cd = meshes.join("meshforge");
        let mut layer_drawn = false;
        for (k, c) in cols.iter().enumerate() {
            let gen = c["generator"].as_str().unwrap_or("");
            let path = c["params"]["path"].as_str().unwrap_or("");
            if gen == "obj_zup" || gen == "obj_file" {
                // The base layer as a collider is drawn once, with the body.
                let is_layer = LAYERS.iter().any(|l| path.ends_with(l));
                if gen == "obj_zup" && path.starts_with(CC0_DIR) && !is_layer {
                    let o: [f64; 3] = std::array::from_fn(|i| c["params"]["offset"][i].as_f64().unwrap_or(0.0));
                    let f = MeshFile::read(&cd.join(format!("{name}.collider{k}.mfbq"))).map_err(|e| e.to_string())?;
                    scene.add_object(&format!("stand-in {k}"), with_material(file_mesh(&f)?, 0), None);
                    if !layer_drawn {
                        for layer in LAYERS {
                            let m = obj_mesh(&repo.join(CC0_DIR).join(layer), o)?;
                            scene.add_object(layer, with_material(m, 2), None);
                        }
                        layer_drawn = true;
                    }
                }
                // Any other body: not drawn (the cloth alone).
                continue;
            }
            let f = MeshFile::read(&cd.join(format!("{name}.collider{k}.mfbq"))).map_err(|e| e.to_string())?;
            scene.add_object(&format!("collider {k}"), with_material(file_mesh(&f)?, 0), None);
        }
        let glb = export_glb_with(&scene, &opts).map_err(|e| e.to_string())?;
        let p = out.join(format!("{name}-{side}.glb"));
        std::fs::write(&p, glb).map_err(|e| format!("{}: {e}", p.display()))?;
        println!("{}", p.display());
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("drape-pics: {e}");
            ExitCode::FAILURE
        }
    }
}
