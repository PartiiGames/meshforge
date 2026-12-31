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
//!
//! [`SessionFile::save`] replaces only the file that was opened: if another
//! call has saved it since, this one ends with `session_changed` instead of
//! dropping the other's commands. So that this is rare, calls that will write
//! take turns ([`turns`]) from opening the file to saving it. The first save in a later format keeps the
//! old file as `FILE.v1.bak`, for the versions that cannot read the new one.

use crate::error::{read_file, CliError, CliResult};
use meshforge::command::Session;
use serde_json::{json, Value};
use std::fs::{self, File};
use std::hash::Hasher;
use std::io::{ErrorKind, Read, Write};
use std::path::Path;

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
    /// Keeps other calls that will write waiting until this one is done.
    _turn: Option<turns::Lock>,
    /// What the file was when opened; none: a new session, which is only
    /// written once it has something in it.
    opened: Option<Opened>,
    pub log: Vec<Value>,
    /// How many commands at the start of `log` replay by the rules of
    /// meshforge 0.6.0.
    log_060: usize,
    /// How many (those included) by the rules of 0.7.0 or older.
    log_070: usize,
    pub max_faces: Option<u64>,
    pub max_total_faces: Option<u64>,
}

struct Opened {
    version: u64,
    stamp: (usize, u64),
    /// Commands in the log.
    logged: usize,
}

/// What [`SessionFile::save`] did.
pub struct Saved {
    pub version: u64,
    /// The copy of the file in its older format.
    pub backup: Option<String>,
}

/// Tells one content from another (within this process).
fn stamp(bytes: &[u8]) -> (usize, u64) {
    let mut h = std::hash::DefaultHasher::new();
    h.write(bytes);
    (bytes.len(), h.finish())
}

