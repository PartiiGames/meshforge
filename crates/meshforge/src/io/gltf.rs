//! glTF 2.0 import and export (feature `gltf`).
//!
//! **Export** writes `.glb` ([`export_glb`]) or `.gltf` JSON with the buffer
//! embedded as a base64 data URI ([`export_gltf_embedded`]): positions,
//! normals, UV sets, colour, joints/weights, and one glTF skin per
//! [`Skeleton`] (joint nodes carry the local bind transform,
//! inverse bind matrices are the inverses of the bone bind matrices).
//! Vertices are split only where corner attributes differ. Faces are grouped
//! into one primitive per value of the face `material` layer, if present.
//!
//! **Import** ([`import`], [`import_with`]) reads `.glb` or `.gltf` (data URIs,
//! or external URIs through a caller-supplied resolver), including
//! `KHR_mesh_quantization` and `EXT_meshopt_compression` (pure-Rust decoder).
//! Every node with a mesh becomes one [`Object`]; all its
//! triangle primitives are merged into one [`Mesh`] (face layer `material`
//! records the source material, -1 for none). Coincident vertices with
//! identical skin data are welded (UV/normal seams become corner attributes),
//! then the standard builder policy repairs non-manifold parts. Unskinned
//! meshes are baked into world space; skinned meshes stay in bind space as
//! the glTF spec prescribes.
//!
//! **Shape keys and animations** (`gltf/anim.rs`): an object's
//! [`ShapeKey`](crate::shape_keys::ShapeKey)s are written as morph targets
//! (`POSITION` and `NORMAL` offsets, default weights, `extras.targetNames`)
//! and the scene's [`Action`](crate::anim::Action)s as animations (joint
//! TRS, object TRS and morph weights; `LINEAR`, `STEP`, `CUBICSPLINE`);
//! skins as joints plus inverse bind matrices with `JOINTS_0`/`WEIGHTS_0`.
//! Import reads all of them back ([`import_full`] also returns warnings
//! for what it skipped).
//!
//! **Materials and textures**: [`read_material_set`] reads the file's PBR
//! materials (factors, the five texture maps with samplers and
//! `KHR_texture_transform`, alpha mode, emissive strength) and their images
//! as the file's own bytes; [`ExportOptions::images`] writes them back, so
//! a round trip keeps texture bytes identical.

use super::{base64, meshopt};
use crate::attr::{self, AttrData, AttrDomain};
use crate::hash::{FxHashMap, FxHashSet};
use crate::math::{
    mat4_from_trs, mat4_inverse, mat4_mul, mat4_transform_point, mat4_transform_vector, normalize,
    Mat4, Point3, MAT4_IDENTITY,
};
use crate::mesh::{flatten::flatten, BuildError, Mesh};
use crate::scene::{Object, Scene};
use crate::skin::{Influence, Skeleton, SkinWeights, MAX_INFLUENCES};
use serde_json::{json, Map, Value};
use std::fmt;

mod anim;
mod nodes;
mod tex;
#[cfg(feature = "command")]
pub(crate) use anim::rest_to_node;
pub use anim::SHAPE_KEYS_EXTRA;
pub use nodes::{
    import_nodes, outline, GltfOutline, InstanceExport, NodeImport, COLLECTIONS_EXTRA,
    INSTANCES_EXTRA, TREE_EXTRA,
};
use tex::TexWriter;
pub use tex::{
    AlphaMode, Image, Sampler, TextureRef, TextureTransform, FILTER_LINEAR, FILTER_NEAREST,
    WRAP_CLAMP, WRAP_MIRROR, WRAP_REPEAT,
};

/// glTF import/export failure.
#[derive(Clone, Debug, PartialEq)]
pub enum GltfError {
    /// Malformed JSON.
    Json(String),
    /// Malformed GLB container.
    Glb(&'static str),
    /// Structurally invalid glTF (bad index, missing field, ...).
    Invalid(String),
    /// A feature this importer does not support (e.g. Draco).
    Unsupported(String),
    /// An external buffer URI that the resolver could not provide.
    MissingBuffer(String),
    /// The geometry was rejected by the mesh builder.
    Build(BuildError),
}

impl fmt::Display for GltfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GltfError::Json(e) => write!(f, "glTF JSON: {e}"),
            GltfError::Glb(e) => write!(f, "GLB: {e}"),
            GltfError::Invalid(e) => write!(f, "invalid glTF: {e}"),
            GltfError::Unsupported(e) => write!(f, "unsupported glTF feature: {e}"),
            GltfError::MissingBuffer(u) => write!(f, "external buffer not available: {u}"),
            GltfError::Build(e) => write!(f, "glTF mesh: {e}"),
        }
    }
}
impl std::error::Error for GltfError {}

fn invalid<T>(m: impl Into<String>) -> Result<T, GltfError> {
    Err(GltfError::Invalid(m.into()))
}

// =====================================================================
// Export
// =====================================================================

/// Export settings.
#[derive(Clone, Debug)]
pub struct ExportOptions {
    /// Influences written per vertex: 4 (`JOINTS_0`/`WEIGHTS_0`, default) or 8
    /// (adds `JOINTS_1`/`WEIGHTS_1` when any vertex has more than 4).
    pub max_influences: usize,
    /// Which normals to write (default [`ExportNormals::Keep`]).
    pub normals: ExportNormals,
    /// glTF materials, indexed by the face `material` layer. Indices without
    /// an entry get a plain placeholder material.
    pub materials: Vec<Material>,
    /// A pose to write as a one-key animation clip (default none).
    pub pose_clip: Option<PoseClip>,
    /// Polyline sets (hair strands, curves) written after the scene's
    /// objects, each as one node with a `LINES` (mode 1) primitive.
    pub lines: Vec<LineSet>,
    /// Texture images, indexed by the materials' [`TextureRef::image`].
    /// Embedded ones go into the binary buffer (GLB) or the embedded buffer
    /// (`.gltf`); only images a written material uses are exported.
    pub images: Vec<Image>,
    /// Write `NORMAL` offsets with each morph target (default true).
    pub morph_normals: bool,
    /// Node hierarchy over the scene's objects (`None`, the default: one
    /// root node per object). An object's mesh is then in the space of the
    /// node that holds it; objects no node holds stay roots.
    pub tree: Option<crate::scene_graph::NodeTree>,
    /// How the tree's instance sets are written.
    pub instancing: InstanceExport,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions {
            max_influences: 4,
            normals: ExportNormals::Keep,
            materials: Vec::new(),
            pose_clip: None,
            lines: Vec::new(),
            images: Vec::new(),
            morph_normals: true,
            tree: None,
            instancing: InstanceExport::Nodes,
        }
    }
}

/// Polylines exported as one glTF mesh with a `LINES` primitive (mode 1):
/// `POSITION`, an index pair per segment, and when given, a per-point
/// radius as the application attribute `_RADIUS` (glTF allows attributes
/// starting with `_`; viewers ignore it). The node's
/// `extras.meshforge_curves` holds `{"curves": N, "points": P, ...extras}`
/// (the command layer adds `points_per_curve` when every strand has the
/// same count). Strands are recovered from the indices: a strand is a run
/// of segments each starting at the previous one's end index; a new strand
/// starts where that chain breaks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineSet {
    /// Node and mesh name.
    pub name: String,
    /// Every point, polyline after polyline.
    pub positions: Vec<Point3>,
    /// Polyline `i` is `positions[offsets[i] .. offsets[i + 1]]` (one more
    /// entry than polylines, starting at 0).
    pub offsets: Vec<u32>,
    /// Radius per point (empty: none written).
    pub radius: Vec<f32>,
    /// More per-point float attributes, written as given (names should
    /// start with `_`, e.g. `_MELANIN`); each one value per point.
    pub point_attrs: Vec<(String, Vec<f32>)>,
    /// Linear RGB per point, written as `COLOR_0` (empty: none).
    pub colors: Vec<[f32; 3]>,
    /// Material index into [`ExportOptions::materials`] (`None`: none).
    pub material: Option<usize>,
    /// Extra keys merged into `extras.meshforge_curves`.
    pub extras: serde_json::Map<String, Value>,
}

/// A static pose exported as a glTF animation with one keyframe (time 0)
/// per posed joint, so viewers (three.js `AnimationMixer`, Blender) show
/// it. The joints it rotates are written with `translation` / `rotation` /
/// `scale` instead of `matrix` (glTF animates only those); the mesh, the
/// skin and the inverse bind matrices are unchanged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PoseClip {
    /// Animation name.
    pub name: String,
    /// Per scene skeleton, per bone: a rotation applied in the bone's bind
    /// frame on top of its bind ([`Skeleton::pose_world`] convention), or
    /// `None` to leave the bone at bind.
    pub rotations: Vec<Vec<Option<Mat4>>>,
}

/// `(translation, rotation quaternion [x, y, z, w], scale)` of an affine
/// matrix without shear. A negative determinant flips the X scale.
fn decompose_trs(m: &Mat4) -> ([f32; 3], [f32; 4], [f32; 3]) {
    let col = |c: usize| [m[c * 4], m[c * 4 + 1], m[c * 4 + 2]];
    let len = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let (c0, c1, c2) = (col(0), col(1), col(2));
    let mut sc = [len(c0), len(c1), len(c2)];
    let det = c0[0] * (c1[1] * c2[2] - c1[2] * c2[1]) - c1[0] * (c0[1] * c2[2] - c0[2] * c2[1])
        + c2[0] * (c0[1] * c1[2] - c0[2] * c1[1]);
    if det < 0.0 {
        sc[0] = -sc[0];
    }
    let n = |v: [f32; 3], k: f32| if k != 0.0 { v.map(|x| x / k) } else { v };
    let r = [n(c0, sc[0]), n(c1, sc[1]), n(c2, sc[2])];
    ([m[12], m[13], m[14]], quat_from_rot(&r), sc)
}

/// Unit quaternion `[x, y, z, w]` of a rotation given by its columns.
fn quat_from_rot(c: &[[f32; 3]; 3]) -> [f32; 4] {
    // e(row, col)
    let e = |r: usize, k: usize| c[k][r];
    let tr = e(0, 0) + e(1, 1) + e(2, 2);
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [
            (e(2, 1) - e(1, 2)) / s,
            (e(0, 2) - e(2, 0)) / s,
            (e(1, 0) - e(0, 1)) / s,
            0.25 * s,
        ]
    } else if e(0, 0) > e(1, 1) && e(0, 0) > e(2, 2) {
        let s = (1.0 + e(0, 0) - e(1, 1) - e(2, 2)).sqrt() * 2.0;
        [
            0.25 * s,
            (e(0, 1) + e(1, 0)) / s,
            (e(0, 2) + e(2, 0)) / s,
            (e(2, 1) - e(1, 2)) / s,
        ]
    } else if e(1, 1) > e(2, 2) {
        let s = (1.0 + e(1, 1) - e(0, 0) - e(2, 2)).sqrt() * 2.0;
        [
            (e(0, 1) + e(1, 0)) / s,
            0.25 * s,
            (e(1, 2) + e(2, 1)) / s,
            (e(0, 2) - e(2, 0)) / s,
        ]
    } else {
        let s = (1.0 + e(2, 2) - e(0, 0) - e(1, 1)).sqrt() * 2.0;
        [
            (e(0, 2) + e(2, 0)) / s,
            (e(1, 2) + e(2, 1)) / s,
            0.25 * s,
            (e(1, 0) - e(0, 1)) / s,
        ]
    };
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l > 0.0 && l.is_finite() {
        q.map(|x| x / l)
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Writes `trs` on a node as glTF `translation` / `rotation` / `scale`,
/// leaving out identity parts.
fn put_trs(n: &mut Value, (t, q, sc): ([f32; 3], [f32; 4], [f32; 3])) {
    if t != [0.0; 3] {
        n["translation"] = json!(t.to_vec());
    }
    if q != [0.0, 0.0, 0.0, 1.0] {
        n["rotation"] = json!(q.to_vec());
    }
    if sc != [1.0; 3] {
        n["scale"] = json!(sc.to_vec());
    }
}

/// Normals written by the exporter. Vertices are split wherever corner
/// normals differ, so hard edges export as hard edges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExportNormals {
    /// The mesh's `normal` layer (corner or vertex) if it has one, else
    /// smooth vertex normals.
    Keep,
    /// Smooth (angle-weighted) across every edge.
    Smooth,
    /// One normal per face (faceted).
    Flat,
    /// Hard edges where faces meet at more than this many degrees, smooth
    /// elsewhere ("auto smooth").
    Auto(f32),
    /// Each object's own shading: a mesh with shading state
    /// ([`crate::ops::has_shading`]) writes its stored custom normals if it
    /// has them, else its flat faces and sharp edges
    /// ([`crate::ops::shading_normals`]); a mesh without shading state writes
    /// `Auto` with this angle (the same bits as `Auto`).
    Object(f32),
}

/// A PBR metallic-roughness material, with optional texture maps.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    /// Material name.
    pub name: String,
    /// Linear RGBA base colour (glTF `baseColorFactor`). Alpha < 1 exports
    /// with `alphaMode` `BLEND` unless [`Material::alpha_mode`] says otherwise.
    pub base_color: [f32; 4],
    /// `metallicFactor`, 0..=1.
    pub metallic: f32,
    /// `roughnessFactor`, 0..=1.
    pub roughness: f32,
    /// `baseColorTexture` (sRGB colour; multiplied by `base_color`).
    pub base_color_texture: Option<TextureRef>,
    /// `metallicRoughnessTexture` (roughness in G, metallic in B).
    pub metallic_roughness_texture: Option<TextureRef>,
    /// `normalTexture` (tangent space; [`TextureRef::scale`] is its `scale`).
    pub normal_texture: Option<TextureRef>,
    /// `occlusionTexture` (R channel; [`TextureRef::scale`] is its `strength`).
    pub occlusion_texture: Option<TextureRef>,
    /// `emissiveTexture` (sRGB; multiplied by `emissive`).
    pub emissive_texture: Option<TextureRef>,
    /// `KHR_materials_anisotropy` direction map (red, green: direction in
    /// the tangent frame, mapped from -1..1 to 0..1; blue: strength). Hair
    /// cards use it for the strand flow.
    pub anisotropy_texture: Option<TextureRef>,
    /// `KHR_materials_anisotropy` strength, 0..=1 (written when above 0 or
    /// with a map).
    pub anisotropy_strength: f32,
    /// `KHR_materials_anisotropy` rotation of the direction, radians
    /// (counter-clockwise from the tangent).
    pub anisotropy_rotation: f32,
    /// Linear `emissiveFactor`.
    pub emissive: [f32; 3],
    /// `KHR_materials_emissive_strength` (1 = not written).
    pub emissive_strength: f32,
    /// `alphaMode`; `None`: `BLEND` if the base alpha is below 1, else opaque.
    pub alpha_mode: Option<AlphaMode>,
    /// `alphaCutoff` for [`AlphaMode::Mask`] (default 0.5).
    pub alpha_cutoff: f32,
    /// `doubleSided`.
    pub double_sided: bool,
    /// Other material extensions copied verbatim (only ones without
    /// texture references; import drops the rest and says so).
    pub extensions: Map<String, Value>,
}

impl Default for Material {
    fn default() -> Self {
        Material {
            name: String::new(),
            base_color: [1.0; 4],
            metallic: 1.0,
            roughness: 1.0,
            base_color_texture: None,
            metallic_roughness_texture: None,
            normal_texture: None,
            occlusion_texture: None,
            emissive_texture: None,
            anisotropy_texture: None,
            anisotropy_strength: 0.0,
            anisotropy_rotation: 0.0,
            emissive: [0.0; 3],
            emissive_strength: 1.0,
            alpha_mode: None,
            alpha_cutoff: 0.5,
            double_sided: false,
            extensions: Map::new(),
        }
    }
}

