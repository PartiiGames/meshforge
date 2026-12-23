//! Shrinkwrap and wireframe modifier cases (mod-wrap track): one live
//! stage evaluated in a fresh stack (the shrinkwrap's target built from
//! its own generator spec). The Blender side is
//! `bench-blender/modwrap_bench.py`.

use crate::{gen_input, timed, Runner};
use meshforge::modifiers::{
    AxisArg, CullFace, ModAxis, ModifierKind, ModifierStack, Operand, SnapMode, WrapMethod,
};
use meshforge::ops::fit::FitTarget;
use meshforge::Mesh;
use serde_json::{json, Value};
use std::sync::Arc;

fn b(p: &Value, k: &str, d: bool) -> bool {
    p.get(k).and_then(Value::as_bool).unwrap_or(d)
}

fn num(p: &Value, k: &str, d: f64) -> f32 {
    p.get(k).and_then(Value::as_f64).unwrap_or(d) as f32
}

fn kind(op: &str, p: &Value) -> Result<ModifierKind, String> {
    Ok(match op {
        "shrinkwrap_modifier" => {
            let s = |k: &str, d: &str| p.get(k).and_then(Value::as_str).unwrap_or(d).to_string();
            let mode = match s("mode", "nearest").as_str() {
                "nearest" => WrapMethod::Nearest,
                "project" => WrapMethod::Project,
                "nearest_vertex" => WrapMethod::NearestVertex,
                m => return Err(format!("bad mode {m}")),
            };
            let snap = match s("snap", "on_surface").as_str() {
                "on_surface" => SnapMode::OnSurface,
                "inside" => SnapMode::Inside,
                "outside" => SnapMode::Outside,
                "outside_surface" => SnapMode::OutsideSurface,
                "above_surface" => SnapMode::AboveSurface,
                m => return Err(format!("bad snap {m}")),
            };
            let project = mode == WrapMethod::Project;
            let axis = match p.get("axis").and_then(Value::as_str) {
                Some("x") => Some(AxisArg::Named(ModAxis::X)),
                Some("y") => Some(AxisArg::Named(ModAxis::Y)),
                Some("z") => Some(AxisArg::Named(ModAxis::Z)),
                Some(a) => return Err(format!("bad axis {a}")),
                None => None,
            };
            let cull = match s("cull", "off").as_str() {
                "off" => CullFace::Off,
                "front" => CullFace::Front,
                "back" => CullFace::Back,
                c => return Err(format!("bad cull {c}")),
            };
            ModifierKind::Shrinkwrap {
                target: "target".into(),
                mode,
                snap,
                offset: num(p, "offset", 0.0),
                axis,
                positive: project.then(|| b(p, "positive", true)),
                negative: project.then(|| b(p, "negative", false)),
                cull: project.then_some(cull),
                invert_cull: None,
                limit: project.then(|| num(p, "limit", 0.0)),
            }
        }
        "wireframe_modifier" => ModifierKind::Wireframe {
            thickness: num(p, "thickness", 0.02),
            offset: num(p, "offset", 0.0),
            even_thickness: b(p, "even_thickness", true),
            relative_thickness: b(p, "relative_thickness", false),
            replace_original: b(p, "replace_original", true),
            boundary: b(p, "boundary", false),
        },
        _ => return Err(format!("not a mod-wrap op: {op}")),
    })
}

