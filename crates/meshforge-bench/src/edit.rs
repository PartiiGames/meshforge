//! Everyday mesh-editing cases of meshforge-bench (parity-edit track):
//! `bisect`, `knife_line`, `bridge`, `fill`, `fill_ngon`, `grid_fill`, and
//! the `uv_sphere_cut` input generator. The Blender side is
//! `bench-blender/edit_bench.py` (README "Mesh editing").

use crate::{gen_uv_sphere, timed, u, Input, Runner};
use meshforge::ops::{
    bisect, bridge_loops, dissolve_edges, dissolve_faces, dissolve_verts, fill_holes, grid_fill,
    knife_project, limited_dissolve, shrink_fatten, smooth_vertices, BisectOptions, BridgeOptions,
    KnifeOptions, SmoothOptions,
};
use meshforge::Point3;
use meshforge::{EdgeId, FaceId, VertId};
use serde_json::{json, Value};

/// Ops this module implements.
pub const OPS: &[&str] = &[
    "bisect",
    "knife_line",
    "bridge",
    "fill",
    "fill_ngon",
    "grid_fill",
    "dissolve_faces",
    "dissolve_edges",
    "dissolve_verts",
    "limited_dissolve",
    "smooth",
    "smooth_volume",
    "shrink_fatten",
];

/// `uv_sphere_noisy {segments, rings, radius, noise, seed}`: `uv_sphere`
/// with vertex `i` (its f32 position) scaled by `1 + noise (2 u - 1)`, `u`
/// = `((i * 2654435761 + seed * 97) mod 2^32) / 2^32` (`gen_uv_sphere_noisy`
/// in `bench-blender/edit_bench.py`).
pub fn gen_uv_sphere_noisy(p: &Value) -> Result<Input, String> {
    let (s, r) = (u(p, "segments")?, u(p, "rings")?);
    let mut g = gen_uv_sphere(s, r, crate::f(p, "radius", 1.0));
    let noise = crate::f(p, "noise", 0.02);
    let seed = p.get("seed").and_then(Value::as_u64).unwrap_or(0);
    for (i, q) in g.pos.iter_mut().enumerate() {
        let h = ((i as u64) * 2654435761 + seed * 97) % (1u64 << 32);
        let d = 1.0 + noise * (2.0 * h as f64 / 4294967296.0 - 1.0);
        *q = q.map(|x| (x as f64 * d) as f32);
    }
    Ok(g)
}

/// `uv_sphere_cut {segments, rings, radius, drop_rows}`: `uv_sphere` with
/// whole face rows dropped (row 0 the north fan, row k the quads between
/// rings k and k+1, row rings-1 the south fan), then unused vertices
/// removed keeping the order of the rest (`gen_uv_sphere_cut` in
/// `bench-blender/edit_bench.py`).
pub fn gen_uv_sphere_cut(p: &Value) -> Result<Input, String> {
    let (s, r) = (u(p, "segments")?, u(p, "rings")?);
    let full = gen_uv_sphere(s, r, crate::f(p, "radius", 1.0));
    let drop: Vec<u64> = p
        .get("drop_rows")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    let nf = full.offsets.len() - 1;
    let keep: Vec<usize> = (0..nf)
        .filter(|&f| !drop.contains(&((f / s as usize) as u64)))
        .collect();
    let mut used = vec![false; full.pos.len()];
    for &f in &keep {
        for &c in &full.corners[full.offsets[f] as usize..full.offsets[f + 1] as usize] {
            used[c as usize] = true;
        }
    }
    let mut remap = vec![u32::MAX; full.pos.len()];
    let mut g = Input::new();
    for (v, &k) in used.iter().enumerate() {
        if k {
            remap[v] = g.pos.len() as u32;
            g.pos.push(full.pos[v]);
        }
    }
    for &f in &keep {
        let c: Vec<u32> = full.corners[full.offsets[f] as usize..full.offsets[f + 1] as usize]
            .iter()
            .map(|&c| remap[c as usize])
            .collect();
        g.face(&c);
    }
    Ok(g)
}

fn vec3(p: &Value, k: &str, default: [f32; 3]) -> Result<[f32; 3], String> {
    match p.get(k) {
        None => Ok(default),
        Some(v) => {
            let a = v
                .as_array()
                .filter(|a| a.len() == 3)
                .ok_or(format!("{k}: need [x, y, z]"))?;
            let mut o = [0.0f32; 3];
            for (i, x) in a.iter().enumerate() {
                o[i] = x.as_f64().ok_or(format!("{k}: numbers"))? as f32;
            }
            Ok(o)
        }
    }
}

