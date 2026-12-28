//! The JSON command session and preview buffers (`command` feature).

use std::cell::RefCell;

use crate::render::ImageKeys;
use meshforge::command;
use meshforge::command::hints::{self, HintEnv};
use wasm_bindgen::prelude::*;

/// How hints read in the browser runtime (the CLI has its own wording; the
/// hint logic itself is the core's, shared with the CLI).
pub(crate) struct JsEnv;

impl HintEnv for JsEnv {
    fn run_with(&self, _object: &str, cmd: &str) -> String {
        format!("Run s.apply({cmd})")
    }
    fn ops_ref(&self, op: Option<&str>) -> String {
        match op {
            Some(o) => format!("meshforge.schema().ops, op \"{o}\""),
            None => "meshforge.schema()".into(),
        }
    }
    fn naming(&self) -> String {
        "Objects are named by the \"name\" of create_primitive, create_text, duplicate, join or an import; s.objects() lists them".into()
    }
    fn empty_session(&self) -> String {
        "the session is empty: start with {\"op\":\"create_primitive\",\"kind\":\"cube\",\"name\":\"box\"}".into()
    }
    fn raise_limit(&self, limit: u64, total: bool) -> String {
        let (opt, key) = if total {
            ("maxTotalFaces", "max_total_faces")
        } else {
            ("maxFaces", "max_faces")
        };
        let more = limit.saturating_mul(2).max(1);
        format!("raise the limit ({limit}) with meshforge.session({{ {opt}: N }}), or s.apply({{\"op\":\"set_limits\",\"{key}\":{more}}}) before this command")
    }
}

/// Core options for runtime sessions: a batch is one undo step.
fn runtime_options(max_faces: u64, max_total_faces: u64) -> command::SessionOptions {
    command::SessionOptions {
        max_faces,
        max_total_faces,
        batch_undo_step: true,
        ..Default::default()
    }
}

