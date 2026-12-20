//! The shading / normals cases of meshforge-bench (`shade`,
//! `shade_auto_smooth`, `mark_sharp`, `weighted_normals`,
//! `recalculate_normals`, `flip_normals`, `transfer_normals`, `set_normals`).
//! The Blender side is `bench-blender/normals_bench.py`; both write their
//! per-corner normals (or, for the winding rows, the result polygons) for
//! `bench-quality`.
//!
//! Timed, as on Blender's side: the op plus computing the corner normals it
//! implies (Blender computes them lazily on the first read), except
//! `shade` (only the shading change: Blender already holds the vertex and
//! face normals of the input, so its read costs nothing, and ours are
//! computed when exported), `mark_sharp` (only the marking) and the
//! winding rows (only the winding change). The corner normals are then stored, untimed, as the result's
//! corner `normal` layer for the dump.

use crate::{f, timed, Runner};
use meshforge::attr::{AttrData, AttrDomain, NORMAL};
use meshforge::ops::{
    edges_sharper_than, flip_faces, nearest_surface_normals, recalculate_normals,
    set_custom_normals, set_flat, shading_normals, weighted_normals, WeightMode,
    WeightedNormalOptions,
};
use meshforge::{Mesh, Vec3};
use serde_json::{json, Value};

/// Ops this module implements.
pub const OPS: &[&str] = &[
    "shade",
    "shade_auto_smooth",
    "mark_sharp",
    "weighted_normals",
    "recalculate_normals",
    "flip_normals",
    "transfer_normals",
    "set_normals",
];

/// Ops whose result file carries corner normals.
pub const CORNER_OPS: &[&str] = &[
    "shade",
    "shade_auto_smooth",
    "mark_sharp",
    "weighted_normals",
    "transfer_normals",
    "set_normals",
];

fn store(m: &mut Mesh, n: Vec<Vec3>) -> Result<(), String> {
    m.set_attr(AttrDomain::Corner, NORMAL, AttrData::Vec3(n))
        .map_err(|_| "normal layer length".to_string())
}

fn extra(m: &Mesh) -> Value {
    json!({ "sharp_edges": m.num_sharp() })
}

/// The input with every `every`-th face (0, every, 2*every, ...) wound the
/// other way (its corner list reversed, as `normals_bench.py` does).
fn flipped_input(m: &Mesh, every: usize) -> Result<Mesh, String> {
    let mut map = vec![u32::MAX; m.vertex_slots()];
    let mut pos = Vec::new();
    for v in m.vertices() {
        map[v.index()] = pos.len() as u32;
        pos.push(m.position(v));
    }
    let mut corners = Vec::new();
    let mut offsets = vec![0u32];
    for (k, f) in m.faces().enumerate() {
        let mut c: Vec<u32> = m
            .face_halfedges(f)
            .map(|h| map[m.from_vertex(h).index()])
            .collect();
        if every > 0 && k % every == 0 {
            c.reverse();
        }
        corners.extend(c);
        offsets.push(corners.len() as u32);
    }
    Mesh::from_flat_polygons(&pos, &corners, &offsets)
        .map(|(m, _)| m)
        .map_err(|e| e.to_string())
}

/// UV sphere with every quad split `(a, b, c) + (a, c, d)` (the transfer
/// source, as `_tri_sphere` in `normals_bench.py`), shaded smooth.
fn tri_sphere(s: &Value) -> Result<Mesh, String> {
    let g = crate::gen_uv_sphere(
        crate::u(s, "segments")?,
        crate::u(s, "rings")?,
        f(s, "radius", 1.0),
    );
    let mut tris: Vec<u32> = Vec::new();
    for w in g.offsets.windows(2) {
        let c = &g.corners[w[0] as usize..w[1] as usize];
        if c.len() == 4 {
            tris.extend([c[0], c[1], c[2], c[0], c[2], c[3]]);
        } else {
            tris.extend_from_slice(c);
        }
    }
    let mut m = Mesh::from_triangles(&g.pos, &tris).map_err(|e| e.to_string())?;
    set_flat(&mut m, None, false);
    Ok(m)
}

pub fn prepare(op: &str, p: &Value, _input: &Value) -> Option<Result<(String, Runner), String>> {
    if !OPS.contains(&op) {
        return None;
    }
    Some(prepare_op(op, p))
}

