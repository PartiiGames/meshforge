//! Curve cases (curves track): curve_to_mesh, the curve_deform modifier and
//! text on a curve. `op_params.curve` is curve_create's `splines` / `flat` /
//! `twist`, `op_params.mesh` curve_to_mesh's options and `op_params.modifier`
//! the modifier JSON; `bench-blender/curve_bench.py` maps the same JSON onto
//! Blender's curve objects.

use crate::deform::{eval_timed, eval_view_mode, timed_eval};
use crate::shapes::{load_font, text_options};
use crate::{timed, u, Runner};
use meshforge::command::Session;
use meshforge::curve::{curve_to_mesh, Curve, CurveMeshOptions};
use meshforge::modifiers::{ModifierKind, ModifierStack, Operand};
use meshforge::text::build_text_on_curve;
use meshforge::Mesh;
use serde_json::{json, Value};
use std::sync::Arc;

/// The curve of curve_create JSON, read by the command layer.
fn curve(spec: &Value) -> Result<Curve, String> {
    let mut cmd = spec.clone();
    cmd["op"] = json!("curve_create");
    cmd["name"] = json!("c");
    let mut s = Session::new();
    let out = s.apply_json(&cmd.to_string());
    s.object("c")
        .and_then(|o| o.curve().cloned())
        .ok_or(format!("op_params.curve: {out}"))
}

/// Ops of this module (`None`: not ours).
pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    Some(match op {
        "curve_to_mesh" => to_mesh(p),
        "curve_deform" => deform(p),
        "text_on_curve" => text(p),
        _ => return None,
    })
}

fn to_mesh(p: &Value) -> Result<(String, Runner), String> {
    let c = curve(&p["curve"])?;
    let o = &p["mesh"];
    let known = ["bevel_depth", "bevel_resolution", "extrude", "caps"];
    if let Some(k) = o
        .as_object()
        .and_then(|m| m.keys().find(|k| !known.contains(&k.as_str())))
    {
        return Err(format!("op_params.mesh.{k}: not used by the bench"));
    }
    let g = |k: &str, d: f64| o[k].as_f64().unwrap_or(d);
    let (depth, res) = (g("bevel_depth", 0.0), g("bevel_resolution", 4.0) as u32);
    let (extrude, caps) = (g("extrude", 0.0), o["caps"].as_bool().unwrap_or(true));
    Ok((
        "meshforge::curve::curve_to_mesh (sampling, frames, surface, UVs)".into(),
        Box::new(move |_| {
            let o = CurveMeshOptions {
                bevel_depth: depth,
                bevel_resolution: res,
                extrude,
                caps,
                ..Default::default()
            };
            let (t, r) = timed(|| curve_to_mesh(&c, &o));
            let r = r.map_err(|(f, e)| format!("{f}: {e}"))?;
            let extra = json!({
                "closed": r.mesh.boundary_loops().is_empty() && r.mesh.validate().is_ok(),
                "warnings": r.warnings,
            });
            Ok((t, r.mesh, extra))
        }),
    ))
}

fn deform(p: &Value) -> Result<(String, Runner), String> {
    let c = Arc::new(curve(&p["curve"])?);
    let mut w = p["modifier"].clone();
    w["type"] = json!("curve_deform");
    w["curve"] = json!("c");
    let kind: ModifierKind =
        serde_json::from_value(w).map_err(|e| format!("op_params.modifier: {e}"))?;
    let view = eval_view_mode(p)?;
    Ok((
        format!(
            "meshforge::modifiers::ModifierStack of one curve_deform modifier; fresh stack, no cache; {}",
            eval_timed(view)
        ),
        Box::new(move |m: Mesh| {
            let mut st = ModifierStack::new();
            st.push(kind.clone());
            st.set_operand("c", Operand::Curve(c.clone()));
            let (t, stages, out) = timed_eval(&st, &m, view, || ());
            if let Some(e) = &stages[0].error {
                return Err(format!("stage failed: {e}"));
            }
            Ok((t, out, json!({"warnings": stages[0].warnings})))
        }),
    ))
}

fn text(p: &Value) -> Result<(String, Runner), String> {
    let c = curve(&p["curve"])?;
    let font = load_font(p)?;
    let text = p["text"]
        .as_str()
        .ok_or("op_params.text missing")?
        .to_string();
    let o = text_options(p, u(p, "curve_segments")?);
    Ok((
        "meshforge::text::build_text_on_curve (TrueType, left / baseline)".into(),
        Box::new(move |_| {
            let (t, r) = timed(|| build_text_on_curve(&text, &font, &o, &c, 0.0));
            let r = r
                .ok_or("the curve has no first spline")?
                .map_err(|e| e.to_string())?;
            let extra = json!({"overhang": r.overhang, "curve_length": r.curve_length});
            let m = r.build.meshes.into_iter().next().ok_or("no mesh")?;
            Ok((t, m, extra))
        }),
    ))
}