impl Material {
    /// The texture slots, in a fixed order: base colour, metallic-roughness,
    /// normal, occlusion, emissive, anisotropy.
    pub fn textures(&self) -> [Option<&TextureRef>; 6] {
        [
            self.base_color_texture.as_ref(),
            self.metallic_roughness_texture.as_ref(),
            self.normal_texture.as_ref(),
            self.occlusion_texture.as_ref(),
            self.emissive_texture.as_ref(),
            self.anisotropy_texture.as_ref(),
        ]
    }
}

fn material_json(
    m: &Material,
    tw: &mut TexWriter,
    images: &[Image],
    bin: &mut dyn FnMut(&[u8]) -> usize,
) -> Result<Value, GltfError> {
    let mut v = json!({
        "name": m.name,
        "pbrMetallicRoughness": {
            "baseColorFactor": m.base_color.to_vec(),
            "metallicFactor": m.metallic,
            "roughnessFactor": m.roughness,
        }
    });
    if let Some(t) = &m.base_color_texture {
        v["pbrMetallicRoughness"]["baseColorTexture"] = tw.info(t, None, images, bin)?;
    }
    if let Some(t) = &m.metallic_roughness_texture {
        v["pbrMetallicRoughness"]["metallicRoughnessTexture"] = tw.info(t, None, images, bin)?;
    }
    if let Some(t) = &m.normal_texture {
        v["normalTexture"] = tw.info(t, Some("scale"), images, bin)?;
    }
    if let Some(t) = &m.occlusion_texture {
        v["occlusionTexture"] = tw.info(t, Some("strength"), images, bin)?;
    }
    if let Some(t) = &m.emissive_texture {
        v["emissiveTexture"] = tw.info(t, None, images, bin)?;
    }
    if m.emissive != [0.0; 3] {
        v["emissiveFactor"] = json!(m.emissive.to_vec());
    }
    match m.alpha_mode {
        None if m.base_color[3] < 1.0 => v["alphaMode"] = json!("BLEND"),
        None | Some(AlphaMode::Opaque) => {}
        Some(a) => v["alphaMode"] = a.json(),
    }
    if m.alpha_mode == Some(AlphaMode::Mask) && m.alpha_cutoff != 0.5 {
        v["alphaCutoff"] = json!(m.alpha_cutoff);
    }
    if m.double_sided {
        v["doubleSided"] = json!(true);
    }
    let mut ext = m.extensions.clone();
    if m.anisotropy_strength > 0.0 || m.anisotropy_texture.is_some() {
        let mut a = json!({ "anisotropyStrength": m.anisotropy_strength });
        if m.anisotropy_rotation != 0.0 {
            a["anisotropyRotation"] = json!(m.anisotropy_rotation);
        }
        if let Some(t) = &m.anisotropy_texture {
            a["anisotropyTexture"] = tw.info(t, None, images, bin)?;
        }
        ext.insert(ANISOTROPY.into(), a);
    }
    if m.emissive_strength != 1.0 {
        ext.insert(
            EMISSIVE_STRENGTH.into(),
            json!({ "emissiveStrength": m.emissive_strength }),
        );
    }
    if !ext.is_empty() {
        v["extensions"] = Value::Object(ext);
    }
    Ok(v)
}

const EMISSIVE_STRENGTH: &str = "KHR_materials_emissive_strength";
const ANISOTROPY: &str = "KHR_materials_anisotropy";

/// Size of what was exported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportStats {
    /// glTF vertices written (after splitting at seams and hard edges).
    pub vertices: usize,
    /// Triangles written.
    pub triangles: usize,
    /// Joints of a [`PoseClip`] whose bind has a non-uniform scale: glTF
    /// applies TRS as `T * R * S`, so their animated rotation is only
    /// approximately the pose.
    pub nonuniform_pose_joints: usize,
    /// Line segments written ([`ExportOptions::lines`]).
    pub line_segments: usize,
    /// Line points written.
    pub line_points: usize,
    /// Vertices whose stored tangent was (nearly) parallel to the written
    /// normal, or missing: written as an arbitrary unit vector across it.
    pub fallback_tangents: usize,
    /// Morph targets written (shape keys, all objects).
    pub morph_targets: usize,
    /// Animation channels written.
    pub animation_channels: usize,
    /// Action channels left out: their joint, object or shape key is not
    /// in the scene, or the path does not fit the target.
    pub skipped_channels: usize,
    /// Objects whose shape-key weight channels had different
    /// interpolations and were merged into one linear `weights` channel.
    pub resampled_weight_channels: usize,
    /// Animated joints whose bind has a non-uniform scale (their scale and
    /// rotation channels are approximate in glTF's `T * R * S`).
    pub nonuniform_animated_joints: usize,
    /// Transform channels of skinned objects left out: glTF ignores a
    /// skinned mesh node's transform (key the skeleton's joints instead).
    pub skinned_object_channels: usize,
}

/// Exports a scene as binary glTF (`.glb`).
pub fn export_glb(scene: &Scene) -> Result<Vec<u8>, GltfError> {
    export_glb_with(scene, &ExportOptions::default())
}

/// Exports a scene as binary glTF with options.
pub fn export_glb_with(scene: &Scene, opts: &ExportOptions) -> Result<Vec<u8>, GltfError> {
    export_glb_with_stats(scene, opts).map(|(b, _)| b)
}

/// Exports a scene as binary glTF with options, and reports what was written.
pub fn export_glb_with_stats(
    scene: &Scene,
    opts: &ExportOptions,
) -> Result<(Vec<u8>, ExportStats), GltfError> {
    let (mut doc, bin, stats) = build_document(scene, opts)?;
    doc["buffers"] = json!([{ "byteLength": bin.len() }]);
    let mut js = serde_json::to_vec(&doc).map_err(|e| GltfError::Json(e.to_string()))?;
    while js.len() % 4 != 0 {
        js.push(b' ');
    }
    let mut bin = bin;
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let total = 12 + 8 + js.len() + if bin.is_empty() { 0 } else { 8 + bin.len() };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(js.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&js);
    if !bin.is_empty() {
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
        out.extend_from_slice(&bin);
    }
    Ok((out, stats))
}

/// Exports a scene as `.gltf` JSON with the buffer embedded as a base64 data URI.
pub fn export_gltf_embedded(scene: &Scene) -> Result<String, GltfError> {
    let (mut doc, bin, _) = build_document(scene, &ExportOptions::default())?;
    if !bin.is_empty() {
        doc["buffers"] = json!([{
            "byteLength": bin.len(),
            "uri": format!("data:application/octet-stream;base64,{}", base64::encode(&bin)),
        }]);
    }
    serde_json::to_string(&doc).map_err(|e| GltfError::Json(e.to_string()))
}

#[derive(Default)]
struct Bin {
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;

impl Bin {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while self.data.len() % 4 != 0 {
            self.data.push(0);
        }
        let mut v =
            json!({ "buffer": 0, "byteOffset": self.data.len(), "byteLength": bytes.len() });
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.data.extend_from_slice(bytes);
        self.views.push(v);
        self.views.len() - 1
    }

    fn accessor(&mut self, view: usize, ctype: u32, count: usize, ty: &str, extra: Value) -> usize {
        let mut a =
            json!({ "bufferView": view, "componentType": ctype, "count": count, "type": ty });
        if let Value::Object(m) = extra {
            for (k, v) in m {
                a[k] = v;
            }
        }
        self.accessors.push(a);
        self.accessors.len() - 1
    }

    fn floats<const N: usize>(
        &mut self,
        vals: &[[f32; N]],
        ty: &str,
        target: Option<u32>,
        minmax: bool,
    ) -> usize {
        let mut bytes = Vec::with_capacity(vals.len() * N * 4);
        for v in vals {
            for x in v {
                bytes.extend_from_slice(&x.to_le_bytes());
            }
        }
        let view = self.view(&bytes, target);
        let extra = if minmax && !vals.is_empty() {
            let mut lo = [f32::INFINITY; N];
            let mut hi = [f32::NEG_INFINITY; N];
            for v in vals {
                for k in 0..N {
                    lo[k] = lo[k].min(v[k]);
                    hi[k] = hi[k].max(v[k]);
                }
            }
            json!({ "min": lo.to_vec(), "max": hi.to_vec() })
        } else {
            json!({})
        };
        self.accessor(view, 5126, vals.len(), ty, extra)
    }

    fn u16x4(&mut self, vals: &[[u16; 4]]) -> usize {
        let mut bytes = Vec::with_capacity(vals.len() * 8);
        for v in vals {
            for x in v {
                bytes.extend_from_slice(&x.to_le_bytes());
            }
        }
        let view = self.view(&bytes, Some(ARRAY_BUFFER));
        self.accessor(view, 5123, vals.len(), "VEC4", json!({}))
    }

    fn indices(&mut self, idx: &[u32], max_index: u32) -> usize {
        if max_index < 65535 {
            let mut bytes = Vec::with_capacity(idx.len() * 2);
            for &i in idx {
                bytes.extend_from_slice(&(i as u16).to_le_bytes());
            }
            let view = self.view(&bytes, Some(ELEMENT_ARRAY_BUFFER));
            self.accessor(view, 5123, idx.len(), "SCALAR", json!({}))
        } else {
            let mut bytes = Vec::with_capacity(idx.len() * 4);
            for &i in idx {
                bytes.extend_from_slice(&i.to_le_bytes());
            }
            let view = self.view(&bytes, Some(ELEMENT_ARRAY_BUFFER));
            self.accessor(view, 5125, idx.len(), "SCALAR", json!({}))
        }
    }
}

/// Exported attribute source: corner layer or vertex layer.
enum Src<'a> {
    Corner(&'a AttrData),
    Vertex(&'a AttrData),
}

fn find_layer<'a>(m: &'a Mesh, name: &str) -> Option<Src<'a>> {
    if let Some(a) = m.attr(AttrDomain::Corner, name) {
        return Some(Src::Corner(a));
    }
    m.attr(AttrDomain::Vertex, name).map(Src::Vertex)
}

