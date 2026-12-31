//! `meshforge ops`: the command API, from the core's schema
//! (`meshforge::command::schema`: typed fields, defaults, ranges, enums,
//! selector keys, error codes) plus the prose and examples of
//! docs/command-api.md (see apidoc.rs).

use crate::apidoc;
use crate::error::{CliError, CliResult};
use crate::Out;
use meshforge::command::{schema, ALL_OPS};
use serde_json::{json, Value};

/// Error codes the CLI adds to the API's (files, usage, session files, the
/// skinning subcommands). The CLI also uses the core's `parse` (malformed
/// JSON: with line, column, snippet), `export` and `internal`.
const CLI_ERROR_CODES: &[(&str, &str)] = &[
    (
        "usage",
        "the command line is wrong (exit 2): unknown flag, bad value, wrong output extension",
    ),
    (
        "io",
        "a file could not be read, decoded or written; hint says what to check",
    ),
    (
        "session_replay",
        "a .mfs session file could not be replayed by this meshforge version",
    ),
    (
        "session_changed",
        "the --session file was saved, made or removed while this call ran; nothing was saved, run it again",
    ),
    (
        "session_busy",
        "another call was working on the --session file for 30 seconds; nothing was run, try again",
    ),
    (
        "empty",
        "nothing to render or export: the session has no faces / objects",
    ),
    (
        "invalid",
        "validate: the file has errors (problems with severity error)",
    ),
    ("no_skeleton", "weights: the skeleton file has no glTF skin"),
    ("not_skinned", "transfer: the source has no skinned mesh"),
    (
        "weights_failed",
        "weights / transfer: the solver refused the input; message says why",
    ),
];

fn docs_examples(d: &apidoc::OpDoc) -> Vec<Value> {
    d.examples
        .iter()
        .filter_map(|e| serde_json::from_str::<Value>(e).ok())
        .collect()
}

/// One op as JSON: the core schema entry (`op`, `summary`, typed `fields`,
/// `example`) plus every example from the docs.
fn op_entry(op: &str, docs: Option<&apidoc::OpDoc>, detail: bool) -> Value {
    let mut v = match schema::op_spec(op) {
        Some(spec) => schema::op_json(spec),
        // An op without a schema entry (the core's tests forbid this; kept
        // so a stale build still lists it): field names from the parser.
        None => json!({"op": op, "summary": docs.map_or("", |d| d.summary.as_str()),
            "fields": apidoc::fields_of(op).unwrap_or_default().iter()
                .map(|f| json!({"name": f, "type": "?", "required": false})).collect::<Vec<_>>()}),
    };
    if let Some(d) = docs {
        v["examples"] = json!(docs_examples(d));
        if detail {
            v["description"] = json!(d.description);
        }
    }
    if op == "select" {
        v["selector"] = schema::selector_schema();
    }
    if v["fields"]
        .as_array()
        .is_some_and(|f| f.iter().any(|f| f["type"] == "edge_selector"))
    {
        v["edge_selector"] = schema::edge_selector_schema();
    }
    let uses_modifiers = v["fields"].as_array().is_some_and(|f| {
        f.iter().any(|f| {
            f["type"]
                .as_str()
                .is_some_and(|t| t.starts_with("modifier"))
        })
    });
    if uses_modifiers {
        v["modifier"] = schema::modifier_schema();
    }
    if v["fields"].as_array().is_some_and(|f| {
        f.iter().any(|f| {
            f["type"]
                .as_str()
                .is_some_and(|t| t.starts_with("constraint"))
        })
    }) {
        v["constraint"] = schema::constraint_schema();
    }
    v
}

fn error_codes() -> Vec<Value> {
    let mut codes: Vec<Value> = schema::error_codes()
        .as_array()
        .cloned()
        .unwrap_or_default();
    for (c, m) in CLI_ERROR_CODES {
        debug_assert!(!codes.iter().any(|x| x["code"] == *c), "{c} is a core code");
        codes.push(json!({"code": c, "meaning": m, "source": "cli"}));
    }
    codes
}

