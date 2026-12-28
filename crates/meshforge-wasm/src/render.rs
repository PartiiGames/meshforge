//! Render data for three.js without a glb round trip (`command` feature):
//! indexed triangle buffers with the same normals as `export_glb`
//! (`ops::corner_normals`, vertices split at hard edges and UV seams),
//! triangles grouped by material, and the materials themselves. UV sets,
//! vertex colours, tangents and materials come from the exporter's own code
//! (`io::gltf::surface`), so a mesh drawn from this data looks like the
//! exported glb.
//!
//! `meshforge.js` turns a [`RenderData`] into
//! `{positions, normals, uvs, extraUvs, colors, tangents, indices, triFaces,
//! groups, materials, textures, images}` and `toThree` into a `THREE.Mesh`.
//! Each getter moves its array out of wasm memory with one copy into a JS
//! typed array (no extra Rust clone). Image files are not copied by default:
//! `images_json` names each by a content key ([`ImageKeys`]) and
//! `image_bytes` copies one out, so JS asks for each file once.

use std::sync::Arc;

use meshforge::attr::{AttrData, AttrDomain, MATERIAL, NORMAL};
use meshforge::command;
use meshforge::io::gltf::surface::{color_at, material_tables, surface_layers, tangent_at, Src};
use meshforge::io::gltf::{Image, Material};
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
    uvs: Vec<Vec<f32>>,
    colors: Option<Vec<f32>>,
    tangents: Option<Vec<f32>>,
    indices: Vec<u32>,
    tri_faces: Vec<u32>,
    groups: Vec<u32>,
    tables: Tables,
}

/// The JSON side of a [`RenderData`], and its images' files.
#[derive(Default)]
struct Tables {
    materials: String,
    textures: String,
    images: String,
    files: Vec<Option<Arc<[u8]>>>,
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
        self.uv_set(0)
    }
    /// UV set `n` (glTF `TEXCOORD_n`) as in `uvs`, or `undefined`.
    pub fn uv_set(&mut self, n: usize) -> Option<Vec<f32>> {
        self.uvs.get_mut(n).map(std::mem::take)
    }
    /// Number of UV sets (0..=8).
    pub fn uv_sets(&self) -> usize {
        self.uvs.len()
    }
    /// `Float32Array` of linear `r, g, b, a` per render vertex (glTF
    /// `COLOR_0`: multiplies the base colour), or `undefined`.
    pub fn colors(&mut self) -> Option<Vec<f32>> {
        self.colors.take()
    }
    /// `Float32Array` of `x, y, z, w` per render vertex (glTF `TANGENT`),
    /// or `undefined` when the export writes none.
    pub fn tangents(&mut self) -> Option<Vec<f32>> {
        self.tangents.take()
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
    /// JSON array of `{name, color:[r,g,b,a], metallic, roughness, gltf}`
    /// (linear); `gltf` is the material as `export_glb` writes it, its
    /// texture `index`es into `textures_json`.
    pub fn materials_json(&self) -> String {
        self.tables.materials.clone()
    }
    /// JSON array of `{image, sampler}`: an index into `images_json` and a
    /// glTF sampler.
    pub fn textures_json(&self) -> String {
        self.tables.textures.clone()
    }
    /// JSON array of `{key, name, mimeType, uri}`: equal keys are equal
    /// image files; `uri` is null for an embedded one.
    pub fn images_json(&self) -> String {
        self.tables.images.clone()
    }
    /// `Uint8Array`: a copy of image `i`'s file, or `undefined` for one
    /// referenced by URI.
    pub fn image_bytes(&self, i: usize) -> Option<Vec<u8>> {
        self.tables.files.get(i)?.as_ref().map(|d| d.to_vec())
    }
}

/// Content keys of the image files a session has shown, each computed once
/// per file in memory (a refresh hashes nothing).
#[derive(Default)]
pub(crate) struct ImageKeys(Vec<(Arc<[u8]>, String)>);

impl ImageKeys {
    fn key(&mut self, d: &Arc<[u8]>) -> String {
        if let Some((_, k)) = self.0.iter().find(|(a, _)| Arc::ptr_eq(a, d)) {
            return k.clone();
        }
        let k = content_key(d);
        self.0.push((d.clone(), k.clone()));
        k
    }

