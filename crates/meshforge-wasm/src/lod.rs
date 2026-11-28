//! Simplification for JavaScript (`decimate` feature): glb in, a decimated
//! glb plus a JSON report out. Skin weights, UVs and skeletons are kept, so a
//! skinned body can be cut into LOD tiers after weighting.

use crate::glb::{export, fail, finish, import, options, Fail, GlbResult};
use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

/// Decimates every mesh in `glb` (quadric edge collapse; the output is
/// triangles). `options_json` gives exactly one target:
/// `{"ratio": 0.5}` (keep that fraction of each mesh's triangles),
/// `{"triangles": 5000}` (at most that many per mesh) or `{"error": 0.001}`
/// (collapse while the error stays below that fraction of the bounding-box
/// diagonal); optional `"lock_boundary": true`.
#[wasm_bindgen]
pub fn decimate_glb(glb: &[u8], options_json: &str) -> GlbResult {
    finish(decimate_impl(glb, options_json))
}

fn decimate_impl(glb: &[u8], options_json: &str) -> Result<(Value, Vec<u8>), Fail> {
    let o = options(
        options_json,
        &["ratio", "triangles", "error", "lock_boundary"],
    )?;
    let num = |k: &str| o.get(k).map(|v| v.as_f64());
    let hint = "give exactly one of {\"ratio\":0.5}, {\"triangles\":5000}, {\"error\":0.001}";
    let target = match (num("ratio"), num("triangles"), num("error")) {
        (Some(Some(r)), None, None) if r > 0.0 && r <= 1.0 => DecimateTarget::Ratio(r as f32),
        (None, Some(Some(t)), None) if t >= 0.0 && t.fract() == 0.0 => {
            DecimateTarget::Triangles(t as usize)
        }
        (None, None, Some(Some(e))) if e.is_finite() && e >= 0.0 => DecimateTarget::Error(e as f32),
        _ => {
            return Err(fail(
                "invalid_argument",
                "need exactly one target: ratio in (0, 1], triangles >= 0 (integer) or error >= 0",
                hint,
            ))
        }
    };
    let lock_boundary = match o.get("lock_boundary") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| {
            fail(
                "invalid_argument",
                "lock_boundary must be true or false",
                hint,
            )
        })?,
    };
    let mut scene = import(glb, "glb")?;
    if scene.objects.is_empty() {
        return Err(fail(
            "empty",
            "the glb has no meshes",
            "pass a glb with at least one mesh",
        ));
    }
    let opts = DecimateOptions {
        lock_boundary,
        ..Default::default()
    };
    let mut per = Vec::new();
    for ob in &mut scene.objects {
        let r = decimate(&mut ob.mesh, target, &opts).map_err(|e| {
            fail(
                "op_failed",
                format!("decimate '{}' failed: {e}", ob.name),
                "check the mesh, or try a different target",
            )
        })?;
        per.push(json!({
            "object": ob.name,
            "triangles_before": r.triangles_before,
            "triangles_after": r.triangles_after,
            "reached_target": r.reached_target,
            "max_error": r.max_error,
        }));
    }
    let out = export(&scene)?;
    Ok((json!({"objects": per}), out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshforge::io::gltf;
    use meshforge::{Mesh, Scene};

    #[test]
    fn halves_a_sphere() {
        let scene = Scene::from_mesh("s", Mesh::uv_sphere(1.0, 32, 16));
        let glb = gltf::export_glb(&scene).unwrap();
        let mut r = decimate_glb(&glb, r#"{"ratio":0.5}"#);
        assert!(r.ok(), "{}", r.report_json());
        let v: Value = serde_json::from_str(&r.report_json()).unwrap();
        let o = &v["objects"][0];
        assert!(
            o["triangles_after"].as_u64().unwrap() * 2 <= o["triangles_before"].as_u64().unwrap()
        );
        assert!(!gltf::import(&r.glb()).unwrap().objects.is_empty());
        let r = decimate_glb(&glb, r#"{"ratio":0.5,"triangles":3}"#);
        let v: Value = serde_json::from_str(&r.report_json()).unwrap();
        assert_eq!(v["error"]["code"], "invalid_argument");
    }
}
