//! Fix hints for command API errors, CLI flavour. The hint logic lives in
//! the core (`meshforge::command::hints`, shared with the browser runtime);
//! this file only says how to run a command or raise a limit from the CLI.

use meshforge::command::hints::{self, HintEnv};
use meshforge::command::ALL_OPS;
use serde_json::Value;

/// Where session objects came from, to write runnable hint commands.
#[derive(Default)]
pub struct HintCtx {
    /// (object name, `--in` spec that loads it).
    pub inputs: Vec<(String, String)>,
    /// The `--session` file, if any.
    pub session: Option<String>,
}

impl HintEnv for HintCtx {
    fn run_with(&self, object: &str, cmd: &str) -> String {
        if let Some(s) = &self.session {
            return format!("Run meshforge apply --session {s} -e '{cmd}'");
        }
        match self.inputs.iter().find(|(o, _)| o == object) {
            Some((_, spec)) => format!("Run 'meshforge apply - --in {spec}' with {cmd} on stdin"),
            None => format!("Add {cmd} to your commands before the failing one"),
        }
    }
    fn ops_ref(&self, op: Option<&str>) -> String {
        match op {
            Some(o) => format!("'meshforge ops {o}'"),
            None => "'meshforge ops --all'".into(),
        }
    }
    fn naming(&self) -> String {
        "Objects are named after the --in file stem (or --in name=path); list them with {\"op\":\"query\"}".into()
    }
    fn empty_session(&self) -> String {
        "the session is empty: load a file with --in NAME=path.glb, or start with {\"op\":\"create_primitive\",\"kind\":\"cube\",\"name\":\"box\"}".into()
    }
    fn raise_limit(&self, limit: u64, total: bool) -> String {
        let (flag, key) = if total {
            ("--max-total-faces", "max_total_faces")
        } else {
            ("--max-faces", "max_faces")
        };
        let more = limit.saturating_mul(2).max(1);
        format!("raise the limit ({limit}) with {flag} N, or {{\"op\":\"set_limits\",\"{key}\":{more}}} before this command")
    }
    fn missing_object(&self) -> Option<String> {
        Some("(Or pass --object NAME to 'meshforge apply' to fill it in for every command.)".into())
    }
    fn import(&self) -> String {
        "check the data is a valid .glb/.gltf (import_gltf) or OBJ text (import_obj), base64-encoded; or load files with --in instead".into()
    }
}

/// A hint for an API error object (`{"code":..,"message":..,...}`), given the
/// command that failed (if known).
pub fn for_api_error(err: &Value, cmd: Option<&Value>, ctx: &dyn HintEnv) -> String {
    hints::for_error(err, cmd, ctx)
}

/// Hints for a recipe of `meshforge make`: whoever wrote it can only send
/// another one. No files, no session, no answers to a `query`, no limits to
/// raise.
pub struct RecipeEnv {
    /// `--agent`: the writer cannot run `meshforge ops` either.
    pub agent: bool,
}

impl HintEnv for RecipeEnv {
    fn ops_ref(&self, op: Option<&str>) -> String {
        match op {
            _ if self.agent => "the meshforge guide".into(),
            Some(o) => format!("'meshforge ops {o}'"),
            None => "'meshforge ops --all'".into(),
        }
    }
    fn more(&self, op: &str) -> String {
        if self.agent {
            String::new()
        } else {
            format!("(more: {})", self.ops_ref(Some(op)))
        }
    }
    fn naming(&self) -> String {
        "an object is called by the \"name\" in the command that made it".into()
    }
    fn empty_session(&self) -> String {
        "nothing is made yet: start with {\"op\":\"create_primitive\",\"kind\":\"cube\",\"name\":\"box\"}".into()
    }
    fn raise_limit(&self, limit: u64, total: bool) -> String {
        if total {
            format!("split the model into two recipes (one makes at most {limit} faces in all)")
        } else {
            format!("build it as several simpler objects (one has at most {limit} faces)")
        }
    }
    fn sees_replies(&self) -> bool {
        false
    }
    fn offers(&self, op: &str) -> bool {
        let bytes = op.starts_with("import_") || op.starts_with("load_");
        // The last three only answer, and nobody sees that.
        let no = ["set_limits", "query", "list_checkpoints", "sample_action"];
        !no.contains(&op) && !op.starts_with("export_") && !(self.agent && bytes)
    }
}