/// A modelling session (objects, selections, undo history).
#[wasm_bindgen]
pub struct Session {
    inner: command::Session,
    images: RefCell<ImageKeys>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl Session {
    /// An empty session.
    #[wasm_bindgen(constructor)]
    pub fn new() -> Session {
        Session {
            inner: command::Session::with_options(runtime_options(0, 0)),
            images: RefCell::default(),
        }
    }

    /// An empty session with face budgets (`0` = the default; values are
    /// clamped like `set_limits`). JS numbers, so no BigInt is needed.
    pub fn with_limits(max_faces: f64, max_total_faces: f64) -> Session {
        let n = |x: f64| {
            if x.is_finite() && x >= 1.0 {
                x as u64
            } else {
                0
            }
        };
        Session {
            inner: command::Session::with_options(runtime_options(
                n(max_faces),
                n(max_total_faces),
            )),
            images: RefCell::default(),
        }
    }

    /// `[max_faces, max_total_faces, total_faces]` of the session.
    pub fn limits(&self) -> Vec<f64> {
        vec![
            self.inner.max_faces() as f64,
            self.inner.max_total_faces() as f64,
            self.inner.total_faces() as f64,
        ]
    }

    /// `[undo, redo]` steps available.
    pub fn history(&self) -> Vec<u32> {
        let h = self.inner.history();
        vec![h.undo as u32, h.redo as u32]
    }

    /// Indexed render data for `object` (normals as `export_glb`:
    /// `"object"` (the default), `"auto"` with `angle_deg`, `"flat"`,
    /// `"smooth"` or `"keep"`), triangles grouped
    /// by material. `cage`: the object's own mesh instead of its evaluated
    /// modifier stack (and pose). `undefined` if the object does not exist;
    /// throws on a bad `normals` / `angle_deg`, and for a set of instances
    /// with more faces together than `max_total_faces`.
    pub fn render_data(
        &self,
        object: &str,
        normals: &str,
        angle_deg: f32,
        cage: bool,
    ) -> Result<Option<crate::render::RenderData>, JsError> {
        let mode =
            crate::render::parse_normals(normals, angle_deg).map_err(|e| JsError::new(&e))?;
        let Some(o) = self.inner.object(object) else {
            return Ok(None);
        };
        let mut keys = self.images.borrow_mut();
        keys.prune();
        let d = if cage || (o.modifiers.is_empty() && o.pose().is_none()) {
            crate::render::render_data(&*self.world(o)?, &self.inner, mode, &mut keys)
        } else {
            let m = self
                .inner
                .display_mesh(object)
                .unwrap_or_else(|| o.evaluated());
            crate::render::render_data(&m, &self.inner, mode, &mut keys)
        };
        d.map(Some).map_err(|e| JsError::new(&e))
    }

    /// Content keys of the image files `render_data` has named that the
    /// session still holds (JS lets go of its copies of the others).
    pub fn image_keys(&self) -> Vec<String> {
        self.images.borrow().keys()
    }

    /// Applies a JSON command (or array of commands) and returns the JSON
    /// reply. An array is one undo step. A failed reply carries the same
    /// fix `hint` as the CLI's (and a batch's message says which command
    /// failed: "command 2 (boolean) failed: ...").
    pub fn apply_json(&mut self, json: &str) -> String {
        let out = self.inner.apply_json(json);
        self.images.get_mut().prune(); // frees replaced images at once
        // Cheap pre-check; annotate_failure reads the real top-level "ok".
        if !out.contains(r#""ok":false"#) {
            return out;
        }
        let (Ok(mut reply), cmds) = (
            serde_json::from_str::<serde_json::Value>(&out),
            serde_json::from_str::<serde_json::Value>(json).unwrap_or(serde_json::Value::Null),
        ) else {
            return out;
        };
        hints::annotate_failure(&mut reply, &cmds, &JsEnv);
        reply.to_string()
    }

    /// Render buffers for `object` with its modifier stack evaluated (and
    /// its pose applied, see the `pose` command), or
    /// `undefined` if it does not exist. `flat`: faceted, one render vertex
    /// per triangle corner, with UVs; otherwise smooth, one render vertex per
    /// mesh vertex. With modifiers, `tri_faces` index the evaluated mesh.
    /// Throws for a set of instances with more faces together than
    /// `max_total_faces`.
    pub fn mesh_buffers(&self, object: &str, flat: bool) -> Result<Option<MeshBuffers>, JsError> {
        self.check(object)?;
        Ok(self
            .inner
            .preview_buffers(object, flat)
            .map(|b| MeshBuffers { inner: b }))
    }

    /// Render buffers for `object`'s own mesh (the cage that edits,
    /// selections and face ids refer to), ignoring modifiers. Throws like
    /// `mesh_buffers`.
    pub fn cage_buffers(&self, object: &str, flat: bool) -> Result<Option<MeshBuffers>, JsError> {
        self.check(object)?;
        Ok(self
            .inner
            .cage_preview_buffers(object, flat)
            .map(|b| MeshBuffers { inner: b }))
    }

    /// Number of enabled modifiers on `object` (0 if it does not exist):
    /// when non-zero, the evaluated mesh differs from the cage.
    pub fn modifier_count(&self, object: &str) -> usize {
        self.inner.object(object).map_or(0, |o| {
            o.modifiers.entries().iter().filter(|e| e.enabled).count()
        })
    }

    /// Selected ids of `object` (faces or vertices, see `selection_domain`).
    pub fn selection(&self, object: &str) -> Vec<u32> {
        self.inner
            .object(object)
            .map(|o| o.selection.ids.clone())
            .unwrap_or_default()
    }

    /// `"faces"` or `"vertices"` (`""` if the object does not exist).
    pub fn selection_domain(&self, object: &str) -> String {
        match self.inner.object(object).map(|o| o.selection.domain) {
            Some(command::Domain::Faces) => "faces".into(),
            Some(command::Domain::Vertices) => "vertices".into(),
            None => String::new(),
        }
    }

    /// Positions (`x, y, z` each) of the selected vertices of `object`, or of
    /// the selected faces' vertices. Throws like `mesh_buffers`.
    pub fn selected_vertex_positions(&self, object: &str) -> Result<Vec<f32>, JsError> {
        let Some(o) = self.inner.object(object) else {
            return Ok(Vec::new());
        };
        if o.selection.ids.is_empty() {
            return Ok(Vec::new());
        }
        let m = self.world(o)?;
        let ids = match o.selection.domain {
            command::Domain::Vertices => o.selection.ids.clone(),
            command::Domain::Faces => {
                let mut v: Vec<u32> = o
                    .selection
                    .ids
                    .iter()
                    .flat_map(|&f| m.face_vertices(meshforge::FaceId::new(f)))
                    .map(|v| v.raw())
                    .collect();
                v.sort_unstable();
                v.dedup();
                v
            }
        };
        let p = m.positions();
        Ok(ids.iter().flat_map(|&v| p[v as usize]).collect())
    }

    /// Object names in creation order.
    pub fn object_names(&self) -> Vec<String> {
        self.inner
            .objects()
            .iter()
            .map(|o| o.name.clone())
            .collect()
    }
}

impl Session {
    fn check(&self, object: &str) -> Result<(), JsError> {
        self.inner
            .check_copies("preview", &[object])
            .map_err(|e| JsError::new(&e.to_string()))
    }

    fn world<'a>(&self, o: &'a command::SessionObject) -> Result<std::borrow::Cow<'a, meshforge::Mesh>, JsError> {
        o.world_mesh("preview", self.inner.max_total_faces())
            .map_err(|e| JsError::new(&e.to_string()))
    }
}

/// Triangle buffers for one object. Each getter moves its array out (the
/// second call returns an empty array), so read each once.
#[wasm_bindgen]
pub struct MeshBuffers {
    inner: command::PreviewBuffers,
}

