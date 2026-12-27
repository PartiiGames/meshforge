//! The files beside an exported animal: its far version and `creature.json`
//! (joint roles, sizes, sources).

use crate::b64;
use crate::error::{write_file, CliError, CliResult};
use meshforge::command::Session;
use serde_json::{json, Value};
use std::path::Path;

/// After `path` (`bytes` long) was written with the visible objects among
/// `only` (`None` = all): if exactly one of them is an animal, writes
/// `<stem>.far.glb` and `creature.json` in the same folder, and returns
/// their paths. A `creature.json` that describes another file is left
/// alone; `<stem>.creature.json` is written then.
pub fn write_beside(
    session: &mut Session,
    path: &str,
    only: Option<&[String]>,
    bytes: usize,
) -> CliResult<Vec<String>> {
    let animals: Vec<Value> = session
        .objects()
        .iter()
        .filter(|o| !o.hidden && only.is_none_or(|l| l.contains(&o.name)))
        .filter_map(|o| session.creature_report(&o.name))
        .collect();
    let [report] = &animals[..] else {
        return Ok(Vec::new());
    };
    let mut report = report.clone();
    let p = Path::new(path);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("animal").to_string();
    let file = p.file_name().and_then(|s| s.to_str()).unwrap_or(path).to_string();
    let beside = |name: &str| p.with_file_name(name).to_string_lossy().into_owned();
    let mut out = Vec::new();

    let far = report["far_object"].as_str().unwrap_or("").to_string();
    let far = session.object(&far).map(|o| (far.clone(), o.mesh.to_triangles().len()));
    report["far"] = Value::Null;
    if let Some((name, triangles)) = far {
        let cmd = json!({"op":"export_glb","objects":[name],"include_hidden":true,"reply":"full"});
        let reply: Value = serde_json::from_str(&session.apply_json(&cmd.to_string()))
            .map_err(|e| CliError::command("internal", format!("unreadable API reply: {e}")))?;
        let glb = reply["result"]["glb_base64"]
            .as_str()
            .and_then(b64::decode)
            .ok_or_else(|| CliError::command("export", format!("cannot export the far version '{name}'")))?;
        let far_file = format!("{stem}.far.glb");
        let far_path = beside(&far_file);
        write_file(&far_path, &glb)?;
        out.push(far_path);
        report["far"] = json!({"file": far_file, "triangles": triangles, "bytes": glb.len()});
    }
    if let Some(m) = report.as_object_mut() {
        m.remove("far_object");
        m.insert("file".into(), json!(file));
        m.insert("bytes".into(), json!(bytes));
    }
    let mut to = beside("creature.json");
    let other = std::fs::read(&to)
        .ok()
        .is_some_and(|b| serde_json::from_slice::<Value>(&b).map_or(true, |v| v["file"] != json!(file)));
    if other {
        to = beside(&format!("{stem}.creature.json"));
    }
    let text = serde_json::to_string_pretty(&report).expect("plain JSON") + "\n";
    write_file(&to, text.as_bytes())?;
    out.push(to);
    Ok(out)
}
