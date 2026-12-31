//! `meshforge run`: load files into a command Session, apply JSON commands,
//! write outputs.

use crate::error::{
    api_error, read_file, read_file_max, write_file, write_file_with, CliError, CliResult,
};
use crate::hints::{self, HintCtx};
use crate::load;
use crate::render;
use crate::session_file::{self, SessionFile};
use crate::{b64, Out};
use meshforge::command::hints::HintEnv;
use meshforge::command::{Command, Session};
use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::Path;

pub struct RunArgs {
    pub commands: Option<String>,
    pub exprs: Vec<String>,
    pub session: Option<String>,
    /// Keep a copy of a session file whose format this call raises.
    pub session_backup: bool,
    pub dry_run: bool,
    pub max_faces: Option<u64>,
    pub max_total_faces: Option<u64>,
    pub inputs: Vec<String>,
    pub out: Option<String>,
    pub object: Option<String>,
    pub preview: Option<String>,
    /// `--preview` options (preview's defaults: both off).
    pub preview_wireframe: bool,
    pub preview_highlight: bool,
    /// `--preview` without `--no-materials`.
    pub preview_materials: bool,
    /// --style: debug (hatch, depth cue) or beauty.
    pub preview_style: render::Style,
    pub keep_base64: bool,
    /// `--full`: full replies (brief is the default for every command).
    pub full: bool,
}

/// Where the commands come from: a file, `-` (stdin) or inline JSON.
pub fn read_commands(src: &str) -> CliResult<(String, String)> {
    if src == "-" {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| CliError::io(format!("cannot read commands from stdin: {e}")))?;
        return Ok((s, "<stdin>".into()));
    }
    let t = src.trim_start();
    if (t.starts_with('{') || t.starts_with('[')) && !Path::new(src).exists() {
        return Ok((src.to_string(), "<inline>".into()));
    }
    let bytes = read_file(src).map_err(|e| {
        e.hint("pass a commands .json file, '-' to read stdin, or -e '<json>' for inline commands")
    })?;
    let s = String::from_utf8(bytes).map_err(|_| {
        CliError::io(format!("'{src}' is not UTF-8 text")).hint("commands must be JSON text")
    })?;
    Ok((s, src.to_string()))
}

/// Parses command JSON; malformed input gets line/column, the line and a caret.
pub fn parse_json(text: &str, origin: &str) -> CliResult<Value> {
    serde_json::from_str::<Value>(text).map_err(|e| {
        let (line, col) = (e.line(), e.column());
        let src_line = text.lines().nth(line.saturating_sub(1)).unwrap_or("");
        let (snippet, caret) = snippet(src_line, col);
        let msg = e.to_string();
        let mut hint = String::from("commands must be one JSON object like {\"op\":\"query\"}, or an array of them");
        if msg.contains("trailing comma") {
            hint = "JSON does not allow a comma before ] or }; remove it".into();
        } else if src_line.contains('\'') {
            hint = "JSON strings need double quotes (\"), not single quotes".into();
        } else if src_line.contains("//") || src_line.contains("/*") {
            hint = "JSON does not allow comments; remove them".into();
        } else if msg.contains("EOF") {
            hint = "the JSON ends early; check for a missing ] or }".into();
        }
        let mut err = CliError::command(
            "parse",
            format!("malformed JSON in {origin} at line {line}, column {col}: {msg}\n  {snippet}\n  {caret}"),
        )
        .hint(hint);
        err.fields.insert("line".into(), json!(line));
        err.fields.insert("column".into(), json!(col));
        err.fields.insert("snippet".into(), json!(snippet));
        err
    })
}

fn snippet(line: &str, col: usize) -> (String, String) {
    let chars: Vec<char> = line.chars().collect();
    let c = col.saturating_sub(1).min(chars.len());
    let start = c.saturating_sub(40);
    let end = (c + 40).min(chars.len());
    let s: String = chars[start..end].iter().collect();
    let caret = format!("{}^", " ".repeat(c - start));
    (s, caret)
}

/// Fills in `"object"` on commands that require it but lack it. Whether a
/// command requires it is asked from the API's own deserializer, so new ops
/// work without a list here.
fn inject_object(cmd: &mut Value, default: &str) -> bool {
    let Some(map) = cmd.as_object() else {
        return false;
    };
    if map.contains_key("object") || !map.contains_key("op") {
        return false;
    }
    match Command::from_json(cmd) {
        Err(e) if e.to_string().contains("missing field `object`") => {
            cmd["object"] = json!(default);
            true
        }
        _ => false,
    }
}

/// Replaces `glb_base64` / `stl_base64` / `file_base64` strings (they can be megabytes)
/// with a note.
pub fn elide_base64(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                if matches!(
                    k.as_str(),
                    "glb_base64" | "stl_base64" | "file_base64" | "mtl_base64"
                ) {
                    if let Value::String(s) = x {
                        *s = format!(
                            "<elided {} base64 chars; give the export a \"path\", use --out FILE, or --keep-base64>",
                            s.len()
                        );
                    }
                } else {
                    elide_base64(x);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(elide_base64),
        _ => {}
    }
}