#[wasm_bindgen]
impl MeshBuffers {
    /// `Float32Array` of `x, y, z` per render vertex.
    pub fn positions(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.inner.positions)
    }
    /// `Float32Array` of unit normals per render vertex.
    pub fn normals(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.inner.normals)
    }
    /// `Float32Array` of `u, v` per render vertex, or `undefined`.
    pub fn uvs(&mut self) -> Option<Vec<f32>> {
        self.inner.uvs.take()
    }
    /// `Uint32Array` of triangle indices.
    pub fn indices(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.inner.indices)
    }
    /// `Uint32Array` face id per triangle.
    pub fn tri_faces(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.inner.tri_faces)
    }
    /// Number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.inner.tri_faces.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_text_through_wasm_session() {
        let mut s = Session::new();
        let r = s.apply_json(r#"{"op":"create_text","text":"Hi 5","name":"t","depth":0.1}"#);
        assert!(r.contains(r#""ok":true"#), "{r}");
        assert!(r.contains(r#""glyphs":3"#), "{r}");
        let r = s.apply_json(r#"{"op":"select","object":"t","select":{"tag":"front"}}"#);
        assert!(r.contains(r#""ok":true"#), "{r}");
        assert!(!s.selection("t").is_empty());
        assert!(s.mesh_buffers("t", true).ok().unwrap().unwrap().triangle_count() > 0);
    }

    #[cfg(feature = "ttf")]
    #[test]
    fn load_font_through_wasm_session() {
        let mut s = Session::new();
        let data = meshforge::text::fixture::font();
        let b64: String = {
            const T: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            data.chunks(3)
                .flat_map(|c| {
                    let n = (c[0] as u32) << 16
                        | (*c.get(1).unwrap_or(&0) as u32) << 8
                        | *c.get(2).unwrap_or(&0) as u32;
                    (0..4).map(move |k| {
                        if k <= c.len() {
                            T[(n >> (18 - 6 * k)) as usize & 63] as char
                        } else {
                            '='
                        }
                    })
                })
                .collect()
        };
        let r = s.apply_json(&format!(
            r#"{{"op":"load_font","name":"f","data":"{b64}"}}"#
        ));
        assert!(r.contains(r#""ok":true"#), "{r}");
        let r = s.apply_json(r#"{"op":"create_text","text":"HOI","font":"f","bevel":0.01}"#);
        assert!(r.contains(r#""glyphs":3"#), "{r}");
    }

    #[test]
    fn session_roundtrip() {
        let mut s = Session::new();
        let r = s.apply_json(r#"{"op":"create_primitive","kind":"cube","name":"a"}"#);
        assert!(r.contains(r#""ok":true"#));
        s.apply_json(r#"{"op":"select","object":"a","select":{"faces_facing":[0,1,0]}}"#);
        assert_eq!(s.selection("a"), vec![3]);
        assert_eq!(s.selection_domain("a"), "faces");
        assert_eq!(s.selected_vertex_positions("a").ok().unwrap().len(), 12);
        let mut b = s.mesh_buffers("a", true).ok().unwrap().unwrap();
        assert_eq!(b.triangle_count(), 12);
        assert_eq!(b.positions().len(), 108);
        assert!(b.positions().is_empty());
        assert!(s.mesh_buffers("zz", true).ok().unwrap().is_none());
        assert_eq!(s.object_names(), vec!["a".to_string()]);
    }

    #[test]
    fn failures_carry_hints_and_batches_are_one_undo_step() {
        let mut s = Session::new();
        let r: serde_json::Value = serde_json::from_str(
            &s.apply_json(r#"{"op":"create_primitive","kind":"cube","sise":1}"#),
        )
        .unwrap();
        assert_eq!(r["error"]["code"], "parse");
        let h = r["error"]["hint"].as_str().unwrap();
        assert!(
            h.starts_with("did you mean 'size'?") && h.contains("Example:"),
            "{h}"
        );
        let r: serde_json::Value = serde_json::from_str(&s.apply_json(
            r#"[{"op":"create_primitive","kind":"cube","name":"a"},{"op":"create_primitive","kind":"cube","name":"b"},{"op":"extrude","object":"zz","distance":1}]"#,
        ))
        .unwrap();
        assert!(r["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("command 2 (extrude) failed: "));
        assert_eq!(s.history(), vec![1, 0]);
        let mut small = Session::with_limits(2000.0, 0.0);
        let r: serde_json::Value = serde_json::from_str(&small.apply_json(
            r#"{"op":"create_primitive","kind":"uv_sphere","segments":256,"rings":128}"#,
        ))
        .unwrap();
        let h = r["error"]["hint"].as_str().unwrap();
        assert!(
            h.contains("meshforge.session({ maxFaces: N })") && h.contains("(2000)"),
            "{h}"
        );
    }
}