fn prepare_op(op: &str, p: &Value) -> Result<(String, Runner), String> {
    let angle = f(p, "angle_deg", 30.0) as f32;
    Ok(match op {
        "shade" => {
            let flat = p.get("mode").and_then(Value::as_str) == Some("flat");
            (
                "meshforge::ops::set_flat (normals computed after, untimed)".into(),
                Box::new(move |mut m: Mesh| {
                    let (t, _) = timed(|| set_flat(&mut m, None, flat));
                    let n = shading_normals(&m);
                    store(&mut m, n)?;
                    let e = extra(&m);
                    Ok((t, m, e))
                }),
            )
        }
        "shade_auto_smooth" => (
            "meshforge::ops::set_flat (smooth) + edges_sharper_than + Mesh::set_sharp + shading_normals".into(),
            Box::new(move |mut m: Mesh| {
                let (t, n) = timed(|| {
                    set_flat(&mut m, None, false);
                    for e in edges_sharper_than(&m, angle) {
                        m.set_sharp(e, true);
                    }
                    shading_normals(&m)
                });
                store(&mut m, n)?;
                let e = extra(&m);
                Ok((t, m, e))
            }),
        ),
        "mark_sharp" => (
            "meshforge::ops::edges_sharper_than + Mesh::set_sharp (shaded smooth first, untimed)".into(),
            Box::new(move |mut m: Mesh| {
                set_flat(&mut m, None, false);
                let (t, _) = timed(|| {
                    for e in edges_sharper_than(&m, angle) {
                        m.set_sharp(e, true);
                    }
                });
                let n = shading_normals(&m);
                store(&mut m, n)?;
                let e = extra(&m);
                Ok((t, m, e))
            }),
        ),
        "weighted_normals" => {
            let opts = WeightedNormalOptions {
                mode: match p.get("mode").and_then(Value::as_str).unwrap_or("face_area") {
                    "face_area" => WeightMode::FaceArea,
                    "corner_angle" => WeightMode::CornerAngle,
                    "face_area_angle" => WeightMode::FaceAreaAngle,
                    x => return Err(format!("weighted_normals: bad mode {x}")),
                },
                weight: crate::u(p, "weight").unwrap_or(50),
                threshold: f(p, "threshold", 0.01) as f32,
                keep_sharp: p.get("keep_sharp").and_then(Value::as_bool).unwrap_or(false),
            };
            let sharp = p.get("sharp_angle_deg").and_then(Value::as_f64).map(|a| a as f32);
            (
                "meshforge::ops::weighted_normals + set_custom_normals (shaded smooth, sharp edges marked, untimed)".into(),
                Box::new(move |mut m: Mesh| {
                    set_flat(&mut m, None, false);
                    if let Some(a) = sharp {
                        for e in edges_sharper_than(&m, a) {
                            m.set_sharp(e, true);
                        }
                    }
                    let (t, _) = timed(|| {
                        let n = weighted_normals(&m, &opts);
                        set_custom_normals(&mut m, None, |h| n[h.index()]);
                    });
                    let e = extra(&m);
                    Ok((t, m, e))
                }),
            )
        }
        "recalculate_normals" => {
            let every = crate::u(p, "flip_every").unwrap_or(0) as usize;
            let inside = p.get("inside").and_then(Value::as_bool).unwrap_or(false);
            (
                "meshforge::ops::recalculate_normals (rebuild included)".into(),
                Box::new(move |m: Mesh| {
                    let mut m = flipped_input(&m, every)?;
                    let (t, r) = timed(|| recalculate_normals(&mut m, inside, None));
                    Ok((t, m, json!({ "flipped": r.flipped, "regions": r.regions })))
                }),
            )
        }
        "flip_normals" => (
            "meshforge::ops::flip_faces (every face, in place)".into(),
            Box::new(move |mut m: Mesh| {
                let (t, r) = timed(|| flip_faces(&mut m, None));
                Ok((t, m, json!({ "flipped": r.flipped })))
            }),
        ),
        "transfer_normals" => {
            let src = tri_sphere(p.get("source").ok_or("transfer_normals: source missing")?)?;
            (
                "meshforge::ops::nearest_surface_normals + set_custom_normals (source BVH build included)".into(),
                Box::new(move |mut m: Mesh| {
                    set_flat(&mut m, None, false);
                    let (t, _) = timed(|| {
                        let n = nearest_surface_normals(&m, &src);
                        let per: Vec<Vec3> = (0..m.halfedge_slots())
                            .map(|h| {
                                let v = m.from_vertex(meshforge::HalfEdgeId::new(h as u32));
                                n.get(v.index()).copied().unwrap_or([0.0; 3])
                            })
                            .collect();
                        set_custom_normals(&mut m, None, |h| per[h.index()]);
                    });
                    let e = extra(&m);
                    Ok((t, m, e))
                }),
            )
        }
        "set_normals" => {
            let d = p
                .get("direction")
                .and_then(Value::as_array)
                .map(|a| std::array::from_fn(|k| a.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32))
                .unwrap_or([0.0, 0.0, 1.0]);
            (
                "meshforge::ops::set_custom_normals (one direction)".into(),
                Box::new(move |mut m: Mesh| {
                    let (t, _) = timed(|| set_custom_normals(&mut m, None, |_| d));
                    let e = extra(&m);
                    Ok((t, m, e))
                }),
            )
        }
        _ => unreachable!("checked in prepare"),
    })
}
