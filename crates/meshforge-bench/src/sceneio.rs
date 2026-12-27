//! Scatter, scene hierarchy and OBJ / PLY files (scene-io track). The
//! Blender side is `bench-blender/sceneio_bench.py`.

use crate::{f, gen_input, timed, u, Runner};
use meshforge::command::Session;
use meshforge::io::obj::{export_obj, import_obj, ObjOptions};
use meshforge::io::part::Part;
use meshforge::io::ply::{export_ply, import_ply, PlyOptions};
use meshforge::ops::scatter::{scatter, ScatterOptions};
use meshforge::ops::{corner_normals, NormalMode};
use meshforge::scene_graph::{replicate, Affine};
use meshforge::strands::DistributeOptions;
use meshforge::Mesh;
use serde_json::{json, Value};
use std::path::PathBuf;

const OPS: &[&str] = &[
    "scatter",
    "hierarchy_move",
    "gltf_tree_export",
    "obj_export",
    "ply_export",
    "ply_import",
];

fn file(ext: &str) -> PathBuf {
    std::env::temp_dir().join(format!("meshforge-bench-sceneio-{}.{ext}", std::process::id()))
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}

/// The same bytes as `ply_bytes` in sceneio_bench.py.
fn ply_bytes(m: &Mesh) -> Vec<u8> {
    let mut b = format!(
        "ply\nformat binary_little_endian 1.0\nelement vertex {}\nproperty float x\nproperty float y\nproperty float z\nelement face {}\nproperty list uchar int vertex_indices\nend_header\n",
        m.num_vertices(),
        m.num_faces()
    )
    .into_bytes();
    for p in m.positions() {
        for x in p {
            b.extend(x.to_le_bytes());
        }
    }
    for f in m.faces() {
        b.push(m.face_degree(f) as u8);
        for v in m.face_vertices(f) {
            b.extend((v.raw() as i32).to_le_bytes());
        }
    }
    b
}

/// root -> groups -> objects, built through the command API as an agent
/// would; `linked`: the objects share one mesh. The input mesh must be the
/// 32 x 16 sphere both hierarchy cases use.
fn session(p: &Value, linked: bool, m: &Mesh) -> Result<Session, String> {
    let (n, g) = (u(p, "objects")? as usize, u(p, "groups")? as usize);
    let mut s = Session::new();
    s.set_max_total_faces(u64::MAX);
    command(&mut s, json!({"op":"add_empty","name":"root"}))?;
    command(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"src","segments":32,"rings":16,"radius":1.0}))?;
    let src = s.object("src").ok_or("no src")?;
    if (src.mesh.num_vertices(), src.mesh.num_faces()) != (m.num_vertices(), m.num_faces()) {
        return Err("the scene cases want the uv_sphere input 32 x 16, radius 1".into());
    }
    for i in 0..g {
        let e = format!("g{i}");
        command(&mut s, json!({"op":"add_empty","name":e,"parent":"root","translate":[0,3 * i,0]}))?;
        let names: Vec<String> = (0..n / g).map(|k| format!("o{i}_{k}")).collect();
        for (k, o) in names.iter().enumerate() {
            command(&mut s, json!({"op":"duplicate","object":"src","name":o,"linked":linked,"translate":[3 * k,3 * i,0]}))?;
        }
        command(&mut s, json!({"op":"parent","objects":names,"to":e}))?;
    }
    command(&mut s, json!({"op":"delete_object","object":"src"}))?;
    Ok(s)
}

fn command(s: &mut Session, v: Value) -> Result<Value, String> {
    let mut r: Value = serde_json::from_str(&s.apply_json(&v.to_string())).map_err(|e| e.to_string())?;
    if r["ok"] == json!(true) {
        Ok(r["result"].take())
    } else {
        Err(r.to_string())
    }
}

/// Ops of this module (`None`: not ours).
pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    if !OPS.contains(&op) {
        return None;
    }
    Some(make(op, p))
}