fn field_text(f: &Value) -> String {
    let mut t = format!(
        "{}{}: {}",
        f["name"].as_str().unwrap_or("?"),
        if f["required"] == json!(true) {
            ""
        } else {
            "?"
        },
        f["type"].as_str().unwrap_or("?")
    );
    if let Some(e) = f["enum"].as_array() {
        let e: Vec<&str> = e.iter().filter_map(Value::as_str).collect();
        t.push_str(&format!(" ({})", e.join("|")));
    }
    if let Some(r) = f["range"].as_object() {
        let lo = r.get("min").map(|x| {
            if r.get("min_exclusive") == Some(&json!(true)) {
                format!(">{x}")
            } else {
                format!(">={x}")
            }
        });
        let s = match (lo, r.get("max")) {
            (Some(_), Some(hi)) if r.get("min_exclusive").is_none() => {
                format!("{}..={hi}", r["min"])
            }
            (Some(l), Some(hi)) => format!("{l}, <={hi}"),
            (Some(l), None) => l,
            (None, Some(hi)) => format!("<={hi}"),
            (None, None) => String::new(),
        };
        if !s.is_empty() {
            t.push_str(&format!(" [{s}]"));
        }
    }
    if let Some(d) = f.get("default") {
        t.push_str(&format!(" = {d}"));
    }
    t
}

fn op_text(v: &Value, detail: bool) -> String {
    let mut t = format!(
        "{}\n  {}\n",
        v["op"].as_str().unwrap_or("?"),
        v["summary"].as_str().unwrap_or("")
    );
    let fields = v["fields"].as_array().cloned().unwrap_or_default();
    if detail {
        for f in &fields {
            t.push_str(&format!("    {}\n", field_text(f)));
            if let Some(d) = f["doc"].as_str() {
                t.push_str(&format!("        {d}\n"));
            }
            for c in f["fields"].as_array().into_iter().flatten() {
                t.push_str(&format!("        .{}\n", field_text(c)));
            }
        }
    } else if !fields.is_empty() {
        let names: Vec<String> = fields.iter().map(field_text).collect();
        t.push_str(&format!("  fields: {}\n", names.join(", ")));
    }
    if !v["example"].is_null() {
        t.push_str(&format!("  e.g. {}\n", v["example"]));
    }
    t
}

