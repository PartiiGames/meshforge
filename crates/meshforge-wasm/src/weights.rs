//! Skin weights for JavaScript (`weights` feature): glb bytes in, a skinned
//! glb plus a JSON report out. The same steps as `meshforge weights` and
//! `meshforge transfer` in the CLI, without the filesystem.
//!
//! Errors use the command API's shape: the report is
//! `{"ok":false,"error":{"code":..,"message":..,"hint":..}}` and `glb()` is empty.

use meshforge::io::gltf;
use meshforge::weights::{
    auto_weights_with, transfer_weights_prepared, AutoWeightsOptions, Influences4, SkinnedMeshRef,
    TransferOptions, TransferSource, TriMeshRef, WeightsReport,
};
use meshforge::{Point3, Scene, SkinWeights};
use serde_json::{json, Map, Value};
use wasm_bindgen::prelude::*;

/// The result of a weights call: a JSON report and, on success, glb bytes.
#[wasm_bindgen]
pub struct WeightsResult {
    ok: bool,
    report: String,
    glb: Vec<u8>,
}

#[wasm_bindgen]
impl WeightsResult {
    /// Whether the call succeeded.
    pub fn ok(&self) -> bool {
        self.ok
    }
    /// The JSON report (`{"ok":true,...}` or `{"ok":false,"error":{...}}`).
    pub fn report_json(&self) -> String {
        self.report.clone()
    }
    /// `Uint8Array` with the skinned glb (empty on error). Moves the bytes
    /// out: a second call returns an empty array.
    pub fn glb(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.glb)
    }
}

struct Fail {
    code: &'static str,
    message: String,
    hint: String,
}

fn fail(code: &'static str, message: impl Into<String>, hint: impl Into<String>) -> Fail {
    Fail {
        code,
        message: message.into(),
        hint: hint.into(),
    }
}

fn finish(r: Result<(Value, Vec<u8>), Fail>) -> WeightsResult {
    match r {
        Ok((mut v, glb)) => {
            v["ok"] = json!(true);
            v["glb_bytes"] = json!(glb.len());
            WeightsResult {
                ok: true,
                report: v.to_string(),
                glb,
            }
        }
        Err(f) => WeightsResult {
            ok: false,
            report: json!({"ok": false, "error": {"code": f.code, "message": f.message, "hint": f.hint}})
                .to_string(),
            glb: Vec::new(),
        },
    }
}