/// Ops of this module (`None`: not ours).
pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    if op != "shrinkwrap_modifier" && op != "wireframe_modifier" {
        return None;
    }
    Some((|| {
        let k = kind(op, p)?;
        k.validate()
            .map_err(|e| format!("{}: {}", e.field, e.reason))?;
        let target: Option<Arc<Mesh>> = match p.get("target") {
            Some(t) if op == "shrinkwrap_modifier" => Some(Arc::new(gen_input(t)?.mesh()?)),
            _ => None,
        };
        let offset = num(p, "offset", 0.0);
        let what = if target.is_some() {
            "meshforge::modifiers::ModifierStack::evaluate: one shrinkwrap stage, its target set with set_operand; fresh stack, no cache"
        } else {
            "meshforge::modifiers::ModifierStack::evaluate: one wireframe stage; fresh stack, no cache"
        };
        Ok((
            what.into(),
            Box::new(move |m: Mesh| {
                let mut st = ModifierStack::new();
                st.push(k.clone());
                let input = target.as_ref().map(|_| m.clone());
                let (t, ev) = timed(|| {
                    if let Some(t) = &target {
                        st.set_operand("target", Operand::Mesh(t.clone()));
                    }
                    st.evaluate(&m)
                });
                if let Some(e) = ev.stages.iter().find_map(|s| s.error.as_ref()) {
                    return Err(format!("stage failed: {e}"));
                }
                let warnings: Vec<&String> = ev.stages.iter().flat_map(|s| &s.warnings).collect();
                let out: Mesh = Arc::try_unwrap(ev.mesh).unwrap_or_else(|a| (*a).clone());
                let closed = out.boundary_loops().is_empty() && out.validate().is_ok();
                let mut extra = json!({
                    "warnings": warnings,
                    "closed": closed,
                    "volume": meshforge::ops::signed_volume(&out),
                });
                // Untimed: each moved vertex's distance to the target
                // surface, minus |offset|.
                if let (Some(t), Some(input)) = (&target, &input) {
                    let ft = FitTarget::new(t).ok_or("target has no faces")?;
                    let (mut worst, mut total, mut moved) = (0f64, 0f64, 0usize);
                    for v in out.vertices() {
                        let p = out.position(v);
                        if p == input.position(v) {
                            continue;
                        }
                        let d = ft.nearest(p).map_or(0.0, |s| s.dist);
                        let e = (d - offset.abs()).abs() as f64;
                        worst = worst.max(e);
                        total += e;
                        moved += 1;
                    }
                    extra["moved"] = json!(moved);
                    extra["offset_error_max"] = json!(worst);
                    extra["offset_error_mean"] =
                        json!(if moved > 0 { total / moved as f64 } else { 0.0 });
                    // Inputs of the vertices that did not move (at most 8).
                    let stayed: Vec<[f32; 3]> = out
                        .vertices()
                        .filter(|&v| out.position(v) == input.position(v))
                        .take(8)
                        .map(|v| input.position(v))
                        .collect();
                    extra["stayed"] = json!(stayed);
                }
                if std::env::var_os("MODWRAP_PROFILE").is_some() {
                    extra["profile_ms"] = profile(&m, target.as_deref(), &k);
                }
                Ok((t, out, extra))
            }) as Runner,
        ))
    })())
}

/// Untimed phase times (ms) of one evaluation, for MODWRAP_PROFILE runs.
fn profile(m: &Mesh, target: Option<&Mesh>, k: &ModifierKind) -> Value {
    use std::time::Instant;
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let h = meshforge::modifiers::mesh_content_hash(m);
    let hash = ms(t);
    let t = Instant::now();
    let mut c = m.clone();
    let clone = ms(t);
    let t = Instant::now();
    let ok = c.validate().is_ok();
    let validate = ms(t);
    let t = Instant::now();
    let nl = m.vertex_normals().len();
    let normals = ms(t);
    let mut out = json!({"hash": hash, "clone": clone, "validate": validate, "normals": normals, "_": [h, ok, nl]});
    if let (Some(tg), ModifierKind::Shrinkwrap { .. }) = (target, k) {
        let t = Instant::now();
        let th = meshforge::modifiers::mesh_content_hash(tg);
        out["target_hash"] = json!(ms(t));
        let t = Instant::now();
        let ft = FitTarget::new(tg).map(|f| f.nearest([0.0; 3]).is_some());
        out["fit_target"] = json!(ms(t));
        out["_t"] = json!([th, ft]);
        if let Ok(o) = k.wrap_options() {
            let t = Instant::now();
            let r = meshforge::modifiers::shrinkwrap_to(&mut c, tg, &o);
            out["shrinkwrap_to"] = json!(ms(t));
            out["report"] = json!([r.moved, r.missed, r.kept]);
        }
    }
    out
}
