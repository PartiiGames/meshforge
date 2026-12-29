//! Reading model files: into a command `Session` (through the JSON API's
//! `import_gltf` / `import_obj` / `import_stl` / `import_ply`), or into a `Scene` for the
//! weights tools.

use crate::b64;
use crate::error::{read_file, CliError, CliResult, Exit};
use meshforge::command::Session;
use meshforge::io::{gltf, obj, ply, stl};
use meshforge::Scene;
use serde_json::{json, Value};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Glb,
    Gltf,
    Obj,
    Ply,
    Stl,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Glb => "glb",
            Format::Gltf => "gltf",
            Format::Obj => "obj",
            Format::Ply => "ply",
            Format::Stl => "stl",
        }
    }
}

pub fn detect(path: &str, bytes: &[u8]) -> CliResult<Format> {
    if bytes.starts_with(b"glTF") {
        return Ok(Format::Glb);
    }
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "glb" => Err(CliError::io(format!(
            "'{path}' is named .glb but is not binary glTF (no 'glTF' magic)"
        ))
        .hint("re-export it as binary glTF 2.0 (.glb), or rename it if it is really .gltf/.obj")),
        "gltf" => Ok(Format::Gltf),
        "obj" => Ok(Format::Obj),
        "ply" => Ok(Format::Ply),
        "stl" => Ok(Format::Stl),
        _ => {
            let head = bytes.iter().find(|b| !b.is_ascii_whitespace());
            if head == Some(&b'{') {
                Ok(Format::Gltf)
            } else {
                Err(
                    CliError::io(format!("cannot tell the format of '{path}'")).hint(
                        "meshforge reads .glb, .gltf, .obj, .ply and .stl files; use one of those extensions",
                    ),
                )
            }
        }
    }
}

/// Object name for a file: its stem (`chair.glb` -> `chair`).
pub fn stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("object")
        .to_string()
}

/// Splits `name=path` (a name is given) from a plain path.
pub fn split_named(spec: &str) -> (Option<String>, String) {
    if let Some((n, p)) = spec.split_once('=') {
        if !n.is_empty() && !n.contains(['/', '\\']) && !Path::new(spec).exists() {
            return (Some(n.to_string()), p.to_string());
        }
    }
    (None, spec.to_string())
}

/// Replaces external buffer / image URIs of a `.gltf` with data URIs, so the
/// command API (which never touches the filesystem) can import it.
fn inline_external(path: &str, bytes: &[u8]) -> CliResult<Vec<u8>> {
    let mut doc: Value = serde_json::from_slice(bytes).map_err(|e| {
        CliError::io(format!("'{path}' is not valid glTF JSON: {e}"))
            .hint("check the file is a glTF 2.0 .gltf (JSON) file")
    })?;
    let dir = Path::new(path).parent().unwrap_or(Path::new("."));
    let mut changed = false;
    for key in ["buffers", "images"] {
        if let Some(arr) = doc.get_mut(key).and_then(Value::as_array_mut) {
            for b in arr {
                let Some(uri) = b.get("uri").and_then(Value::as_str) else {
                    continue;
                };
                if uri.starts_with("data:") {
                    continue;
                }
                let file = dir.join(percent_decode(uri));
                let data = std::fs::read(&file).map_err(|e| {
                    CliError::io(format!(
                        "'{path}' refers to '{}', which cannot be read: {e}",
                        file.display()
                    ))
                    .hint("keep the .bin (and textures) next to the .gltf, or export a single .glb")
                })?;
                b["uri"] = json!(format!(
                    "data:application/octet-stream;base64,{}",
                    b64::encode(&data)
                ));
                changed = true;
            }
        }
    }
    Ok(if changed {
        doc.to_string().into_bytes()
    } else {
        bytes.to_vec()
    })
}

