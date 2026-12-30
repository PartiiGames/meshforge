//! The `.mfs` session file: state that persists between `meshforge apply`
//! calls, so an agent can make many small edits.
//!
//! Format (JSON): `{"format":"meshforge-session","version":2,"meshforge":"0.8.0",
//! "max_faces":N|null,"max_total_faces":N|null (optional),"log_060":N,"log_070":N,"log":[command, ...]}`. The log holds every state-changing
//! command applied so far (file imports are embedded as `import_gltf` /
//! `import_obj` commands with their data), and loading replays it through
//! `Session::apply_json`. The kernel is deterministic, so replay rebuilds the
//! exact state: polygons (quads stay quads), names, face/vertex ids, selections
//! and the undo/redo history. `query`, `export_glb` and `list_checkpoints` are not logged (they
//! change nothing, and replaying an export would rewrite files).
//!
//! A file of meshforge 0.6.0 opens to what it was when saved, one of an older
//! version to what 0.6.0 opened it to (`bisect` aside). `log_060`
//! says how many commands at the start of the log meshforge 0.6.0 or older
//! ran: they replay by its rules (`Session::set_replay_060`), also after
//! this version has added commands and saved the file. A file without the
//! field was written by such a version: all of its commands do.
//!
//! `log_070` says the same of 0.7.0: the commands from `log_060` up to there
//! replay by its rules (`Session::set_replay_070`), later ones by today's.
//! 0.7.0 did not write it: the commands of a format 1 file are all 0.7.0's or
//! older. 0.7.0 refuses format 2, which it would save without the field, and
//! so pass new commands off as its own. A file stays format 1 until it logs
//! its first command by today's rules, so that 0.7.0 can still open one that
//! was only looked at.
//!
//! The next version that changes a rule must add a count of its own and
//! raise [`VERSION`] again, for the same reason.

use crate::error::{read_file, CliError, CliResult};
use meshforge::command::Session;
use serde_json::{json, Value};

pub const FORMAT: &str = "meshforge-session";
pub const VERSION: u64 = 2;

/// Ops that never change session state (skipped in the log).
const READ_ONLY: &[&str] = &[
    "query",
    "export_glb",
    "export_obj",
    "export_ply",
    "export_3mf",
    "list_checkpoints",
];

pub struct SessionFile {
    pub path: String,
    /// The file existed when opened (a new session is only written once it
    /// has something in it).
    pub existed: bool,
    pub log: Vec<Value>,
    /// How many commands at the start of `log` replay by the rules of
    /// meshforge 0.6.0.
    log_060: usize,
    /// How many (those included) by the rules of 0.7.0 or older.
    log_070: usize,
    pub max_faces: Option<u64>,
    pub max_total_faces: Option<u64>,
}

/// True if `path` starts like a session file (whatever its extension).
pub fn looks_like_session(path: &str) -> bool {
    use std::io::Read;
    let mut head = [0u8; 64];
    std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .map(|n| String::from_utf8_lossy(&head[..n]).contains(FORMAT))
        .unwrap_or(false)
}

pub fn is_logged(cmd: &Value) -> bool {
    !cmd.get("op")
        .and_then(Value::as_str)
        .is_some_and(|op| READ_ONLY.contains(&op))
}

/// The command as logged: defaults that a later meshforge version may
/// change are written in, so a saved session replays to the same result.
/// `uv_unwrap` without `quality` logs the quality it ran with, and
/// `import_gltf` that it kept the node tree, `animal` the version it drew.
pub fn pin_defaults(cmd: &Value) -> Value {
    let mut c = cmd.clone();
    if c.get("op").and_then(Value::as_str) == Some("uv_unwrap") {
        if let Some(o) = c.as_object_mut() {
            o.entry("quality")
                .or_insert_with(|| Value::from(default_uv_quality()));
        }
    }
    if c.get("op").and_then(Value::as_str) == Some("import_gltf") {
        if let Some(o) = c.as_object_mut() {
            o.entry("keep_nodes").or_insert_with(|| Value::from(true));
        }
    }
    if c.get("op").and_then(Value::as_str) == Some("animal") {
        if let Some(o) = c.as_object_mut() {
            if o.get("version").is_none_or(Value::is_null) {
                let v = meshforge::ops::creature::ANIMAL_SPEC_VERSION;
                o.insert("version".into(), v.into());
            }
        }
    }
    c
}

/// A logged command read back from a session file. Since `quality`
/// existed, every logged `uv_unwrap` carries it ([`pin_defaults`]), so one
/// without it was written by an older meshforge (meshforge 0.4.0 or
/// earlier, version in the file's `meshforge` field), whose unwrap is
/// today's `quality: "high"`: replay it that way so old sessions keep their
/// layouts (and are saved with the quality written in). Likewise an
/// `import_gltf` without `keep_nodes` predates node trees.
fn pin_legacy(cmd: &mut Value) {
    if cmd.get("op").and_then(Value::as_str) == Some("uv_unwrap") {
        if let Some(o) = cmd.as_object_mut() {
            o.entry("quality").or_insert_with(|| Value::from("high"));
        }
    }
    if cmd.get("op").and_then(Value::as_str) == Some("import_gltf") {
        if let Some(o) = cmd.as_object_mut() {
            o.entry("keep_nodes").or_insert_with(|| Value::from(false));
        }
    }
}

/// The `uv_unwrap` quality used when a command names none.
fn default_uv_quality() -> &'static str {
    match meshforge::uv::UnwrapOptions::default().quality {
        meshforge::uv::UvQuality::Standard => "standard",
        meshforge::uv::UvQuality::High => "high",
    }
}

