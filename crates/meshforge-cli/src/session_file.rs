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
//! Calls that will write take turns ([`turns`]) from opening the file to
//! saving it; one that does not get its turn ends with `session_busy` before
//! it does anything. [`SessionFile::save`] also replaces only the file that
//! was opened: if it is another by then (made or saved by a program that takes
//! no turns, or where there are no locks), the call ends with
//! `session_changed` instead of dropping what is in it. The first save in a
//! later format keeps the old file as `FILE.v1.bak`, for the versions that
//! cannot read the new one.

use crate::error::{read_file, CliError, CliResult};
use meshforge::command::Session;
use serde_json::{json, Value};
use std::fs::{self, File};
use std::hash::Hasher;
use std::io::{ErrorKind, Read, Seek, Write};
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
    stamp: (u64, u64),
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
fn stamp(mut r: impl Read) -> std::io::Result<(u64, u64)> {
    let mut h = std::hash::DefaultHasher::new();
    let mut len = 0;
    pieces(&mut r, &mut |piece| {
        h.write(piece);
        len += piece.len() as u64;
        Ok(())
    })?;
    Ok((len, h.finish()))
}

/// All of `r`, a piece at a time, as a session can be large and memory short.
/// They are of one size but for the last. (`std::io::copy` brings code of its
/// own for every kind of file there is.)
fn pieces(
    mut r: &mut dyn Read,
    each: &mut dyn FnMut(&[u8]) -> std::io::Result<()>,
) -> std::io::Result<()> {
    const PIECE: u64 = 1 << 16;
    let mut piece = Vec::with_capacity(PIECE as usize);
    loop {
        piece.clear();
        if (&mut r).take(PIECE).read_to_end(&mut piece)? == 0 {
            return Ok(());
        }
        each(&piece)?;
    }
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
        Self::open_as(path, None, false)
    }

    /// The same for a call that is going to save it: it waits for its turn.
    /// `lock`: false for a caller who keeps other calls away himself.
    pub fn open_to_write(path: &str, lock: bool) -> CliResult<(SessionFile, Session)> {
        if !lock {
            return Self::open(path);
        }
        match turns::to_write(path) {
            Some(turns::Turn::Got(l)) => Self::open_as(path, Some(l), false),
            // (One made since then is another call's, and stays: see `replace`.)
            Some(turns::Turn::NoFile) => Self::open_as(path, None, true),
            Some(turns::Turn::NoLocks) => Self::open(path),
            None => Err(CliError::command(
                "session_busy",
                format!(
                    "another call is working on session '{path}' and has not ended within {} seconds",
                    turns::TURN.as_secs()
                ),
            )
            .hint(
                "try again when it is done: this call has run and written nothing. If you hold a \
                 lock (flock) on the session file yourself, pass --no-session-lock",
            )),
        }
    }

    fn open_as(
        path: &str,
        turn: Option<turns::Lock>,
        new: bool,
    ) -> CliResult<(SessionFile, Session)> {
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
        if new || !Path::new(path).exists() {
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
            stamp: stamp(&bytes[..])
                .map_err(|e| CliError::io(format!("cannot read '{path}': {e}")))?,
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
        let text = v.to_string();
        let json = crate::make::JSON.load(std::sync::atomic::Ordering::SeqCst);
        crate::wall::saving(json, || {
            crate::error::make_parents(&self.path)?;
            let cannot = |e| self.cannot(e);
            let (tmp, mut f) =
                new_file(&format!("{}.tmp", self.path), self.like()).map_err(|e| {
                    match e.kind() {
                        ErrorKind::NotFound if self.existed() => self.changed(),
                        _ => cannot(e),
                    }
                })?;
            let r = f.write_all(text.as_bytes()).map_err(cannot).and_then(|()| {
                drop(f); // (Windows renames no open file.)
                self.replace(&tmp, version, keep)
            });
            if r.is_err() {
                let _ = fs::remove_file(&tmp);
            }
            r.map(|backup| Saved { version, backup })
        })
    }

    /// Puts `tmp` in the place of the file that was opened.
    fn replace(&self, tmp: &str, version: u64, keep: bool) -> CliResult<Option<String>> {
        let path = &self.path;
        let cannot = |e| self.cannot(e);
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
        if stamp(&mut now).map_err(cannot)? != was.stamp {
            return Err(self.changed());
        }
        let backup = (keep && was.version < version)
            .then(|| back_up(path, was.version, &mut now, was.stamp))
            .transpose()?;
        // Windows, and a network drive of its kind (which has no locks for
        // us), may refuse to replace a file that is open.
        let _open = (cfg!(unix) && self._turn.is_some()).then_some(now);
        if !fs::metadata(path).is_ok_and(|m| identity(&m) == id) {
            return Err(self.changed());
        }
        fs::rename(tmp, path).map_err(cannot)?;
        Ok(backup)
    }

    /// The file whose place the new one takes.
    fn like(&self) -> Option<&str> {
        self.opened.is_some().then_some(self.path.as_str())
    }

    fn cannot(&self, e: std::io::Error) -> CliError {
        CliError::io(format!("cannot write session '{}': {e}", self.path))
            .hint("check that the directory is writable")
    }

    fn changed(&self) -> CliError {
        CliError::command(
            "session_changed",
            format!(
                "'{}' is not the file this call opened: it was saved, made or removed meanwhile",
                self.path
            ),
        )
        .hint(
            "run it again: it then starts from the file as it is now. Nothing of this call is in \
             the session, and files it wrote (-o, exports) lack what is new there. It happens \
             when two calls make a new file at once, when another program or a call with \
             --no-session-lock saves the file, and where there are no locks (Windows, some \
             network drives)",
        )
    }
}