/// `text` of the command API without the advice a recipe cannot follow:
/// raising a limit, giving a path, reading a query's answer.
pub fn in_recipe(text: &str) -> String {
    const WITH: &str = "with set_limits";
    let mut t = text.to_string();
    while let Some(at) = t.find(WITH) {
        let mut end = at + WITH.len();
        if t[end..].starts_with(" to include it") {
            end += " to include it".len();
        }
        let mut start = t[..at].rfind("raise ").unwrap_or(at);
        // The words that join it to what is before and after.
        let joined = [", or ", "; or ", " (or ", " (", ", ", "; "];
        let before = joined.into_iter().find(|j| t[..start].ends_with(j));
        start -= before.map_or(0, str::len);
        let mut keep = "";
        if before.is_some_and(|j| j.starts_with(" (")) && t[end..].starts_with(')') {
            end += 1;
        } else if t[end..].starts_with(", or ") {
            end += ", or ".len();
            keep = before.unwrap_or("");
        }
        t.replace_range(start..end, keep);
    }
    for (from, to) in [
        (" (max_total_faces)", ""),
        (" (max_faces)", ""),
        ("max_total_faces", "the limit on all faces"),
        ("max_faces", "the limit per object"),
        ("the session limit", "the limit"),
        ("hair_* ops, query, export_glb, ", "hair_* ops, "),
        ("the session has no objects", "nothing is made yet"),
        ("bring the session to", "bring the model to"),
        ("the session now has", "the model now has"),
        ("; checkpoints live only as long as the session", ""),
        (
            "like {\"op\":\"query\"}",
            "like {\"op\":\"create_primitive\",\"kind\":\"cube\"}",
        ),
        (" (the CLI also takes \"path\")", ""),
        (", or \"path\" with the CLI", ""),
        ("data (base64) or path", "data (base64)"),
        // Examples.
        ("\"path\":\"textures/wood.png\"", "\"data\":\"BASE64\""),
        ("\"path\":\"fonts/MyFont.ttf\"", "\"data\":\"BASE64\""),
        (
            "{\"op\":\"query\"} lists skeletons",
            "a skeleton is called by the \"name\" in the command that made it",
        ),
    ] {
        t = t.replace(from, to);
    }
    without_queries(t)
}

/// `t` without the clauses that advise a `query`: from the word, where it
/// begins a sentence, a part of one or a parenthesis, to the end of that.
fn without_queries(mut t: String) -> String {
    const JOINS: [&str; 3] = ["; ", ". ", ", or "];
    let joined = |s: &str| JOINS.into_iter().find(|j| s.ends_with(j));
    let begins = |t: &str, at: usize| {
        let before = &t[..at];
        before.is_empty() || before.ends_with('(') || joined(before).is_some()
    };
    while let Some(at) = t
        .match_indices("query ")
        .map(|m| m.0)
        .find(|&at| begins(&t, at))
    {
        let mut depth = 0;
        let mut end = t.len();
        for (i, c) in t[at..].char_indices() {
            let rest = &t[at + i..];
            match c {
                '(' => depth += 1,
                ')' if depth > 0 => depth -= 1,
                _ if depth == 0 && (c == ')' || JOINS.iter().any(|j| rest.starts_with(j))) => {
                    end = at + i;
                    break;
                }
                _ => {}
            }
        }
        let (before, after) = (&t[..at], &t[end..]);
        let next = JOINS.into_iter().find(|j| after.starts_with(j));
        let next = &after[next.map_or(0, str::len)..];
        t = match (before.strip_suffix('('), after.strip_prefix(')')) {
            // All of the parenthesis, or its first part.
            (Some(b), Some(a)) => format!("{}{a}", b.trim_end()),
            (Some(_), None) => format!("{before}{next}"),
            (None, _) if before.is_empty() => next.to_string(),
            (None, _) => {
                let join = joined(before).map_or(0, str::len);
                format!("{}{after}", &before[..at - join])
            }
        };
    }
    t
}