fn build_document(
    scene: &Scene,
    opts: &ExportOptions,
) -> Result<(Value, Vec<u8>, ExportStats), GltfError> {
    let mut stats = ExportStats::default();
    let mut bin = Bin::default();
    let mut nodes: Vec<Value> = Vec::new();
    let mut meshes: Vec<Value> = Vec::new();
    let mut skins: Vec<Value> = Vec::new();
    let mut scene_nodes: Vec<usize> = Vec::new();
    let mut max_material: i32 = 0;

    // Skeletons -> joint nodes + skins.
    let mut skin_of_skeleton: Vec<Option<usize>> = vec![None; scene.skeletons.len()];
    // Pose clip keys: (joint node, rotation quaternion).
    let mut keys: Vec<(usize, [f32; 4])> = Vec::new();
    let animated = anim::animated_joints(scene);
    let mut skel_base: Vec<Option<usize>> = vec![None; scene.skeletons.len()];
    let mut object_node: Vec<Option<usize>> = vec![None; scene.objects.len()];
    // Objects a tree node holds get their node(s) from `nodes::write_tree`.
    let mut in_tree = vec![false; scene.objects.len()];
    let mut mesh_of: Vec<(usize, Option<usize>)> = Vec::new();
    for n in opts.tree.iter().flat_map(|t| &t.nodes) {
        use crate::scene_graph::NodeContent as C;
        if let C::Object(o) | C::Instances { object: o, .. } = n.content {
            if let Some(x) = in_tree.get_mut(o) {
                *x = true;
            }
        }
    }
    for (si, sk) in scene.skeletons.iter().enumerate() {
        if sk.is_empty() {
            continue;
        }
        sk.validate()
            .map_err(|e| GltfError::Invalid(format!("skeleton {si}: {e}")))?;
        let base = nodes.len();
        skel_base[si] = Some(base);
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); sk.len()];
        for (i, b) in sk.bones.iter().enumerate() {
            if let Some(p) = b.parent {
                children[p as usize].push(base + i);
            }
        }
        let mut ibms: Vec<[f32; 16]> = Vec::with_capacity(sk.len());
        for (i, b) in sk.bones.iter().enumerate() {
            let local = sk
                .local_bind(i)
                .ok_or_else(|| GltfError::Invalid(format!("bone {i} bind not invertible")))?;
            let mut n = json!({ "name": b.name });
            if let Some(role) = &b.role {
                n["extras"] = json!({ ROLE_EXTRA: role });
            }
            let posed = opts
                .pose_clip
                .as_ref()
                .and_then(|c| c.rotations.get(si))
                .and_then(|r| r.get(i).copied().flatten());
            if let Some(r) = posed {
                // Animated joints carry TRS (glTF animates nothing else).
                let trs = decompose_trs(&local);
                let sc = trs.2.map(f32::abs);
                if (sc[0] - sc[1]).abs() > 1e-4 * sc[0].max(sc[1])
                    || (sc[0] - sc[2]).abs() > 1e-4 * sc[0].max(sc[2])
                {
                    stats.nonuniform_pose_joints += 1;
                }
                let (_, rq, _) =
                    decompose_trs(&mat4_mul(&mat4_from_trs([0.0; 3], trs.1, [1.0; 3]), &r));
                keys.push((base + i, rq));
                put_trs(&mut n, trs);
            } else if animated[si][i] {
                // Animated joints carry TRS (glTF animates nothing else).
                let trs = decompose_trs(&local);
                if !anim::uniform(trs.2) {
                    stats.nonuniform_animated_joints += 1;
                }
                put_trs(&mut n, trs);
            } else if local != MAT4_IDENTITY {
                n["matrix"] = json!(local.to_vec());
            }
            if !children[i].is_empty() {
                n["children"] = json!(children[i]);
            }
            nodes.push(n);
            ibms.push(sk.inverse_bind(i).expect("validated"));
            if b.parent.is_none() {
                scene_nodes.push(base + i);
            }
        }
        let ibm_acc = bin.floats(&ibms, "MAT4", None, false);
        let root = sk
            .bones
            .iter()
            .position(|b| b.parent.is_none())
            .unwrap_or(0);
        skins.push(json!({
            "joints": (base..base + sk.len()).collect::<Vec<_>>(),
            "inverseBindMatrices": ibm_acc,
            "skeleton": base + root,
        }));
        skin_of_skeleton[si] = Some(skins.len() - 1);
    }

    for (oi, obj) in scene.objects.iter().enumerate() {
        let m = &obj.mesh;
        let skin =
            match obj.skeleton {
                Some(s) => Some(*skin_of_skeleton.get(s).ok_or_else(|| {
                    GltfError::Invalid(format!("object {oi}: missing skeleton {s}"))
                })?)
                .flatten(),
                None => None,
            };
        let weights = if skin.is_some() {
            m.skin_weights()
        } else {
            None
        };

        // Attribute sources.
        // Sharp edges and flat faces (shading state) bind every computed
        // mode; a mesh without them gets the plain modes' bits.
        let stored = m.attr(AttrDomain::Corner, attr::NORMAL).is_some()
            || m.attr(AttrDomain::Vertex, attr::NORMAL).is_some();
        let mode = match opts.normals {
            ExportNormals::Keep => None,
            ExportNormals::Smooth => Some(crate::ops::NormalMode::Smooth),
            ExportNormals::Flat => Some(crate::ops::NormalMode::Flat),
            ExportNormals::Auto(a) => Some(crate::ops::NormalMode::Auto { angle_deg: a }),
            ExportNormals::Object(a) => {
                if !crate::ops::has_shading(m) {
                    Some(crate::ops::NormalMode::Auto { angle_deg: a })
                } else if stored {
                    None
                } else {
                    Some(crate::ops::NormalMode::Smooth)
                }
            }
        };
        let computed = mode.map(|md| AttrData::Vec3(crate::ops::shaded_corner_normals(m, md)));
        let normal = match &computed {
            Some(c) => Some(Src::Corner(c)),
            None => find_layer(m, attr::NORMAL).filter(|s| {
                matches!(
                    s,
                    Src::Corner(AttrData::Vec3(_)) | Src::Vertex(AttrData::Vec3(_))
                )
            }),
        };
        let mut uvs: Vec<Src> = Vec::new();
        for n in 0..8 {
            match find_layer(m, &attr::uv_name(n)) {
                Some(s @ (Src::Corner(AttrData::Vec2(_)) | Src::Vertex(AttrData::Vec2(_)))) => {
                    uvs.push(s)
                }
                _ => break,
            }
        }
        let color = find_layer(m, attr::COLOR0).filter(|s| {
            matches!(
                s,
                Src::Corner(AttrData::Vec4(_) | AttrData::Vec3(_))
                    | Src::Vertex(AttrData::Vec4(_) | AttrData::Vec3(_))
            )
        });
        // Tangents (`xyz` along +u, `w` = ±1) only with normals and UVs, as
        // glTF requires, and only when every one is a unit vector with w ±1
        // (an edit that added corners without tangents leaves zeros: the
        // layer is then left out rather than written wrong).
        let unit = |t: &[f32; 4]| {
            let l = t[0] * t[0] + t[1] * t[1] + t[2] * t[2];
            (0.98..=1.02).contains(&l) && t[3].abs() == 1.0
        };
        let tangent = find_layer(m, attr::TANGENT)
            .filter(|s| match s {
                Src::Corner(AttrData::Vec4(t)) => {
                    m.faces().flat_map(|f| m.face_halfedges(f)).all(|h| t.get(h.index()).is_some_and(unit))
                }
                Src::Vertex(AttrData::Vec4(t)) => m.vertices().all(|v| t.get(v.index()).is_some_and(unit)),
                _ => false,
            })
            .filter(|_| normal.is_some() && !uvs.is_empty());
        let mut corner_layers: Vec<&AttrData> = Vec::new();
        for s in normal.iter().chain(uvs.iter()).chain(color.iter()).chain(tangent.iter()) {
            if let Src::Corner(a) = s {
                corner_layers.push(a);
            }
        }
        let flat = flatten(m, &corner_layers);
        let nout = flat.vert_src.len();
        stats.vertices += nout;
        stats.triangles += flat.tris.len();
        let pick = |s: &Src, o: usize| -> usize {
            match s {
                Src::Corner(_) => flat.corner_src[o] as usize,
                Src::Vertex(_) => flat.vert_src[o] as usize,
            }
        };
        let mut attrs = Map::new();
        // `Scalar` may become f64; glTF positions are always f32.
        #[allow(clippy::unnecessary_cast)]
        let pos: Vec<[f32; 3]> = flat
            .vert_src
            .iter()
            .map(|&v| m.pos[v as usize].map(|x| x as f32))
            .collect();
        attrs.insert(
            "POSITION".into(),
            json!(bin.floats(&pos, "VEC3", Some(ARRAY_BUFFER), true)),
        );

        let normals: Vec<[f32; 3]> = match &normal {
            Some(s) => {
                let (Src::Corner(a) | Src::Vertex(a)) = s;
                let v = a.as_vec3().expect("filtered");
                (0..nout)
                    .map(|o| {
                        let c = pick(s, o);
                        if c == u32::MAX as usize {
                            [0.0, 0.0, 1.0]
                        } else {
                            fix_normal(v[c])
                        }
                    })
                    .collect()
            }
            None => {
                let vn = m.vertex_normals();
                flat.vert_src
                    .iter()
                    .map(|&v| fix_normal(vn[v as usize]))
                    .collect()
            }
        };
        attrs.insert(
            "NORMAL".into(),
            json!(bin.floats(&normals, "VEC3", Some(ARRAY_BUFFER), false)),
        );

        // Tangents are made orthogonal to the normals actually written
        // (Gram-Schmidt: t - n (n.t), normalised), so a merge, recomputed or
        // flat/auto normals can't leave a skewed TANGENT; one already
        // orthogonal is written as stored. A tangent (nearly) parallel to
        // its normal has no usable direction: that corner gets any unit
        // vector across the normal and is counted
        // ([`ExportStats::fallback_tangents`]).
        let tangent_vals: Option<Vec<[f32; 4]>> = tangent.as_ref().map(|s| {
            let (Src::Corner(a) | Src::Vertex(a)) = s;
            let v = a.as_vec4().expect("filtered");
            (0..nout)
                .map(|o| {
                    let c = pick(s, o);
                    let n = normals[o];
                    let t = if c == u32::MAX as usize { None } else { orthogonal_tangent(v[c], n) };
                    t.unwrap_or_else(|| {
                        stats.fallback_tangents += 1;
                        any_perpendicular(n)
                    })
                })
                .collect()
        });
        if let Some(vals) = &tangent_vals {
            attrs.insert(
                "TANGENT".into(),
                json!(bin.floats(vals, "VEC4", Some(ARRAY_BUFFER), false)),
            );
        }
        for (n, s) in uvs.iter().enumerate() {
            let (Src::Corner(a) | Src::Vertex(a)) = s;
            let v = a.as_vec2().expect("filtered");
            let vals: Vec<[f32; 2]> = (0..nout)
                .map(|o| {
                    let c = pick(s, o);
                    if c == u32::MAX as usize {
                        [0.0; 2]
                    } else {
                        v[c]
                    }
                })
                .collect();
            attrs.insert(
                format!("TEXCOORD_{n}"),
                json!(bin.floats(&vals, "VEC2", Some(ARRAY_BUFFER), false)),
            );
        }
        if let Some(s) = &color {
            let (Src::Corner(a) | Src::Vertex(a)) = s;
            let get = |c: usize| -> [f32; 4] {
                if c == u32::MAX as usize {
                    return [1.0; 4];
                }
                match a {
                    AttrData::Vec4(v) => v[c],
                    AttrData::Vec3(v) => [v[c][0], v[c][1], v[c][2], 1.0],
                    _ => [1.0; 4],
                }
            };
            let vals: Vec<[f32; 4]> = (0..nout).map(|o| get(pick(s, o))).collect();
            attrs.insert(
                "COLOR_0".into(),
                json!(bin.floats(&vals, "VEC4", Some(ARRAY_BUFFER), false)),
            );
        }
        if let Some(w) = weights {
            let eight = opts.max_influences > 4 && w.max_influences() > 4;
            if eight {
                let (j, wt) = w.to_fixed::<8>();
                let j0: Vec<[u16; 4]> = flat
                    .vert_src
                    .iter()
                    .map(|&v| first4(&j[v as usize]))
                    .collect();
                let j1: Vec<[u16; 4]> = flat
                    .vert_src
                    .iter()
                    .map(|&v| last4(&j[v as usize]))
                    .collect();
                let w0: Vec<[f32; 4]> = flat
                    .vert_src
                    .iter()
                    .map(|&v| {
                        let x = &wt[v as usize];
                        // Unweighted vertices bind fully to joint 0 (glTF requires sum 1).
                        if x.iter().all(|&w| w == 0.0) {
                            [1.0, 0.0, 0.0, 0.0]
                        } else {
                            first4(x)
                        }
                    })
                    .collect();
                let w1: Vec<[f32; 4]> = flat
                    .vert_src
                    .iter()
                    .map(|&v| last4(&wt[v as usize]))
                    .collect();
                attrs.insert("JOINTS_0".into(), json!(bin.u16x4(&j0)));
                attrs.insert(
                    "WEIGHTS_0".into(),
                    json!(bin.floats(&w0, "VEC4", Some(ARRAY_BUFFER), false)),
                );
                attrs.insert("JOINTS_1".into(), json!(bin.u16x4(&j1)));
                attrs.insert(
                    "WEIGHTS_1".into(),
                    json!(bin.floats(&w1, "VEC4", Some(ARRAY_BUFFER), false)),
                );
            } else {
                let (j, wt) = w.to_fixed4();
                let j0: Vec<[u16; 4]> = flat.vert_src.iter().map(|&v| j[v as usize]).collect();
                let w0: Vec<[f32; 4]> = flat
                    .vert_src
                    .iter()
                    .map(|&v| {
                        let x = wt[v as usize];
                        // Unweighted vertices bind fully to joint 0 (glTF requires sum 1).
                        if x == [0.0; 4] {
                            [1.0, 0.0, 0.0, 0.0]
                        } else {
                            x
                        }
                    })
                    .collect();
                attrs.insert("JOINTS_0".into(), json!(bin.u16x4(&j0)));
                attrs.insert(
                    "WEIGHTS_0".into(),
                    json!(bin.floats(&w0, "VEC4", Some(ARRAY_BUFFER), false)),
                );
            }
        }

        // Shape keys -> morph targets (shared by every primitive).
        let (targets, target_weights) = if obj.shape_keys.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            let source = match mode {
                Some(md) => anim::NormalSource::Mode(md),
                None => anim::NormalSource::Vertex,
            };
            anim::morph_targets(
                m,
                &obj.shape_keys,
                &flat.vert_src,
                &flat.corner_src,
                &normals,
                &source,
                opts.morph_normals,
                &mut bin,
                &mut stats,
            )
        };

        // Primitives grouped by material layer.
        let mat = m
            .attr(AttrDomain::Face, attr::MATERIAL)
            .and_then(|a| a.as_i32());
        let mut groups: Vec<(i32, Vec<u32>)> = Vec::new();
        if let Some(mat) = mat {
            let mut keys: Vec<i32> = flat.tri_face.iter().map(|&f| mat[f as usize]).collect();
            keys.sort_unstable();
            keys.dedup();
            for k in keys {
                groups.push((k, Vec::new()));
            }
            for (t, &f) in flat.tris.iter().zip(&flat.tri_face) {
                let k = mat[f as usize];
                let g = groups
                    .binary_search_by_key(&k, |g| g.0)
                    .expect("key present");
                groups[g].1.extend_from_slice(t);
            }
        } else {
            groups.push((-1, flat.tris.iter().flatten().copied().collect()));
        }
        let max_index = nout.saturating_sub(1) as u32;
        let mut prims = Vec::new();
        for (k, idx) in &groups {
            let acc = bin.indices(idx, max_index);
            let mut prim =
                json!({ "attributes": Value::Object(attrs.clone()), "indices": acc, "mode": 4 });
            if !targets.is_empty() {
                prim["targets"] = json!(targets);
            }
            if *k >= 0 {
                prim["material"] = json!(k);
                max_material = max_material.max(*k + 1);
            }
            prims.push(prim);
        }
        let mut mesh_json = json!({ "name": obj.name, "primitives": prims });
        let seams = edge_pairs(m, m.seam_edges(), &flat.vert_src, &flat.tris);
        let sharp = edge_pairs(m, m.sharp_edges(), &flat.vert_src, &flat.tris);
        let mut extras = serde_json::Map::new();
        if !seams.is_empty() {
            extras.insert(SEAMS_EXTRA.into(), json!(seams));
        }
        if !sharp.is_empty() {
            extras.insert(SHARP_EXTRA.into(), json!(sharp));
        }
        if crate::ops::has_shading(m) {
            extras.insert(SHADING_EXTRA.into(), json!(1));
        }
        if let Some(l) = m
            .attr(AttrDomain::Face, attr::SHARP_FACE)
            .and_then(|a| a.as_i32())
        {
            let is_flat = |t: usize| l[flat.tri_face[t] as usize] != 0;
            let nt = flat.tris.len();
            if nt > 0 && (0..nt).all(is_flat) {
                extras.insert(FLAT_EXTRA.into(), json!("all"));
            } else if (0..nt).any(is_flat) {
                // Triangle indices in written order: primitives by material
                // key, each in triangle order (a stable sort by key).
                let mut order: Vec<usize> = (0..nt).collect();
                if let Some(mat) = mat {
                    order.sort_by_key(|&t| mat[flat.tri_face[t] as usize]);
                }
                let list: Vec<usize> = order
                    .iter()
                    .enumerate()
                    .filter(|&(_, &t)| is_flat(t))
                    .map(|(i, _)| i)
                    .collect();
                extras.insert(FLAT_EXTRA.into(), json!(list));
            }
        }
        if !targets.is_empty() {
            mesh_json["weights"] = json!(target_weights);
            anim::shape_key_extras(&obj.shape_keys, &mut extras);
        }
        if !extras.is_empty() {
            mesh_json["extras"] = Value::Object(extras);
        }
        meshes.push(mesh_json);
        mesh_of.push((meshes.len() - 1, weights.and(skin)));
        if in_tree[oi] {
            continue;
        }
        let mut node = json!({ "name": obj.name, "mesh": meshes.len() - 1 });
        if weights.is_some() {
            node["skin"] = json!(skin.expect("weights imply skin"));
        }
        nodes.push(node);
        scene_nodes.push(nodes.len() - 1);
        object_node[oi] = Some(nodes.len() - 1);
    }
    let parts = match &opts.tree {
        Some(t) => Some(nodes::write_tree(
            t,
            opts.instancing,
            &mesh_of,
            &mut bin,
            &mut nodes,
            &mut scene_nodes,
            &mut object_node,
        )?),
        None => None,
    };

    for ls in &opts.lines {
        let n = ls.offsets.len().saturating_sub(1);
        let np = ls.positions.len();
        if ls.offsets.first().copied().unwrap_or(0) != 0
            || ls.offsets.windows(2).any(|w| w[1] < w[0])
            || ls.offsets.last().copied().unwrap_or(0) as usize != np
        {
            return Err(GltfError::Invalid(format!("line set {}: bad offsets", ls.name)));
        }
        if (!ls.radius.is_empty() && ls.radius.len() != np)
            || (!ls.colors.is_empty() && ls.colors.len() != np)
            || ls.point_attrs.iter().any(|(_, v)| v.len() != np)
        {
            return Err(GltfError::Invalid(format!("line set {}: per-point attribute count", ls.name)));
        }
        let mut idx: Vec<u32> = Vec::with_capacity(np.saturating_sub(n) * 2);
        for w in ls.offsets.windows(2) {
            for k in w[0]..w[1].saturating_sub(1) {
                idx.push(k);
                idx.push(k + 1);
            }
        }
        let mut node = json!({ "name": ls.name });
        if np > 0 && !idx.is_empty() {
            let pos = bin.floats(&ls.positions, "VEC3", Some(ARRAY_BUFFER), true);
            let mut attrs = serde_json::Map::new();
            attrs.insert("POSITION".into(), json!(pos));
            if !ls.radius.is_empty() {
                let r: Vec<[f32; 1]> = ls.radius.iter().map(|&x| [x]).collect();
                let acc = bin.floats(&r, "SCALAR", Some(ARRAY_BUFFER), false);
                attrs.insert("_RADIUS".into(), json!(acc));
            }
            for (name, vals) in &ls.point_attrs {
                let r: Vec<[f32; 1]> = vals.iter().map(|&x| [x]).collect();
                let acc = bin.floats(&r, "SCALAR", Some(ARRAY_BUFFER), false);
                attrs.insert(name.clone(), json!(acc));
            }
            if !ls.colors.is_empty() {
                let acc = bin.floats(&ls.colors, "VEC3", Some(ARRAY_BUFFER), false);
                attrs.insert("COLOR_0".into(), json!(acc));
            }
            let acc = bin.indices(&idx, np.saturating_sub(1) as u32);
            let mut prim = json!({ "attributes": Value::Object(attrs), "indices": acc, "mode": 1 });
            if let Some(m) = ls.material {
                prim["material"] = json!(m);
                max_material = max_material.max(m as i32 + 1);
            }
            meshes.push(json!({ "name": ls.name, "primitives": [prim] }));
            node["mesh"] = json!(meshes.len() - 1);
        }
        let mut ex = serde_json::Map::new();
        ex.insert("curves".into(), json!(n));
        ex.insert("points".into(), json!(np));
        for (k, v) in &ls.extras {
            ex.insert(k.clone(), v.clone());
        }
        node["extras"] = json!({ "meshforge_curves": Value::Object(ex) });
        stats.line_segments += idx.len() / 2;
        stats.line_points += np;
        nodes.push(node);
        scene_nodes.push(nodes.len() - 1);
    }

    let mut doc = json!({
        "asset": { "version": "2.0", "generator": "meshforge" },
        "scene": 0,
        "scenes": [{ "nodes": scene_nodes }],
        "nodes": nodes,
    });
    if !meshes.is_empty() {
        doc["meshes"] = json!(meshes);
    }
    if !skins.is_empty() {
        doc["skins"] = json!(skins);
    }
    let mut animations: Vec<Value> = Vec::new();
    if let (Some(clip), false) = (&opts.pose_clip, keys.is_empty()) {
        let time = bin.floats(&[[0.0f32]], "SCALAR", None, true);
        let mut samplers = Vec::with_capacity(keys.len());
        let mut channels = Vec::with_capacity(keys.len());
        for (k, (node, q)) in keys.iter().enumerate() {
            let out = bin.floats(&[*q], "VEC4", None, false);
            samplers.push(json!({ "input": time, "output": out, "interpolation": "STEP" }));
            channels.push(json!({ "sampler": k, "target": { "node": node, "path": "rotation" } }));
        }
        animations.push(json!({ "name": clip.name, "samplers": samplers, "channels": channels }));
    }
    animations.extend(anim::write_actions(
        scene,
        &mut bin,
        &skel_base,
        &object_node,
        &mut stats,
    )?);
    if !animations.is_empty() {
        doc["animations"] = json!(animations);
    }
    if max_material > 0 {
        // Indices without a material in the options get a placeholder so they stay valid.
        let mut tw = TexWriter::new(opts.images.len());
        let mut put = |b: &[u8]| bin.view(b, None);
        let mut mats = Vec::with_capacity(max_material as usize);
        for k in 0..max_material {
            mats.push(match opts.materials.get(k as usize) {
                Some(m) => material_json(m, &mut tw, &opts.images, &mut put)?,
                None => json!({ "name": format!("material{k}") }),
            });
        }
        let mut used: Vec<&str> = tw.used.clone();
        let required: Vec<&str> = tw.required.clone();
        for m in opts.materials.iter().take(max_material as usize) {
            if m.emissive_strength != 1.0 && !used.contains(&EMISSIVE_STRENGTH) {
                used.push(EMISSIVE_STRENGTH);
            }
            if (m.anisotropy_strength > 0.0 || m.anisotropy_texture.is_some())
                && !used.contains(&ANISOTROPY)
            {
                used.push(ANISOTROPY);
            }
            for k in m.extensions.keys() {
                if !used.contains(&k.as_str()) {
                    used.push(k);
                }
            }
        }
        doc["materials"] = json!(mats);
        tw.finish(&mut doc, &opts.images);
        if !used.is_empty() {
            used.sort_unstable();
            doc["extensionsUsed"] = json!(used);
        }
        if !required.is_empty() {
            let mut r = required;
            r.sort_unstable();
            doc["extensionsRequired"] = json!(r);
        }
    }
    if let Some(t) = parts {
        doc["scenes"][0]["extras"] = json!({ TREE_EXTRA: 1 });
        if !t.cameras.is_empty() {
            doc["cameras"] = json!(t.cameras);
        }
        if !t.lights.is_empty() {
            doc["extensions"] = json!({ nodes::LIGHTS: { "lights": t.lights } });
        }
        for (key, names) in [("extensionsUsed", t.used), ("extensionsRequired", t.required)] {
            if names.is_empty() {
                continue;
            }
            let mut all: Vec<String> = arr(&doc, key)
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .chain(names.iter().map(|n| n.to_string()))
                .collect();
            all.sort_unstable();
            all.dedup();
            doc[key] = json!(all);
        }
    }
    if !bin.accessors.is_empty() {
        doc["accessors"] = json!(bin.accessors);
        doc["bufferViews"] = json!(bin.views);
    }
    Ok((doc, bin.data, stats))
}