/// One lock per session file. A call that will write holds it from opening
/// the file to having saved it, so calls at the same time do their work one
/// after the other. Whoever does not get it in time does nothing at all: it
/// is the call that has worked for minutes that saves, and the others that try
/// again.
///
/// The system lets go of a lock when its holder ends, however that happens.
/// Where there are no locks (Windows, some network drives), the check in
/// [`SessionFile::replace`] stands alone.
mod turns {
    use std::time::{Duration, Instant};

    /// Calls take some milliseconds, up to a second or so: this lets a long
    /// queue of those through.
    pub const TURN: Duration = Duration::from_secs(30);

    #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
    pub enum Turn {
        Got(Lock),
        /// Nothing to lock: two calls that make a file are told apart when
        /// they do.
        NoFile,
        NoLocks,
    }

    pub use sys::Lock;

    /// None: another call has it, and kept it.
    pub fn to_write(path: &str) -> Option<Turn> {
        let end = Instant::now() + TURN;
        loop {
            let t = sys::turn(path);
            if t.is_some() || Instant::now() >= end {
                return t;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    /// `flock` on the session file itself.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[allow(unsafe_code)]
    mod sys {
        use super::Turn;
        use std::fs::{metadata, File};
        use std::io::{Error, ErrorKind, Read, Result};
        use std::os::fd::AsRawFd;

        pub struct Lock(#[allow(dead_code)] File);

        unsafe extern "C" {
            fn flock(fd: i32, how: i32) -> i32;
        }
        const EXCLUSIVE_NOW: i32 = 2 | 4;
        const NOT_FOR_WRITING: i32 = 9; // EBADF

        pub fn turn(path: &str) -> Option<Turn> {
            turn_if(path, |path| File::open(path)?.read(&mut [0]))
        }

        /// `look` reads the file through another descriptor.
        fn turn_if(path: &str, look: impl Fn(&str) -> Result<usize>) -> Option<Turn> {
            match metadata(path) {
                Ok(m) if m.is_file() => {}
                Err(e) if e.kind() == ErrorKind::NotFound => return Some(Turn::NoFile),
                _ => return Some(Turn::NoLocks),
            }
            let lock = |f: File| {
                // SAFETY: takes two numbers; the file is open.
                match unsafe { flock(f.as_raw_fd(), EXCLUSIVE_NOW) } {
                    0 => Ok(f),
                    _ => Err(Error::last_os_error()),
                }
            };
            // Only for reading: who watches the file would hear of every look
            // at one open for writing. But NFS locks no other.
            let f = File::open(path).and_then(lock).or_else(|e| {
                if e.raw_os_error() != Some(NOT_FOR_WRITING) {
                    return Err(e);
                }
                (File::options().read(true).write(true).open(path)).and_then(lock)
            });
            let f = match f {
                Ok(f) => f,
                Err(e) => {
                    // (Gone just now, or a signal came: look again.)
                    use ErrorKind::{Interrupted, NotFound, WouldBlock};
                    let again = matches!(e.kind(), WouldBlock | NotFound | Interrupted);
                    return (!again).then_some(Turn::NoLocks);
                }
            };
            // The holder before put another file in its place: that one is to
            // be locked.
            let id = |m: Result<_>| m.ok().map(|m| super::super::identity(&m).2);
            if id(f.metadata()) != id(metadata(path)) {
                return None;
            }
            // On a Windows share this lock keeps out every other descriptor,
            // also those this call reads and replaces the file with.
            if look(path).is_err() {
                return Some(Turn::NoLocks); // (closing `f` unlocks)
            }
            Some(Turn::Got(Lock(f)))
        }

        #[cfg(test)]
        mod tests {
            use super::*;

            #[test]
            fn a_lock_that_keeps_its_own_call_out_is_given_back() {
                let d = std::env::temp_dir().join(format!("mf-turn-{}", std::process::id()));
                std::fs::create_dir_all(&d).unwrap();
                let f = d.join("a.mfs");
                let p = f.to_str().unwrap();
                assert!(matches!(turn(p), Some(Turn::NoFile)));
                std::fs::write(&f, "x").unwrap();
                let no = |_: &str| Err(ErrorKind::PermissionDenied.into());
                assert!(matches!(turn_if(p, no), Some(Turn::NoLocks)));
                // It is free again, and a lock that is held is seen.
                let held = turn(p);
                assert!(matches!(held, Some(Turn::Got(_))));
                assert!(turn(p).is_none());
                drop(held);
                assert!(matches!(turn(p), Some(Turn::Got(_))));
                // Not a file: nothing to wait for.
                assert!(matches!(turn(d.to_str().unwrap()), Some(Turn::NoLocks)));
                let _ = std::fs::remove_dir_all(&d);
            }
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    mod sys {
        pub enum Lock {}

        pub fn turn(_: &str) -> Option<super::Turn> {
            Some(super::Turn::NoLocks)
        }
    }
}

/// Keeps the session file at `path`, open as `now`, in format `version`, as
/// `PATH.v1.bak`, or `PATH.v1-2.bak` and so on where another file has that
/// name. A copy that is there already is not made again.
fn back_up(path: &str, version: u64, now: &mut File, content: (u64, u64)) -> CliResult<String> {
    let mut write = |mut f: File| {
        now.rewind()?;
        pieces(now, &mut |piece| f.write_all(piece))?;
        synced(f.sync_all())
    };
    let same = |name: &str| File::open(name).and_then(stamp).is_ok_and(|s| s == content);
    let made = new_file(&format!("{path}.v{version}.bak.tmp"), Some(path)).and_then(|(tmp, f)| {
        let r = write(f).and_then(|()| {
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
                    let f = create_new(&name, Some(path))?;
                    write(f).inspect_err(|_| drop(fs::remove_file(&name)))
                });
                match r {
                    Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
                    Err(_) if !same(&name) => {}
                    _ => return Ok(name),
                }
            }
            unreachable!("a name is free")
        });
        let _ = fs::remove_file(&tmp);
        r
    });
    made.map_err(|e| {
        CliError::io(format!(
            "cannot keep a copy of session '{path}', which this call would raise from format {version}: {e}"
        ))
        .hint("make room or allow new files in its folder, and run it again (files this call wrote, with -o or exports, are there already); --no-session-backup saves without the copy, and then older versions of meshforge cannot open the session any more")
    })
}

/// A drive that cannot do it (`F_FULLFSYNC` on a Windows share) is no reason
/// to end the call; one that is full or broken is.
fn synced(r: std::io::Result<()>) -> std::io::Result<()> {
    let cannot: &[i32] = if cfg!(target_os = "macos") {
        &[22, 25, 45, 102] // EINVAL, ENOTTY, ENOTSUP, EOPNOTSUPP
    } else if cfg!(target_os = "linux") {
        &[22, 38, 95] // EINVAL, ENOSYS, EOPNOTSUPP
    } else {
        &[]
    };
    r.or_else(|e| match e.raw_os_error() {
        Some(n) if cannot.contains(&n) => Ok(()),
        _ => Err(e),
    })
}

/// Makes a file that is not there, whatever the name: a file left behind by
/// a call that was killed can be a second name of the session itself.
fn new_file(start: &str, like: Option<&str>) -> std::io::Result<(String, File)> {
    let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    #[cfg(not(target_os = "wasi"))]
    let id = std::process::id();
    #[cfg(target_os = "wasi")]
    let id = 0_u32; // (it has no processes)
    let clock = clock.map_or(0, |d| d.subsec_nanos());
    new_file_from(start, clock ^ id.wrapping_mul(0x9e37_79b1), like)
}

fn new_file_from(start: &str, count: u32, like: Option<&str>) -> std::io::Result<(String, File)> {
    // (Names no longer than those of 0.8.0.)
    for i in 0..=0xfff_ffff {
        let name = format!("{start}{:07x}", count.wrapping_add(i) & 0xfff_ffff);
        match create_new(&name, like) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            r => return r.map(|f| (name, f)),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// `like`: a file whose readers the new one is to have, before anything is in
/// it (on Unix; elsewhere the folder decides). None: as files are made here.
fn create_new(name: &str, like: Option<&str>) -> std::io::Result<File> {
    let mut o = File::options();
    o.write(true).create_new(true);
    #[cfg(unix)]
    if let Some(like) = like {
        use std::os::unix::fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt};
        let m = fs::metadata(like)?;
        let f = o.mode(0o600).open(name)?;
        // Its owner must not lose it when root saves it, nor a group it is
        // shared with. (What cannot be set stays as it is.)
        let same = f.metadata()?;
        if (same.uid(), same.gid()) != (m.uid(), m.gid()) {
            let _ = fchown(&f, Some(m.uid()), Some(m.gid()))
                .or_else(|_| fchown(&f, None, Some(m.gid())));
        }
        let mode = mode_for(m.mode(), f.metadata()?.gid() == m.gid());
        let _ = f.set_permissions(PermissionsExt::from_mode(mode));
        return Ok(f);
    }
    #[cfg(not(unix))]
    let _ = like;
    o.open(name)
}

/// The mode for a file in the place of one with `mode`. If it has not its
/// group, the group it has may do what everyone may.
#[cfg(unix)]
fn mode_for(mode: u32, same_group: bool) -> u32 {
    let group = if same_group {
        0o070
    } else {
        (mode & 0o007) << 3
    };
    mode & (0o707 | group)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn another_group_gets_no_more_than_everyone() {
        for (mode, same, other) in [
            (0o100_640, 0o640, 0o600),
            (0o664, 0o664, 0o644),
            (0o666, 0o666, 0o666),
            (0o604, 0o604, 0o604),
            (0o647, 0o647, 0o647),
            (0o653, 0o653, 0o613),
            (0o7770, 0o770, 0o700),
        ] {
            assert_eq!(mode_for(mode, true), same, "{mode:o}");
            assert_eq!(mode_for(mode, false), other, "{mode:o}");
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_drive_that_cannot_sync_is_no_error_and_a_full_one_is() {
        let sync = |n| synced(Err(std::io::Error::from_raw_os_error(n)));
        let mac = cfg!(target_os = "macos");
        let (cannot, full) = if mac {
            (&[22, 25, 45, 102][..], 69)
        } else {
            (&[22, 38, 95][..], 122)
        };
        for &n in cannot {
            assert!(sync(n).is_ok(), "{n}");
        }
        // EIO, ENOSPC, EDQUOT.
        for n in [5, 28, full] {
            assert_eq!(sync(n).unwrap_err().raw_os_error(), Some(n));
        }
        assert!(synced(Ok(())).is_ok());
    }

    #[test]
    fn a_name_that_is_taken_is_not_used() {
        let d = std::env::temp_dir().join(format!("mf-new-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let start = d.join("a.mfs.tmp");
        let start = start.to_str().unwrap();
        for i in ["fffffff", "0000000"] {
            fs::write(format!("{start}{i}"), "mine").unwrap();
        }
        let (name, _) = new_file_from(start, u32::MAX, None).unwrap();
        assert_eq!(name, format!("{start}0000001"));
        for i in ["fffffff", "0000000"] {
            assert_eq!(fs::read(format!("{start}{i}")).unwrap(), b"mine");
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn a_new_file_is_private_before_anything_is_in_it() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("mf-mode-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let like = d.join("a.mfs");
        let like = like.to_str().unwrap();
        fs::write(like, "x").unwrap();
        let mode = |f: &File| f.metadata().unwrap().permissions().mode() & 0o777;
        for m in [0o600, 0o640, 0o666, 0o444] {
            fs::set_permissions(like, fs::Permissions::from_mode(m)).unwrap();
            let (_, mut f) = new_file(&format!("{like}.tmp"), Some(like)).unwrap();
            assert_eq!(mode(&f), m);
            f.write_all(b"y").unwrap();
        }
        // A file of its own: as any.
        let any = File::create(d.join("any")).unwrap();
        let (_, f) = new_file(&format!("{like}.tmp"), None).unwrap();
        assert_eq!(mode(&f), mode(&any));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_stamp_does_not_depend_on_how_the_file_is_read() {
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let whole = stamp(&bytes[..]).unwrap();
        assert_eq!(whole.0, 200_000);
        assert_eq!(stamp(bytes[..7].chain(&bytes[7..])).unwrap(), whole);
        assert_ne!(stamp(&bytes[1..]).unwrap(), whole);
    }
}
