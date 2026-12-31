//! `apply --session` never drops what another call saved, and keeps a copy of
//! a file whose format it raises.

mod session_files;

use serde_json::{json, Value};
use session_files::{data, tmpdir, BIN};
use std::path::Path;
use std::process::{Command, Stdio};

fn read(f: &Path) -> Vec<u8> {
    std::fs::read(f).unwrap()
}

fn parsed(f: &Path) -> Value {
    serde_json::from_slice(&read(f)).unwrap()
}

/// The files of a folder.
fn names(d: &Path) -> Vec<String> {
    let name = |e: std::io::Result<std::fs::DirEntry>| e.unwrap().file_name().into_string();
    let mut v: Vec<_> = (std::fs::read_dir(d).unwrap())
        .map(|e| name(e).unwrap())
        .collect();
    v.sort();
    v
}

fn apply(d: &Path, f: &str, cmds: &Value, more: &[&str]) -> Command {
    let mut c = Command::new(BIN);
    c.current_dir(d)
        .args(["apply", "--session", f, "-e", &cmds.to_string()])
        .args(more)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

/// Exit code and reply.
fn run(d: &Path, f: &str, cmds: &Value, more: &[&str]) -> (i32, Value) {
    let o = apply(d, f, cmds, more).output().unwrap();
    let v = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
    (o.status.code().unwrap_or(-1), v)
}

fn cube(name: &str) -> Value {
    json!({"op": "create_primitive", "kind": "cube", "name": name})
}

/// The names that the commands in the file make.
fn made(f: &Path) -> Vec<String> {
    let log = parsed(f)["log"].as_array().unwrap().clone();
    log.iter()
        .filter_map(|c| c["name"].as_str().map(str::to_string))
        .collect()
}

/// A file of 0.7.1 in a folder of its own.
fn room(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let d = tmpdir(name);
    let f = d.join("room.mfs");
    std::fs::copy(data("0.7.1").join("lined_quad.mfs"), &f).unwrap();
    assert_eq!(parsed(&f)["version"], 1);
    (d, f)
}

/// Calls that start together, so that some would save at the same moment.
/// What a call says it saved is in the file, and nothing else. Where the file
/// is there before, they take turns, and all are saved.
#[test]
fn calls_at_the_same_moment_are_saved_or_say_so() {
    for i in 0..20 {
        let d = tmpdir(&format!("moment{i}"));
        let old = i % 2 == 0;
        if old {
            assert_eq!(run(&d, "room.mfs", &cube("old"), &[]).0, 0);
        }
        let calls = [0, 1, 2, 3].map(|n| {
            let cmd = cube(&format!("new{n}"));
            apply(&d, "room.mfs", &cmd, &[]).spawn().unwrap()
        });
        let mut saved: Vec<String> = Vec::new();
        for (n, c) in calls.into_iter().enumerate() {
            let o = c.wait_with_output().unwrap();
            let v: Value = serde_json::from_slice(&o.stdout).unwrap();
            match o.status.code() {
                Some(0) => saved.push(format!("new{n}")),
                _ => assert_eq!(v["error"]["code"], "session_changed", "{v}"),
            }
        }
        let mut now = made(&d.join("room.mfs"));
        now.retain(|n| n != "old");
        now.sort();
        assert_eq!(now, saved, "round {i}");
        // (On Windows the lock is no lock on the file, so new ones have it too.)
        let all = old || cfg!(windows);
        assert!(saved.len() == 4 || !all && !saved.is_empty(), "{saved:?}");
        assert_eq!(names(&d), ["room.mfs"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod at_once {
    use super::*;
    use std::fs::File;
    use std::io::{ErrorKind, Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::process::Child;
    use std::time::{Duration, Instant};

    /// How long a call waits for its turn.
    const TURN: Duration = Duration::from_secs(30);

    /// A call that works for as long as we like: it writes its GLB to a pipe.
    /// It has opened its session when the first bytes come, and saves it only
    /// once the rest is read, as a pipe holds less than the GLB.
    struct Slow {
        call: Child,
        pipe: File,
        bytes: usize,
    }

    impl Slow {
        fn start(d: &Path, f: &str, cmds: &Value) -> Slow {
            let path = d.join("out.glb");
            let made = Command::new("mkfifo").arg(&path).status().unwrap();
            assert!(made.success());
            let now = if cfg!(target_os = "linux") { 0o4000 } else { 4 }; // O_NONBLOCK
            let mut o = File::options();
            let pipe = o.read(true).custom_flags(now).open(&path).unwrap();
            let call = apply(d, f, cmds, &["-o", "out.glb"]).spawn().unwrap();
            let bytes = 0;
            let mut s = Slow { call, pipe, bytes };
            s.read(false);
            std::fs::remove_file(path).unwrap();
            s
        }

        /// Reads until something came, or (`all`) to the end.
        fn read(&mut self, all: bool) {
            let end = Instant::now() + Duration::from_secs(60);
            let mut b = vec![0; 1 << 16];
            loop {
                assert!(Instant::now() < end, "the call does not go on");
                match self.pipe.read(&mut b[..if all { 1 << 16 } else { 1 }]) {
                    Ok(0) if all => return,
                    Ok(n) if n > 0 => {
                        self.bytes += n;
                        if !all {
                            return;
                        }
                    }
                    Err(e) if e.kind() != ErrorKind::WouldBlock => panic!("{e}"),
                    _ => std::thread::sleep(Duration::from_millis(1)),
                }
            }
        }

        fn end(mut self) -> (i32, Value) {
            self.read(true);
            // (More than a pipe holds: it was still at work.)
            assert!(self.bytes > 200_000, "{} bytes", self.bytes);
            ended(self.call)
        }
    }

    fn ended(c: Child) -> (i32, Value) {
        let o = c.wait_with_output().unwrap();
        let v = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
        (o.status.code().unwrap_or(-1), v)
    }

    fn ball(name: &str) -> Value {
        json!({"op": "create_primitive", "kind": "uv_sphere", "name": name, "segments": 128, "rings": 64})
    }

    /// Two calls that change one file: the second waits for the first.
    #[test]
    fn two_calls_that_overlap_lose_nothing() {
        for i in 0..20 {
            let d = tmpdir(&format!("overlap{i}"));
            assert_eq!(run(&d, "room.mfs", &cube("old"), &[]).0, 0);
            let first = Slow::start(&d, "room.mfs", &ball("first"));
            let mut second = apply(&d, "room.mfs", &cube("second"), &[]).spawn().unwrap();
            // Time enough to save, if it did not wait.
            let end = Instant::now() + Duration::from_millis(200);
            while Instant::now() < end && second.try_wait().unwrap().is_none() {
                std::thread::sleep(Duration::from_millis(5));
            }
            let waits = second.try_wait().unwrap().is_none();
            let (a, b) = (first.end(), ended(second));
            assert_eq!((a.0, b.0), (0, 0), "{} {}", a.1, b.1);
            let now = made(&d.join("room.mfs"));
            assert!(
                now.contains(&"second".to_string()),
                "round {i}: the second call saved `second`, and it is lost: {now:?}"
            );
            assert_eq!(now, ["old", "first", "second"]);
            assert!(waits, "round {i}");
            assert_eq!(names(&d), ["room.mfs"]);
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// Of two calls that make the same new file, the later one says that it
    /// saved nothing.
    #[test]
    fn a_new_file_is_made_once() {
        for i in 0..20 {
            let d = tmpdir(&format!("new{i}"));
            let first = Slow::start(&d, "room.mfs", &ball("first"));
            assert_eq!(run(&d, "room.mfs", &cube("second"), &[]).0, 0);
            let (code, r) = first.end();
            assert_eq!(made(&d.join("room.mfs")), ["second"]);
            assert_eq!((code, &r["session_saved"]), (1, &json!(false)), "{r}");
            assert_eq!(r["error"]["code"], "session_changed", "{r}");
            let hint = r["error"]["hint"].as_str().unwrap();
            assert!(hint.contains("run it again"));
            assert_eq!(run(&d, "room.mfs", &ball("first"), &[]).0, 0);
            assert_eq!(made(&d.join("room.mfs")), ["second", "first"]);
            assert_eq!(names(&d), ["room.mfs"]);
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// Four calls that do not get their turn: each says so, and does nothing.
    fn four_are_busy(d: &Path) {
        let t = Instant::now();
        let calls = [0, 1, 2, 3].map(|n| {
            let cmd = cube(&format!("new{n}"));
            let more = ["-o", "never.glb"];
            apply(d, "room.mfs", &cmd, &more).spawn().unwrap()
        });
        for c in calls {
            let (code, r) = ended(c);
            assert_eq!((code, &r["session_saved"]), (1, &json!(false)), "{r}");
            assert_eq!(r["error"]["code"], "session_busy", "{r}");
            let hint = r["error"]["hint"].as_str().unwrap();
            assert!(hint.contains("try again") && hint.contains("--no-session-lock"));
        }
        let t = t.elapsed();
        assert!(t >= TURN && t < 2 * TURN, "{t:?}");
        assert!(!d.join("never.glb").exists());
    }

    /// A call that takes longer than others wait keeps its work: they are
    /// the ones to try again.
    #[test]
    fn a_long_call_saves_and_the_others_try_again() {
        let d = tmpdir("long");
        assert_eq!(run(&d, "room.mfs", &cube("old"), &[]).0, 0);
        let long = Slow::start(&d, "room.mfs", &ball("long"));
        let was = read(&d.join("room.mfs"));
        four_are_busy(&d);
        assert_eq!(read(&d.join("room.mfs")), was);
        let (code, r) = long.end();
        assert_eq!(code, 0, "{r}");
        assert_eq!(run(&d, "room.mfs", &cube("again"), &[]).0, 0);
        assert_eq!(made(&d.join("room.mfs")), ["old", "long", "again"]);
        assert_eq!(names(&d), ["room.mfs"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The same if it is stopped: when it goes on, nothing is lost.
    #[test]
    fn a_stopped_call_loses_nothing_when_it_goes_on() {
        let d = tmpdir("stopped");
        assert_eq!(run(&d, "room.mfs", &cube("old"), &[]).0, 0);
        let long = Slow::start(&d, "room.mfs", &ball("long"));
        let pid = long.call.id().to_string();
        let kill = |how| {
            let s = Command::new("kill").args([how, &pid]).status().unwrap();
            assert!(s.success());
        };
        kill("-STOP");
        four_are_busy(&d);
        kill("-CONT");
        let (code, r) = long.end();
        assert_eq!(code, 0, "{r}");
        assert_eq!(made(&d.join("room.mfs")), ["old", "long"]);
        // One that is killed gives its turn back.
        let long = Slow::start(&d, "room.mfs", &ball("killed"));
        let pid = long.call.id().to_string();
        let s = Command::new("kill").args(["-KILL", &pid]).status().unwrap();
        assert!(s.success());
        let t = Instant::now();
        assert_eq!(run(&d, "room.mfs", &cube("next"), &[]).0, 0);
        assert!(t.elapsed() < TURN);
        assert_eq!(made(&d.join("room.mfs")), ["old", "long", "next"]);
        assert_eq!(ended(long.call).0, -1);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `flock crate.mfs meshforge ...` would wait for its own caller; a lock
    /// on the folder is none of ours.
    #[test]
    #[allow(unsafe_code)]
    fn callers_with_a_lock_of_their_own_say_so() {
        unsafe extern "C" {
            fn flock(fd: i32, how: i32) -> i32;
        }
        let d = tmpdir("held");
        assert_eq!(run(&d, "room.mfs", &cube("old"), &[]).0, 0);
        let hold = |path: &Path| {
            let f = File::open(path).unwrap();
            // SAFETY: takes two numbers; the file is open.
            assert_eq!(unsafe { flock(f.as_raw_fd(), 2) }, 0);
            f
        };
        let t = Instant::now();
        let folder = hold(&d);
        assert_eq!(run(&d, "room.mfs", &cube("a"), &[]).0, 0);
        drop(folder);
        let _file = hold(&d.join("room.mfs"));
        let (code, r) = run(&d, "room.mfs", &cube("b"), &["--no-session-lock"]);
        assert_eq!(code, 0, "{r}");
        assert!(t.elapsed() < TURN);
        assert_eq!(made(&d.join("room.mfs")), ["old", "a", "b"]);
        let _file = hold(&d.join("room.mfs"));
        four_are_busy(&d);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Without turns the check at the save is left: the later one says that
    /// it saved nothing.
    #[test]
    fn a_call_that_takes_no_turns_is_still_checked() {
        let d = tmpdir("unlocked");
        assert_eq!(run(&d, "room.mfs", &cube("old"), &[]).0, 0);
        let long = Slow::start(&d, "room.mfs", &ball("long"));
        let (code, r) = run(&d, "room.mfs", &cube("quick"), &["--no-session-lock"]);
        assert_eq!(code, 0, "{r}");
        let (code, r) = long.end();
        assert_eq!((code, &r["session_saved"]), (1, &json!(false)), "{r}");
        assert_eq!(r["error"]["code"], "session_changed", "{r}");
        assert_eq!(made(&d.join("room.mfs")), ["old", "quick"]);
        assert_eq!(names(&d), ["room.mfs"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What a call that was killed between two steps leaves behind can be a
    /// second name of the session, and a later call can have the same number.
    #[test]
    fn a_file_left_behind_is_never_written() {
        let (d, f) = room("left");
        let was = read(&f);
        let from_stdin = ["apply", "-", "--session", "room.mfs"];
        let mut c = Command::new(BIN)
            .current_dir(&d)
            .args(from_stdin)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // It waits for its commands: time to plant them under its number.
        let left = ["tmp", "v1.bak.tmp"].map(|x| d.join(format!("room.mfs.{x}{}", c.id())));
        for l in &left {
            std::fs::hard_link(&f, l).unwrap();
        }
        let cmd = cube("x").to_string();
        c.stdin.take().unwrap().write_all(cmd.as_bytes()).unwrap();
        let (code, r) = ended(c);
        for l in &left {
            assert!(read(l) == was, "{} was written: {r}", l.display());
        }
        assert_eq!((code, &r["session_backup"]), (0, &json!("room.mfs.v1.bak")));
        assert_eq!(read(&d.join("room.mfs.v1.bak")), was);
        assert!(made(&f).contains(&"x".to_string()));
        assert_eq!(names(&d).len(), 4);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The save takes the place of a link, as it did in 0.8.0: what it leads
    /// to stays.
    #[test]
    fn a_link_to_a_session_becomes_a_file() {
        let (d, f) = room("link");
        let was = read(&f);
        let link = d.join("link.mfs");
        std::os::unix::fs::symlink("room.mfs", &link).unwrap();
        let is_link = |p: &Path| std::fs::symlink_metadata(p).unwrap().is_symlink();
        let (code, r) = run(&d, "link.mfs", &cube("x"), &[]);
        assert_eq!((code, &r["session_backup"]), (0, &json!("link.mfs.v1.bak")));
        assert!(!is_link(&link) && made(&link).contains(&"x".to_string()));
        assert_eq!(read(&f), was);
        // One that leads nowhere.
        let link = d.join("nowhere.mfs");
        std::os::unix::fs::symlink("nothing.mfs", &link).unwrap();
        assert_eq!(run(&d, "nowhere.mfs", &cube("x"), &[]).0, 0);
        assert!(!is_link(&link) && made(&link) == ["x"]);
        let want = ["link.mfs", "link.mfs.v1.bak", "nowhere.mfs", "room.mfs"];
        assert_eq!(names(&d), want);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Who may not read the session may not read its copy. The session
    /// itself is a new file at each save, as it always was.
    #[test]
    fn the_copy_is_as_private_as_the_session() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        for m in [0o600, 0o640, 0o444] {
            let (d, f) = room(&format!("mode{m:o}"));
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(m)).unwrap();
            let (code, r) = run(&d, "room.mfs", &cube("x"), &[]);
            assert_eq!(code, 0, "{r}");
            assert_eq!(mode(&d.join("room.mfs.v1.bak")), m, "{m:o}");
            std::fs::write(d.join("new"), "").unwrap();
            assert_eq!(mode(&f), mode(&d.join("new")));
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// Calls that only look neither wait nor hold up others, and drop nothing.
    #[test]
    fn calls_that_only_look_do_not_wait() {
        let d = tmpdir("look");
        assert_eq!(run(&d, "room.mfs", &ball("old"), &[]).0, 0);
        let look = json!({"op": "query"});
        let looks = Slow::start(&d, "room.mfs", &look);
        let t = Instant::now();
        assert_eq!(run(&d, "room.mfs", &cube("second"), &[]).0, 0);
        assert!(t.elapsed() < TURN);
        let r = looks.end();
        assert_eq!(made(&d.join("room.mfs")), ["old", "second"]);
        assert_eq!(r.0, 0, "{}", r.1);
        let writes = Slow::start(&d, "room.mfs", &cube("first"));
        let t = Instant::now();
        assert_eq!(run(&d, "room.mfs", &look, &[]).0, 0);
        assert_eq!(run(&d, "room.mfs", &cube("x"), &["--dry-run"]).0, 0);
        session_files::run(&d, &["info", "room.mfs"]).unwrap();
        assert!(t.elapsed() < TURN);
        assert_eq!(writes.end().0, 0);
        assert_eq!(made(&d.join("room.mfs")), ["old", "second", "first"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn the_first_change_keeps_a_copy_of_an_older_file() {
    let (d, f) = room("copy");
    let was = read(&f);
    // Nothing that leaves the format alone makes one.
    let query = json!({"op": "query"});
    let (code, r) = run(&d, "room.mfs", &query, &[]);
    assert_eq!((code, &r["session_format"]), (0, &json!(1)), "{r}");
    assert_eq!(run(&d, "room.mfs", &cube("x"), &["--dry-run"]).0, 0);
    let fails = json!([cube("x"), {"op": "delete_object", "object": "nobody"}]);
    let (code, r) = run(&d, "room.mfs", &fails, &[]);
    assert_eq!((code, &r["session_saved"]), (1, &json!(false)));
    assert_eq!(read(&f), was);
    assert_eq!(names(&d), ["room.mfs"]);
    // The first command does.
    let (code, r) = run(&d, "room.mfs", &cube("x"), &[]);
    assert_eq!(code, 0, "{r}");
    assert_eq!(r["session_backup"], "room.mfs.v1.bak");
    assert_eq!(read(&d.join("room.mfs.v1.bak")), was);
    assert_eq!(parsed(&f)["version"], 2);
    // The next ones do not, and it stays.
    let (code, r) = run(&d, "room.mfs", &json!([cube("y"), query]), &[]);
    assert_eq!((code, &r["session_backup"]), (0, &Value::Null));
    assert_eq!(r["session_format"], 2, "{r}");
    assert_eq!(names(&d), ["room.mfs", "room.mfs.v1.bak"]);
    assert_eq!(read(&d.join("room.mfs.v1.bak")), was);
    let i = session_files::run(&d, &["info", "room.mfs"]).unwrap();
    assert_eq!(i["session"]["session_format"], 2);
    // A new session has no older format, and a query of one object no news.
    let (_, r) = run(
        &d,
        "new.mfs",
        &json!([cube("x"), {"op": "query", "object": "x"}]),
        &[],
    );
    assert_eq!(
        (&r["ok"], &r["session_format"]),
        (&json!(true), &Value::Null)
    );
    assert_eq!(names(&d), ["new.mfs", "room.mfs", "room.mfs.v1.bak"]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_copy_never_takes_the_place_of_another() {
    let (d, f) = room("taken");
    let was = read(&f);
    let bak = d.join("room.mfs.v1.bak");
    // The same one: used.
    std::fs::write(&bak, &was).unwrap();
    let (_, r) = run(&d, "room.mfs", &cube("x"), &[]);
    assert_eq!(r["session_backup"], "room.mfs.v1.bak", "{r}");
    assert_eq!(names(&d), ["room.mfs", "room.mfs.v1.bak"]);
    // Others: they stay.
    std::fs::write(&f, &was).unwrap();
    std::fs::write(&bak, "mine").unwrap();
    std::fs::create_dir(d.join("room.mfs.v1-2.bak")).unwrap();
    let (_, r) = run(&d, "room.mfs", &cube("x"), &[]);
    assert_eq!(r["session_backup"], "room.mfs.v1-3.bak", "{r}");
    assert_eq!(read(&bak), b"mine");
    assert_eq!(read(&d.join("room.mfs.v1-3.bak")), was);
    assert_eq!(names(&d).len(), 4);
    let _ = std::fs::remove_dir_all(&d);
}

/// Then nothing is saved, unless the call says that it wants no copy.
#[test]
fn without_the_copy_the_call_ends() {
    let (d, short) = room("cannot");
    let was = read(&short);
    // The session's temporary file has room for its name (255 bytes; it adds
    // 14 to 20), the copy's has not (7 more).
    let long = format!("{}.mfs", "r".repeat(231));
    let f = d.join(&long);
    std::fs::rename(&short, &f).unwrap();
    let (code, r) = run(&d, &long, &cube("x"), &[]);
    assert_eq!((code, &r["session_saved"]), (1, &json!(false)), "{r}");
    assert_eq!(r["error"]["code"], "io");
    let hint = r["error"]["hint"].as_str().unwrap();
    let says = ["--no-session-backup", "are there already"];
    assert!(says.iter().all(|s| hint.contains(s)), "{r}");
    assert_eq!(read(&f), was);
    assert_eq!(names(&d), [long.as_str()]);
    let (code, r) = run(&d, &long, &cube("x"), &["--no-session-backup"]);
    assert_eq!((code, &r["session_backup"]), (0, &Value::Null), "{r}");
    assert_eq!(parsed(&f)["version"], 2);
    assert_eq!(names(&d), [long]);
    let _ = std::fs::remove_dir_all(&d);
}

/// A folder that takes no new files refuses the session as before, and
/// nothing is left behind.
#[cfg(unix)]
#[test]
fn a_folder_that_takes_no_files_leaves_the_session_alone() {
    use std::os::unix::{fs::PermissionsExt, process::CommandExt};
    let (d, f) = room("closed");
    let was = read(&f);
    let mode = |m| std::fs::set_permissions(&d, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    let mut c = apply(&d, "room.mfs", &cube("x"), &[]);
    let bin = tmpdir("closed-bin");
    if std::fs::write(d.join("try"), "").is_ok() {
        // Root may write anywhere: as somebody else, who can run a copy.
        std::fs::remove_file(d.join("try")).unwrap();
        let exe = bin.join("meshforge");
        std::fs::copy(BIN, &exe).unwrap();
        let args: Vec<_> = c.get_args().map(|a| a.to_owned()).collect();
        c = Command::new(exe);
        c.current_dir(&d)
            .args(args)
            .uid(65534)
            .stdout(Stdio::piped());
    }
    let o = c.output();
    mode(0o755);
    let r: Value = serde_json::from_slice(&o.unwrap().stdout).unwrap();
    assert_eq!(r["session_saved"], false, "{r}");
    assert_eq!(r["error"]["code"], "io");
    assert_eq!(read(&f), was);
    assert_eq!(names(&d), ["room.mfs"]);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&bin);
}

/// Every error of a call with a session says that it was not saved, also one
/// that ends it before the file is opened.
#[test]
fn every_error_says_that_nothing_was_saved() {
    let d = tmpdir("errors");
    std::fs::write(d.join("bad.mfs"), "no session").unwrap();
    let bad = json!({"op": "no such op"});
    for (f, cmd, more) in [
        ("bad.mfs", &cube("x"), &[][..]),
        ("a.mfs", &bad, &[]),
        ("a.mfs", &cube("x"), &["-o", "a.xyz"]),
        ("a.mfs", &cube("x"), &["--in", "nowhere.glb"]),
        ("a.glb", &cube("x"), &[]),
    ] {
        let (code, r) = run(&d, f, cmd, more);
        assert!(code > 0 && r["session_saved"] == false, "{f} {more:?}: {r}");
    }
    assert_eq!(names(&d), ["bad.mfs"]);
    let _ = std::fs::remove_dir_all(&d);
}
