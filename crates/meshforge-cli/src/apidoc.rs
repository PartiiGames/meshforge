//! What the command API supports, discovered rather than hard-coded:
//!
//! * the op list is `meshforge::command::ALL_OPS`;
//! * each op's fields come from the API's own deserializer (an unknown-field
//!   probe makes serde list the fields it accepts);
//! * descriptions and examples come from `docs/command-api.md`, compiled in.
//!
//! New ops added to `Session` therefore show up here without touching the CLI.

use meshforge::command::{Command, ALL_OPS};
use serde_json::{json, Value};

/// The command API reference, compiled into the binary.
pub const DOC: &str = include_str!("../../../docs/command-api.md");

#[derive(Clone, Debug)]
pub struct OpDoc {
    pub op: String,
    /// First paragraph of the docs section.
    pub summary: String,
    /// Full prose of the docs section (markdown, code blocks removed).
    pub description: String,
    /// Complete example commands (compact JSON).
    pub examples: Vec<String>,
    /// Fields the op accepts besides `op` (from the deserializer).
    pub fields: Vec<String>,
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
                fields: fields_of(op).unwrap_or_default(),
            }
        })
        .collect()
}

pub fn op_doc(op: &str) -> Option<OpDoc> {
    ops().into_iter().find(|d| d.op == op)
}

/// A batch example from the docs (`## Batches`), if present.
pub fn batch_example() -> Option<Value> {
    sections()
        .into_iter()
        .filter(|s| s.heading.eq_ignore_ascii_case("batches"))
        .flat_map(|s| s.code)
        .find_map(|c| serde_json::from_str::<Value>(&c).ok())
}

/// The error code table from the docs: (code, meaning).
pub fn error_codes() -> Vec<(String, String)> {
    let secs = sections();
    let Some(s) = secs
        .iter()
        .find(|s| s.heading.eq_ignore_ascii_case("error codes"))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for l in &s.prose {
        let cells: Vec<&str> = l
            .trim()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() < 2 || cells[0].starts_with("---") || cells[0] == "code" {
            continue;
        }
        for code in cells[0].split(',') {
            let code = code.trim().trim_matches('`');
            if !code.is_empty() {
                out.push((code.to_string(), cells[1].to_string()));
            }
        }
    }
    out
}

/// Backticked names after "expected" in a serde error message.
pub fn expected_names(msg: &str) -> Vec<String> {
    let Some(i) = msg.find("expected") else {
        return Vec::new();
    };
    msg[i..]
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// The first backticked name in a serde message (`unknown field `x`` -> x).
pub fn first_backticked(msg: &str) -> Option<String> {
    msg.split('`').nth(1).map(str::to_string)
}

/// Fields `op` accepts, asked from the API's deserializer.
pub fn fields_of(op: &str) -> Option<Vec<String>> {
    let probe = json!({"op": op, "__meshforge_cli_probe__": 0});
    match serde_json::from_value::<Command>(probe) {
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

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, &cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != cb);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Up to `max` candidates closest to `name` (edit distance, with substring
/// matches ranked first).
pub fn nearest<'a, I: IntoIterator<Item = &'a str>>(
    name: &str,
    cands: I,
    max: usize,
) -> Vec<String> {
    let lname = name.to_ascii_lowercase();
    let mut scored: Vec<(usize, String)> = cands
        .into_iter()
        .map(|c| {
            let lc = c.to_ascii_lowercase();
            let d = levenshtein(&lname, &lc);
            let bonus = if !lname.is_empty() && (lc.contains(&lname) || lname.contains(&lc)) {
                0
            } else {
                1
            };
            (bonus * 100 + d, c.to_string())
        })
        .collect();
    scored.sort();
    let limit = (name.chars().count() / 2).max(2) + 100;
    scored
        .into_iter()
        .filter(|(s, _)| *s < 100 || *s <= limit)
        .take(max)
        .map(|(_, c)| c)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_op_has_fields_and_most_have_examples() {
        let ops = ops();
        assert_eq!(ops.len(), ALL_OPS.len());
        let ex = ops.iter().find(|o| o.op == "extrude").unwrap();
        assert!(
            ex.fields.contains(&"distance".to_string()),
            "{:?}",
            ex.fields
        );
        assert!(!ex.examples.is_empty());
        let undo = ops.iter().find(|o| o.op == "undo").unwrap();
        assert!(!undo.examples.is_empty());
    }

    #[test]
    fn nearest_ops() {
        assert_eq!(
            nearest("extrud", ALL_OPS.iter().copied(), 1),
            vec!["extrude"]
        );
        assert_eq!(
            nearest("subdiv", ALL_OPS.iter().copied(), 1),
            vec!["subdivide"]
        );
        assert!(!error_codes().is_empty());
    }
}
