//! Fix hints for failed commands: the next thing to try, as text. The API's
//! own messages say what is wrong; a hint adds what to run instead ("did you
//! mean 'size'? ... Example: {...}").
//!
//! One implementation for every front end: the CLI (`meshforge apply`) and
//! the browser runtime (`meshforge-wasm`) both call [`for_error`] and
//! [`annotate_failure`], and differ only in a [`HintEnv`] that says how to
//! run a command or raise a limit in that environment.

use super::schema::{self, MODIFIER_TYPES};
use super::ALL_OPS;
use serde_json::Value;

/// The environment-specific parts of a hint.
pub trait HintEnv {
    /// How to run the JSON command `cmd` on `object` before retrying.
    fn run_with(&self, object: &str, cmd: &str) -> String {
        let _ = object;
        format!("Add {cmd} to your commands before the failing one")
    }
    /// Where the full reference for `op` (or all ops) lives.
    fn ops_ref(&self, op: Option<&str>) -> String;
    /// How objects get their names (after "did you mean ...?").
    fn naming(&self) -> String;
    /// What to do when the session has no objects at all.
    fn empty_session(&self) -> String;
    /// How to raise the per-object (`total` false) or total face limit.
    fn raise_limit(&self, limit: u64, total: bool) -> String;
    /// Extra advice for a missing `"object"` field.
    fn missing_object(&self) -> Option<String> {
        None
    }
    /// Advice for an `import` error.
    fn import(&self) -> String {
        "check the data is a valid .glb/.gltf (import_gltf), OBJ text (import_obj) or binary/ASCII STL (import_stl), base64-encoded".into()
    }
    /// Advice for an `export` error.
    fn export(&self) -> String {
        "make sure the session has objects ({\"op\":\"query\"} lists them)".into()
    }
}

