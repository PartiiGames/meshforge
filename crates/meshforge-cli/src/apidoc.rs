//! What the command API supports, discovered rather than hard-coded:
//!
//! * the op list is `meshforge::command::ALL_OPS`;
//! * each op's fields come from the API's own deserializer (an unknown-field
//!   probe makes serde list the fields it accepts);
//! * descriptions and examples come from `docs/command-api.md`, compiled in
//!   (packed: `scripts/pack-docs.sh`).
//!
//! New ops added to `Session` therefore show up here without touching the CLI.

use meshforge::command::{Command, ALL_OPS};
use serde_json::{json, Value};
use std::sync::LazyLock;

/// The command API reference, unpacked on first use. (A test unpacks the
/// file too, so a program with a damaged one is not released.)
static DOC: LazyLock<String> = LazyLock::new(|| {
    let packed = include_bytes!("../command-api.md.z");
    let text = miniz_oxide::inflate::decompress_to_vec_zlib(packed)
        // (The error itself holds all that was unpacked.)
        .map_err(|e| e.status)
        .expect("command-api.md.z unpacks: scripts/pack-docs.sh makes it");
    String::from_utf8(text).expect("command-api.md is UTF-8")
});

#[derive(Clone, Debug)]
pub struct OpDoc {
    pub op: String,
    /// First paragraph of the docs section.
    pub summary: String,
    /// Full prose of the docs section (markdown, code blocks removed).
    pub description: String,
    /// Complete example commands (compact JSON).
    pub examples: Vec<String>,
}

/// Removes whitespace outside strings, keeping the docs' key order.
pub fn minify(json: &str) -> String {
    let (mut out, mut in_str, mut esc) = (String::with_capacity(json.len()), false, false);
    for c in json.chars() {
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if !c.is_whitespace() {
            out.push(c);
        }
    }
    out
}

struct Section {
    heading: String,
    prose: Vec<String>,
    code: Vec<String>,
}

fn sections() -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    let mut in_code = false;
    let mut code_is_json = false;
    let mut buf = String::new();
    for line in DOC.lines() {
        if let Some(fence) = line.strip_prefix("```") {
            if in_code {
                if code_is_json {
                    if let Some(s) = out.last_mut() {
                        s.code.push(std::mem::take(&mut buf));
                    }
                }
                buf.clear();
                in_code = false;
            } else {
                in_code = true;
                code_is_json = fence.trim() == "json";
            }
            continue;
        }
        if in_code {
            buf.push_str(line);
            buf.push('\n');
            continue;
        }
        if line.starts_with("## ") || line.starts_with("### ") {
            out.push(Section {
                heading: line.trim_start_matches('#').trim().to_string(),
                prose: Vec::new(),
                code: Vec::new(),
            });
            continue;
        }
        if let Some(s) = out.last_mut() {
            s.prose.push(line.to_string());
        }
    }
    out
}

fn heading_ops(h: &str) -> Vec<String> {
    h.split('/')
        .map(|s| s.trim().trim_matches('`').to_string())
        .collect()
}

/// Every op with its docs. Ops without a docs section still appear (with
/// their fields from the deserializer), so a freshly added op is listed.
pub fn ops() -> Vec<OpDoc> {
    let secs = sections();
    ALL_OPS
        .iter()
        .map(|&op| {
            let sec = secs
                .iter()
                .find(|s| heading_ops(&s.heading).iter().any(|h| h == op));
            let (summary, description, examples) = match sec {
                None => (
                    "(not documented in docs/command-api.md yet)".to_string(),
                    String::new(),
                    Vec::new(),
                ),
                Some(s) => {
                    let text = s.prose.join("\n").trim().to_string();
                    let summary = text
                        .split("\n\n")
                        .find(|p| !p.trim().is_empty() && !p.trim_start().starts_with('|'))
                        .unwrap_or("")
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let examples = s
                        .code
                        .iter()
                        .filter_map(|c| serde_json::from_str::<Value>(c).ok().map(|v| (v, c)))
                        .filter(|(v, _)| v.get("op").and_then(Value::as_str) == Some(op))
                        .map(|(_, c)| minify(c))
                        .collect();
                    (summary, text, examples)
                }
            };
            OpDoc {
                op: op.to_string(),
                summary,
                description,
                examples,
            }
        })
        .collect()
}

/// A batch example from the docs (`## Batches`), if present.
pub fn batch_example() -> Option<Value> {
    sections()
        .into_iter()
        .filter(|s| s.heading.eq_ignore_ascii_case("batches"))
        .flat_map(|s| s.code)
        .find_map(|c| serde_json::from_str::<Value>(&c).ok())
}

pub use meshforge::command::hints::{expected_names, nearest};

/// Fields `op` accepts, asked from the API's deserializer.
pub fn fields_of(op: &str) -> Option<Vec<String>> {
    let probe = json!({"op": op, "__meshforge_cli_probe__": 0});
    match Command::from_json(&probe) {
        Ok(_) => Some(Vec::new()),
        Err(e) => {
            let m = e.to_string();
            if m.contains("unknown variant") {
                None
            } else if m.contains("there are no fields") {
                Some(Vec::new())
            } else {
                Some(expected_names(&m))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_op_has_fields_and_most_have_examples() {
        let ops = ops();
        assert_eq!(ops.len(), ALL_OPS.len());
        let ex = ops.iter().find(|o| o.op == "extrude").unwrap();
        let fields = fields_of("extrude").unwrap();
        assert!(fields.contains(&"distance".to_string()), "{fields:?}");
        assert!(!ex.examples.is_empty());
        let undo = ops.iter().find(|o| o.op == "undo").unwrap();
        assert!(!undo.examples.is_empty());
    }
}