/// A joint's role ([`Bone::role`](crate::skin::Bone::role)): the joint
/// node's `extras.role`, written and read back.
const ROLE_EXTRA: &str = "role";

/// glTF has no UV seams: meshforge writes an object's marked seams as
/// `mesh.extras.meshforge_seams`, a flat list of glTF vertex index pairs
/// (`[a0, b0, a1, b1, ...]`, indices into the primitives' shared vertex
/// accessors), and reads them back on import. Other tools ignore it.
pub const SEAMS_EXTRA: &str = "meshforge_seams";

/// Sharp edges (`mark_sharp`), written like [`SEAMS_EXTRA`] as
/// `mesh.extras.meshforge_sharp_edges` and read back on import.
pub const SHARP_EXTRA: &str = "meshforge_sharp_edges";

/// `mesh.extras.meshforge_shading: 1` marks a mesh that carried shading
/// state ([`crate::ops::has_shading`]); import restores the state (the
/// written normals kept as custom normals, flat faces from
/// [`FLAT_EXTRA`]), so a re-export writes the same normals.
pub const SHADING_EXTRA: &str = "meshforge_shading";

/// Flat-shaded faces (`shade_flat`): `mesh.extras.meshforge_flat_faces`,
/// either `"all"` or the indices of the flat triangles counted across the
/// mesh's primitives in order; import marks the faces they become flat.
pub const FLAT_EXTRA: &str = "meshforge_flat_faces";

/// One exported vertex pair per edge in `edges` (each pair is an edge of
/// some exported triangle), in triangle order.
fn edge_pairs(
    m: &Mesh,
    edges: Vec<crate::handles::EdgeId>,
    vert_src: &[u32],
    tris: &[[u32; 3]],
) -> Vec<u32> {
    if edges.is_empty() {
        return Vec::new();
    }
    let mut want: FxHashSet<(u32, u32)> = edges
        .into_iter()
        .map(|e| {
            let (a, b) = m.edge_vertices(e);
            (a.raw().min(b.raw()), a.raw().max(b.raw()))
        })
        .collect();
    let mut out = Vec::with_capacity(2 * want.len());
    for t in tris {
        for k in 0..3 {
            let (oa, ob) = (t[k], t[(k + 1) % 3]);
            let (a, b) = (vert_src[oa as usize], vert_src[ob as usize]);
            if want.remove(&(a.min(b), a.max(b))) {
                out.extend([oa, ob]);
            }
        }
    }
    out
}

/// `t` made orthogonal to the unit normal `n` (Gram-Schmidt) and
/// normalised, `w` snapped to ±1; `None` when `t` is (nearly) parallel to
/// `n` or not finite.
fn orthogonal_tangent(t: [f32; 4], n: [f32; 3]) -> Option<[f32; 4]> {
    let d = t[0] * n[0] + t[1] * n[1] + t[2] * n[2];
    let w = if t[3] < 0.0 { -1.0 } else { 1.0 };
    let l2 = t[0] * t[0] + t[1] * t[1] + t[2] * t[2];
    if d.abs() < 1e-6 && (l2 - 1.0).abs() < 1e-6 {
        // Already a unit vector across the normal: written as stored.
        return Some([t[0], t[1], t[2], w]);
    }
    let r = [t[0] - n[0] * d, t[1] - n[1] * d, t[2] - n[2] * d];
    let l = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt();
    if !(l.is_finite() && l > 1e-2) {
        return None;
    }
    Some([r[0] / l, r[1] / l, r[2] / l, w])
}

/// A unit tangent perpendicular to the unit normal `n`, `w` = 1 (for
/// corners without a usable tangent).
fn any_perpendicular(n: [f32; 3]) -> [f32; 4] {
    let a = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let t = orthogonal_tangent([a[0], a[1], a[2], 1.0], n);
    t.unwrap_or([1.0, 0.0, 0.0, 1.0])
}

fn fix_normal(n: [f32; 3]) -> [f32; 3] {
    let u = normalize(n);
    if u == [0.0; 3] {
        [0.0, 0.0, 1.0]
    } else {
        u
    }
}

fn first4<T: Copy>(a: &[T; 8]) -> [T; 4] {
    [a[0], a[1], a[2], a[3]]
}
fn last4<T: Copy>(a: &[T; 8]) -> [T; 4] {
    [a[4], a[5], a[6], a[7]]
}

// =====================================================================
// Import
// =====================================================================

/// Import settings.
#[derive(Clone, Debug)]
pub struct ImportOptions {
    /// Weld vertices with bitwise-identical position and skin data (default
    /// true). glTF splits vertices at every UV/normal seam; welding restores
    /// the connectivity and moves seams into corner attributes. Turn off to
    /// keep glTF vertices 1:1.
    pub weld: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        ImportOptions { weld: true }
    }
}

/// Per-object import diagnostics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportStats {
    /// Object name.
    pub name: String,
    /// glTF vertices read (all primitives).
    pub source_vertices: usize,
    /// Triangles read.
    pub source_triangles: usize,
    /// Vertices removed by welding.
    pub welded_vertices: usize,
    /// Degenerate triangles dropped by the builder.
    pub dropped_faces: usize,
    /// Vertex copies made by the builder's non-manifold policy.
    pub split_vertices: usize,
    /// Non-manifold edges cut by the builder.
    pub nonmanifold_edges: usize,
}

/// Resolves an external buffer URI to its bytes.
pub type Resolver<'a> = &'a dyn Fn(&str) -> Option<Vec<u8>>;

/// Imports `.glb` or `.gltf` bytes with default options. External buffer
/// URIs are an error (use [`import_with`] and a resolver).
pub fn import(bytes: &[u8]) -> Result<Scene, GltfError> {
    import_with(bytes, &ImportOptions::default(), None).map(|(s, _)| s)
}

/// Imports with options and an optional external-URI resolver; also returns
/// per-object statistics.
pub fn import_with(
    bytes: &[u8],
    opts: &ImportOptions,
    resolver: Option<Resolver<'_>>,
) -> Result<(Scene, Vec<ImportStats>), GltfError> {
    import_full(bytes, opts, resolver).map(|(s, st, _)| (s, st))
}

/// [`import_with`], also returning warnings about what was skipped
/// (animation channels it cannot map: unsupported paths, channels on nodes
/// that are neither joints nor meshes, transforms of mesh nodes that have
/// a parent, a skin or a rest transform).
pub fn import_full(
    bytes: &[u8],
    opts: &ImportOptions,
    resolver: Option<Resolver<'_>>,
) -> Result<(Scene, Vec<ImportStats>, Vec<String>), GltfError> {
    let (json_bytes, glb_bin) = split_container(bytes)?;
    let doc: Value =
        serde_json::from_slice(json_bytes).map_err(|e| GltfError::Json(e.to_string()))?;
    let ctx = Ctx::new(&doc, glb_bin, resolver)?;
    ctx.run(opts, false).map(|(s, st, w, _)| (s, st, w))
}

/// Predicts how many triangles [`import`] would read, from the glTF JSON
/// alone (accessor counts of every mesh primitive, once per node that uses
/// the mesh). Buffers are not decoded, so this is cheap even for files whose
/// geometry would not fit in memory. Points and lines count as zero.
pub fn estimate_triangles(bytes: &[u8]) -> Result<u64, GltfError> {
    let (json_bytes, _) = split_container(bytes)?;
    let doc: Value =
        serde_json::from_slice(json_bytes).map_err(|e| GltfError::Json(e.to_string()))?;
    Ok(arr(&doc, "nodes")
        .iter()
        .filter_map(|n| get_usize(n, "mesh"))
        .map(|m| mesh_triangles(&doc, m))
        .fold(0u64, u64::saturating_add))
}

/// Triangles of mesh `mi`, from the accessor counts.
fn mesh_triangles(doc: &Value, mi: usize) -> u64 {
    let accessors = arr(doc, "accessors");
    let count = |a: Option<usize>| -> u64 {
        a.and_then(|a| accessors.get(a))
            .and_then(|a| a.get("count"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let Some(m) = arr(doc, "meshes").get(mi) else { return 0 };
    arr(m, "primitives")
        .iter()
        .map(|p| {
            let mode = get_usize(p, "mode").unwrap_or(4);
            let n = match get_usize(p, "indices") {
                Some(i) => count(Some(i)),
                None => count(p.get("attributes").and_then(|a| get_usize(a, "POSITION"))),
            };
            match mode {
                4 => n / 3,
                5 | 6 => n.saturating_sub(2),
                _ => 0,
            }
        })
        .fold(0u64, u64::saturating_add)
}

/// Reads the file's materials (factors, texture references, alpha mode,
/// emissive, texture-free extensions), in glTF order, so material indices
/// on imported faces (the face `material` layer) can be resolved. Texture
/// references index the file's images (see [`read_material_set`]).
pub fn read_materials(bytes: &[u8]) -> Result<Vec<Material>, GltfError> {
    let (json_bytes, _) = split_container(bytes)?;
    let doc: Value =
        serde_json::from_slice(json_bytes).map_err(|e| GltfError::Json(e.to_string()))?;
    Ok(parse_materials(&doc, &mut Vec::new()))
}

/// A file's materials with the images their textures use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaterialSet {
    /// Materials in glTF order; [`TextureRef::image`] indexes `images`.
    pub materials: Vec<Material>,
    /// The file's images in glTF order (embedded bytes kept as they are;
    /// external URIs the resolver could not read stay URIs). An image that
    /// could not be read is a placeholder with neither data nor URI, and no
    /// material refers to it.
    pub images: Vec<Image>,
    /// What was dropped (unsupported material extensions, unreadable
    /// textures).
    pub warnings: Vec<String>,
}

/// Reads materials and images. `resolver` provides external buffer and
/// image URIs (without it, external images stay URIs and images in
/// external buffers are an error).
pub fn read_material_set(
    bytes: &[u8],
    resolver: Option<Resolver<'_>>,
) -> Result<MaterialSet, GltfError> {
    let (json_bytes, glb_bin) = split_container(bytes)?;
    let doc: Value =
        serde_json::from_slice(json_bytes).map_err(|e| GltfError::Json(e.to_string()))?;
    let mut warnings = Vec::new();
    let materials = parse_materials(&doc, &mut warnings);
    let images_json = arr(&doc, "images");
    // One unreadable image (or buffer) costs only the textures that use it:
    // it becomes an unusable placeholder (no data, no URI) and the maps
    // referring to it are dropped below, with a warning.
    let mut images: Vec<Option<Image>> = Vec::with_capacity(images_json.len());
    if !images_json.is_empty() {
        match Ctx::new(&doc, glb_bin, resolver) {
            Ok(ctx) => {
                let view = |i: usize| ctx.view_bytes(i).map(<[u8]>::to_vec);
                for (i, img) in images_json.iter().enumerate() {
                    match tex::read_image(i, img, &view, resolver) {
                        Ok(im) => images.push(Some(im)),
                        Err(e) => {
                            warnings.push(format!(
                                "image {i} not read ({e}); its textures were dropped"
                            ));
                            images.push(None);
                        }
                    }
                }
            }
            Err(e) => {
                warnings.push(format!("images not read ({e}); every texture was dropped"));
                images.resize(images_json.len(), None);
            }
        }
    }
    let usable: Vec<bool> = images.iter().map(Option::is_some).collect();
    let images: Vec<Image> = images
        .into_iter()
        .enumerate()
        .map(|(i, im)| {
            im.unwrap_or_else(|| Image {
                name: format!("image{i}"),
                mime_type: String::new(),
                data: None,
                uri: None,
            })
        })
        .collect();
    // Texture references to images that do not exist or were not read are dropped.
    let mut materials = materials;
    for m in &mut materials {
        for slot in [
            &mut m.base_color_texture,
            &mut m.metallic_roughness_texture,
            &mut m.normal_texture,
            &mut m.occlusion_texture,
            &mut m.emissive_texture,
            &mut m.anisotropy_texture,
        ] {
            if slot.is_some_and(|t| !usable.get(t.image).copied().unwrap_or(false)) {
                warnings.push(format!(
                    "material '{}': a texture refers to a missing or unreadable image; dropped",
                    m.name
                ));
                *slot = None;
            }
        }
    }
    Ok(MaterialSet {
        materials,
        images,
        warnings,
    })
}

fn parse_materials(doc: &Value, warnings: &mut Vec<String>) -> Vec<Material> {
    arr(doc, "materials")
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let pbr = m.get("pbrMetallicRoughness");
            let f = |k: &str, d: f32| {
                pbr.and_then(|p| p.get(k))
                    .and_then(Value::as_f64)
                    .map_or(d, |x| x as f32)
            };
            let mut base_color = [1.0f32; 4];
            if let Some(c) = pbr
                .and_then(|p| p.get("baseColorFactor"))
                .and_then(Value::as_array)
            {
                for (k, x) in c.iter().take(4).enumerate() {
                    base_color[k] = x.as_f64().unwrap_or(1.0) as f32;
                }
            }
            let mut emissive = [0.0f32; 3];
            if let Some(c) = m.get("emissiveFactor").and_then(Value::as_array) {
                for (k, x) in c.iter().take(3).enumerate() {
                    emissive[k] = x.as_f64().unwrap_or(0.0) as f32;
                }
            }
            let name = m
                .get("name")
                .and_then(Value::as_str)
                .map_or_else(|| format!("material{i}"), str::to_string);
            let mut dropped = 0usize;
            let mut tex = |v: Option<&Value>, key: Option<&str>| {
                let r = v.and_then(|v| tex::read_info(doc, v, key));
                if v.is_some() && r.is_none() {
                    dropped += 1;
                }
                r
            };
            let base_color_texture = tex(pbr.and_then(|p| p.get("baseColorTexture")), None);
            let metallic_roughness_texture =
                tex(pbr.and_then(|p| p.get("metallicRoughnessTexture")), None);
            let normal_texture = tex(m.get("normalTexture"), Some("scale"));
            let occlusion_texture = tex(m.get("occlusionTexture"), Some("strength"));
            let emissive_texture = tex(m.get("emissiveTexture"), None);
            let mut extensions = Map::new();
            let mut emissive_strength = 1.0;
            let (mut anisotropy_texture, mut anisotropy_strength, mut anisotropy_rotation) =
                (None, 0.0f32, 0.0f32);
            if let Some(ext) = m.get("extensions").and_then(Value::as_object) {
                for (k, v) in ext {
                    if k == ANISOTROPY {
                        let num = |key: &str| {
                            v.get(key)
                                .and_then(Value::as_f64)
                                .map(|x| x as f32)
                                .filter(|x| x.is_finite())
                        };
                        anisotropy_strength = num("anisotropyStrength").unwrap_or(0.0).clamp(0.0, 1.0);
                        anisotropy_rotation = num("anisotropyRotation").unwrap_or(0.0);
                        anisotropy_texture = tex(v.get("anisotropyTexture"), None);
                    } else if k == EMISSIVE_STRENGTH {
                        emissive_strength = v
                            .get("emissiveStrength")
                            .and_then(Value::as_f64)
                            .map_or(1.0, |x| x as f32);
                    } else if tex::has_texture_ref(v) {
                        warnings.push(format!(
                            "material '{name}': extension {k} uses textures and is not kept"
                        ));
                    } else {
                        extensions.insert(k.clone(), v.clone());
                    }
                }
            }
            if dropped > 0 {
                warnings.push(format!(
                    "material '{name}': {dropped} texture map(s) dropped (bad texture index, or an image only an unsupported extension gives, e.g. EXT_texture_avif)"
                ));
            }
            Material {
                base_color,
                metallic: f("metallicFactor", 1.0),
                roughness: f("roughnessFactor", 1.0),
                base_color_texture,
                metallic_roughness_texture,
                normal_texture,
                occlusion_texture,
                emissive_texture,
                anisotropy_texture,
                anisotropy_strength,
                anisotropy_rotation,
                emissive,
                emissive_strength,
                alpha_mode: m
                    .get("alphaMode")
                    .and_then(Value::as_str)
                    .and_then(AlphaMode::parse),
                alpha_cutoff: m
                    .get("alphaCutoff")
                    .and_then(Value::as_f64)
                    .map_or(0.5, |x| x as f32),
                double_sided: m
                    .get("doubleSided")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                extensions,
                name,
            }
        })
        .collect()
}