/// Groups for the `meshforge ops` index (presentation only: an op missing
/// here is listed under "other", so a new op always shows up).
const INDEX_GROUPS: &[(&str, &[&str])] = &[
    (
        "make",
        &[
            "create_primitive",
            "revolve",
            "loft",
            "sweep",
            "pipe",
            "helix",
            "thread",
            "create_text",
            "curve_create",
            "curve_edit",
            "curve_to_mesh",
            "load_font",
            "duplicate",
            "join",
            "delete_object",
            "rename_object",
            "set_visibility",
        ],
    ),
    (
        "scene",
        &[
            "parent",
            "unparent",
            "add_empty",
            "set_transform",
            "set_origin",
            "collection",
            "make_single_user",
            "set_linked_edit",
            "scatter",
            "set_camera",
            "set_light",
        ],
    ),
    (
        "edit",
        &[
            "select",
            "transform",
            "extrude",
            "inset",
            "bevel",
            "loop_cut",
            "subdivide",
            "mirror",
            "array",
            "solidify",
            "boolean",
            "displace",
            "delete_faces",
            "merge_by_distance",
            "bisect",
            "bridge",
            "fill",
            "grid_fill",
            "dissolve",
            "limited_dissolve",
            "edge_slide",
            "vertex_slide",
            "smooth",
            "separate",
            "triangulate",
            "tris_to_quads",
            "symmetrize",
            "convex_hull",
            "remesh",
            "skin_mesh",
            "spin",
            "screw",
            "decimate",
            "shade_smooth",
            "shade_flat",
            "shade_auto_smooth",
            "mark_sharp",
            "clear_sharp",
            "weighted_normals",
            "recalculate_normals",
            "flip_normals",
            "set_normals",
            "uv_unwrap",
            "mark_seam",
            "uv_pin",
            "uv_relax",
            "uv_lightmap",
            "uv_stitch",
            "uv_align",
            "uv_texel",
            "uv_udim",
            "set_material",
            "load_image",
            "bake_ao",
            "bake_normal",
            "bake_curvature",
            "bake_thickness",
            "bake_lightmap",
            "paint_vertex_colors",
            "tag",
            "untag",
        ],
    ),
    ("place", &["place", "align", "check_contacts"]),
    (
        "rig",
        &[
            "create_skeleton",
            "auto_weights",
            "transfer_weights",
            "pose",
            "weights_normalize",
            "weights_limit",
            "weights_clean",
            "weights_adjust",
            "weights_mirror",
            "weights_smooth",
            "vertex_group_add",
            "vertex_group_rename",
            "vertex_group_remove",
            "vertex_group_assign",
            "vertex_group_remove_from",
        ],
    ),
    (
        "anim",
        &[
            "shape_key_add",
            "shape_key_set",
            "shape_key_apply",
            "shape_key_remove",
            "shape_key_mirror",
            "keyframe",
            "sample_action",
            "delete_action",
            "constraint_add",
            "constraint_set",
            "constraint_remove",
            "constraint_bake",
        ],
    ),
    (
        "modifiers",
        &[
            "add_modifier",
            "set_modifier",
            "set_modifiers",
            "remove_modifier",
            "move_modifier",
            "apply_modifier",
        ],
    ),
    (
        "session",
        &[
            "query",
            "undo",
            "redo",
            "checkpoint",
            "restore",
            "list_checkpoints",
            "drop_checkpoint",
            "set_limits",
        ],
    ),
    (
        "files",
        &[
            "import_gltf",
            "import_obj",
            "import_stl",
            "import_ply",
            "export_glb",
            "export_stl",
            "export_obj",
            "export_ply",
            "export_3mf",
        ],
    ),
];

/// The usage line of the index.
const INDEX_USAGE: &str = "ops OP.. --sig --all --help";

/// `(group, ops)` for every op in [`ALL_OPS`], in [`INDEX_GROUPS`] order;
/// ops no group names come last under "other".
fn index_groups() -> Vec<(&'static str, Vec<&'static str>)> {
    let mut out: Vec<(&str, Vec<&str>)> = INDEX_GROUPS
        .iter()
        .map(|(g, ops)| {
            (
                *g,
                ops.iter()
                    .copied()
                    .filter(|o| ALL_OPS.contains(o))
                    .collect(),
            )
        })
        .collect();
    let other: Vec<&str> = ALL_OPS
        .iter()
        .copied()
        .filter(|o| !INDEX_GROUPS.iter().any(|(_, g)| g.contains(o)))
        .collect();
    if !other.is_empty() {
        out.push(("other", other));
    }
    out
}

/// `meshforge ops` with no op: every op name, grouped, in about 1 KB.
fn index() -> Out {
    let groups = index_groups();
    let aliases: serde_json::Map<String, Value> = schema::OP_ALIASES
        .iter()
        .map(|(a, o)| (a.to_string(), json!(o)))
        .collect();
    let j = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "ops": groups.iter().map(|(g, o)| (g.to_string(), json!(o))).collect::<serde_json::Map<_, _>>(),
        "aliases": aliases,
        "usage": INDEX_USAGE,
    });
    let mut t = format!(
        "meshforge {} command API: {} ops. Run: meshforge apply -e '<json command or array>'\n",
        env!("CARGO_PKG_VERSION"),
        ALL_OPS.len()
    );
    for (g, ops) in &groups {
        t.push_str(&format!("{g}: {}\n", ops.join(", ")));
    }
    let al: Vec<String> = schema::OP_ALIASES
        .iter()
        .map(|(a, o)| format!("{a} = {o}"))
        .collect();
    t.push_str(&format!("aliases: {}\n{INDEX_USAGE}\n", al.join(", ")));
    Out { json: j, text: t }
}

