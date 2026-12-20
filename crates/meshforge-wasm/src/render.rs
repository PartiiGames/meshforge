//! Render data for three.js without a glb round trip (`command` feature):
//! indexed triangle buffers with the same normals as `export_glb`
//! (`ops::corner_normals`, vertices split at hard edges and UV seams),
//! triangles grouped by material, and the materials themselves.
//!
//! `meshforge.js` turns a [`RenderData`] into
//! `{positions, normals, uvs, indices, triFaces, groups, materials}` and
//! `toThree` into a `THREE.Mesh`. Each getter moves its array out of wasm
//! memory with one copy into a JS typed array (no extra Rust clone).

use meshforge::attr::{AttrData, AttrDomain, MATERIAL, NORMAL, UV0};
use meshforge::command::MaterialInfo;
use meshforge::ops::{shaded_corner_normals as corner_normals, NormalMode};
use meshforge::Mesh;
use wasm_bindgen::prelude::*;

/// Normals for [`render_data`]: the same choices as `export_glb`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Normals {
    /// Corner normals by mode.
    Mode(NormalMode),
    /// The mesh's stored `normal` layer (an unedited import), else smooth.
    Keep,
    /// The object's own shading, as the default export writes it: custom
    /// normals, flat faces and sharp edges, or auto smooth at this angle
    /// without shading state.
    Object(f32),
}

/// Parses `"object" | "auto" | "flat" | "smooth" | "keep"` plus the auto
/// angle (`""` = `"object"`, the export default).
pub(crate) fn parse_normals(mode: &str, angle_deg: f32) -> Result<Normals, String> {
    let checked = || {
        if angle_deg.is_finite() && (0.0..=180.0).contains(&angle_deg) {
            Ok(angle_deg)
        } else {
            Err(format!("angleDeg must be in 0..=180, got {angle_deg}"))
        }
    };
    match mode {
        "" | "object" => Ok(Normals::Object(checked()?)),
        "auto" => Ok(Normals::Mode(NormalMode::Auto {
            angle_deg: checked()?,
        })),
        "flat" => Ok(Normals::Mode(NormalMode::Flat)),
        "smooth" => Ok(Normals::Mode(NormalMode::Smooth)),
        "keep" => Ok(Normals::Keep),
        other => Err(format!(
            "normals must be \"object\", \"auto\", \"flat\", \"smooth\" or \"keep\", got \"{other}\""
        )),
    }
}

/// Indexed triangle buffers for one object, grouped by material. Each array
/// getter moves its array out (a second call returns an empty array).
#[wasm_bindgen]
pub struct RenderData {
    positions: Vec<f32>,
    normals: Vec<f32>,
    uvs: Option<Vec<f32>>,
    indices: Vec<u32>,
    tri_faces: Vec<u32>,
    groups: Vec<u32>,
    materials: String,
}

#[wasm_bindgen]
impl RenderData {
    /// `Float32Array` of `x, y, z` per render vertex.
    pub fn positions(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.positions)
    }
    /// `Float32Array` of unit normals per render vertex.
    pub fn normals(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.normals)
    }
    /// `Float32Array` of `u, v` per render vertex, or `undefined` without `uv0`.
    pub fn uvs(&mut self) -> Option<Vec<f32>> {
        self.uvs.take()
    }
    /// `Uint32Array`, three render-vertex indices per triangle (CCW = front),
    /// sorted by material group.
    pub fn indices(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.indices)
    }
    /// `Uint32Array`, the face id of each triangle (same order as `indices`).
    pub fn tri_faces(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.tri_faces)
    }
    /// `Uint32Array` of `start, count, material` per group: `start`/`count`
    /// in index-buffer entries (3 per triangle), `material` indexing
    /// `materials_json`.
    pub fn groups(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.groups)
    }
    /// JSON array of `{name, color:[r,g,b,a], metallic, roughness}` (linear).
    pub fn materials_json(&self) -> String {
        self.materials.clone()
    }
}

/// The material faces without one get (same as a fresh `set_material`).
fn default_material() -> MaterialInfo {
    MaterialInfo {
        name: "default".into(),
        index: usize::MAX,
        color: [0.8, 0.8, 0.8, 1.0],
        metallic: 0.0,
        roughness: 0.8,
        ..Default::default()
    }
}

fn material_json(m: &MaterialInfo) -> String {
    serde_json::json!({
        "name": m.name, "color": m.color, "metallic": m.metallic, "roughness": m.roughness,
    })
    .to_string()
}

