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

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod at_once {
    use super::*;
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::os::unix::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};

    /// The end of a pipe that a call writes its GLB to. The call has opened
    /// its session when the first bytes come, and saves it only once the
    /// rest is read, as a pipe holds less than the GLB.
    struct Pipe(File, usize);

    impl Pipe {
        fn new(path: &Path) -> Pipe {
            assert!(Command::new("mkfifo").arg(path).status().unwrap().success());
            let now = if cfg!(target_os = "linux") { 0o4000 } else { 4 }; // O_NONBLOCK
            let mut o = File::options();
            Pipe(o.read(true).custom_flags(now).open(path).unwrap(), 0)
        }

        /// Reads until something came, or (`all`) to the end.
        fn read(&mut self, all: bool) {
            let end = Instant::now() + Duration::from_secs(60);
            let mut b = vec![0; 1 << 16];
            loop {
                assert!(Instant::now() < end, "the call does not go on");
                match self.0.read(&mut b[..if all { 1 << 16 } else { 1 }]) {
                    Ok(0) if all => return,
                    Ok(n) if n > 0 => {
                        self.1 += n;
                        if !all {
                            return;
                        }
                    }
                    Err(e) if e.kind() != ErrorKind::WouldBlock => panic!("{e}"),
                    _ => std::thread::sleep(Duration::from_millis(1)),
                }
            }
        }
    }

    /// Starts `first` on the session, runs `second` while it works, and lets
    /// it end. The reply of the first.
    fn overlap(d: &Path, f: &str, first: &Value, second: &Value) -> (i32, Value) {
        let out = d.join("out.glb");
        let mut pipe = Pipe::new(&out);
        let call = apply(d, f, first, &["-o", "out.glb"]).spawn().unwrap();
        pipe.read(false);
        assert_eq!(run(d, f, second, &[]).0, 0);
        pipe.read(true);
        // (More than a pipe holds: it was still at work.)
        assert!(pipe.1 > 200_000, "{} bytes", pipe.1);
        let o = call.wait_with_output().unwrap();
        std::fs::remove_file(out).unwrap();
        let v = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
        (o.status.code().unwrap_or(-1), v)
    }

    fn ball(name: &str) -> Value {
        json!({"op": "create_primitive", "kind": "uv_sphere", "name": name, "segments": 128, "rings": 64})
    }

    /// In half of the rounds the file is there before, in the others both
    /// calls would make it.
    #[test]
    fn two_calls_that_overlap_lose_nothing() {
        for i in 0..20 {
            let d = tmpdir(&format!("overlap{i}"));
            let f = d.join("room.mfs");
            if i % 2 == 0 {
                assert_eq!(run(&d, "room.mfs", &cube("old"), &[]).0, 0);
            }
            let (code, r) = overlap(&d, "room.mfs", &ball("first"), &cube("second"));
            let now = made(&f);
            assert!(
                now.contains(&"second".to_string()),
                "round {i}: the second call saved `second`, and it is lost: {now:?}"
            );
            assert_eq!((code, &r["session_saved"]), (1, &json!(false)), "{r}");
            assert_eq!(r["error"]["code"], "session_changed", "{r}");
            assert!(r["error"]["hint"]
                .as_str()
                .unwrap()
                .contains("run it again"));
            assert!(!now.contains(&"first".to_string()), "{now:?}");
            assert_eq!(run(&d, "room.mfs", &ball("first"), &[]).0, 0);
            let all: &[&str] = if i % 2 == 0 {
                &["old", "second", "first"]
            } else {
                &["second", "first"]
            };
            assert_eq!(made(&f), all);
            assert_eq!(names(&d), ["room.mfs"]);
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// A call that only looks does not stand in the way of another, and
    /// drops nothing either.
    #[test]
    fn a_query_at_the_same_time_changes_nothing() {
        let d = tmpdir("look");
        assert_eq!(run(&d, "room.mfs", &ball("old"), &[]).0, 0);
        let look = json!({"op": "query"});
        let r = overlap(&d, "room.mfs", &look, &cube("second"));
        assert_eq!(made(&d.join("room.mfs")), ["old", "second"]);
        assert_eq!(r.0, 0, "{}", r.1);
        let r = overlap(&d, "room.mfs", &cube("first"), &look);
        assert_eq!(r.0, 0, "{}", r.1);
        assert_eq!(made(&d.join("room.mfs")), ["old", "second", "first"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Calls that start together, so that some save at the same moment: what
    /// a call says it saved is in the file, and nothing else.
    #[test]
    fn calls_at_the_same_moment_are_saved_or_say_so() {
        for i in 0..20 {
            let d = tmpdir(&format!("moment{i}"));
            if i % 2 == 0 {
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
            assert!(!saved.is_empty());
            let mut now = made(&d.join("room.mfs"));
            now.retain(|n| n != "old");
            now.sort();
            assert_eq!(now, saved, "round {i}");
            assert_eq!(names(&d), ["room.mfs"]);
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// A call that is stopped (or a program that never lets go) while it
    /// holds the file does not keep others from saving.
    #[test]
    fn a_lock_that_stays_blocks_nobody() {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn flock(fd: i32, how: i32) -> i32;
        }
        let d = tmpdir("held");
        assert_eq!(run(&d, "room.mfs", &cube("old"), &[]).0, 0);
        let held = File::open(d.join("room.mfs")).unwrap();
        // SAFETY: takes two numbers; the file is open.
        assert_eq!(unsafe { flock(held.as_raw_fd(), 2) }, 0);
        let t = Instant::now();
        assert_eq!(run(&d, "room.mfs", &cube("new"), &[]).0, 0);
        assert!(t.elapsed() > Duration::from_secs(1), "it did not wait");
        assert_eq!(made(&d.join("room.mfs")), ["old", "new"]);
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
    // The session and its temporary file have room for their names, the
    // copy's temporary file has not (255 bytes).
    let long = format!("{}.mfs", "r".repeat(239));
    let f = d.join(&long);
    std::fs::rename(&short, &f).unwrap();
    let (code, r) = run(&d, &long, &cube("x"), &[]);
    assert_eq!((code, &r["session_saved"]), (1, &json!(false)), "{r}");
    assert_eq!(r["error"]["code"], "io");
    let hint = r["error"]["hint"].as_str().unwrap();
    assert!(hint.contains("--no-session-backup"), "{r}");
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
    use std::os::unix::fs::PermissionsExt;
    let (d, f) = room("closed");
    let was = read(&f);
    let mode = |m| std::fs::set_permissions(&d, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    // (Root may write anywhere.)
    let root = std::fs::write(d.join("try"), "").is_ok();
    let (code, r) = run(&d, "room.mfs", &cube("x"), &[]);
    mode(0o755);
    if root {
        eprintln!("this user may write anywhere: not tested");
    } else {
        assert_eq!((code, &r["session_saved"]), (1, &json!(false)), "{r}");
        assert_eq!(r["error"]["code"], "io");
        assert_eq!(read(&f), was);
        assert_eq!(names(&d), ["room.mfs"]);
    }
    let _ = std::fs::remove_dir_all(&d);
}