pub fn prepare(op: &str, p: &Value, input: &Value) -> Option<Result<(String, Runner), String>> {
    if !OPS.contains(&op) {
        return None;
    }
    Some(prepare_inner(op, p, input))
}

/// Element sets of the dissolve cases on `grid` inputs (`grid_sets` in
/// `edit_bench.py`): face `j*n+i`, vertex `j*(n+1)+i`.
enum Sel {
    Faces(Vec<u32>),
    Edges(Vec<[u32; 2]>),
    Verts(Vec<u32>),
}

fn grid_sets(p: &Value, input: &Value) -> Result<Sel, String> {
    let n = u(&input["params"], "n")?;
    let lo = p.get("lo").and_then(Value::as_u64).unwrap_or(0) as u32;
    let hi = p.get("hi").and_then(Value::as_u64).unwrap_or(n as u64) as u32;
    match p.get("rule").and_then(Value::as_str) {
        Some("face_block") => Ok(Sel::Faces(
            (lo..hi)
                .flat_map(|j| (lo..hi).map(move |i| j * n + i))
                .collect(),
        )),
        Some("vertical_edges_in_block") => Ok(Sel::Edges(
            (lo..hi)
                .flat_map(|j| (lo + 1..hi).map(move |i| [j * (n + 1) + i, (j + 1) * (n + 1) + i]))
                .collect(),
        )),
        Some("verts_every") => {
            let k = u(p, "every")?;
            Ok(Sel::Verts(
                (1..)
                    .map(|a| a * k)
                    .take_while(|&j| j < n)
                    .flat_map(|j| {
                        (1..)
                            .map(move |a| a * k)
                            .take_while(|&i| i < n)
                            .map(move |i| j * (n + 1) + i)
                    })
                    .collect(),
            ))
        }
        r => Err(format!("unknown rule {r:?}")),
    }
}