/// Tells whether a file was replaced, without reading it. (On Unix while the
/// old one is held open: then its number is not given to a new file.)
fn identity(m: &fs::Metadata) -> (u64, Option<std::time::SystemTime>, [u64; 2]) {
    #[cfg(unix)]
    let number = {
        use std::os::unix::fs::MetadataExt;
        [m.dev(), m.ino()]
    };
    #[cfg(not(unix))]
    let number = [0; 2];
    (m.len(), m.modified().ok(), number)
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
        Self::open_as(path, None)
    }

    /// The same for a call that is going to save it: it waits for its turn.
    pub fn open_to_write(path: &str) -> CliResult<(SessionFile, Session)> {
        Self::open_as(path, turns::to_write(path))
    }

    fn open_as(path: &str, turn: Option<turns::Lock>) -> CliResult<(SessionFile, Session)> {
        let mut sf = SessionFile {
            path: path.to_string(),
            _turn: turn,
            opened: None,
            log: Vec::new(),
            log_060: 0,
            log_070: 0,
            max_faces: None,
            max_total_faces: None,
        };
        let mut session = Session::new();
        if !Path::new(path).exists() {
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
        sf.opened = Some(Opened {
            version: version.unwrap_or(VERSION),
            stamp: stamp(&bytes),
            logged: n,
        });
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

    /// The file was there when it was opened.
    pub fn existed(&self) -> bool {
        self.opened.is_some()
    }

    /// The format of the file that was opened.
    pub fn version(&self) -> Option<u64> {
        self.opened.as_ref().map(|o| o.version)
    }

    /// Commands were logged since it was opened.
    pub fn grown(&self) -> bool {
        self.log.len() > self.opened.as_ref().map_or(0, |o| o.logged)
    }

    /// Writes the file: a temporary one that takes its place in one step, if
    /// it still is the one that was opened. `keep`: when this raises its
    /// format, the old one stays as a copy.
    pub fn save(&self, keep: bool) -> CliResult<Saved> {
        let mut v = json!({
            "format": FORMAT, "version": VERSION, "meshforge": env!("CARGO_PKG_VERSION"),
            "max_faces": self.max_faces, "max_total_faces": self.max_total_faces, "log_060": self.log_060,
            "log_070": self.log_070, "log": self.log,
        });
        let mut version = VERSION;
        if self.log_070 == self.log.len() {
            // Nothing in it is newer than 0.7.0: as that wrote it.
            version = 1;
            v["version"] = json!(1);
            v.as_object_mut().expect("an object").remove("log_070");
        }
        let tmp = format!("{}.tmp{}", self.path, tmp_suffix());
        let text = v.to_string();
        let json = crate::make::JSON.load(std::sync::atomic::Ordering::SeqCst);
        crate::wall::saving(json, || {
            let r = crate::error::write_file(&tmp, text.as_bytes())
                .and_then(|()| self.replace(&tmp, version, keep));
            if r.is_err() {
                let _ = fs::remove_file(&tmp);
            }
            r.map(|backup| Saved { version, backup })
        })
    }

    /// Puts `tmp` in the place of the file that was opened.
    fn replace(&self, tmp: &str, version: u64, keep: bool) -> CliResult<Option<String>> {
        let path = &self.path;
        let cannot = |e: std::io::Error| {
            CliError::io(format!("cannot write session '{path}': {e}"))
                .hint("check that the directory is writable")
        };
        let _alone = turns::to_save(path);
        let Some(was) = &self.opened else {
            // A second name for a file is refused where there is one.
            match fs::hard_link(tmp, path) {
                Ok(()) => drop(fs::remove_file(tmp)),
                Err(_) if Path::new(path).exists() => return Err(self.changed()),
                // (No hard links here, or a link to nothing.)
                Err(_) => fs::rename(tmp, path).map_err(cannot)?,
            }
            return Ok(None);
        };
        let mut now = File::open(path).map_err(|e| match e.kind() {
            ErrorKind::NotFound => self.changed(),
            _ => cannot(e),
        })?;
        let id = identity(&now.metadata().map_err(cannot)?);
        let mut bytes = Vec::new();
        now.read_to_end(&mut bytes).map_err(cannot)?;
        if stamp(&bytes) != was.stamp {
            return Err(self.changed());
        }
        let backup = (keep && was.version < version)
            .then(|| back_up(path, was.version, &bytes))
            .transpose()?;
        // Windows may refuse to replace a file that is open.
        #[cfg(not(unix))]
        drop(now);
        if !fs::metadata(path).is_ok_and(|m| identity(&m) == id) {
            return Err(self.changed());
        }
        fs::rename(tmp, path).map_err(cannot)?;
        Ok(backup)
    }

    fn changed(&self) -> CliError {
        CliError::command(
            "session_changed",
            format!(
                "'{}' is not the file this call opened: another call saved or removed it meanwhile",
                self.path
            ),
        )
        .hint(
            "run it again: it then starts from the file as it is now. Nothing of this call is in \
             the session, and files it wrote (-o, exports) lack the other call's changes. It happens \
             when a call takes longer than others wait for it, or two make a new file at once",
        )
    }
}

/// Locks between calls on one session file. There are two. A call that will
/// write holds the first from opening the file to saving it, so that calls at
/// the same time do their work one after the other. Because a call can take
/// minutes, others wait for it only so long and then go on; then it is the
/// check in [`SessionFile::replace`] that decides who may save. The second
/// is held for that check and the rename alone, so that no two calls are
/// there at once, whoever waited for what.
///
/// The system lets go of a lock when its holder ends, however that happens.
/// Where there are no locks (a network drive, another system) `None` comes
/// at once, and the check stands alone.
mod turns {
    use std::time::{Duration, Instant};

    /// Calls take some milliseconds, up to a second or so: ten seconds let a
    /// long queue of those through, and are short beside the time after which
    /// those who start such calls usually give up on them.
    const TURN: Duration = Duration::from_secs(10);
    /// Checking and renaming take milliseconds: this is only ever reached
    /// when the holder is stopped.
    const SAVE: Duration = Duration::from_secs(2);

    pub fn to_write(path: &str) -> Option<Lock> {
        until(TURN, || sys::turn(path))
    }

    pub fn to_save(path: &str) -> Option<Lock> {
        until(SAVE, || sys::save(path))
    }

    pub use sys::Lock;

    #[cfg_attr(
        not(any(target_os = "linux", target_os = "macos", windows)),
        allow(dead_code)
    )]
    enum Try {
        Got(Lock),
        Held,
        /// No locks here, or no file.
        None,
    }

    fn until(limit: Duration, mut attempt: impl FnMut() -> Try) -> Option<Lock> {
        let end = Instant::now() + limit;
        loop {
            match attempt() {
                Try::Got(l) => return Some(l),
                Try::Held if Instant::now() < end => std::thread::sleep(Duration::from_millis(3)),
                _ => return None,
            }
        }
    }

    /// `flock` on the session file, and on its folder. No file of our own.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[allow(unsafe_code)]
    mod sys {
        use super::Try;
        use std::fs::{metadata, File};
        use std::io::{Error, ErrorKind};
        use std::os::fd::AsRawFd;
        use std::path::Path;

        pub struct Lock(#[allow(dead_code)] File);

        unsafe extern "C" {
            fn flock(fd: i32, how: i32) -> i32;
        }
        const EXCLUSIVE_NOW: i32 = 2 | 4;

        fn lock(f: File) -> Try {
            // SAFETY: takes two numbers; the file is open.
            if unsafe { flock(f.as_raw_fd(), EXCLUSIVE_NOW) } == 0 {
                Try::Got(Lock(f))
            } else if Error::last_os_error().kind() == ErrorKind::WouldBlock {
                Try::Held
            } else {
                Try::None
            }
        }

        pub(super) fn turn(path: &str) -> Try {
            let Ok(f) = File::open(path) else {
                return Try::None;
            };
            match lock(f) {
                // The holder before put another file in its place: that one
                // is to be locked.
                Try::Got(Lock(f)) if !same(&f, path) => Try::Held,
                t => t,
            }
        }

        fn same(f: &File, path: &str) -> bool {
            let id = |m: std::io::Result<_>| m.ok().map(|m| super::super::identity(&m).2);
            id(f.metadata()) == id(metadata(path))
        }

        pub(super) fn save(path: &str) -> Try {
            let dir = Path::new(path).parent();
            let dir = dir.filter(|d| !d.as_os_str().is_empty());
            File::open(dir.unwrap_or(Path::new("."))).map_or(Try::None, lock)
        }
    }

    /// Two small files beside the session that only one call can have open.
    /// The system removes them when it closes them.
    #[cfg(windows)]
    mod sys {
        use super::Try;
        use std::fs::File;
        use std::os::windows::fs::OpenOptionsExt;

        pub struct Lock(#[allow(dead_code)] File);

        const WRITE_AND_DELETE: u32 = 0x4000_0000 | 0x0001_0000;
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        const ACCESS_DENIED: i32 = 5;
        const SHARING_VIOLATION: i32 = 32;

        fn lock(path: String) -> Try {
            let mut how = File::options();
            how.write(true)
                .create(true)
                .access_mode(WRITE_AND_DELETE)
                .share_mode(0)
                .custom_flags(DELETE_ON_CLOSE);
            for _ in 0..20 {
                match how.open(&path) {
                    Ok(f) => return Try::Got(Lock(f)),
                    Err(e) => match e.raw_os_error() {
                        Some(SHARING_VIOLATION) => return Try::Held,
                        // It is being removed, or we may not write here.
                        Some(ACCESS_DENIED) => {}
                        _ => return Try::None,
                    },
                }
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            Try::None
        }

        pub(super) fn turn(path: &str) -> Try {
            lock(format!("{path}.turn"))
        }

        pub(super) fn save(path: &str) -> Try {
            lock(format!("{path}.saving"))
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    mod sys {
        use super::Try;

        pub enum Lock {}

        pub(super) fn turn(_: &str) -> Try {
            Try::None
        }

        pub(super) fn save(_: &str) -> Try {
            Try::None
        }
    }
}

/// Keeps `bytes`, the session file at `path` in format `version`, as
/// `PATH.v1.bak`, or `PATH.v1-2.bak` and so on where another file has that
/// name. A copy that is there already is not made again.
fn back_up(path: &str, version: u64, bytes: &[u8]) -> CliResult<String> {
    let tmp = format!("{path}.v{version}.bak.tmp{}", tmp_suffix());
    let write = |mut f: File| f.write_all(bytes).and_then(|()| f.sync_all());
    let made = File::create(&tmp).and_then(write).and_then(|()| {
        for i in 1.. {
            let more = if i > 1 {
                format!("-{i}")
            } else {
                String::new()
            };
            let name = format!("{path}.v{version}{more}.bak");
            // (Unlike a rename, a link never takes the place of a file.)
            let r = fs::hard_link(&tmp, &name).or_else(|e| {
                if e.kind() == ErrorKind::AlreadyExists {
                    return Err(e);
                }
                // No hard links here.
                let f = File::create_new(&name)?;
                write(f).inspect_err(|_| drop(fs::remove_file(&name)))
            });
            match r {
                Ok(()) => return Ok(name),
                Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
                Err(_) if fs::read(&name).is_ok_and(|b| b == bytes) => return Ok(name),
                Err(_) => {}
            }
        }
        unreachable!("a name is free")
    });
    let _ = fs::remove_file(&tmp);
    made.map_err(|e| {
        CliError::io(format!(
            "cannot keep a copy of session '{path}', which this call would raise from format {version}: {e}"
        ))
        .hint("make room or allow new files in its folder; --no-session-backup saves without the copy, and then older versions of meshforge cannot open the session any more")
    })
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