/// Builds the render data of `mesh` with session materials `mats`.
pub(crate) fn render_data(mesh: &Mesh, mats: &[MaterialInfo], normals: Normals) -> RenderData {
    let tris = mesh.triangulate();
    let pos = mesh.positions();
    let face_of = |h| mesh.face(h).map_or(u32::MAX, |f| f.raw());

    // Normal per corner (half-edge slot).
    let stored_corner = mesh
        .attr(AttrDomain::Corner, NORMAL)
        .and_then(|a| a.as_vec3());
    let stored_vertex = mesh
        .attr(AttrDomain::Vertex, NORMAL)
        .and_then(|a| a.as_vec3());
    let computed: Option<Vec<[f32; 3]>> = match normals {
        Normals::Mode(m) => Some(corner_normals(mesh, m)),
        Normals::Keep if stored_corner.is_some() || stored_vertex.is_some() => None,
        Normals::Keep => Some(corner_normals(mesh, NormalMode::Smooth)),
        // The exporter's `object` normals (`ExportNormals::Object`).
        Normals::Object(_) if meshforge::ops::has_shading(mesh) => {
            Some(meshforge::ops::effective_normals(mesh))
        }
        Normals::Object(a) => Some(corner_normals(mesh, NormalMode::Auto { angle_deg: a })),
    };
    let normal_at = |h: meshforge::HalfEdgeId, v: usize| -> [f32; 3] {
        match (&computed, stored_corner, stored_vertex) {
            (Some(c), _, _) => c[h.index()],
            (None, Some(c), _) => c[h.index()],
            (None, None, Some(vn)) => vn[v],
            _ => [0.0, 0.0, 1.0],
        }
    };
    let uv_layer = match mesh.attr(AttrDomain::Corner, UV0) {
        Some(AttrData::Vec2(c)) => Some((true, c.as_slice())),
        _ => match mesh.attr(AttrDomain::Vertex, UV0) {
            Some(AttrData::Vec2(v)) => Some((false, v.as_slice())),
            _ => None,
        },
    };
    let uv_at = |h: meshforge::HalfEdgeId, v: usize| -> [f32; 2] {
        match uv_layer {
            Some((true, c)) => c[h.index()],
            Some((false, vv)) => vv[v],
            None => [0.0; 2],
        }
    };

    // Material groups: session material index per face, -1 = none.
    let mat_layer = mesh
        .attr(AttrDomain::Face, MATERIAL)
        .and_then(|a| a.as_i32());
    let key_of = |f: u32| -> i32 {
        let k = mat_layer
            .and_then(|l| l.get(f as usize).copied())
            .unwrap_or(-1);
        if k >= 0 && (k as usize) < mats.len() {
            k
        } else {
            -1
        }
    };
    let tri_faces_unsorted: Vec<u32> = tris.iter().map(|t| face_of(t[0])).collect();
    let mut order: Vec<u32> = (0..tris.len() as u32).collect();
    let keys: Vec<i32> = tri_faces_unsorted.iter().map(|&f| key_of(f)).collect();
    if mat_layer.is_some() {
        order.sort_by_key(|&t| keys[t as usize]);
    }

    // Weld corners that share vertex, normal and uv: a per-vertex chain of
    // render vertices (usually 1-4 long), compared bitwise.
    let mut head = vec![u32::MAX; mesh.vertex_slots()];
    let mut next: Vec<u32> = Vec::new();
    let mut out_n: Vec<[f32; 3]> = Vec::new();
    let mut out_uv: Vec<[f32; 2]> = Vec::new();
    let mut out_v: Vec<u32> = Vec::new();
    let mut indices = Vec::with_capacity(tris.len() * 3);
    let mut tri_faces = Vec::with_capacity(tris.len());
    let mut groups: Vec<u32> = Vec::new();
    let mut materials: Vec<String> = Vec::new();
    let mut cur_key: Option<i32> = None;
    let bits3 = |a: [f32; 3]| a.map(f32::to_bits);
    let bits2 = |a: [f32; 2]| a.map(f32::to_bits);
    for &t in &order {
        let k = keys[t as usize];
        if cur_key != Some(k) {
            if let Some(g) = groups.len().checked_sub(3) {
                groups[g + 1] = indices.len() as u32 - groups[g];
            }
            groups.extend_from_slice(&[indices.len() as u32, 0, materials.len() as u32]);
            let m = if k >= 0 {
                mats[k as usize].clone()
            } else {
                default_material()
            };
            materials.push(material_json(&m));
            cur_key = Some(k);
        }
        tri_faces.push(tri_faces_unsorted[t as usize]);
        for &h in &tris[t as usize] {
            let v = mesh.from_vertex(h).index();
            let n = normal_at(h, v);
            let uv = uv_at(h, v);
            let mut i = head[v];
            while i != u32::MAX {
                let iu = i as usize;
                if bits3(out_n[iu]) == bits3(n) && bits2(out_uv[iu]) == bits2(uv) {
                    break;
                }
                i = next[iu];
            }
            if i == u32::MAX {
                i = out_v.len() as u32;
                out_v.push(v as u32);
                out_n.push(n);
                out_uv.push(uv);
                next.push(head[v]);
                head[v] = i;
            }
            indices.push(i);
        }
    }
    if let Some(g) = groups.len().checked_sub(3) {
        groups[g + 1] = indices.len() as u32 - groups[g];
    }

    // `Scalar` may become f64; render buffers are always f32.
    #[allow(clippy::unnecessary_cast)]
    let positions: Vec<f32> = out_v
        .iter()
        .flat_map(|&v| pos[v as usize].map(|x| x as f32))
        .collect();
    let normals: Vec<f32> = out_n.iter().flatten().copied().collect();
    let uvs = uv_layer.map(|_| out_uv.iter().flatten().copied().collect());
    RenderData {
        positions,
        normals,
        uvs,
        indices,
        tri_faces,
        groups,
        materials: format!("[{}]", materials.join(",")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;

    fn cube_session() -> Session {
        let mut s = Session::new();
        let r = s.apply_json(r#"{"op":"create_primitive","kind":"cube","name":"a"}"#);
        assert!(r.contains(r#""ok":true"#), "{r}");
        s
    }

    #[test]
    fn cube_auto_splits_hard_edges() {
        let s = cube_session();
        let mut d = s.render_data("a", "auto", 30.0, false).unwrap().unwrap();
        // 6 quads -> 12 triangles; every corner of a cube is a hard edge:
        // 24 render vertices, as in the glb export.
        assert_eq!(d.indices().len(), 36);
        assert_eq!(d.positions().len(), 24 * 3);
        assert_eq!(d.normals().len(), 24 * 3);
        assert_eq!(d.tri_faces().len(), 12);
        assert_eq!(d.groups(), vec![0, 36, 0]);
        assert!(d.materials_json().contains("default"));
        let mut sm = s.render_data("a", "smooth", 30.0, false).unwrap().unwrap();
        // Smooth normals weld across edges; only the cube's UV seams split.
        assert!(sm.uvs().is_some());
        let n = sm.positions().len() / 3;
        assert!((8..24).contains(&n), "{n}");
    }

    #[test]
    fn object_mode_shows_what_the_export_writes() {
        let mut s = cube_session();
        // No shading state: `object` (the default) is `auto`.
        let mut d = s.render_data("a", "", 30.0, false).unwrap().unwrap();
        let mut a = s.render_data("a", "auto", 30.0, false).unwrap().unwrap();
        assert_eq!(d.normals(), a.normals());
        // Every face smooth: `object` now blends like `smooth`.
        let r = s.apply_json(r#"{"op":"shade_smooth","object":"a"}"#);
        assert!(r.contains(r#""ok":true"#), "{r}");
        let mut o = s.render_data("a", "object", 30.0, false).unwrap().unwrap();
        let mut sm = s.render_data("a", "smooth", 30.0, false).unwrap().unwrap();
        assert_eq!(o.normals(), sm.normals());
        assert_ne!(o.positions().len(), 24 * 3, "welded across the box's edges");
    }

    #[test]
    fn material_groups_and_bad_mode() {
        let mut s = cube_session();
        s.apply_json(r#"{"op":"select","object":"a","select":{"faces_facing":[0,1,0]}}"#);
        let r = s.apply_json(
            r#"{"op":"set_material","object":"a","name":"top","color":[1,0,0],"target":"selection"}"#,
        );
        assert!(r.contains(r#""ok":true"#), "{r}");
        let mut d = s.render_data("a", "flat", 30.0, false).unwrap().unwrap();
        let g = d.groups();
        // Faces without a material sort first (key -1), then "top".
        assert_eq!(g, vec![0, 30, 0, 30, 6, 1]);
        let mats: serde_json::Value = serde_json::from_str(&d.materials_json()).unwrap();
        assert_eq!(mats[0]["name"], "default");
        assert_eq!(mats[1]["name"], "top");
        assert_eq!(mats[1]["color"][0], 1.0);
        assert!(s.render_data("zz", "auto", 30.0, false).unwrap().is_none());
        assert!(parse_normals("bumpy", 30.0).is_err());
        assert!(parse_normals("auto", 200.0).is_err());
    }
}
