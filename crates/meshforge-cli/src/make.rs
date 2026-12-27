//! `meshforge make`: a recipe in, a finished game model out: the GLB, a far
//! version, a picture and the check result. The engine of an agent's
//! `make_model` tool. Everything is built in memory first; files are written
//! only when all of it worked.
//!
//! A recipe may be written by a model from a stranger's words, so it names
//! no file: nothing in it is read from or written to disk (`refuse_files`).

use crate::check::{self, Budget, Far, Repairs};
use crate::error::{CliError, CliResult};
use crate::hints::HintCtx;
use crate::load::{self, Format, ModelFile};
use crate::{render, run, Out};
use meshforge::command::{schema, Session};
use meshforge::io::gltf;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

const RECIPE_HINT: &str = "a recipe is {\"kind\":\"barrel\"} plus that kind's fields ('meshforge ops asset' lists kinds and fields), or {\"commands\":[...]} ('meshforge ops' lists them); both take \"name\", \"budget\" and \"seed\"";

fn bad(m: impl Into<String>) -> CliError {
    CliError::command("recipe", m).hint(RECIPE_HINT)
}

/// A file name from any text: letters, digits, `-` and `_`.
fn file_name(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars().take(64) {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_end_matches('_');
    if out.is_empty() {
        "model".into()
    } else {
        out.into()
    }
}

/// A recipe kind that is an op of its own; every other kind is an `asset`.
struct Kind {
    kind: &'static str,
    op: &'static str,
    budget: &'static str,
}

/// One line per kind made by another op than `asset`. The kind's other
/// fields go to the op as they are.
const KINDS: &[Kind] = &[Kind {
    kind: "vehicle",
    op: "vehicle",
    budget: "vehicle",
}];

/// The command `kind` starts as, and its default budget.
fn route(kind: &str, table: &[Kind]) -> (Value, &'static str) {
    match table.iter().find(|k| k.kind == kind) {
        Some(k) => (json!({"op": k.op}), k.budget),
        None => (json!({"op": "asset", "kind": kind}), "prop"),
    }
}

/// Keys that name a file when their value is a string (`sweep` and `pipe`
/// take a `path` of points).
const FILE_KEYS: &[&str] = &["path", "uri", "url", "file", "filename", "dir", "folder"];

/// Refuses a command that names a file, at any depth.
fn refuse_files(command: usize, op: &str, at: &str, v: &Value) -> CliResult<()> {
    let children: Vec<(String, &Value)> = match v {
        Value::Object(o) => {
            for (k, v) in o {
                if v.is_string() && FILE_KEYS.contains(&k.as_str()) {
                    let field = format!("{at}{k}");
                    let mut e = CliError::command(
                        "file_access",
                        format!("command {command} ({op}): a recipe cannot use files, so \"{field}\" is refused"),
                    )
                    .hint(match op {
                        "load_image" => "send the image's bytes as base64 in \"data\", or make one with {\"op\":\"generate_texture\",\"preset\":\"wood\"}",
                        "load_font" => "send the font's bytes as base64 in \"data\", or leave font out for the built-in one",
                        _ => "leave it out; make writes the files itself",
                    });
                    e.body.insert("failed_index".into(), json!(command));
                    e.fields.insert("field".into(), json!(field));
                    return Err(e);
                }
            }
            o.iter().map(|(k, v)| (format!("{at}{k}."), v)).collect()
        }
        Value::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, v)| (format!("{}[{i}].", at.trim_end_matches('.')), v))
            .collect(),
        _ => return Ok(()),
    };
    children
        .into_iter()
        .try_for_each(|(at, v)| refuse_files(command, op, &at, v))
}

/// Refuses a model that points to images outside it: an imported file can
/// name them where `refuse_files` cannot see.
fn refuse_outside_images(glb: &[u8]) -> CliResult<()> {
    let set = gltf::read_material_set(glb, None)
        .map_err(|e| CliError::command("internal", format!("cannot read the model back: {e}")))?;
    match set
        .images
        .iter()
        .find(|i| i.data.is_none() && i.uri.is_some())
    {
        None => Ok(()),
        Some(i) => {
            let mut e = CliError::command(
                "file_access",
                format!("a recipe cannot use files, and image '{}' is outside the model", i.name),
            )
            .hint("import a file with its images inside it (.glb), or load them with load_image \"data\" (base64)");
            e.fields.insert("field".into(), json!("data"));
            Err(e)
        }
    }
}

#[derive(Clone)]
struct Recipe {
    name: String,
    budget: Budget,
    /// The budget as the caller gave it.
    budget_arg: Value,
    commands: Vec<Value>,
    /// One `asset` made from "kind" (errors then speak of the recipe).
    kind: bool,
    seed: Option<Value>,
}