impl SessionFile {
    /// Opens `path` (a missing file is a new, empty session) and replays it.
    pub fn open(path: &str) -> CliResult<(SessionFile, Session)> {
        let mut sf = SessionFile {
            path: path.to_string(),
            existed: std::path::Path::new(path).exists(),
            log: Vec::new(),
            log_060: 0,
            log_070: 0,
            max_faces: None,
            max_total_faces: None,
        };
        let mut session = Session::new();
        if !std::path::Path::new(path).exists() {
            return Ok((sf, session));
        }
        let bytes = read_file(path)?;
        let v: Value = serde_json::from_slice(&bytes).map_err(|e| {
            CliError::io(format!("'{path}' is not a meshforge session file: {e}"))
                .hint("session files are written by 'meshforge apply --session FILE.mfs'; delete it to start over")
        })?;
        if v["format"] != json!(FORMAT) {
            return Err(CliError::io(format!("'{path}' is not a meshforge session file"))
                .hint("pass a .mfs file written by 'meshforge apply --session', or a new path to start one"));
        }
        let version = v["version"].as_u64();
        if !version.is_some_and(|n| (1..=VERSION).contains(&n)) {
            let hint = match v["meshforge"].as_str() {
                Some(m) if version > Some(VERSION) => {
                    format!("open it with meshforge {m}, which saved it, or a later one")
                }
                _ => "rebuild the session from its source commands with this meshforge version"
                    .into(),
            };
            return Err(CliError::io(format!(
                "'{path}' is session format version {}, this meshforge reads 1 to {VERSION}",
                v["version"]
            ))
            .hint(hint));
        }
        sf.max_faces = v["max_faces"].as_u64();
        sf.max_total_faces = v["max_total_faces"].as_u64();
        // Replay under the limits the session was built with.
        crate::limits::apply(&mut session, sf.max_faces, sf.max_total_faces);
        sf.log = v["log"].as_array().cloned().unwrap_or_default();
        for cmd in &mut sf.log {
            pin_legacy(cmd);
        }
        let n = sf.log.len();
        let old = |key: &str, last: &str| match v.get(key) {
            // Format 1 without it: older than the field.
            None if version == Some(1) => Ok(n),
            // (More than there are: all of them.)
            Some(k) if k.is_u64() => Ok(k
                .as_u64()
                .map_or(n, |k| usize::try_from(k).map_or(n, |k| k.min(n)))),
            k => Err(CliError::io(format!(
                "'{path}': {key} must be a whole number of commands, not {}",
                k.unwrap_or(&Value::Null)
            ))
            .hint(format!(
                "{key} is written by meshforge: restore the file, or set it to how many \
                 commands at the start of the log meshforge {last} or older ran"
            ))),
        };
        sf.log_060 = old("log_060", "0.6.0")?;
        // (0.7.0 kept no such field: in its files nobody wrote it.)
        sf.log_070 = if version == Some(1) {
            n
        } else {
            old("log_070", "0.7.0")?
        };
        for (i, cmd) in sf.log.iter().enumerate() {
            session.set_replay_060(i < sf.log_060);
            session.set_replay_070(i < sf.log_070);
            let reply: Value =
                serde_json::from_str(&session.apply_json(&cmd.to_string())).unwrap_or(Value::Null);
            if reply["ok"] != json!(true) {
                let msg = reply["error"]["message"]
                    .as_str()
                    .unwrap_or("unknown error");
                return Err(CliError::command("session_replay", format!(
                    "'{path}': replaying logged command {i} ({}) failed: {msg}",
                    cmd["op"].as_str().unwrap_or("?")
                ))
                .hint(format!("the file was written by meshforge {} and this is {}; rebuild the session from your commands", v["meshforge"].as_str().unwrap_or("?"), env!("CARGO_PKG_VERSION"))));
            }
        }
        session.set_replay_060(false);
        session.set_replay_070(false);
        Ok((sf, session))
    }

    pub fn push(&mut self, cmd: &Value) {
        if is_logged(cmd) {
            self.log.push(pin_defaults(cmd));
        }
    }

    /// Writes the file atomically (temp file + rename).
    pub fn save(&self) -> CliResult<()> {
        let mut v = json!({
            "format": FORMAT, "version": VERSION, "meshforge": env!("CARGO_PKG_VERSION"),
            "max_faces": self.max_faces, "max_total_faces": self.max_total_faces, "log_060": self.log_060,
            "log_070": self.log_070, "log": self.log,
        });
        if self.log_070 == self.log.len() {
            // Nothing in it is newer than 0.7.0: as that wrote it.
            v["version"] = json!(1);
            v.as_object_mut().expect("an object").remove("log_070");
        }
        let tmp = format!("{}.tmp{}", self.path, tmp_suffix());
        let text = v.to_string();
        let json = crate::make::JSON.load(std::sync::atomic::Ordering::SeqCst);
        crate::wall::saving(json, || {
            crate::error::write_file(&tmp, text.as_bytes())?;
            std::fs::rename(&tmp, &self.path).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                CliError::io(format!("cannot write session '{}': {e}", self.path))
                    .hint("check that the directory is writable")
            })
        })
    }
}

/// A suffix that keeps concurrent writers' temp files apart: the process id
/// natively; under WASI (no process ids) the clock's nanoseconds.
fn tmp_suffix() -> u128 {
    #[cfg(not(target_os = "wasi"))]
    {
        u128::from(std::process::id())
    }
    #[cfg(target_os = "wasi")]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    }
}