fn split_container(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>), GltfError> {
    if bytes.len() < 4 || &bytes[..4] != b"glTF" {
        return Ok((bytes, None));
    }
    let u32_at = |o: usize| -> Result<u32, GltfError> {
        bytes
            .get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or(GltfError::Glb("truncated"))
    };
    if u32_at(4)? != 2 {
        return Err(GltfError::Glb("unsupported GLB version"));
    }
    let total = (u32_at(8)? as usize).min(bytes.len());
    let mut off = 12;
    let mut json = None;
    let mut bin = None;
    while off + 8 <= total {
        let len = u32_at(off)? as usize;
        let ty = u32_at(off + 4)?;
        let start = off + 8;
        let end = start
            .checked_add(len)
            .filter(|&e| e <= total)
            .ok_or(GltfError::Glb("chunk overruns file"))?;
        match ty {
            0x4E4F_534A if json.is_none() => json = Some(&bytes[start..end]),
            0x004E_4942 if bin.is_none() => bin = Some(&bytes[start..end]),
            _ => {}
        }
        off = end + ((4 - end % 4) % 4);
    }
    Ok((json.ok_or(GltfError::Glb("missing JSON chunk"))?, bin))
}

fn get_usize(v: &Value, key: &str) -> Option<usize> {
    v.get(key).and_then(Value::as_u64).map(|x| x as usize)
}

fn arr<'a>(doc: &'a Value, key: &str) -> &'a [Value] {
    doc.get(key)
        .and_then(Value::as_array)
        .map(|v| v.as_slice())
        .unwrap_or(&[])
}

enum BufSrc {
    Data(Vec<u8>),
    Glb,
    Fallback,
    Missing(String),
}

struct Ctx<'a> {
    doc: &'a Value,
    glb: Option<&'a [u8]>,
    buffers: Vec<BufSrc>,
    views: Vec<std::cell::OnceCell<Vec<u8>>>,
}

/// Per-vertex data accumulated over all primitives of a mesh.
#[derive(Default)]
struct Gather {
    pos: Vec<[f32; 3]>,
    normal: Option<Vec<[f32; 3]>>,
    uv: Vec<Vec<[f32; 2]>>,
    color: Option<Vec<[f32; 4]>>,
    skin: Option<Vec<[Influence; MAX_INFLUENCES]>>,
    /// Morph target `POSITION` offsets, per target per vertex.
    morph: Vec<Vec<[f32; 3]>>,
    tris: Vec<u32>,
    tri_material: Vec<i32>,
    any_material: bool,
    prims: usize,
    /// Vertices of the first primitive (the range seam pairs index).
    first_prim_vertices: usize,
    /// What was read only in part (morph targets).
    warnings: Vec<String>,
}