/// One field as a signature item: `name?: type = default`; an enum shows
/// its values in place of the type, a nested object its keys.
fn sig_field(f: &schema::Field) -> String {
    let ty = if !f.enum_values.is_empty() {
        f.enum_values.join("|")
    } else if !f.children.is_empty() {
        let keys: Vec<String> = f
            .children
            .iter()
            .map(|c| format!("{}{}", c.name, if c.required { "" } else { "?" }))
            .collect();
        format!("{{{}}}", keys.join(","))
    } else {
        f.ty.to_string()
    };
    let mut t = format!("{}{}: {ty}", f.name, if f.required { "" } else { "?" });
    if let Some(d) = f.default {
        t.push_str(&format!(" = {d}"));
    }
    t
}

/// The keys of a selector, one item each: `key: type (+option = default)`.
fn sig_selector(keys: &[schema::SelectorKey]) -> String {
    keys.iter()
        .map(|k| {
            let mut t = format!("{}: {}", k.key, k.ty);
            if !k.options.is_empty() {
                let o: Vec<String> = k.options.iter().map(sig_field).collect();
                t.push_str(&format!(" (+{})", o.join(", +")));
            }
            t
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// One op as a signature: fields on one line, the example on the next
/// (plus the selector's keys for ops that take one).
fn signature(spec: &schema::OpSpec) -> (Value, String) {
    let fields: Vec<String> = spec.fields.iter().map(sig_field).collect();
    let sig = fields.join(", ");
    let example = serde_json::from_str::<Value>(spec.example).unwrap_or(Value::Null);
    let mut t = format!("{}: {sig}\n  e.g. {example}\n", spec.op);
    let mut j = json!({"op": spec.op, "sig": sig, "example": example});
    if spec.op == "select" {
        let s = sig_selector(schema::SELECTOR_KEYS);
        t.push_str(&format!("  select holds one of: {s}\n"));
        j["selector"] = json!(s);
    }
    if spec.fields.iter().any(|f| f.ty == "edge_selector") {
        let s = sig_selector(schema::EDGE_SELECTOR_KEYS);
        t.push_str(&format!("  edge_selector holds one of: {s}\n"));
        j["edge_selector"] = json!(s);
    }
    (j, t)
}

/// What an omitted field becomes when it has no plain default (the
/// schema's `default` is set only for plain values): `(name, note)` per
/// such field whose doc names a default. A doc with per-case defaults,
/// such as create_primitive's `radius` ("cylinder ... (default 0.5);
/// capsule ... (default 0.25)"), is kept whole; otherwise the note is the
/// sentence that starts with `Default` / `Defaults` (asset's `size` per
/// kind, thread's `depth`, query's `include`). `name` is left out: every
/// op names a new object after itself, made unique.
fn case_defaults(spec: &schema::OpSpec) -> Vec<(&'static str, String)> {
    spec.fields
        .iter()
        .filter(|f| f.default.is_none() && f.name != "name")
        .filter_map(|f| default_note(f.doc).map(|n| (f.name, n)))
        .collect()
}

/// The default a field doc names (see [`case_defaults`]), or `None`.
fn default_note(doc: &str) -> Option<String> {
    if doc.contains("(default ") {
        return Some(doc.to_string());
    }
    let start = ["Defaults:", "Default:", "Default "]
        .iter()
        .filter_map(|k| doc.find(k))
        .min()?;
    // The sentence from there: up to ". " or "; " outside brackets, or
    // the end of the doc.
    let rest = &doc[start..];
    let b = rest.as_bytes();
    let mut depth = 0i32;
    let mut end = rest.len();
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'.' | b';' if depth <= 0 && b.get(i + 1).is_none_or(|n| *n == b' ') => {
                end = if c == b'.' { i + 1 } else { i };
                break;
            }
            _ => {}
        }
    }
    Some(rest[..end].trim_end_matches(';').to_string())
}

/// The values of the op's `kind` field a field doc says it applies to
/// (`"chair: seat top ..."`, `"barrel, table: steps around ..."`): each
/// `;`- or `. `-separated clause that starts with kind names and a colon.
/// Empty when the op has no `kind` enum or the field is for every kind.
fn field_kinds(spec: &schema::OpSpec, f: &schema::Field) -> Vec<&'static str> {
    let Some(kind) = spec.fields.iter().find(|k| k.name == "kind") else {
        return Vec::new();
    };
    if kind.enum_values.is_empty() || f.name == "kind" {
        return Vec::new();
    }
    let mut out: Vec<&'static str> = Vec::new();
    for clause in f.doc.split("; ").flat_map(|c| c.split(". ")) {
        let Some((head, _)) = clause.split_once(':') else {
            continue;
        };
        let names: Vec<&str> = head.split(',').map(str::trim).collect();
        let found: Vec<&'static str> = names
            .iter()
            .filter_map(|n| kind.enum_values.iter().copied().find(|k| k == n))
            .collect();
        if found.len() == names.len() {
            for k in found {
                if !out.contains(&k) {
                    out.push(k);
                }
            }
        }
    }
    out
}

