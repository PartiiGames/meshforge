//! Wave-2 edit cases (edit-b track): `smooth`, `separate_loose`,
//! `triangulate`, `tris_to_quads`, `symmetrize`, `convex_hull`, `spin`,
//! `ico_sphere` and `circle`. The generators mirror the functions of the
//! same names in `bench-blender/edit_b_bench.py`.

use crate::{f, gen_grid, gen_uv_sphere, timed, u, Input, Runner};
use meshforge::ops::{
    convex_hull_mesh_vertices, join_meshes, smooth_vertices, spin, split_loose, symmetrize,
    triangulate_faces, tris_to_quads, Axis, NgonMethod, QuadMethod, SmoothOptions, SpinOptions,
    SymmetrizeOptions, TrisToQuadsOptions,
};
use meshforge::{FaceId, Mesh};
use serde_json::{json, Value};

/// Generators of this module (`None`: not ours).
pub fn gen(name: &str, p: &Value) -> Option<Result<Input, String>> {
    Some(match name {
        "uv_sphere_noisy" => (|| {
            let mut g = gen_uv_sphere(u(p, "segments")?, u(p, "rings")?, f(p, "radius", 1.0));
            let (noise, seed) = (f(p, "noise", 0.02), p["seed"].as_u64().unwrap_or(0));
            for (i, q) in g.pos.iter_mut().enumerate() {
                let h = (i as u64).wrapping_mul(2654435761).wrapping_add(seed * 97) % (1 << 32);
                let d = 1.0 + noise * (2.0 * h as f64 / 4294967296.0 - 1.0);
                for c in q.iter_mut() {
                    *c = (*c as f64 * d) as f32;
                }
            }
            Ok(g)
        })(),
        "cube_lattice" => (|| {
            let n = u(p, "n")?;
            let (h, pitch) = (f(p, "size", 0.5) / 2.0, f(p, "pitch", 1.0));
            let mut g = Input::new();
            const QUADS: [[u32; 4]; 6] = [
                [0, 2, 3, 1],
                [4, 5, 7, 6],
                [0, 1, 5, 4],
                [2, 6, 7, 3],
                [0, 4, 6, 2],
                [1, 3, 7, 5],
            ];
            for k in 0..n {
                for j in 0..n {
                    for i in 0..n {
                        let base = g.pos.len() as u32;
                        let c = [i as f64 * pitch, j as f64 * pitch, k as f64 * pitch];
                        for z in [-h, h] {
                            for y in [-h, h] {
                                for x in [-h, h] {
                                    g.p(c[0] + x, c[1] + y, c[2] + z);
                                }
                            }
                        }
                        for q in QUADS {
                            g.face(&q.map(|v| base + v));
                        }
                    }
                }
            }
            Ok(g)
        })(),
        "profile_grid" => (|| {
            let n = u(p, "n")?;
            let (size, off) = (f(p, "size", 1.0), f(p, "offset", 1.0));
            let mut g = Input::new();
            for j in 0..=n {
                for i in 0..=n {
                    g.p(
                        off + size * i as f64 / n as f64,
                        0.0,
                        -size / 2.0 + size * j as f64 / n as f64,
                    );
                }
            }
            let w = n + 1;
            for j in 0..n {
                for i in 0..n {
                    let v = j * w + i;
                    g.face(&[v, v + 1, v + 1 + w, v + w]);
                }
            }
            Ok(g)
        })(),
        "grid_tris" => (|| {
            let q = gen_grid(u(p, "n")?, f(p, "size", 2.0), [0.0; 3]);
            let mut g = Input::new();
            g.pos = q.pos;
            for c in q.corners.chunks(4) {
                g.face(&[c[0], c[1], c[2]]);
                g.face(&[c[0], c[2], c[3]]);
            }
            Ok(g)
        })(),
        _ => return None,
    })
}

/// Blender's primitives are Z-up, ours Y-up: ours `(x, y, z)` is Blender's
/// `(x, -z, y)`.
fn to_z_up(m: &mut Mesh) {
    for q in m.positions_mut() {
        *q = [q[0], -q[2], q[1]];
    }
}

fn vec3(p: &Value, k: &str, d: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| p[k].get(i).and_then(Value::as_f64).map_or(d[i], |x| x as f32))
}