    /// Lets go of files nothing else holds any more.
    pub(crate) fn prune(&mut self) {
        self.0.retain(|(d, _)| Arc::strong_count(d) > 1);
    }

    /// The keys held.
    pub(crate) fn keys(&self) -> Vec<String> {
        self.0.iter().map(|(_, k)| k.clone()).collect()
    }
}

/// Length and two 64-bit hashes of the bytes (not cryptographic: it tells a
/// session's own images apart).
fn content_key(d: &[u8]) -> String {
    let mix = |h: u64, w: u64, k: u64| {
        let x = (h ^ w).wrapping_mul(k);
        x ^ (x >> 32)
    };
    let (mut a, mut b) = (0x9e37_79b9_7f4a_7c15_u64, 0xc2b2_ae3d_27d4_eb4f_u64);
    for c in d.chunks(8) {
        let mut w = [0u8; 8];
        w[..c.len()].copy_from_slice(c);
        let w = u64::from_le_bytes(w);
        a = mix(a, w, 0xff51_afd7_ed55_8ccd);
        b = mix(b, w.rotate_left(29), 0xc4ce_b9fe_1a85_ec53);
    }
    format!("{:x}-{a:016x}{b:016x}", d.len())
}

/// The material faces without one get (same as a fresh `set_material`).
fn default_material() -> Material {
    Material {
        name: "default".into(),
        base_color: [0.8, 0.8, 0.8, 1.0],
        metallic: 0.0,
        roughness: 0.8,
        ..Default::default()
    }
}

/// The materials of `groups` (session material per group, -1 = none) as the
/// export writes them, with the textures and images they use.
fn tables(
    groups: &[i32],
    session: &command::Session,
    keys: &mut ImageKeys,
) -> Result<Tables, String> {
    use serde_json::{json, Value};
    let used: Vec<usize> = groups.iter().filter_map(|&k| k.try_into().ok()).collect();
    let (own, images) = session.export_materials(&used);
    let mut own = own.into_iter();
    let mats: Vec<Material> = groups
        .iter()
        .map(|&k| {
            let m = if k < 0 { None } else { own.next() };
            m.unwrap_or_else(default_material)
        })
        .collect();
    let mut doc = material_tables(&mats, &images).map_err(|e| e.to_string())?;
    let mut take = |k: &str| match doc[k].take() {
        Value::Array(a) => a,
        _ => Vec::new(),
    };
    let materials: Vec<Value> = mats
        .iter()
        .zip(take("materials"))
        .map(|(m, gltf)| {
            json!({
                "name": m.name, "color": m.base_color, "metallic": m.metallic,
                "roughness": m.roughness, "gltf": gltf,
            })
        })
        .collect();
    let samplers = take("samplers");
    let textures: Vec<Value> = take("textures")
        .iter()
        .map(|t| {
            // WebP and KTX2 sources are named by an extension.
            let ext = t["extensions"].as_object().and_then(|e| e.values().next());
            let image = ext.map_or(&t["source"], |e| &e["source"]);
            let s = t["sampler"].as_u64().unwrap_or(0) as usize;
            json!({ "image": image, "sampler": samplers.get(s) })
        })
        .collect();
    let mut files = Vec::new();
    let list: Vec<Value> = take("images")
        .iter()
        .map(|i| {
            let src: Option<&Image> = i["bufferView"].as_u64().and_then(|k| images.get(k as usize));
            let data = src.and_then(|i| i.data.clone());
            let key = match &data {
                Some(d) => keys.key(d),
                None => format!("uri:{}", i["uri"].as_str().unwrap_or("")),
            };
            files.push(data);
            json!({ "key": key, "name": i["name"].as_str().unwrap_or(""), "mimeType": i["mimeType"], "uri": i["uri"] })
        })
        .collect();
    Ok(Tables {
        materials: Value::Array(materials).to_string(),
        textures: Value::Array(textures).to_string(),
        images: Value::Array(list).to_string(),
        files,
    })
}

