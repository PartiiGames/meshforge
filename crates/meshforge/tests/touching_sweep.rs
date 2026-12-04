//! SWEEP ONLY (branch g5-touching-sweep, never merged): imports every
//! non-hlab testdata mesh, the determinism synth meshes and every
//! primitive through the command surface, so the MESHFORGE_TOUCHING_SWEEP
//! hook records their touching_vertices counts.
#![allow(dead_code)]
mod common;
use common::*;
use meshforge::command::Session;

fn b64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len() * 4 / 3 + 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= c.len() {
                s.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

fn obj_text(p: &[[f32; 3]], t: &[[u32; 3]]) -> String {
    let mut o = String::new();
    for v in p {
        o.push_str(&format!("v {} {} {}\n", v[0], v[1], v[2]));
    }
    for f in t {
        o.push_str(&format!("f {} {} {}\n", f[0] + 1, f[1] + 1, f[2] + 1));
    }
    o
}

fn import(s: &mut Session, name: &str, text: &str) {
    let cmd = serde_json::json!({"op":"import_obj","data":b64(text.as_bytes()),"name":name});
    let r: serde_json::Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
    let q = serde_json::json!({"op":"query","object":name,"include":["validate"]});
    let v: serde_json::Value = serde_json::from_str(&s.apply_json(&q.to_string())).unwrap();
    println!(
        "SWEEP-MESH\t{name}\tok={}\ttouching={}\tcapped={}\tpairs={}",
        r["ok"],
        v["result"]["query"]["validate"]["touching_vertices"],
        v["result"]["query"]["validate"]["touching_vertices_capped"],
        v["result"]["query"]["validate"]["touching_vertex_pairs"]
    );
}

#[test]
fn touching_sweep_meshes() {
    let mut s = Session::new();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    let mut files = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.to_string_lossy().contains("hlab") {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "obj") {
                files.push(p);
            }
        }
    }
    files.sort();
    for f in &files {
        let name = f.strip_prefix(&root).unwrap().to_string_lossy().replace('/', "_");
        import(&mut s, &name, &std::fs::read_to_string(f).unwrap());
    }
    let (p, t) = cylinder(0.0, 2.0, 0.2, 24, 40);
    import(&mut s, "synth_cylinder", &obj_text(&p, &t));
    let (p, t) = cylinder(0.0, 2.0, 0.2, 32, 60);
    import(&mut s, "synth_twist8", &obj_text(&p, &t));
    let filled = |x: i32, y: i32, z: i32| -> bool {
        let (x, y, z) = (x as f32, y as f32, z as f32);
        x * x / 64.0 + y * y / 9.0 + z * z / 9.0 < 1.0 || (x - 6.0).powi(2) + y * y + z * z < 16.0
    };
    let (p, t) = voxel_surface(&filled, [-10, -6, -6], [12, 6, 6], 0.1, 3);
    import(&mut s, "synth_voxel", &obj_text(&p, &t));
    for kind in ["cube", "grid", "uv_sphere", "cylinder", "cone", "torus", "capsule"] {
        let cmd = serde_json::json!({"op":"create_primitive","kind":kind,"name":format!("prim_{kind}")});
        let r: serde_json::Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
        assert_eq!(r["ok"], true, "{r}");
    }
    println!("SWEEP-MESH-FILES {}", files.len());
}
