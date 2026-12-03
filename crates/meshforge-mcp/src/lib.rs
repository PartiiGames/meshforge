//! MCP (Model Context Protocol) server for meshforge: one [`Session`],
//! driven over JSON-RPC 2.0 by any MCP client. Hand-rolled (no SDK): the
//! methods are `initialize`, `ping`, `tools/list`, `tools/call`,
//! `resources/list` and `resources/read`.
//!
//! Four tools keep `tools/list` small (see [`TOOLS_LIST_CAP`]):
//! * `apply`: JSON commands of the command API (docs/command-api.md);
//! * `inspect`: a `query`, or a docs `topic` pulled on demand;
//! * `preview`: a CPU-rendered PNG contact sheet as MCP image content;
//! * `export`: GLB/OBJ to a path, or as a resource (`meshforge://export/N.glb`).
//!
//! The transport (newline-delimited JSON on stdin/stdout) is in `main.rs`.
#![forbid(unsafe_code)]

use meshforge::command::hints::{self, HintEnv};
use meshforge::command::{schema, Session, ALL_OPS};
use meshforge_cli::{apidoc, b64, commands, load, objwrite, render, run};
use serde_json::{json, Map, Value};

/// Protocol versions this server speaks, newest first. A client asking for
/// one of them gets it echoed; anything else gets the newest.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// CI cap on the compact `tools/list` result, in bytes (measured size plus
/// about 15%; `tests::tools_list_fits_cap` fails above it). Raise it only
/// on purpose: every byte is paid in every client's context.
pub const TOOLS_LIST_CAP: usize = 2410;

/// Exports kept for `resources/read` (oldest dropped first).
const MAX_EXPORTS: usize = 8;

/// Preview tile size: default and range (the 4-view sheet is 2x2 tiles).
const PREVIEW_TILE: u32 = 256;
const PREVIEW_TILE_MAX: u32 = 512;

const INSTRUCTIONS: &str = "meshforge: a code-first 3D modelling kernel. Build with `apply` (JSON commands), \
look with `preview`, read with `inspect`, save with `export`. Start with inspect {\"topic\":\"ops\"}. Y is up.";

struct Export {
    uri: String,
    mime: &'static str,
    bytes: Vec<u8>,
}

/// The server state: one modelling session plus exports kept as resources.
pub struct Server {
    session: Session,
    exports: Vec<Export>,
    next_export: usize,
    protocol: &'static str,
}

impl Default for Server {
    fn default() -> Self {
        Self::new()
    }
}

/// Fix hints in MCP terms (tools instead of CLI flags).
struct McpEnv;

impl HintEnv for McpEnv {
    fn run_with(&self, object: &str, cmd: &str) -> String {
        let _ = object;
        format!("Run apply with {cmd} first")
    }
    fn ops_ref(&self, op: Option<&str>) -> String {
        match op {
            Some(o) => format!("inspect {{\"topic\":\"{o}\"}}"),
            None => "inspect {\"topic\":\"ops\"}".into(),
        }
    }
    fn naming(&self) -> String {
        "list objects with inspect {\"query\":{}}".into()
    }
    fn empty_session(&self) -> String {
        "the session is empty: apply {\"op\":\"create_primitive\",\"kind\":\"cube\",\"name\":\"box\"}, or {\"op\":\"import_gltf\",\"path\":\"model.glb\"}".into()
    }
    fn raise_limit(&self, limit: u64, total: bool) -> String {
        let key = if total { "max_total_faces" } else { "max_faces" };
        format!("raise the limit ({limit}) with apply {{\"op\":\"set_limits\",\"{key}\":N}}")
    }
    fn import(&self) -> String {
        "give import_gltf/import_obj a \"path\" to a local .glb/.gltf/.obj file, or base64 \"data\"".into()
    }
}