fn budget_of(v: Option<Value>, default: &str) -> CliResult<Budget> {
    let named = |n: &str| Budget::named(n);
    match v {
        None | Some(Value::Null) => Ok(named(default).expect("a known budget")),
        Some(Value::String(s)) => named(&s).ok_or_else(|| {
            bad(format!(
                "budget '{s}' is not one of {}",
                check::BUDGET_NAMES.join(", ")
            ))
        }),
        Some(Value::Object(o)) => {
            let mut limits = [None; 4];
            for (k, v) in &o {
                let i = ["triangles", "bytes", "texture", "materials"]
                    .iter()
                    .position(|x| x == k)
                    .ok_or_else(|| {
                        bad(format!(
                            "budget has no '{k}'; it takes triangles, bytes, texture, materials"
                        ))
                    })?;
                limits[i] = Some(
                    v.as_u64()
                        .ok_or_else(|| bad(format!("budget.{k} must be a whole number")))?,
                );
            }
            Ok(named(default).expect("a known budget").with(limits))
        }
        Some(_) => Err(bad("budget must be a name or an object of limits")),
    }
}

fn parse(v: Value) -> CliResult<Recipe> {
    let mut o = match v {
        Value::Object(o) => o,
        Value::Array(a) => Map::from_iter([("commands".to_string(), Value::Array(a))]),
        _ => return Err(bad("the recipe must be a JSON object")),
    };
    let text = |o: &mut Map<String, Value>, k: &str| -> CliResult<Option<String>> {
        match o.remove(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(bad(format!("\"{k}\" must be a string"))),
        }
    };
    let name = text(&mut o, "name")?;
    let budget = o.remove("budget");
    let seed = o.remove("seed").filter(|s| !s.is_null());
    if let Some(s) = &seed {
        if s.as_u64().is_none_or(|n| n > u64::from(u32::MAX)) {
            return Err(bad("\"seed\" must be a whole number from 0 to 4294967295"));
        }
    }
    let commands = o.remove("commands");
    match (o.get("kind").cloned(), commands) {
        (Some(_), Some(_)) => Err(bad("give \"kind\" or \"commands\", not both")),
        (None, None) => Err(bad("the recipe has no \"kind\" and no \"commands\"")),
        (Some(kind), None) => {
            let kind = kind
                .as_str()
                .ok_or_else(|| bad("\"kind\" must be a string"))?
                .to_string();
            let name = file_name(name.as_deref().unwrap_or(&kind));
            let (mut c, default) = route(&kind, KINDS);
            // A vehicle's parts have the same names in every file, so a game
            // finds `wheel_front_left` whatever the model is called.
            if c["op"] != json!("vehicle") {
                c["name"] = json!(name);
            }
            if let Some(c) = c.as_object_mut() {
                o.remove("op");
                o.remove("kind");
                c.extend(o);
            }
            Ok(Recipe {
                budget_arg: budget.clone().unwrap_or(json!(default)),
                budget: budget_of(budget, default)?,
                name,
                commands: vec![c],
                kind: true,
                seed,
            })
        }
        (None, Some(c)) => {
            if let Some(k) = o.keys().next() {
                return Err(bad(format!(
                    "a recipe with \"commands\" has no field \"{k}\""
                )));
            }
            let commands = match c {
                Value::Array(a) => a,
                c @ Value::Object(_) => vec![c],
                _ => return Err(bad("\"commands\" must be a list of commands")),
            };
            Ok(Recipe {
                name: file_name(name.as_deref().unwrap_or("model")),
                budget_arg: budget.clone().unwrap_or(json!("prop")),
                budget: budget_of(budget, "prop")?,
                commands,
                kind: false,
                seed,
            })
        }
    }
}

/// Runs the recipe's commands in a new session.
fn build(r: &mut Recipe, warnings: &mut Vec<Value>) -> CliResult<Session> {
    let before = r.commands.len();
    r.commands.retain(|c| {
        !matches!(
            c.get("op").and_then(Value::as_str),
            Some("export_glb" | "export_stl")
        )
    });
    if r.commands.len() < before {
        warnings.push(json!(
            "export commands were skipped: make writes the files itself"
        ));
    }
    for (i, c) in r.commands.iter().enumerate() {
        let op = c.get("op").and_then(Value::as_str).unwrap_or("?");
        refuse_files(i, op, "", c)?;
    }
    // The seed goes to every command that takes one and has none.
    let mut seeded = vec![false; r.commands.len()];
    if let Some(seed) = &r.seed {
        for (c, s) in r.commands.iter_mut().zip(&mut seeded) {
            let takes = c
                .get("op")
                .and_then(Value::as_str)
                .and_then(schema::op_spec)
                .is_some_and(|o| o.fields.iter().any(|f| f.name == "seed"));
            if takes && c.get("seed").is_none() {
                c["seed"] = seed.clone();
                *s = true;
            }
        }
    }
    loop {
        let mut s = Session::new();
        let batch = Value::Array(r.commands.clone());
        let reply = run::apply_reply(&mut s, &batch)?;
        if reply["ok"] == json!(true) {
            for x in reply["results"].as_array().into_iter().flatten() {
                warnings.extend(x["warnings"].as_array().into_iter().flatten().cloned());
            }
            if r.seed.is_some() && !seeded.contains(&true) {
                warnings.push(json!(
                    "\"seed\" changes nothing here: only shapes such as tree and rock vary with it"
                ));
            }
            return Ok(s);
        }
        // A kind that takes no seed: the seed was ours, so drop it.
        let at = reply["failed_index"].as_u64().unwrap_or(0) as usize;
        if reply["error"]["field"] == json!("seed") && seeded.get(at) == Some(&true) {
            seeded[at] = false;
            if let Some(c) = r.commands[at].as_object_mut() {
                c.remove("seed");
            }
            continue;
        }
        let mut e = run::api_failure(reply, &batch, r.kind, &HintCtx::default(), false);
        if r.kind {
            // One command the caller never wrote: no index, and the way out.
            e.body = Box::default();
            let h = e.hint.take().unwrap_or_default();
            e.hint = Some(format!(
                "{h} ('kind' and its fields go at the top of the recipe). For anything without a kind, send {{\"commands\":[...]}}"
            ));
        } else if let Some(i) = e.body.get("failed_index").cloned() {
            e.body.insert(
                "note".into(),
                json!(format!(
                    "nothing was written; fix command {i} and send the recipe again"
                )),
            );
        }
        return Err(e);
    }
}

