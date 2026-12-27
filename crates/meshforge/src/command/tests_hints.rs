//! Every command a hint suggests must parse: an agent copies them.

use super::hints::{for_error, HintEnv};
use super::{schema, Command, Session};
use serde_json::{json, Map, Value};

struct Env;
impl HintEnv for Env {
    fn run_with(&self, _: &str, cmd: &str) -> String {
        cmd.into()
    }
    fn ops_ref(&self, _: Option<&str>) -> String {
        "the op list".into()
    }
    fn naming(&self) -> String {
        "names".into()
    }
    fn empty_session(&self) -> String {
        r#"start with {"op":"create_primitive","kind":"cube"}"#.into()
    }
    fn raise_limit(&self, limit: u64, _: bool) -> String {
        format!("limit {limit}")
    }
}

/// The JSON object starting at `s[0]`, braces matched outside strings.
fn object(s: &str) -> Option<&str> {
    let (mut depth, mut quoted, mut escaped) = (0, false, false);
    for (i, c) in s.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            '{' if !quoted => depth += 1,
            '}' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Every JSON object in `text` that has an "op".
fn commands(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = text[at..].find('{').map(|i| i + at) {
        let o = object(&text[i..]).unwrap_or(&text[i..]);
        let op = match serde_json::from_str::<Value>(o) {
            Ok(v) => v.get("op").is_some(),
            Err(_) => o.contains("\"op\":"),
        };
        if op {
            out.push(o);
        }
        at = i + if op { o.len() } else { 1 };
    }
    out
}

/// A format string with its arguments filled in: `x` inside quotes, else
/// `value`.
fn filled(t: &str, value: &str) -> String {
    let mut out = String::new();
    let mut c = t.chars().peekable();
    while let Some(x) = c.next() {
        if (x == '{' || x == '}') && c.peek() == Some(&x) {
            c.next();
            out.push(x);
        } else if x == '{' {
            while c.next().is_some_and(|x| x != '}') {}
            let quoted = out.ends_with('"') && c.peek() == Some(&'"');
            out.push_str(if quoted { "x" } else { value });
        } else {
            out.push(x);
        }
    }
    out
}

fn check(hint: &str, cause: &str) -> usize {
    let found = commands(hint);
    for c in &found {
        if let Err(e) = serde_json::from_str::<Command>(c) {
            panic!(
                "the hint suggests a command that fails: {e}\n  {c}\nhint: {hint}\nfor: {cause}"
            );
        }
    }
    found.len()
}

/// Applies `cmd` to a small scene; checks the hints of a failure.
fn probe(cmd: &Value) -> usize {
    let mut s = Session::new();
    s.apply_json(r#"{"op":"create_primitive","kind":"cube","name":"box"}"#);
    let r: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
    let e = &r["error"];
    if r["ok"] == json!(true) || e.is_null() {
        return 0;
    }
    let cause = cmd.to_string();
    let texts = ["message", "hint"].map(|k| e[k].as_str().unwrap_or_default());
    check(&for_error(e, Some(cmd), &Env), &cause)
        + texts.iter().map(|t| check(t, &cause)).sum::<usize>()
}

#[test]
fn every_command_in_a_hint_parses() {
    let mut seen = 0;
    for spec in schema::OPS {
        let good: Map<String, Value> = serde_json::from_str(spec.example).unwrap();
        let with = |k: &str, v: Value| {
            let mut c = good.clone();
            c.insert(k.into(), v);
            Value::Object(c)
        };
        seen += probe(&with("no_such_field", json!(1)));
        // Selector keys beside or around "select".
        for k in schema::SELECTOR_KEYS
            .iter()
            .chain(schema::EDGE_SELECTOR_KEYS)
        {
            for v in [
                json!({"tag": "hoops"}),
                json!("hoops"),
                json!([0, 1, 0]),
                json!([0, 1]),
                json!(true),
            ] {
                let Value::Object(mut c) = with(k.key, v) else {
                    unreachable!()
                };
                seen += probe(&Value::Object(c.clone()));
                if !spec.fields.iter().any(|f| f.name == k.key) && c.remove("select").is_some() {
                    seen += probe(&Value::Object(c));
                }
            }
        }
        for k in good.keys().filter(|k| *k != "op") {
            let mut c = good.clone();
            c.remove(k);
            seen += probe(&Value::Object(c));
            for v in [json!({"x": 1}), json!("?"), json!(-1), json!([[]])] {
                seen += probe(&with(k, v));
            }
        }
    }
    assert!(seen > 500, "{seen}");
    for op in ["torus", "sphere", "cube", "extrud", "bevl"] {
        probe(&json!({"op": op}));
        probe(&json!({"op": op, "name": "x"}));
    }
}

#[test]
fn a_selector_wrapped_in_faces_is_unwrapped() {
    let mut s = Session::new();
    s.apply_json(r#"{"op":"asset","kind":"barrel","name":"barrel"}"#);
    let cmd = json!({"op":"select","object":"barrel","faces":{"tag":"hoops"}});
    let r: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
    let h = for_error(&r["error"], Some(&cmd), &Env);
    assert!(h.contains(r#""select":{"tag":"hoops"}"#), "{h}");
    let r: Value = serde_json::from_str(&s.apply_json(commands(&h)[0])).unwrap();
    assert_eq!(r["ok"], true, "{r}");
}

/// The hints no test above provokes: every command written out in the
/// sources, with its format arguments filled in.
#[test]
fn commands_in_the_sources_parse() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut seen = 0;
    for dir in [
        "src/command",
        "../meshforge-cli/src",
        "../meshforge-wasm/src",
    ] {
        let Ok(files) = std::fs::read_dir(root.join(dir)) else {
            continue; // a packaged crate has no siblings
        };
        for p in files.flatten().map(|f| f.path()) {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if !name.ends_with(".rs") || name.starts_with("tests") {
                continue;
            }
            let src = std::fs::read_to_string(&p).unwrap();
            let src = src.split("\nmod tests {").next().unwrap_or_default();
            for line in src.lines().filter(|l| l.contains(r#"{\"op\":"#)) {
                let t = line.trim_start();
                if t.starts_with("//") {
                    continue;
                }
                let formatted = line.contains(r#"{{\"op\""#);
                // Format arguments: a name inside quotes, else any value.
                for part in line.match_indices(r#"{\"op\":"#).map(|(i, _)| &line[i..]) {
                    let ok = [r#""x""#, "1"].iter().any(|value| {
                        let mut t = part.replace("\\\"", "\"");
                        if formatted {
                            t = filled(&format!("{{{t}"), value);
                        }
                        // A limit's key is itself an argument.
                        let t = t.replace(r#""set_limits","x""#, r#""set_limits","max_faces""#);
                        object(&t).is_some_and(|c| serde_json::from_str::<Command>(c).is_ok())
                    });
                    assert!(ok, "{name}: a hint's command does not parse: {part}");
                    seen += 1;
                }
            }
        }
    }
    assert!(seen > 15, "{seen}");
}
