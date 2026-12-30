//! Voxel remesh, live decimate and skin cases (remesh track). The Blender
//! side is `bench-blender/remesh_bench.py`.

use crate::Runner;
use meshforge::modifiers::{DecimateParams, ModifierKind, ModifierStack, RemeshParams};
use meshforge::ops::{voxel_remesh, SkinParams, VoxelRemeshOptions};
use meshforge::Mesh;
use serde_json::{json, Value};

fn num(p: &Value, k: &str, d: f64) -> f32 {
    p.get(k).and_then(Value::as_f64).unwrap_or(d) as f32
}

/// The `creature` skeleton: a wavy spine of `spine` points, with a leg of
/// three points to each side of every fourth one. The same formula as
/// `creature` in `remesh_bench.py`.
fn creature(spine: u32, radius: f32) -> SkinParams {
    let (mut points, mut edges, mut radii) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..spine {
        let t = f64::from(i);
        let y = 1.5 * (0.15 * t).sin();
        points.push([(0.3 * t) as f32, y as f32, 0.0]);
        radii.push(radius);
        if i > 0 {
            edges.push([i - 1, i]);
        }
    }
    for i in (2..spine.saturating_sub(1)).step_by(4) {
        let c = points[i as usize];
        for side in [-1.0f32, 1.0] {
            let mut from = i;
            for k in 1..=3 {
                let k = k as f32;
                points.push([c[0], c[1] - 0.12 * k * k, side * 0.4 * k]);
                radii.push(radius * (1.0 - 0.2 * k));
                let id = points.len() as u32 - 1;
                edges.push([from, id]);
                from = id;
            }
        }
    }
    SkinParams {
        points,
        edges: Some(edges),
        radius,
        radii: Some(radii),
        even: true,
    }
}

/// Ops of this module (`None`: not ours).
pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    let kind = match op {
        "voxel_remesh" if p.get("project").and_then(Value::as_bool) == Some(true) => {
            let mut o = VoxelRemeshOptions::new(num(p, "voxel_size", 0.1));
            o.adaptivity = num(p, "adaptivity", 0.0);
            o.project = true;
            return Some(Ok((
                "meshforge::ops::voxel_remesh with project".into(),
                Box::new(move |m: Mesh| {
                    let (t, r) = crate::timed(|| voxel_remesh(&m, &o));
                    let (out, r) = r.map_err(|e| e.to_string())?;
                    Ok((t, out, json!({ "grid_faces": r.grid_faces })))
                }),
            )));
        }
        "voxel_remesh" => ModifierKind::Remesh(RemeshParams {
            voxel_size: num(p, "voxel_size", 0.1),
            adaptivity: num(p, "adaptivity", 0.0),
            project: false,
        }),
        "decimate_modifier" => ModifierKind::Decimate(DecimateParams {
            ratio: Some(num(p, "ratio", 0.5)),
            guard: p.get("guard").and_then(Value::as_bool).unwrap_or(false),
            ..Default::default()
        }),
        "skin" => ModifierKind::Skin(creature(
            p.get("spine").and_then(Value::as_u64).unwrap_or(16) as u32,
            num(p, "radius", 0.1),
        )),
        _ => return None,
    };
    let op = op.to_string();
    Some((|| {
        let view = crate::deform::eval_view_mode(p)?;
        Ok((
            format!(
                "meshforge::modifiers::ModifierStack: {} as one live stage; fresh stack, no cache; {}",
                op,
                crate::deform::eval_timed(view)
            ),
            Box::new(move |m: Mesh| {
                let mut st = ModifierStack::new();
                st.push(kind.clone());
                let (t, stages, out) = crate::deform::timed_eval(&st, &m, view, || {});
                if let Some(e) = stages.iter().find_map(|s| s.error.as_ref()) {
                    return Err(format!("stage failed: {e}"));
                }
                let warnings: Vec<&String> = stages.iter().flat_map(|s| &s.warnings).collect();
                Ok((t, out, json!({ "warnings": warnings })))
            }) as Runner,
        ))
    })())
}