/// Parses an options object, rejecting unknown keys. `""` means `{}`.
fn options(json: &str, known: &[&str]) -> Result<Map<String, Value>, Fail> {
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

fn import(bytes: &[u8], what: &str) -> Result<Scene, Fail> {
    gltf::import(bytes).map_err(|e| {
        fail(
            "import",
            format!("cannot import the {what}: {e}"),
            "pass the bytes of a binary glTF 2.0 file (.glb)",
        )
    })
}

fn lower_debug<T: std::fmt::Debug>(t: T) -> String {
    let mut out = String::new();
    for (i, c) in format!("{t:?}").chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn report_json(r: &WeightsReport) -> Value {
    json!({
        "shells": r.shells.iter().map(|s| json!({
            "role": lower_debug(s.role), "method": lower_debug(s.method),
            "vertices": s.vertices, "triangles": s.triangles,
        })).collect::<Vec<_>>(),
        "unattached_vertices": r.unattached_vertices,
        "fallback_used": r.fallback_used,
        "negative_clamped": r.negative_clamped,
        "warnings": r.warnings,
    })
}

/// Concatenated triangle soup of objects `idx`, with per-object vertex offsets.
fn merged(scene: &Scene, idx: &[usize]) -> (Vec<Point3>, Vec<u32>, Vec<usize>) {
    let (mut pos, mut tri, mut offs) = (Vec::new(), Vec::new(), Vec::new());
    for &i in idx {
        let m = &scene.objects[i].mesh;
        let off = pos.len() as u32;
        offs.push(pos.len());
        pos.extend_from_slice(m.positions());
        for t in m.to_triangles() {
            tri.extend(t.iter().map(|&v| v + off));
        }
    }
    offs.push(pos.len());
    (pos, tri, offs)
}

fn to_skin(w: &[Influences4]) -> SkinWeights {
    let (j, wt): (Vec<[u16; 4]>, Vec<[f32; 4]>) = w.iter().copied().unzip();
    SkinWeights::from_fixed(&j, &wt).unwrap_or_default()
}

fn export(scene: &Scene) -> Result<Vec<u8>, Fail> {
    gltf::export_glb(scene).map_err(|e| {
        fail(
            "export",
            format!("cannot encode the glb: {e}"),
            "this is a meshforge bug; please report it",
        )
    })
}

/// Automatic skin weights (heat diffusion) for every mesh in `body`.
///
/// The skeleton comes from `skeleton_glb` (a glb with a skinned mesh bound to
/// the armature) or, when that is empty, from `body` itself. `options_json`:
/// `{"skin": 0}` picks which glTF skin is the skeleton (default 0).
/// Returns the meshes of `body` skinned to that skeleton, as a glb.
#[wasm_bindgen]
pub fn auto_weights_glb(body: &[u8], skeleton_glb: &[u8], options_json: &str) -> WeightsResult {
    finish(auto_weights_impl(body, skeleton_glb, options_json))
}

fn auto_weights_impl(
    body: &[u8],
    skeleton_glb: &[u8],
    options_json: &str,
) -> Result<(Value, Vec<u8>), Fail> {
    let opts = options(options_json, &["skin"])?;
    let skin = match opts.get("skin") {
        None => 0,
        Some(v) => v.as_u64().ok_or_else(|| {
            fail(
                "invalid_argument",
                "skin must be a non-negative integer",
                "e.g. {\"skin\":0}",
            )
        })? as usize,
    };
    let scene = import(body, "body")?;
    if scene.objects.is_empty() {
        return Err(fail(
            "empty",
            "the body glb has no meshes",
            "pass the mesh to weight as body",
        ));
    }
    let sscene = if skeleton_glb.is_empty() {
        None
    } else {
        Some(import(skeleton_glb, "skeleton glb")?)
    };
    let skels = &sscene.as_ref().unwrap_or(&scene).skeletons;
    let Some(skel) = skels.get(skin).cloned() else {
        return Err(if skels.is_empty() {
            fail(
                "no_skeleton",
                "no skeleton (no glTF skin) in the skeleton source",
                "pass skeleton_glb: a glb with a skinned mesh bound to the armature",
            )
        } else {
            fail(
                "invalid_argument",
                format!(
                    "skin {skin}: the skeleton source has {} skin(s)",
                    skels.len()
                ),
                format!("use skin 0..{}", skels.len() - 1),
            )
        });
    };
    let idx: Vec<usize> = (0..scene.objects.len()).collect();
    let (pos, tri, offs) = merged(&scene, &idx);
    let o = auto_weights_with(
        &TriMeshRef::new(&pos, &tri),
        &skel,
        &AutoWeightsOptions::default(),
    )
    .map_err(|e| {
        fail(
            "weights_failed",
            format!("auto_weights failed: {e}"),
            "the skeleton needs at least one deforming joint inside the mesh",
        )
    })?;
    let mut out = Scene::new();
    let k = out.add_skeleton(skel.clone());
    for (n, ob) in scene.objects.iter().enumerate() {
        let mut mesh = ob.mesh.clone();
        let _ = mesh.set_skin_weights(to_skin(&o.weights[offs[n]..offs[n + 1]]));
        out.add_object(&ob.name, mesh, Some(k));
    }
    let glb = export(&out)?;
    Ok((
        json!({
            "joints": skel.len(),
            "objects": scene.objects.iter().map(|o| o.name.clone()).collect::<Vec<_>>(),
            "vertices": pos.len(), "triangles": tri.len() / 3,
            "report": report_json(&o.report),
        }),
        glb,
    ))
}

/// Transfers skin weights from the skinned meshes in `source` (e.g. a body)
/// to every mesh in `target` (e.g. a garment). `options_json`:
/// `{"exclude_joints": ["hair", ...]}` keeps joints whose name starts with a
/// prefix out of the result. Returns the target meshes skinned to the source
/// skeleton, as a glb.
#[wasm_bindgen]
pub fn transfer_weights_glb(source: &[u8], target: &[u8], options_json: &str) -> WeightsResult {
    finish(transfer_impl(source, target, options_json))
}

fn transfer_impl(
    source: &[u8],
    target: &[u8],
    options_json: &str,
) -> Result<(Value, Vec<u8>), Fail> {
    let o = options(options_json, &["exclude_joints"])?;
    let prefixes: Vec<String> = match o.get("exclude_joints") {
        None => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect::<Option<_>>()
            .ok_or_else(|| {
                fail(
                    "invalid_argument",
                    "exclude_joints must be an array of strings",
                    "e.g. {\"exclude_joints\":[\"hair\"]}",
                )
            })?,
        Some(_) => {
            return Err(fail(
                "invalid_argument",
                "exclude_joints must be an array of strings",
                "e.g. {\"exclude_joints\":[\"hair\"]}",
            ))
        }
    };
    let sscene = import(source, "source")?;
    let first = sscene
        .objects
        .iter()
        .find(|o| o.skeleton.is_some() && o.mesh.skin_weights().is_some());
    let Some(k) = first.and_then(|o| o.skeleton) else {
        return Err(fail(
            "not_skinned",
            "the source has no skinned mesh",
            "skin it first with auto_weights_glb",
        ));
    };
    let skel = sscene.skeletons[k].clone();
    let idx: Vec<usize> = (0..sscene.objects.len())
        .filter(|&i| {
            sscene.objects[i].skeleton == Some(k) && sscene.objects[i].mesh.skin_weights().is_some()
        })
        .collect();
    let (pos, tri, _) = merged(&sscene, &idx);
    let mut sw: Vec<Influences4> = Vec::with_capacity(pos.len());
    for &i in &idx {
        if let Some(w) = sscene.objects[i].mesh.skin_weights() {
            let (j, w) = w.to_fixed4();
            sw.extend(j.into_iter().zip(w));
        }
    }
    let mut opts = TransferOptions::default();
    let mut excluded = Vec::new();
    for p in &prefixes {
        let hits: Vec<usize> = (0..skel.bones.len())
            .filter(|&i| skel.bones[i].name.starts_with(p.as_str()))
            .collect();
        if hits.is_empty() {
            let names: Vec<&str> = skel.bones.iter().map(|b| b.name.as_str()).collect();
            return Err(fail(
                "invalid_argument",
                format!("exclude_joints '{p}' matches no joint"),
                format!("it is a name prefix; joints are: {}", names.join(", ")),
            ));
        }
        for h in hits {
            excluded.push(skel.bones[h].name.clone());
            opts.exclude_joints.push(h as u16);
        }
    }
    let prep = TransferSource::new(&SkinnedMeshRef {
        mesh: TriMeshRef::new(&pos, &tri),
        weights: &sw,
    })
    .map_err(|e| {
        fail(
            "weights_failed",
            format!("bad source: {e}"),
            "check the source glb is a valid skinned mesh",
        )
    })?;
    let dscene = import(target, "target")?;
    if dscene.objects.is_empty() {
        return Err(fail(
            "empty",
            "the target glb has no meshes",
            "pass the garment glb as target",
        ));
    }
    let mut out = Scene::new();
    let sk = out.add_skeleton(skel.clone());
    let mut per = Vec::new();
    for ob in &dscene.objects {
        let dpos = ob.mesh.positions();
        let dtri: Vec<u32> = ob.mesh.to_triangles().into_iter().flatten().collect();
        let (w, st) = transfer_weights_prepared(&prep, &TriMeshRef::new(dpos, &dtri), &opts)
            .map_err(|e| {
                fail(
                    "weights_failed",
                    format!("transfer to '{}' failed: {e}", ob.name),
                    "check the target mesh is valid",
                )
            })?;
        per.push(json!({
            "object": ob.name, "vertices": dpos.len(),
            "matched": st.shells.iter().map(|s| s.matched).sum::<usize>(),
            "inpainted": st.shells.iter().map(|s| s.inpainted).sum::<usize>(),
            "max_distance": st.max_distance, "report": report_json(&w.report),
        }));
        let mut mesh = ob.mesh.clone();
        let _ = mesh.set_skin_weights(to_skin(&w.weights));
        out.add_object(&ob.name, mesh, Some(sk));
    }
    let glb = export(&out)?;
    Ok((
        json!({"joints": skel.len(), "excluded_joints": excluded, "objects": per}),
        glb,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshforge::math::mat4_from_trs;
    use meshforge::{Mesh, Skeleton};

    /// A capsule-ish cylinder (y in -1..1) skinned to its root, with a
    /// three-joint chain up its middle.
    fn rigged() -> Vec<u8> {
        let mut m = Mesh::cylinder(0.3, 2.0, 12, true);
        let mut skel = Skeleton::new();
        let at = |y: f32| mat4_from_trs([0.0, y, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]);
        let r = skel.add_bone("root", None, at(-0.9)).unwrap();
        let mid = skel.add_bone("mid", Some(r), at(0.0)).unwrap();
        skel.add_bone("tip", Some(mid), at(0.9)).unwrap();
        let n = m.vertex_slots();
        let _ = m.set_skin_weights(to_skin(&vec![([0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]); n]));
        let mut scene = Scene::new();
        let k = scene.add_skeleton(skel);
        scene.add_object("body", m, Some(k));
        gltf::export_glb(&scene).unwrap()
    }

    #[test]
    fn auto_then_transfer() {
        let body = rigged();
        let mut r = auto_weights_glb(&body, &[], "");
        assert!(r.ok(), "{}", r.report_json());
        let v: Value = serde_json::from_str(&r.report_json()).unwrap();
        assert_eq!(v["joints"], 3);
        let skinned = r.glb();
        assert!(!skinned.is_empty());
        assert!(r.glb().is_empty());
        let mut t = transfer_weights_glb(&skinned, &body, r#"{"exclude_joints":["tip"]}"#);
        assert!(t.ok(), "{}", t.report_json());
        let v: Value = serde_json::from_str(&t.report_json()).unwrap();
        assert_eq!(v["excluded_joints"], json!(["tip"]));
        let back = gltf::import(&t.glb()).unwrap();
        assert!(back.objects[0].mesh.skin_weights().is_some());
    }

    #[test]
    fn errors_have_code_message_hint() {
        let r = auto_weights_glb(b"nope", &[], "");
        assert!(!r.ok());
        let v: Value = serde_json::from_str(&r.report_json()).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"]["code"], "import");
        assert!(v["error"]["hint"].is_string());
        let r = auto_weights_glb(&rigged(), &[], r#"{"skn":0}"#);
        let v: Value = serde_json::from_str(&r.report_json()).unwrap();
        assert_eq!(v["error"]["code"], "parse");
        let r = transfer_weights_glb(&rigged(), &rigged(), r#"{"exclude_joints":["zz"]}"#);
        let v: Value = serde_json::from_str(&r.report_json()).unwrap();
        assert_eq!(v["error"]["code"], "invalid_argument");
    }
}
