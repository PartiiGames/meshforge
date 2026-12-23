//! Weld, smooth and cast modifier cases (mod-weld track): one modifier on a
//! fresh stack, evaluated (no cache). The generator mirrors
//! `gen_grid_split_noisy` in `bench-blender/mod_weld_bench.py`.

use crate::{f, gen_grid_split, u, Input, Runner};
use meshforge::modifiers::{CastShape, ModAxis, ModifierKind, ModifierStack, WeldMode};
use meshforge::Mesh;
use serde_json::{json, Value};

/// Generators of this module (`None`: not ours).
pub fn gen(name: &str, p: &Value) -> Option<Result<Input, String>> {
    Some(match name {
        // `grid_split_noisy {n, size, noise, seed}`: `grid_split` (every
        // face owns its 4 corners) with corner i's coordinate k (its f32
        // value) moved by noise (2 u - 1), u = (((3 i + k) 2654435761 +
        // 97 seed) mod 2^32) / 2^32.
        "grid_split_noisy" => (|| {
            let mut g = gen_grid_split(u(p, "n")?, f(p, "size", 2.0), [0.0; 3]);
            let (noise, seed) = (f(p, "noise", 1e-4), p["seed"].as_u64().unwrap_or(0));
            for (i, q) in g.pos.iter_mut().enumerate() {
                for (k, c) in q.iter_mut().enumerate() {
                    let h = ((3 * i + k) as u64)
                        .wrapping_mul(2654435761)
                        .wrapping_add(seed * 97)
                        % (1 << 32);
                    *c = (*c as f64 + noise * (2.0 * h as f64 / 4294967296.0 - 1.0)) as f32;
                }
            }
            Ok(g)
        })(),
        _ => return None,
    })
}

fn axes(p: &Value) -> Option<String> {
    p.get("axes").and_then(Value::as_str).map(str::to_string)
}

/// Ops of this module (`None`: not ours).
pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    let kind = match op {
        "mod_weld" => ModifierKind::Weld {
            distance: f(p, "distance", 1e-3) as f32,
            mode: match p["mode"].as_str().unwrap_or("all") {
                "all" => WeldMode::All,
                "connected" => WeldMode::Connected,
                m => return Some(Err(format!("bad weld mode {m}"))),
            },
        },
        "mod_smooth" => ModifierKind::Smooth {
            factor: f(p, "factor", 0.5) as f32,
            repeat: p["repeat"].as_u64().unwrap_or(1) as u32,
            axes: axes(p),
        },
        "mod_cast" => ModifierKind::Cast {
            shape: match p["shape"].as_str().unwrap_or("sphere") {
                "sphere" => CastShape::Sphere,
                "cylinder" => CastShape::Cylinder,
                "cuboid" => CastShape::Cuboid,
                s => return Some(Err(format!("bad cast shape {s}"))),
            },
            factor: f(p, "factor", 0.5) as f32,
            radius: f(p, "radius", 0.0) as f32,
            size: f(p, "size", 0.0) as f32,
            size_from_radius: p["size_from_radius"].as_bool().unwrap_or(true),
            axes: axes(p),
            center: None,
            // Blender's cylinder runs along Z; the inputs are shared as is.
            cylinder_axis: Some(ModAxis::Z),
        },
        _ => return None,
    };
    if let Err(e) = kind.validate() {
        return Some(Err(format!("{}: {}", e.field, e.reason)));
    }
    let view = match crate::deform::eval_view_mode(p) {
        Ok(v) => v,
        Err(e) => return Some(Err(e)),
    };
    Some(Ok((
        format!(
            "meshforge::modifiers::ModifierStack with one {} stage (fresh stack, no cache; includes the stack's content hash of the input{}); {}",
            op.trim_start_matches("mod_"),
            if op == "mod_weld" {
                "; the weld builds its output straight from the input, no copy"
            } else {
                " and the copy of the input's positions the stage moves"
            },
            crate::deform::eval_timed(view)
        ),
        Box::new(move |m: Mesh| {
            let mut st = ModifierStack::new();
            st.push(kind.clone());
            let (t, stages, out) = crate::deform::timed_eval(&st, &m, view, || ());
            let s = &stages[0];
            if let Some(e) = &s.error {
                return Err(format!("stage failed: {e}"));
            }
            let warnings = s.warnings.clone();
            Ok((t, out, json!({ "warnings": warnings })))
        }) as Runner,
    )))
}