impl<'a> Ctx<'a> {
    fn new(
        doc: &'a Value,
        glb: Option<&'a [u8]>,
        resolver: Option<Resolver<'_>>,
    ) -> Result<Self, GltfError> {
        for e in arr(doc, "extensionsRequired") {
            let name = e.as_str().unwrap_or("");
            if name == "KHR_draco_mesh_compression" {
                return Err(GltfError::Unsupported(name.to_string()));
            }
        }
        let mut buffers = Vec::new();
        for (i, b) in arr(doc, "buffers").iter().enumerate() {
            let fallback = b
                .pointer("/extensions/EXT_meshopt_compression/fallback")
                .or_else(|| b.pointer("/extensions/KHR_meshopt_compression/fallback"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let src = match b.get("uri").and_then(Value::as_str) {
                Some(uri) if uri.starts_with("data:") => {
                    let comma = uri
                        .find(',')
                        .ok_or_else(|| GltfError::Invalid("bad data URI".into()))?;
                    if !uri[..comma].ends_with(";base64") {
                        return Err(GltfError::Unsupported("non-base64 data URI".into()));
                    }
                    BufSrc::Data(
                        base64::decode(&uri[comma + 1..])
                            .ok_or_else(|| GltfError::Invalid("bad base64".into()))?,
                    )
                }
                Some(uri) => match resolver.and_then(|r| r(uri)) {
                    Some(d) => BufSrc::Data(d),
                    None => BufSrc::Missing(uri.to_string()),
                },
                None if i == 0 && glb.is_some() && !fallback => BufSrc::Glb,
                None => BufSrc::Fallback,
            };
            buffers.push(src);
        }
        let views = (0..arr(doc, "bufferViews").len())
            .map(|_| std::cell::OnceCell::new())
            .collect();
        Ok(Ctx {
            doc,
            glb,
            buffers,
            views,
        })
    }

    fn buffer(&self, i: usize) -> Result<&[u8], GltfError> {
        match self.buffers.get(i) {
            Some(BufSrc::Data(d)) => Ok(d),
            Some(BufSrc::Glb) => Ok(self.glb.unwrap_or(&[])),
            Some(BufSrc::Fallback) => {
                invalid(format!("buffer {i} is a fallback buffer with no data"))
            }
            Some(BufSrc::Missing(u)) => Err(GltfError::MissingBuffer(u.clone())),
            None => invalid(format!("buffer {i} does not exist")),
        }
    }

    fn view(&self, i: usize) -> Result<&[u8], GltfError> {
        let cell = self
            .views
            .get(i)
            .ok_or_else(|| GltfError::Invalid(format!("bufferView {i} does not exist")))?;
        if let Some(v) = cell.get() {
            return Ok(v);
        }
        let v = &arr(self.doc, "bufferViews")[i];
        let ext = v
            .pointer("/extensions/EXT_meshopt_compression")
            .or_else(|| v.pointer("/extensions/KHR_meshopt_compression"));
        let data: Vec<u8> = if let Some(e) = ext {
            let buf = self.buffer(
                get_usize(e, "buffer")
                    .ok_or_else(|| GltfError::Invalid("meshopt: buffer".into()))?,
            )?;
            let off = get_usize(e, "byteOffset").unwrap_or(0);
            let len = get_usize(e, "byteLength")
                .ok_or_else(|| GltfError::Invalid("meshopt: byteLength".into()))?;
            let src = buf
                .get(off..off.saturating_add(len))
                .ok_or_else(|| GltfError::Invalid("meshopt: range outside buffer".into()))?;
            let stride = get_usize(e, "byteStride")
                .ok_or_else(|| GltfError::Invalid("meshopt: byteStride".into()))?;
            let count =
                get_usize(e, "count").ok_or_else(|| GltfError::Invalid("meshopt: count".into()))?;
            if count.saturating_mul(stride) > 1 << 31 {
                return invalid("meshopt: view too large");
            }
            let mode = e.get("mode").and_then(Value::as_str).unwrap_or("");
            let filter = e.get("filter").and_then(Value::as_str).unwrap_or("NONE");
            let mperr = |m: &'static str| GltfError::Invalid(m.to_string());
            match mode {
                "ATTRIBUTES" => {
                    let mut d = meshopt::decode_attributes(count, stride, src).map_err(mperr)?;
                    meshopt::apply_filter(filter, stride, &mut d).map_err(mperr)?;
                    d
                }
                "TRIANGLES" | "INDICES" => {
                    let idx = if mode == "TRIANGLES" {
                        meshopt::decode_triangles(count, src)
                    } else {
                        meshopt::decode_indices(count, src)
                    }
                    .map_err(mperr)?;
                    match stride {
                        2 => idx.iter().flat_map(|&i| (i as u16).to_le_bytes()).collect(),
                        4 => idx.iter().flat_map(|&i| i.to_le_bytes()).collect(),
                        _ => return invalid("meshopt: index stride must be 2 or 4"),
                    }
                }
                _ => return Err(GltfError::Unsupported(format!("meshopt mode {mode:?}"))),
            }
        } else {
            let buf = self.buffer(
                get_usize(v, "buffer")
                    .ok_or_else(|| GltfError::Invalid("bufferView.buffer".into()))?,
            )?;
            let off = get_usize(v, "byteOffset").unwrap_or(0);
            let len = get_usize(v, "byteLength")
                .ok_or_else(|| GltfError::Invalid("bufferView.byteLength".into()))?;
            buf.get(off..off.saturating_add(len))
                .ok_or_else(|| GltfError::Invalid(format!("bufferView {i} outside its buffer")))?
                .to_vec()
        };
        let _ = cell.set(data);
        Ok(cell.get().expect("just set"))
    }

    /// A plain bufferView's bytes without a copy (images); compressed
    /// views go through [`Ctx::view`].
    fn view_bytes(&self, i: usize) -> Result<&[u8], GltfError> {
        let v = arr(self.doc, "bufferViews")
            .get(i)
            .ok_or_else(|| GltfError::Invalid(format!("bufferView {i} does not exist")))?;
        if v.get("extensions").is_some() {
            return self.view(i);
        }
        let buf = self.buffer(
            get_usize(v, "buffer").ok_or_else(|| GltfError::Invalid("bufferView.buffer".into()))?,
        )?;
        let off = get_usize(v, "byteOffset").unwrap_or(0);
        let len = get_usize(v, "byteLength")
            .ok_or_else(|| GltfError::Invalid("bufferView.byteLength".into()))?;
        buf.get(off..off.saturating_add(len))
            .ok_or_else(|| GltfError::Invalid(format!("bufferView {i} outside its buffer")))
    }

    /// Reads an accessor as f32 components (normalised integers mapped to
    /// [0,1] / [-1,1], other integers converted as-is). Returns (values, ncomp).
    fn read_f32(&self, ai: usize) -> Result<(Vec<f32>, usize), GltfError> {
        let a = arr(self.doc, "accessors")
            .get(ai)
            .ok_or_else(|| GltfError::Invalid(format!("accessor {ai}")))?;
        let ncomp = match a.get("type").and_then(Value::as_str) {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            Some("MAT4") => 16,
            Some("MAT3") => 9,
            Some("MAT2") => 4,
            _ => return invalid(format!("accessor {ai}: bad type")),
        };
        let ct = get_usize(a, "componentType").unwrap_or(0);
        let csize = match ct {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return invalid(format!("accessor {ai}: bad componentType {ct}")),
        };
        let norm = a
            .get("normalized")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let count = get_usize(a, "count")
            .ok_or_else(|| GltfError::Invalid(format!("accessor {ai}: count")))?;
        if count.saturating_mul(ncomp) > 1 << 28 {
            return invalid(format!("accessor {ai}: too large"));
        }
        let conv = |b: &[u8]| -> f32 {
            match (ct, norm) {
                (5126, _) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                (5120, true) => (b[0] as i8 as f32 / 127.0).max(-1.0),
                (5120, false) => b[0] as i8 as f32,
                (5121, true) => b[0] as f32 / 255.0,
                (5121, false) => b[0] as f32,
                (5122, true) => (i16::from_le_bytes([b[0], b[1]]) as f32 / 32767.0).max(-1.0),
                (5122, false) => i16::from_le_bytes([b[0], b[1]]) as f32,
                (5123, true) => u16::from_le_bytes([b[0], b[1]]) as f32 / 65535.0,
                (5123, false) => u16::from_le_bytes([b[0], b[1]]) as f32,
                (5125, _) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
                _ => 0.0,
            }
        };
        let view = get_usize(a, "bufferView");
        if let Some(vi) = view {
            // The count must fit the data before anything is allocated.
            let len = self.view(vi)?.len();
            if count.saturating_mul(csize * ncomp) > len {
                return invalid(format!("accessor {ai} outside its bufferView"));
            }
        } else if count.saturating_mul(ncomp) > 1 << 24 {
            // No data behind it: only zeros (and sparse values).
            return invalid(format!("accessor {ai}: too large without a bufferView"));
        }
        let mut out = vec![0f32; count * ncomp];
        if let Some(vi) = view {
            let data = self.view(vi)?;
            let off = get_usize(a, "byteOffset").unwrap_or(0);
            let elem = csize * ncomp;
            // Matrix columns are 4-byte aligned for 1/2-byte components; only MAT4 f32 is used here.
            let stride = arr(self.doc, "bufferViews")[vi]
                .get("byteStride")
                .and_then(Value::as_u64)
                .map(|s| s as usize)
                .unwrap_or(elem);
            if count > 0 {
                let need = stride
                    .saturating_mul(count - 1)
                    .saturating_add(off)
                    .saturating_add(elem);
                if need > data.len() || stride < elem {
                    return invalid(format!("accessor {ai} outside its bufferView"));
                }
            }
            for i in 0..count {
                let base = off + i * stride;
                for k in 0..ncomp {
                    out[i * ncomp + k] = conv(&data[base + k * csize..]);
                }
            }
        }
        if let Some(sp) = a.get("sparse") {
            let n = get_usize(sp, "count").unwrap_or(0);
            let idx = sp
                .get("indices")
                .ok_or_else(|| GltfError::Invalid("sparse.indices".into()))?;
            let vals = sp
                .get("values")
                .ok_or_else(|| GltfError::Invalid("sparse.values".into()))?;
            let iv = self.view(get_usize(idx, "bufferView").unwrap_or(usize::MAX))?;
            let ioff = get_usize(idx, "byteOffset").unwrap_or(0);
            let ict = get_usize(idx, "componentType").unwrap_or(0);
            let isz = match ict {
                5121 => 1,
                5123 => 2,
                5125 => 4,
                _ => return invalid("sparse index type"),
            };
            let vv = self.view(get_usize(vals, "bufferView").unwrap_or(usize::MAX))?;
            let voff = get_usize(vals, "byteOffset").unwrap_or(0);
            if ioff.saturating_add(n.saturating_mul(isz)) > iv.len()
                || voff.saturating_add(n.saturating_mul(csize * ncomp)) > vv.len()
            {
                return invalid("sparse data outside its bufferView");
            }
            for s in 0..n {
                let b = &iv[ioff + s * isz..];
                let target = match isz {
                    1 => b[0] as usize,
                    2 => u16::from_le_bytes([b[0], b[1]]) as usize,
                    _ => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize,
                };
                if target >= count {
                    return invalid("sparse index out of range");
                }
                for k in 0..ncomp {
                    out[target * ncomp + k] = conv(&vv[voff + (s * ncomp + k) * csize..]);
                }
            }
        }
        Ok((out, ncomp))
    }

    fn read_u32(&self, ai: usize) -> Result<Vec<u32>, GltfError> {
        let (v, _) = self.read_f32(ai)?;
        Ok(v.into_iter().map(|x| x as u32).collect())
    }

    fn node_local(n: &Value) -> Mat4 {
        if let Some(m) = n.get("matrix").and_then(Value::as_array) {
            if m.len() == 16 {
                return std::array::from_fn(|i| m[i].as_f64().unwrap_or(0.0) as f32);
            }
        }
        let f = |key: &str, def: &[f32]| -> Vec<f32> {
            n.get(key)
                .and_then(Value::as_array)
                .map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect())
                .filter(|v: &Vec<f32>| v.len() == def.len())
                .unwrap_or_else(|| def.to_vec())
        };
        let t = f("translation", &[0.0; 3]);
        let r = f("rotation", &[0.0, 0.0, 0.0, 1.0]);
        let s = f("scale", &[1.0; 3]);
        mat4_from_trs(
            [t[0], t[1], t[2]],
            [r[0], r[1], r[2], r[3]],
            [s[0], s[1], s[2]],
        )
    }

    /// Reads the file; `keep_tree`: with its node tree (see
    /// [`import_nodes`]), else every mesh baked to scene space.
    #[allow(clippy::type_complexity)]
    fn run(
        &self,
        opts: &ImportOptions,
        keep_tree: bool,
    ) -> Result<(Scene, Vec<ImportStats>, Vec<String>, Option<crate::scene_graph::NodeTree>), GltfError>
    {
        let nodes = arr(self.doc, "nodes");
        let nn = nodes.len();
        let mut parent: Vec<Option<usize>> = vec![None; nn];
        for (i, n) in nodes.iter().enumerate() {
            for c in arr(n, "children") {
                let c = c.as_u64().map(|c| c as usize).filter(|&c| c < nn && c != i);
                if let Some(c) = c {
                    if parent[c].is_none() {
                        parent[c] = Some(i);
                    }
                }
            }
        }
        // World transforms (cycle-safe: depth limited by node count).
        let mut world: Vec<Option<Mat4>> = vec![None; nn];
        let mut depth: Vec<usize> = vec![0; nn];
        for i in 0..nn {
            let mut chain = vec![i];
            let mut cur = i;
            while let Some(p) = parent[cur] {
                if world[p].is_some() || chain.len() > nn {
                    break;
                }
                chain.push(p);
                cur = p;
            }
            for &k in chain.iter().rev() {
                if world[k].is_some() {
                    continue;
                }
                let local = Self::node_local(&nodes[k]);
                let (pw, pd) = match parent[k].and_then(|p| world[p].map(|w| (w, depth[p]))) {
                    Some((w, d)) => (w, d + 1),
                    None => (MAT4_IDENTITY, 0),
                };
                world[k] = Some(mat4_mul(&pw, &local));
                depth[k] = pd;
            }
        }
        let world: Vec<Mat4> = world
            .into_iter()
            .map(|w| w.unwrap_or(MAT4_IDENTITY))
            .collect();

        // Skins -> skeletons.
        let mut scene = Scene::new();
        let mut joint_maps: Vec<Vec<u16>> = Vec::new();
        let mut roles: Vec<anim::NodeRole> = vec![anim::NodeRole::None; nn];
        for (si, s) in arr(self.doc, "skins").iter().enumerate() {
            let joints: Vec<usize> = arr(s, "joints")
                .iter()
                .filter_map(|j| j.as_u64().map(|j| j as usize))
                .collect();
            if joints.iter().any(|&j| j >= nn) {
                return invalid(format!("skin {si}: joint node out of range"));
            }
            if joints.len() > u16::MAX as usize {
                return Err(GltfError::Unsupported(format!(
                    "skin {si}: too many joints"
                )));
            }
            let ibm: Option<Vec<f32>> = match get_usize(s, "inverseBindMatrices") {
                Some(a) => {
                    let (v, nc) = self.read_f32(a)?;
                    if nc != 16 || v.len() < joints.len() * 16 {
                        return invalid(format!("skin {si}: bad inverseBindMatrices"));
                    }
                    Some(v)
                }
                None => None,
            };
            // Order joints parents-first (by hierarchy depth, stable).
            let mut order: Vec<usize> = (0..joints.len()).collect();
            order.sort_by_key(|&k| depth[joints[k]]);
            let mut map = vec![0u16; joints.len()];
            for (b, &k) in order.iter().enumerate() {
                map[k] = b as u16;
                if matches!(roles[joints[k]], anim::NodeRole::None) {
                    roles[joints[k]] = anim::NodeRole::Joint {
                        skeleton: joint_maps.len(),
                        joint: b,
                    };
                }
            }
            let node_to_joint: FxHashMap<usize, usize> =
                joints.iter().enumerate().map(|(k, &n)| (n, k)).collect();
            let mut sk = Skeleton::new();
            for &k in &order {
                let node = joints[k];
                let mut p = parent[node];
                let mut guard = 0;
                let par = loop {
                    match p {
                        Some(pn) if guard <= nn => {
                            if let Some(&pk) = node_to_joint.get(&pn) {
                                break Some(map[pk]);
                            }
                            p = parent[pn];
                            guard += 1;
                        }
                        _ => break None,
                    }
                };
                let bind = match &ibm {
                    Some(v) => {
                        let m: Mat4 = std::array::from_fn(|i| v[k * 16 + i]);
                        mat4_inverse(&m).unwrap_or(world[node])
                    }
                    None => world[node],
                };
                let name = nodes[node]
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("joint{k}"));
                let role = nodes[node]
                    .get("extras")
                    .and_then(|x| x.get(ROLE_EXTRA))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                sk.bones.push(crate::skin::Bone {
                    name,
                    parent: par,
                    bind,
                    role,
                });
            }
            joint_maps.push(map);
            scene.add_skeleton(sk);
        }

        // Mesh instances.
        let meshes = arr(self.doc, "meshes");
        let mut used = vec![false; meshes.len()];
        let mut instances: Vec<(Option<usize>, usize)> = Vec::new();
        for (i, n) in nodes.iter().enumerate() {
            if let Some(m) = get_usize(n, "mesh") {
                if m >= meshes.len() {
                    return invalid(format!("node {i}: mesh {m} out of range"));
                }
                used[m] = true;
                instances.push((Some(i), m));
            }
        }
        for (m, &u) in used.iter().enumerate() {
            if !u {
                instances.push((None, m));
            }
        }
        let mut stats = Vec::new();
        let mut warnings = Vec::new();
        let mut sharing = keep_tree.then(|| self.sharing());
        let moving = nodes::moving(self.doc);
        for (node, mi) in instances {
            let skin = node.and_then(|n| get_usize(&nodes[n], "skin"));
            if skin.is_some_and(|s| s >= joint_maps.len()) {
                return invalid("node skin out of range");
            }
            let xf = match (node, skin) {
                // With a tree the node keeps its transform.
                (Some(n), None) if !keep_tree => Some(world[n]),
                _ => None,
            };
            let shared = sharing
                .as_mut()
                // A node that moves on its own needs an object to key.
                .filter(|s| node.is_some_and(|n| !moving[n]) && skin.is_none() && s.is_shared(mi));
            let own = shared.is_none();
            if let (Some(s), Some(n)) = (shared, node) {
                if let Some(o) = s.object[mi] {
                    s.node_object[n] = Some(o);
                    continue;
                }
                s.object[mi] = Some(scene.objects.len());
            }
            let name = node
                .and_then(|n| nodes[n].get("name").and_then(Value::as_str))
                .or_else(|| meshes[mi].get("name").and_then(Value::as_str))
                .map(str::to_string)
                .unwrap_or_else(|| format!("mesh{mi}"));
            let (mesh, shape_keys, mut st, mesh_warnings) = self.import_mesh(
                &meshes[mi],
                node.map(|n| &nodes[n]),
                skin.map(|s| joint_maps[s].as_slice()),
                xf,
                opts,
            )?;
            st.name = name.clone();
            stats.push(st);
            warnings.extend(mesh_warnings.into_iter().map(|w| format!("'{name}': {w}")));
            if let Some(n) = node {
                // Object transforms apply as they are only on a free node:
                // no parent, no skin, at the origin. With the tree, relative
                // to where the node rests.
                let free = skin.is_none()
                    && if keep_tree {
                        self.keyable(n, &parent, &moving)
                    } else {
                        parent[n].is_none() && world[n] == MAT4_IDENTITY
                    };
                if let Some(s) = &mut sharing {
                    s.node_object[n] = Some(scene.objects.len());
                }
                if own && matches!(roles[n], anim::NodeRole::None) {
                    roles[n] = anim::NodeRole::Object {
                        object: scene.objects.len(),
                        free,
                    };
                }
            }
            scene.objects.push(Object {
                name,
                mesh,
                skeleton: skin,
                shape_keys,
            });
        }
        if let Some(s) = &sharing {
            for (n, object) in self.moving_sets(s, &moving) {
                if matches!(roles[n], anim::NodeRole::None) {
                    roles[n] = anim::NodeRole::Object { object, free: self.keyable(n, &parent, &moving) };
                }
            }
        }
        scene.actions = self.read_actions(&scene, &roles, &mut warnings)?;
        let tree = match &sharing {
            Some(s) => Some(self.read_tree(s, &mut warnings)?),
            None => None,
        };
        Ok((scene, stats, warnings, tree))
    }

