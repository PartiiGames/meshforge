//! Fix hints for command API errors. The API's own messages already say what
//! is wrong; these add the next command to run.

use crate::apidoc;
use meshforge::command::ALL_OPS;
use serde_json::{json, Value};

/// Where session objects came from, to write runnable hint commands.
#[derive(Default)]
pub struct HintCtx {
    /// (object name, `--in` spec that loads it).
    pub inputs: Vec<(String, String)>,
}

impl HintCtx {
    fn run_with(&self, object: &str, cmd: &Value) -> String {
        match self.inputs.iter().find(|(o, _)| o == object) {
            Some((_, spec)) => format!("Run 'meshforge apply - --in {spec}' with {cmd} on stdin"),
            None => format!("Add {cmd} to your commands before the failing one"),
        }
    }
}

fn example_line(op: &str) -> Option<String> {
    let d = apidoc::op_doc(op)?;
    let mut s = String::new();
    if !d.fields.is_empty() {
        s.push_str(&format!("'{op}' takes: {}. ", d.fields.join(", ")));
    }
    if let Some(e) = d.examples.first() {
        s.push_str(&format!("Example: {e}"));
    }
    s.push_str(&format!(" (more: 'meshforge ops {op}')"));
    Some(s.trim().to_string())
}

fn op_of(cmd: Option<&Value>) -> Option<&str> {
    cmd?.get("op")?.as_str()
}

/// A hint for an API error object (`{"code":..,"message":..,...}`), given the
/// command that failed (if known).
pub fn for_api_error(err: &Value, cmd: Option<&Value>, ctx: &HintCtx) -> String {
    let code = err["code"].as_str().unwrap_or("");
    let op = op_of(cmd);
    let object = err
        .get("object")
        .and_then(Value::as_str)
        .or_else(|| cmd.and_then(|c| c.get("object")).and_then(Value::as_str))
        .unwrap_or("NAME");
    match code {
        "parse" => parse_hint(err["detail"].as_str().unwrap_or(""), cmd),
        "unknown_object" => {
            let name = err["name"].as_str().unwrap_or("");
            let avail: Vec<&str> = err["available"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if avail.is_empty() {
                "the session is empty: load a file with --in NAME=path.glb, or start with {\"op\":\"create_primitive\",\"kind\":\"cube\",\"name\":\"box\"}".into()
            } else {
                let near = apidoc::nearest(name, avail.iter().copied(), 3);
                let mut s = String::new();
                if !near.is_empty() {
                    s.push_str(&format!("did you mean '{}'? ", near.join("' or '")));
                }
                s.push_str("Objects are named after the --in file stem (or --in name=path); list them with {\"op\":\"query\"}");
                s
            }
        }
        "object_exists" => format!(
            "choose a new \"name\", or remove the old one first with {}",
            json!({"op":"delete_object","object": err["name"]})
        ),
        "face_not_found" => format!(
            "{} to list faces, or select by direction instead of ids: {}",
            ctx.run_with(object, &json!({"op":"query","object":object,"include":["faces"]})),
            json!({"op":"select","object":object,"select":{"faces_facing":[0,1,0]}})
        ),
        "vertex_not_found" => format!(
            "{} to list vertices, or select by region: {}",
            ctx.run_with(object, &json!({"op":"query","object":object,"include":["vertices"]})),
            json!({"op":"select","object":object,"select":{"in_box":{"min":[-1,-1,-1],"max":[1,1,1]},"domain":"vertices"}})
        ),
        "edge_not_found" => format!(
            "an edge is two vertex ids next to each other in one face's vertex list. {} to see each face's vertices",
            ctx.run_with(object, &json!({"op":"query","object":object,"include":["faces"]}))
        ),
        "empty_selection" => {
            let needed = err["needed"].as_str().unwrap_or("faces");
            let sel = if needed == "vertices" {
                json!({"op":"select","object":object,"select":{"all":true,"domain":"vertices"}})
            } else {
                json!({"op":"select","object":object,"select":{"faces_facing":[0,1,0]}})
            };
            format!("put a select before this command, e.g. {sel}, or pass \"{needed}\":[ids] in the command")
        }
        "invalid_argument" => {
            let field = err["field"].as_str().unwrap_or("?");
            match op.and_then(example_line) {
                Some(e) => format!("change '{field}'. {e}"),
                None => format!("change '{field}'"),
            }
        }
        "not_implemented" => format!(
            "this meshforge build ({}) does not implement '{}' yet; run 'meshforge ops' for what works",
            env!("CARGO_PKG_VERSION"),
            err["op"].as_str().unwrap_or(op.unwrap_or("?"))
        ),
        "op_failed" => format!(
            "the kernel refused this edit (nothing changed). Try other values or a different selection; check the mesh with {}",
            json!({"op":"query","object":object,"include":["counts","validate"]})
        ),
        "import" => "check the data is a valid .glb/.gltf (import_gltf) or OBJ text (import_obj), base64-encoded; or load files with --in instead".into(),
        "export" => "make sure the session has objects ({\"op\":\"query\"} lists them)".into(),
        "nothing_to" => "the history is empty in that direction; each result's \"history\" field shows how many undo/redo steps exist".into(),
        "internal" => "this is a meshforge bug; the command was rolled back. Please report it with the commands that triggered it".into(),
        _ => match op {
            Some(o) => format!("see 'meshforge ops {o}'"),
            None => "see 'meshforge ops'".into(),
        },
    }
}

fn parse_hint(detail: &str, cmd: Option<&Value>) -> String {
    let op = op_of(cmd);
    if let Some(c) = cmd {
        if !c.is_object() {
            return "each command must be a JSON object like {\"op\":\"query\"}, or an array of them".into();
        }
        if c.get("op").is_none() {
            return "every command needs an \"op\" field; run 'meshforge ops' to list them".into();
        }
    }
    if detail.contains("unknown variant") {
        let bad = apidoc::first_backticked(detail).unwrap_or_default();
        let near = apidoc::nearest(&bad, ALL_OPS.iter().copied(), 3);
        let mut s = String::new();
        if !near.is_empty() {
            s.push_str(&format!("did you mean '{}'? ", near.join("' or '")));
        }
        s.push_str(&format!(
            "Valid ops: {}. Run 'meshforge ops' for examples",
            ALL_OPS.join(", ")
        ));
        return s;
    }
    if detail.contains("unknown field") {
        let bad = apidoc::first_backticked(detail).unwrap_or_default();
        let expected = apidoc::expected_names(detail);
        let near = apidoc::nearest(&bad, expected.iter().map(String::as_str), 1);
        let mut s = String::new();
        if let Some(n) = near.first() {
            s.push_str(&format!("did you mean '{n}'? "));
        }
        if !expected.is_empty() {
            s.push_str(&format!("Valid fields here: {}. ", expected.join(", ")));
        } else {
            s.push_str("This takes no fields besides op. ");
        }
        if let Some(e) = op.and_then(example_line) {
            s.push_str(&e);
        }
        return s.trim().to_string();
    }
    if detail.contains("missing field") {
        let f = apidoc::first_backticked(detail).unwrap_or_default();
        let mut s = format!("add \"{f}\". ");
        if f == "object" {
            s.push_str(
                "(Or pass --object NAME to 'meshforge apply' to fill it in for every command.) ",
            );
        }
        if let Some(e) = op.and_then(example_line) {
            s.push_str(&e);
        }
        return s.trim().to_string();
    }
    match op.and_then(example_line) {
        Some(e) => format!("check the value types. {e}"),
        None => "check the command against 'meshforge ops'".into(),
    }
}
