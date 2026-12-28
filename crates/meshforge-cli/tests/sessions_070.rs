//! An animal in a session file of meshforge 0.7.0 stays the animal it was,
//! though today's look better. Such a file names no `version`; the shape of
//! version 1 itself is pinned to the bit in the core (`ops/animal` in
//! `tests/determinism.rs`, a value measured on 0.7.0).

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("meshforge-070-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(dir: &Path, args: &[&str]) {
    let o = Command::new(env!("CARGO_BIN_EXE_meshforge"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run meshforge");
    assert!(o.status.success(), "{args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

/// A file as 0.7.0 wrote it.
fn save_070(dir: &Path, name: &str, log: Value) {
    let v = json!({"format": "meshforge-session", "version": 1, "meshforge": "0.7.0",
        "max_faces": null, "max_total_faces": null, "log_060": 0, "log": log});
    std::fs::write(dir.join(name), v.to_string()).unwrap();
}

fn log(dir: &Path, name: &str) -> Vec<Value> {
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join(name)).unwrap()).unwrap();
    v["log"].as_array().unwrap().clone()
}

#[test]
fn an_animal_of_070_stays_what_it_was() {
    let d = tmpdir("animal");
    let glb = |session: &str, out: &str| {
        run(&d, &["apply", "--session", session, "-e", r#"{"op":"query"}"#, "-o", out]);
        std::fs::read(d.join(out)).unwrap()
    };
    // What the file means, said outright.
    run(&d, &["apply", "--session", "one.mfs", "-e", r#"{"op":"animal","name":"rex","version":1,"leg_length":0.3}"#]);
    let one = glb("one.mfs", "one.glb");
    for (i, version) in [None, Some(Value::Null), Some(json!(1))].into_iter().enumerate() {
        let mut c = json!({"op": "animal", "name": "rex", "leg_length": 0.3});
        if let Some(v) = version {
            c["version"] = v;
        }
        let f = format!("old{i}.mfs");
        save_070(&d, &f, json!([c]));
        assert!(glb(&f, "old.glb") == one, "{c} is another animal");
        // Also once this version has added to it: the old one keeps its
        // look, a new one has today's.
        run(&d, &["apply", "--session", &f, "-e", r#"{"op":"animal","name":"max","leg_length":0.3}"#]);
        let saved = log(&d, &f);
        assert_eq!(saved.iter().map(|c| c["version"].clone()).collect::<Vec<_>>(), [json!(1), json!(2)]);
        run(&d, &["apply", "--session", &f, "-e", r#"[{"op":"delete_object","object":"max"}]"#]);
        assert!(glb(&f, "again.glb") == one, "{c} changed when saved");
    }
    run(&d, &["apply", "--session", "two.mfs", "-e", r#"{"op":"animal","name":"rex","leg_length":0.3}"#]);
    assert_eq!(log(&d, "two.mfs")[0]["version"], 2);
    assert!(glb("two.mfs", "two.glb") != one, "today's dog is the old one");
}