/// Ops of this module (`None`: not ours).
pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    let p = p.clone();
    Some(Ok(match op {
        "smooth" => {
            let opts = SmoothOptions {
                factor: f(&p, "factor", 0.5) as f32,
                repeat: p["repeat"].as_u64().unwrap_or(1) as u32,
                ..Default::default()
            };
            (
                "meshforge::ops::smooth_vertices (all vertices)".into(),
                Box::new(move |mut m: Mesh| {
                    let (t, _) = timed(|| smooth_vertices(&mut m, None, &opts));
                    Ok((t, m, json!({})))
                }) as Runner,
            )
        }
        "separate_loose" => (
            "meshforge::ops::split_loose (one mesh per part; joined untimed for the counts)".into(),
            Box::new(|m: Mesh| {
                let (t, parts) = timed(|| split_loose(&m));
                let n = parts.len();
                let refs: Vec<&Mesh> = parts.iter().collect();
                let out = join_meshes(&refs).map_err(|e| e.to_string())?;
                Ok((t, out, json!({ "objects": n })))
            }),
        ),
        "triangulate" => {
            let quad = match p["quad_method"].as_str().unwrap_or("beauty") {
                "beauty" => QuadMethod::Beauty,
                "fixed" => QuadMethod::Fixed,
                "fixed_alternate" => QuadMethod::FixedAlternate,
                "shortest_diagonal" => QuadMethod::ShortestDiagonal,
                "longest_diagonal" => QuadMethod::LongestDiagonal,
                q => return Some(Err(format!("bad quad_method {q}"))),
            };
            let ngon = match p["ngon_method"].as_str().unwrap_or("beauty") {
                "beauty" => NgonMethod::Beauty,
                "clip" => NgonMethod::Clip,
                q => return Some(Err(format!("bad ngon_method {q}"))),
            };
            (
                "meshforge::ops::triangulate_faces (all faces)".into(),
                Box::new(move |mut m: Mesh| {
                    let (t, _) = timed(|| triangulate_faces(&mut m, None, quad, ngon));
                    Ok((t, m, json!({})))
                }),
            )
        }
        "tris_to_quads" => {
            let opts = TrisToQuadsOptions {
                face_threshold_deg: f(&p, "face_threshold_deg", 40.0) as f32,
                shape_threshold_deg: f(&p, "shape_threshold_deg", 40.0) as f32,
                respect_uvs: false,
                respect_seams: false,
                respect_sharp: false,
                respect_materials: false,
                respect_colors: false,
            };
            (
                "meshforge::ops::tris_to_quads (all faces, no delimits)".into(),
                Box::new(move |mut m: Mesh| {
                    let (t, r) = timed(|| tris_to_quads(&mut m, None, &opts));
                    Ok((t, m, json!({ "joined": r.joined })))
                }),
            )
        }
        "symmetrize" => {
            let axis = match p["axis"].as_str().unwrap_or("x") {
                "x" => Axis::X,
                "y" => Axis::Y,
                "z" => Axis::Z,
                a => return Some(Err(format!("bad axis {a}"))),
            };
            let opts = SymmetrizeOptions {
                axis,
                keep_positive: p["keep"].as_str() == Some("positive"),
                origin: 0.0,
                merge_distance: f(&p, "merge_distance", 1e-4) as f32,
            };
            (
                "meshforge::ops::symmetrize".into(),
                Box::new(move |mut m: Mesh| {
                    let (t, _) = timed(|| symmetrize(&mut m, &opts));
                    Ok((t, m, json!({})))
                }),
            )
        }
        "convex_hull" => (
            "meshforge::ops::convex_hull_mesh_vertices (all vertices; exact Quickhull)".into(),
            Box::new(|m: Mesh| {
                let (t, r) = timed(|| convex_hull_mesh_vertices(&m, None));
                let r = r.map_err(|e| e.to_string())?;
                Ok((t, r.mesh, json!({ "interior_points": r.interior_points })))
            }),
        ),
        "spin" => {
            let opts = SpinOptions {
                center: vec3(&p, "center", [0.0; 3]),
                axis: vec3(&p, "axis", [0.0, 0.0, 1.0]),
                angle_deg: f(&p, "angle_deg", 360.0) as f32,
                steps: p["steps"].as_u64().unwrap_or(12) as u32,
                offset: 0.0,
                merge_full_turn: true,
            };
            (
                "meshforge::ops::spin (all faces)".into(),
                Box::new(move |mut m: Mesh| {
                    let faces: Vec<FaceId> = m.faces().collect();
                    let (t, r) = timed(|| spin(&mut m, &faces, &opts));
                    r.map_err(|e| e.to_string())?;
                    Ok((t, m, json!({})))
                }),
            )
        }
        "ico_sphere" => {
            let (r, s) = (f(&p, "radius", 1.0) as f32, p["subdivisions"].as_u64().unwrap_or(2) as u32);
            (
                "meshforge::Mesh::ico_sphere (with UVs; rotated to Z-up untimed)".into(),
                Box::new(move |_m: Mesh| {
                    let (t, mut out) = timed(|| Mesh::ico_sphere(r, s));
                    to_z_up(&mut out);
                    Ok((t, out, json!({})))
                }),
            )
        }
        "circle" => {
            let r = f(&p, "radius", 1.0) as f32;
            let n = p["segments"].as_u64().unwrap_or(32) as u32;
            let fan = p["fill"].as_str() == Some("triangle_fan");
            (
                "meshforge::Mesh::circle (with UVs; rotated to Z-up untimed)".into(),
                Box::new(move |_m: Mesh| {
                    let (t, mut out) = timed(|| Mesh::circle(r, n, fan));
                    to_z_up(&mut out);
                    Ok((t, out, json!({})))
                }),
            )
        }
        _ => return None,
    }))
}