/// One op in short form (the default of `meshforge ops OP`): its summary,
/// the signature (fields, types, defaults; a kind-specific field names
/// its kinds, `seat_height?: number (chair)`), the defaults that are not
/// plain values, the selector keys when it takes one, and an example.
/// `--long` gives the full entry.
fn short(spec: &schema::OpSpec) -> (Value, String) {
    let (mut j, sig_text) = signature(spec);
    let sig = spec
        .fields
        .iter()
        .map(|f| {
            let kinds = field_kinds(spec, f);
            if kinds.is_empty() {
                sig_field(f)
            } else {
                format!("{} ({})", sig_field(f), kinds.join(","))
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    j["sig"] = json!(sig);
    j["summary"] = json!(spec.summary);
    let mut t = format!("{}: {}\n  fields: {sig}\n", spec.op, spec.summary);
    let cases = case_defaults(spec);
    if !cases.is_empty() {
        let mut m = serde_json::Map::new();
        for (name, note) in &cases {
            t.push_str(&format!("  {name}: {note}\n"));
            m.insert((*name).to_string(), json!(note));
        }
        j["defaults"] = Value::Object(m);
    }
    // The signature's other lines: example, selector keys.
    for l in sig_text.lines().skip(1) {
        t.push_str(l);
        t.push('\n');
    }
    // Key order for JSON readers: op, summary, sig, defaults, example, ...
    let mut o = serde_json::Map::new();
    for k in [
        "op",
        "summary",
        "sig",
        "defaults",
        "example",
        "selector",
        "edge_selector",
    ] {
        if let Some(v) = j.get(k) {
            o.insert(k.to_string(), v.clone());
        }
    }
    (Value::Object(o), t)
}

/// How `meshforge ops OP...` shows each op.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    /// One op: summary, signature, case defaults, example; several:
    /// signatures (the default).
    Short,
    /// The signature and example only (`--sig`).
    Sig,
    /// The full entry: every field's doc, prose, errors (`--long`).
    Long,
}

/// The canonical name of `name` (an op or one of its aliases), or a usage
/// error that suggests the nearest ops.
fn resolve(name: &str) -> CliResult<&'static str> {
    if let Some(&o) = ALL_OPS.iter().find(|&&o| o == name) {
        return Ok(o);
    }
    if let Some((_, o)) = schema::OP_ALIASES.iter().find(|(a, _)| *a == name) {
        return Ok(o);
    }
    Err(unknown_op(name))
}

/// The usage error for an op name that is not an op: a primitive's name
/// points to create_primitive; anything else gets the nearest ops.
fn unknown_op(name: &str) -> CliError {
    if let Some(h) = meshforge::command::hints::primitive_instead(name, None) {
        return CliError::usage(format!("unknown op '{name}'"))
            .hint(format!("{h} (more: 'meshforge ops create_primitive')"));
    }
    let near = apidoc::nearest(name, ALL_OPS.iter().copied(), 3);
    let mut h = format!("valid ops: {}", ALL_OPS.join(", "));
    if !near.is_empty() {
        h = format!("did you mean '{}'? {h}", near.join("' or '"));
    }
    CliError::usage(format!("unknown op '{name}'")).hint(h)
}

/// `meshforge ops [OP...] [--sig|--long] [--all]` (JSON format). One op
/// shows short (summary, signature, case defaults, example), several ops
/// as signatures, unless `detail` says otherwise; `--sig` without names
/// lists every op's signature.
pub fn commands(names: &[String], detail: Detail, all: bool) -> CliResult<Out> {
    let ops: Vec<&'static str> = names.iter().map(|n| resolve(n)).collect::<CliResult<_>>()?;
    let list: Vec<&str> = match (ops.is_empty(), detail) {
        (true, Detail::Sig) => ALL_OPS.to_vec(),
        (true, _) if all => return Ok(full_listing()),
        (true, _) => return Ok(index()),
        (false, Detail::Long) => {
            return Ok(match ops.as_slice() {
                [one] => op_detail(one),
                many => {
                    let outs: Vec<Out> = many.iter().map(|o| op_detail(o)).collect();
                    let text = outs
                        .iter()
                        .map(|o| o.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    Out {
                        json: json!({"commands": outs.into_iter().map(|o| o.json).collect::<Vec<_>>()}),
                        text,
                    }
                }
            })
        }
        (false, _) => ops,
    };
    let (mut js, mut t) = (Vec::new(), String::new());
    for o in &list {
        let Some(spec) = schema::op_spec(o) else {
            // No schema entry (the core's tests forbid this): the full entry.
            let d = op_detail(o);
            js.push(d.json);
            t.push_str(&d.text);
            continue;
        };
        // Several ops: signatures only (one line each); one op: short.
        let (j, s) = if detail == Detail::Sig || list.len() > 1 {
            signature(spec)
        } else {
            short(spec)
        };
        js.push(j);
        t.push_str(&s);
    }
    let more = match list.as_slice() {
        [one] => format!("meshforge ops {one} --long: every field's doc, errors, reply"),
        _ => "meshforge ops OP --long: every field's doc, errors, reply".to_string(),
    };
    t.push_str(&format!(
        "Fields: name?: optional, = default. More: {more}\n"
    ));
    Ok(Out {
        json: json!({"signatures": js, "more": more}),
        text: t,
    })
}

/// One op in full: typed fields with docs, selector keys, the docs'
/// prose and examples.
fn op_detail(name: &str) -> Out {
    let docs = apidoc::ops();
    let doc_of = |n: &str| docs.iter().find(|d| d.op == n);
    let j = op_entry(name, doc_of(name), true);
    let mut t = op_text(&j, true);
    for (key, title) in [
        ("selector", "selector (\"select\" holds exactly one key)"),
        (
            "edge_selector",
            "edge selector (\"select\" holds exactly one key)",
        ),
    ] {
        let Some(sel) = j[key].as_object() else {
            continue;
        };
        t.push_str(&format!("\n  {title}:\n"));
        for k in sel["exactly_one_of"].as_array().into_iter().flatten() {
            t.push_str(&format!(
                "    {}: {} — {}\n",
                k["key"].as_str().unwrap_or(""),
                k["type"].as_str().unwrap_or(""),
                k["doc"].as_str().unwrap_or("")
            ));
            for o in k["options"].as_array().into_iter().flatten() {
                t.push_str(&format!("        + {}\n", field_text(o)));
            }
        }
    }
    if let Some(d) = doc_of(name).filter(|d| !d.description.is_empty()) {
        t.push_str(&format!("\n{}\n", d.description));
    }
    t.push_str(&format!("\ntry: meshforge apply -e '{}'\n", j["example"]));
    Out { json: j, text: t }
}

/// `meshforge ops --all`: every op with its fields and examples, the
/// selector, modifier types, types, error codes and reply shapes.
fn full_listing() -> Out {
    let docs = apidoc::ops();
    let doc_of = |name: &str| docs.iter().find(|d| d.op == name);
    let list: Vec<Value> = ALL_OPS
        .iter()
        .map(|&o| op_entry(o, doc_of(o), false))
        .collect();
    let codes = error_codes();
    let core = schema::ops_schema();
    let j = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "commands": list,
        "selector": core["selector"],
        "edge_selector": core["edge_selector"],
        "modifier": core["modifier"],
        "constraint": core["constraint"],
        "types": core["types"],
        "batch_example": apidoc::batch_example(),
        "error_codes": codes,
        "reply_shape": {
            "single": {"ok": true, "result": {}},
            "batch": {"ok": true},
            "failure": {"ok": false, "error": {"code": "...", "message": "...", "hint": "..."}, "results": [], "failed_index": 0}
        }
    });
    let mut t = String::from("meshforge command API (JSON). Run a command with: meshforge apply -e '<json>'\nFields: name?: type (optional), [range], = default.\n\n");
    for v in &list {
        t.push_str(&op_text(v, false));
        t.push('\n');
    }
    t.push_str("error codes:\n");
    for c in &codes {
        t.push_str(&format!(
            "  {}: {}\n",
            c["code"].as_str().unwrap_or(""),
            c["meaning"].as_str().unwrap_or("")
        ));
    }
    t.push_str(
        "\nDetails: meshforge ops OP [OP...] (short; --long: in full); one line per op: meshforge ops --sig; machine-readable: meshforge ops --all\n",
    );
    Out { json: j, text: t }
}

