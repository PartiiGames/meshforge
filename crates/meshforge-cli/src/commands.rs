//! `meshforge commands`: the command API, discovered (see apidoc.rs).

use crate::apidoc;
use crate::error::{CliError, CliResult};
use crate::Out;
use meshforge::command::ALL_OPS;
use serde_json::{json, Value};

pub fn commands(op: Option<&str>) -> CliResult<Out> {
    let ops = apidoc::ops();
    if let Some(name) = op {
        let Some(d) = ops.iter().find(|d| d.op == name) else {
            let near = apidoc::nearest(name, ALL_OPS.iter().copied(), 3);
            let mut h = format!("valid ops: {}", ALL_OPS.join(", "));
            if !near.is_empty() {
                h = format!("did you mean '{}'? {h}", near.join("' or '"));
            }
            return Err(CliError::usage(format!("unknown op '{name}'")).hint(h));
        };
        let j = json!({"op": d.op, "fields": d.fields, "summary": d.summary, "description": d.description,
            "examples": d.examples.iter().filter_map(|e| serde_json::from_str::<Value>(e).ok()).collect::<Vec<_>>()});
        let mut t = format!(
            "{}\n  fields: {}\n\n{}\n",
            d.op,
            if d.fields.is_empty() {
                "(none)".into()
            } else {
                d.fields.join(", ")
            },
            d.description
        );
        if !d.examples.is_empty() {
            t.push_str("\nexamples:\n");
            for e in &d.examples {
                t.push_str(&format!("  {e}\n"));
            }
        }
        t.push_str(&format!(
            "\ntry: meshforge apply -e '{}' --in model.glb\n",
            d.examples
                .first()
                .map_or("{\"op\":\"query\"}", String::as_str)
        ));
        return Ok(Out { json: j, text: t });
    }
    let list: Vec<Value> = ops
        .iter()
        .map(|d| {
            json!({"op": d.op, "fields": d.fields, "summary": d.summary,
                "examples": d.examples.iter().filter_map(|e| serde_json::from_str::<Value>(e).ok()).collect::<Vec<_>>()})
        })
        .collect();
    let codes: Vec<Value> = apidoc::error_codes()
        .into_iter()
        .map(|(c, m)| json!({"code": c, "meaning": m}))
        .collect();
    let j = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "commands": list,
        "batch_example": apidoc::batch_example(),
        "error_codes": codes,
        "reply_shape": {
            "single": {"ok": true, "result": {}},
            "batch": {"ok": true, "results": []},
            "failure": {"ok": false, "error": {"code": "...", "message": "..."}, "results": [], "failed_index": 0}
        }
    });
    let mut t = String::from("meshforge command API (JSON). Run a command with: meshforge apply -e '<json>' --in model.glb\n\n");
    for d in &ops {
        t.push_str(&format!("{}\n  {}\n", d.op, d.summary));
        if !d.fields.is_empty() {
            t.push_str(&format!("  fields: {}\n", d.fields.join(", ")));
        }
        if let Some(e) = d.examples.first() {
            t.push_str(&format!("  e.g. {e}\n"));
        }
        t.push('\n');
    }
    t.push_str("Details for one op: meshforge commands <op>. Machine-readable: meshforge commands --json\n");
    Ok(Out { json: j, text: t })
}