/// How to come by the image that `err` misses, where none can be loaded.
fn image_hint(err: &Value) -> String {
    let field = err["field"].as_str().unwrap_or("");
    let map = if field.starts_with("normal") {
        "_normal"
    } else if field.starts_with("metallic") || field.starts_with("occlusion") {
        "_orm"
    } else {
        "_base_color"
    };
    let there = err["valid_range"].as_str().unwrap_or("");
    let there = there.strip_prefix("one of: ").unwrap_or("");
    let mut there = there.split(", ").filter(|n| !n.is_empty());
    let first = there.clone().next();
    match there.find(|n| n.ends_with(map)).or(first) {
        Some(n) => format!("give the name of an image there is, such as \"image\":{}", Value::from(n)),
        None => format!("put {{\"op\":\"generate_texture\",\"preset\":\"wood\"}} before this command and give \"image\":\"wood{map}\" here (it makes wood_base_color, wood_normal and wood_orm)"),
    }
}

/// The error of a command API reply, as a recipe's writer can use it.
pub fn error_in_recipe(err: &mut Value, agent: bool) {
    let old = err["hint"].as_str().unwrap_or("").to_string();
    let new = if agent && old.contains("load_image") {
        image_hint(err)
    } else if agent && old.contains("load_font") {
        "leave \"font\" out for the built-in font".into()
    } else {
        in_recipe(&old)
    };
    if let Some(m) = err["message"].as_str() {
        // Many messages end with their hint.
        let m = if old.is_empty() {
            m.to_string()
        } else {
            m.replace(&old, &new)
        };
        let mut m = in_recipe(&m);
        // The list of all ops, less those a recipe cannot use.
        if m.contains("op: unknown variant") {
            let env = RecipeEnv { agent };
            for op in ALL_OPS.iter().filter(|o| !env.offers(o)) {
                m = m.replace(&format!("`{op}`, "), "");
                m = m.replace(&format!(", `{op}`"), "");
            }
        }
        err["message"] = Value::String(m.trim_end_matches([';', ' ']).into());
    }
    if err["hint"].is_string() {
        let budget = err["code"] == "budget_exceeded";
        err["hint"] = Value::String(match new {
            n if n.is_empty() && budget => "use fewer or simpler parts".into(),
            n => n,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn advice_a_recipe_cannot_follow_is_cut() {
        for (from, to) in [
            (
                "a would make 9 faces, over the session limit of 5 (max_faces); nothing changed; lower segments, or raise the limit with set_limits",
                "a would make 9 faces, over the limit of 5; nothing changed; lower segments",
            ),
            (
                "nothing changed; raise max_faces with set_limits, or raise the limit with set_limits",
                "nothing changed",
            ),
            ("raise max_total_faces with set_limits", ""),
            (
                "too many for one mesh; raise max_faces with set_limits, or keep them as instances",
                "too many for one mesh; keep them as instances",
            ),
            (
                "it was left out (raise max_faces with set_limits to include it)",
                "it was left out",
            ),
            (
                "reduced (or raise it with set_limits)",
                "reduced",
            ),
            (
                "passed through (lower the detail, or raise max_faces with set_limits)",
                "passed through (lower the detail)",
            ),
            ("raise the density or give a count", "raise the density or give a count"),
            ("ids below 6 (some ids were deleted; query faces to list them)", "ids below 6 (some ids were deleted)"),
            ("vertices of one face (query faces lists them)", "vertices of one face"),
            ("tags are top; query with \"include\":[\"tags\"] lists the tags", "tags are top"),
            ("query with include [\"counts\"] shows loops; delete faces first", "delete faces first"),
            ("not filled (it crosses itself); query validate shows it. Move the plane", "not filled (it crosses itself). Move the plane"),
            ("empty. Check the box; query bbox shows it (cage_bbox: the cage), or not", "empty. Check the box, or not"),
            ("it crosses (query a (b) c; use clamp); d", "it crosses (use clamp); d"),
            ("query a. query b", ""),
            ("no object 'query a'; 3 queries per triangle", "no object 'query a'; 3 queries per triangle"),
        ] {
            assert_eq!(in_recipe(from), to, "{from}");
        }
        let mut e = json!({"code":"budget_exceeded","message":"m; raise max_faces with set_limits, or raise the limit with set_limits","hint":"raise max_faces with set_limits"});
        error_in_recipe(&mut e, false);
        assert_eq!(
            (&e["message"], &e["hint"]),
            (&json!("m"), &json!("use fewer or simpler parts"))
        );
    }

    /// Every text of the library that speaks of raising a limit is one that
    /// [`in_recipe`] can cut. A new wording fails here.
    #[test]
    fn every_text_about_limits_can_be_cut() {
        fn walk(d: &std::path::Path, n: &mut usize) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if p.is_dir() {
                    walk(&p, n);
                }
                // The schema is reference text; tests say what they like.
                if !name.ends_with(".rs") || name.starts_with("tests") || name == "schema.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                for line in text.lines() {
                    let code = line.trim_start();
                    let named = code.contains("set_limits") && code.contains('"');
                    if code.starts_with("//") || !named || code.contains("\"set_limits\"") {
                        continue;
                    }
                    *n += 1;
                    let cut = in_recipe(code);
                    assert!(
                        !cut.contains("set_limits") && !cut.contains("max_faces"),
                        "{}: {code}\n{cut}",
                        p.display()
                    );
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../meshforge/src");
        if src.is_dir() {
            let mut n = 0;
            walk(&src, &mut n);
            assert!(n > 10, "{n} texts found");
        }
    }

    /// No text of the library still advises a query. Those that name one in
    /// another way are listed: a new one is looked at here.
    #[test]
    fn every_advice_to_query_can_be_cut() {
        fn walk(d: &std::path::Path, n: &mut usize) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if p.is_dir() {
                    walk(&p, n);
                }
                let tests = name.contains("tests") || name == "schema.rs";
                if !name.ends_with(".rs") || tests {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                for line in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
                    let (Some(a), Some(b)) = (line.find('"'), line.rfind('"')) else {
                        continue;
                    };
                    let words = line[a..b].trim_start_matches('"').replace("\\\"", "\"");
                    if !words.contains("query ") {
                        continue;
                    }
                    *n += 1;
                    let left = in_recipe(&words);
                    assert!(
                        // About a query the recipe itself holds.
                        !left.contains("query ") || left.contains("a scene query (objects"),
                        "{}: {words}\n{left}",
                        p.display()
                    );
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../meshforge/src/command");
        if src.is_dir() {
            let mut n = 0;
            walk(&src, &mut n);
            assert!(n >= 8, "{n} texts found");
        }
    }

    #[test]
    fn a_recipe_is_offered_what_it_can_use() {
        for (agent, op, ok) in [
            (false, "set_limits", false),
            (false, "query", false),
            (false, "list_checkpoints", false),
            (false, "checkpoint", true),
            (false, "export_glb", false),
            (false, "load_image", true),
            (true, "load_image", false),
            (true, "import_gltf", false),
            (true, "extrude", true),
        ] {
            assert_eq!(RecipeEnv { agent }.offers(op), ok, "{op} {agent}");
        }
    }
}