/// One line per result, from the documented result fields.
pub fn summarize(r: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    let s = |k: &str| r.get(k);
    let list = |k: &str| -> Option<String> {
        let a = s(k)?.as_array()?;
        if a.is_empty() {
            return None;
        }
        Some(
            a.iter()
                .map(|x| x.as_str().map_or(x.to_string(), str::to_string))
                .collect::<Vec<_>>()
                .join(", "),
        )
    };
    let mut head = s("op").and_then(Value::as_str).unwrap_or("?").to_string();
    if let Some(o) = s("object").and_then(Value::as_str) {
        head.push_str(&format!(" '{o}'"));
    }
    parts.push(head);
    for (k, label) in [
        ("created_objects", "created"),
        ("deleted_objects", "deleted"),
        ("reverted", "reverted"),
        ("reapplied", "reapplied"),
        ("new_tags", "new tags"),
    ] {
        if let Some(l) = list(k) {
            parts.push(format!("{label}: {l}"));
        }
    }
    for (k, label) in [
        ("new_faces", "new faces"),
        ("new_vertices", "new vertices"),
        ("deleted_faces", "deleted faces"),
        ("deleted_vertices", "deleted vertices"),
    ] {
        if let Some(a) = s(k).and_then(Value::as_array).filter(|a| !a.is_empty()) {
            parts.push(format!("{label}: {}", a.len()));
        }
    }
    if let Some(n) = s("moved_vertices") {
        parts.push(format!("moved {n} vertices"));
    }
    if let Some(c) = s("counts") {
        parts.push(format!(
            "{} verts, {} edges, {} faces",
            c["vertices"], c["edges"], c["faces"]
        ));
    }
    if let Some(sel) = s("selection") {
        let ids = sel["ids"].as_array().map(|a| {
            let shown: Vec<String> = a.iter().take(12).map(Value::to_string).collect();
            let more = if a.len() > 12 { ", ..." } else { "" };
            format!(" [{}{more}]", shown.join(","))
        });
        parts.push(format!(
            "selection: {} {}{}",
            sel["count"],
            sel["domain"].as_str().unwrap_or(""),
            ids.unwrap_or_default()
        ));
    }
    for (k, label) in [("new", "new"), ("deleted", "deleted")] {
        if let Some(l) = list(k) {
            parts.push(format!("{label}: {l}"));
        }
    }
    if let Some(n) = s("glb_bytes") {
        parts.push(format!("glb {n} bytes"));
    }
    if let Some(k) = s("skin") {
        parts.push(format!(
            "skin '{}': {} of {} verts weighted, {} unweighted, max {} influences, {} of {} joints used",
            k["skeleton"].as_str().unwrap_or(""),
            k["weighted"],
            k["vertices"],
            k["unweighted"],
            k["max_influences"],
            k["joints_used"],
            k["joints"]
        ));
    } else if let Some(k) = s("skeleton") {
        parts.push(format!(
            "skeleton '{}': {} joints",
            k["name"].as_str().unwrap_or(""),
            k["joints"]
        ));
    }
    if let Some(f) = s("fit") {
        parts.push(format!(
            "wrapped onto '{}': {} verts moved (max {}), {} faces flipped",
            f["target"].as_str().unwrap_or(""),
            f["moved"],
            f["max_displacement"],
            f["flipped"]
        ));
    }
    if let Some(f) = s("snap") {
        parts.push(format!(
            "snapped onto '{}' at {} (turned {} deg)",
            f["target"].as_str().unwrap_or(""),
            f["point"],
            f["rotation_deg"]
        ));
    }
    if let Some(p) = s("poke_through") {
        parts.push(if p["clean"] == json!(true) {
            format!("clean against '{}'", p["against"].as_str().unwrap_or(""))
        } else {
            format!(
                "POKE-THROUGH against '{}': {} of {} verts inside (max depth {}), {} crossing triangle pairs",
                p["against"].as_str().unwrap_or(""),
                p["inside"],
                p["vertices"],
                p["max_depth"],
                p["crossings"]
            )
        });
    }
    if let Some(p) = s("placement") {
        let on: Vec<&str> = p["on"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut line = format!("placed on '{}': moved {}", on.join("', '"), p["moved"]);
        if p.get("gap_closed").is_some() {
            line.push_str(&format!(
                ", gap closed {}, sink {}",
                p["gap_closed"], p["sink"]
            ));
        }
        parts.push(line);
    }
    if let Some(c) = s("contacts") {
        let floating: Vec<&str> = c["floating"]
            .as_array()
            .map(|a| a.iter().filter_map(|f| f["object"].as_str()).collect())
            .unwrap_or_default();
        parts.push(format!(
            "contacts ({} objects, ground {}): {} touching, {} intersecting, {} gaps; {}",
            c["objects"],
            c["ground"].as_str().unwrap_or(""),
            c["contact"],
            c["intersecting"],
            c["gap"],
            if floating.is_empty() {
                "nothing floats".to_string()
            } else {
                format!("FLOATING: {}", floating.join(", "))
            }
        ));
    }
    if s("renumbered") == Some(&json!(true)) {
        parts.push("RENUMBERED: old ids are void, query again".into());
    }
    let mut out = parts.join("; ");
    if let Some(q) = s("query") {
        out.push_str("\n    query: ");
        out.push_str(
            &serde_json::to_string_pretty(q)
                .unwrap_or_default()
                .replace('\n', "\n    "),
        );
    }
    if let Some(w) = s("warnings").and_then(Value::as_array) {
        for x in w {
            out.push_str(&format!("\n    warning: {}", x.as_str().unwrap_or("")));
        }
    }
    out
}

/// load_font / load_image "path": the CLI reads the file and sends its
/// bytes as "data" (the library never touches the filesystem).
pub fn inline_files(cmds: &mut [Value]) -> CliResult<()> {
    for c in cmds.iter_mut() {
        // Same size limits as the library (load_font 32 MB, load_image 64 MB).
        let (what, max) = match c.get("op").and_then(Value::as_str) {
            Some("load_font") => (
                "load_font \"path\" must name a readable .ttf or .otf file",
                32u64 << 20,
            ),
            Some("load_image") => (
                "load_image \"path\" must name a readable .png, .jpg, .webp or .ktx2 file",
                64u64 << 20,
            ),
            _ => continue,
        };
        if let Some(Value::String(p)) = c.as_object_mut().and_then(|o| o.remove("path")) {
            let bytes = read_file_max(&p, max).map_err(|e| e.hint(format!("{what}, got '{p}'")))?;
            c["data"] = json!(b64::encode(&bytes));
        }
    }
    Ok(())
}

pub fn apply_reply(session: &mut Session, cmds: &Value) -> CliResult<Value> {
    serde_json::from_str(&session.apply_json(&cmds.to_string()))
        .map_err(|e| CliError::command("internal", format!("unreadable API reply: {e}")))
}

/// Gathers commands from the positional source and `-e` expressions.
/// Returns the list and whether it was one lone command object.
fn gather(a: &RunArgs) -> CliResult<(Vec<Value>, bool)> {
    let mut sources: Vec<(String, String)> = Vec::new();
    if let Some(src) = &a.commands {
        sources.push(read_commands(src)?);
    }
    for (i, e) in a.exprs.iter().enumerate() {
        sources.push((e.clone(), format!("-e #{}", i + 1)));
    }
    let mut cmds = Vec::new();
    let mut lone = sources.len() == 1;
    for (text, origin) in sources {
        match parse_json(&text, &origin)? {
            Value::Array(a) => {
                lone = false;
                cmds.extend(a);
            }
            v => cmds.push(v),
        }
    }
    let lone = lone && cmds.len() == 1;
    Ok((cmds, lone))
}

pub fn run(a: RunArgs) -> CliResult<Out> {
    if let Some(o) = &a.out {
        check_out_path(o)?;
    }
    if let Some(p) = &a.preview {
        render::check_png_path(p)?;
    }
    if let Some(s) = &a.session {
        if !s.to_ascii_lowercase().ends_with(".mfs") {
            return Err(
                CliError::usage(format!("--session '{s}': session files end in .mfs")).hint(
                    format!(
                        "e.g. --session {}.mfs (it is meshforge's own format, not glTF)",
                        load::stem(s)
                    ),
                ),
            );
        }
    }
    // Read the commands before loading anything, so JSON errors come first.
    let (mut cmds, lone) = gather(&a)?;

    let (mut sfile, mut session) = match &a.session {
        Some(p) => {
            // Only a call that will change the file waits for its turn.
            let limits = a.max_faces.is_some() || a.max_total_faces.is_some();
            let logs = !a.inputs.is_empty() || cmds.iter().any(session_file::is_logged);
            let (f, s) = if !a.dry_run && (limits || logs) {
                SessionFile::open_to_write(p)?
            } else {
                SessionFile::open(p)?
            };
            (Some(f), s)
        }
        None => (None, Session::new()),
    };
    if let Some(f) = sfile.as_mut() {
        if a.max_faces.is_some() {
            f.max_faces = a.max_faces;
        }
        if a.max_total_faces.is_some() {
            f.max_total_faces = a.max_total_faces;
        }
    }
    let max_faces = a.max_faces.or(sfile.as_ref().and_then(|f| f.max_faces));
    let max_total = a
        .max_total_faces
        .or(sfile.as_ref().and_then(|f| f.max_total_faces));
    crate::limits::apply(&mut session, max_faces, max_total);

    let mut ctx = HintCtx {
        session: a.session.clone(),
        ..HintCtx::default()
    };
    for spec in &a.inputs {
        let (name, path) = load::split_named(spec);
        let file = load::read_model(&path)?;
        let explicit = name.is_some();
        let name = name.unwrap_or_else(|| load::stem(&path));
        let cmd = load::import_command(&file, &name, explicit);
        let res = load::import_with(&mut session, &file, &cmd)?;
        if let Some(f) = sfile.as_mut() {
            f.push(&cmd);
        }
        for o in res["created_objects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            ctx.inputs.push((o.to_string(), spec.clone()));
        }
        eprintln!("loaded {path} -> {}", join_strs(&res["created_objects"]));
        for w in res["warnings"].as_array().into_iter().flatten() {
            eprintln!("warning: {path}: {}", w.as_str().unwrap_or(""));
        }
    }
    // Objects already in the session (from --session) can also be the default.
    // Empties, cameras, lights and curves around it do not count.
    let default_object = a.object.clone().or_else(|| {
        let mut own = session.objects().iter().filter(|o| !o.is_node_only() && o.curve().is_none());
        match (own.next(), own.next(), session.objects()) {
            (Some(o), None, _) | (None, None, [o]) => Some(o.name.clone()),
            _ => None,
        }
    });
    if let Some(d) = &default_object {
        for c in cmds.iter_mut() {
            inject_object(c, d);
        }
    }
    inline_files(&mut cmds)?;
    // export_glb "path": the core echoes it in the result; the CLI writes the file.
    let mut paths: Vec<Option<String>> = vec![None; cmds.len()];
    for (i, c) in cmds.iter().enumerate() {
        if c.get("op").and_then(Value::as_str) == Some("export_glb") {
            if let Some(p) = c.get("path").and_then(Value::as_str) {
                paths[i] = Some(p.to_string());
            }
        }
    }
    for p in paths.iter().flatten() {
        check_glb_path(p)
            .map_err(|e| e.hint(format!("export_glb \"path\" must end in .glb, got '{p}'")))?;
    }

    // Every reply is brief unless `--full` (a command's own
    // `"reply":"full"` still wins for that command). A brief reply also
    // leaves out the session file's path (the caller named it). `--full`
    // wins over a replayed session's `default_reply` too.
    let brief_reply = !a.full;
    if a.full {
        session.set_reply_mode(meshforge::command::ReplyMode::Full);
    } else {
        session.set_reply_mode(meshforge::command::ReplyMode::Brief);
    }
    // The CLI writes the exports' bytes itself, so it always asks for them
    // (a brief line elides them); the base64 is dropped from the reply below.
    for c in cmds.iter_mut() {
        if matches!(
            c.get("op").and_then(Value::as_str),
            Some("export_glb" | "export_stl" | "export_obj" | "export_ply" | "export_3mf")
        ) {
            if let Some(m) = c.as_object_mut() {
                m.insert("reply".into(), json!("full"));
            }
        }
    }
    let batch = if lone {
        cmds[0].clone()
    } else {
        Value::Array(cmds.clone())
    };
    let mut reply = if cmds.is_empty() {
        json!({"ok": true, "results": []})
    } else {
        apply_reply(&mut session, &batch)?
    };
    let ok = reply["ok"] == json!(true);
    let applied = if ok {
        cmds.len()
    } else {
        reply["failed_index"].as_u64().map_or(0, |i| i as usize)
    };
    if let Some(f) = sfile.as_mut() {
        for c in &cmds[..applied] {
            f.push(c);
        }
    }

    // Results: write exported files, replace base64 with glb_path.
    let mut written = Vec::new();
    {
        let results: Vec<&mut Value> = match &mut reply {
            Value::Object(m) if m.contains_key("results") => m
                .get_mut("results")
                .and_then(Value::as_array_mut)
                .map(|a| a.iter_mut().collect())
                .unwrap_or_default(),
            Value::Object(m) => m.get_mut("result").into_iter().collect(),
            _ => Vec::new(),
        };
        for (i, r) in results.into_iter().enumerate() {
            let Some((b64_key, bytes_key, path_key, b64s)) = [
                ("glb_base64", "glb_bytes", "glb_path"),
                ("stl_base64", "stl_bytes", "stl_path"),
                ("file_base64", "file_bytes", "file_path"),
            ]
            .into_iter()
            .find_map(|(k, b, p)| Some((k, b, p, r.get(k)?.as_str()?.to_string()))) else {
                continue;
            };
            // An OBJ's material library goes beside it.
            let mtl = r
                .get("mtl_base64")
                .and_then(Value::as_str)
                .map(str::to_string);
            let mtl_name = r
                .get("mtl_name")
                .and_then(Value::as_str)
                .unwrap_or("model.mtl")
                .to_string();
            // `paths` is per command; a collapsed brief batch drops lines,
            // so a kept line names its command in `index`.
            let i = r
                .get("index")
                .and_then(Value::as_u64)
                .map_or(i, |n| n as usize);
            let path = paths
                .get(i)
                .cloned()
                .flatten()
                .or_else(|| r.get("path").and_then(Value::as_str).map(str::to_string));
            match path {
                Some(p) if !a.dry_run => {
                    let bytes = b64::decode(&b64s).ok_or_else(|| {
                        CliError::command("internal", format!("invalid base64 in {b64_key}"))
                    })?;
                    write_file(&p, &bytes)?;
                    if let Some(m) = r.as_object_mut() {
                        m.remove(b64_key);
                        m.insert(bytes_key.into(), json!(bytes.len()));
                        m.insert(path_key.into(), json!(p));
                    }
                    if let Some(b) = mtl {
                        let bytes = b64::decode(&b).ok_or_else(|| {
                            CliError::command("internal", "invalid base64 in mtl_base64")
                        })?;
                        // The name the OBJ's mtllib line has.
                        let lib = beside(&p, &mtl_name);
                        let replaced = std::path::Path::new(&lib).exists();
                        write_file(&lib, &bytes)?;
                        if let Some(m) = r.as_object_mut() {
                            if replaced {
                                let w = format!("replaced {lib} (the material library of {p})");
                                eprintln!("warning: {w}");
                                if let Some(l) = m
                                    .entry("warnings")
                                    .or_insert_with(|| json!([]))
                                    .as_array_mut()
                                {
                                    l.push(json!(w));
                                }
                            }
                            m.remove("mtl_base64");
                            m.insert("mtl_path".into(), json!(lib));
                        }
                        written.push(p);
                        written.push(lib);
                        continue;
                    }
                    written.push(p);
                }
                Some(p) => {
                    if let Some(m) = r.as_object_mut() {
                        m.remove(b64_key);
                        m.remove("mtl_base64");
                        m.insert(path_key.into(), json!(p));
                        m.insert("written".into(), json!(false));
                    }
                }
                None if !a.keep_base64 => elide_base64(r),
                None => {}
            }
        }
    }
    for p in &written {
        eprintln!("wrote {p}");
    }

    if !ok {
        // A failed batch leaves the session file as it was (and creates none).
        let mut e = api_failure(reply, &Value::Array(cmds.clone()), lone, &ctx, a.full);
        if let Some(f) = &sfile {
            if !brief_reply {
                e.body.insert("session".into(), json!(f.path));
            }
            e.body.insert("session_saved".into(), json!(false));
        }
        return Err(e);
    }

    let mut extra = Map::new();
    let mut session_format = sfile.as_ref().and_then(SessionFile::version);
    if a.dry_run {
        let mut objs = Vec::new();
        for o in session
            .objects()
            .iter()
            .map(|o| o.name.clone())
            .collect::<Vec<_>>()
        {
            let q = apply_reply(
                &mut session,
                &json!({"op":"query","object":o,"include":["counts","bbox"]}),
            )?;
            let qq = &q["result"]["query"];
            let mut ob = json!({"name": o, "counts": qq["counts"], "bbox": qq["bbox"]});
            if !qq["cage_bbox"].is_null() {
                ob["cage_bbox"] = qq["cage_bbox"].clone();
            }
            objs.push(ob);
        }
        extra.insert(
            "dry_run".into(),
            json!({"objects": objs, "note": "nothing was written"}),
        );
    } else {
        if let Some(path) = &a.out {
            let lower = path.to_ascii_lowercase();
            let is_obj = lower.ends_with(".obj");
            let is_stl = lower.ends_with(".stl");
            let api = [(".ply", "export_ply"), (".3mf", "export_3mf")]
                .into_iter()
                .find(|(e, _)| lower.ends_with(e))
                .map(|x| x.1);
            let (nbytes, stats) = if let Some(op) = api {
                let (bytes, stats) = export_with(&mut session, op, "file_base64", json!({}))?;
                write_file(path, &bytes)?;
                (bytes.len(), stats)
            } else if is_stl {
                write_stl(&mut session, path)?
            } else {
                let (bytes, stats) = if is_obj {
                    let shown = session.objects().iter().filter(|o| !o.hidden && o.curve().is_none()).count();
                    if shown == 0 && !session.objects().is_empty() {
                        let what = if only_curves(&session) { "only curves" } else { "every object is hidden" };
                        return Err(CliError::command(
                            "export",
                            format!("cannot write output: {what}; nothing to write to {path}"),
                        )
                        .hint(no_output_hint(&session)));
                    }
                    if shown > 1 {
                        eprintln!(
                        "note: {path} holds {shown} objects; importing an OBJ gives one merged object"
                    );
                    }
                    if session
                        .objects()
                        .iter()
                        .any(|o| !o.hidden && !o.modifiers.is_empty())
                    {
                        eprintln!(
                        "note: {path}: OBJ holds each object's own mesh (the cage); modifier stacks are not written (apply_modifier bakes them, or write .glb)"
                    );
                    }
                    let stats = session_stats(&mut session, true)?;
                    (crate::objwrite::write_obj(&session)?.into_bytes(), stats)
                } else {
                    export_glb(&mut session)?
                };
                write_file(path, &bytes)?;
                (bytes.len(), stats)
            };
            eprintln!("wrote {path} ({nbytes} bytes)");
            let (pk, bk) = if is_obj || is_stl || api.is_some() {
                ("out_path", "out_bytes")
            } else {
                ("glb_path", "glb_bytes")
            };
            extra.insert(pk.into(), json!(path));
            extra.insert(bk.into(), json!(nbytes));
            extra.insert("triangles".into(), stats["tris"].clone());
            extra.insert("vertices".into(), stats["vertices"].clone());
            extra.insert("bbox".into(), stats["bbox"].clone());
        }
        if let Some(path) = &a.preview {
            let mut opts = render::RenderOptions::default_preview();
            opts.wireframe = a.preview_wireframe;
            opts.highlight = a.preview_highlight;
            opts.materials = a.preview_materials;
            opts.style = a.preview_style;
            opts.depth_cue = a.preview_style == render::Style::Debug;
            // Hidden objects (set_visibility) are not exported, so not drawn.
            let names: Vec<String> = session
                .objects()
                .iter()
                .filter(|o| !o.hidden)
                .map(|o| o.name.clone())
                .collect();
            let png = render::render_session(&session, &names, &opts)?;
            write_file(path, &png.bytes)?;
            eprintln!("wrote {path} ({}x{})", png.width, png.height);
            if png.back_faces_visible > 0 {
                eprintln!(
                    "warning: {path}: {} visible back faces ({} px, {}): flipped normals or open geometry seen from inside",
                    png.back_faces_visible,
                    png.back_face_pixels,
                    if opts.style == render::Style::Debug {
                        "magenta hatch"
                    } else {
                        "not drawn in --style beauty; debug hatches them"
                    }
                );
            }
            for w in &png.warnings {
                eprintln!("warning: {path}: {w}");
            }
            let mut pv = json!({"path": path, "width": png.width, "height": png.height,
                "shading": opts.shading.name(), "angle_deg": opts.shading.angle_deg(),
                "highlight": opts.highlight, "wireframe": opts.wireframe,
                "depth_cue": opts.depth_cue, "materials": opts.materials,
                "style": opts.style.name()});
            if let Some(o) = pv.as_object_mut() {
                o.extend(png.back_faces_json());
                if !png.warnings.is_empty() {
                    o.insert("warnings".into(), json!(png.warnings));
                }
            }
            extra.insert("preview_path".into(), json!(path));
            extra.insert("preview".into(), pv);
        }
        if let Some(f) = &sfile {
            if f.grown() || a.max_faces.is_some() || a.max_total_faces.is_some() {
                let saved = f.save(a.session_backup).map_err(|mut e| {
                    e.body.insert("session_saved".into(), json!(false));
                    e
                })?;
                session_format = Some(saved.version);
                if let Some(b) = saved.backup {
                    eprintln!("kept {b} (the session in its older format)");
                    extra.insert("session_backup".into(), json!(b));
                }
                if !brief_reply {
                    extra.insert("session".into(), json!(f.path));
                }
            } else if f.existed() {
                // Nothing to add: the file stays as it is.
                if !brief_reply {
                    extra.insert("session".into(), json!(f.path));
                }
            } else {
                eprintln!(
                    "note: session '{}' does not exist and nothing was logged, so it was not created (create it with a state-changing command such as create_primitive)",
                    f.path
                );
                if !brief_reply {
                    extra.insert("session".into(), json!(f.path));
                }
                extra.insert("session_saved".into(), json!(false));
            }
        }
    }
    let of_all = |c: &Value| c["op"] == "query" && c.get("object").is_none_or(Value::is_null);
    if let Some(n) = session_format.filter(|_| cmds.iter().any(of_all)) {
        extra.insert("session_format".into(), json!(n));
    }
    let results: Vec<Value> = match reply.get("results") {
        Some(Value::Array(r)) => r.clone(),
        _ => reply.get("result").cloned().into_iter().collect(),
    };
    for (i, r) in results.iter().enumerate() {
        if r.get("truncated").is_some() {
            continue;
        }
        let i = r.get("index").and_then(Value::as_u64).unwrap_or(i as u64);
        eprintln!("[{i}] {}", summarize(r));
    }
    if let Some(n) = reply.get("applied").and_then(Value::as_u64) {
        let shown = results.iter().filter(|r| r.get("index").is_some()).count() as u64;
        eprintln!(
            "{n} commands applied; {} lines that only echo the request left out (--full shows every line)",
            n.saturating_sub(shown)
        );
    }
    if let Value::Object(m) = &mut reply {
        m.extend(extra);
    }
    if brief_reply {
        lean_reply(&mut reply);
    }
    Ok(Out {
        json: reply,
        text: String::new(),
    })
}

fn join_strs(v: &Value) -> String {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

/// `name` in the directory of the file at `path`.
fn beside(path: &str, name: &str) -> String {
    let at = path.rfind(['/', '\\']).map_or(0, |i| i + 1);
    format!("{}{name}", &path[..at])
}

/// `run --out`: .glb (everything, triangles), .obj (polygons kept, no
/// skin), .ply (polygons, colours), .3mf (printing) or .stl (binary,
/// triangles only).
pub fn check_out_path(p: &str) -> CliResult<()> {
    let l = p.to_ascii_lowercase();
    if [".glb", ".obj", ".ply", ".3mf", ".stl"]
        .iter()
        .any(|e| l.ends_with(e))
    {
        Ok(())
    } else {
        Err(CliError::usage(format!("--out '{p}': unsupported output type"))
            .hint(format!("use .glb (binary glTF; triangles, skins), .obj (keeps quads for further editing), .ply (quads and vertex colours), .3mf (3D printing) or .stl (binary STL for printing/CAD), e.g. --out {}.glb", load::stem(p))))
    }
}

pub fn check_glb_path(p: &str) -> CliResult<()> {
    if p.to_ascii_lowercase().ends_with(".glb") {
        Ok(())
    } else {
        Err(
            CliError::usage(format!("--out '{p}': meshforge writes binary glTF only")).hint(
                format!(
                    "name the output with a .glb extension, e.g. --out {}.glb",
                    load::stem(p)
                ),
            ),
        )
    }
}

/// Triangles, vertices and bounding box over every visible object (hidden
/// ones, `set_visibility`, are not written), from `query`
/// (`{"tris","vertices","bbox"}` like the export stats). `cage`: the boxes
/// of the objects' own meshes (what an OBJ holds) instead of their
/// evaluated modifier stacks.
fn session_stats(session: &mut Session, cage: bool) -> CliResult<Value> {
    let names: Vec<String> = session
        .objects()
        .iter()
        .filter(|o| !o.hidden)
        .map(|o| o.name.clone())
        .collect();
    let (mut tris, mut verts) = (0u64, 0u64);
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for n in names {
        let q = apply_reply(
            session,
            &json!({"op":"query","object":n,"include":["counts","bbox"]}),
        )?;
        let q = &q["result"]["query"];
        tris += q["counts"]["triangles"].as_u64().unwrap_or(0);
        verts += q["counts"]["vertices"].as_u64().unwrap_or(0);
        let b = if cage && !q["cage_bbox"].is_null() {
            &q["cage_bbox"]
        } else {
            &q["bbox"]
        };
        if let (Some(mn), Some(mx)) = (b["min"].as_array(), b["max"].as_array()) {
            for k in 0..3 {
                lo[k] = lo[k].min(mn[k].as_f64().unwrap_or(0.0));
                hi[k] = hi[k].max(mx[k].as_f64().unwrap_or(0.0));
            }
        }
    }
    let bbox = if lo[0].is_finite() {
        let c: Vec<f64> = (0..3).map(|k| (lo[k] + hi[k]) * 0.5).collect();
        let s: Vec<f64> = (0..3).map(|k| hi[k] - lo[k]).collect();
        json!({"min": lo, "max": hi, "center": c, "size": s})
    } else {
        Value::Null
    };
    Ok(json!({"tris": tris, "vertices": verts, "bbox": bbox}))
}

/// Exports every visible session object through the API's `export_glb` (default
/// normals). Returns the bytes and the export's `stats`.
pub fn export_glb(session: &mut Session) -> CliResult<(Vec<u8>, Value)> {
    export_with(session, "export_glb", "glb_base64", json!({}))
}

/// One object as a binary glTF, hidden or not.
pub fn export_object(session: &mut Session, name: &str) -> CliResult<Vec<u8>> {
    let only = json!({"objects": [name], "include_hidden": true});
    Ok(export_with(session, "export_glb", "glb_base64", only)?.0)
}

/// Runs export `op` with `fields`: the bytes under `key` and the stats.
fn export_with(
    session: &mut Session,
    op: &str,
    key: &str,
    fields: Value,
) -> CliResult<(Vec<u8>, Value)> {
    let mut cmd = fields;
    cmd["op"] = json!(op);
    cmd["reply"] = json!("full");
    let reply: Value = serde_json::from_str(&session.apply_json(&cmd.to_string()))
        .map_err(|e| CliError::command("internal", format!("unreadable API reply: {e}")))?;
    if reply["ok"] != json!(true) {
        let msg = reply["error"]["message"]
            .as_str()
            .unwrap_or("export failed")
            .to_string();
        if reply["error"]["code"] == "budget_exceeded" {
            return Err(CliError::command(
                "budget_exceeded",
                format!("cannot write output: {msg}"),
            )
            .hint(
                reply["error"]["hint"]
                    .as_str()
                    .unwrap_or("export fewer objects"),
            ));
        }
        return Err(
            CliError::command("export", format!("cannot write output: {msg}"))
                .hint(no_output_hint(session)),
        );
    }
    let s = reply["result"][key].as_str().unwrap_or("");
    let bytes = b64::decode(s)
        .ok_or_else(|| CliError::command("internal", format!("{op} returned invalid base64")))?;
    Ok((bytes, reply["result"]["stats"].clone()))
}

/// Every visible object is a curve, and there is one.
fn only_curves(session: &Session) -> bool {
    let mut shown = session.objects().iter().filter(|o| !o.hidden).peekable();
    shown.peek().is_some() && shown.all(|o| o.curve().is_some())
}

/// Why `--out` has nothing to write: an empty session, or every object
/// hidden (`set_visibility`).
fn no_output_hint(session: &Session) -> String {
    if only_curves(session) {
        "curves have no faces; {\"op\":\"curve_to_mesh\",\"object\":\"NAME\",\"bevel_depth\":0.05} makes a tube along one".into()
    } else if !session.objects().is_empty() && session.objects().iter().all(|o| o.hidden) {
        "every object is hidden (set_visibility); show one with {\"op\":\"set_visibility\",\"object\":\"NAME\",\"hidden\":false}, or export them with {\"op\":\"export_glb\",\"include_hidden\":true,\"path\":\"out.glb\"}".into()
    } else {
        "the session has no objects to export; load one with --in or create one with create_primitive".into()
    }
}

/// Writes every visible session object (hidden ones, `set_visibility`, are
/// left out; modifiers applied, bind pose) as one binary STL at `path`,
/// streamed: the same bytes and stats as the API's `export_stl`, without
/// holding the file (or its base64) in memory. Returns the bytes written
/// and the stats.
fn write_stl(session: &mut Session, path: &str) -> CliResult<(usize, Value)> {
    if session.objects().iter().all(|o| o.hidden || o.curve().is_some()) {
        // The API's error, with the hint for a session with nothing to write.
        export_stl(session)?;
    }
    let shown: Vec<&meshforge::command::SessionObject> = session
        .objects()
        .iter()
        .filter(|o| !o.hidden && !o.is_node_only() && o.curve().is_none())
        .map(|o| &**o)
        .collect();
    // Linked duplicates and instances: built from the mesh stored once.
    let names: Vec<&str> = shown.iter().map(|o| o.name.as_str()).collect();
    session
        .check_copies("export_stl", &names)
        .map_err(api_error)?;
    let built: Vec<_> = shown
        .iter()
        .map(|o| o.world_mesh("export_stl", u64::MAX))
        .collect::<Result<_, _>>()
        .map_err(api_error)?;
    // The evaluated stacks read in place (no mesh built for them).
    let evaluated: Vec<Option<meshforge::modifiers::EvaluationView>> = shown
        .iter()
        .map(|o| (!o.modifiers.is_empty()).then(|| o.evaluated_view()))
        .collect();
    let meshes: Vec<meshforge::MeshView> = built
        .iter()
        .zip(&evaluated)
        .map(|(m, e)| {
            e.as_ref()
                .map_or(meshforge::MeshView::of(m), |v| v.mesh_view())
        })
        .collect();
    let tops: Vec<&meshforge::Mesh> = meshes.iter().map(|v| v.topology()).collect();
    // Refuse before the output file is created (or truncated); same wording
    // as the API path's error.
    let n = meshforge::io::stl::stl_triangles_checked(&tops).map_err(|e| {
        let fix = match e {
            meshforge::io::stl::StlError::TooLarge { .. } => {
                "export fewer objects or decimate them"
            }
            _ => "validate the objects (query with include [\"validate\"]) and rebuild the bad one",
        };
        CliError::command(
            "export",
            format!("cannot write output: export failed: {e}; {fix}"),
        )
        .hint(fix)
    })?;
    let nbytes = write_file_with(path, |f| {
        meshforge::io::stl::export_stl_views_to(&meshes, false, f)
    })?;
    let mut bbox: Option<meshforge::Aabb> = None;
    let mut vertices = 0;
    for m in &meshes {
        vertices += m.num_vertices();
        if let Some(b) = m.bounding_box() {
            bbox = Some(match bbox {
                None => b,
                Some(a) => meshforge::Aabb {
                    min: std::array::from_fn(|k| a.min[k].min(b.min[k])),
                    max: std::array::from_fn(|k| a.max[k].max(b.max[k])),
                },
            });
        }
    }
    let bbox = bbox.map_or(
        Value::Null,
        |b| json!({"min": b.min, "max": b.max, "center": b.center(), "size": b.size()}),
    );
    Ok((
        nbytes,
        json!({"tris": n, "vertices": vertices, "bbox": bbox}),
    ))
}

/// Exports every visible session object through the API's `export_stl`. Returns
/// the bytes and the export's `stats`.
pub fn export_stl(session: &mut Session) -> CliResult<(Vec<u8>, Value)> {
    export_with(session, "export_stl", "stl_base64", json!({}))
}

pub fn api_failure(
    reply: Value,
    cmds: &Value,
    lone: bool,
    ctx: &dyn HintEnv,
    full: bool,
) -> CliError {
    let err = reply["error"].clone();
    let code = err["code"].as_str().unwrap_or("error").to_string();
    let api_msg = err["message"]
        .as_str()
        .unwrap_or("command failed")
        .to_string();
    let (failed_cmd, prefix) = meshforge::command::hints::failed_command(
        cmds,
        reply.get("failed_index").and_then(Value::as_u64),
        lone,
    );
    let hint = hints::for_api_error(&err, failed_cmd, ctx);
    let mut e = CliError::command(&code, format!("{prefix}{api_msg}")).hint(hint);
    let mut err = err;
    if let Value::Object(m) = &mut err {
        meshforge::command::hints::slim_error(m);
    }
    if let Value::Object(m) = &err {
        for (k, v) in m {
            if k != "message" && k != "code" {
                e.fields.insert(k.clone(), v.clone());
            }
        }
    }
    let mut body = Map::new();
    // The CLI saves nothing on failure, so what ran before the failing
    // command is gone: its lines, `applied` and `objects` are not news.
    // `--full` keeps them (and every field).
    if full {
        for k in ["objects", "applied", "redo"] {
            if let Some(v) = reply.get(k) {
                body.insert(k.into(), v.clone());
            }
        }
        if let Some(r) = reply.get("results") {
            let mut r = r.clone();
            elide_base64(&mut r);
            body.insert("results".into(), r);
        }
    }
    if let Some(i) = reply.get("failed_index").filter(|_| failed_cmd.is_some()) {
        body.insert("failed_index".into(), i.clone());
        body.insert(
            "note".into(),
            json!(format!(
                "nothing was saved; fix command {i} and resend the whole batch"
            )),
        );
    }
    e.body = Box::new(body);
    e
}

/// Brief replies on stdout carry only what an agent reads: an empty
/// `results` list (every line was an echo) is dropped, and an object
/// summary leaves out `boundary_loops` when it is 0 (closed): only open
/// objects list it. An object a scene-wide `query` (`objects` "*" or a
/// list) already shows is not described twice: its summary entry drops
/// every field the query's row gives with the same value (`bbox`, `tris`,
/// `shells`), and an entry left with only its name is dropped (no
/// `objects` key when none is left). `--full` keeps everything; the
/// library's and the wasm runtime's replies are unchanged.
fn lean_reply(reply: &mut Value) {
    let Value::Object(m) = reply else {
        return;
    };
    if m.get("results")
        .and_then(Value::as_array)
        .is_some_and(|a| a.is_empty())
    {
        m.remove("results");
    }
    // Scene-table rows by name; a later query's row wins (the summary is
    // the state at the end of the call).
    let mut rows: Vec<Map<String, Value>> = Vec::new();
    let lines: Vec<&Value> = match (m.get("results"), m.get("result")) {
        (Some(Value::Array(r)), _) => r.iter().collect(),
        (_, Some(r)) => vec![r],
        _ => Vec::new(),
    };
    for l in lines {
        for row in l["query"]["scene"].as_array().into_iter().flatten() {
            if let Some(r) = row.as_object().filter(|r| r.get("name").is_some()) {
                rows.retain(|x| x.get("name") != r.get("name"));
                rows.push(r.clone());
            }
        }
    }
    if let Some(objs) = m.get_mut("objects").and_then(Value::as_array_mut) {
        for o in objs.iter_mut().filter_map(Value::as_object_mut) {
            if o.get("boundary_loops") == Some(&json!(0)) {
                o.remove("boundary_loops");
            }
            let Some(row) = rows.iter().find(|r| r.get("name") == o.get("name")) else {
                continue;
            };
            o.retain(|k, v| k == "name" || row.get(k) != Some(v));
        }
        objs.retain(|o| {
            o.as_object()
                .is_none_or(|o| o.len() > 1 || o.get("name").is_none())
        });
        if objs.is_empty() {
            m.remove("objects");
        }
    }
}