/// `meshforge ops --format json-schema|gbnf`: the generated exports, printed
/// as they are (text output; no `ok` key is added).
pub fn export(format: &str, ops: &[String]) -> CliResult<Out> {
    let op = match ops {
        [] => None,
        [one] => Some(one.as_str()),
        _ => {
            return Err(CliError::usage(format!(
                "--format {format} takes at most one op, got {}",
                ops.len()
            ))
            .hint("ask for one op at a time, or none for the whole API"))
        }
    };
    use meshforge::command::schema_export as ex;
    let (json, text) = match (format, op) {
        ("json-schema", None) => {
            let v = ex::json_schema();
            let t = serde_json::to_string_pretty(&v).unwrap_or_default();
            (v, t)
        }
        ("json-schema", Some(name)) => {
            let spec = ex::available_ops()
                .find(|s| s.op == name)
                .ok_or_else(|| unknown_op(name))?;
            let v = ex::op_json_schema(spec);
            let t = serde_json::to_string_pretty(&v).unwrap_or_default();
            (v, t)
        }
        ("gbnf", None) => (Value::Null, ex::gbnf()),
        ("gbnf", Some(name)) => {
            return Err(CliError::usage(format!(
                "--format gbnf prints the whole grammar; drop the op '{name}'"
            ))
            .hint(format!(
                "the rule for it is {} in 'meshforge ops --format gbnf'",
                ex::gbnf_op_rule(name)
            )))
        }
        (f, _) => {
            return Err(CliError::usage(format!("unknown format '{f}'"))
                .hint("use json, json-schema or gbnf"))
        }
    };
    let mut text = text;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(Out { json, text })
}