fn prepare_inner(op: &str, p: &Value, input: &Value) -> Result<(String, Runner), String> {
    let b = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
    match op {
        "bisect" => {
            let point = vec3(p, "point", [0.0; 3])?;
            let normal = vec3(p, "normal", [0.0, 0.0, 1.0])?;
            let opts = BisectOptions {
                fill: b("fill"),
                clear_inner: b("clear_inner"),
                clear_outer: b("clear_outer"),
                threshold: p.get("threshold").and_then(Value::as_f64).unwrap_or(1e-4) as f32,
            };
            Ok((
                "meshforge::ops::bisect".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| bisect(&mut m, point, normal, &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    Ok((
                        t,
                        m,
                        json!({
                            "new_vertices": r.new_vertices.len(),
                            "cut_edges": r.cut_edges.len(),
                            "fill_faces": r.fill_faces.len(),
                            "removed_faces": r.removed_faces,
                            "unsplit_faces": r.unsplit_faces,
                            "unfilled_loops": r.unfilled_loops,
                        }),
                    ))
                }),
            ))
        }
        "knife_line" => {
            let pts: Vec<Point3> = p
                .get("points")
                .and_then(Value::as_array)
                .ok_or("points missing")?
                .iter()
                .map(|v| vec3(&json!({ "v": v }), "v", [0.0; 3]))
                .collect::<Result<_, _>>()?;
            let opts = KnifeOptions {
                direction: vec3(p, "direction", [0.0, 0.0, -1.0])?,
                closed: false,
                through: true,
                threshold: p.get("threshold").and_then(Value::as_f64).unwrap_or(1e-5) as f32,
            };
            Ok((
                "meshforge::ops::knife_project".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| knife_project(&mut m, &pts, &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    Ok((
                        t,
                        m,
                        json!({
                            "new_vertices": r.new_vertices.len(),
                            "cut_edges": r.cut_edges.len(),
                            "split_faces": r.split_faces,
                            "dangling": r.dangling,
                        }),
                    ))
                }),
            ))
        }
        "bridge" => {
            let opts = BridgeOptions {
                cuts: p.get("cuts").and_then(Value::as_u64).unwrap_or(0) as u32,
                twist: p.get("twist").and_then(Value::as_i64).unwrap_or(0) as i32,
            };
            Ok((
                "meshforge::ops::bridge_loops".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| {
                        let l = m.boundary_loops();
                        if l.len() != 2 {
                            return Err(format!("bridge: {} open loops, need 2", l.len()));
                        }
                        let (a, b) = (l[0][0], l[1][0]);
                        drop(l);
                        bridge_loops(&mut m, a, b, &opts).map_err(|e| e.to_string())
                    });
                    let r = r?;
                    Ok((
                        t,
                        m,
                        json!({ "faces": r.faces.len(), "new_vertices": r.new_vertices.len() }),
                    ))
                }),
            ))
        }
        "fill" | "fill_ngon" => {
            let tri = op == "fill";
            let beauty = p.get("beauty").and_then(Value::as_bool).unwrap_or(true);
            Ok((
                if tri {
                    "meshforge::ops::fill_holes (triangles, beauty)"
                } else {
                    "meshforge::ops::fill_holes (n-gon)"
                }
                .into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| {
                        let hs: Vec<_> = m.boundary_loops().into_iter().map(|l| l[0]).collect();
                        fill_holes(&mut m, &hs, tri, tri && beauty).map_err(|e| e.to_string())
                    });
                    let r = r?;
                    Ok((
                        t,
                        m,
                        json!({ "faces": r.faces.len(), "unfilled": r.unfilled }),
                    ))
                }),
            ))
        }
        "grid_fill" => {
            let span = p.get("span").and_then(Value::as_u64).map(|x| x as usize);
            let offset = p.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
            Ok((
                "meshforge::ops::grid_fill".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| {
                        let l = m.boundary_loops();
                        let h = l.first().ok_or("grid_fill: no open loop")?[0];
                        drop(l);
                        grid_fill(&mut m, h, span, offset).map_err(|e| e.to_string())
                    });
                    let r = r?;
                    Ok((
                        t,
                        m,
                        json!({ "faces": r.faces.len(), "new_vertices": r.new_vertices.len() }),
                    ))
                }),
            ))
        }
        "dissolve_faces" | "dissolve_edges" | "dissolve_verts" => {
            let sel = grid_sets(p, input)?;
            Ok((
                format!("meshforge::ops::{op}"),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| match &sel {
                        Sel::Faces(f) => {
                            let fs: Vec<FaceId> = f.iter().map(|&x| FaceId::new(x)).collect();
                            Ok(dissolve_faces(&mut m, &fs))
                        }
                        Sel::Verts(v) => {
                            let vs: Vec<VertId> = v.iter().map(|&x| VertId::new(x)).collect();
                            Ok(dissolve_verts(&mut m, &vs))
                        }
                        Sel::Edges(e) => {
                            let es: Option<Vec<EdgeId>> = e
                                .iter()
                                .map(|&[a, b]| {
                                    m.find_halfedge(VertId::new(a), VertId::new(b))
                                        .map(|h| h.edge())
                                })
                                .collect();
                            es.map(|es| dissolve_edges(&mut m, &es))
                                .ok_or_else(|| "dissolve_edges: missing edge".to_string())
                        }
                    });
                    let r = r?;
                    Ok((
                        t,
                        m,
                        json!({ "faces": r.faces.len(), "skipped": r.skipped }),
                    ))
                }),
            ))
        }
        "limited_dissolve" => {
            let a = (p.get("angle_deg").and_then(Value::as_f64).unwrap_or(5.0) as f32).to_radians();
            Ok((
                "meshforge::ops::limited_dissolve".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| limited_dissolve(&mut m, a));
                    Ok((t, m, json!({ "faces": r.faces.len() })))
                }),
            ))
        }
        "smooth" | "smooth_volume" => {
            let opts = SmoothOptions {
                factor: p.get("factor").and_then(Value::as_f64).unwrap_or(0.5) as f32,
                repeat: p.get("repeat").and_then(Value::as_u64).unwrap_or(1) as u32,
                preserve_volume: op == "smooth_volume",
                ..Default::default()
            };
            Ok((
                format!(
                    "meshforge::ops::smooth_vertices{}",
                    if opts.preserve_volume {
                        " (preserve_volume)"
                    } else {
                        ""
                    }
                ),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| smooth_vertices(&mut m, None, &opts));
                    Ok((
                        t,
                        m,
                        json!({ "moved": r.moved, "volume_unkept": r.volume_unkept }),
                    ))
                }),
            ))
        }
        "shrink_fatten" => {
            let d = p
                .get("distance")
                .and_then(Value::as_f64)
                .ok_or("distance missing")? as f32;
            let even = b("even");
            Ok((
                format!(
                    "meshforge::ops::shrink_fatten{}",
                    if even { " (even)" } else { "" }
                ),
                Box::new(move |mut m| {
                    let (t, n) = timed(|| shrink_fatten(&mut m, None, d, even));
                    Ok((t, m, json!({ "moved": n })))
                }),
            ))
        }
        o => Err(format!("edit: unknown op {o}")),
    }
}
