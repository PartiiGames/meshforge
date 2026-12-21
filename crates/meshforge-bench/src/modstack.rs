//! Modifier-stack cases (mod-boolean track): a whole stack evaluated in
//! order, ending in a live boolean with a second object that has its own
//! modifier. The generator mirrors `gen_half_sheet` in
//! `bench-blender/modstack_bench.py`.

use crate::{f, gen_cylinder, timed, u, Input, Runner};
use meshforge::modifiers::{
    BooleanModifierMode, ModAxis, ModifierKind, ModifierStack, Operand,
};
use meshforge::ops::WidthMode;
use meshforge::Mesh;
use serde_json::{json, Value};
use std::sync::Arc;

/// Generators of this module (`None`: not ours).
pub fn gen(name: &str, p: &Value) -> Option<Result<Input, String>> {
    Some(match name {
        // `half_sheet {n, amp}`: an n x n grid over x in [0, 1], y in
        // [-0.5, 0.5], z = amp (1 - x^2); vertex (i, j) at j (n + 1) + i,
        // quads [v, v+1, v+1+w, v+w] (normal +z). Open, with its x = 0 edge
        // on the mirror plane.
        "half_sheet" => (|| {
            let n = u(p, "n")?;
            let amp = f(p, "amp", 0.2);
            let mut g = Input::new();
            for j in 0..=n {
                for i in 0..=n {
                    let x = i as f64 / n as f64;
                    g.p(x, -0.5 + j as f64 / n as f64, amp * (1.0 - x * x));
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
        _ => return None,
    })
}

fn vec3(p: &Value, k: &str) -> Result<[f32; 3], String> {
    let a = p.get(k).and_then(Value::as_array).ok_or(format!("{k} missing"))?;
    let mut o = [0f32; 3];
    for (i, x) in o.iter_mut().enumerate() {
        *x = a.get(i).and_then(Value::as_f64).ok_or(format!("{k}[{i}]"))? as f32;
    }
    Ok(o)
}

fn array(p: &Value) -> Result<ModifierKind, String> {
    Ok(ModifierKind::Array {
        count: u(p, "count")?,
        offset: Some(vec3(p, "offset")?),
        axis: None,
        angle_deg: None,
        center: None,
        merge_distance: 0.0,
        count2: None,
        offset2: None,
        count3: None,
        offset3: None,
        rotate_copies: None,
    })
}

/// Ops of this module (`None`: not ours).
pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    if op != "modifier_stack" {
        return None;
    }
    Some((|| {
        let s = &p["solidify"];
        let b = &p["bevel"];
        let mode = match p["boolean"]["mode"].as_str().unwrap_or("difference") {
            "union" => BooleanModifierMode::Union,
            "difference" => BooleanModifierMode::Difference,
            "intersection" => BooleanModifierMode::Intersection,
            m => return Err(format!("bad boolean mode {m}")),
        };
        let host = vec![
            ModifierKind::Mirror {
                axis: ModAxis::X,
                merge_distance: f(p, "mirror_merge", 1e-4) as f32,
            },
            ModifierKind::Solidify {
                thickness: f(s, "thickness", 0.08) as f32,
                offset: f(s, "offset", -1.0) as f32,
                even_thickness: false,
                fill_rim: true,
            },
            ModifierKind::Bevel {
                width: f(b, "width", 0.02) as f32,
                segments: u(b, "segments")?,
                profile: 0.5,
                angle_deg: Some(f(b, "angle_deg", 30.0) as f32),
                width_mode: WidthMode::Offset,
                clamp: true,
                harden_normals: false,
            },
            array(&p["array"])?,
            ModifierKind::Subdivide {
                levels: u(&p["subdivide"], "levels")?,
            },
            ModifierKind::Boolean {
                with: "cutter".into(),
                mode,
            },
        ];
        // The cutter: a cylinder along z with its own array modifier.
        let c = &p["boolean"]["cutter"];
        let mut g = Input::new();
        let cc = c["center"].as_array().ok_or("cutter.center missing")?;
        let cc: [f64; 3] = std::array::from_fn(|i| cc.get(i).and_then(Value::as_f64).unwrap_or(0.0));
        gen_cylinder(
            &mut g,
            u(c, "segments")?,
            f(c, "radius", 0.15),
            f(c, "height", 1.0),
            cc,
        );
        let cutter = g.mesh()?;
        let cutter_mods = vec![array(&p["boolean"]["cutter_array"])?];
        Ok((
            "meshforge::modifiers::ModifierStack::evaluate: mirror, solidify, bevel, array, subdivide, boolean (with an arrayed cylinder, its own stack evaluated too); fresh stacks, no cache".into(),
            Box::new(move |m: Mesh| {
                let mut hs = ModifierStack::new();
                for k in &host {
                    hs.push(k.clone());
                }
                let mut cs = ModifierStack::new();
                for k in &cutter_mods {
                    cs.push(k.clone());
                }
                let (t, ev) = timed(|| {
                    let ce = cs.evaluate(&cutter);
                    hs.set_operand("cutter", Operand::Mesh(ce.mesh));
                    hs.evaluate(&m)
                });
                if let Some((i, e)) = ev
                    .stages
                    .iter()
                    .enumerate()
                    .find_map(|(i, s)| s.error.as_ref().map(|e| (i, e)))
                {
                    return Err(format!("stage {i} failed: {e}"));
                }
                let stages: Vec<Value> = ev
                    .stages
                    .iter()
                    .map(|s| json!({"type": s.type_name, "faces": s.faces, "warnings": s.warnings}))
                    .collect();
                let out: Mesh = Arc::try_unwrap(ev.mesh).unwrap_or_else(|a| (*a).clone());
                let closed = out.boundary_loops().is_empty() && out.validate().is_ok();
                let extra = json!({
                    "stages": stages,
                    "closed": closed,
                    "volume": meshforge::ops::signed_volume(&out),
                });
                Ok((t, out, extra))
            }) as Runner,
        ))
    })())
}
