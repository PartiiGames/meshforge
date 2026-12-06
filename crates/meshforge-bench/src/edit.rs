//! Everyday mesh-editing cases of meshforge-bench (parity-edit track):
//! `bisect` and `knife_line`. The Blender side is
//! `bench-blender/edit_bench.py` (README "Mesh editing").

use crate::{timed, Runner};
use meshforge::ops::{bisect, knife_project, BisectOptions, KnifeOptions};
use meshforge::Point3;
use serde_json::{json, Value};

/// Ops this module implements.
pub const OPS: &[&str] = &["bisect", "knife_line"];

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

pub fn prepare(op: &str, p: &Value, _input: &Value) -> Option<Result<(String, Runner), String>> {
    if !OPS.contains(&op) {
        return None;
    }
    Some(prepare_inner(op, p))
}

fn prepare_inner(op: &str, p: &Value) -> Result<(String, Runner), String> {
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
        o => Err(format!("edit: unknown op {o}")),
    }
}