fn import(glb: &[u8], name: &str) -> CliResult<Session> {
    let f = ModelFile {
        path: format!("{name}.glb"),
        format: Format::Glb,
        bytes: glb.to_vec(),
    };
    let mut s = Session::new();
    load::load_into(&mut s, &f, name)?;
    Ok(s)
}

fn triangles(s: &Session) -> Vec<(String, u64)> {
    s.objects()
        .iter()
        .map(|o| {
            let m = &o.mesh;
            let n: usize = m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum();
            (o.name.clone(), n as u64)
        })
        .collect()
}

/// No far version is asked to go below this: so few triangles cost nothing
/// to draw, and taking more only breaks the shape (a box has 12).
const FAR_FLOOR: u64 = 300;

/// The far version of `glb`: a quarter of its triangles, UVs, materials and
/// skin kept. The simplest of the attempts, if none gets there.
fn far_version(glb: &[u8], name: &str) -> CliResult<(Vec<u8>, Far)> {
    let counts = triangles(&import(glb, name)?);
    let total: u64 = counts.iter().map(|c| c.1).sum();
    let target = (total / 4).max(FAR_FLOOR).min(total);
    let mut best: Option<(u64, Session)> = None;
    // First with every UV seam kept in place, then letting seams move.
    for keep_seams in [true, false] {
        let mut s = import(glb, name)?;
        // What one object cannot give up, the ones after it must: smallest
        // first, each with its share of what is left.
        let mut order = counts.clone();
        order.sort_by_key(|c| c.1);
        let (mut left, mut tris_left) = (target, total);
        for (o, n) in &order {
            let goal = (left as f64 * *n as f64 / tris_left.max(1) as f64) as u64;
            tris_left -= n;
            if goal < *n {
                let c = json!({"op": "decimate", "object": o, "triangles": goal.max(1), "preserve_seams": keep_seams});
                let r = run::apply_reply(&mut s, &c)?;
                if r["ok"] != json!(true) {
                    return Err(CliError::command(
                        "far_version",
                        format!(
                            "the far version of '{o}' failed: {}",
                            r["error"]["message"].as_str().unwrap_or("")
                        ),
                    )
                    .hint("check the object with {\"op\":\"query\",\"include\":[\"validate\"]}"));
                }
            }
            let now = triangles(&s).iter().find(|x| x.0 == *o).map_or(0, |x| x.1);
            left = left.saturating_sub(now);
        }
        let now: u64 = triangles(&s).iter().map(|c| c.1).sum();
        if best.as_ref().is_none_or(|b| now < b.0) {
            best = Some((now, s));
        }
        if now <= target {
            break;
        }
    }
    let (now, mut s) = best.expect("two attempts");
    let bytes = run::export_glb(&mut s)?.0;
    let far = Far {
        triangles: now,
        target,
        bytes: bytes.len() as u64,
    };
    Ok((bytes, far))
}

/// The far version of a recipe that is one `vehicle`: the op builds its
/// own, with the wheels still round and turning about their hubs.
fn own_far(r: &Recipe, glb: &[u8]) -> CliResult<Option<(Vec<u8>, Far)>> {
    let [c] = &r.commands[..] else {
        return Ok(None);
    };
    if c["op"] != json!("vehicle") {
        return Ok(None);
    }
    let mut c = c.clone();
    c["far"] = json!(true);
    let mut far = Recipe {
        commands: vec![c],
        ..r.clone()
    };
    let mut s = build(&mut far, &mut Vec::new())?;
    let bytes = run::export_glb(&mut s)?.0;
    let count = |b: &[u8]| {
        gltf::estimate_triangles(b)
            .map_err(|e| CliError::command("internal", format!("cannot count triangles: {e}")))
    };
    let far = Far {
        triangles: count(&bytes)?,
        target: (count(glb)? / 4).max(FAR_FLOOR),
        bytes: bytes.len() as u64,
    };
    Ok(Some((bytes, far)))
}