/// JSON string literal.
fn js(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

fn query_cmd(object: &str, what: &str) -> String {
    format!(
        r#"{{"op":"query","object":{},"include":["{what}"]}}"#,
        js(object)
    )
}

fn select_cmd(object: &str, sel: &str) -> String {
    format!(
        r#"{{"op":"select","object":{},"select":{sel}}}"#,
        js(object)
    )
}

/// `Example: {...} (more: ...)`, for errors whose message already names
/// the fields.
pub fn example_only(op: &str, env: &dyn HintEnv) -> Option<String> {
    let spec = schema::op_spec(op)?;
    Some(format!(
        "Example: {} (more: {})",
        spec.example,
        env.ops_ref(Some(op))
    ))
}

/// `'extrude' takes: object, faces, distance. Example: {...} (more: ...)`.
pub fn example_line(op: &str, env: &dyn HintEnv) -> Option<String> {
    let spec = schema::op_spec(op)?;
    let mut s = String::new();
    if !spec.fields.is_empty() {
        let names: Vec<&str> = spec.fields.iter().map(|f| f.name).collect();
        s.push_str(&format!("'{op}' takes: {}. ", names.join(", ")));
    }
    s.push_str(&format!("Example: {}", spec.example));
    s.push_str(&format!(" (more: {})", env.ops_ref(Some(op))));
    Some(s)
}

fn op_of(cmd: Option<&Value>) -> Option<&str> {
    cmd?.get("op")?.as_str()
}

/// A hint for an API error object (`{"code":..,"message":..,...}`), given
/// the command that failed (if known).
pub fn for_error(err: &Value, cmd: Option<&Value>, env: &dyn HintEnv) -> String {
    let code = err["code"].as_str().unwrap_or("");
    let op = op_of(cmd);
    let object = err
        .get("object")
        .and_then(Value::as_str)
        .or_else(|| cmd.and_then(|c| c.get("object")).and_then(Value::as_str))
        .unwrap_or("NAME");
    match code {
        "parse"
            if err["field"].as_str().is_some_and(|f| f.ends_with(".type"))
                && err["detail"]
                    .as_str()
                    .is_some_and(|d| d.contains("unknown variant")) =>
        {
            // An unknown modifier type: list the modifier types, not the ops.
            let detail = err["detail"].as_str().unwrap_or("");
            let bad = first_backticked(detail).unwrap_or_default();
            let types: Vec<&str> = MODIFIER_TYPES.iter().map(|m| m.ty).collect();
            let near = nearest(&bad, types.iter().copied(), 2);
            let mut s = String::new();
            if !near.is_empty() {
                s.push_str(&format!("did you mean '{}'? ", near.join("' or '")));
            }
            s.push_str(&format!(
                "Modifier types: {}. {} (its \"modifier\" section) has each type's fields",
                types.join(", "),
                env.ops_ref(None)
            ));
            s
        }
        // The message names the field and what it takes; the hint adds
        // the fix.
        "parse" => parse_hint(err["detail"].as_str().unwrap_or(""), cmd, env),
        "unknown_object" => {
            let name = err["name"].as_str().unwrap_or("");
            let avail: Vec<&str> = err["available"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if avail.is_empty() {
                env.empty_session()
            } else {
                let near = nearest(name, avail.iter().copied(), 3);
                let mut s = String::new();
                if !near.is_empty() {
                    s.push_str(&format!("did you mean '{}'? ", near.join("' or '")));
                }
                s.push_str(&env.naming());
                s
            }
        }
        "object_exists" => format!(
            "choose a new \"name\", or remove the old one first with {{\"op\":\"delete_object\",\"object\":{}}}",
            js(err["name"].as_str().unwrap_or("NAME"))
        ),
        "face_not_found" => format!(
            "{} to list faces, or select by direction instead of ids: {}",
            env.run_with(object, &query_cmd(object, "faces")),
            select_cmd(object, r#"{"faces_facing":[0,1,0]}"#)
        ),
        "vertex_not_found" => format!(
            "{} to list vertices, or select by region: {}",
            env.run_with(object, &query_cmd(object, "vertices")),
            select_cmd(
                object,
                r#"{"in_box":{"min":[-1,-1,-1],"max":[1,1,1]},"domain":"vertices"}"#
            )
        ),
        "edge_not_found" => format!(
            "an edge is two vertex ids next to each other in one face's vertex list. {} to see each face's vertices",
            env.run_with(object, &query_cmd(object, "faces"))
        ),
        "empty_selection" => {
            let needed = err["needed"].as_str().unwrap_or("faces");
            let sel = if needed == "vertices" {
                select_cmd(object, r#"{"all":true,"domain":"vertices"}"#)
            } else {
                select_cmd(object, r#"{"faces_facing":[0,1,0]}"#)
            };
            format!("put a select before this command, e.g. {sel}, or pass \"{needed}\":[ids] in the command")
        }
        "invalid_argument" => {
            let field = err["field"].as_str().unwrap_or("?");
            let mut s = format!("change '{field}'");
            if let Some(h) = err["hint"].as_str().filter(|h| !h.is_empty()) {
                s = format!("{h}. {s}");
            }
            match op.and_then(|o| example_only(o, env)) {
                Some(e) => format!("{s}. {e}"),
                None => s,
            }
        }
        "budget_exceeded" if err["limit_kind"].as_str() == Some("weights") => err["hint"]
            .as_str()
            .unwrap_or("decimate the mesh or use fewer joints")
            .to_string(),
        "budget_exceeded" => {
            let limit = err["limit"].as_u64().unwrap_or(0);
            let total = err["limit_kind"].as_str() == Some("total");
            let what = err["hint"].as_str().unwrap_or("make it smaller");
            format!("{what}; or {}", env.raise_limit(limit, total))
        }
        "not_implemented" => format!(
            "this meshforge build ({}) does not implement '{}' yet; {} lists what works",
            env!("CARGO_PKG_VERSION"),
            err["op"].as_str().unwrap_or(op.unwrap_or("?")),
            env.ops_ref(None)
        ),
        "op_failed" => format!(
            "the kernel refused this edit (nothing changed). Try other values or a different selection; check the mesh with {{\"op\":\"query\",\"object\":{},\"include\":[\"counts\",\"validate\"]}}",
            js(object)
        ),
        "import" => env.import(),
        "export" => env.export(),
        "unknown_checkpoint" => {
            let name = err["name"].as_str().unwrap_or("");
            let avail: Vec<&str> = err["available"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if avail.is_empty() {
                format!(
                    "make one first with {{\"op\":\"checkpoint\",\"name\":{}}}; checkpoints live only as long as the session",
                    js(if name.is_empty() { "NAME" } else { name })
                )
            } else {
                let near = nearest(name, avail.iter().copied(), 3);
                let mut s = String::new();
                if !near.is_empty() {
                    s.push_str(&format!("did you mean '{}'? ", near.join("' or '")));
                }
                s.push_str("{\"op\":\"list_checkpoints\"} lists them");
                s
            }
        }
        "checkpoint_limit" => {
            let big = err["checkpoints"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(|c| c["name"].as_str())
                .unwrap_or("NAME");
            format!(
                "drop a checkpoint you no longer need, e.g. {{\"op\":\"drop_checkpoint\",\"name\":{}}} (the largest), then checkpoint again; {{\"op\":\"list_checkpoints\"}} shows what each holds",
                js(big)
            )
        }
        "nothing_to_undo" | "nothing_to_redo" => "the history is empty in that direction; each result's \"history\" field shows how many undo/redo steps exist".into(),
        "internal" => "this is a meshforge bug; the command was rolled back. Please report it with the commands that triggered it".into(),
        _ => format!("see {}", env.ops_ref(op)),
    }
}

fn parse_hint(detail: &str, cmd: Option<&Value>, env: &dyn HintEnv) -> String {
    let op = op_of(cmd);
    if let Some(c) = cmd {
        if !c.is_object() {
            return "each command must be a JSON object like {\"op\":\"query\"}, or an array of them".into();
        }
        if c.get("op").is_none() {
            return format!(
                "every command needs an \"op\" field; {} lists them",
                env.ops_ref(None)
            );
        }
    }
    if detail.contains("unknown variant") {
        let bad = first_backticked(detail).unwrap_or_default();
        let mut s = String::new();
        if op.is_some_and(|o| !ALL_OPS.contains(&o)) {
            // The op name itself (the message lists the valid ops).
            let near = nearest(&bad, ALL_OPS.iter().copied(), 3);
            if !near.is_empty() {
                s.push_str(&format!("did you mean '{}'? ", near.join("' or '")));
            }
            s.push_str(&format!("{} lists every op", env.ops_ref(None)));
            return s;
        }
        // A value of an enum field (the message lists the allowed ones).
        let expected = expected_names(detail);
        if let Some(n) = nearest(&bad, expected.iter().map(String::as_str), 1).first() {
            s.push_str(&format!("did you mean '{n}'? "));
        }
        if let Some(e) = op.and_then(|o| example_only(o, env)) {
            s.push_str(&e);
        }
        return s.trim().to_string();
    }
    if detail.contains("unknown field") {
        let bad = first_backticked(detail).unwrap_or_default();
        // A selector key at the top level (`"faces_facing":[0,1,0]` next
        // to "op"): it belongs inside "select". Show the command fixed.
        if let Some(fixed) = selector_moved_in(cmd, &bad) {
            return format!("'{bad}' is a selector key: put it inside \"select\": {fixed}");
        }
        let expected = expected_names(detail);
        let near = nearest(&bad, expected.iter().map(String::as_str), 1);
        let mut s = String::new();
        if let Some(n) = near.first() {
            s.push_str(&format!("did you mean '{n}'? "));
        }
        // The message lists the valid fields.
        if expected.is_empty() {
            s.push_str("This takes no fields besides op. ");
        }
        if let Some(e) = op.and_then(|o| example_only(o, env)) {
            s.push_str(&e);
        }
        return s.trim().to_string();
    }
    if detail.contains("missing field") {
        let f = first_backticked(detail).unwrap_or_default();
        let mut s = format!("add \"{f}\". ");
        if f == "object" {
            if let Some(m) = env.missing_object() {
                s.push_str(&m);
                s.push(' ');
            }
        }
        if let Some(e) = op.and_then(|o| example_line(o, env)) {
            s.push_str(&e);
        }
        return s.trim().to_string();
    }
    if detail.contains("expected value") || detail.contains("EOF while parsing") {
        return "the command is not valid JSON (check quotes, commas and brackets); each command is a JSON object like {\"op\":\"query\"}".into();
    }
    match op.and_then(|o| example_only(o, env)) {
        Some(e) => format!("check the value types. {e}"),
        None => format!("check the command against {}", env.ops_ref(None)),
    }
}

/// `cmd` with a top-level selector key `key` moved into its `"select"`,
/// when its op takes a `select` and `key` is a selector key of that kind.
fn selector_moved_in(cmd: Option<&Value>, key: &str) -> Option<String> {
    let c = cmd?.as_object()?;
    let spec = schema::op_spec(c.get("op")?.as_str()?)?;
    let sel = spec.fields.iter().find(|f| f.name == "select")?;
    let keys = if sel.ty == "edge_selector" {
        schema::EDGE_SELECTOR_KEYS
    } else {
        schema::SELECTOR_KEYS
    };
    if !keys.iter().any(|k| k.key == key) || spec.fields.iter().any(|f| f.name == key) {
        return None;
    }
    // A "select" that already holds keys (or is not an object): moving
    // more in would guess at a merge; the usual hint says enough.
    match c.get("select") {
        None => {}
        Some(Value::Object(o)) if o.is_empty() => {}
        Some(_) => return None,
    }
    let mut fixed = serde_json::Map::new();
    let mut inner = serde_json::Map::new();
    for (k, v) in c {
        // Selector keys the op does not take itself (e.g. `within_deg`
        // next to `faces_facing`) move in too.
        let stray = keys
            .iter()
            .any(|s| s.key == k || s.options.iter().any(|o| o.name == k))
            && !spec.fields.iter().any(|f| f.name == k);
        if k != "op" && stray {
            inner.insert(k.clone(), v.clone());
        } else if k != "select" {
            fixed.insert(k.clone(), v.clone());
        }
    }
    fixed.insert("select".into(), Value::Object(inner));
    Some(Value::Object(fixed).to_string())
}

/// The command that failed and the message prefix for it. `cmds` is what
/// was applied (one command or an array); `failed_index` comes from the
/// reply. An array gets `"command 2 (boolean) failed: "`, unless `lone` (an
/// array the caller made from a single command).
pub fn failed_command(
    cmds: &Value,
    failed_index: Option<u64>,
    lone: bool,
) -> (Option<&Value>, String) {
    match (cmds, failed_index) {
        (Value::Array(arr), _) if lone => (arr.first(), String::new()),
        (Value::Array(arr), Some(i)) => {
            let c = arr.get(i as usize);
            let op = c
                .and_then(|c| c.get("op"))
                .and_then(Value::as_str)
                .unwrap_or("?");
            (c, format!("command {i} ({op}) failed: "))
        }
        (Value::Array(_), None) => (None, String::new()),
        (c, _) => (Some(c), String::new()),
    }
}

/// Adds the fix to a failed reply in place: `error.hint` (from
/// [`for_error`]; it replaces the core's shorter hint, which it includes)
/// and, for a batch, the `"command N (op) failed: "` prefix on
/// `error.message`. A successful reply is left alone.
pub fn annotate_failure(reply: &mut Value, cmds: &Value, env: &dyn HintEnv) {
    if reply["ok"] != Value::Bool(false) {
        return;
    }
    let idx = reply.get("failed_index").and_then(Value::as_u64);
    let (cmd, prefix) = failed_command(cmds, idx, false);
    let hint = for_error(&reply["error"], cmd, env);
    if let Some(e) = reply.get_mut("error").and_then(Value::as_object_mut) {
        if !prefix.is_empty() {
            let m = e.get("message").and_then(Value::as_str).unwrap_or("");
            let m = format!("{prefix}{m}");
            e.insert("message".into(), Value::String(m));
        }
        e.insert("hint".into(), Value::String(hint));
        slim_error(e);
    }
}

/// Drops what a failed reply's error says twice: a parse error's `detail`
/// (the parser's text, which the message carries; the hint is made from it
/// first).
pub fn slim_error(e: &mut serde_json::Map<String, Value>) {
    if e.get("code").and_then(Value::as_str) == Some("parse") {
        e.remove("detail");
        // A list of allowed values is in the message already.
        if e.get("expected")
            .and_then(Value::as_str)
            .is_some_and(|t| t.starts_with("one of "))
        {
            e.remove("expected");
        }
    }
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
            // A substring match counts only for names of 3 or more
            // characters (a lone "y" is in "boundary" by chance).
            let bonus = if lname.chars().count() >= 3
                && lc.chars().count() >= 3
                && (lc.contains(&lname) || lname.contains(&lc))
            {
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
    use crate::command::Session;
    use serde_json::json;

    struct Env;
    impl HintEnv for Env {
        fn ops_ref(&self, op: Option<&str>) -> String {
            format!("ops({})", op.unwrap_or(""))
        }
        fn naming(&self) -> String {
            "names".into()
        }
        fn empty_session(&self) -> String {
            "empty".into()
        }
        fn raise_limit(&self, limit: u64, total: bool) -> String {
            format!("raise {limit} {total}")
        }
    }

    fn fail(s: &mut Session, cmds: Value) -> Value {
        let mut r: Value = serde_json::from_str(&s.apply_json(&cmds.to_string())).unwrap();
        annotate_failure(&mut r, &cmds, &Env);
        assert_eq!(r["ok"], false, "{r}");
        r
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
        // A selector key at the top level: the hint shows it moved in.
        let mut s = Session::new();
        s.apply_json(r#"{"op":"create_primitive","kind":"cube","name":"a"}"#);
        let r = fail(
            &mut s,
            json!({"op":"select","object":"a","faces_facing":[0,1,0],"within_deg":20}),
        );
        let h = r["error"]["hint"].as_str().unwrap();
        let fixed: Value = serde_json::from_str(&h[h.find('{').unwrap()..]).unwrap();
        assert_eq!(
            fixed,
            json!({"op":"select","object":"a","select":{"faces_facing":[0,1,0],"within_deg":20}}),
            "{h}"
        );
        // A "select" that already holds keys: the usual hint, no merge.
        let r = fail(
            &mut s,
            json!({"op":"select","object":"a","select":{"tag":"top"},"faces_facing":[0,1,0]}),
        );
        let h = r["error"]["hint"].as_str().unwrap();
        assert!(!h.contains("selector key"), "{h}");
        // One letter is no hint ("y" is in "boundary" by chance).
        let edges = ["border", "between", "vertical", "horizontal", "boundary"];
        assert!(nearest("y", edges.iter().copied(), 1).is_empty());
    }

    #[test]
    fn hints_for_parse_budget_and_batches() {
        let mut s = Session::new();
        let r = fail(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","sise":1}),
        );
        let h = r["error"]["hint"].as_str().unwrap();
        assert!(h.starts_with("did you mean 'size'?"), "{h}");
        assert!(h.contains("Example: {\"op\":\"create_primitive\""), "{h}");
        let r = fail(&mut s, json!({"op":"extrud","object":"a"}));
        assert!(r["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("did you mean 'extrude'"));
        let r = fail(
            &mut s,
            json!([{"op":"create_primitive","kind":"cube","name":"a"},{"op":"extrude","object":"b","distance":1}]),
        );
        let m = r["error"]["message"].as_str().unwrap();
        assert!(m.starts_with("command 1 (extrude) failed: "), "{m}");
        assert!(r["error"]["hint"]
            .as_str()
            .unwrap()
            .starts_with("did you mean 'a'?"));
        s.apply_json(r#"{"op":"set_limits","max_faces":2000}"#);
        let r = fail(
            &mut s,
            json!({"op":"create_primitive","kind":"uv_sphere","segments":256,"rings":128}),
        );
        let h = r["error"]["hint"].as_str().unwrap();
        assert!(
            h.contains("segments") && h.ends_with("raise 2000 false"),
            "{h}"
        );
        let r = fail(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","size":-1}),
        );
        let h = r["error"]["hint"].as_str().unwrap();
        assert!(h.contains("change 'size'") && h.contains("Example:"), "{h}");
    }
}