/// Bytes a `.gltf` takes with the buffers and images it names.
pub fn size_on_disk(path: &str) -> u64 {
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    let mut n = size(Path::new(path));
    let doc: Value = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let dir = Path::new(path).parent().unwrap_or(Path::new("."));
    for key in ["buffers", "images"] {
        for b in doc[key].as_array().into_iter().flatten() {
            if let Some(uri) = b["uri"].as_str().filter(|u| !u.starts_with("data:")) {
                n += size(&dir.join(percent_decode(uri)));
            }
        }
    }
    n
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A model file read into memory.
pub struct ModelFile {
    pub path: String,
    pub format: Format,
    /// Bytes ready for the importer (external glTF buffers inlined).
    pub bytes: Vec<u8>,
}

pub fn read_model(path: &str) -> CliResult<ModelFile> {
    let raw = read_file(path)?;
    let format = detect(path, &raw)?;
    let bytes = if format == Format::Gltf {
        inline_external(path, &raw)?
    } else {
        raw
    };
    Ok(ModelFile {
        path: path.to_string(),
        format,
        bytes,
    })
}

/// Number of nodes with a mesh in a glTF file.
fn mesh_nodes(file: &ModelFile) -> usize {
    gltf_doc(file)
        .and_then(|d| {
            d["nodes"]
                .as_array()
                .map(|n| n.iter().filter(|n| n.get("mesh").is_some()).count())
        })
        .unwrap_or(0)
}

/// The API command that imports `file`. A single-mesh file becomes object
/// `name`; a multi-mesh file keeps its node names, or `name/node` when the
/// name was given explicitly (`--in name=path`).
pub fn import_command(file: &ModelFile, name: &str, explicit: bool) -> Value {
    if file.format == Format::Obj {
        return json!({"op": "import_obj", "data": b64::encode(&file.bytes), "name": name});
    }
    if file.format == Format::Ply {
        return json!({"op": "import_ply", "data": b64::encode(&file.bytes), "name": name});
    }
    if file.format == Format::Stl {
        return json!({"op": "import_stl", "data": b64::encode(&file.bytes), "name": name});
    }
    if !explicit && mesh_nodes(file) > 1 {
        return json!({"op": "import_gltf", "data": b64::encode(&file.bytes)});
    }
    json!({"op": "import_gltf", "data": b64::encode(&file.bytes), "name": name})
}

/// Imports a file into the session through the JSON API. Returns the API's
/// result object (`created_objects`, `warnings`, ...).
pub fn load_into(session: &mut Session, file: &ModelFile, name: &str) -> CliResult<Value> {
    let cmd = import_command(file, name, false);
    import_with(session, file, &cmd)
}

/// As [`load_into`], for a model this tool wrote: in a node tree every
/// object keeps the name of its node, also when only one has a mesh.
pub fn load_own(session: &mut Session, file: &ModelFile, name: &str) -> CliResult<Value> {
    let tree = gltf::outline(&file.bytes).is_ok_and(|o| o.tree);
    let cmd = if tree {
        json!({"op": "import_gltf", "data": b64::encode(&file.bytes)})
    } else {
        import_command(file, name, false)
    };
    import_with(session, file, &cmd)
}

pub fn import_with(session: &mut Session, file: &ModelFile, cmd: &Value) -> CliResult<Value> {
    let reply: Value = serde_json::from_str(&session.apply_json(&cmd.to_string()))
        .map_err(|e| CliError::new(Exit::Command, "internal", format!("bad API reply: {e}")))?;
    if reply["ok"] == json!(true) {
        return Ok(reply["result"].clone());
    }
    let err = &reply["error"];
    let code = err["code"].as_str().unwrap_or("import");
    let msg = err["message"].as_str().unwrap_or("import failed");
    let path = &file.path;
    Err(match code {
        "object_exists" => CliError::usage(format!("cannot load '{path}': {msg}"))
            .hint(format!("give it another name: --in other_name={path}")),
        "budget_exceeded" => {
            let mut e = CliError::command(code, format!("cannot import '{path}': {msg}"))
                .hint(crate::hints::for_api_error(err, Some(cmd), &crate::hints::HintCtx::default()));
            if let Value::Object(m) = err {
                for (k, v) in m {
                    if k != "message" && k != "code" {
                        e.fields.insert(k.clone(), v.clone());
                    }
                }
            }
            e
        }
        _ => CliError::io(format!("cannot import '{path}': {msg}")).hint(match file.format {
            Format::Obj => "check the file is Wavefront OBJ text with 'v' and 'f' lines",
            Format::Ply => "check the file is ASCII or binary PLY with a vertex and a face element",
            Format::Stl => "check the file is a binary or ASCII STL ('solid ... facet ... endsolid')",
            _ => "check the file is valid glTF 2.0 with triangle meshes (run 'meshforge validate' on it)",
        }),
    })
}

/// The glTF JSON document of a .glb/.gltf, for metadata the importer skips
/// (materials, morph targets, animations).
pub fn gltf_doc(file: &ModelFile) -> Option<Value> {
    let b = &file.bytes;
    if matches!(file.format, Format::Obj | Format::Ply | Format::Stl) {
        return None;
    }
    if !b.starts_with(b"glTF") {
        return serde_json::from_slice(b).ok();
    }
    let u32_at = |o: usize| {
        b.get(o..o + 4)
            .map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]) as usize)
    };
    let len = u32_at(12)?;
    if u32_at(16)? != 0x4E4F_534A {
        return None;
    }
    serde_json::from_slice(b.get(20..20 + len)?).ok()
}