    fn import_mesh(
        &self,
        mesh: &Value,
        node: Option<&Value>,
        joint_map: Option<&[u16]>,
        xf: Option<Mat4>,
        opts: &ImportOptions,
    ) -> Result<(Mesh, Vec<crate::shape_keys::ShapeKey>, ImportStats, Vec<String>), GltfError> {
        let mut g = Gather::default();
        for (pi, p) in arr(mesh, "primitives").iter().enumerate() {
            let mode = get_usize(p, "mode").unwrap_or(4);
            if !(4..=6).contains(&mode) {
                continue; // points/lines carry no faces
            }
            let attrs = p
                .get("attributes")
                .ok_or_else(|| GltfError::Invalid("primitive.attributes".into()))?;
            let Some(pa) = get_usize(attrs, "POSITION") else {
                continue;
            };
            let (pos, nc) = self.read_f32(pa)?;
            if nc != 3 {
                return invalid("POSITION must be VEC3");
            }
            let base = g.pos.len();
            let n = pos.len() / 3;
            if g.prims == 0 {
                g.first_prim_vertices = n;
            }
            g.pos
                .extend(pos.chunks_exact(3).map(|c| [c[0], c[1], c[2]]));
            // NORMAL
            if let Some(a) = get_usize(attrs, "NORMAL") {
                let (v, nc) = self.read_f32(a)?;
                let dst = g.normal.get_or_insert_with(|| vec![[0.0; 3]; base]);
                if nc == 3 && v.len() == n * 3 {
                    dst.extend(v.chunks_exact(3).map(|c| [c[0], c[1], c[2]]));
                }
            }
            if let Some(dst) = &mut g.normal {
                dst.resize(base + n, [0.0; 3]);
            }
            // TEXCOORD_n
            for k in 0..8 {
                let Some(a) = get_usize(attrs, &format!("TEXCOORD_{k}")) else {
                    break;
                };
                let (v, nc) = self.read_f32(a)?;
                while g.uv.len() <= k {
                    g.uv.push(vec![[0.0; 2]; base]);
                }
                if nc == 2 && v.len() == n * 2 {
                    g.uv[k].extend(v.chunks_exact(2).map(|c| [c[0], c[1]]));
                }
            }
            for u in &mut g.uv {
                u.resize(base + n, [0.0; 2]);
            }
            // COLOR_0
            if let Some(a) = get_usize(attrs, "COLOR_0") {
                let (v, nc) = self.read_f32(a)?;
                let dst = g.color.get_or_insert_with(|| vec![[1.0; 4]; base]);
                if (nc == 3 || nc == 4) && v.len() == n * nc {
                    dst.extend(
                        v.chunks_exact(nc)
                            .map(|c| [c[0], c[1], c[2], if nc == 4 { c[3] } else { 1.0 }]),
                    );
                }
            }
            if let Some(dst) = &mut g.color {
                dst.resize(base + n, [1.0; 4]);
            }
            // JOINTS/WEIGHTS
            if let Some(jm) = joint_map {
                let dst = g
                    .skin
                    .get_or_insert_with(|| vec![[Influence::default(); MAX_INFLUENCES]; base]);
                dst.resize(base + n, [Influence::default(); MAX_INFLUENCES]);
                for set in 0..2 {
                    let (Some(ja), Some(wa)) = (
                        get_usize(attrs, &format!("JOINTS_{set}")),
                        get_usize(attrs, &format!("WEIGHTS_{set}")),
                    ) else {
                        continue;
                    };
                    let j = self.read_u32(ja)?;
                    let (w, wn) = self.read_f32(wa)?;
                    if j.len() != n * 4 || w.len() != n * 4 || wn != 4 {
                        return invalid("JOINTS/WEIGHTS must be VEC4 with one entry per vertex");
                    }
                    for i in 0..n {
                        for k in 0..4 {
                            let wt = w[i * 4 + k];
                            if wt.is_nan() || wt <= 0.0 || !wt.is_finite() {
                                continue;
                            }
                            let jt = j[i * 4 + k] as usize;
                            let bone = *jm.get(jt).ok_or_else(|| {
                                GltfError::Invalid(format!("joint index {jt} out of range"))
                            })?;
                            dst[base + i][set * 4 + k] = Influence { bone, weight: wt };
                        }
                    }
                }
            }
            // Morph targets (POSITION offsets).
            anim::gather_targets(self, p, pi, base, n, &mut g.morph, &mut g.warnings)?;
            // Indices -> triangle list.
            let idx: Vec<u32> = match get_usize(p, "indices") {
                Some(a) => self.read_u32(a)?,
                None => (0..n as u32).collect(),
            };
            if let Some(&bad) = idx.iter().find(|&&i| i as usize >= n) {
                return invalid(format!("index {bad} out of range ({n} vertices)"));
            }
            let mat = get_usize(p, "material").map(|m| m as i32).unwrap_or(-1);
            g.any_material |= mat >= 0;
            let before = g.tris.len();
            let b = base as u32;
            match mode {
                4 => g.tris.extend(
                    idx.chunks_exact(3)
                        .flat_map(|t| [t[0] + b, t[1] + b, t[2] + b]),
                ),
                5 => {
                    for i in 0..idx.len().saturating_sub(2) {
                        let (x, y, z) = (idx[i], idx[i + 1], idx[i + 2]);
                        if i % 2 == 0 {
                            g.tris.extend([x + b, y + b, z + b]);
                        } else {
                            g.tris.extend([y + b, x + b, z + b]);
                        }
                    }
                }
                _ => {
                    for i in 1..idx.len().saturating_sub(1) {
                        g.tris.extend([idx[0] + b, idx[i] + b, idx[i + 1] + b]);
                    }
                }
            }
            let added = (g.tris.len() - before) / 3;
            g.tri_material.extend(std::iter::repeat_n(mat, added));
            g.prims += 1;
        }

        // Bake node transform for unskinned meshes.
        if let Some(m) = xf {
            if m != MAT4_IDENTITY {
                for p in &mut g.pos {
                    *p = mat4_transform_point(&m, *p);
                }
                for d in g.morph.iter_mut().flatten() {
                    *d = mat4_transform_vector(&m, *d);
                }
                if let Some(ns) = &mut g.normal {
                    let nm = mat4_inverse(&m).map(|i| transpose(&i)).unwrap_or(m);
                    for n in ns.iter_mut() {
                        *n = normalize(mat4_transform_vector(&nm, *n));
                    }
                }
                if det3(&m) < 0.0 {
                    for t in g.tris.chunks_exact_mut(3) {
                        t.swap(1, 2);
                    }
                }
            }
        }

        // Weld.
        let nsrc = g.pos.len();
        let (uniq_of, uniq_src): (Vec<u32>, Vec<u32>) = if opts.weld {
            let mut map: FxHashMap<([u32; 3], u64), u32> = FxHashMap::default();
            let mut uniq_of = Vec::with_capacity(nsrc);
            let mut uniq_src: Vec<u32> = Vec::new();
            let morph_hash = |i: usize| -> u64 {
                use std::hash::Hasher;
                let mut h = crate::hash::FxHasher::default();
                for d in &g.morph {
                    for x in d[i] {
                        h.write_u32(x.to_bits());
                    }
                }
                h.finish()
            };
            for i in 0..nsrc {
                let pk = g.pos[i].map(|x| if x == 0.0 { 0 } else { x.to_bits() });
                let mut sk = g.skin.as_ref().map(|s| skin_hash(&s[i])).unwrap_or(0);
                if !g.morph.is_empty() {
                    sk ^= morph_hash(i).rotate_left(17);
                }
                let u = *map.entry((pk, sk)).or_insert_with(|| {
                    uniq_src.push(i as u32);
                    uniq_src.len() as u32 - 1
                });
                let first = uniq_src[u as usize] as usize;
                let same_skin = g.skin.as_ref().is_none_or(|s| s[first] == s[i])
                    && g.morph.iter().all(|d| d[first] == d[i]);
                if same_skin {
                    uniq_of.push(u);
                } else {
                    uniq_src.push(i as u32);
                    uniq_of.push(uniq_src.len() as u32 - 1);
                }
            }
            (uniq_of, uniq_src)
        } else {
            ((0..nsrc as u32).collect(), (0..nsrc as u32).collect())
        };
        let upos: Vec<[f32; 3]> = uniq_src.iter().map(|&s| g.pos[s as usize]).collect();
        let utris: Vec<u32> = g.tris.iter().map(|&i| uniq_of[i as usize]).collect();
        let (mut m, rep) =
            Mesh::from_triangles_with_report(&upos, &utris).map_err(GltfError::Build)?;

        // Corner attributes: source glTF vertex of each corner.
        let corner_src = |h: usize| -> Option<usize> {
            let c = rep.corner_origin[h];
            (c != u32::MAX).then(|| g.tris[c as usize] as usize)
        };
        let nh = m.halfedge_slots();
        if let Some(ns) = &g.normal {
            let layer: Vec<[f32; 3]> = (0..nh)
                .map(|h| corner_src(h).map(|s| ns[s]).unwrap_or([0.0; 3]))
                .collect();
            m.set_attr(AttrDomain::Corner, attr::NORMAL, AttrData::Vec3(layer))
                .expect("len");
        }
        for (k, uv) in g.uv.iter().enumerate() {
            let layer: Vec<[f32; 2]> = (0..nh)
                .map(|h| corner_src(h).map(|s| uv[s]).unwrap_or([0.0; 2]))
                .collect();
            m.set_attr(AttrDomain::Corner, &attr::uv_name(k), AttrData::Vec2(layer))
                .expect("len");
        }
        if let Some(cs) = &g.color {
            let layer: Vec<[f32; 4]> = (0..nh)
                .map(|h| corner_src(h).map(|s| cs[s]).unwrap_or([1.0; 4]))
                .collect();
            m.set_attr(AttrDomain::Corner, attr::COLOR0, AttrData::Vec4(layer))
                .expect("len");
        }
        if g.any_material || g.prims > 1 {
            let layer: Vec<i32> = rep
                .face_origin
                .iter()
                .map(|&f| g.tri_material[f as usize])
                .collect();
            m.set_attr(AttrDomain::Face, attr::MATERIAL, AttrData::I32(layer))
                .expect("len");
        }
        // Marked seams (see `SEAMS_EXTRA`) and sharp edges (`SHARP_EXTRA`):
        // glTF vertex pairs of the first primitive's vertex range, matched
        // to mesh edges through the weld.
        for (key, seam) in [(SEAMS_EXTRA, true), (SHARP_EXTRA, false)] {
            let seam_idx: Vec<u32> = mesh
                .get("extras")
                .and_then(|x| x.get(key))
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_u64())
                        .map(|v| v.min(u32::MAX as u64) as u32)
                        .collect()
                })
                .unwrap_or_default();
            if !seam_idx.is_empty() {
                let n0 = g.first_prim_vertices;
                let pairs: FxHashSet<(u32, u32)> = seam_idx
                    .chunks_exact(2)
                    .filter(|p| (p[0] as usize) < n0 && (p[1] as usize) < n0 && p[0] != p[1])
                    .map(|p| {
                        let (a, b) = (uniq_of[p[0] as usize], uniq_of[p[1] as usize]);
                        (a.min(b), a.max(b))
                    })
                    .collect();
                let edges: Vec<crate::handles::EdgeId> = m
                    .edges()
                    .filter(|&e| {
                        let (a, b) = m.edge_vertices(e);
                        let (a, b) = (rep.vertex_origin[a.index()], rep.vertex_origin[b.index()]);
                        pairs.contains(&(a.min(b), a.max(b)))
                    })
                    .collect();
                for e in edges {
                    if seam {
                        m.set_seam(e, true);
                    } else {
                        m.set_sharp(e, true);
                    }
                }
            }
        }
        if mesh
            .get("extras")
            .and_then(|x| x.get(SHADING_EXTRA))
            .is_some_and(|v| v.as_u64() == Some(1))
        {
            // The state as written: no edges frozen (`ensure_shading`).
            crate::ops::add_shading_layer(&mut m);
            let flat = mesh.get("extras").and_then(|x| x.get(FLAT_EXTRA));
            let all = flat.and_then(Value::as_str) == Some("all");
            let tris: FxHashSet<u32> = flat
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_u64())
                        .map(|v| v.min(u32::MAX as u64) as u32)
                        .collect()
                })
                .unwrap_or_default();
            if all || !tris.is_empty() {
                let l: Vec<i32> = rep
                    .face_origin
                    .iter()
                    .map(|f| (all || tris.contains(f)) as i32)
                    .collect();
                m.set_attr(AttrDomain::Face, attr::SHARP_FACE, AttrData::I32(l))
                    .expect("len");
            }
        }
        if let Some(sk) = &g.skin {
            let mut w = SkinWeights::new(0);
            for &o in &rep.vertex_origin {
                let src = uniq_src[o as usize] as usize;
                w.push(&sk[src])
                    .map_err(|e| GltfError::Invalid(format!("skin weights: {e}")))?;
            }
            m.set_skin_weights(w).expect("len");
        }
        let shape_keys = anim::import_shape_keys(mesh, node, g.morph.len());
        if !shape_keys.is_empty() {
            let mut offs: Vec<Vec<[f32; 3]>> = g
                .morph
                .iter()
                .map(|d| {
                    rep.vertex_origin
                        .iter()
                        .map(|&o| d[uniq_src[o as usize] as usize])
                        .collect()
                })
                .collect();
            anim::resolve_relative(&shape_keys, &mut offs);
            anim::set_shape_layers(&mut m, &shape_keys, offs);
        }
        let st = ImportStats {
            name: String::new(),
            source_vertices: nsrc,
            source_triangles: g.tris.len() / 3,
            welded_vertices: nsrc - upos.len(),
            dropped_faces: rep.dropped_faces.len(),
            split_vertices: rep.split_vertices,
            nonmanifold_edges: rep.nonmanifold_edges,
        };
        Ok((m, shape_keys, st, g.warnings))
    }
}

fn skin_hash(s: &[Influence; MAX_INFLUENCES]) -> u64 {
    use std::hash::Hasher;
    let mut h = crate::hash::FxHasher::default();
    for i in s {
        h.write_u16(i.bone);
        h.write_u32(i.weight.to_bits());
    }
    h.finish()
}

fn transpose(m: &Mat4) -> Mat4 {
    std::array::from_fn(|i| m[(i % 4) * 4 + i / 4])
}

fn det3(m: &Mat4) -> f32 {
    m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2])
        + m[8] * (m[1] * m[6] - m[5] * m[2])
}

// =====================================================================
// Raw primitives (vertex order kept)
// =====================================================================

#[cfg(feature = "face")]
/// One morph target channel of a [`RawPrimitive`]: sparse per-vertex deltas.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawTargetChannel {
    /// Attribute name (`POSITION`, `NORMAL`, `TANGENT`).
    pub name: String,
    /// Deltas (vertex indices sorted).
    pub deltas: crate::face::SparseDeltas,
}

#[cfg(feature = "face")]
/// A mesh primitive's vertex data in **file order**: every attribute decoded
/// to floats (normalized integers scaled), the triangle indices, and the
/// morph targets as sparse deltas. For edits that must keep vertex ids
/// (appending vertices, retargeting morphs) and write the file back with
/// [`write_primitive`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawPrimitive {
    /// `(name, components, values)` per attribute, in name order.
    pub attributes: Vec<(String, usize, Vec<f32>)>,
    /// Triangle indices.
    pub indices: Vec<u32>,
    /// Morph targets in file order, each a list of channels.
    pub targets: Vec<Vec<RawTargetChannel>>,
}

#[cfg(feature = "face")]
impl RawPrimitive {
    /// Number of vertices.
    pub fn vertex_count(&self) -> usize {
        self.attribute("POSITION").map_or(0, |a| a.len() / 3)
    }
    /// Values of an attribute.
    pub fn attribute(&self, name: &str) -> Option<&[f32]> {
        self.attributes
            .iter()
            .find(|a| a.0 == name)
            .map(|a| a.2.as_slice())
    }
}