/// The `tools/list` result.
pub fn tools_list() -> Value {
    json!({"tools": [
        {
            "name": "apply",
            "description": "Run meshforge JSON commands: one command object, or an array run in order (stops at the first failure; a failed command changes nothing). Returns the API's JSON reply. Every op and its fields: inspect {\"topic\":\"ops\"}. \"object\" defaults to the only object. import_gltf/import_obj take \"path\" (a local file) instead of data; export_glb with \"path\" writes the file. Example: {\"op\":\"create_primitive\",\"kind\":\"cube\",\"name\":\"box\"}",
            "inputSchema": {
                "type": "object",
                "properties": {"commands": {"type": ["object", "array"], "description": "a command, or an array of commands"}},
                "required": ["commands"]
            }
        },
        {
            "name": "inspect",
            "description": "Read without changing anything. No arguments: objects and history. \"query\": fields of the query op, e.g. {\"object\":\"box\",\"include\":[\"counts\",\"bbox\",\"faces\"]}. \"topic\": docs on demand: ops (every op), an op name, selector, modifiers, conventions, errors.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "object"},
                    "topic": {"type": "string"}
                }
            }
        },
        {
            "name": "preview",
            "description": "Render a PNG contact sheet of the session (CPU): front, side, top and 3/4 views by default.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "objects": {"type": "array", "items": {"type": "string"}, "description": "default: all"},
                    "views": {"type": "string", "description": "comma list of front,back,side,left,top,bottom,iso"},
                    "size": {"type": "integer", "description": "tile pixels, 64..512, default 256"},
                    "wireframe": {"type": "boolean"},
                    "highlight_selection": {"type": "boolean"},
                    "cage": {"type": "boolean", "description": "draw the mesh without its modifiers"}
                }
            }
        },
        {
            "name": "export",
            "description": "Export objects as GLB (modifiers applied) or OBJ (quads kept, cages). With \"path\": writes the file. Without: returns a resource link (resources/read).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "format": {"type": "string", "enum": ["glb", "obj"]},
                    "objects": {"type": "array", "items": {"type": "string"}, "description": "glb only; default: all"},
                    "normals": {"type": "string", "enum": ["auto", "flat", "smooth", "keep"]}
                }
            }
        }
    ]})
}

/// A tool failure: message plus how to fix it.
fn tool_error(msg: impl Into<String>, hint: impl Into<String>) -> Value {
    let body = json!({"ok": false, "error": {"message": msg.into(), "hint": hint.into()}});
    json!({"content": [{"type": "text", "text": body.to_string()}], "isError": true})
}

fn cli_error(e: meshforge_cli::error::CliError) -> Value {
    let mut j = e.to_json();
    if let Some(err) = j.get_mut("error").and_then(Value::as_object_mut) {
        if let Some(h) = err.get("hint").and_then(Value::as_str) {
            // The CLI's hints name its flags; say what to do here instead.
            if h.contains("--") {
                err.insert("hint".into(), json!(h.replace("--out", "\"path\"")));
            }
        }
    }
    json!({"content": [{"type": "text", "text": j.to_string()}], "isError": true})
}

fn text_result(v: &Value, is_error: bool) -> Value {
    let mut r = json!({"content": [{"type": "text", "text": v.to_string()}]});
    if is_error {
        r["isError"] = json!(true);
    }
    r
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn rpc_err(id: Value, code: i64, msg: impl Into<String>) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg.into()}})
}

/// Checks a tool's arguments against the names it takes.
fn check_args(args: &Map<String, Value>, known: &[&str], tool: &str) -> Result<(), Value> {
    for k in args.keys() {
        if !known.contains(&k.as_str()) {
            let near = apidoc::nearest(k, known.iter().copied(), 1);
            let mut h = format!("{tool} takes: {}", known.join(", "));
            if let Some(n) = near.first() {
                h = format!("did you mean '{n}'? {h}");
            }
            return Err(tool_error(format!("unknown argument '{k}'"), h));
        }
    }
    Ok(())
}