/// Imports a file as a `Scene` (for the weights tools), with per-object stats.
pub fn load_scene(file: &ModelFile) -> CliResult<(Scene, Vec<gltf::ImportStats>)> {
    let path = &file.path;
    match file.format {
        Format::Obj => {
            let (mesh, rep) = obj::import_obj_with_report(&file.bytes).map_err(|e| {
                CliError::io(format!("cannot import '{path}': {e}"))
                    .hint("check the file is Wavefront OBJ text with 'v' and 'f' lines")
            })?;
            let name = stem(path);
            let st = gltf::ImportStats {
                name: name.clone(),
                source_vertices: mesh.num_vertices(),
                source_triangles: mesh.to_triangles().len(),
                welded_vertices: 0,
                dropped_faces: rep.dropped_faces.len(),
                split_vertices: rep.split_vertices,
                nonmanifold_edges: rep.nonmanifold_edges,
            };
            Ok((Scene::from_mesh(&name, mesh), vec![st]))
        }
        Format::Ply => {
            let (mesh, rep) = ply::import_ply(&file.bytes, false).map_err(|e| {
                CliError::io(format!("cannot import '{path}': {e}"))
                    .hint("check the file is ASCII or binary PLY with a vertex and a face element")
            })?;
            let name = stem(path);
            let st = gltf::ImportStats {
                name: name.clone(),
                source_vertices: mesh.num_vertices(),
                source_triangles: mesh.to_triangles().len(),
                welded_vertices: 0,
                dropped_faces: rep.dropped_faces.len(),
                split_vertices: rep.split_vertices,
                nonmanifold_edges: rep.nonmanifold_edges,
            };
            Ok((Scene::from_mesh(&name, mesh), vec![st]))
        }
        Format::Stl => {
            let (mesh, rep) =
                stl::import_stl(&file.bytes, &stl::StlOptions::default()).map_err(|e| {
                    CliError::io(format!("cannot import '{path}': {e}")).hint(
                        "check the file is a binary or ASCII STL ('solid ... facet ... endsolid')",
                    )
                })?;
            let name = stem(path);
            let st = gltf::ImportStats {
                name: name.clone(),
                source_vertices: 3 * rep.triangles,
                source_triangles: rep.triangles,
                welded_vertices: (3 * rep.triangles).saturating_sub(rep.vertices),
                dropped_faces: rep.degenerate,
                split_vertices: rep.split_vertices,
                nonmanifold_edges: rep.nonmanifold_edges,
            };
            Ok((Scene::from_mesh(&name, mesh), vec![st]))
        }
        _ => gltf::import_with(&file.bytes, &gltf::ImportOptions::default(), None).map_err(|e| {
            CliError::io(format!("cannot import '{path}': {e}")).hint(
                "check the file is valid glTF 2.0 (binary .glb, or .gltf with its .bin next to it)",
            )
        }),
    }
}