/// Writes every file, or none: each goes to a temporary name first.
fn write_all(dir: &Path, files: &[(PathBuf, Vec<u8>)]) -> CliResult<()> {
    let fresh = !dir.exists();
    let fail = |p: &Path, e: std::io::Error| {
        CliError::io(format!("cannot write '{}': {e}", p.display()))
            .hint("check that -o names a writable folder with free space; nothing was written")
    };
    std::fs::create_dir_all(dir).map_err(|e| fail(dir, e))?;
    let temp = |p: &Path| {
        let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("out");
        dir.join(format!(".{n}.{}.tmp", std::process::id()))
    };
    let mut result = Ok(());
    for (p, bytes) in files {
        // A folder in the way would only fail at the rename.
        let r = if p.is_dir() {
            Err(std::io::Error::other("a folder has this name"))
        } else {
            std::fs::write(temp(p), bytes)
        };
        if let Err(e) = r {
            result = Err(fail(p, e));
            break;
        }
    }
    if result.is_ok() {
        for (i, (p, _)) in files.iter().enumerate() {
            if let Err(e) = std::fs::rename(temp(p), p) {
                for (done, _) in &files[..i] {
                    let _ = std::fs::remove_file(done);
                }
                result = Err(fail(p, e));
                break;
            }
        }
    }
    if result.is_err() {
        for (p, _) in files {
            let _ = std::fs::remove_file(temp(p));
        }
        if fresh {
            let _ = std::fs::remove_dir(dir);
        }
    }
    result
}

/// Everything `make` makes but the picture.
struct Made {
    session: Session,
    glb: Vec<u8>,
    far_glb: Vec<u8>,
    /// The check result.
    reply: Value,
    repairs: Repairs,
}

fn visible(s: &Session) -> Vec<String> {
    let shown = s.objects().iter().filter(|o| !o.hidden);
    shown.map(|o| o.name.clone()).collect()
}

/// Builds and checks a recipe. `r` keeps the commands as they ran.
fn assemble(r: &mut Recipe) -> CliResult<Made> {
    let mut warnings = Vec::new();
    let mut session = build(r, &mut warnings)?;
    let glb = run::export_glb(&mut session)?.0;
    refuse_outside_images(&glb)?;
    // A single object keeps its own name in the fixes.
    let object = match &visible(&session)[..] {
        [one] => one.clone(),
        _ => r.name.clone(),
    };
    let (far_glb, far) = match own_far(r, &glb)? {
        Some(x) => x,
        None => far_version(&glb, &object)?,
    };
    let (mut reply, repairs) =
        check::examine(&glb, glb.len() as u64, &object, &r.budget, Some(&far))?;
    reply["name"] = json!(r.name);
    if let Some(w) = reply["warnings"].as_array_mut() {
        warnings.append(w);
        *w = warnings;
    }
    Ok(Made {
        session,
        glb,
        far_glb,
        reply,
        repairs,
    })
}

/// A kind takes fields, not commands, so its fixes say which field to
/// change, or give the recipe with commands that repairs it. Every one was
/// tried: the check it belongs to passes with it, and no other fails.
fn kind_fixes(r: &Recipe, m: &mut Made) {
    let before: Vec<String> = failed(&m.reply);
    // Whether `c` makes the checks in `goal` pass.
    let passes = |c: &[Value], goal: &[String]| {
        let mut t = r.clone();
        t.commands = c.to_vec();
        t.seed = None;
        assemble(&mut t).is_ok_and(|m| {
            let f = failed(&m.reply);
            f.iter().all(|x| before.contains(x) && !goal.contains(x))
        })
    };
    // One change for all of them if there is one, else one each.
    let all = field_fix(&r.commands[0], &|c| passes(c, &before));
    for id in &before {
        let goal = std::slice::from_ref(id);
        let fix = all
            .clone()
            .or_else(|| field_fix(&r.commands[0], &|c| passes(c, goal)))
            .or_else(|| {
                let (_, repair) = m.repairs.iter().find(|x| x.0 == *id)?;
                let commands = [&r.commands[..], repair].concat();
                passes(&commands, goal).then(|| {
                    let recipe = json!({"name": r.name, "budget": r.budget_arg, "commands": commands});
                    format!("no field of this kind changes this; send the model as commands: {recipe}")
                })
            })
            .unwrap_or_else(|| {
                "no field of this kind changes this: raise \"budget\", or build the model with \"commands\" instead of \"kind\"".into()
            });
        for c in m.reply["checks"].as_array_mut().into_iter().flatten() {
            if c["id"] == json!(id) {
                c["fix"] = json!(fix);
            }
        }
    }
}

fn failed(reply: &Value) -> Vec<String> {
    let f = reply["failed"].as_array().into_iter().flatten();
    f.filter_map(|x| x.as_str().map(str::to_string)).collect()
}