#[cfg(feature = "face")]
/// Reads mesh `mesh`, primitive `prim` of a `.glb`/`.gltf` (embedded
/// buffers), keeping vertex order. Triangles only.
pub fn read_primitive(bytes: &[u8], mesh: usize, prim: usize) -> Result<RawPrimitive, GltfError> {
    let (json_bytes, glb_bin) = split_container(bytes)?;
    let doc: Value =
        serde_json::from_slice(json_bytes).map_err(|e| GltfError::Json(e.to_string()))?;
    let ctx = Ctx::new(&doc, glb_bin, None)?;
    let p = arr(&doc, "meshes")
        .get(mesh)
        .and_then(|m| m.get("primitives"))
        .and_then(|ps| ps.get(prim))
        .ok_or_else(|| GltfError::Invalid(format!("mesh {mesh} primitive {prim}")))?;
    if p.get("mode").and_then(Value::as_u64).unwrap_or(4) != 4 {
        return Err(GltfError::Unsupported("non-triangle primitive".into()));
    }
    let attrs = p
        .get("attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| GltfError::Invalid("primitive.attributes".into()))?;
    let mut attributes = Vec::new();
    for (name, ai) in attrs {
        let ai = ai
            .as_u64()
            .ok_or_else(|| GltfError::Invalid("attribute accessor".into()))?;
        let (v, nc) = ctx.read_f32(ai as usize)?;
        attributes.push((name.clone(), nc, v));
    }
    attributes.sort_by(|a, b| a.0.cmp(&b.0));
    let nv = attributes
        .iter()
        .find(|a| a.0 == "POSITION")
        .map_or(0, |a| a.2.len() / 3);
    let indices = match get_usize(p, "indices") {
        Some(ai) => ctx.read_u32(ai)?,
        None => (0..nv as u32).collect(),
    };
    let mut targets = Vec::new();
    for t in p
        .get("targets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let mut chans = Vec::new();
        for (name, ai) in t.as_object().into_iter().flatten() {
            let (v, nc) = ctx.read_f32(ai.as_u64().unwrap_or(u64::MAX) as usize)?;
            if nc != 3 {
                return Err(GltfError::Unsupported(format!(
                    "morph channel {name} with {nc} components"
                )));
            }
            let dense: Vec<[f32; 3]> = v.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
            chans.push(RawTargetChannel {
                name: name.clone(),
                deltas: crate::face::SparseDeltas::from_dense(&dense),
            });
        }
        chans.sort_by(|a, b| a.name.cmp(&b.name));
        targets.push(chans);
    }
    Ok(RawPrimitive {
        attributes,
        indices,
        targets,
    })
}

#[cfg(feature = "face")]
/// Writes `new` in place of mesh `mesh`, primitive `prim` of a `.glb` and
/// returns the new file. Everything else (nodes, skins, materials, images,
/// animations, extras, other primitives) is kept byte for byte in the BIN
/// chunk; the new data is appended to it as plain (uncompressed) float
/// accessors, `JOINTS_*` keep their integer type, morph targets are written
/// as sparse accessors. The old accessors stay in the file, unused.
pub fn write_primitive(
    bytes: &[u8],
    mesh: usize,
    prim: usize,
    new: &RawPrimitive,
) -> Result<Vec<u8>, GltfError> {
    let (json_bytes, glb_bin) = split_container(bytes)?;
    let glb_bin = glb_bin.ok_or(GltfError::Glb("not a .glb with a BIN chunk"))?;
    let mut doc: Value =
        serde_json::from_slice(json_bytes).map_err(|e| GltfError::Json(e.to_string()))?;
    if arr(&doc, "buffers")
        .first()
        .and_then(|b| b.get("uri"))
        .is_some()
    {
        return Err(GltfError::Unsupported(
            "buffer 0 is not the GLB BIN chunk".into(),
        ));
    }
    let old_prim = doc
        .pointer(&format!("/meshes/{mesh}/primitives/{prim}"))
        .cloned()
        .ok_or_else(|| GltfError::Invalid(format!("mesh {mesh} primitive {prim}")))?;
    let nv = new.vertex_count();
    let mut bin = glb_bin.to_vec();
    let mut views: Vec<Value> = Vec::new();
    let mut accs: Vec<Value> = Vec::new();
    let nviews0 = arr(&doc, "bufferViews").len();
    let naccs0 = arr(&doc, "accessors").len();
    let push_view =
        |bin: &mut Vec<u8>, data: &[u8], target: Option<u32>, views: &mut Vec<Value>| -> usize {
            while bin.len() % 4 != 0 {
                bin.push(0);
            }
            let mut v = json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len()});
            if let Some(t) = target {
                v["target"] = json!(t);
            }
            bin.extend_from_slice(data);
            views.push(v);
            nviews0 + views.len() - 1
        };
    let ty = |nc: usize| match nc {
        1 => "SCALAR",
        2 => "VEC2",
        3 => "VEC3",
        _ => "VEC4",
    };
    let mut attr_map = Map::new();
    for (name, nc, vals) in &new.attributes {
        if vals.len() != nv * nc {
            return Err(GltfError::Invalid(format!(
                "attribute {name}: {} values for {nv} vertices",
                vals.len()
            )));
        }
        let old_ct = old_prim
            .pointer(&format!("/attributes/{name}"))
            .and_then(Value::as_u64)
            .and_then(|ai| doc.pointer(&format!("/accessors/{ai}/componentType")))
            .and_then(Value::as_u64)
            .unwrap_or(5126);
        let mut acc = json!({"count": nv, "type": ty(*nc)});
        let data: Vec<u8> = if name.starts_with("JOINTS_") {
            let ct = if old_ct == 5121 && vals.iter().all(|&x| x <= 255.0) {
                5121
            } else {
                5123
            };
            acc["componentType"] = json!(ct);
            if ct == 5121 {
                vals.iter().map(|&x| x as u8).collect()
            } else {
                vals.iter()
                    .flat_map(|&x| (x as u16).to_le_bytes())
                    .collect()
            }
        } else {
            acc["componentType"] = json!(5126);
            vals.iter().flat_map(|x| x.to_le_bytes()).collect()
        };
        if name == "POSITION" {
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for c in vals.chunks_exact(3) {
                for d in 0..3 {
                    lo[d] = lo[d].min(c[d]);
                    hi[d] = hi[d].max(c[d]);
                }
            }
            acc["min"] = json!(lo);
            acc["max"] = json!(hi);
        }
        acc["bufferView"] = json!(push_view(&mut bin, &data, Some(34962), &mut views));
        accs.push(acc);
        attr_map.insert(name.clone(), json!(naccs0 + accs.len() - 1));
    }
    let idx_data: Vec<u8> = new.indices.iter().flat_map(|x| x.to_le_bytes()).collect();
    if new.indices.iter().any(|&i| i as usize >= nv) {
        return Err(GltfError::Invalid("index out of range".into()));
    }
    let bv = push_view(&mut bin, &idx_data, Some(34963), &mut views);
    accs.push(json!({"bufferView": bv, "componentType": 5125, "count": new.indices.len(), "type": "SCALAR"}));
    let idx_acc = naccs0 + accs.len() - 1;
    let mut targets = Vec::new();
    for t in &new.targets {
        let mut tm = Map::new();
        for ch in t {
            let d = &ch.deltas;
            let mut acc = json!({"componentType": 5126, "count": nv, "type": "VEC3"});
            // Vertices the sparse list leaves out keep a zero delta, so the
            // bounds include 0 only when some vertex is left out.
            let (mut lo, mut hi) = if d.indices.len() < nv || d.values.is_empty() {
                ([0f32; 3], [0f32; 3])
            } else {
                ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3])
            };
            for v in &d.values {
                for k in 0..3 {
                    lo[k] = lo[k].min(v[k]);
                    hi[k] = hi[k].max(v[k]);
                }
            }
            if ch.name == "POSITION" {
                acc["min"] = json!(lo);
                acc["max"] = json!(hi);
            }
            if !d.indices.is_empty() {
                if d.indices.iter().any(|&i| i as usize >= nv) {
                    return Err(GltfError::Invalid("morph index out of range".into()));
                }
                let iv: Vec<u8> = d.indices.iter().flat_map(|x| x.to_le_bytes()).collect();
                let vv: Vec<u8> = d
                    .values
                    .iter()
                    .flatten()
                    .flat_map(|x| x.to_le_bytes())
                    .collect();
                let ib = push_view(&mut bin, &iv, None, &mut views);
                let vb = push_view(&mut bin, &vv, None, &mut views);
                acc["sparse"] = json!({
                    "count": d.indices.len(),
                    "indices": {"bufferView": ib, "componentType": 5125},
                    "values": {"bufferView": vb},
                });
            }
            accs.push(acc);
            tm.insert(ch.name.clone(), json!(naccs0 + accs.len() - 1));
        }
        targets.push(Value::Object(tm));
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    {
        let root = doc
            .as_object_mut()
            .ok_or_else(|| GltfError::Invalid("root".into()))?;
        root.entry("bufferViews")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .unwrap()
            .extend(views);
        root.entry("accessors")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .unwrap()
            .extend(accs);
    }
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let p = doc
        .pointer_mut(&format!("/meshes/{mesh}/primitives/{prim}"))
        .expect("checked above");
    p["attributes"] = Value::Object(attr_map);
    p["indices"] = json!(idx_acc);
    if new.targets.is_empty() {
        if let Some(o) = p.as_object_mut() {
            o.remove("targets");
        }
    } else {
        p["targets"] = Value::Array(targets);
    }
    if let Some(o) = p.as_object_mut() {
        // The primitive is no longer Draco/meshopt-compressed data.
        if let Some(e) = o.get_mut("extensions").and_then(Value::as_object_mut) {
            e.remove("KHR_draco_mesh_compression");
        }
    }
    let mut js = serde_json::to_vec(&doc).map_err(|e| GltfError::Json(e.to_string()))?;
    while js.len() % 4 != 0 {
        js.push(b' ');
    }
    let total = 12 + 8 + js.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(js.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&js);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    out.extend_from_slice(&bin);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::mat4_from_trs;
    use crate::{AttrKind, Mesh};

    #[test]
    fn tangent_gram_schmidt() {
        let t = orthogonal_tangent([1.0, 0.0, 0.5, -0.3], [0.0, 0.0, 1.0]).unwrap();
        assert_eq!(t, [1.0, 0.0, 0.0, -1.0]);
        // Already orthogonal: written as stored (bit for bit).
        let u = [0.6, 0.8, 0.0, 1.0];
        assert_eq!(orthogonal_tangent(u, [0.0, 0.0, 1.0]), Some(u));
        assert_eq!(orthogonal_tangent([0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 1.0]), None);
        assert_eq!(orthogonal_tangent([f32::NAN, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0]), None);
        for n in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [0.6, 0.8, 0.0]] {
            let t = any_perpendicular(n);
            let d = t[0] * n[0] + t[1] * n[1] + t[2] * n[2];
            let l = t[0] * t[0] + t[1] * t[1] + t[2] * t[2];
            assert!(d.abs() < 1e-6 && (l - 1.0).abs() < 1e-5, "{n:?} {t:?}");
        }
    }

    #[test]
    fn parallel_tangents_fall_back_per_corner() {
        use crate::attr::{AttrDomain, NORMAL, TANGENT, UV0};
        let mut m = Mesh::cylinder(0.2, 2.0, 8, true);
        let hs = m.halfedge_slots();
        let mut n = vec![[0.0f32, 0.0, 1.0]; hs];
        for f in m.faces() {
            let fn_ = m.face_normal(f);
            for h in m.face_halfedges(f) {
                n[h.index()] = fn_;
            }
        }
        m.add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2);
        if let AttrData::Vec3(v) = m.add_attr(AttrDomain::Corner, NORMAL, AttrKind::Vec3) {
            v.copy_from_slice(&n);
        }
        // Every tangent along its own normal: each corner falls back, the
        // layer is still written.
        if let AttrData::Vec4(t) = m.add_attr(AttrDomain::Corner, TANGENT, AttrKind::Vec4) {
            for (t, n) in t.iter_mut().zip(&n) {
                *t = [n[0], n[1], n[2], 1.0];
            }
        }
        assert_eq!(n.len(), hs);
        let (glb, st) = export_glb_with_stats(&Scene::from_mesh("c", m), &ExportOptions::default()).unwrap();
        assert!(st.fallback_tangents > 0, "{st:?}");
        let jlen = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let doc: serde_json::Value = serde_json::from_slice(&glb[20..20 + jlen]).unwrap();
        assert!(doc["meshes"][0]["primitives"][0]["attributes"]["TANGENT"].is_u64());
    }

    fn skinned_scene() -> Scene {
        let mut mesh = Mesh::cylinder(0.2, 2.0, 8, true);
        let mut sk = Skeleton::with_root("Root");
        let hips = sk
            .add_bone(
                "mixamorig:Hips",
                Some(0),
                mat4_from_trs([0.0, -1.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]),
            )
            .unwrap();
        sk.add_bone(
            "mixamorig:Spine",
            Some(hips),
            mat4_from_trs([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]),
        )
        .unwrap();
        let mut w = SkinWeights::new(mesh.vertex_slots());
        for v in mesh.vertices() {
            let t = (mesh.position(v)[1] + 1.0) / 2.0;
            w.set(
                v.index(),
                &[
                    Influence {
                        bone: 1,
                        weight: 1.0 - t,
                    },
                    Influence { bone: 2, weight: t },
                ],
            )
            .unwrap();
        }
        mesh.set_skin_weights(w).unwrap();
        let mut s = Scene::new();
        let si = s.add_skeleton(sk);
        s.add_object("body", mesh, Some(si));
        s.add_object("box", Mesh::cube(0.5), None);
        s
    }

    #[test]
    fn glb_roundtrip_skinned() {
        let s = skinned_scene();
        s.validate().unwrap();
        let glb = export_glb(&s).unwrap();
        let back = import(&glb).unwrap();
        back.validate().unwrap();
        assert_eq!(back.objects.len(), 2);
        assert_eq!(back.skeletons.len(), 1);
        let sk = &back.skeletons[0];
        assert_eq!(sk.len(), 3);
        assert_eq!(sk.bones[1].name, "mixamorig:Hips");
        for (a, b) in sk.bones.iter().zip(&s.skeletons[0].bones) {
            assert_eq!(a.parent, b.parent);
            for k in 0..16 {
                assert!((a.bind[k] - b.bind[k]).abs() < 1e-5);
            }
        }
        let (a, b) = (&s.objects[0].mesh, &back.objects[0].mesh);
        assert_eq!(a.num_vertices(), b.num_vertices());
        assert_eq!(b.num_faces(), 8 * 2 + 2 * 6, "quads and caps triangulated");
        assert_eq!(b.euler_characteristic(), 2);
        let (ja, wa) = a.skin_weights().unwrap().to_fixed4();
        let (jb, wb) = b.skin_weights().unwrap().to_fixed4();
        for v in 0..a.num_vertices() {
            assert_eq!(a.positions()[v], b.positions()[v]);
            assert_eq!(ja[v], jb[v]);
            for k in 0..4 {
                assert!((wa[v][k] - wb[v][k]).abs() < 1e-6);
            }
        }
        assert!(b.attr(AttrDomain::Corner, attr::UV0).is_some());
        assert!(b.attr(AttrDomain::Corner, attr::NORMAL).is_some());
    }

    #[test]
    fn embedded_gltf_roundtrip() {
        let s = Scene::from_mesh("sphere", Mesh::uv_sphere(1.0, 12, 6));
        let text = export_gltf_embedded(&s).unwrap();
        assert!(text.contains("data:application/octet-stream;base64,"));
        let back = import(text.as_bytes()).unwrap();
        let m = &back.objects[0].mesh;
        m.validate().unwrap();
        assert_eq!(m.num_vertices(), s.objects[0].mesh.num_vertices());
        assert_eq!(m.euler_characteristic(), 2);
    }

    #[test]
    fn material_groups_and_eight_influences() {
        let mut m = Mesh::cube(1.0);
        let mat = m
            .add_attr(AttrDomain::Face, attr::MATERIAL, AttrKind::I32)
            .as_i32_mut()
            .unwrap();
        mat.copy_from_slice(&[0, 0, 1, 1, 2, 2]);
        let mut sk = Skeleton::with_root("Root");
        for i in 0..8 {
            sk.add_bone(&format!("b{i}"), Some(0), MAT4_IDENTITY)
                .unwrap();
        }
        let mut w = SkinWeights::new(m.vertex_slots());
        let infl: Vec<Influence> = (1..=8)
            .map(|b| Influence {
                bone: b,
                weight: b as f32,
            })
            .collect();
        for v in 0..m.vertex_slots() {
            w.set(v, &infl).unwrap();
        }
        m.set_skin_weights(w).unwrap();
        let mut s = Scene::new();
        let si = s.add_skeleton(sk);
        s.add_object("c", m, Some(si));
        let glb = export_glb_with(
            &s,
            &ExportOptions {
                max_influences: 8,
                ..Default::default()
            },
        )
        .unwrap();
        let back = import(&glb).unwrap();
        let bm = &back.objects[0].mesh;
        let mats = bm
            .attr(AttrDomain::Face, attr::MATERIAL)
            .unwrap()
            .as_i32()
            .unwrap();
        assert_eq!(mats.iter().filter(|&&x| x == 2).count(), 4);
        assert_eq!(bm.skin_weights().unwrap().max_influences(), 8);
    }

    #[test]
    fn normals_modes_materials_and_estimates() {
        let mut cube = Mesh::cube(1.0);
        cube.remove_attr(AttrDomain::Corner, attr::UV0);
        cube.add_attr(AttrDomain::Face, attr::MATERIAL, crate::attr::AttrKind::I32)
            .as_i32_mut()
            .unwrap()
            .copy_from_slice(&[0, 0, 0, 1, 0, 0]);
        let s = Scene::from_mesh("crate", cube);
        let run = |normals| {
            export_glb_with_stats(
                &s,
                &ExportOptions {
                    normals,
                    materials: vec![
                        Material {
                            name: "wood".into(),
                            base_color: [0.5, 0.3, 0.1, 1.0],
                            metallic: 0.0,
                            roughness: 0.8,
                            ..Default::default()
                        },
                        Material {
                            name: "glass".into(),
                            base_color: [0.8, 0.9, 1.0, 0.4],
                            metallic: 0.0,
                            roughness: 0.1,
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
            )
            .unwrap()
        };
        assert_eq!(run(ExportNormals::Flat).1.vertices, 24);
        assert_eq!(run(ExportNormals::Auto(30.0)).1.vertices, 24);
        assert_eq!(run(ExportNormals::Auto(100.0)).1.vertices, 8);
        let (glb, st) = run(ExportNormals::Smooth);
        assert_eq!((st.vertices, st.triangles), (8, 12));
        assert_eq!(estimate_triangles(&glb).unwrap(), 12);
        let mats = read_materials(&glb).unwrap();
        assert_eq!(mats.len(), 2);
        assert_eq!(mats[0].name, "wood");
        assert_eq!(mats[1].base_color, [0.8, 0.9, 1.0, 0.4]);
        assert_eq!(mats[0].roughness, 0.8);
        let (json, _) = split_container(&glb).unwrap();
        let doc: Value = serde_json::from_slice(json).unwrap();
        assert_eq!(doc["materials"][1]["alphaMode"], "BLEND");
        // Flat normals really are face normals.
        let back = import(&run(ExportNormals::Flat).0).unwrap();
        let m = &back.objects[0].mesh;
        let n = m
            .attr(AttrDomain::Corner, attr::NORMAL)
            .unwrap()
            .as_vec3()
            .unwrap();
        for f in m.faces() {
            for h in m.face_halfedges(f) {
                let d = crate::math::dot(n[h.index()], m.face_normal(f));
                assert!((d - 1.0).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn rejects_garbage() {
        assert!(import(b"glTF\x02\0\0\0").is_err());
        assert!(import(b"{").is_err());
        assert!(import(br#"{"asset":{"version":"2.0"},"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}"#).is_err());
        let ok = import(br#"{"asset":{"version":"2.0"}}"#).unwrap();
        assert!(ok.objects.is_empty());
    }
}
