//! Shared plumbing for the glb-in / glb-out bindings (weights, decimate):
//! the result type, command-API-shaped errors and option parsing.

use meshforge::io::gltf;
use meshforge::Scene;
use serde_json::{json, Map, Value};
use wasm_bindgen::prelude::*;

/// The result of a glb call (weights, decimate): a JSON report and, on
/// success, glb bytes.
#[wasm_bindgen]
pub struct GlbResult {
    ok: bool,
    report: String,
    glb: Vec<u8>,
}

#[wasm_bindgen]
impl GlbResult {
    /// Whether the call succeeded.
    pub fn ok(&self) -> bool {
        self.ok
    }
    /// The JSON report (`{"ok":true,...}` or `{"ok":false,"error":{...}}`).
    pub fn report_json(&self) -> String {
        self.report.clone()
    }
    /// `Uint8Array` with the result glb (empty on error). Moves the bytes
    /// out: a second call returns an empty array.
    pub fn glb(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.glb)
    }
}

pub(crate) struct Fail {
    code: &'static str,
    message: String,
    hint: String,
}

pub(crate) fn fail(
    code: &'static str,
    message: impl Into<String>,
    hint: impl Into<String>,
) -> Fail {
    Fail {
        code,
        message: message.into(),
        hint: hint.into(),
    }
}

pub(crate) fn finish(r: Result<(Value, Vec<u8>), Fail>) -> GlbResult {
    match r {
        Ok((mut v, glb)) => {
            v["ok"] = json!(true);
            v["glb_bytes"] = json!(glb.len());
            GlbResult {
                ok: true,
                report: v.to_string(),
                glb,
            }
        }
        Err(f) => GlbResult {
            ok: false,
            report: json!({"ok": false, "error": {"code": f.code, "message": f.message, "hint": f.hint}})
                .to_string(),
            glb: Vec::new(),
        },
    }
}

/// Parses an options object, rejecting unknown keys. `""` means `{}`.
pub(crate) fn options(json: &str, known: &[&str]) -> Result<Map<String, Value>, Fail> {
    if json.trim().is_empty() {
        return Ok(Map::new());
    }
    let v: Value = serde_json::from_str(json).map_err(|e| {
        fail(
            "parse",
            format!("options are not JSON: {e}"),
            "pass a JSON object such as {} or \"\"",
        )
    })?;
    let Value::Object(m) = v else {
        return Err(fail(
            "parse",
            "options must be a JSON object",
            "pass {} or \"\"",
        ));
    };
    if let Some(k) = m.keys().find(|k| !known.contains(&k.as_str())) {
        return Err(fail(
            "parse",
            format!("unknown option '{k}'"),
            format!("known options: {}", known.join(", ")),
        ));
    }
    Ok(m)
}

pub(crate) fn import(bytes: &[u8], what: &str) -> Result<Scene, Fail> {
    gltf::import(bytes).map_err(|e| {
        fail(
            "import",
            format!("cannot import the {what}: {e}"),
            "pass the bytes of a binary glTF 2.0 file (.glb)",
        )
    })
}

pub(crate) fn export(scene: &Scene) -> Result<Vec<u8>, Fail> {
    gltf::export_glb(scene).map_err(|e| {
        fail(
            "export",
            format!("cannot encode the glb: {e}"),
            "this is a meshforge bug; please report it",
        )
    })
}