fn str_list(v: Option<&Value>, what: &str) -> Result<Option<Vec<String>>, Value> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str().map(str::to_string).ok_or_else(|| {
                    tool_error(format!("'{what}' must be an array of object names"), "e.g. [\"box\"]")
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(tool_error(format!("'{what}' must be an array of object names"), "e.g. [\"box\"]")),
    }
}

impl Server {
    pub fn new() -> Self {
        Server {
            session: Session::new(),
            exports: Vec::new(),
            next_export: 0,
            protocol: PROTOCOL_VERSIONS[0],
        }
    }

    /// Handles one JSON-RPC message. Returns the reply, or `None` for a
    /// notification.
    pub fn handle(&mut self, msg: &Value) -> Option<Value> {
        let Some(obj) = msg.as_object() else {
            return Some(rpc_err(Value::Null, -32600, "invalid request: expected a JSON object"));
        };
        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            // A response from the client (we send no requests): ignore.
            return id.map(|id| rpc_err(id, -32600, "invalid request: missing \"method\""));
        };
        let params = obj.get("params").cloned().unwrap_or(json!({}));
        let id = id?; // notifications (initialized, cancelled, ...) get no reply
        Some(match method {
            "initialize" => {
                let asked = params["protocolVersion"].as_str().unwrap_or("");
                self.protocol = PROTOCOL_VERSIONS
                    .iter()
                    .copied()
                    .find(|v| *v == asked)
                    .unwrap_or(PROTOCOL_VERSIONS[0]);
                rpc_ok(
                    id,
                    json!({
                        "protocolVersion": self.protocol,
                        "capabilities": {"tools": {}, "resources": {}},
                        "serverInfo": {"name": "meshforge", "version": env!("CARGO_PKG_VERSION")},
                        "instructions": INSTRUCTIONS
                    }),
                )
            }
            "ping" => rpc_ok(id, json!({})),
            "tools/list" => rpc_ok(id, tools_list()),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("");
                let args = match params.get("arguments") {
                    None | Some(Value::Null) => Map::new(),
                    Some(Value::Object(m)) => m.clone(),
                    Some(_) => return Some(rpc_err(id, -32602, "\"arguments\" must be an object")),
                };
                let r = match name {
                    "apply" => self.apply(&args),
                    "inspect" => self.inspect(&args),
                    "preview" => self.preview(&args),
                    "export" => self.export(&args),
                    other => {
                        return Some(rpc_err(
                            id,
                            -32602,
                            format!("unknown tool '{other}'; tools: apply, inspect, preview, export"),
                        ))
                    }
                };
                rpc_ok(id, r.unwrap_or_else(|e| e))
            }
            "resources/list" => {
                let list: Vec<Value> = self
                    .exports
                    .iter()
                    .map(|e| json!({"uri": e.uri, "name": e.uri.rsplit('/').next().unwrap_or(""), "mimeType": e.mime, "size": e.bytes.len()}))
                    .collect();
                rpc_ok(id, json!({"resources": list}))
            }
            "resources/templates/list" => rpc_ok(id, json!({"resourceTemplates": []})),
            "resources/read" => {
                let uri = params["uri"].as_str().unwrap_or("");
                match self.exports.iter().find(|e| e.uri == uri) {
                    Some(e) => rpc_ok(id, json!({"contents": [{"uri": e.uri, "mimeType": e.mime, "blob": b64::encode(&e.bytes)}]})),
                    None => rpc_err(
                        id,
                        -32002,
                        format!("resource not found: '{uri}' (only the last {MAX_EXPORTS} exports are kept; resources/list shows them)"),
                    ),
                }
            }
            "prompts/list" => rpc_ok(id, json!({"prompts": []})),
            other => rpc_err(id, -32601, format!("method not found: '{other}'")),
        })
    }

    /// Runs commands through `apply_json`, as the CLI does: path imports,
    /// default object, export paths written, base64 elided.
    fn apply(&mut self, args: &Map<String, Value>) -> Result<Value, Value> {
        check_args(args, &["commands"], "apply")?;
        let mut cmds = match args.get("commands") {
            None => {
                return Err(tool_error(
                    "missing 'commands'",
                    "pass {\"commands\":{\"op\":\"create_primitive\",\"kind\":\"cube\",\"name\":\"box\"}} (or an array of commands)",
                ))
            }
            // Lenient: a JSON string holding the commands.
            Some(Value::String(s)) => serde_json::from_str(s).map_err(|e| {
                tool_error(format!("'commands' is not valid JSON: {e}"), "pass the command as a JSON object, not a string")
            })?,
            Some(v) => v.clone(),
        };
        let list: Vec<&mut Value> = match &mut cmds {
            Value::Array(a) => a.iter_mut().collect(),
            v => vec![v],
        };
        // Default object: the only one, counting objects this batch creates
        // (so a batch can start with create_primitive and leave out "object").
        let mut names: Vec<String> = self.session.objects().iter().map(|o| o.name.clone()).collect();
        for c in &list {
            let made = match c.get("op").and_then(Value::as_str) {
                Some("create_primitive") => c.get("name").or_else(|| c.get("kind")),
                Some("import_gltf" | "import_obj" | "duplicate") => c.get("name"),
                _ => None,
            };
            match made.and_then(Value::as_str) {
                Some(n) => names.push(n.to_string()),
                None if matches!(c.get("op").and_then(Value::as_str), Some("import_gltf" | "import_obj" | "duplicate")) => {
                    names.push(String::new()) // unknown name: no default
                }
                None => {}
            }
        }
        let default_object = match names.as_slice() {
            [o] if !o.is_empty() => Some(o.clone()),
            _ => None,
        };
        for c in list {
            let op = c.get("op").and_then(Value::as_str).unwrap_or("").to_string();
            if (op == "import_gltf" || op == "import_obj") && c.get("path").is_some() && c.get("data").is_none() {
                let path = c["path"].as_str().unwrap_or("").to_string();
                let file = load::read_model(&path).map_err(cli_error)?;
                let name = c.get("name").and_then(Value::as_str).map(str::to_string);
                let mut new = load::import_command(&file, name.as_deref().unwrap_or(&load::stem(&path)), name.is_some());
                for (k, v) in c.as_object().into_iter().flatten() {
                    if k != "path" && k != "op" && k != "name" {
                        new[k.as_str()] = v.clone();
                    }
                }
                *c = new;
            } else if op == "export_glb" {
                if let Some(p) = c.get("path").and_then(Value::as_str) {
                    if !p.to_ascii_lowercase().ends_with(".glb") {
                        return Err(tool_error(
                            format!("export_glb \"path\" must end in .glb, got '{p}'"),
                            "use a .glb path, or the export tool with \"format\":\"obj\"",
                        ));
                    }
                }
            }
            if let Some(d) = &default_object {
                run::inject_object(c, d);
            }
        }
        let mut reply: Value = serde_json::from_str(&self.session.apply_json(&cmds.to_string()))
            .unwrap_or_else(|e| json!({"ok": false, "error": {"code": "internal", "message": format!("unreadable API reply: {e}")}}));
        hints::annotate_failure(&mut reply, &cmds, &McpEnv);
        let ok = reply["ok"] == json!(true);
        // Exports with a path are written; any other base64 is elided.
        let results: Vec<&mut Value> = match reply.as_object_mut() {
            Some(m) if m.contains_key("results") => m
                .get_mut("results")
                .and_then(Value::as_array_mut)
                .map(|a| a.iter_mut().collect())
                .unwrap_or_default(),
            Some(m) => m.get_mut("result").into_iter().collect(),
            None => Vec::new(),
        };
        let mut write_err = None;
        for r in results {
            let Some(s) = r.get("glb_base64").and_then(Value::as_str).map(str::to_string) else {
                continue;
            };
            match r.get("path").and_then(Value::as_str).map(str::to_string) {
                Some(p) => {
                    let bytes = b64::decode(&s).unwrap_or_default();
                    if let Err(e) = meshforge_cli::error::write_file(&p, &bytes) {
                        write_err = Some(e);
                    }
                    if let Some(m) = r.as_object_mut() {
                        m.remove("glb_base64");
                        m.insert("glb_path".into(), json!(p));
                    }
                }
                None => {
                    if let Some(m) = r.as_object_mut() {
                        m.insert(
                            "glb_base64".into(),
                            json!(format!("<elided {} base64 chars; use the export tool, or export_glb with \"path\">", s.len())),
                        );
                    }
                }
            }
        }
        if let Some(e) = write_err {
            return Err(cli_error(e));
        }
        Ok(text_result(&reply, !ok))
    }

    fn inspect(&mut self, args: &Map<String, Value>) -> Result<Value, Value> {
        check_args(args, &["query", "topic"], "inspect")?;
        if let Some(t) = args.get("topic") {
            let t = t.as_str().unwrap_or("");
            return Ok(json!({"content": [{"type": "text", "text": topic(t)?}]}));
        }
        let mut q = match args.get("query") {
            None | Some(Value::Null) => json!({"op": "query"}),
            Some(Value::Object(m)) => {
                let mut m = m.clone();
                m.insert("op".into(), json!("query"));
                Value::Object(m)
            }
            Some(_) => {
                return Err(tool_error(
                    "'query' must be an object of query fields",
                    "e.g. {\"object\":\"box\",\"include\":[\"counts\",\"bbox\"]}; inspect {\"topic\":\"query\"} lists them",
                ))
            }
        };
        // A query with fields but no object gets the only object (`object`
        // is optional in the API: without it a query lists every object).
        if let [o] = self.session.objects() {
            let has_fields = q.as_object().is_some_and(|m| m.len() > 1);
            if has_fields && q.get("object").is_none() {
                q["object"] = json!(o.name.clone());
            }
        }
        let mut reply: Value = serde_json::from_str(&self.session.apply_json(&q.to_string())).unwrap_or(Value::Null);
        hints::annotate_failure(&mut reply, &q, &McpEnv);
        let ok = reply["ok"] == json!(true);
        if ok && args.get("query").is_none() {
            let h = self.session.history();
            reply["result"]["history"] = json!({"undo": h.undo, "redo": h.redo});
        }
        Ok(text_result(&reply, !ok))
    }

    fn preview(&mut self, args: &Map<String, Value>) -> Result<Value, Value> {
        check_args(args, &["objects", "views", "size", "wireframe", "highlight_selection", "cage"], "preview")?;
        let names = match str_list(args.get("objects"), "objects")? {
            Some(n) => n,
            None => self.session.objects().iter().map(|o| o.name.clone()).collect(),
        };
        if names.is_empty() {
            return Err(tool_error("nothing to preview: the session has no objects", McpEnv.empty_session()));
        }
        let mut opts = render::RenderOptions::default_preview();
        opts.size = PREVIEW_TILE;
        if let Some(v) = args.get("size") {
            match v.as_u64() {
                Some(s) if (64..=PREVIEW_TILE_MAX as u64).contains(&s) => opts.size = s as u32,
                _ => return Err(tool_error(format!("'size' {v} is out of range"), format!("use a tile size from 64 to {PREVIEW_TILE_MAX} pixels"))),
            }
        }
        if let Some(v) = args.get("views") {
            let s = v.as_str().unwrap_or("");
            opts.views = render::parse_views(s).map_err(cli_error)?;
        }
        let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
        opts.wireframe = flag("wireframe");
        opts.highlight = flag("highlight_selection");
        opts.cage = flag("cage");
        let png = render::render_session(&self.session, &names, &opts).map_err(cli_error)?;
        let info = json!({
            "width": png.width, "height": png.height, "png_bytes": png.bytes.len(),
            "objects": names, "triangles": png.triangles, "back_faces_visible": png.back_faces_visible
        });
        Ok(json!({"content": [
            {"type": "image", "data": b64::encode(&png.bytes), "mimeType": "image/png"},
            {"type": "text", "text": info.to_string()}
        ]}))
    }

    fn export(&mut self, args: &Map<String, Value>) -> Result<Value, Value> {
        check_args(args, &["path", "format", "objects", "normals"], "export")?;
        let path = args.get("path").and_then(Value::as_str).map(str::to_string);
        let ext = path.as_deref().and_then(|p| p.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
        let format = match (args.get("format").and_then(Value::as_str), ext.as_deref()) {
            (Some(f @ ("glb" | "obj")), Some(e)) if e != f => {
                return Err(tool_error(format!("path '{}' does not match format '{f}'", path.unwrap_or_default()), format!("end the path in .{f}")))
            }
            (Some(f @ ("glb" | "obj")), _) => f.to_string(),
            (Some(f), _) => return Err(tool_error(format!("unknown format '{f}'"), "use \"glb\" or \"obj\"")),
            (None, Some(e @ ("glb" | "obj"))) => e.to_string(),
            (None, Some(e)) => return Err(tool_error(format!("cannot export '.{e}'"), "use a .glb or .obj path")),
            (None, None) => "glb".to_string(),
        };
        let objects = str_list(args.get("objects"), "objects")?;
        if self.session.objects().is_empty() {
            return Err(tool_error("nothing to export: the session has no objects", McpEnv.empty_session()));
        }
        let (bytes, mime, mut info) = if format == "obj" {
            if objects.is_some() {
                return Err(tool_error("'objects' works for glb only; OBJ holds every object", "drop 'objects', or export glb"));
            }
            if args.contains_key("normals") {
                return Err(tool_error("'normals' works for glb only", "drop 'normals', or export glb"));
            }
            let text = objwrite::write_obj(&self.session);
            let mut info = json!({"format": "obj", "objects": self.session.objects().len()});
            if self.session.objects().iter().any(|o| !o.modifiers.is_empty()) {
                info["note"] = json!("OBJ holds each object's own mesh (the cage); modifier stacks are not written (export glb, or apply_modifier first)");
            }
            (text.into_bytes(), "text/plain", info)
        } else {
            let mut cmd = json!({"op": "export_glb"});
            if let Some(o) = objects {
                cmd["objects"] = json!(o);
            }
            if let Some(n) = args.get("normals") {
                cmd["normals"] = n.clone();
            }
            let mut reply: Value = serde_json::from_str(&self.session.apply_json(&cmd.to_string())).unwrap_or(Value::Null);
            if reply["ok"] != json!(true) {
                hints::annotate_failure(&mut reply, &cmd, &McpEnv);
                return Ok(text_result(&reply, true));
            }
            let r = &reply["result"];
            let bytes = b64::decode(r["glb_base64"].as_str().unwrap_or("")).unwrap_or_default();
            (bytes, "model/gltf-binary", json!({"format": "glb", "stats": r["stats"]}))
        };
        info["bytes"] = json!(bytes.len());
        if let Some(p) = path {
            meshforge_cli::error::write_file(&p, &bytes).map_err(cli_error)?;
            info["path"] = json!(p);
            return Ok(json!({"content": [{"type": "text", "text": info.to_string()}]}));
        }
        let uri = format!("meshforge://export/{}.{format}", self.next_export);
        self.next_export += 1;
        info["uri"] = json!(uri);
        let size = bytes.len();
        self.exports.push(Export { uri: uri.clone(), mime, bytes });
        if self.exports.len() > MAX_EXPORTS {
            self.exports.remove(0);
        }
        let name = uri.rsplit('/').next().unwrap_or("").to_string();
        // resource_link is 2025-06-18+; older clients get the bytes embedded.
        let res = if self.protocol >= "2025-06-18" {
            json!({"type": "resource_link", "uri": uri, "name": name, "mimeType": mime, "size": size})
        } else {
            let e = self.exports.last().map(|e| b64::encode(&e.bytes)).unwrap_or_default();
            json!({"type": "resource", "resource": {"uri": uri, "mimeType": mime, "blob": e}})
        };
        Ok(json!({"content": [{"type": "text", "text": info.to_string()}, res]}))
    }
}