/// Builds the render data of `mesh` with the materials of `session`.
pub(crate) fn render_data(
    mesh: &Mesh,
    session: &command::Session,
    normals: Normals,
    files: &mut ImageKeys,
) -> Result<RenderData, String> {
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
    let layers = surface_layers(mesh, true);
    // Corner layers split render vertices; vertex layers never do.
    let split: Vec<Src> = layers
        .uvs
        .iter()
        .chain(&layers.color)
        .chain(&layers.tangent)
        .filter(|s| matches!(s, Src::Corner(_)))
        .copied()
        .collect();

    // Material groups: session material index per face, -1 = none.
    let mat_layer = mesh
        .attr(AttrDomain::Face, MATERIAL)
        .and_then(|a| a.as_i32());
    let n_mats = session.materials().len();
    let key_of = |f: u32| -> i32 {
        let k = mat_layer
            .and_then(|l| l.get(f as usize).copied())
            .unwrap_or(-1);
        if k >= 0 && (k as usize) < n_mats {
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

    // Weld corners that share vertex, normal, UVs, colour and tangent: a
    // per-vertex chain of render vertices (usually 1-4 long), compared bitwise.
    let mut head = vec![u32::MAX; mesh.vertex_slots()];
    let mut next: Vec<u32> = Vec::new();
    let mut out_n: Vec<[f32; 3]> = Vec::new();
    let mut out_h: Vec<meshforge::HalfEdgeId> = Vec::new();
    let mut out_v: Vec<u32> = Vec::new();
    let mut indices = Vec::with_capacity(tris.len() * 3);
    let mut tri_faces = Vec::with_capacity(tris.len());
    let mut groups: Vec<u32> = Vec::new();
    let mut group_keys: Vec<i32> = Vec::new();
    let mut cur_key: Option<i32> = None;
    let bits3 = |a: [f32; 3]| a.map(f32::to_bits);
    for &t in &order {
        let k = keys[t as usize];
        if cur_key != Some(k) {
            if let Some(g) = groups.len().checked_sub(3) {
                groups[g + 1] = indices.len() as u32 - groups[g];
            }
            groups.extend_from_slice(&[indices.len() as u32, 0, group_keys.len() as u32]);
            group_keys.push(k);
            cur_key = Some(k);
        }
        tri_faces.push(tri_faces_unsorted[t as usize]);
        for &h in &tris[t as usize] {
            let v = mesh.from_vertex(h).index();
            let n = normal_at(h, v);
            let mut i = head[v];
            while i != u32::MAX {
                let iu = i as usize;
                if bits3(out_n[iu]) == bits3(n)
                    && split.iter().all(|s| s.same(out_h[iu].index(), h.index()))
                {
                    break;
                }
                i = next[iu];
            }
            if i == u32::MAX {
                i = out_v.len() as u32;
                out_v.push(v as u32);
                out_n.push(n);
                out_h.push(h);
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
    let at = |s: &Src, i: usize| s.index(out_h[i], out_v[i] as usize);
    let verts = 0..out_v.len();
    let uvs = layers
        .uvs
        .iter()
        .map(|s| match s.data() {
            AttrData::Vec2(uv) => verts.clone().flat_map(|i| uv[at(s, i)]).collect(),
            _ => Vec::new(),
        })
        .collect();
    let colors = layers.color.map(|s| {
        let c = s.data();
        verts.clone().flat_map(|i| color_at(c, at(&s, i))).collect()
    });
    let tangents = layers.tangent.and_then(|s| {
        let t = s.data().as_vec4()?;
        let one = |i: usize| tangent_at(t[at(&s, i)], out_n[i]);
        Some(verts.clone().flat_map(one).collect())
    });
    Ok(RenderData {
        positions,
        normals,
        uvs,
        colors,
        tangents,
        indices,
        tri_faces,
        groups,
        tables: tables(&group_keys, session, files)?,
    })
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

    fn ok(s: &mut Session, cmd: &str) -> serde_json::Value {
        let r: serde_json::Value = serde_json::from_str(&s.apply_json(cmd)).unwrap();
        assert_eq!(r["ok"], true, "{cmd}: {}", r["error"]);
        r
    }

    /// A glb of one object: its JSON and its binary chunk.
    fn export(s: &mut Session, object: &str) -> (serde_json::Value, Vec<u8>) {
        let r = ok(
            s,
            &format!(r#"{{"op":"export_glb","objects":["{object}"],"include_hidden":true}}"#),
        );
        let digit = |c: u8| match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        let text = r["result"]["glb_base64"].as_str().unwrap();
        let text = text.trim_end_matches('=').as_bytes();
        let mut glb = Vec::new();
        for c in text.chunks(4) {
            let n = c.iter().fold(0u32, |n, &c| n << 6 | digit(c) as u32) << (6 * (4 - c.len()));
            glb.extend_from_slice(&n.to_be_bytes()[1..c.len()]);
        }
        let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let doc = serde_json::from_slice(&glb[20..20 + len]).unwrap();
        (doc, glb.split_off(28 + len))
    }

    /// `v` with every texture `index` replaced by what it names: the image
    /// file's bytes (hashed) or uri, and the sampler.
    fn resolved(
        v: &serde_json::Value,
        texture: &dyn Fn(usize) -> serde_json::Value,
    ) -> serde_json::Value {
        use serde_json::Value;
        match v {
            Value::Object(o) => o
                .iter()
                .map(|(k, x)| match (k.as_str(), x.as_u64()) {
                    ("index", Some(i)) => (k.clone(), texture(i as usize)),
                    _ => (k.clone(), resolved(x, texture)),
                })
                .collect(),
            other => other.clone(),
        }
    }

    /// Every material field, UV set, colour and tangent the export of
    /// `object` writes is in its render data. Returns the material keys seen.
    fn same_as_export(s: &mut Session, object: &str) -> Vec<String> {
        use serde_json::{json, Value};
        let mut d = s.render_data(object, "", 30.0, false).unwrap().unwrap();
        let parse = |t: String| serde_json::from_str::<Value>(&t).unwrap();
        let (mats, texs, imgs) = (
            parse(d.materials_json()),
            parse(d.textures_json()),
            parse(d.images_json()),
        );
        let groups = d.groups();
        let (doc, bin) = export(s, object);
        let view = |i: &Value| {
            let v = &doc["bufferViews"][i.as_u64().unwrap() as usize];
            let at = v["byteOffset"].as_u64().unwrap_or(0) as usize;
            &bin[at..at + v["byteLength"].as_u64().unwrap() as usize]
        };
        let ours = |i: usize| {
            let k = texs[i]["image"].as_u64().unwrap() as usize;
            let file = d.image_bytes(k).map(|b| content_key(&b));
            if let Some(f) = &file {
                assert_eq!(imgs[k]["key"], json!(f));
            }
            json!([file, imgs[k]["uri"], imgs[k]["mimeType"], imgs[k]["name"], texs[i]["sampler"]])
        };
        let theirs = |i: usize| {
            let t = &doc["textures"][i];
            let im = &doc["images"][t["source"].as_u64().unwrap() as usize];
            let file = im.get("bufferView").map(|v| content_key(view(v)));
            let sampler = &doc["samplers"][t["sampler"].as_u64().unwrap() as usize];
            json!([file, im["uri"], im["mimeType"], im["name"], sampler])
        };
        // The export lists materials as they first appear, the groups by
        // session material: pair them by name.
        let mut left: Vec<&Value> =
            doc["meshes"][0]["primitives"].as_array().unwrap().iter().collect();
        assert_eq!(groups.len(), left.len() * 3, "{object}: one group per primitive");
        let of = |p: &Value| &doc["materials"][p["material"].as_u64().unwrap() as usize]["name"];
        let mut prims = Vec::new();
        for g in groups.chunks(3) {
            let name = &mats[g[2] as usize]["name"];
            let i = left.iter().position(|p| of(p) == name);
            prims.push(left.remove(i.unwrap_or_else(|| panic!("{object}: no primitive {name}"))));
        }
        let mut keys = Vec::new();
        for (g, p) in groups.chunks(3).zip(&prims) {
            let m = &mats[g[2] as usize];
            let gltf = &m["gltf"];
            let want = &doc["materials"][p["material"].as_u64().unwrap() as usize];
            assert_eq!(resolved(gltf, &ours), resolved(want, &theirs), "{object}");
            assert_eq!(m["name"], want["name"]);
            assert_eq!(m["color"], want["pbrMetallicRoughness"]["baseColorFactor"]);
            for o in [gltf, &gltf["pbrMetallicRoughness"], &gltf["extensions"]] {
                keys.extend(o.as_object().into_iter().flat_map(|o| o.keys().cloned()));
            }
        }
        // Attributes, corner by corner in triangle order.
        let floats = |acc: &Value| -> Vec<f32> {
            let a = &doc["accessors"][acc.as_u64().unwrap() as usize];
            assert_eq!(a["componentType"], 5126);
            let of4 = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
            view(&a["bufferView"]).chunks(4).map(of4).collect()
        };
        let indices = |acc: &Value| -> Vec<usize> {
            let a = &doc["accessors"][acc.as_u64().unwrap() as usize];
            let n = if a["componentType"] == 5123 { 2 } else { 4 };
            let of = |b: &[u8]| b.iter().rev().fold(0usize, |x, &b| x << 8 | b as usize);
            let count = a["count"].as_u64().unwrap() as usize;
            view(&a["bufferView"])[..count * n].chunks(n).map(of).collect()
        };
        let theirs: Vec<usize> = prims.iter().flat_map(|p| indices(&p["indices"])).collect();
        let ours = d.indices();
        assert_eq!(ours.len(), theirs.len(), "{object}: triangles");
        let attrs = prims[0]["attributes"].as_object().unwrap();
        let mut check = |name: &str, size: usize, got: Option<Vec<f32>>| {
            assert_eq!(got.is_some(), attrs.contains_key(name), "{object}: {name}");
            let Some(got) = got else { return };
            let want = floats(&attrs[name]);
            for (&a, &b) in ours.iter().zip(&theirs) {
                let (x, y) = (&got[a as usize * size..][..size], &want[b * size..][..size]);
                let near = x.iter().zip(y).all(|(x, y)| (x - y).abs() < 1e-5);
                assert!(near, "{object}: {name} {x:?} != {y:?}");
            }
            keys.push(name.to_string());
        };
        check("NORMAL", 3, Some(d.normals()));
        for n in 0..8 {
            check(&format!("TEXCOORD_{n}"), 2, d.uv_set(n));
        }
        check("COLOR_0", 4, d.colors());
        check("TANGENT", 4, d.tangents());
        keys.sort();
        keys.dedup();
        keys
    }

    #[cfg(feature = "full")]
    #[test]
    fn props_car_and_dog_carry_what_the_export_writes() {
        let has = |k: &[String], want: &[&str]| {
            for w in want {
                assert!(k.iter().any(|x| x == w), "{w} not in {k:?}");
            }
        };
        let all = |cmd: &str| {
            let mut s = Session::new();
            ok(&mut s, cmd);
            let mut keys = Vec::new();
            for o in s.object_names() {
                keys.extend(same_as_export(&mut s, &o));
            }
            keys
        };
        let tree = all(r#"{"op":"asset","kind":"tree","name":"t"}"#);
        has(&tree, &["baseColorTexture", "normalTexture", "alphaMode", "COLOR_0"]);
        let barrel = all(r#"{"op":"asset","kind":"barrel","name":"b"}"#);
        has(&barrel, &["baseColorTexture", "TEXCOORD_0"]);
        let car = all(r#"{"op":"vehicle","name":"car"}"#);
        has(&car, &["baseColorTexture", "metallicRoughnessTexture", "emissiveTexture", "emissiveFactor"]);
        let dog = all(r#"{"op":"animal","species":"dog","name":"d"}"#);
        has(&dog, &["baseColorTexture"]);
        let flat = all(r#"{"op":"asset","kind":"barrel","name":"b","textures":false}"#);
        assert!(!flat.iter().any(|k| k.ends_with("Texture")), "{flat:?}");

        // Hair cards store tangents.
        let mut s = Session::new();
        ok(
            &mut s,
            r#"[{"op":"create_primitive","kind":"uv_sphere","name":"ball"},
            {"op":"hair_generate","object":"ball","name":"hair","count":60,"length":0.1,"points":6}]"#,
        );
        let r = ok(&mut s, r#"{"op":"hair_cards","object":"hair","name":"c","cards":[20]}"#);
        let card = r["result"]["created_objects"][0].as_str().unwrap();
        // Without a material the export writes none, and the preview is grey.
        ok(&mut s, &format!(r#"{{"op":"set_material","object":"{card}","name":"hair"}}"#));
        has(&same_as_export(&mut s, card), &["TANGENT"]);
    }

    /// One material with every field `set_material` has.
    #[test]
    fn every_material_field_is_passed_on() {
        let mut s = cube_session();
        for (n, uri) in [("a", "a.png"), ("b", "b.jpg")] {
            ok(&mut s, &format!(r#"{{"op":"load_image","name":"{n}","uri":"{uri}"}}"#));
        }
        ok(
            &mut s,
            r#"{"op":"set_material","object":"a","name":"m","color":[0.5,0.6,0.7,0.8],"metallic":0.3,"roughness":0.4,
            "base_color_texture":{"image":"a","scale":[2,3],"offset":[0.1,0.2],"rotation_deg":30,"wrap_u":"clamp","wrap_v":"mirror","filter":"nearest"},
            "metallic_roughness_texture":{"image":"b"},"occlusion_texture":{"image":"b","strength":0.5},
            "normal_texture":{"image":"a","strength":0.7},"emissive_texture":{"image":"b"},"emissive":[0.1,0.2,0.3],"emissive_strength":3,
            "anisotropy_texture":{"image":"a"},"anisotropy_strength":0.6,"anisotropy_rotation":0.5,
            "alpha_mode":"mask","alpha_cutoff":0.3,"double_sided":true}"#,
        );
        ok(
            &mut s,
            r#"{"op":"paint_vertex_colors","object":"a","faces":[3],"color":[1,0,0,0.5]}"#,
        );
        let k = same_as_export(&mut s, "a");
        for w in [
            "baseColorTexture", "metallicRoughnessTexture", "normalTexture", "occlusionTexture", "emissiveTexture",
            "emissiveFactor", "alphaMode", "alphaCutoff", "doubleSided", "KHR_materials_anisotropy",
            "KHR_materials_emissive_strength", "COLOR_0",
        ] {
            assert!(k.iter().any(|x| x == w), "{w} not in {k:?}");
        }
        let mut d = s.render_data("a", "", 30.0, false).unwrap().unwrap();
        let mats: serde_json::Value = serde_json::from_str(&d.materials_json()).unwrap();
        let t = &mats[0]["gltf"]["pbrMetallicRoughness"]["baseColorTexture"];
        assert_eq!(t["extensions"]["KHR_texture_transform"]["scale"], serde_json::json!([2.0, 3.0]));
        // One image each, however many maps use it.
        let images: serde_json::Value = serde_json::from_str(&d.images_json()).unwrap();
        assert_eq!(images.as_array().unwrap().len(), 2);
        assert_eq!(images[0]["key"], "uri:a.png");
        assert!(d.image_bytes(0).is_none());
        let c = d.colors().unwrap();
        assert!(c.chunks(4).any(|c| c == [1.0, 0.0, 0.0, 0.5]));
        assert!(c.chunks(4).any(|c| c == [1.0; 4]));
    }

    #[test]
    fn image_keys_follow_the_content() {
        let mut keys = ImageKeys::default();
        let (a, b): (Arc<[u8]>, Arc<[u8]>) = (vec![1u8, 2, 3].into(), vec![1u8, 2, 3].into());
        let c: Arc<[u8]> = vec![1u8, 2, 3, 0].into();
        assert_eq!(keys.key(&a), keys.key(&b), "equal bytes, equal keys");
        assert_ne!(keys.key(&a), keys.key(&c), "a trailing zero counts");
        assert_eq!(keys.keys().len(), 3);
        drop((b, c));
        keys.prune();
        assert_eq!(keys.keys(), vec![content_key(&a)], "only files still held");
    }
}
