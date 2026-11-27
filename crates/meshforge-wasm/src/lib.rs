//! wasm-bindgen bindings for meshforge.
//!
//! JavaScript gets a [`Session`] with the same JSON contract as the native
//! `meshforge::command::Session::apply_json` (see `docs/command-api.md`), plus a
//! JSON-free fast path for previews: [`Session::mesh_buffers`] returns flat
//! typed arrays ready for a three.js `BufferGeometry`.
#![forbid(unsafe_code)]

use meshforge::command;
use wasm_bindgen::prelude::*;

/// A modelling session (objects, selections, undo history).
#[wasm_bindgen]
pub struct Session {
    inner: command::Session,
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
            inner: command::Session::new(),
        }
    }

    /// Applies a JSON command (or array of commands) and returns the JSON reply.
    pub fn apply_json(&mut self, json: &str) -> String {
        self.inner.apply_json(json)
    }

    /// Render buffers for `object` with its modifier stack evaluated, or
    /// `undefined` if it does not exist. `flat`: faceted, one render vertex
    /// per triangle corner, with UVs; otherwise smooth, one render vertex per
    /// mesh vertex. With modifiers, `tri_faces` index the evaluated mesh.
    pub fn mesh_buffers(&self, object: &str, flat: bool) -> Option<MeshBuffers> {
        self.inner
            .preview_buffers(object, flat)
            .map(|b| MeshBuffers { inner: b })
    }

    /// Render buffers for `object`'s own mesh (the cage that edits,
    /// selections and face ids refer to), ignoring modifiers.
    pub fn cage_buffers(&self, object: &str, flat: bool) -> Option<MeshBuffers> {
        self.inner
            .cage_preview_buffers(object, flat)
            .map(|b| MeshBuffers { inner: b })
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
    /// the selected faces' vertices.
    pub fn selected_vertex_positions(&self, object: &str) -> Vec<f32> {
        let Some(o) = self.inner.object(object) else {
            return Vec::new();
        };
        let ids = match o.selection.domain {
            command::Domain::Vertices => o.selection.ids.clone(),
            command::Domain::Faces => {
                let mut v: Vec<u32> = o
                    .selection
                    .ids
                    .iter()
                    .flat_map(|&f| o.mesh.face_vertices(meshforge::FaceId::new(f)))
                    .map(|v| v.raw())
                    .collect();
                v.sort_unstable();
                v.dedup();
                v
            }
        };
        let p = o.mesh.positions();
        ids.iter().flat_map(|&v| p[v as usize]).collect()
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
    fn session_roundtrip() {
        let mut s = Session::new();
        let r = s.apply_json(r#"{"op":"create_primitive","kind":"cube","name":"a"}"#);
        assert!(r.contains(r#""ok":true"#));
        s.apply_json(r#"{"op":"select","object":"a","select":{"faces_facing":[0,1,0]}}"#);
        assert_eq!(s.selection("a"), vec![3]);
        assert_eq!(s.selection_domain("a"), "faces");
        assert_eq!(s.selected_vertex_positions("a").len(), 12);
        let mut b = s.mesh_buffers("a", true).unwrap();
        assert_eq!(b.triangle_count(), 12);
        assert_eq!(b.positions().len(), 108);
        assert!(b.positions().is_empty());
        assert!(s.mesh_buffers("zz", true).is_none());
        assert_eq!(s.object_names(), vec!["a".to_string()]);
    }
}