/// The `## How it works` part of the API docs (up to `## Commands`).
fn conventions() -> String {
    let d = apidoc::DOC;
    let start = d.find("## How it works").unwrap_or(0);
    let end = d[start..].find("\n## Commands").map_or(d.len(), |e| start + e);
    d[start..end].trim().to_string()
}

/// Docs for `inspect {"topic":...}`.
fn topic(t: &str) -> Result<String, Value> {
    let core = schema::ops_schema();
    Ok(match t.trim() {
        "ops" | "commands" => {
            let out = commands::commands(None).map_err(cli_error)?;
            out.text
                .replace("Run a command with: meshforge apply -e '<json>'", "Run commands with the apply tool")
                .replace("Details for one op: meshforge ops <op>. Machine-readable (default): meshforge ops", "Details for one op: inspect {\"topic\":\"<op>\"}")
        }
        "selector" => core["selector"].to_string(),
        "modifiers" | "modifier" => core["modifier"].to_string(),
        "conventions" | "api" => conventions(),
        "errors" | "error_codes" => core["error_codes"].to_string(),
        op if ALL_OPS.contains(&op) => {
            let out = commands::commands(Some(op)).map_err(cli_error)?;
            let t = out.text;
            match t.rfind("\ntry: meshforge apply -e '") {
                Some(i) => format!("{}\nexample: {}\n", &t[..i], out.json["example"]),
                None => t,
            }
        }
        other => {
            let mut names: Vec<&str> = vec!["ops", "selector", "modifiers", "conventions", "errors"];
            names.extend(ALL_OPS.iter().copied());
            let near = apidoc::nearest(other, names.iter().copied(), 2);
            let mut h = "topics: ops, selector, modifiers, conventions, errors, or an op name (inspect {\"topic\":\"ops\"} lists them)".to_string();
            if !near.is_empty() {
                h = format!("did you mean '{}'? {h}", near.join("' or '"));
            }
            return Err(tool_error(format!("unknown topic '{other}'"), h));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_list_fits_cap() {
        let s = tools_list().to_string();
        eprintln!("tools/list result: {} bytes, ~{} tokens (estimate, bytes/4)", s.len(), s.len() / 4);
        assert!(
            s.len() <= TOOLS_LIST_CAP,
            "tools/list grew to {} bytes (cap {TOOLS_LIST_CAP}); every client pays this in context. Trim descriptions, or raise the cap on purpose",
            s.len()
        );
    }

    #[test]
    fn every_topic_resolves() {
        for t in ["ops", "selector", "modifiers", "conventions", "errors"] {
            let s = topic(t).unwrap();
            assert!(s.len() > 50, "{t}: {s}");
            assert!(!s.contains("meshforge apply -e"), "{t} still names the CLI");
        }
        for op in ALL_OPS {
            let s = topic(op).unwrap();
            assert!(s.contains(op), "{op}");
        }
        let e = topic("bevl").unwrap_err().to_string();
        assert!(e.contains("did you mean 'bevel'"), "{e}");
    }

    #[test]
    fn notifications_get_no_reply() {
        let mut s = Server::new();
        assert!(s.handle(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        let r = s.handle(&json!({"jsonrpc":"2.0","id":1,"method":"nope"})).unwrap();
        assert_eq!(r["error"]["code"], -32601);
    }

    #[test]
    fn protocol_negotiation() {
        let mut s = Server::new();
        let r = s.handle(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}})).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
        let r = s.handle(&json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}})).unwrap();
        assert_eq!(r["result"]["protocolVersion"], PROTOCOL_VERSIONS[0]);
    }
}