/// The change to one field of the command `c` that makes `passes` true and
/// takes the least away.
fn field_fix(c: &Value, passes: &dyn Fn(&[Value]) -> bool) -> Option<String> {
    let spec = schema::op_spec(c["op"].as_str()?)?;
    let with = |k: &str, v: Value| {
        let mut c = c.clone();
        c[k] = v;
        passes(&[c])
    };
    let now = |f: &schema::Field| match c.get(f.name) {
        Some(v) => Some(v.clone()),
        None => serde_json::from_str(f.default?).ok(),
    };
    if let Some(p) = c["center"].as_array().filter(|p| p.len() == 3) {
        let on_ground = json!([p[0], 0, p[2]]);
        if p[1] != json!(0) && with("center", on_ground.clone()) {
            return Some(format!("set \"center\" to {on_ground}"));
        }
    }
    let own = || {
        spec.fields
            .iter()
            .filter(|f| f.name != "seed" && f.name != "kind")
    };
    // Counts: the highest that passes, of the field that loses the least.
    let mut best: Option<(f64, String)> = None;
    for f in own().filter(|f| f.ty == "int") {
        let (Some(from), Some(least)) = (
            now(f).and_then(|v| v.as_u64()),
            f.range.and_then(|r| r.min).map(|m| m as u64),
        ) else {
            continue;
        };
        if from <= least || !with(f.name, json!(least)) {
            continue;
        }
        let (mut ok, mut bad) = (least, from);
        while bad - ok > 1 {
            let mid = ok + (bad - ok) / 2;
            if with(f.name, json!(mid)) {
                ok = mid;
            } else {
                bad = mid;
            }
        }
        let kept = ok as f64 / from as f64;
        if best.as_ref().is_none_or(|b| kept > b.0) {
            let or = if ok > least { " or fewer" } else { "" };
            best = Some((kept, format!("lower \"{}\" to {ok}{or}", f.name)));
        }
    }
    if let Some((_, fix)) = best {
        return Some(fix);
    }
    for f in own() {
        let other: Vec<Value> = if f.ty == "bool" {
            let on = now(f).is_some_and(|v| v == json!(true));
            vec![json!(!on)]
        } else {
            let from = now(f);
            let all = f.enum_values.iter().map(|v| json!(v));
            all.filter(|v| Some(v) != from.as_ref()).collect()
        };
        if let Some(v) = other.into_iter().find(|v| with(f.name, v.clone())) {
            return Some(format!("set \"{}\" to {v}", f.name));
        }
    }
    None
}