fn make(op: &str, p: &Value) -> Result<(String, Runner), String> {
    match op {
        "scatter" => {
            let inst = gen_input(&p["instance"])?.mesh()?;
            let min_distance = f(p, "min_distance", 0.0) as f32;
            let place = DistributeOptions {
                density: f(p, "density", 1.0) as f32,
                seed: f(p, "seed", 0.0) as u32,
                min_distance,
                ..Default::default()
            };
            let s = |k: usize| p["scale"][k].as_f64().unwrap_or(1.0) as f32;
            let opts = ScatterOptions {
                spin_deg: [0.0, 360.0],
                scale: [s(0), s(1)],
                weights: vec![1.0],
                ..Default::default()
            };
            let realize = p["realize"] == json!(true);
            Ok((
                "library level: meshforge::ops::scatter::scatter (+ scene_graph::replicate for one real mesh)".into(),
                Box::new(move |m| {
                    let (t, r) = timed(|| {
                        let pts = scatter(&m, &place, &opts).map_err(|e| format!("{e:?}"))?;
                        let real = realize.then(|| {
                            let xs: Vec<Affine> = pts.iter().map(|x| Affine::from_trs(&x.trs)).collect();
                            replicate(&inst, &xs)
                        });
                        Ok::<_, String>((pts, real))
                    });
                    let (pts, real) = r?;
                    let mut x = json!({ "instances": pts.len() });
                    if let Some(r) = real {
                        x = json!({ "result_faces": r.ok_or("too large")?.num_faces() });
                    } else if min_distance > 0.0 {
                        x["min_spacing"] = json!(spacing(&pts.iter().map(|p| p.trs.translation).collect::<Vec<_>>()));
                    }
                    Ok((t, m, x))
                }),
            ))
        }
        "gltf_tree_export" => {
            let p = p.clone();
            Ok((
                "command::Session export_glb (JSON command, base64 reply) of the scene tree + base64 decode + std::fs::write".into(),
                Box::new(move |m| {
                    let mut s = session(&p, p["linked"].as_bool().unwrap_or(true), &m)?;
                    let path = file("glb");
                    let (t, r) = timed(|| {
                        let r = command(&mut s, json!({"op":"export_glb"}))?;
                        let b = unbase64(r["glb_base64"].as_str().ok_or("no glb_base64")?)?;
                        std::fs::write(&path, &b).map_err(io)?;
                        Ok::<_, String>(b)
                    });
                    let b = r?;
                    let _ = std::fs::remove_file(&path);
                    let len = u32::from_le_bytes([b[12], b[13], b[14], b[15]]) as usize;
                    let doc: Value = serde_json::from_slice(&b[20..20 + len]).map_err(|e| e.to_string())?;
                    let count = |v: &Value| v.as_array().map_or(0, Vec::len);
                    Ok((t, m, json!({
                        "file_bytes": b.len(), "nodes": count(&doc["nodes"]), "meshes": count(&doc["meshes"]),
                        "roots": count(&doc["scenes"][0]["nodes"]),
                    })))
                }),
            ))
        }
        "hierarchy_move" => {
            let p = p.clone();
            let linked = p["linked"].as_bool().unwrap_or(true);
            Ok((
                "command::Session: set_transform on the root (JSON, undoable; objects with their own mesh move its vertices)".into(),
                Box::new(move |m| {
                    let mut s = session(&p, linked, &m)?;
                    // The same move as sceneio_bench.py's, from the same start.
                    let c = json!({"op":"set_transform","object":"root","translate":[0.1,0,0],"rotate_deg":[0,0,5]});
                    let (t, r) = timed(|| command(&mut s, c));
                    r?;
                    let last = s.objects().last().ok_or("no objects")?;
                    // Where the last one ended up: its origin, or for a mesh
                    // of its own the mean of its vertices.
                    let at = if linked {
                        last.frame().t
                    } else {
                        let p = last.mesh.positions();
                        std::array::from_fn(|k| p.iter().map(|v| v[k] as f64).sum::<f64>() / p.len() as f64)
                    };
                    let x = json!({ "objects": s.objects().len(), "last_at": at });
                    Ok((t, m, x))
                }),
            ))
        }
        "obj_export" | "ply_export" => {
            let obj = op == "obj_export";
            Ok((
                if obj {
                    "library level: meshforge::ops::corner_normals (smooth) + io::obj::export_obj + std::fs::write"
                } else {
                    "library level: meshforge::ops::corner_normals (smooth) + io::ply::export_ply (binary) + std::fs::write"
                }
                .into(),
                Box::new(move |m| {
                    let path = file(if obj { "obj" } else { "ply" });
                    let (t, r) = timed(|| {
                        let part = Part { normals: Some(corner_normals(&m, NormalMode::Smooth)), ..Part::new("src", &m) };
                        let b = if obj {
                            export_obj(&[part], &[], &ObjOptions::default()).0
                        } else {
                            export_ply(&[part], &PlyOptions::default()).map_err(|e| e.to_string())?
                        };
                        std::fs::write(&path, &b).map_err(io)?;
                        Ok::<_, String>(b.len())
                    });
                    let len = r?;
                    // What the file holds, read back untimed.
                    let b = std::fs::read(&path).map_err(io)?;
                    let _ = std::fs::remove_file(&path);
                    let back = if obj {
                        import_obj(&b).map_err(|e| e.to_string())?
                    } else {
                        import_ply(&b, false).map_err(|e| e.to_string())?.0
                    };
                    Ok((t, back, json!({ "file_bytes": len })))
                }),
            ))
        }
        _ => Ok((
            "library level: std::fs::read + meshforge::io::ply::import_ply".into(),
            Box::new(move |m| {
                let path = file("in.ply");
                let bytes = ply_bytes(&m);
                let sha = meshforge_bench::sha256::hex(&bytes);
                std::fs::write(&path, &bytes).map_err(io)?;
                drop(bytes);
                let (t, r) = timed(|| {
                    let b = std::fs::read(&path).map_err(io)?;
                    import_ply(&b, false).map_err(|e| e.to_string())
                });
                let _ = std::fs::remove_file(&path);
                Ok((t, r?.0, json!({ "input_sha256": sha })))
            }),
        )),
    }
}

/// Standard base64, as a host decodes a reply.
fn unbase64(s: &str) -> Result<Vec<u8>, String> {
    let mut table = [255u8; 256];
    for (i, c) in b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().enumerate() {
        table[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    for q in s.trim_end_matches('=').as_bytes().chunks(4) {
        let mut x = 0u32;
        for k in 0..4 {
            let v = q.get(k).map_or(0, |&c| table[c as usize]);
            if v == 255 {
                return Err("bad base64".into());
            }
            x = x << 6 | v as u32;
        }
        out.extend_from_slice(&x.to_be_bytes()[1..q.len()]);
    }
    Ok(out)
}

/// Smallest distance between two points (sweep along x).
fn spacing(p: &[[f32; 3]]) -> f32 {
    let mut p = p.to_vec();
    p.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut best = f32::INFINITY;
    for (i, a) in p.iter().enumerate() {
        for b in &p[i + 1..] {
            if b[0] - a[0] >= best {
                break;
            }
            best = best.min((0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt());
        }
    }
    best
}
