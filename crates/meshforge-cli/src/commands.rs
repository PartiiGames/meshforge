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

pub fn commands(op: Option<&str>) -> CliResult<Out> {
    let docs = apidoc::ops();
    let doc_of = |name: &str| docs.iter().find(|d| d.op == name);
    if let Some(name) = op {
        if !ALL_OPS.contains(&name) {
            let near = apidoc::nearest(name, ALL_OPS.iter().copied(), 3);
            let mut h = format!("valid ops: {}", ALL_OPS.join(", "));
            if !near.is_empty() {
                h = format!("did you mean '{}'? {h}", near.join("' or '"));
            }
            return Err(CliError::usage(format!("unknown op '{name}'")).hint(h));
        }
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
        return Ok(Out { json: j, text: t });
    }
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
        "types": core["types"],
        "batch_example": apidoc::batch_example(),
        "error_codes": codes,
        "reply_shape": {
            "single": {"ok": true, "result": {}},
            "batch": {"ok": true, "results": []},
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
        "\nDetails for one op: meshforge ops <op>. Machine-readable (default): meshforge ops\n",
    );
    Ok(Out { json: j, text: t })
}

/// `meshforge ops --format json-schema|gbnf`: the generated exports, printed
/// as they are (text output; no `ok` key is added).
pub fn export(format: &str, op: Option<&str>) -> CliResult<Out> {
    use meshforge::command::schema_export as ex;
    let unknown = |name: &str| {
        CliError::usage(format!("unknown op '{name}'"))
            .hint(format!("valid ops: {}", ALL_OPS.join(", ")))
    };
    let (json, text) = match (format, op) {
        ("json-schema", None) => {
            let v = ex::json_schema();
            let t = serde_json::to_string_pretty(&v).unwrap_or_default();
            (v, t)
        }
        ("json-schema", Some(name)) => {
            let spec = ex::available_ops()
                .find(|s| s.op == name)
                .ok_or_else(|| unknown(name))?;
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