/// `meshforge make RECIPE -o DIR`.
pub fn make(recipe: &str, dir: &str) -> CliResult<(Out, u8)> {
    let (text, origin) = run::read_commands(recipe)?;
    let mut r = parse(run::parse_json(&text, &origin)?)?;
    let mut m = assemble(&mut r)?;
    if r.kind {
        kind_fixes(&r, &mut m);
    }

    let mut opts = render::RenderOptions::default_preview();
    opts.style = render::Style::Beauty;
    opts.depth_cue = false;
    let png = render::render_session(&m.session, &visible(&m.session), &opts)?;
    let mut j = m.reply;
    if let Some(w) = j["warnings"].as_array_mut() {
        w.extend(png.warnings.iter().map(|w| json!(w)));
    }
    let dir = Path::new(dir);
    let path = |tail: &str| dir.join(format!("{}{tail}", r.name));
    let show = |p: PathBuf| p.to_string_lossy().into_owned();
    j["files"] = json!({
        "glb": show(path(".glb")), "far_glb": show(path("_far.glb")),
        "png": show(path(".png")), "json": show(path(".json")),
    });
    write_all(
        dir,
        &[
            (path(".glb"), m.glb),
            (path("_far.glb"), m.far_glb),
            (path(".png"), png.bytes),
            (path(".json"), format!("{j}\n").into_bytes()),
        ],
    )?;
    Ok(check::finish(j))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_file_names() {
        assert_eq!(file_name("Old oak barrel!"), "Old_oak_barrel");
        assert_eq!(file_name("../../etc/passwd"), "etc_passwd");
        assert_eq!(file_name("  "), "model");
        assert_eq!(file_name("été"), "t");
    }

    #[test]
    fn recipes_are_checked() {
        for (r, says) in [
            (json!(3), "must be a JSON object"),
            (json!({}), "no \"kind\""),
            (json!({"kind":"barrel","commands":[]}), "not both"),
            (json!({"commands":[],"size":[1,1,1]}), "no field \"size\""),
            (json!({"kind":"barrel","budget":"big"}), "budget 'big'"),
            (json!({"kind":"barrel","budget":{"tris":5}}), "no 'tris'"),
            (json!({"kind":"tree","seed":-1}), "seed"),
        ] {
            let e = parse(r.clone())
                .err()
                .unwrap_or_else(|| panic!("{r} parsed"));
            assert!(e.message.contains(says), "{r}: {}", e.message);
        }
        let r = parse(json!({"kind":"barrel","hoops":2,"budget":{"triangles":800}})).unwrap();
        assert_eq!((r.budget.triangles, r.budget.bytes), (800, 1_000_000));
        let c = json!({"op":"asset","kind":"barrel","name":"barrel","hoops":2});
        assert_eq!(r.commands, [c]);
    }

    #[test]
    fn kinds_go_to_their_op() {
        let table = [Kind {
            kind: "animal",
            op: "animal",
            budget: "animal",
        }];
        assert_eq!(route("animal", &table), (json!({"op":"animal"}), "animal"));
        assert_eq!(
            route("oak", &table),
            (json!({"op":"asset","kind":"oak"}), "prop")
        );
        for k in KINDS {
            assert!(schema::op_spec(k.op).is_some(), "{}", k.op);
            assert!(Budget::named(k.budget).is_some(), "{}", k.budget);
        }
    }

    /// Fields whose words speak of files or paths but that name none
    /// (reviewed by hand).
    const NOT_FILES: &[&str] = &[
        "uv_unwrap.method",
        "helix.output",
        "sweep.tight_turns",
        "pipe.tight_turns",
        "hair_stroke.brush",
    ];

    /// Every field of every op that could name a file is refused in a
    /// recipe, or reviewed above. A new one fails here until someone decides.
    #[test]
    fn no_op_field_reaches_a_file() {
        fn walk(at: &str, fields: &[schema::Field], open: &mut Vec<String>) {
            for f in fields {
                let id = format!("{at}.{}", f.name);
                let text = format!("{} {}", f.name.replace('_', " "), f.doc).to_lowercase();
                let speaks = text.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
                    matches!(
                        w,
                        "file"
                            | "files"
                            | "filename"
                            | "path"
                            | "paths"
                            | "uri"
                            | "uris"
                            | "url"
                            | "urls"
                            | "disk"
                            | "folder"
                            | "dir"
                            | "directory"
                            | "filesystem"
                    )
                });
                // Text, or a shape this test cannot see into. Base64 bytes,
                // numbers and points name nothing.
                let harmless = ["number", "int", "bool", "base64"]
                    .iter()
                    .any(|t| f.ty.starts_with(t));
                let refused = FILE_KEYS.contains(&f.name) && f.ty == "string";
                if speaks && !harmless && !refused && !NOT_FILES.contains(&id.as_str()) {
                    open.push(id.clone());
                }
                walk(&id, f.children, open);
            }
        }
        let mut open = Vec::new();
        for op in schema::OPS {
            walk(op.op, op.fields, &mut open);
        }
        for m in schema::MODIFIER_TYPES {
            walk(m.ty, m.fields, &mut open);
        }
        assert!(
            open.is_empty(),
            "do these name a file? refuse them (FILE_KEYS) or list them in NOT_FILES: {open:#?}"
        );
    }

    #[test]
    fn files_are_refused_at_any_depth() {
        let ok = json!({"op":"pipe","path":[[0,0,0],[0,1,0]],"radius":0.1});
        assert!(refuse_files(0, "pipe", "", &ok).is_ok());
        let e = refuse_files(2, "x", "", &json!({"a":[{"b":{"uri":"f.png"}}]})).unwrap_err();
        assert_eq!(e.fields["field"], "a[0].b.uri");
        assert_eq!(e.code, "file_access");
    }

    /// Runs a recipe, picture aside.
    fn made(recipe: Value) -> CliResult<(Recipe, Made)> {
        let mut r = parse(recipe)?;
        let mut m = assemble(&mut r)?;
        if r.kind {
            kind_fixes(&r, &mut m);
        }
        Ok((r, m))
    }

    fn fix(m: &Made, id: &str) -> String {
        let c = m.reply["checks"].as_array().unwrap().iter();
        let c = c.filter(|c| c["id"] == id).map(|c| c["fix"].clone()).next();
        c.unwrap().as_str().unwrap_or_default().to_string()
    }

    /// Does what a kind recipe's fix says: the changed recipe.
    fn follow(recipe: &Value, fix: &str) -> Value {
        if let Some(i) = fix.find('{') {
            return serde_json::from_str(&fix[i..]).unwrap_or_else(|e| panic!("{e}: {fix}"));
        }
        let (field, to) = fix.split_once("\" to ").unwrap_or_else(|| panic!("{fix}"));
        let field = field.split('"').nth(1).unwrap();
        let mut r = recipe.clone();
        r[field] = serde_json::from_str(to.trim_end_matches(" or fewer")).unwrap();
        r
    }

    #[test]
    fn a_kinds_fixes_work_when_followed() {
        for (recipe, id, says) in [
            (
                json!({"kind":"fence","panels":32,"pickets":16}),
                "triangles",
                "lower \"",
            ),
            (
                json!({"kind":"barrel","budget":{"triangles":1000}}),
                "triangles",
                "lower \"",
            ),
            (
                json!({"kind":"barrel","budget":{"bytes":250000}}),
                "file_size",
                "lower \"",
            ),
            (
                json!({"kind":"chair","center":[1,2,3]}),
                "ground",
                "set \"center\" to [1,0,3]",
            ),
            (
                json!({"kind":"rock","seed":4,"name":"big stone","size":[2,1,2],"budget":{"triangles":120}}),
                "triangles",
                "\"commands\":[{\"op\":\"asset\",\"kind\":\"rock\"",
            ),
        ] {
            let (_, m) = made(recipe.clone()).unwrap();
            let before = failed(&m.reply);
            assert!(before.contains(&id.to_string()), "{recipe}: {before:?}");
            for id in &before {
                let f = fix(&m, id);
                let next = follow(&recipe, &f);
                let (_, m) = made(next.clone()).unwrap_or_else(|e| panic!("{f}: {}", e.message));
                assert!(
                    !failed(&m.reply).contains(id),
                    "{recipe} {id}: {f}\n{}",
                    m.reply
                );
                assert_eq!(
                    m.reply["budget"],
                    if recipe["budget"].is_null() {
                        "prop"
                    } else {
                        "custom"
                    }
                );
            }
            assert!(fix(&m, id).contains(says), "{}", fix(&m, id));
        }
    }

    /// The commands a fix gives repair the model when they are added.
    #[test]
    fn a_command_recipes_fixes_work_when_added() {
        let cube = |n: &str, c: [f64; 3]| json!({"op":"create_primitive","kind":"cube","name":n,"size":0.5,"center":c});
        let paint = |n: &str| json!({"op":"set_material","object":n,"name":"red","color":[1,0,0]});
        let top = json!({"op":"select","object":"a","select":{"faces_facing":[0,1,0]}});
        for (ids, commands) in [
            (
                vec!["materials", "floating"],
                json!([
                    cube("a", [0.0, 0.25, 0.0]),
                    paint("a"),
                    cube("b", [0.0, 1.5, 0.0]),
                    cube("c", [2.0, 1.0, 0.0])
                ]),
            ),
            (
                vec!["ground"],
                json!([cube("a", [0.0, 1.0, 0.0]), paint("a")]),
            ),
            (
                vec!["open_surfaces"],
                json!([cube("a", [0.0, 0.25, 0.0]), paint("a"), top, {"op":"delete_faces","object":"a"}]),
            ),
            (
                vec!["inside_out"],
                json!([cube("a", [0.0, 0.25, 0.0]), paint("a"), {"op":"flip_normals","object":"a","target":"object"}]),
            ),
            (
                vec!["triangles"],
                json!([{"op":"create_primitive","kind":"uv_sphere","name":"a","radius":0.5,"segments":80,"rings":60,"center":[0,0.5,0]}, paint("a")]),
            ),
        ] {
            let (r, m) = made(json!({"commands": commands})).unwrap();
            assert_eq!(failed(&m.reply), ids);
            let mut all = r.commands.clone();
            for id in &ids {
                let (_, c) = m.repairs.iter().find(|x| x.0 == *id).unwrap();
                assert!(fix(&m, id).contains(&c[0].to_string()), "{}", fix(&m, id));
                all.extend(c.iter().cloned());
            }
            let (_, m) = made(json!({"commands": all})).unwrap_or_else(|e| panic!("{}", e.message));
            assert!(m.reply["ok"] == json!(true), "{ids:?}: {}", m.reply);
        }
    }

    /// Too costly at an extreme, and nothing else: (kind, change, checks).
    const COSTLY: &[(&str, &str, &[&str])] = &[
        ("fence", "panels 32", &["triangles"]),
        ("potion_bottle", "segments 128", &["triangles"]),
        ("shield", "segments 128", &["triangles"]),
    ];

    /// The values to try for `asset`'s field `f`: both ends and halfway, every
    /// name, both ways of a switch (`height`: the default asset's).
    fn ends(f: &schema::Field, height: f64) -> Vec<Value> {
        match (f.name, f.range) {
            ("kind" | "name" | "size" | "center", _) => vec![],
            ("rotate_deg", _) => vec![json!(-37), json!(180)],
            // Its range is a share of the height.
            ("seat_height", _) => vec![json!(0.15 * height), json!(0.85 * height)],
            (_, Some(r)) => {
                let (lo, hi) = (r.min.unwrap(), r.max.unwrap());
                if f.ty == "int" {
                    vec![
                        json!(lo as u64),
                        json!((lo + hi) as u64 / 2),
                        json!(hi as u64),
                    ]
                } else {
                    vec![json!(lo), json!(0.5 * (lo + hi)), json!(hi)]
                }
            }
            _ if f.ty == "bool" => vec![json!(false), json!(true)],
            _ if !f.enum_values.is_empty() => f.enum_values.iter().map(|v| json!(v)).collect(),
            _ => panic!("asset.{}: say here which values to try", f.name),
        }
    }

    /// Runs `one` on every case, in parallel; panics with all it returns.
    fn all_pass<T: Sync>(cases: &[T], one: impl Fn(&T, &mut Vec<String>) + Sync) {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut out = Vec::new();
            while let Some(c) = cases.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                one(c, &mut out);
            }
            out
        };
        let threads = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .min(8);
        let mut bad: Vec<String> = std::thread::scope(|s| {
            let t: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
            t.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        bad.sort();
        assert!(
            bad.is_empty(),
            "{} of {} cases:\n{}",
            bad.len(),
            cases.len(),
            bad.join("\n")
        );
    }

    /// Every kind with every pair of its fields, each at both ends and
    /// halfway: every check passes but triangles, file size and the far
    /// version's triangles, which only the kinds here may miss, with a fix
    /// that names the field to lower.
    #[test]
    fn every_kind_passes_with_every_pair_of_fields() {
        const MAY_COST: &[&str] = &["fence", "potion_bottle", "shield", "barrel"];
        let spec = schema::op_spec("asset").unwrap();
        let mut cases: Vec<(&str, Value)> = Vec::new();
        for kind in meshforge::ops::AssetKind::ALL {
            let height = (f64::from(kind.default_size()[1]) * 1e4).round() / 1e4;
            let fields: Vec<_> = kind
                .fields()
                .iter()
                .map(|n| spec.fields.iter().find(|f| f.name == *n).unwrap())
                .collect();
            for (i, a) in fields.iter().enumerate() {
                for b in &fields[i + 1..] {
                    for x in ends(a, height) {
                        for y in ends(b, height) {
                            let mut r = json!({"kind": kind.name()});
                            r[a.name] = x.clone();
                            r[b.name] = y;
                            cases.push((kind.name(), r));
                        }
                    }
                }
            }
        }
        assert!(cases.len() > 300, "{}", cases.len());
        all_pass(&cases, |(kind, recipe), out| {
            let mut r = parse(recipe.clone()).unwrap();
            let mut m = match assemble(&mut r) {
                Ok(m) => m,
                // Another kind's shape, or two that exclude each other.
                Err(e) => {
                    let field = e.fields.get("field").and_then(Value::as_str);
                    if !field.is_some_and(|f| recipe.get(f).is_some()) {
                        out.push(format!("{recipe}: {}", e.message));
                    }
                    return;
                }
            };
            let f = failed(&m.reply);
            if f.is_empty() {
                return;
            }
            kind_fixes(&r, &mut m);
            for id in &f {
                let cost = ["triangles", "file_size", "far_triangles"].contains(&id.as_str());
                let fix = fix(&m, id);
                if !(cost && MAY_COST.contains(kind) && fix.starts_with("lower \"")) {
                    out.push(format!("{recipe}: {id}: {fix}"));
                }
            }
        });
    }

    /// Every kind, as it comes and with each field at both ends and halfway, passes
    /// every check; only the cost may fail, where COSTLY says so.
    #[test]
    fn every_kind_passes_with_every_field() {
        let spec = schema::op_spec("asset").unwrap();
        let field = |n: &str| spec.fields.iter().find(|f| f.name == n).unwrap();
        let mut cases: Vec<(&str, String, Value)> = Vec::new();
        for &kind in field("kind").enum_values {
            let mut add = |what: String, k: &str, v: Value| {
                let mut r = json!({"kind": kind});
                r[k] = v;
                cases.push((kind, what, r));
            };
            add("default".into(), "name", json!(kind));
            let mut one = Session::new();
            run::apply_reply(&mut one, &json!({"op":"asset","kind":kind})).unwrap();
            let b = one.objects()[0].mesh.bounding_box().unwrap();
            let size = b.size().map(f64::from);
            for f in spec.fields {
                for v in ends(f, size[1]) {
                    add(format!("{} {v}", f.name), f.name, v);
                }
            }
            for k in 0..3 {
                for by in [0.5, 2.0] {
                    let mut v = size;
                    v[k] *= by;
                    add(
                        format!("size {} x{by}", ["x", "y", "z"][k]),
                        "size",
                        json!(v),
                    );
                }
            }
            for v in [0.01, 0.1, 1.0, 10.0, 100.0, 1000.0, 10000.0] {
                add(format!("size {v}"), "size", json!([v, v, v]));
            }
        }
        all_pass(&cases, |(kind, what, recipe), out| {
            let mut r = parse(recipe.clone()).unwrap();
            match assemble(&mut r) {
                Ok(mut m) => {
                    let f = failed(&m.reply);
                    let cost = COSTLY.iter().find(|c| (c.0, c.1) == (*kind, what));
                    if cost.map_or(&[][..], |c| c.2) != f {
                        let why: Vec<String> = f.iter().map(|id| fix(&m, id)).collect();
                        let why = why.join(" | ").chars().take(300).collect::<String>();
                        out.push(format!("{kind}, {what}: {f:?} {why}"));
                    }
                    // The fix names a field and a value that passes.
                    if cost.is_some() {
                        kind_fixes(&r, &mut m);
                        for id in &f {
                            let fix = fix(&m, id);
                            let ok = fix.starts_with("lower \"")
                                && made(follow(recipe, &fix))
                                    .is_ok_and(|x| failed(&x.1.reply).is_empty());
                            if !ok {
                                out.push(format!("{kind}, {what}: bad fix for {id}: {fix}"));
                            }
                        }
                    }
                }
                // Another kind's field, or value.
                Err(e) => {
                    let field = e.fields.get("field").and_then(Value::as_str);
                    if !field.is_some_and(|f| what.starts_with(f)) || what.starts_with("size") {
                        out.push(format!("{kind}, {what}: {}", e.message));
                    }
                }
            }
        });
    }
}
