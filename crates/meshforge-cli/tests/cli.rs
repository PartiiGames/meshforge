//! Integration tests: run the built `meshforge` binary. Content rule: only
//! primitives, props and furniture (a synthetic tube stands in for a
//! deformable part).

use meshforge::io::gltf;
use meshforge::math::MAT4_IDENTITY;
use meshforge::{Mesh, Scene, Skeleton, SkinWeights};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_meshforge");

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Run {
    fn json(&self) -> Value {
        serde_json::from_str(self.stdout.trim()).unwrap_or_else(|e| {
            panic!(
                "stdout is not JSON ({e}): {}\nstderr: {}",
                self.stdout, self.stderr
            )
        })
    }
}

fn run_in(dir: &Path, args: &[&str], stdin: Option<&str>) -> Run {
    let mut c = Command::new(BIN);
    c.args(args)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped());
    let mut child = c.spawn().expect("spawn meshforge");
    {
        let mut si = child.stdin.take().unwrap();
        if let Some(s) = stdin {
            si.write_all(s.as_bytes()).unwrap();
        }
    }
    let o = child.wait_with_output().unwrap();
    Run {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("meshforge-cli-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// An error must exit with `code`, print `fix:` on stderr and carry a `hint`
/// in the JSON error on stdout.
fn assert_fixable(r: &Run, code: i32) -> Value {
    assert_eq!(r.code, code, "stdout: {}\nstderr: {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("fix:"),
        "no fix hint on stderr: {}",
        r.stderr
    );
    let j = r.json();
    assert_eq!(j["ok"], Value::Bool(false));
    assert!(
        j["error"]["hint"].as_str().is_some_and(|h| !h.is_empty()),
        "no hint: {j}"
    );
    j
}

const CUBE: &str = r#"{"op":"create_primitive","kind":"cube","name":"box"}"#;

#[test]
fn version_and_help() {
    let d = tmpdir("version");
    let r = run_in(&d, &["--version"], None);
    assert_eq!(r.code, 0);
    assert!(r.stdout.contains(env!("CARGO_PKG_VERSION")));
    for sub in [
        "apply", "preview", "ops", "info", "validate", "weights", "transfer",
    ] {
        let r = run_in(&d, &[sub, "--help"], None);
        assert_eq!(r.code, 0, "{sub} --help");
        assert!(
            r.stdout.contains("Examples:"),
            "{sub} --help has no examples"
        );
    }
}

#[test]
fn apply_file_and_stdin_write_glb() {
    let d = tmpdir("apply");
    let cmds = format!(
        r#"[{CUBE},{{"op":"select","object":"box","select":{{"faces_facing":[0,1,0]}}}},{{"op":"extrude","object":"box","distance":0.5}}]"#
    );
    std::fs::write(d.join("cmds.json"), cmds).unwrap();
    let r = run_in(&d, &["apply", "cmds.json", "-o", "box.glb", "--full"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["ok"], Value::Bool(true));
    assert_eq!(j["results"].as_array().unwrap().len(), 3);
    assert_eq!(j["results"][2]["counts"]["faces"], 10);
    assert_eq!(j["glb_path"], "box.glb");
    assert!(d.join("box.glb").exists());

    let r = run_in(
        &d,
        &["apply", "-", "--in", "box.glb"],
        Some(r#"{"op":"query","object":"box","include":["counts"]}"#),
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["result"]["query"]["counts"]["triangles"], 20);

    // `run` alias, --in NAME=path, and "object" filled in automatically.
    let r = run_in(
        &d,
        &["run", "-e", r#"{"op":"subdivide"}"#, "--in", "prop=box.glb"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["result"]["object"], "prop");
}

#[test]
fn session_keeps_quads_ids_and_history() {
    let d = tmpdir("session");
    let r = run_in(&d, &["apply", "--session", "s.mfs", "-e", CUBE], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "--full",
            "-e",
            r#"{"op":"loop_cut","edge":[0,1],"cuts":1}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.json()["result"]["counts"]["faces"],
        10,
        "loop_cut needs quads: the session must keep them"
    );
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "-e",
            r#"{"op":"select","select":{"faces":[3]}}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0);
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "--full",
            "-e",
            r#"{"op":"query","object":"box","include":["selection"]}"#,
        ],
        None,
    );
    let j = r.json();
    assert_eq!(
        j["result"]["query"]["selection"]["ids"],
        serde_json::json!([3])
    );
    assert_eq!(j["result"]["history"]["undo"], 2);
    let r = run_in(
        &d,
        &["apply", "--session", "s.mfs", "-e", r#"{"op":"undo"}"#],
        None,
    );
    assert_eq!(
        r.json()["result"]["reverted"],
        serde_json::json!(["loop_cut box"])
    );
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "-e",
            r#"{"op":"query","object":"box","include":["counts"]}"#,
        ],
        None,
    );
    assert_eq!(r.json()["result"]["query"]["counts"]["faces"], 6);
    let r = run_in(
        &d,
        &["preview", "s.mfs", "-o", "s.png", "--size", "64"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    // A failed batch leaves the session file unchanged (nothing saved).
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "-e",
            r#"[{"op":"subdivide"},{"op":"subdivide","levels":9}]"#,
        ],
        None,
    );
    assert_eq!(r.code, 1);
    assert_eq!(r.json()["session_saved"], Value::Bool(false));
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "-e",
            r#"{"op":"query","object":"box","include":["counts"]}"#,
        ],
        None,
    );
    assert_eq!(r.json()["result"]["query"]["counts"]["faces"], 6);
    // redo reports "reapplied".
    let r = run_in(
        &d,
        &["apply", "--session", "s.mfs", "-e", r#"{"op":"redo"}"#],
        None,
    );
    assert_eq!(
        r.json()["result"]["reapplied"],
        serde_json::json!(["loop_cut box"])
    );
    assert!(r.json()["result"].get("reverted").is_none());
    let r = run_in(
        &d,
        &["apply", "--session", "s.mfs", "-e", r#"{"op":"redo"}"#],
        None,
    );
    assert_eq!(r.json()["error"]["code"], "nothing_to_redo");

    // info reads a session: per-object counts, selection and history.
    let r = run_in(&d, &["info", "s.mfs"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["format"], "mfs");
    assert_eq!(j["object_details"][0]["name"], "box");
    assert_eq!(j["object_details"][0]["faces"], 10);
    assert_eq!(j["session"]["history"]["undo"], 2);
    let r = run_in(&d, &["info", "s.mfs", "--text"], None);
    assert!(r.stdout.contains("session:"), "{}", r.stdout);
    let r = run_in(&d, &["validate", "s.mfs"], None);
    assert_eq!(r.json()["valid"], Value::Bool(true));
    // A session under another extension gets a hint.
    std::fs::copy(d.join("s.mfs"), d.join("s.glb")).unwrap();
    let j = assert_fixable(&run_in(&d, &["info", "s.glb"], None), 1);
    assert!(j["error"]["hint"].as_str().unwrap().contains(".mfs"));
}

/// A session file opens again after a live stage was taken off a stack, and
/// what it held back is there.
#[test]
fn session_reopens_after_a_live_stage_is_removed() {
    let d = tmpdir("live removed");
    let faces = |commands: &str| {
        let r = run_in(
            &d,
            &["apply", "--session", "s.mfs", "--full", "-e", commands],
            None,
        );
        assert_eq!(r.code, 0, "{}", r.stderr);
        let limits = run_in(
            &d,
            &["apply", "--session", "s.mfs", "--full", "-e", r#"{"op":"set_limits"}"#],
            None,
        );
        assert_eq!(limits.code, 0, "{}", limits.stderr);
        limits.json()["result"]["limits"]["total_faces"].clone()
    };
    let held = faces(
        r#"[{"op":"create_primitive","kind":"cube","name":"a"},{"op":"subdivide","object":"a","levels":2},
        {"op":"set_modifiers","object":"a","modifiers":[{"type":"decimate","ratio":0.1},{"type":"array","count":3,"offset":[2,0,0]}]}]"#,
    );
    assert!(held.as_u64().unwrap() < 200, "{held}");
    assert_eq!(faces(r#"{"op":"remove_modifier","object":"a","index":0}"#), 288);
    assert_eq!(faces(r#"{"op":"undo"}"#), held);
    assert_eq!(faces(r#"{"op":"redo"}"#), 288);
}

#[test]
fn session_file_is_written_only_after_success() {
    let d = tmpdir("nosession");
    // A failing first command (a typo'd session path) creates no file.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "typo.mfs",
            "-e",
            r#"{"op":"extrude","object":"crate","distance":1}"#,
        ],
        None,
    );
    assert_eq!(r.code, 1);
    assert!(!d.join("typo.mfs").exists());
    // Nor does a read-only command against a missing session.
    let r = run_in(
        &d,
        &["apply", "--session", "typo.mfs", "-e", r#"{"op":"query"}"#],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["session_saved"], Value::Bool(false));
    assert!(!d.join("typo.mfs").exists());
    // A successful batch creates it (with its directory), atomically.
    let r = run_in(&d, &["apply", "--session", "s/crate.mfs", "-e", CUBE], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stderr.contains("created directory"), "{}", r.stderr);
    assert!(d.join("s/crate.mfs").exists());
    let leftovers = std::fs::read_dir(d.join("s")).unwrap().count();
    assert_eq!(leftovers, 1, "no temp files left behind");
}

#[test]
fn apply_out_reports_stats_and_creates_directories() {
    let d = tmpdir("stats");
    let r = run_in(&d, &["apply", "-e", CUBE, "-o", "out/deep/box.glb"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stderr.contains("created directory"), "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["glb_path"], "out/deep/box.glb");
    assert_eq!(j["triangles"], 12);
    assert!(j["vertices"].as_u64().unwrap() >= 8);
    assert_eq!(j["bbox"]["size"], serde_json::json!([1.0, 1.0, 1.0]));
    assert!(d.join("out/deep/box.glb").exists());
    // .obj: out_path / out_bytes, same stats.
    let r = run_in(&d, &["apply", "-e", CUBE, "-o", "o/box.obj"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["out_path"], "o/box.obj");
    assert!(j.get("glb_path").is_none());
    assert_eq!(
        j["out_bytes"].as_u64().unwrap() as usize,
        std::fs::read(d.join("o/box.obj")).unwrap().len()
    );
    assert_eq!(
        (j["triangles"].as_u64(), j["vertices"].as_u64()),
        (Some(12), Some(8))
    );
}

#[test]
fn dry_run_writes_nothing_and_export_path_writes_file() {
    let d = tmpdir("dry");
    let batch = format!(r#"[{CUBE},{{"op":"export_glb","path":"e.glb"}}]"#);
    let r = run_in(
        &d,
        &[
            "apply",
            "-e",
            &batch,
            "-o",
            "o.glb",
            "--session",
            "s.mfs",
            "--dry-run",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["dry_run"]["objects"][0]["counts"]["faces"], 6);
    assert!(j["dry_run"]["objects"][0]["bbox"]["size"].is_array());
    assert!(!d.join("e.glb").exists() && !d.join("o.glb").exists() && !d.join("s.mfs").exists());

    let r = run_in(&d, &["apply", "-e", &batch], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    // The cube's line only echoed the request (counted in "applied").
    assert_eq!(j["applied"], 2, "{j}");
    let ex = &j["results"][0];
    assert_eq!(ex["index"], 1);
    assert_eq!(ex["glb_path"], "e.glb");
    assert!(ex.get("glb_base64").is_none());
    assert_eq!(
        ex["glb_bytes"].as_u64().unwrap() as usize,
        std::fs::read(d.join("e.glb")).unwrap().len()
    );
    // Without a path, the base64 is elided rather than flooding stdout.
    let r = run_in(
        &d,
        &["apply", "-e", &format!(r#"[{CUBE},{{"op":"export_glb"}}]"#)],
        None,
    );
    assert!(r.json()["results"][0]["glb_base64"]
        .as_str()
        .unwrap()
        .starts_with("<elided"));
}

#[test]
fn array_grid_and_upright_radial_cli() {
    let d = tmpdir("array-grid");
    let cmds = r#"[{"op":"create_primitive","kind":"cylinder","name":"leg","radius":0.04,"height":0.6,"segments":8,"center":[0.25,0,0]},
{"op":"array","object":"leg","count":4,"axis":"y","rotate_copies":false},
{"op":"create_primitive","kind":"cube","name":"tile","size":0.9},
{"op":"array","object":"tile","count":4,"offset":[1,0,0],"count2":3,"offset2":[0,0,1]}]"#;
    std::fs::write(d.join("cmds.json"), cmds).unwrap();
    let r = run_in(
        &d,
        &["apply", "cmds.json", "-o", "props.obj", "--full"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["results"][1]["counts"]["faces"], 40);
    assert_eq!(j["results"][3]["counts"]["faces"], 72);
    let r = run_in(&d, &["info", "props.obj", "--json"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["totals"]["faces"], 112);
}

#[test]
fn stl_round_trip_cli() {
    let d = tmpdir("stl");
    let r = run_in(
        &d,
        &[
            "apply",
            "-e",
            r#"{"op":"create_primitive","kind":"torus","name":"ring","segments":16,"rings":8}"#,
            "-o",
            "ring.stl",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["out_path"], "ring.stl");
    assert_eq!(j["out_bytes"], 84 + 50 * 256);
    assert_eq!(j["triangles"], 256);
    // STL in: welded back to 128 vertices, closed; export with a path.
    let r = run_in(
        &d,
        &[
            "apply",
            "--in",
            "ring.stl",
            "-e",
            r#"{"op":"export_stl","path":"again.stl","z_up":true}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["result"]["stl_path"], "again.stl", "{j}");
    assert!(j["result"].get("stl_base64").is_none());
    assert_eq!(
        std::fs::metadata(d.join("again.stl")).unwrap().len(),
        84 + 50 * 256
    );
    let r = run_in(&d, &["info", "ring.stl", "--json"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["totals"]["faces"], 256);
    // A broken file gets a fix hint.
    std::fs::write(d.join("bad.stl"), b"solid x\nvertex 1 2 3\n").unwrap();
    let r = run_in(&d, &["apply", "--in", "bad.stl", "-o", "x.glb"], None);
    assert_ne!(r.code, 0);
    assert!(
        r.stderr.contains("STL") || r.stdout.contains("STL"),
        "{} {}",
        r.stdout,
        r.stderr
    );
}

#[test]
fn helix_and_thread_to_stl_cli() {
    let d = tmpdir("helix");
    let cmds = r#"[{"op":"helix","name":"spring","radius":0.3,"pitch":0.15,"turns":4,"tube_radius":0.03,"segments_per_turn":16,"tube_segments":6},
{"op":"thread","name":"bolt","radius":0.1,"length":0.4,"pitch":0.05,"segments":16,"rows_per_pitch":8,"center":[1,0,0]}]"#;
    std::fs::write(d.join("cmds.json"), cmds).unwrap();
    let r = run_in(
        &d,
        &["apply", "cmds.json", "-o", "parts.stl", "--full"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["results"][0]["counts"]["faces"], 4 * 16 * 6 + 2);
    assert_eq!(j["results"][1]["counts"]["faces"], 8 * 8 * 16 + 2);
    let r = run_in(&d, &["info", "parts.stl", "--json"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(
        &d,
        &[
            "apply",
            "--in",
            "parts.stl",
            "-e",
            r#"{"op":"query","object":"parts","include":["validate"]}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.json()["result"]["query"]["validate"]["valid"],
        true,
        "{}",
        r.stdout
    );
}

#[test]
fn obj_output_keeps_quads() {
    let d = tmpdir("obj");
    let r = run_in(&d, &["apply", "-e", CUBE, "-o", "box.obj"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&d, &["info", "box.obj", "--json"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["totals"]["faces"], 6);
}

#[test]
fn error_paths_print_fix_hints() {
    let d = tmpdir("errors");
    run_in(&d, &["apply", "-e", CUBE, "-o", "box.glb"], None);
    let ap = |cmd: &str| run_in(&d, &["apply", "-e", cmd, "--in", "box.glb"], None);

    let j = assert_fixable(&ap(r#"{"op":"extrud","object":"box","distance":1}"#), 1);
    assert!(j["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("did you mean 'extrude'"));

    let j = assert_fixable(&ap(r#"{"op":"extrude","object":"box","distanse":1}"#), 1);
    assert!(j["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("did you mean 'distance'"));

    let j = assert_fixable(
        &ap(r#"{"op":"extrude","object":"box","faces":[99],"distance":1}"#),
        1,
    );
    assert_eq!(j["error"]["code"], "face_not_found");
    let h = j["error"]["hint"].as_str().unwrap();
    assert!(
        h.contains("meshforge apply - --in box.glb") && h.contains(r#""include":["faces"]"#),
        "{h}"
    );

    let j = assert_fixable(&ap(r#"{"op":"extrude","object":"box","distance":1}"#), 1);
    assert_eq!(j["error"]["code"], "empty_selection");
    assert!(j["error"]["hint"]
        .as_str()
        .unwrap()
        .contains(r#""op":"select""#));

    let j = assert_fixable(&ap(r#"{"op":"subdivide","object":"bx"}"#), 1);
    assert!(j["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("did you mean 'box'"));

    let j = assert_fixable(&ap(r#"{"op":"subdivide","levels":9}"#), 1);
    assert_eq!(j["error"]["code"], "invalid_argument");
    assert_eq!(j["error"]["field"], "levels");

    let j = assert_fixable(
        &run_in(
            &d,
            &["apply", "-e", r#"[{"op":"query"},{"op":"subdivide"}]"#],
            None,
        ),
        1,
    );
    assert_eq!(j["failed_index"], 1);
    assert!(j["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("command 1 (subdivide) failed"));
    // Rolled back: no lines for what ran before it.
    assert!(j.get("results").is_none(), "{j}");
    assert_eq!(
        j["note"],
        "nothing was saved; fix command 1 and resend the whole batch"
    );

    let j = assert_fixable(
        &run_in(
            &d,
            &["apply", "-"],
            Some("[\n  {\"op\":\"query\"},\n  {\"op\": 'query'}\n]"),
        ),
        1,
    );
    assert_eq!(j["error"]["code"], "parse");
    assert_eq!(j["error"]["line"], 3);
    assert!(j["error"]["column"].as_u64().unwrap() > 0);
    assert!(j["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("double quotes"));

    let j = assert_fixable(&run_in(&d, &["apply", "missing.json"], None), 1);
    assert_eq!(j["error"]["code"], "io");
    let j = assert_fixable(&run_in(&d, &["info", "missing.glb", "--json"], None), 1);
    assert_eq!(j["error"]["code"], "io");
    std::fs::write(d.join("junk.glb"), b"not a model").unwrap();
    assert_fixable(&run_in(&d, &["validate", "junk.glb", "--json"], None), 1);
    std::fs::write(d.join("bad.mfs"), b"{}").unwrap();
    assert_fixable(
        &run_in(&d, &["apply", "--session", "bad.mfs", "-e", CUBE], None),
        1,
    );

    let r = run_in(&d, &["apply", "--bogus"], None);
    assert_eq!(r.code, 2);
    assert_eq!(r.json()["error"]["code"], "usage");
    assert_fixable(&run_in(&d, &["apply", "-e", CUBE, "-o", "x.fbx"], None), 2);
    assert_fixable(
        &run_in(&d, &["apply", "-e", CUBE, "--session", "s.glb"], None),
        2,
    );
    assert_fixable(
        &run_in(
            &d,
            &[
                "preview", "box.glb", "-o", "p.png", "--views", "frnt", "--json",
            ],
            None,
        ),
        2,
    );
    assert_fixable(&run_in(&d, &["ops", "extrdue", "--json"], None), 2);
}

#[test]
fn ops_lists_every_api_command() {
    let d = tmpdir("ops");
    let r = run_in(&d, &["ops", "--all", "--json"], None);
    assert_eq!(r.code, 0);
    let j = r.json();
    let listed: Vec<&str> = j["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["op"].as_str().unwrap())
        .collect();
    assert_eq!(listed, meshforge::command::ALL_OPS);
    let ex = j["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["op"] == "extrude")
        .unwrap();
    let distance = ex["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "distance")
        .expect("extrude.distance");
    assert_eq!(distance["type"], "number");
    assert_eq!(distance["required"], Value::Bool(true));
    assert_eq!(ex["example"]["op"], "extrude");
    assert!(!ex["examples"].as_array().unwrap().is_empty());
    let codes: Vec<&str> = j["error_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    for c in [
        "nothing_to_undo",
        "nothing_to_redo",
        "budget_exceeded",
        "usage",
        "io",
    ] {
        assert!(codes.contains(&c), "{c} missing from {codes:?}");
    }
    let keys: Vec<&str> = j["selector"]["exactly_one_of"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["key"].as_str().unwrap())
        .collect();
    for k in [
        "all",
        "none",
        "invert",
        "faces_facing",
        "in_box",
        "grow",
        "shrink",
        "faces",
        "vertices",
    ] {
        assert!(keys.contains(&k), "selector key {k}");
    }
    let export = j["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["op"] == "export_glb")
        .unwrap();
    assert!(export["fields"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["name"] == "path"));
    let del = j["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["op"] == "delete_object")
        .unwrap();
    assert!(!del["summary"].as_str().unwrap().is_empty());
    // JSON is the default; --text for humans; --json still accepted.
    let r2 = run_in(&d, &["ops", "--all"], None);
    assert_eq!(r2.json()["commands"], j["commands"]);
    let r = run_in(&d, &["ops", "select", "--long"], None);
    assert!(r.json()["selector"]["exactly_one_of"].is_array());
    // The prose is that of the reference, which the program carries packed.
    let docs = include_str!("../../../docs/command-api.md");
    let long = r.json()["description"].as_str().unwrap().to_string();
    assert!(long.len() > 200 && long.lines().all(|l| docs.contains(l)));
    // Short (the default): the selector's keys on one line.
    let r = run_in(&d, &["ops", "select"], None);
    assert!(r.json()["signatures"][0]["selector"]
        .as_str()
        .unwrap()
        .contains("faces_facing"));
    let r = run_in(&d, &["ops", "--all", "--text"], None);
    assert!(r.stdout.starts_with("meshforge command API"));
    let r = run_in(&d, &["commands", "loop_cut"], None);
    assert_eq!(r.code, 0);
    assert!(r.stdout.contains("edge"));
}

#[test]
fn info_and_validate() {
    let d = tmpdir("info");
    let batch = r#"[{"op":"create_primitive","kind":"cylinder","name":"pillar","segments":12},{"op":"create_primitive","kind":"grid","name":"floor","nx":4,"ny":4,"size_x":3,"size_y":3}]"#;
    run_in(&d, &["apply", "-e", batch, "-o", "scene.glb"], None);
    let r = run_in(&d, &["info", "scene.glb", "--json"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["objects"], 2);
    assert!(j["totals"]["triangles"].as_u64().unwrap() > 0);
    assert!(j["bbox"]["size"].is_array());
    let floor = j["object_details"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "floor")
        .unwrap();
    assert_eq!(floor["closed"], Value::Bool(false));
    assert_eq!(floor["boundary_loops"], 1);
    let r = run_in(&d, &["info", "scene.glb", "--text"], None);
    assert!(r.stdout.contains("boundary loop"));
    let r = run_in(&d, &["info", "scene.glb"], None);
    assert_eq!(r.json()["objects"], 2, "JSON is the default");

    let r = run_in(&d, &["validate", "scene.glb", "--json"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["valid"], Value::Bool(true));
    assert!(j["problems"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["kind"] == "open_mesh" && p["fix"].is_string()));

    // Three triangles on one edge (a fin): non-manifold, repaired on import.
    std::fs::write(
        d.join("fin.obj"),
        "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 -1 0\nv 0 0 1\nf 1 2 3\nf 2 1 4\nf 1 2 5\n",
    )
    .unwrap();
    let r = run_in(&d, &["validate", "fin.obj", "--json"], None);
    let j = r.json();
    let p = j["problems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["kind"] == "non_manifold")
        .expect("non_manifold reported");
    assert!(p["fix"].as_str().unwrap().contains("source"));
}

/// A capped tube along +Y (rings x segments), as a stand-in deformable part.
fn tube(radius: f32, height: f32, rings: u32, segs: u32) -> Mesh {
    let mut pos = Vec::new();
    for r in 0..=rings {
        let y = height * r as f32 / rings as f32;
        for s in 0..segs {
            let a = std::f32::consts::TAU * s as f32 / segs as f32;
            pos.push([radius * a.cos(), y, -radius * a.sin()]);
        }
    }
    let mut faces: Vec<Vec<u32>> = Vec::new();
    for r in 0..rings {
        for s in 0..segs {
            let (a, b) = (r * segs + s, r * segs + (s + 1) % segs);
            faces.push(vec![a, b, b + segs, a + segs]);
        }
    }
    faces.push((0..segs).rev().collect());
    faces.push((0..segs).map(|s| rings * segs + s).collect());
    Mesh::from_polygons(&pos, &faces).unwrap()
}

fn two_bone_skeleton() -> Skeleton {
    let mut s = Skeleton::new();
    s.add_bone("lower", None, MAT4_IDENTITY).unwrap();
    let mut m = MAT4_IDENTITY;
    m[13] = 1.0;
    s.add_bone("upper", Some(0), m).unwrap();
    s
}

#[test]
fn weights_and_transfer_on_a_synthetic_tube() {
    let d = tmpdir("weights");
    let body = Scene::from_mesh("tube", tube(0.2, 2.0, 10, 12));
    std::fs::write(d.join("tube.glb"), gltf::export_glb(&body).unwrap()).unwrap();
    // Rig file: a small block skinned to the 2-bone skeleton (glTF keeps
    // skeletons in skins, which need a mesh).
    let mut block = tube(0.05, 0.1, 1, 4);
    let n = block.vertex_slots();
    let w =
        SkinWeights::from_fixed(&vec![[0u16; 4]; n], &vec![[1.0f32, 0.0, 0.0, 0.0]; n]).unwrap();
    block.set_skin_weights(w).unwrap();
    let mut rig = Scene::new();
    let k = rig.add_skeleton(two_bone_skeleton());
    rig.add_object("block", block, Some(k));
    std::fs::write(d.join("rig.glb"), gltf::export_glb(&rig).unwrap()).unwrap();

    let r = run_in(
        &d,
        &[
            "weights",
            "tube.glb",
            "--skeleton-from",
            "rig.glb",
            "--out",
            "skinned.glb",
            "--json",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["joints"], 2);
    assert!(j["report"]["shells"]
        .as_array()
        .is_some_and(|s| !s.is_empty()));
    let cov = &j["dominant_joint_vertices"];
    assert!(
        cov["lower"].as_u64().unwrap() > 0 && cov["upper"].as_u64().unwrap() > 0,
        "{cov}"
    );
    let r = run_in(
        &d,
        &["weights", "tube.glb", "--skeleton-from", "rig.glb"],
        None,
    );
    assert!(r.stdout.contains("auto_weights") && r.stdout.contains("nothing written"));
    let j = run_in(&d, &["info", "skinned.glb", "--json"], None).json();
    assert_eq!(j["joints"], 2);
    assert_eq!(j["object_details"][0]["skinned"], Value::Bool(true));

    // Transfer onto a slightly larger sleeve given as OBJ.
    let sleeve = tube(0.23, 1.6, 8, 10);
    let mut obj = String::new();
    for v in sleeve.vertices() {
        let p = sleeve.position(v);
        obj.push_str(&format!("v {} {} {}\n", p[0], p[1] + 0.2, p[2]));
    }
    for f in sleeve.faces() {
        obj.push('f');
        for v in sleeve.face_vertices(f) {
            obj.push_str(&format!(" {}", v.index() + 1));
        }
        obj.push('\n');
    }
    std::fs::write(d.join("sleeve.obj"), obj).unwrap();
    let r = run_in(
        &d,
        &[
            "transfer",
            "skinned.glb",
            "sleeve.obj",
            "--out",
            "sleeve.glb",
            "--json",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.json()["objects"][0]["matched"].as_u64().unwrap() > 0);
    let r = run_in(&d, &["validate", "sleeve.glb", "--json"], None);
    assert_eq!(r.json()["valid"], Value::Bool(true), "{}", r.stdout);
    let r = run_in(
        &d,
        &[
            "transfer",
            "skinned.glb",
            "sleeve.obj",
            "--exclude-joints",
            "upper",
            "--json",
        ],
        None,
    );
    assert_eq!(
        r.json()["objects"][0]["dominant_joint_vertices"]["upper"],
        0
    );

    assert_fixable(&run_in(&d, &["weights", "tube.glb", "--json"], None), 1);
    assert_fixable(
        &run_in(&d, &["transfer", "tube.glb", "sleeve.obj", "--json"], None),
        1,
    );
    assert_fixable(
        &run_in(
            &d,
            &[
                "transfer",
                "skinned.glb",
                "sleeve.obj",
                "--exclude-joints",
                "nope_",
                "--json",
            ],
            None,
        ),
        2,
    );
}

/// Decodes our own PNGs (RGB8, Sub filter): (width, height, rgb).
fn decode_png(b: &[u8]) -> (usize, usize, Vec<u8>) {
    assert_eq!(&b[..8], b"\x89PNG\r\n\x1a\n");
    let (mut w, mut h, mut z) = (0, 0, Vec::new());
    let mut o = 8;
    while o + 8 <= b.len() {
        let len = u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize;
        let ty = &b[o + 4..o + 8];
        let data = &b[o + 8..o + 8 + len];
        if ty == b"IHDR" {
            w = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
            h = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize;
        } else if ty == b"IDAT" {
            z.extend_from_slice(data);
        }
        o += 12 + len;
    }
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib(&z).unwrap();
    let stride = w * 3;
    let mut rgb = vec![0u8; w * h * 3];
    for y in 0..h {
        let row = &raw[y * (stride + 1)..(y + 1) * (stride + 1)];
        assert_eq!(row[0], 1);
        for i in 0..stride {
            let left = if i >= 3 { rgb[y * stride + i - 3] } else { 0 };
            rgb[y * stride + i] = row[1 + i].wrapping_add(left);
        }
    }
    (w, h, rgb)
}

fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| {
        (h ^ u64::from(x)).wrapping_mul(0x100_0000_01b3)
    })
}

#[test]
fn preview_is_deterministic_and_draws_the_mesh() {
    let d = tmpdir("preview");
    let batch = r#"[{"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":24,"rings":12},{"op":"create_primitive","kind":"cube","name":"crate","size":0.8,"center":[1.2,0,0]}]"#;
    run_in(&d, &["apply", "-e", batch, "-o", "props.glb"], None);
    let r = run_in(
        &d,
        &[
            "preview",
            "props.glb",
            "-o",
            "a.png",
            "--size",
            "128",
            "--wireframe",
            "--json",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(
        (j["width"].as_u64(), j["height"].as_u64()),
        (Some(256), Some(256))
    );
    // A model file with normals is drawn with its own normals (what
    // export_glb wrote: auto, 30 degrees here).
    assert_eq!(j["shading"], "keep");
    assert!(j["angle_deg"].is_null());
    let flat = run_in(
        &d,
        &[
            "preview",
            "props.glb",
            "-o",
            "flat.png",
            "--size",
            "128",
            "--shading",
            "flat",
            "--json",
        ],
        None,
    );
    assert_eq!(flat.json()["shading"], "flat");
    assert!(flat.json()["angle_deg"].is_null());
    let smooth = run_in(
        &d,
        &[
            "preview",
            "props.glb",
            "-o",
            "smooth.png",
            "--size",
            "128",
            "--shading",
            "smooth",
            "--json",
        ],
        None,
    );
    assert_eq!(smooth.code, 0, "{}", smooth.stderr);
    let auto_px = std::fs::read(d.join("a.png")).unwrap();
    assert_ne!(
        fnv(&auto_px),
        fnv(&std::fs::read(d.join("flat.png")).unwrap()),
        "the sphere shades smooth under auto"
    );
    assert_fixable(
        &run_in(
            &d,
            &[
                "preview",
                "props.glb",
                "-o",
                "x.png",
                "--shading",
                "flat",
                "--angle-deg",
                "20",
                "--json",
            ],
            None,
        ),
        2,
    );
    // A modifier stack is drawn evaluated (as exported); --cage draws the cage.
    let stack = r#"[{"op":"create_primitive","kind":"cube","name":"crate"},{"op":"add_modifier","object":"crate","modifier":{"type":"array","count":3,"offset":[1.5,0,0]}}]"#;
    assert_eq!(
        run_in(&d, &["apply", "--session", "m.mfs", "-e", stack], None).code,
        0
    );
    let ev = run_in(
        &d,
        &["preview", "m.mfs", "-o", "m.png", "--size", "64", "--json"],
        None,
    );
    assert_eq!(ev.code, 0, "{}", ev.stderr);
    assert_eq!(ev.json()["triangles"], 36);
    assert_eq!(ev.json()["modifiers"], "evaluated");
    let cage = run_in(
        &d,
        &[
            "preview", "m.mfs", "-o", "c.png", "--size", "64", "--cage", "--json",
        ],
        None,
    );
    assert_eq!(cage.json()["triangles"], 12);
    let r = run_in(&d, &["ops", "add_modifier", "--long"], None);
    assert!(r.json()["modifier"]["types"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["type"] == "bevel"));
    let a = std::fs::read(d.join("a.png")).unwrap();
    run_in(
        &d,
        &[
            "preview",
            "props.glb",
            "-o",
            "b.png",
            "--size",
            "128",
            "--wireframe",
        ],
        None,
    );
    let b = std::fs::read(d.join("b.png")).unwrap();
    assert_eq!(fnv(&a), fnv(&b), "same input must give the same PNG bytes");

    let (w, h, rgb) = decode_png(&a);
    assert_eq!((w, h), (256, 256));
    let i = (2 * w + 60) * 3;
    let bg = [rgb[i], rgb[i + 1], rgb[i + 2]];
    let non_bg = rgb.chunks_exact(3).filter(|p| *p != bg).count();
    let frac = non_bg as f64 / (w * h) as f64;
    assert!(
        frac > 0.10 && frac < 0.90,
        "mesh covers {:.1}% of the sheet",
        frac * 100.0
    );

    // Per-object rows, selection highlight from --commands.
    let sel = r#"{"op":"select","object":"crate","select":{"faces_facing":[0,1,0]}}"#;
    let r = run_in(
        &d,
        &[
            "preview",
            "props.glb",
            "-o",
            "rows.png",
            "--size",
            "64",
            "--per-object",
            "--highlight-selection",
            "--commands",
            sel,
            "--json",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        (r.json()["width"].as_u64(), r.json()["height"].as_u64()),
        (Some(256), Some(128))
    );
    let (_, _, rgb) = decode_png(&std::fs::read(d.join("rows.png")).unwrap());
    let orange = rgb
        .chunks_exact(3)
        .filter(|p| p[0] > 180 && p[1] > 70 && p[1] < 170 && p[2] < 90)
        .count();
    assert!(orange > 20, "selected faces should be orange ({orange} px)");
}

/// The worked example in docs/cli.md must keep working.
#[test]
fn docs_worked_chair_example() {
    let doc = include_str!("../../../docs/cli.md");
    let start = doc.find("`chair.json`:").expect("chair.json in docs");
    let block = &doc[start..];
    let json = &block[block.find("```json").unwrap() + 7..];
    let json = &json[..json.find("```").unwrap()];
    let d = tmpdir("chair");
    std::fs::write(d.join("chair.json"), json).unwrap();
    let r = run_in(
        &d,
        &["apply", "chair.json", "--session", "chair.mfs", "--full"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["results"][9]["counts"]["faces"], 54);
    let r = run_in(
        &d,
        &[
            "preview",
            "chair.mfs",
            "-o",
            "chair.png",
            "--wireframe",
            "--size",
            "96",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        run_in(
            &d,
            &["apply", "--session", "chair.mfs", "-o", "chair.glb"],
            None
        )
        .code,
        0
    );
    let j = run_in(&d, &["validate", "chair.glb", "--json"], None).json();
    assert_eq!(j["valid"], Value::Bool(true));
    assert_eq!(
        j["problems"].as_array().unwrap().len(),
        0,
        "a closed chair has no problems: {j}"
    );
}

#[test]
fn lindii_followups_cli() {
    let d = tmpdir("followups");
    // Imports over the face budget: budget_exceeded (not io), with fields.
    std::fs::write(
        d.join("plate.obj"),
        "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3\nf 1 3 4\n",
    )
    .unwrap();
    let r = run_in(
        &d,
        &["apply", "--in", "plate.obj", "--max-faces", "1"],
        None,
    );
    let j = assert_fixable(&r, 1);
    assert_eq!(j["error"]["code"], "budget_exceeded", "{j}");
    assert_eq!(j["error"]["field"], "data");
    assert!(r.stderr.contains("--max-faces"), "{}", r.stderr);
    let r = run_in(
        &d,
        &[
            "apply",
            "--in",
            "a=plate.obj",
            "--in",
            "b=plate.obj",
            "--max-total-faces",
            "3",
        ],
        None,
    );
    let j = assert_fixable(&r, 1);
    assert_eq!(j["error"]["limit_kind"], "total", "{j}");
    assert!(r.stderr.contains("--max-total-faces"), "{}", r.stderr);
    // --max-total-faces is stored in the session.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "--max-total-faces",
            "100",
            "-e",
            CUBE,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&d, &["info", "s.mfs"], None);
    assert_eq!(r.json()["session"]["max_total_faces"], 100);
    // Parse errors: field path and expected type, and the fix line says it.
    let r = run_in(
        &d,
        &[
            "apply",
            "-e",
            r#"[{"op":"create_primitive","kind":"uv_sphere","name":"rock"},{"op":"displace","object":"rock","noise":{"seed":"x"}}]"#,
        ],
        None,
    );
    let j = assert_fixable(&r, 1);
    assert_eq!(j["error"]["field"], "noise.seed");
    assert_eq!(j["error"]["expected"], "int");
    assert_eq!(j["failed_index"], 1);
    assert!(
        r.stderr.contains("noise.seed") && r.stderr.contains("(expected int)"),
        "{}",
        r.stderr
    );
    // Unknown modifier type: the hint lists modifier types, not ops.
    let r = run_in(
        &d,
        &[
            "apply",
            "-e",
            r#"[{"op":"create_primitive","kind":"cube","name":"post"},{"op":"add_modifier","object":"post","modifier":{"type":"ocean"}}]"#,
        ],
        None,
    );
    let j = assert_fixable(&r, 1);
    let h = j["error"]["hint"].as_str().unwrap();
    assert!(
        h.contains("Modifier types:") && h.contains("subdivide") && !h.contains("create_primitive"),
        "{h}"
    );
    // Open boolean operand.
    let r = run_in(
        &d,
        &[
            "apply",
            "-e",
            r#"[{"op":"create_primitive","kind":"cube","name":"box"},{"op":"create_primitive","kind":"grid","name":"sheet"},{"op":"boolean","object":"box","with":"sheet","mode":"union"}]"#,
        ],
        None,
    );
    let j = assert_fixable(&r, 1);
    assert_eq!(j["error"]["code"], "invalid_argument");
    assert_eq!(j["error"]["field"], "with");
}

#[test]
fn apply_preview_uses_preview_defaults() {
    let d = tmpdir("apply-preview");
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"post"},{"op":"select","object":"post","select":{"all":true}}]"#;
    let r = run_in(&d, &["apply", "-e", batch, "--preview", "p.png"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["preview"]["highlight"], false, "{j}");
    assert_eq!(j["preview"]["wireframe"], false);
    assert_eq!(j["preview"]["shading"], "object");
    let (w, _, rgb) = decode_png(&std::fs::read(d.join("p.png")).unwrap());
    let orange = rgb
        .chunks_exact(3)
        .filter(|p| p[0] > 200 && p[1] > 100 && p[1] < 180 && p[2] < 80)
        .count();
    assert_eq!(
        orange, 0,
        "no selection colour without --highlight-selection"
    );
    assert!(w > 0);
    let r = run_in(
        &d,
        &[
            "apply",
            "-e",
            batch,
            "--preview",
            "q.png",
            "--highlight-selection",
            "--wireframe",
        ],
        None,
    );
    let j = r.json();
    assert_eq!(j["preview"]["highlight"], true, "{j}");
    assert_eq!(j["preview"]["wireframe"], true);
    let (_, _, rgb) = decode_png(&std::fs::read(d.join("q.png")).unwrap());
    let orange = rgb
        .chunks_exact(3)
        .filter(|p| p[0] > 200 && p[1] > 100 && p[1] < 180 && p[2] < 80)
        .count();
    assert!(orange > 100, "selection shown when asked ({orange})");
}

#[test]
fn preview_uv_and_info_with_modifiers() {
    let d = tmpdir("uv-info");
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"crate"},{"op":"uv_unwrap","object":"crate"},{"op":"add_modifier","object":"crate","modifier":{"type":"array","count":5,"offset":[2,0,0]}}]"#;
    assert_eq!(
        run_in(&d, &["apply", "--session", "c.mfs", "-e", batch], None).code,
        0
    );
    let r = run_in(
        &d,
        &["preview", "c.mfs", "-o", "uv.png", "--uv", "--json"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["uv"], "uv0");
    assert!(j["objects"][0]["charts"].as_u64().unwrap() >= 1, "{j}");
    let (_, _, rgb) = decode_png(&std::fs::read(d.join("uv.png")).unwrap());
    let coloured = rgb
        .chunks_exact(3)
        .filter(|p| p.iter().max().unwrap() - p.iter().min().unwrap() > 40)
        .count();
    assert!(coloured > 1000, "charts are filled ({coloured} px)");
    let r = run_in(
        &d,
        &["preview", "c.mfs", "-o", "uv2.png", "--uv", "uv7", "--json"],
        None,
    );
    let j = assert_fixable(&r, 1);
    assert_eq!(j["error"]["code"], "no_uv_layer");
    // info: the stack and evaluated counts next to the cage.
    let r = run_in(&d, &["info", "c.mfs"], None);
    let j = r.json();
    let o = &j["object_details"][0];
    assert_eq!(o["faces"], 6);
    assert_eq!(o["modifiers"]["evaluated"]["faces"], 30, "{o}");
    assert_eq!(o["modifiers"]["stack"][0]["type"], "array");
    assert_eq!(j["totals"]["evaluated_faces"], 30);
    let r = run_in(&d, &["info", "c.mfs", "--text"], None);
    assert!(
        r.stdout.contains("modifiers: array -> evaluated"),
        "{}",
        r.stdout
    );
}

#[test]
fn preview_counts_and_hatches_back_faces() {
    let d = tmpdir("backfaces");
    // An inward extrusion of a red box: its new walls face in.
    let bad = r#"[{"op":"create_primitive","kind":"cube","name":"kart"},{"op":"set_material","object":"kart","name":"paint","color":[0.8,0.05,0.05]},{"op":"select","object":"kart","select":{"faces_facing":[0,1,0]}},{"op":"extrude","object":"kart","distance":-0.4}]"#;
    let r = run_in(
        &d,
        &[
            "apply",
            "-e",
            bad,
            "--session",
            "bad.mfs",
            "--preview",
            "bad.png",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    let n = j["preview"]["back_faces_visible"].as_u64().unwrap();
    assert!(n > 0, "{j}");
    assert!(
        j["preview"]["back_face_pixels"].as_u64().unwrap() > 10_000,
        "{j}"
    );
    assert!(
        j["preview"]["back_faces_by_view"][0]["pixels"]
            .as_u64()
            .unwrap()
            > 0,
        "{j}"
    );
    assert_eq!(j["preview"]["back_faces_by_view"][0]["view"], "front");
    assert_eq!(j["preview"]["materials"], true);
    assert!(r.stderr.contains("visible back faces"), "{}", r.stderr);
    let magenta = |file: &str| {
        let (_, _, rgb) = decode_png(&std::fs::read(d.join(file)).unwrap());
        rgb.chunks_exact(3)
            .filter(|p| p[0] == 255 && p[1] == 0 && p[2] == 255)
            .count()
    };
    assert!(magenta("bad.png") > 1000, "hatch drawn");
    // `preview` reports the same count, with materials or without.
    let r = run_in(&d, &["preview", "bad.mfs", "-o", "p.png", "--json"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["back_faces_visible"].as_u64(), Some(n));
    let r = run_in(
        &d,
        &[
            "preview",
            "bad.mfs",
            "-o",
            "g.png",
            "--no-materials",
            "--json",
        ],
        None,
    );
    let j = r.json();
    assert_eq!(j["materials"], false);
    assert_eq!(j["back_faces_visible"].as_u64(), Some(n));
    assert!(magenta("g.png") > 1000);
    let r = run_in(&d, &["preview", "bad.mfs", "-o", "t.png"], None);
    assert!(r.stdout.contains("visible back faces"), "{}", r.stdout);
    // A clean red box: none.
    let clean = r#"[{"op":"create_primitive","kind":"cube","name":"kart"},{"op":"set_material","object":"kart","name":"paint","color":[0.8,0.05,0.05]}]"#;
    let r = run_in(
        &d,
        &[
            "apply",
            "-e",
            clean,
            "--preview",
            "ok.png",
            "--no-materials",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["preview"]["back_faces_visible"], 0, "{j}");
    assert_eq!(j["preview"]["back_face_pixels"], 0, "{j}");
    assert_eq!(j["preview"]["materials"], false);
    // A clean sphere and torus: silhouette specks (the default 512 tiles
    // show a few back-face pixels at the rims) neither count nor warn.
    let round = r#"[{"op":"create_primitive","kind":"uv_sphere","name":"ball"},{"op":"create_primitive","kind":"torus","name":"ring","center":[2,0,0]}]"#;
    let r = run_in(&d, &["apply", "-e", round, "--preview", "round.png"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["preview"]["back_faces_visible"], 0, "{j}");
    assert_eq!(j["preview"]["back_face_pixels"], 0, "{j}");
    assert!(!r.stderr.contains("back faces"), "{}", r.stderr);
    assert_eq!(magenta("ok.png"), 0);
    let (_, _, rgb) = decode_png(&std::fs::read(d.join("ok.png")).unwrap());
    let red = rgb
        .chunks_exact(3)
        .filter(|p| p[0] > 120 && p[1] < 60 && p[2] < 60)
        .count();
    assert_eq!(red, 0, "--no-materials draws grey");
}

#[test]
fn bbox_is_evaluated_in_info_and_replies() {
    let d = tmpdir("bbox-eval");
    // A radial fence: one post at x=2, eight copies around the origin.
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"fence","size":0.2,"center":[2,0,0]},{"op":"add_modifier","object":"fence","modifier":{"type":"array","count":8,"axis":"y"}}]"#;
    let r = run_in(
        &d,
        &["apply", "-e", batch, "--session", "f.mfs", "--full"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    let st = &j["results"][1]["stats"];
    let x = |v: &Value| v.as_f64().unwrap();
    assert!((x(&st["bbox"]["min"][0]) + 2.1).abs() < 1e-4, "{st}");
    assert!((x(&st["cage_bbox"]["min"][0]) - 1.9).abs() < 1e-4, "{st}");
    assert_eq!(
        (&st["tris"], &st["cage_tris"]),
        (&serde_json::json!(96), &serde_json::json!(12)),
        "{st}"
    );
    assert_eq!(
        (&st["vertices"], &st["cage_vertices"]),
        (&serde_json::json!(64), &serde_json::json!(8)),
        "{st}"
    );
    assert_eq!(
        (&st["faces"], &st["cage_faces"]),
        (&serde_json::json!(48), &serde_json::json!(6)),
        "{st}"
    );
    // --dry-run: cage counts with the evaluated ones beside them.
    let r = run_in(&d, &["apply", "-e", batch, "--dry-run"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let o = &r.json()["dry_run"]["objects"][0];
    assert_eq!(o["counts"]["faces"], 6, "{o}");
    assert_eq!(o["counts"]["evaluated"]["triangles"], 96, "{o}");
    assert!((x(&o["bbox"]["min"][0]) + 2.1).abs() < 1e-4, "{o}");
    let j = run_in(&d, &["info", "f.mfs"], None).json();
    assert!((x(&j["bbox"]["min"][0]) + 2.1).abs() < 1e-4, "{j}");
    assert!((x(&j["cage_bbox"]["min"][0]) - 1.9).abs() < 1e-4, "{j}");
    let o = &j["object_details"][0];
    assert!((x(&o["bbox"]["min"][0]) + 2.1).abs() < 1e-4, "{o}");
    assert!((x(&o["cage_bbox"]["min"][0]) - 1.9).abs() < 1e-4, "{o}");
    // --out: GLB stats are the evaluated box; OBJ holds the cage.
    let r = run_in(&d, &["apply", "--session", "f.mfs", "-o", "f.glb"], None);
    assert!((x(&r.json()["bbox"]["min"][0]) + 2.1).abs() < 1e-4);
    let r = run_in(&d, &["apply", "--session", "f.mfs", "-o", "f.obj"], None);
    assert!((x(&r.json()["bbox"]["min"][0]) - 1.9).abs() < 1e-4);
    assert!(
        r.stderr.contains("modifier stacks are not written"),
        "{}",
        r.stderr
    );
    // No modifiers: no cage_bbox.
    let j = run_in(&d, &["info", "f.glb"], None).json();
    assert!(j["cage_bbox"].is_null(), "{j}");
    assert!(j["object_details"][0]["cage_bbox"].is_null());
}

#[test]
fn validate_reports_self_intersection_with_a_fix() {
    let d = tmpdir("self-intersect");
    // An unclamped bevel wider than the box folds it through itself.
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"block"},{"op":"bevel","object":"block","select":{"all":true},"width":0.8,"clamp":false}]"#;
    let r = run_in(&d, &["apply", "-e", batch, "-o", "block.glb"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&d, &["validate", "block.glb", "--json"], None);
    assert_eq!(r.code, 1, "{}", r.stdout);
    let j = r.json();
    let probs = j["problems"].as_array().unwrap();
    let p = probs
        .iter()
        .find(|p| p["kind"] == "self_intersection")
        .unwrap_or_else(|| panic!("{j}"));
    let fix = p["fix"].as_str().unwrap();
    assert!(
        fix.contains("clamp") && fix.contains("boolean") && fix.contains("solidify"),
        "{fix}"
    );
    assert!(
        !probs.iter().any(|p| p["kind"] == "invalid_topology"),
        "{j}"
    );
    assert!(!j.to_string().contains("should not happen"), "{j}");
    // Two overlapping boxes joined into one object: a warning, still valid.
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"crate"},{"op":"create_primitive","kind":"cube","name":"lid","size":0.6,"center":[0.2,0.5,0]},{"op":"join","objects":["crate","lid"],"name":"crate"}]"#;
    let r = run_in(&d, &["apply", "-e", batch, "-o", "crate.glb"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&d, &["validate", "crate.glb", "--json"], None);
    assert_eq!(r.code, 0, "{}", r.stdout);
    let j = r.json();
    assert_eq!(j["valid"], true, "{j}");
    let probs = j["problems"].as_array().unwrap();
    let p = probs
        .iter()
        .find(|p| p["kind"] == "overlapping_parts")
        .unwrap_or_else(|| panic!("{j}"));
    assert_eq!(p["severity"], "warning");
    assert!(p["fix"].as_str().unwrap().contains("boolean union"), "{p}");
    assert!(
        !probs.iter().any(|p| p["kind"] == "self_intersection"),
        "{j}"
    );
}

#[test]
fn tags_and_edge_selectors_round_trip_through_a_session() {
    let d = tmpdir("tags");
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "-e",
            r#"{"op":"create_primitive","kind":"cylinder","name":"mug","segments":12}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    // Primitive positional tags are documented, not listed in the reply.
    assert!(r.json()["result"].get("new_tags").is_none(), "{}", r.stdout);
    // Select by tag, extrude, bevel the new rim: no ids anywhere.
    let batch = r#"[
      {"op":"select","object":"mug","select":{"tag":"top"}},
      {"op":"inset","object":"mug","thickness":0.05},
      {"op":"extrude","object":"mug","distance":-0.8},
      {"op":"bevel","object":"mug","select":{"edges":"border","of":{"tag":"inset_wall"}},"width":0.01}
    ]"#;
    // --full: a brief reply drops these lines (the tags an edit always adds).
    let r = run_in(
        &d,
        &["apply", "--session", "s.mfs", "--full", "-e", batch],
        None,
    );
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let res = &r.json()["results"];
    assert_eq!(res[1]["new_tags"], json!(["inset", "inset_wall"]));
    assert_eq!(res[2]["new_tags"], json!(["extrude_wall", "extruded"]));
    assert_eq!(res[3]["new_tags"], json!(["bevel"]));
    // The session replays to the same tags.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "-e",
            r#"{"op":"query","object":"mug","include":["tags"]}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let t = &r.json()["result"]["query"]["tags"];
    assert_eq!(t["extrude_wall"], 12, "{t}");
    assert_eq!(t["inset"], 1, "{t}");
    // A misspelled tag is an error with a fix.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "-e",
            r#"{"op":"select","object":"mug","select":{"tag":"rim"}}"#,
        ],
        None,
    );
    let e = assert_fixable(&r, 1);
    assert_eq!(e["error"]["field"], "select.tag");
}

/// The crate ships docs/command-api.md (the `ops` help text), packed, and
/// copies of the licence files, so `cargo publish` packages them; they must
/// match. The packed file is compared by its text: another zlib may pack it
/// differently.
#[test]
fn packaged_copies_match_the_repository() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pairs = [
        ("NOTICE", "crates/meshforge-cli/NOTICE"),
        ("NOTICE", "crates/meshforge/NOTICE"),
        ("NOTICE", "crates/meshforge-wasm/NOTICE"),
        ("LICENSE-MIT", "crates/meshforge-cli/LICENSE-MIT"),
        ("LICENSE-APACHE", "crates/meshforge-cli/LICENSE-APACHE"),
        ("LICENSE-MIT", "crates/meshforge-wasm/LICENSE-MIT"),
        ("LICENSE-APACHE", "crates/meshforge-wasm/LICENSE-APACHE"),
        ("LICENSE-MIT", "crates/meshforge/LICENSE-MIT"),
        ("LICENSE-APACHE", "crates/meshforge/LICENSE-APACHE"),
    ];
    for (a, b) in pairs {
        let x = std::fs::read(root.join(a)).unwrap();
        let y = std::fs::read(root.join(b)).unwrap();
        assert!(x == y, "{b} differs from {a}: copy it again (cp {a} {b})");
    }
    let (a, b) = (
        "docs/command-api.md",
        "crates/meshforge-cli/command-api.md.z",
    );
    let packed = std::fs::read(root.join(b)).unwrap();
    let text = miniz_oxide::inflate::decompress_to_vec_zlib(&packed)
        .unwrap_or_else(|e| panic!("{b} does not unpack ({e}): run scripts/pack-docs.sh"));
    let text = String::from_utf8(text)
        .unwrap_or_else(|e| panic!("{b} is not text ({e}): run scripts/pack-docs.sh"));
    let docs = std::fs::read_to_string(root.join(a)).unwrap();
    assert!(
        text == docs,
        "{b} is not {a} packed: run scripts/pack-docs.sh"
    );
    // A merge with a branch that edited the old copy can bring it back.
    let old = "crates/meshforge-cli/command-api.md";
    assert!(
        !root.join(old).exists(),
        "{old} is no longer used: git rm it, then run scripts/pack-docs.sh"
    );
}

#[test]
fn sweep_and_pipe_round_trip() {
    let d = tmpdir("sweep");
    let cmds = r#"[{"op":"sweep","name":"rail","profile":[[-0.03,-0.02],[0.03,-0.02],[0.03,0.02],[-0.03,0.02]],"path":[[0,1,0],[1,1,0],[1,1,1]],"smooth":8},
{"op":"tube","name":"handle","path":[[0.5,0.2,0],[0.75,0.2,0],[0.75,0.8,0],[0.5,0.8,0]],"radius":0.04,"inner_radius":0.03,"segments":12,"smooth":6}]"#;
    std::fs::write(d.join("cmds.json"), cmds).unwrap();
    let r = run_in(
        &d,
        &["apply", "cmds.json", "-o", "props.glb", "--full"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(
        j["results"][0]["face_groups"]["cap_end"],
        serde_json::json!([65, 1])
    );
    assert_eq!(j["results"][1]["op"], "pipe");
    assert!(d.join("props.glb").exists());
    let r = run_in(
        &d,
        &["apply", "-", "--in", "props.glb"],
        Some(r#"{"op":"query","include":["objects"]}"#),
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    // A degenerate path fails with a fix hint.
    let r = run_in(
        &d,
        &["apply", "-"],
        Some(r#"{"op":"pipe","path":[[0,0,0]],"radius":0.1}"#),
    );
    let j = assert_fixable(&r, r.code.max(1));
    assert_eq!(j["error"]["field"], "path");
}

#[test]
fn revolve_and_lathe_round_trip() {
    let d = tmpdir("revolve");
    let cmds = r#"[{"op":"revolve","name":"vase","profile":[[0,0],[0.3,0],[0.4,0.3],[0.15,0.8],[0.2,1]],"segments":24},{"op":"lathe","name":"mug","profile":[[0,0],[0.4,0],[0.4,1],[0.35,1],[0.35,0.1],[0,0.1]],"segments":16,"center":[1,0,0]}]"#;
    std::fs::write(d.join("cmds.json"), cmds).unwrap();
    let r = run_in(
        &d,
        &["apply", "cmds.json", "-o", "vase.glb", "--full"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["results"][0]["counts"]["faces"], 97, "{j}");
    assert_eq!(j["results"][0]["closed"], true, "{j}");
    assert_eq!(j["results"][1]["op"], "revolve");
    assert_eq!(j["results"][1]["closed"], true, "{j}");
    // The exported file reads back closed (welded by position).
    let r = run_in(
        &d,
        &["apply", "-", "--in", "vase.glb"],
        Some(r#"{"op":"query","include":["objects"]}"#),
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    // A bad profile fails with a fix hint.
    let r = run_in(
        &d,
        &["apply", "-"],
        Some(r#"{"op":"revolve","profile":[[0.5,0],[0,0.5],[0.5,1]]}"#),
    );
    let j = assert_fixable(&r, 1);
    assert_eq!(j["error"]["field"], "profile[1]", "{j}");
    // `ops` lists it.
    let r = run_in(&d, &["ops", "revolve"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("profile"), "{}", r.stdout);
    // loft: blade.
    let r = run_in(
        &d,
        &["apply", "-", "-o", "blade.glb", "--full"],
        Some(
            r#"{"op":"loft","name":"blade","sections":[{"points":[[-0.04,0],[0,-0.008],[0.04,0],[0,0.008]],"y":0},{"y":0.7,"scale":0.8},{"y":0.85,"scale":0.05}]}"#,
        ),
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["result"]["counts"]["faces"], 10, "{j}");
    assert_eq!(j["result"]["closed"], true, "{j}");
    assert!(d.join("blade.glb").exists());
    let r = run_in(
        &d,
        &["apply", "-"],
        Some(r#"{"op":"loft","sections":[{"y":0},{"y":1}]}"#),
    );
    let j = assert_fixable(&r, 1);
    assert_eq!(j["error"]["field"], "sections[0].points", "{j}");
}

#[test]
fn create_text_round_trip() {
    let d = tmpdir("text");
    let cmds = r#"[{"op":"create_text","text":"OPEN\nDaily","name":"sign","size":0.3,"depth":0.05},{"op":"select","object":"sign","select":{"tag":"front"}},{"op":"set_material","object":"sign","name":"paint","color":[0.9,0.2,0.1],"target":"selection"}]"#;
    let r = run_in(&d, &["apply", "-", "-o", "sign.glb", "--full"], Some(cmds));
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["ok"], Value::Bool(true), "{j}");
    assert_eq!(j["results"][0]["text"]["glyphs"], 9);
    assert_eq!(j["results"][0]["text"]["lines"], 2);
    assert!(j["results"][1]["selection"]["count"].as_u64().unwrap() > 0);
    // The written file re-imports as one closed object.
    let r = run_in(
        &d,
        &["apply", "-", "--in", "sign.glb"],
        Some(
            r#"[{"op":"merge_by_distance","object":"sign","distance":1e-5},{"op":"query","object":"sign","include":["counts","validate"]}]"#,
        ),
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let q = &r.json()["results"][1]["query"];
    assert_eq!(q["validate"]["valid"], Value::Bool(true), "{q}");
    assert_eq!(q["counts"]["boundary_loops"], 0, "{q}");
}

#[test]
fn load_font_from_a_path() {
    let d = tmpdir("font");
    std::fs::write(d.join("tiny.ttf"), meshforge::text::fixture::font()).unwrap();
    let cmds = r#"[{"op":"load_font","name":"tiny","path":"tiny.ttf"},{"op":"create_text","text":"HOI","font":"tiny","name":"t","bevel":0.01}]"#;
    let r = run_in(&d, &["apply", "-"], Some(cmds));
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["ok"], Value::Bool(true), "{j}");
    assert_eq!(j["results"][0]["font"]["glyphs"], 4);
    assert_eq!(j["results"][1]["text"]["glyphs"], 3);
    let r = run_in(
        &d,
        &["apply", "-"],
        Some(r#"{"op":"load_font","path":"missing.ttf"}"#),
    );
    assert_ne!(r.code, 0);
    assert!(r.stdout.contains("missing.ttf") || r.stderr.contains("missing.ttf"));
}

#[test]
fn apply_batches_reply_brief_by_default() {
    let d = tmpdir("brief");
    let batch = format!(
        r#"[{CUBE},{{"op":"select","object":"box","select":{{"faces_facing":[0,1,0]}}}},{{"op":"extrude","object":"box","distance":0.5}}]"#
    );
    let brief = run_in(&d, &["apply", "-e", &batch], None);
    let full = run_in(&d, &["apply", "--full", "-e", &batch], None);
    assert_eq!(brief.code, 0, "{}", brief.stderr);
    let j = brief.json();
    // Only the select line has news (its count); the others are counted.
    assert_eq!(
        j["results"],
        serde_json::json!([{"op":"select","object":"box","ok":true,"selected":{"faces":1},"index":1}])
    );
    assert_eq!(j["applied"], 3);
    assert_eq!(j["objects"][0]["name"], "box");
    assert_eq!(j["objects"][0]["tris"], 20);
    assert_eq!(j["objects"][0]["shells"], 1);
    assert!(j.get("undo").is_none(), "{j}");
    assert!(full.json()["results"][2]["counts"].is_object());
    assert!(brief.stdout.len() * 2 < full.stdout.len());
    assert_eq!(brief.stdout.trim().lines().count(), 1, "one line");
    // A single command replies brief too (its line is kept); --full or
    // "reply":"full" for every field.
    let one = run_in(&d, &["apply", "-e", CUBE], None);
    assert_eq!(
        one.json()["result"],
        serde_json::json!({"op":"create_primitive","object":"box","ok":true,"new":["box"]})
    );
    assert_eq!(one.json()["objects"][0]["tris"], 12);
    let one = run_in(&d, &["apply", "--full", "-e", CUBE], None);
    assert!(one.json()["result"]["counts"].is_object());
    let one = run_in(
        &d,
        &[
            "apply",
            "-e",
            r#"{"op":"create_primitive","kind":"cube","name":"box","reply":"full"}"#,
        ],
        None,
    );
    assert!(one.json()["result"]["counts"].is_object());
    assert!(one.json().get("objects").is_none());
    let one = run_in(&d, &["apply", "--brief", "-e", CUBE], None);
    assert_eq!(one.json()["result"]["new"], serde_json::json!(["box"]));
    // Brief replies (single commands too) leave out the session path;
    // --full keeps it.
    let s = run_in(&d, &["apply", "--session", "b.mfs", "-e", &batch], None);
    assert_eq!(s.code, 0, "{}", s.stderr);
    assert!(s.json().get("session").is_none(), "{}", s.stdout);
    assert!(!s.stdout.contains("b.mfs"), "{}", s.stdout);
    let c2 = r#"{"op":"create_primitive","kind":"cube","name":"box2"}"#;
    let s = run_in(
        &d,
        &["apply", "--session", "b.mfs", "--full", "-e", c2],
        None,
    );
    assert_eq!(s.json()["session"], "b.mfs");
    let s = run_in(
        &d,
        &[
            "apply",
            "--session",
            "b.mfs",
            "-e",
            r#"{"op":"query","object":"box"}"#,
        ],
        None,
    );
    assert!(s.json().get("session").is_none(), "{}", s.stdout);
    assert_eq!(s.json()["result"]["query"]["counts"]["faces"], 10);
    let bad = r#"[{"op":"create_primitive","kind":"cube","name":"box3"},{"op":"extrude","object":"zz","distance":1}]"#;
    let e = run_in(&d, &["apply", "--session", "b.mfs", "-e", bad], None);
    assert_eq!(e.code, 1);
    assert!(e.json().get("session").is_none(), "{}", e.stdout);
    assert_eq!(e.json()["session_saved"], false);
    let e = run_in(
        &d,
        &["apply", "--session", "b.mfs", "--full", "-e", bad],
        None,
    );
    assert_eq!(e.json()["session"], "b.mfs");
    // A failed batch: the error and its fix, nothing about what ran (it was
    // rolled back), in a few hundred bytes.
    let bad = format!(r#"[{CUBE},{{"op":"extrude","object":"zz","distance":1}}]"#);
    let e = run_in(&d, &["apply", "-e", &bad], None);
    assert_eq!(e.code, 1);
    let j = e.json();
    assert_eq!(j["error"]["code"], "unknown_object");
    assert!(j["error"]["message"]
        .as_str()
        .unwrap()
        .contains("does not exist"));
    assert!(
        j["error"]["hint"].as_str().unwrap().contains("query"),
        "{j}"
    );
    assert_eq!(j["error"]["available"], json!(["box"]), "{j}");
    assert!(j.get("objects").is_none(), "{j}");
    assert!(j.get("rolled_back").is_none(), "nothing was saved: {j}");
    // --full keeps what ran before the failing command.
    let f = run_in(&d, &["apply", "--full", "-e", &bad], None).json();
    assert_eq!(f["results"][0]["op"], "create_primitive", "{f}");
    assert!(
        e.stdout.len() < 450,
        "{} bytes: {}",
        e.stdout.len(),
        e.stdout
    );
    // A parse error says each thing once: the field and its values in the
    // message, the fix in the hint; the valid ops only for an unknown op.
    let bad = format!(r#"[{CUBE},{{"op":"query","object":"box","include":["counts","closd"]}}]"#);
    let e = run_in(&d, &["apply", "-e", &bad], None);
    let j = e.json();
    assert_eq!(j["error"]["field"], "include", "{j}");
    let m = j["error"]["message"].as_str().unwrap();
    assert!(m.contains("one of counts, bbox"), "{m}");
    let h = j["error"]["hint"].as_str().unwrap();
    assert!(
        h.starts_with("did you mean 'closed'?") && h.contains("Example:"),
        "{h}"
    );
    assert!(
        !h.contains("Valid ops") && !h.contains("counts, bbox"),
        "{h}"
    );
    assert!(j["error"].get("detail").is_none() && j["error"].get("expected").is_none());
    assert_eq!(
        e.stdout.matches("volume").count(),
        1,
        "values once: {}",
        e.stdout
    );
    assert!(
        e.stdout.len() < 600,
        "{} bytes: {}",
        e.stdout.len(),
        e.stdout
    );
    let e = run_in(&d, &["apply", "-e", r#"{"op":"extrud"}"#], None);
    let j = e.json();
    assert!(j["error"]["message"]
        .as_str()
        .unwrap()
        .contains("`extrude`"));
    assert!(j["error"]["hint"]
        .as_str()
        .unwrap()
        .starts_with("did you mean 'extrude'?"));
}

#[test]
fn session_checkpoint_restore_round_trip() {
    let d = tmpdir("checkpoints");
    let apply = |cmd: &str| {
        let r = run_in(&d, &["apply", "--session", "s.mfs", "-e", cmd], None);
        assert_eq!(r.code, 0, "{cmd}: {}", r.stderr);
        r.json()
    };
    apply(CUBE);
    apply(r#"{"op":"checkpoint","name":"before"}"#);
    apply(r#"{"op":"subdivide","object":"box","levels":2}"#);
    // The checkpoint survives between invocations (the session replays).
    let l = apply(r#"{"op":"list_checkpoints"}"#);
    assert_eq!(l["result"]["checkpoints"]["list"][0]["name"], "before");
    let r = apply(r#"{"op":"restore","name":"before"}"#);
    assert_eq!(r["objects"][0]["name"], "box", "{r}");
    let q = apply(r#"{"op":"query","object":"box","include":["counts"]}"#);
    assert_eq!(q["result"]["query"]["counts"]["faces"], 6);
    let u = apply(r#"{"op":"undo"}"#);
    assert_eq!(
        u["result"]["reverted"],
        serde_json::json!(["restore before"])
    );
    let q = apply(r#"{"op":"query","object":"box","include":["counts"]}"#);
    assert_eq!(q["result"]["query"]["counts"]["faces"], 96);
    // Errors carry a fix.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "-e",
            r#"{"op":"restore","name":"befor"}"#,
        ],
        None,
    );
    assert_eq!(r.code, 1);
    assert_eq!(r.json()["error"]["code"], "unknown_checkpoint");
    assert!(r.stderr.contains("did you mean 'before'"), "{}", r.stderr);
    // list_checkpoints is read-only: not logged in the session file.
    let log = std::fs::read_to_string(d.join("s.mfs")).unwrap();
    assert!(!log.contains("list_checkpoints"));
    assert!(log.contains("\"checkpoint\""));
}

#[test]
fn ops_exports_json_schema_and_gbnf() {
    let d = tmpdir("opsfmt");
    let r = run_in(&d, &["ops", "--format", "json-schema"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert!(j.get("ok").is_none(), "the schema itself, no ok key");
    assert_eq!(j["$schema"], "https://json-schema.org/draft/2020-12/schema");
    let ops = j["$defs"]["command"]["oneOf"].as_array().unwrap();
    assert!(ops
        .iter()
        .any(|o| o["properties"]["op"]["const"] == "checkpoint"));
    let r = run_in(&d, &["ops", "extrude", "--format", "json-schema"], None);
    assert_eq!(r.json()["properties"]["op"]["const"], "extrude");
    let r = run_in(&d, &["ops", "--format", "gbnf"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("root ::= "));
    assert!(r.stdout.contains("cmd-checkpoint ::= "));
    let r = run_in(&d, &["ops", "--format", "yaml"], None);
    assert_eq!(r.code, 2);
}

/// Rigging ops in a batch: inline joints, brief counts, the skin in the
/// written .glb, and re-weighting / transfer after loading it back.
#[test]
fn rig_ops_batch_round_trip() {
    let d = tmpdir("rig");
    let batch = r#"[
      {"op":"create_primitive","kind":"cylinder","name":"arm","radius":0.2,"height":2,"segments":12,"center":[0,1,0]},
      {"op":"loop_cut","object":"arm","select":{"edges":"vertical"},"cuts":7},
      {"op":"auto_weights","objects":["arm"],"skeleton":"arm_rig","joints":[
        {"name":"upper","head":[0,0,0]},
        {"name":"lower","parent":"upper","head":[0,1,0],"tail":[0,2,0]}]}
    ]"#;
    let r = run_in(&d, &["apply", "-e", batch, "-o", "arm.glb"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    // Brief: the echo lines (create, loop_cut) are left out; the rig line
    // (index 2) keeps its counts.
    assert_eq!(j["applied"], 3, "{j}");
    assert_eq!(j["results"][0]["index"], 2, "{j}");
    let skin = &j["results"][0]["skin"];
    assert_eq!(skin["skeleton"], "arm_rig", "{j}");
    assert_eq!(skin["vertices"], 108, "{j}");
    assert_eq!(skin["unweighted"], 0, "{j}");
    assert_eq!(skin["joints_used"], 2, "{j}");
    assert!(skin.get("detail").is_none(), "brief by default: {j}");
    assert_eq!(j["results"][0]["skeleton"]["tips"], json!(["lower_end"]));
    let scene = gltf::import(&std::fs::read(d.join("arm.glb")).unwrap()).unwrap();
    assert_eq!(scene.skeletons.len(), 1);
    assert_eq!(scene.skeletons[0].len(), 3);
    assert_eq!(scene.objects[0].skeleton, Some(0));
    assert!(scene.objects[0].mesh.skin_weights().is_some());

    // Load it back: the skeleton comes along, so an edit can be re-weighted
    // without naming it, and a sleeve weighted from the arm.
    let edit = r#"[
      {"op":"select","object":"arm","select":{"faces_facing":[0,1,0]}},
      {"op":"extrude","object":"arm","distance":0.2},
      {"op":"auto_weights","objects":["arm"]},
      {"op":"duplicate","object":"arm","name":"sleeve","scale":[1.1,1,1.1],"pivot":[0,1,0]},
      {"op":"transfer_weights","object":"sleeve","from":"arm"}
    ]"#;
    let r = run_in(
        &d,
        &[
            "apply", "--full", "-e", edit, "--in", "arm.glb", "-o", "both.glb",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["results"][2]["skin"]["unweighted"], 0, "{j}");
    assert_eq!(j["results"][4]["skin"]["unweighted"], 0, "{j}");
    assert!(j["results"][4]["skin"]["detail"]["objects"][0]["matched"]
        .as_u64()
        .is_some_and(|m| m > 0));
    let scene = gltf::import(&std::fs::read(d.join("both.glb")).unwrap()).unwrap();
    assert_eq!(scene.objects.len(), 2);
    assert!(scene
        .objects
        .iter()
        .all(|o| o.skeleton == Some(0) && o.mesh.skin_weights().is_some()));

    // Errors carry a fix.
    let r = run_in(
        &d,
        &[
            "apply",
            "-e",
            r#"{"op":"transfer_weights","object":"arm","from":"zz"}"#,
            "--in",
            "arm.glb",
        ],
        None,
    );
    assert_eq!(r.code, 1);
    assert_eq!(r.json()["error"]["code"], "unknown_object");
}

/// Fitting in a batch on the CC0 mannequin: a shirt from a tube,
/// shrinkwrapped, then checked; brief lines carry fit and poke_through,
/// and the log says what happened.
#[test]
fn fit_ops_batch_round_trip() {
    let d = tmpdir("fit");
    let body = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/synth/mannequin.obj");
    let arg = format!("body={}", body.display());
    let batch = r#"[
      {"op":"create_primitive","kind":"cylinder","name":"shirt","radius":0.17,"height":0.3,"segments":32,"capped":false,"center":[0,1.1,0]},
      {"op":"transform","object":"shirt","target":"object","scale":[1,1,0.65]},
      {"op":"loop_cut","object":"shirt","select":{"edges":"vertical"},"cuts":8},
      {"op":"shrinkwrap","object":"shirt","target":"body","offset":0.01,"smooth":2},
      {"op":"check_poke_through","object":"shirt","against":"body","clearance":0.005}
    ]"#;
    let r = run_in(
        &d,
        &["apply", "-e", batch, "--in", &arg, "-o", "shirt.glb"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    let lines = j["results"].as_array().unwrap();
    let fit = lines
        .iter()
        .find(|l| l["op"] == "shrinkwrap")
        .expect("fit line");
    assert_eq!(fit["fit"]["target"], "body", "{j}");
    assert_eq!(fit["fit"]["flipped"], 0, "{j}");
    let poke = lines
        .iter()
        .find(|l| l["op"] == "check_poke_through")
        .expect("poke line");
    assert_eq!(poke["poke_through"]["clean"], true, "{j}");
    assert!(r.stderr.contains("wrapped onto 'body'"), "{}", r.stderr);
    assert!(r.stderr.contains("clean against 'body'"), "{}", r.stderr);
    assert!(d.join("shirt.glb").exists());
    // Errors carry a fix.
    let r = run_in(
        &d,
        &[
            "apply",
            "-e",
            r#"{"op":"shrinkwrap","object":"body","target":"body"}"#,
            "--in",
            &arg,
        ],
        None,
    );
    let e = assert_fixable(&r, 1);
    assert_eq!(e["error"]["field"], "target");
}

/// The agent flow Sterling asked for: terrain, a house placed and sunk, a
/// deck across two banks, rails on the deck, and a final contact check
/// that passes; then a floating rail makes the check fail with a fix.
#[test]
fn place_and_check_contacts_round_trip() {
    let d = tmpdir("place");
    let ses = d.join("scene.mfs");
    let ses = ses.to_str().unwrap();
    let batch = r#"[
      {"op":"create_primitive","kind":"grid","name":"terrain","nx":8,"ny":8,"size_x":20,"size_y":20},
      {"op":"transform","object":"terrain","target":"object","rotate_deg":[-90,0,0]},
      {"op":"displace","object":"terrain","noise":{"seed":3,"amplitude":0.4,"frequency":0.2}},
      {"op":"create_primitive","kind":"cube","name":"house","size":[3,2.5,3],"center":[-5,6,-5]},
      {"op":"place","object":"house","on":"terrain","sink":0.05},
      {"op":"create_primitive","kind":"cube","name":"bank_l","size":[2,1,4],"center":[2.5,6,4]},
      {"op":"create_primitive","kind":"cube","name":"bank_r","size":[2,1,4],"center":[7.5,6,4]},
      {"op":"place","object":"bank_l","on":"terrain","sink":0.05},
      {"op":"place","object":"bank_r","on":"terrain","sink":0.05},
      {"op":"create_primitive","kind":"cube","name":"deck","size":[5,0.2,1.5],"center":[5,9,4]},
      {"op":"place","object":"deck","on":["bank_l","bank_r"],"contact":"first"},
      {"op":"create_primitive","kind":"cube","name":"rail_l","size":[5,0.5,0.05],"center":[5,9,3.3]},
      {"op":"create_primitive","kind":"cube","name":"rail_r","size":[5,0.5,0.05],"center":[5,9,4.7]},
      {"op":"place","object":"rail_l","on":"deck"},
      {"op":"place","object":"rail_r","on":"deck"},
      {"op":"check_contacts","ground":"terrain","require":{"floating":0}}
    ]"#;
    let r = run_in(&d, &["apply", "--session", ses, "-e", batch], None);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let j = r.json();
    let lines = j["results"].as_array().unwrap();
    let house = lines
        .iter()
        .find(|l| l["op"] == "place" && l["object"] == "house")
        .expect("house line");
    assert_eq!(house["placement"]["sink"], 0.05, "{j}");
    let check = lines
        .iter()
        .find(|l| l["op"] == "check_contacts")
        .expect("check line");
    assert!(check["contacts"].get("floating").is_none(), "{j}");
    assert!(
        check["contacts"].get("pairs").is_none(),
        "brief keeps no pairs: {j}"
    );
    assert!(r.stderr.contains("placed on 'terrain'"), "{}", r.stderr);
    assert!(r.stderr.contains("nothing floats"), "{}", r.stderr);
    // A rail lifted 4 cm: the check fails, with a fix in the hint.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            ses,
            "-e",
            r#"[{"op":"transform","object":"rail_l","target":"object","translate":[0,0.04,0]},{"op":"check_contacts","ground":"terrain","require":{"floating":0}}]"#,
        ],
        None,
    );
    let e = assert_fixable(&r, 1);
    assert_eq!(e["error"]["code"], "check_failed", "{e}");
    assert_eq!(e["error"]["failures"][0]["object"], "rail_l", "{e}");
    let hint = e["error"]["hint"].as_str().unwrap();
    assert!(
        hint.contains("First fix") && hint.contains(r#""on":"deck""#),
        "{e}"
    );
    assert_eq!(
        e["error"]["failures"][0]["fix"],
        json!({"op":"place","object":"rail_l","on":"deck"}),
        "{e}"
    );
    // The failed batch left the session as it was: the rail is still down.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            ses,
            "-e",
            r#"{"op":"check_contacts","ground":"terrain","require":{"floating":0}}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
}

/// A collapsed brief batch drops lines: each export must still write its
/// own path: a.glb from the first; the second has none (its bytes are
/// elided) and must not overwrite a.glb.
#[test]
fn brief_batch_exports_keep_their_paths() {
    let d = tmpdir("exportpaths");
    let batch = format!(r#"[{CUBE},{{"op":"export_glb","path":"a.glb"}},{{"op":"export_glb"}}]"#);
    let r = run_in(&d, &["apply", "-e", &batch, "-o", "b.glb"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    let lines = j["results"].as_array().unwrap();
    assert_eq!(lines[0]["index"], 1, "{j}");
    assert_eq!(lines[0]["glb_path"], "a.glb", "{j}");
    assert_eq!(lines[1]["index"], 2, "{j}");
    assert!(lines[1].get("glb_path").is_none(), "{j}");
    let a = std::fs::read(d.join("a.glb")).unwrap();
    assert_eq!(
        a.len() as u64,
        lines[0]["glb_bytes"].as_u64().unwrap(),
        "{j}"
    );
}

#[test]
fn ops_index_signatures_and_several_ops() {
    let d = tmpdir("opsidx");
    let all_ops = meshforge::command::ALL_OPS;
    // Plain `ops`: a grouped index of every op name, small.
    for args in [&["ops"][..], &["ops", "--text"][..]] {
        let r = run_in(&d, args, None);
        assert_eq!(r.code, 0, "{}", r.stderr);
        // 2,000 until the nine weight-editing ops (rig-weights) took it to
        // about 2,130; the fifteen scene and file ops (scene-io) to about
        // 2,360; the six of constraints and three of curves fit with a
        // shorter usage line. 2,500 for `remesh` and `skin_mesh`: the index
        // may grow by the names of new ops only; the texts in it stay as
        // short as they are.
        assert!(r.stdout.len() < 2_500, "{args:?}: {} bytes", r.stdout.len());
        for op in all_ops {
            assert!(r.stdout.contains(op), "{args:?} lacks {op}");
        }
    }
    let j = run_in(&d, &["ops"], None).json();
    let listed: usize = j["ops"]
        .as_object()
        .unwrap()
        .values()
        .map(|v| v.as_array().unwrap().len())
        .sum();
    assert_eq!(listed, all_ops.len(), "each op once: {j}");
    assert_eq!(j["aliases"]["lathe"], "revolve");
    // Several ops: signatures by default, in the order asked; aliases
    // resolve.
    let r = run_in(&d, &["ops", "pipe", "sweep"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["signatures"][0]["op"], "pipe", "{j}");
    assert_eq!(j["signatures"][1]["op"], "sweep", "{j}");
    assert!(r.stdout.len() < 2_500, "{} bytes", r.stdout.len());
    // --long: the full entries.
    let r = run_in(
        &d,
        &["ops", "transform", "lathe", "boolean", "--long"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    let names: Vec<&str> = j["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["op"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["transform", "revolve", "boolean"]);
    // One op with --long keeps the old shape (the entry itself); without,
    // it is short (summary + signature).
    let one = run_in(&d, &["ops", "extrude", "--long"], None).json();
    assert_eq!(one["op"], "extrude");
    assert!(one["description"].is_string(), "{one}");
    let one = run_in(&d, &["ops", "extrude"], None).json();
    assert_eq!(one["signatures"][0]["op"], "extrude", "{one}");
    assert!(one["signatures"][0]["summary"].is_string(), "{one}");
    // Several ops: signatures only, as before (no summaries).
    let two = run_in(&d, &["ops", "create_primitive", "transform"], None);
    let j = two.json();
    assert!(j["signatures"][0].get("summary").is_none(), "{j}");
    assert!(j["signatures"][0].get("defaults").is_none(), "{j}");
    assert!(two.stdout.len() < 1_000, "{} bytes", two.stdout.len());
    let r = run_in(
        &d,
        &["ops", "transform", "boolean", "--long", "--text"],
        None,
    );
    assert!(r.stdout.starts_with("transform\n") && r.stdout.contains("\nboolean\n"));
    let r = run_in(&d, &["ops", "transform", "boolean", "--text"], None);
    assert!(r.stdout.starts_with("transform: "), "{}", r.stdout);
    // --all takes no op names.
    assert_eq!(
        run_in(&d, &["ops", "extrude", "bevel", "--all"], None).code,
        2
    );
    // `info` reads full counts even from a session saved brief.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "brief.mfs",
            "-e",
            r#"[{"op":"set_limits","default_reply":"brief"},{"op":"create_primitive","kind":"cube","name":"a"}]"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = run_in(&d, &["info", "brief.mfs"], None).json();
    assert_eq!(j["totals"]["edges"], 12, "{j}");
    assert_eq!(j["object_details"][0]["edges"], 12, "{j}");
    // An unknown name anywhere fails with a suggestion.
    let r = run_in(&d, &["ops", "transform", "extrdue"], None);
    assert_eq!(r.code, 2);
    assert!(r.stdout.contains("extrude"), "{}", r.stdout);
    // Signatures: one line of fields per op plus an example line.
    let r = run_in(
        &d,
        &[
            "ops",
            "create_primitive",
            "transform",
            "select",
            "--sig",
            "--text",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let lines: Vec<&str> = r.stdout.lines().collect();
    assert!(
        lines[0].starts_with("create_primitive: kind: cube|grid|"),
        "{}",
        lines[0]
    );
    assert!(
        lines[0].contains("size?: number | number[3] = 1"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].starts_with("  e.g. {\"op\":\"create_primitive\""),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].contains("pivot?: centroid|bbox_center|origin"),
        "{}",
        lines[2]
    );
    assert!(
        r.stdout.contains("select holds one of: all: bool"),
        "{}",
        r.stdout
    );
    assert!(r.stdout.len() < 2_000, "{} bytes", r.stdout.len());
    let j = run_in(&d, &["ops", "boolean", "--sig"], None).json();
    assert_eq!(j["signatures"][0]["op"], "boolean");
    assert_eq!(
        j["signatures"][0]["sig"],
        "object: string, with: string, mode: union|difference|intersection"
    );
    assert_eq!(j["signatures"][0]["example"]["op"], "boolean");
    // --sig alone: every op; every example in it parses as a command.
    let j = run_in(&d, &["ops", "--sig"], None).json();
    let sigs = j["signatures"].as_array().unwrap();
    assert_eq!(sigs.len(), all_ops.len());
    for s in sigs {
        let ex = &s["example"];
        assert!(
            serde_json::from_value::<meshforge::command::Command>(ex.clone()).is_ok(),
            "{ex}"
        );
    }
    // --format json-schema takes one op at most.
    let r = run_in(&d, &["ops", "a", "b", "--format", "json-schema"], None);
    assert_eq!(r.code, 2);
}

#[test]
fn ops_short_is_the_default() {
    let d = tmpdir("ops_short");
    // One op: summary, signature, example and a pointer to --long, in a
    // few hundred bytes (the full entry is about 5.5 KB).
    let r = run_in(&d, &["ops", "revolve"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.len() < 1_000, "{} bytes", r.stdout.len());
    let j = r.json();
    let e = &j["signatures"][0];
    assert_eq!(e["op"], "revolve", "{j}");
    assert!(e["summary"].as_str().unwrap().contains("cap_top"), "{j}");
    assert!(
        e["sig"].as_str().unwrap().contains("segments?: int = 24"),
        "{j}"
    );
    assert_eq!(e["example"]["op"], "revolve", "{j}");
    assert_eq!(
        j["more"], "meshforge ops revolve --long: every field's doc, errors, reply",
        "{j}"
    );
    let long = run_in(&d, &["ops", "revolve", "--long"], None);
    assert!(
        long.stdout.len() > 4 * r.stdout.len(),
        "{}",
        long.stdout.len()
    );
    assert!(long.json()["description"].is_string());
    // Defaults that depend on another field are spelled out.
    let j = run_in(&d, &["ops", "create_primitive"], None).json();
    let defs = &j["signatures"][0]["defaults"];
    for k in ["radius", "segments", "rings"] {
        assert!(defs[k].as_str().unwrap().contains("(default "), "{k}: {j}");
    }
    assert!(
        defs.get("size").is_none(),
        "plain defaults stay in sig: {j}"
    );
    assert!(defs.get("name").is_none(), "{j}");
    let sig = j["signatures"][0]["sig"].as_str().unwrap();
    assert!(
        sig.contains("minor_radius?: number = 0.15 (torus)"),
        "{sig}"
    );
    // asset: per-kind defaults and which kind each field belongs to.
    let r = run_in(&d, &["ops", "asset"], None);
    // asset is allowed more (21 kinds: part tags per kind, which way each
    // faces, per-kind defaults).
    assert!(r.stdout.len() < 3_000, "{} bytes", r.stdout.len());
    let j = r.json();
    let e = &j["signatures"][0];
    let sig = e["sig"].as_str().unwrap();
    for f in [
        "seat_height?: number (chair)",
        "segments?: int = 32 (barrel,table,stool,lamp_post,potion_bottle,sword,shield,well)",
        "hoops?: int = 4 (barrel)",
        "windows?: int = 2 (house)",
        "shape?: rect|round|heater|cone|pine|palm (table,stool,shield,tree)",
        "panels?: int = 3 (fence)",
        "steps?: int (staircase)",
        "seed?: int = 0 (tree,rock,market_stall,well)",
    ] {
        assert!(sig.contains(f), "{f}: {sig}");
    }
    assert!(!sig.contains("center?: number[3] = [0,0,0] ("), "{sig}");
    assert!(
        e["defaults"]["size"]
            .as_str()
            .unwrap()
            .starts_with("Defaults: chair [0.45,0.9,0.5]"),
        "{j}"
    );
    assert_eq!(
        e["defaults"]["seat_height"], "Default: half the height.",
        "{j}"
    );
    assert!(
        e["defaults"]["size"]
            .as_str()
            .unwrap()
            .contains("rock [1,0.6,0.8]"),
        "{j}"
    );
    assert_eq!(
        e["defaults"]["shape"], "Defaults: table rect, stool round, shield round, tree round.",
        "{j}"
    );
    // Defaults named in prose: thread depth, sweep up, query include,
    // set_material alpha_mode.
    let j = run_in(&d, &["ops", "thread"], None).json();
    assert_eq!(
        j["signatures"][0]["defaults"]["depth"], "Default 0.6 x pitch.",
        "{j}"
    );
    for (op, field, want) in [
        ("sweep", "up", "Default [0,1,0]"),
        ("query", "include", "Default [\"counts\""),
        ("set_material", "alpha_mode", "Default: blend"),
    ] {
        let j = run_in(&d, &["ops", op], None).json();
        let note = j["signatures"][0]["defaults"][field].as_str().unwrap_or("");
        assert!(note.starts_with(want), "{op}.{field}: {j}");
    }
    // Text: the summary on the first line, then the fields.
    let r = run_in(&d, &["ops", "revolve", "--text"], None);
    let lines: Vec<&str> = r.stdout.lines().collect();
    assert!(lines[0].starts_with("revolve: Spins"), "{}", r.stdout);
    assert!(
        lines[1].starts_with("  fields: profile: number[2][]"),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains("--long"), "{}", r.stdout);
    // Every op: short, at most a quarter of its full entry, its example
    // a valid command.
    let all = run_in(&d, &["ops", "--sig"], None).json();
    for s in all["signatures"].as_array().unwrap() {
        let op = s["op"].as_str().unwrap();
        let short = run_in(&d, &["ops", op], None);
        let long = run_in(&d, &["ops", op, "--long"], None);
        assert_eq!(short.code, 0, "{op}: {}", short.stderr);
        // Every op's short page under 2,000 bytes; asset (21 kinds) under
        // 3,000.
        let cap = if op == "asset" { 3_000 } else { 2_000 };
        assert!(
            short.stdout.len() < cap,
            "{op}: {} bytes",
            short.stdout.len()
        );
        assert!(
            // Short must be clearly shorter; ops with many fields (hair_stroke) have a
            // proportionally longer short form, so this is a ratio, not a 4x rule.
            long.stdout.len() < 2_000 || short.stdout.len() * 3 < long.stdout.len() * 2,
            "{op}: short {} vs long {}",
            short.stdout.len(),
            long.stdout.len()
        );
        let ex = short.json()["signatures"][0]["example"].clone();
        assert!(
            serde_json::from_value::<meshforge::command::Command>(ex.clone()).is_ok(),
            "{op}: {ex}"
        );
    }
}

#[test]
fn brief_scene_query_is_not_repeated_in_objects() {
    let d = tmpdir("scene_dedupe");
    // Three posts and a scene query: the table says it all, so no
    // `objects` summary; the query's boxes are rounded (no f32 noise).
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"p0","size":[0.09,1.1,0.09],"center":[0.3,0.55,0]},
        {"op":"duplicate","object":"p0","name":"p1","translate":[0.6,0,0]},
        {"op":"duplicate","object":"p1","name":"p2","translate":[0.6,0,0]},
        {"op":"query","objects":"*","include":["counts","bbox","closed"]}]"#;
    let r = run_in(&d, &["apply", "--session", "s.mfs", "-"], Some(batch));
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert!(j.get("objects").is_none(), "{j}");
    let rows = j["results"][0]["query"]["scene"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(rows.len(), 3, "{j}");
    assert_eq!(
        rows[2]["bbox"],
        json!([[1.455, 0, -0.045], [1.545, 1.1, 0.045]]),
        "{j}"
    );
    assert!(
        !r.stdout.contains("99999") && !r.stdout.contains("00001"),
        "{}",
        r.stdout
    );
    // A query asking less: the summary keeps only what the row lacks.
    let r = run_in(
        &d,
        &["apply", "--session", "s.mfs", "-"],
        Some(
            r#"[{"op":"transform","object":"p2","translate":[0,0,1]},{"op":"query","objects":"*","include":["bbox"]}]"#,
        ),
    );
    let j = r.json();
    assert_eq!(
        j["objects"],
        json!([{"name":"p2","tris":12,"shells":1}]),
        "{j}"
    );
    // Changed after the query: the summary keeps the new box.
    let r = run_in(
        &d,
        &["apply", "--session", "s.mfs", "-"],
        Some(
            r#"[{"op":"query","objects":["p2"],"include":["counts","bbox"]},{"op":"transform","object":"p2","translate":[0,1,0]}]"#,
        ),
    );
    let j = r.json();
    let o = &j["objects"][0];
    assert_eq!(o["name"], "p2", "{j}");
    assert!(o.get("bbox").is_some() && o.get("tris").is_none(), "{j}");
    // --full keeps everything.
    let r = run_in(
        &d,
        &["apply", "--session", "s.mfs", "--full", "-"],
        Some(
            r#"[{"op":"transform","object":"p0","translate":[0,0,0.5]},{"op":"query","objects":"*"}]"#,
        ),
    );
    let j = r.json();
    assert!(j["results"].as_array().unwrap().len() == 2, "{j}");
}

#[test]
fn skill_md_common_ops_are_valid_commands() {
    // The inline examples and field names of SKILL.md's and AGENTS.md's
    // "Common ops" must match the API (an agent copies them verbatim).
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for file in ["SKILL.md", "AGENTS.md"] {
        let Ok(text) = std::fs::read_to_string(root.join(file)) else {
            continue; // packaged crate: the repo docs are not there
        };
        let block = &text[text.find("## Common ops").expect(file)..];
        let block = &block[..block[3..].find("\n## ").map_or(block.len(), |i| i + 3)];
        let mut n = 0;
        let mut rest = block;
        while let Some(i) = rest.find("{\"op\":") {
            let s = &rest[i..];
            let mut de = serde_json::Deserializer::from_str(s).into_iter::<Value>();
            let v = de
                .next()
                .unwrap()
                .unwrap_or_else(|e| panic!("{file}: {e}: {s}"));
            serde_json::from_value::<meshforge::command::Command>(v.clone())
                .unwrap_or_else(|e| panic!("{file}: {v}: {e}"));
            n += 1;
            rest = &s[de.byte_offset()..];
        }
        assert!(n >= 2, "{file}: {n} examples");
        // Every `field?` of a list item or table row exists in one of the
        // ops that item names.
        let mut items: Vec<String> = Vec::new();
        for line in block.lines() {
            if line.starts_with("- ") || line.starts_with("| ") {
                items.push(line.to_string());
            } else if let Some(last) = items.last_mut() {
                if line.starts_with("  ") {
                    last.push_str(line);
                }
            }
        }
        for item in &items {
            let ops: Vec<&str> = meshforge::command::ALL_OPS
                .iter()
                .copied()
                .filter(|op| item.contains(&format!("`{op}`")))
                .collect();
            if ops.is_empty() {
                continue;
            }
            for w in item.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '?')) {
                let Some(f) = w.strip_suffix('?').filter(|f| !f.is_empty()) else {
                    continue;
                };
                let known = ops.iter().any(|op| {
                    meshforge::command::schema::op_spec(op)
                        .is_some_and(|spec| spec.fields.iter().any(|x| x.name == f))
                });
                assert!(known, "{file}: none of {ops:?} has a field '{f}': {item}");
            }
        }
    }
}

#[test]
fn rename_object_round_trip_through_a_session() {
    let d = tmpdir("rename");
    let apply = |args: &[&str]| {
        let mut a = vec!["apply", "--session", "s.mfs"];
        a.extend_from_slice(args);
        run_in(&d, &a, None)
    };
    assert_eq!(apply(&["-e", CUBE]).code, 0);
    // Brief (the default): the new name and the old one.
    let r = apply(&[
        "-e",
        r#"{"op":"rename_object","object":"box","name":"crate"}"#,
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["result"]["object"], "crate", "{j}");
    assert_eq!(j["result"]["new"], json!(["crate"]), "{j}");
    assert_eq!(j["result"]["deleted"], json!(["box"]), "{j}");
    assert!(
        r.stdout.len() < 500,
        "{} bytes: {}",
        r.stdout.len(),
        r.stdout
    );
    // The session file replays it: the new name works, the old one not.
    let r = apply(&[
        "--full",
        "-e",
        r#"{"op":"query","object":"crate","include":["counts"]}"#,
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["result"]["query"]["counts"]["faces"], 6);
    let r = apply(&["-e", r#"{"op":"query","object":"box"}"#]);
    assert_eq!(r.code, 1, "{}", r.stdout);
    assert_eq!(r.json()["error"]["code"], "unknown_object");
    // A taken name: object_exists, with a rename hint.
    assert_eq!(
        apply(&[
            "-e",
            r#"{"op":"create_primitive","kind":"cube","name":"lid"}"#
        ])
        .code,
        0
    );
    let r = apply(&[
        "-e",
        r#"{"op":"rename_object","object":"crate","name":"lid"}"#,
    ]);
    let j = assert_fixable(&r, 1);
    assert_eq!(j["error"]["code"], "object_exists", "{j}");
    assert!(
        j["error"]["hint"]
            .as_str()
            .unwrap()
            .contains(r#""op":"rename_object""#),
        "{j}"
    );
    // Undo the cube and the rename: the old name is back.
    let r = apply(&["-e", r#"{"op":"undo","steps":2}"#]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = apply(&[
        "--full",
        "-e",
        r#"{"op":"query","object":"box","include":["counts"]}"#,
    ]);
    assert_eq!(r.code, 0, "{}", r.stdout);
    assert_eq!(r.json()["result"]["object"], "box");
    // `meshforge ops rename_object` documents it with its example.
    let r = run_in(&d, &["ops", "rename_object", "--json"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("rename_object"), "{}", r.stdout);
}

#[test]
fn ops_on_a_primitive_name_points_to_create_primitive() {
    let d = tmpdir("opsprim");
    for args in [
        &["ops", "torus", "--json"][..],
        &["ops", "torus", "--format", "json-schema"][..],
    ] {
        let r = run_in(&d, args, None);
        assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
        assert!(r.stderr.contains("unknown op 'torus'"), "{}", r.stderr);
        assert!(
            r.stderr
                .contains(r#"{"op":"create_primitive","kind":"torus"}"#),
            "{args:?}: {}",
            r.stderr
        );
    }
    let j = assert_fixable(&run_in(&d, &["ops", "sphere", "--json"], None), 2);
    let h = j["error"]["hint"].as_str().unwrap();
    assert!(h.contains(r#""kind":"uv_sphere""#), "{h}");
    // Through apply: the same pointer, with the command's keys kept.
    let r = run_in(
        &d,
        &[
            "apply",
            "-e",
            r#"{"op":"torus","name":"ring","radius":0.4}"#,
        ],
        None,
    );
    let j = assert_fixable(&r, 1);
    assert_eq!(j["error"]["code"], "parse", "{j}");
    let h = j["error"]["hint"].as_str().unwrap();
    assert!(
        h.contains(r#"{"op":"create_primitive","kind":"torus","name":"ring","radius":0.4}"#),
        "{h}"
    );
    // A near-miss op still suggests the nearest op.
    let j = assert_fixable(&run_in(&d, &["ops", "extrdue", "--json"], None), 2);
    assert!(
        j["error"]["hint"].as_str().unwrap().contains("extrude"),
        "{j}"
    );
}

#[test]
fn preview_beauty_style_round_trip() {
    let d = tmpdir("beauty");
    // An inward extrusion: the debug style hatches its walls, beauty draws
    // them in their material colour; both count them, with the same fields.
    let bad = r#"[{"op":"create_primitive","kind":"cube","name":"kart"},{"op":"set_material","object":"kart","name":"paint","color":[0.8,0.05,0.05]},{"op":"select","object":"kart","select":{"faces_facing":[0,1,0]}},{"op":"extrude","object":"kart","distance":-0.4}]"#;
    let r = run_in(&d, &["apply", "-e", bad, "--session", "bad.mfs"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let args = |out: &'static str, style: &'static str| {
        vec![
            "preview", "bad.mfs", "-o", out, "--size", "128", "--style", style, "--json",
        ]
    };
    let dbg = run_in(&d, &args("d.png", "debug"), None);
    let bea = run_in(&d, &args("b.png", "beauty"), None);
    assert_eq!(
        (dbg.code, bea.code),
        (0, 0),
        "{} {}",
        dbg.stderr,
        bea.stderr
    );
    let (jd, jb) = (dbg.json(), bea.json());
    assert_eq!(jd["style"], "debug");
    assert_eq!(jb["style"], "beauty");
    assert_eq!(jd["depth_cue"], true);
    assert_eq!(jb["depth_cue"], false);
    let keys = |j: &Value| {
        let mut k: Vec<String> = j.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert_eq!(keys(&jd), keys(&jb), "same reply fields");
    assert!(jb["back_faces_visible"].as_u64().unwrap() > 0, "{jb}");
    let hatch = |file: &str| {
        let (w, h, rgb) = decode_png(&std::fs::read(d.join(file)).unwrap());
        assert_eq!((w, h), (256, 256));
        rgb.chunks_exact(3)
            .filter(|p| p[0] == 255 && p[1] == 0 && p[2] == 255)
            .count()
    };
    assert!(hatch("d.png") > 100);
    assert_eq!(hatch("b.png"), 0);
    // Deterministic.
    let again = run_in(&d, &args("b2.png", "beauty"), None);
    assert_eq!(again.code, 0);
    assert_eq!(
        std::fs::read(d.join("b.png")).unwrap(),
        std::fs::read(d.join("b2.png")).unwrap()
    );
    // `apply --preview --style beauty`: the same style, the same fields.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "bad.mfs",
            "-e",
            r#"{"op":"query","object":"kart"}"#,
            "--preview",
            "ap.png",
            "--style",
            "beauty",
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let pv = &r.json()["preview"];
    assert_eq!(pv["style"], "beauty", "{pv}");
    assert_eq!(pv["depth_cue"], false, "{pv}");
    assert!(pv["back_faces_visible"].as_u64().unwrap() > 0, "{pv}");
    let (_, _, rgb) = decode_png(&std::fs::read(d.join("ap.png")).unwrap());
    assert!(
        !rgb.chunks_exact(3).any(|p| p == [255, 0, 255]),
        "hatch in beauty"
    );
    // --style needs --preview.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "bad.mfs",
            "-e",
            "[]",
            "--style",
            "beauty",
        ],
        None,
    );
    assert_eq!(r.code, 2, "{} {}", r.stdout, r.stderr);
    // A typo is a usage error with a suggestion.
    let r = run_in(
        &d,
        &["preview", "bad.mfs", "-o", "x.png", "--style", "beuty"],
        None,
    );
    assert_eq!(r.code, 2, "{} {}", r.stdout, r.stderr);
    assert!(r.stderr.contains("beauty"), "{}", r.stderr);
}

/// Pixels of `rgb` for which `f(r, g, b)` holds.
fn count_px(rgb: &[u8], f: impl Fn(u8, u8, u8) -> bool) -> usize {
    rgb.chunks_exact(3).filter(|p| f(p[0], p[1], p[2])).count()
}

/// `pose` through a session file, and preview's --pose, --skeleton and
/// --weights: a cylinder rigged as a two-bone leg (synthetic).
#[test]
fn pose_and_rig_previews_round_trip() {
    let d = tmpdir("pose");
    let batch = r#"[
      {"op":"create_primitive","kind":"cylinder","name":"leg","radius":0.2,"height":2,"segments":12,"center":[0,1,0]},
      {"op":"loop_cut","object":"leg","select":{"edges":"vertical"},"cuts":7},
      {"op":"auto_weights","objects":["leg"],"skeleton":"rig","joints":[
        {"name":"hip","head":[0,0,0]},
        {"name":"knee","parent":"hip","head":[0,1,0],"tail":[0,2,0]}]},
      {"op":"pose","object":"leg","rotations":{"knee":[60,0,0]}}
    ]"#;
    let r = run_in(&d, &["apply", "--session", "s.mfs", "-e", batch], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    let pose = j["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["op"] == "pose")
        .unwrap_or_else(|| panic!("{j}"));
    assert_eq!(
        pose["pose"]["rotations"]["knee"][0].as_f64(),
        Some(60.0),
        "{j}"
    );
    // The session replays the pose: query shows the posed box.
    let r = run_in(
        &d,
        &[
            "apply",
            "--full",
            "--session",
            "s.mfs",
            "-e",
            r#"{"op":"query","object":"leg","include":["bbox"]}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let q = &r.json()["result"]["query"];
    assert!(q["pose"]["bbox"]["max"][2].as_f64().unwrap() > 0.8, "{q}");
    assert!(q["bbox"]["max"][2].as_f64().unwrap() < 0.3, "bind box: {q}");
    assert!(
        (q["pose"]["bind_bbox"]["max"][1].as_f64().unwrap() - 2.0).abs() < 1e-4,
        "{q}"
    );

    let png = |args: &[&str], out: &str| -> (Value, Vec<u8>) {
        let mut a = vec!["preview", "s.mfs", "-o", out, "--size", "128", "--json"];
        a.extend_from_slice(args);
        let r = run_in(&d, &a, None);
        assert_eq!(r.code, 0, "{}", r.stderr);
        (r.json(), std::fs::read(d.join(out)).unwrap())
    };
    let (j, posed) = png(&[], "posed.png");
    assert_eq!(j["posed"], json!(["leg"]), "{j}");
    // --pose overrides the stored pose for this preview only.
    let (j, straight) = png(&["--pose", r#"{"knee":[0,0,0]}"#], "straight.png");
    assert_eq!(j["posed"], json!(["leg"]));
    assert_ne!(fnv(&posed), fnv(&straight));
    let (_, again) = png(&[], "again.png");
    assert_eq!(posed, again, "the session was not changed");
    let (_, _, plain) = decode_png(&posed);
    let joint = |r: u8, g: u8, b: u8| (r, g, b) == (255, 236, 120);
    let bone = |r: u8, g: u8, b: u8| (r, g, b) == (70, 215, 255);
    assert_eq!(count_px(&plain, joint), 0);
    // In both styles: --skeleton draws joint dots and bone lines over the
    // mesh; --weights colours the shin red (the knee owns it), the thigh blue.
    for style in ["debug", "beauty"] {
        let out = format!("skel-{style}.png");
        let (j, sk) = png(&["--skeleton", "--style", style], &out);
        assert_eq!(j["skeleton"], true);
        assert_eq!(j["style"], style);
        let (_, _, rgb) = decode_png(&sk);
        assert!(count_px(&rgb, joint) > 20, "{style}: no joint dots");
        assert!(count_px(&rgb, bone) > 20, "{style}: no bone lines");
        let out = format!("w-{style}.png");
        let (j, w) = png(
            &["--weights", "knee", "--views", "side", "--style", style],
            &out,
        );
        assert_eq!(j["weights"], "knee");
        let (_, _, rgb) = decode_png(&w);
        // In u16: 2 * a channel over 127 overflows u8 (debug builds panic;
        // release wrapped, so near-white pixels counted as red or blue).
        let red = count_px(&rgb, |r, g, b| {
            r > 110 && u16::from(r) > 2 * u16::from(g.max(b))
        });
        let blue = count_px(&rgb, |r, _, b| b > 110 && u16::from(b) > 2 * u16::from(r));
        assert!(red > 100 && blue > 100, "{style}: red {red} blue {blue}");
    }
    // Errors say what the joints are.
    let r = run_in(
        &d,
        &["preview", "s.mfs", "-o", "x.png", "--weights", "kne"],
        None,
    );
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("hip, knee, knee_end"), "{}", r.stderr);
    let r = run_in(
        &d,
        &[
            "preview",
            "s.mfs",
            "-o",
            "x.png",
            "--pose",
            r#"{"kne":[1,0,0]}"#,
        ],
        None,
    );
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("did you mean 'knee'"), "{}", r.stderr);
    // The clip exports through the CLI.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "s.mfs",
            "-e",
            r#"{"op":"export_glb","pose_clip":true,"path":"posed.glb"}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let glb = std::fs::read(d.join("posed.glb")).unwrap();
    let jl = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&glb[20..20 + jl]).unwrap();
    assert_eq!(doc["animations"][0]["name"], "pose", "{doc}");
    let scene = gltf::import(&glb).unwrap();
    assert_eq!(scene.skeletons[0].len(), 3);
}

#[test]
fn preview_falls_back_to_auto_on_broken_file_normals() {
    // An OBJ cube whose normals are all zero: "keep" would shade it black,
    // so the default recomputes them (auto) and explicit --shading keep
    // draws the same as auto.
    let d = tmpdir("preview-broken-normals");
    let mut obj = String::new();
    for i in 0..8 {
        let (x, y, z) = (i & 1, (i >> 1) & 1, (i >> 2) & 1);
        obj.push_str(&format!("v {x} {y} {z}\n"));
    }
    obj.push_str("vn 0 0 0\n");
    for f in [
        [1, 3, 4, 2],
        [5, 6, 8, 7],
        [1, 2, 6, 5],
        [3, 7, 8, 4],
        [1, 5, 7, 3],
        [2, 4, 8, 6],
    ] {
        obj.push_str(&format!(
            "f {}//1 {}//1 {}//1 {}//1\n",
            f[0], f[1], f[2], f[3]
        ));
    }
    std::fs::write(d.join("zero.obj"), obj).unwrap();
    let shot = |out: &str, extra: &[&str]| {
        let mut a = vec![
            "preview", "zero.obj", "-o", out, "--size", "64", "--views", "iso", "--json",
        ];
        a.extend_from_slice(extra);
        let r = run_in(&d, &a, None);
        assert_eq!(r.code, 0, "{}", r.stderr);
        (r.json(), std::fs::read(d.join(out)).unwrap())
    };
    let (j, def) = shot("def.png", &[]);
    assert_eq!(j["shading"], "object", "broken normals are not kept: {j}");
    let (_, keep) = shot("keep.png", &["--shading", "keep"]);
    let (_, auto) = shot("auto.png", &["--shading", "auto"]);
    assert_eq!(fnv(&keep), fnv(&auto), "keep falls back to auto");
    assert_eq!(fnv(&def), fnv(&auto));
}

#[test]
fn preview_uses_the_files_normals() {
    // A sphere exported with flat normals previews faceted by default (the
    // file's normals), like --shading flat, and unlike a recomputed auto.
    let d = tmpdir("preview-file-normals");
    let batch = r#"[{"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":16,"rings":8},{"op":"export_glb","path":"flat.glb","normals":"flat"}]"#;
    let r = run_in(&d, &["apply", "-e", batch], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let shot = |out: &str, extra: &[&str]| {
        let mut a = vec![
            "preview", "flat.glb", "-o", out, "--size", "96", "--views", "iso", "--json",
        ];
        a.extend_from_slice(extra);
        let r = run_in(&d, &a, None);
        assert_eq!(r.code, 0, "{}", r.stderr);
        (r.json(), decode_png(&std::fs::read(d.join(out)).unwrap()).2)
    };
    let (j, file) = shot("file.png", &[]);
    assert_eq!(j["shading"], "keep", "{j}");
    let (_, flat) = shot("flat.png", &["--shading", "flat"]);
    let (j2, auto) = shot("auto.png", &["--shading", "auto"]);
    assert_eq!(j2["shading"], "auto");
    let diff = |a: &[u8], b: &[u8]| -> f64 {
        a.iter()
            .zip(b)
            .map(|(x, y)| (*x as i32 - *y as i32).unsigned_abs() as f64)
            .sum::<f64>()
            / a.len() as f64
    };
    assert!(
        diff(&file, &flat) < 0.5,
        "file normals look flat: {}",
        diff(&file, &flat)
    );
    assert!(
        diff(&file, &auto) > 1.0,
        "auto recomputes smooth normals: {}",
        diff(&file, &auto)
    );
}

#[test]
fn validate_finds_surfaces_touching_themselves() {
    // The treasure chest lid of goal 5: a half cylinder unioned with a rim
    // box whose top only touches its flat side. The union leaves two
    // vertices of the one closed surface a float step apart (a pinch that
    // welding tools count as non-manifold edges).
    let d = tmpdir("touching-vertices");
    let batch = r#"[
      {"op":"create_primitive","kind":"cylinder","name":"lid","radius":0.25,"height":0.8,"segments":20},
      {"op":"transform","object":"lid","target":"object","scale":[0.64,1,1],"rotate_deg":[0,0,90],"pivot":"origin"},
      {"op":"transform","object":"lid","target":"object","translate":[0,0.4,0]},
      {"op":"create_primitive","kind":"cube","name":"cut","size":[1,0.3,0.7],"center":[0,0.25,0]},
      {"op":"boolean","object":"lid","with":"cut","mode":"difference"},
      {"op":"create_primitive","kind":"cube","name":"lidrim","size":[0.8,0.04,0.5],"center":[0,0.38,0]},
      {"op":"boolean","object":"lid","with":"lidrim","mode":"union"},
      {"op":"delete_object","object":"lidrim"},
      {"op":"delete_object","object":"cut"}
    ]"#;
    let r = run_in(&d, &["apply", "-e", batch, "-o", "lid.glb"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&d, &["validate", "lid.glb", "--json"], None);
    let j = r.json();
    let p = j["problems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["kind"] == "touching_vertices")
        .unwrap_or_else(|| panic!("{j}"));
    assert_eq!(r.code, 0, "a warning: the file stays valid {j}");
    assert_eq!(j["valid"], true, "{j}");
    assert_eq!(p["severity"], "warning");
    assert!(p["fix"].as_str().unwrap().contains("overlapping"), "{p}");
    // Kitbashed parts that touch (separate shells) stay valid.
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"a"},{"op":"create_primitive","kind":"cube","name":"b","center":[1,1,1]},{"op":"join","objects":["a","b"]}]"#;
    let r = run_in(&d, &["apply", "-e", batch, "-o", "corner.glb"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&d, &["validate", "corner.glb", "--json"], None);
    assert_eq!(r.code, 0, "{}", r.stdout);
    assert!(!r.stdout.contains("touching_vertices"), "{}", r.stdout);
}

#[test]
fn uv_unwrap_quality_round_trip() {
    let d = tmpdir("uv-quality");
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "q.mfs",
            "-e",
            r#"{"op":"create_primitive","kind":"cube","name":"box"}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let mut charts = Vec::new();
    for q in ["standard", "high"] {
        let cmd = format!(r#"{{"op":"uv_unwrap","object":"box","quality":"{q}"}}"#);
        let r = run_in(
            &d,
            &["apply", "--session", "q.mfs", "--full", "-e", &cmd],
            None,
        );
        assert_eq!(r.code, 0, "{}", r.stderr);
        let uv = r.json()["result"]["uv"].clone();
        assert_eq!(uv["flipped"], 0, "{uv}");
        charts.push(uv["charts"].as_u64().unwrap());
    }
    // Standard cuts the cube's sharp edges into six squares; high keeps folds.
    assert_eq!(charts[0], 6, "{charts:?}");
    assert!(charts[1] < 6, "{charts:?}");
    // The session log pins the quality a uv_unwrap ran with, so the saved
    // session replays the same after a future default change.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "q.mfs",
            "-e",
            r#"{"op":"uv_unwrap","object":"box","layer":"uv1"}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(d.join("q.mfs")).unwrap()).unwrap();
    let logged: Vec<&Value> = saved["log"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["op"] == "uv_unwrap")
        .collect();
    assert_eq!(logged.len(), 3, "{saved}");
    assert_eq!(logged[0]["quality"], "standard");
    assert_eq!(logged[1]["quality"], "high");
    assert_eq!(
        logged[2]["quality"], "standard",
        "default pinned: {}",
        logged[2]
    );
    // Replaying the session reproduces the layers.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "q.mfs",
            "--full",
            "-e",
            r#"{"op":"query","object":"box","include":["counts"]}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    // A quality the schema does not know is an error with the choices.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "q.mfs",
            "-e",
            r#"{"op":"uv_unwrap","object":"box","quality":"best"}"#,
        ],
        None,
    );
    assert_eq!(r.code, 1, "{}", r.stdout);
}

#[test]
fn old_session_without_uv_quality_replays_as_high() {
    let d = tmpdir("uv-legacy");
    // A session as meshforge 0.4.0 wrote it: uv_unwrap without `quality`.
    let old = json!({
        "format": "meshforge-session", "version": 1, "meshforge": "0.4.0",
        "max_faces": null, "max_total_faces": null,
        "log": [
            {"op": "create_primitive", "kind": "cube", "name": "box"},
            {"op": "uv_unwrap", "object": "box"}
        ]
    });
    std::fs::write(d.join("old.mfs"), old.to_string()).unwrap();
    // The same commands with quality high in a fresh session.
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "new.mfs",
            "-e",
            r#"[{"op":"create_primitive","kind":"cube","name":"box"},{"op":"uv_unwrap","object":"box","quality":"high"}]"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    // Replaying both gives the same layout: export each session.
    for f in ["old", "new"] {
        let r = run_in(
            &d,
            &[
                "apply",
                "--session",
                &format!("{f}.mfs"),
                "-o",
                &format!("{f}.glb"),
                "-e",
                r#"{"op":"query","object":"box","include":["counts"]}"#,
            ],
            None,
        );
        assert_eq!(r.code, 0, "{}", r.stderr);
    }
    let read = |f: &str| std::fs::read(d.join(f)).unwrap();
    assert_eq!(
        read("old.glb"),
        read("new.glb"),
        "old session must replay as quality high"
    );
    // Replay leaves the old file's command with the quality written in once
    // it is saved again (a logged command makes it save).
    let r = run_in(
        &d,
        &[
            "apply",
            "--session",
            "old.mfs",
            "-e",
            r#"{"op":"create_primitive","kind":"cube","name":"box2"}"#,
        ],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string(d.join("old.mfs")).unwrap()).unwrap();
    assert_eq!(v["log"][1]["quality"], "high", "{v}");
}

#[test]
fn asset_round_trip() {
    let d = tmpdir("asset");
    let cmds = r#"[{"op":"asset","kind":"chair"},{"op":"asset","kind":"house","size":[6,5.5,5],"center":[4,0,0]}]"#;
    std::fs::write(d.join("cmds.json"), cmds).unwrap();
    let r = run_in(
        &d,
        &["apply", "cmds.json", "-o", "props.glb", "--full"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(
        j["results"][0]["new_tags"],
        serde_json::json!(["seat", "legs", "backrest"]),
        "{j}"
    );
    assert_eq!(j["results"][1]["object"], "house", "{j}");
    assert!(d.join("props.glb").exists());
    // The file reads back: the closed parts, materials kept.
    let r = run_in(
        &d,
        &["apply", "-", "--in", "props.glb"],
        Some(r#"{"op":"query","objects":"*"}"#),
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    // A field of another kind fails with a fix hint.
    let r = run_in(
        &d,
        &["apply", "-"],
        Some(r#"{"op":"asset","kind":"table","hoops":2}"#),
    );
    let j = assert_fixable(&r, 1);
    assert_eq!(j["error"]["field"], "hoops", "{j}");
    let r = run_in(&d, &["ops", "asset"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("windows"), "{}", r.stdout);
}

#[test]
fn brief_replies_leave_out_closed_loops_and_empty_results() {
    let d = tmpdir("lean");
    let r = run_in(
        &d,
        &["apply", "-"],
        Some(
            r#"[{"op":"create_primitive","kind":"cube","name":"a"},{"op":"create_primitive","kind":"grid","name":"g"}]"#,
        ),
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert!(j.get("results").is_none(), "{j}");
    assert_eq!(j["applied"], 2, "{j}");
    let objs = j["objects"].as_array().unwrap();
    let a = objs.iter().find(|o| o["name"] == "a").unwrap();
    let g = objs.iter().find(|o| o["name"] == "g").unwrap();
    assert!(a.get("boundary_loops").is_none(), "closed: left out: {j}");
    assert_eq!(g["boundary_loops"], 1, "open: listed: {j}");
    // --full keeps every field.
    let r = run_in(
        &d,
        &["apply", "-", "--full"],
        Some(r#"[{"op":"create_primitive","kind":"cube","name":"b"}]"#),
    );
    let j = r.json();
    assert!(j.get("results").is_some(), "{j}");
}

/// `--out .stl/.obj/.glb` and `--preview` leave hidden objects
/// (`set_visibility`) out, like the API's exports; with every object hidden
/// the error says so.
#[test]
fn apply_out_skips_hidden_objects() {
    let d = tmpdir("hidden-out");
    let two = r#"[{"op":"create_primitive","kind":"cube","name":"a"},{"op":"create_primitive","kind":"uv_sphere","name":"b","center":[3,0,0]},{"op":"set_visibility","object":"b","hidden":true}"#;
    // STL: streamed bytes equal the API's export_stl.
    let batch = format!(r#"{two},{{"op":"export_stl","path":"api.stl"}}]"#);
    let r = run_in(&d, &["apply", "-e", &batch, "-o", "x.stl"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!(j["triangles"], 12, "{j}");
    assert_eq!(j["out_bytes"], 84 + 50 * 12, "{j}");
    let (x, api) = (
        std::fs::read(d.join("x.stl")).unwrap(),
        std::fs::read(d.join("api.stl")).unwrap(),
    );
    assert_eq!(x, api);
    // OBJ: only the visible cube.
    let batch = format!("{two}]");
    let r = run_in(&d, &["apply", "-e", &batch, "-o", "x.obj"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let j = r.json();
    assert_eq!((j["triangles"].as_u64(), j["vertices"].as_u64()), (Some(12), Some(8)), "{j}");
    let obj = std::fs::read_to_string(d.join("x.obj")).unwrap();
    let objects: Vec<&str> = obj.lines().filter(|l| l.starts_with("o ")).collect();
    assert_eq!(objects, ["o a"], "{obj}");
    assert_eq!(obj.lines().filter(|l| l.starts_with("v ")).count(), 8);
    assert!(!r.stderr.contains("holds 2 objects"), "{}", r.stderr);
    // GLB: the cube's stats.
    let r = run_in(&d, &["apply", "-e", &batch, "-o", "x.glb"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["triangles"], 12);
    // Preview: the same picture as without the hidden sphere.
    let r = run_in(&d, &["apply", "-e", &batch, "--preview", "h.png"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&d, &["apply", "-e", CUBE.replace("box", "a").as_str(), "--preview", "v.png"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        std::fs::read(d.join("h.png")).unwrap(),
        std::fs::read(d.join("v.png")).unwrap()
    );
    // Every object hidden: each output refuses, and the hint says why.
    let all = format!(r#"{two},{{"op":"set_visibility","object":"a","hidden":true}}]"#);
    for out in ["y.stl", "y.obj", "y.glb"] {
        let r = run_in(&d, &["apply", "-e", &all, "-o", out], None);
        assert_ne!(r.code, 0, "{out}: {}", r.stdout);
        let text = format!("{}{}", r.stdout, r.stderr);
        assert!(text.contains("every object is hidden"), "{out}: {text}");
        assert!(!d.join(out).exists(), "{out}");
    }
}

/// `apply` writes the file it is asked for and nothing beside it, and the
/// clips of a file with one animal are `idle` and `walk`; the far version is
/// one more export.
#[test]
fn apply_writes_an_animal_and_nothing_beside_it() {
    let d = tmpdir("animal");
    std::fs::write(d.join("keep_far.glb"), "mine").unwrap();
    let batch = r#"[{"op":"animal","name":"rex"},{"op":"animal","name":"bo"},
        {"op":"export_glb","objects":["rex"],"path":"rex.glb"},
        {"op":"export_glb","objects":["bo"],"path":"keep.glb"},
        {"op":"export_glb","objects":["bo_far"],"include_hidden":true,"path":"bo_lod.glb"}]"#;
    std::fs::write(d.join("dogs.json"), batch).unwrap();
    let r = run_in(&d, &["apply", "dogs.json", "-o", "both.glb"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(!r.stdout.contains("also_wrote"), "{}", r.stdout);
    let mut files: Vec<String> = std::fs::read_dir(&d)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["bo_lod.glb", "both.glb", "dogs.json", "keep.glb", "keep_far.glb", "rex.glb"]);
    assert_eq!(std::fs::read(d.join("keep_far.glb")).unwrap(), b"mine");
    let clips = |f: &str| -> Vec<String> {
        let b = std::fs::read(d.join(f)).unwrap();
        let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
        let g: serde_json::Value = serde_json::from_slice(&b[20..20 + n]).unwrap();
        let list = g["animations"].as_array().unwrap().iter();
        list.map(|a| a["name"].as_str().unwrap().to_string()).collect()
    };
    for f in ["rex.glb", "keep.glb", "bo_lod.glb"] {
        assert_eq!(clips(f), ["idle", "walk"], "{f}");
    }
    assert_eq!(clips("both.glb"), ["idle", "walk", "idle.1", "walk.1"]);
}

/// `info` says which version of the `animal` fields an animal in a session
/// file is made from; other objects and a glb have none.
#[test]
fn info_says_an_animals_version() {
    let d = tmpdir("animal info");
    let batch = r#"[{"op":"animal","name":"rex","version":1},{"op":"create_primitive","kind":"cube","name":"box"},{"op":"export_glb","path":"both.glb"}]"#;
    let r = run_in(&d, &["apply", "--session", "s.mfs", "-e", batch], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let made = |f: &str, name: &str| {
        let r = run_in(&d, &["info", f], None);
        assert_eq!(r.code, 0, "{}", r.stderr);
        let j = r.json();
        let mut all = j["object_details"].as_array().unwrap().iter();
        let o = all.find(|o| o["name"] == name).unwrap();
        assert!(o.as_object().unwrap().contains_key("animal"), "{o}");
        o["animal"].clone()
    };
    assert_eq!(made("s.mfs", "rex"), serde_json::json!({"species": "dog", "spec_version": 1}));
    assert!(made("s.mfs", "box").is_null() && made("both.glb", "rex").is_null());
    let r = run_in(&d, &["info", "s.mfs", "--text"], None);
    assert!(r.stdout.contains("animal: dog, version 1"), "{}", r.stdout);
}

/// The library an OBJ names is the file written beside it, and writing
/// over one is reported.
#[test]
fn obj_library_beside_a_path_with_a_space() {
    let d = tmpdir("obj space");
    let cmds = format!(
        r#"[{CUBE},{{"op":"set_material","object":"box","name":"red","color":[1,0,0,1]}},{{"op":"export_obj","path":"my chair.obj"}}]"#
    );
    let r = run_in(&d, &["run", "-e", &cmds, "--full"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let text = std::fs::read_to_string(d.join("my chair.obj")).unwrap();
    let lib = text.lines().find_map(|l| l.strip_prefix("mtllib ")).unwrap().to_string();
    assert!(d.join(&lib).exists(), "{lib} not written: {}", r.stdout);
    assert_eq!(r.json()["results"][2]["mtl_path"], lib);
    assert!(!r.stderr.contains("replaced"), "{}", r.stderr);
    let r = run_in(&d, &["run", "-e", &cmds, "--full"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stderr.contains(&format!("replaced {lib}")), "{}", r.stderr);
    let said = r.json()["results"][2]["warnings"].to_string();
    assert!(said.contains(&format!("replaced {lib}")), "{}", r.stdout);
}

/// A file with one mesh under an empty still has one object to edit.
#[test]
fn the_only_mesh_is_the_default_object() {
    let d = tmpdir("only-mesh");
    let cmds = format!(
        r#"[{CUBE},{{"op":"add_empty","name":"root"}},{{"op":"parent","objects":"box","to":"root"}}]"#
    );
    let r = run_in(&d, &["run", "-e", &cmds, "-o", "a.glb"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&d, &["run", "-e", r#"{"op":"subdivide"}"#, "--in", "a.glb"], None);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    assert_eq!(r.json()["result"]["object"], "a");
}

/// Outputs and pictures of instance sets are refused over the budget, not
/// built.
#[test]
fn instance_sets_over_the_budget_are_refused() {
    let d = tmpdir("instance-budget");
    let cmds = format!(
        r#"[{{"op":"set_limits","max_faces":1000,"max_total_faces":2000}},{CUBE},{{"op":"create_primitive","kind":"cube","name":"floor","size":[20,1,20]}},{{"op":"scatter","objects":"box","on":"floor","name":"many","count":2000,"seed":1}}]"#
    );
    let r = run_in(&d, &["run", "-e", &cmds, "--session", "s.mfs"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    for out in ["a.stl", "a.obj", "a.ply"] {
        let r = run_in(&d, &["run", "-e", r#"{"op":"query"}"#, "--session", "s.mfs", "-o", out], None);
        assert_ne!(r.code, 0, "{out}: {}", r.stdout);
        assert_eq!(r.json()["error"]["code"], "budget_exceeded", "{out}: {}", r.stdout);
        assert!(!d.join(out).exists());
    }
    let r = run_in(&d, &["preview", "s.mfs", "-o", "p.png", "--json"], None);
    assert_ne!(r.code, 0, "{}", r.stdout);
    assert_eq!(r.json()["error"]["code"], "budget_exceeded", "{}", r.stdout);
}

/// An edit that takes the modifiers on its mesh over the limit ends like any
/// other refusal of the budget, and the limit can be raised.
#[test]
fn an_edit_over_the_budget_with_its_modifiers_is_refused() {
    let d = tmpdir("base-budget");
    let cmds = format!(
        r#"[{CUBE},{{"op":"set_modifiers","object":"box","modifiers":[{{"type":"array","count":20,"offset":[2,0,0]}}]}},{{"op":"subdivide","object":"box","levels":3}}]"#
    );
    let args = ["run", "-e", &cmds, "-o", "a.glb", "--max-faces", "5000"];
    let j = assert_fixable(&run_in(&d, &args, None), 1);
    assert_eq!(j["error"]["code"], "budget_exceeded", "{j}");
    assert_eq!(j["error"]["estimated_faces"], 6 * 64 * 20);
    assert!(!d.join("a.glb").exists());
    let r = run_in(&d, &[&args[..6], &["8000"]].concat(), None);
    assert_eq!(r.code, 0, "{}", r.stderr);
}

/// 0.6.0 let a mesh on an animated skeleton be stretched and mirrored, so a
/// session saved by it holds such commands, and must open.
#[test]
fn a_0_6_0_session_that_stretched_an_animated_rig_opens() {
    let d = tmpdir("old-stretch");
    let rig = r#"[{"op":"create_primitive","kind":"cube","name":"leg","size":[0.4,2,0.4],"center":[0,1,0]},
        {"op":"subdivide","object":"leg","levels":2},
        {"op":"auto_weights","objects":["leg"],"skeleton":"rig","joints":[
            {"name":"hip","head":[0,0,0]},{"name":"knee","parent":"hip","head":[0,1,0],"tail":[0,2,0]}]},
        {"op":"keyframe","action":"kick","skeleton":"rig","time":0,"joints":{"knee":{"euler":[0,0,0]}}},
        {"op":"keyframe","action":"kick","skeleton":"rig","time":1,"joints":{"knee":{"euler":[70,0,0]}}}]"#;
    let r = run_in(&d, &["apply", "-e", rig, "-o", "leg.glb"], None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let stretch = r#"[{"op":"transform","object":"leg","target":"object","scale":[1,2,1]},
        {"op":"transform","object":"leg","target":"object","scale":[-1,1,1]}]"#;
    let r = run_in(&d, &["apply", "--session", "s.mfs", "--in", "leg.glb", "-e", stretch], None);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    // The file as 0.6.0 wrote it.
    let p = d.join("s.mfs");
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    v["meshforge"] = serde_json::json!("0.6.0");
    v["version"] = serde_json::json!(1);
    for later in ["log_060", "log_070"] {
        assert!(v.as_object_mut().unwrap().remove(later).is_some());
    }
    let log = v["log"].to_string();
    assert!(log.contains("import_gltf") && log.matches("\"transform\"").count() == 2, "{}", log.len());
    std::fs::write(&p, v.to_string()).unwrap();
    let query = r#"{"op":"sample_action","action":"kick","time":1}"#;
    let r = run_in(&d, &["apply", "--session", "s.mfs", "-e", query], None);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
}

/// `--in` of a file with one node (which has keys) and a second mesh that no
/// node has: two objects, called after the file.
#[test]
fn a_loaded_file_with_a_mesh_without_a_node() {
    let d = tmpdir("spare");
    let mut bin: Vec<u8> = Vec::new();
    for x in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 5.0, 0.0] {
        bin.extend(x.to_le_bytes());
    }
    let mesh = |n: &str| serde_json::json!({"name":n,"primitives":[{"attributes":{"POSITION":0}}]});
    let doc = serde_json::json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"name":"a","mesh":0,"translation":[1,0,0]}],
        "meshes":[mesh("m"),mesh("spare")],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},
            {"bufferView":1,"componentType":5126,"count":2,"type":"SCALAR"},
            {"bufferView":2,"componentType":5126,"count":2,"type":"VEC3"}],
        "bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":36},
            {"buffer":0,"byteOffset":36,"byteLength":8},
            {"buffer":0,"byteOffset":44,"byteLength":24}],
        "animations":[{"name":"go","samplers":[{"input":1,"output":2}],
            "channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}]}],
        "buffers":[{"byteLength":bin.len(),"uri":"data.bin"}]});
    std::fs::write(d.join("data.bin"), &bin).unwrap();
    std::fs::write(d.join("hero.gltf"), doc.to_string()).unwrap();
    let query = r#"[{"op":"query"},{"op":"query","include":["objects"]}]"#;
    for file in ["hero.gltf", "hero=hero.gltf"] {
        let r = run_in(&d, &["apply", "--in", file, "-e", query, "--full"], None);
        assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
        let j = r.json();
        let names: Vec<&str> = j["results"][0]["query"]["scene"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["hero/a", "hero/spare"], "{file}");
    }
}

/// Curves are left out of every output, which says so, and take no part in
/// what "the only object" means.
#[test]
fn curves_round_trip() {
    let d = tmpdir("curves");
    let curve = r#"{"op":"curve_create","name":"path","splines":[{"points":[[0,0,0],[1,1,0],[2,0,0]]}]}"#;
    let run = |args: &[&str]| run_in(&d, args, None);
    let r = run(&["apply", "--session", "s.mfs", "-e", &format!("[{curve},{CUBE}]")]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    // The cube is the default object, in the session as in the files.
    let bend = r#"[{"op":"subdivide","levels":2},{"op":"add_modifier","modifier":{"type":"curve_deform","curve":"path"}}]"#;
    let r = run(&["apply", "--session", "s.mfs", "-e", bend]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    for (out, tris) in [("a.glb", 192), ("a.stl", 192), ("a.obj", 192), ("a.ply", 192), ("a.3mf", 192)] {
        let r = run(&["apply", "--session", "s.mfs", "-e", r#"{"op":"query"}"#, "-o", out]);
        assert_eq!(r.code, 0, "{out}: {}\n{}", r.stdout, r.stderr);
        assert_eq!(r.json()["triangles"], tris, "{out}: {}", r.stdout);
        assert!(!r.stderr.contains("holds 2 objects"), "{out}: {}", r.stderr);
    }
    let r = run(&["preview", "s.mfs", "-o", "p.png"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    // The saved session still has the curve, and an edit reaches the cube.
    let far = r#"[{"op":"curve_edit","object":"path","translate":[0,0,9]},{"op":"query","object":"box","include":["bbox"]}]"#;
    let r = run(&["apply", "--session", "s.mfs", "-e", far, "--full"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let low = r.json()["results"][1]["query"]["bbox"]["min"][2].as_f64().unwrap();
    assert!(low > 8.0, "{}", r.stdout);

    // Only a curve: nothing to write, and what to do about it.
    for out in ["b.glb", "b.stl", "b.obj", "b.ply", "b.3mf"] {
        let r = run(&["apply", "-e", curve, "-o", out]);
        let j = assert_fixable(&r, r.code);
        assert_ne!(r.code, 0);
        assert!(j["error"].to_string().contains("curve_to_mesh"), "{out}: {j}");
        assert!(!d.join(out).exists(), "{out}");
    }
    let r = run(&["apply", "-e", curve, "--preview", "q.png"]);
    assert!(assert_fixable(&r, r.code).to_string().contains("curve_to_mesh"), "{}", r.stdout);
    let r = run(&["make", &format!(r#"{{"commands":[{curve}]}}"#), "-o", "m"]);
    let j = assert_fixable(&r, r.code);
    assert!(j["error"].to_string().contains("curve_to_mesh"), "{j}");
    let tube = format!(r#"{{"commands":[{curve},{{"op":"curve_to_mesh","object":"path","name":"tube","bevel_depth":0.1}}]}}"#);
    let r = run(&["make", &tube, "-o", "m"]);
    // Without a material and below the ground, but made.
    let j = r.json();
    assert_eq!((&j["triangles"], &j["failed"]), (&json!(596), &json!(["materials", "ground"])), "{j}");
}

/// A rig and the prop its joint is a child of, moved together under one
/// empty, from a session file: opening it replays the same joints and the
/// same kept inverse.
#[test]
fn a_rig_and_its_prop_moved_together_replay_from_a_session() {
    let d = tmpdir("rig-prop");
    let apply = |cmds: Value| {
        let r = run_in(&d, &["apply", "--session", "s.mfs", "-e", &cmds.to_string(), "--full"], None);
        assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
        r.json()
    };
    let place = |r: &Value| -> [f64; 3] {
        let last = r["results"].as_array().unwrap().last().unwrap();
        let p = &last["query"]["constraints"]["joints"]["grip"];
        std::array::from_fn(|k| p[k].as_f64().unwrap_or_else(|| panic!("{r}")))
    };
    let near = |a: [f64; 3], b: [f64; 3]| {
        assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-5), "{a:?} {b:?}");
    };
    let look = json!({"op":"query","object":"post"});
    let r = apply(json!([
        {"op":"create_skeleton","name":"rig","joints":[{"name":"base","head":[0,0,0]},{"name":"grip","parent":"base","head":[0,1,0]}]},
        {"op":"create_primitive","kind":"cube","name":"post","size":0.5},
        {"op":"vertex_group_assign","object":"post","skeleton":"rig","group":"grip","weight":1},
        {"op":"create_primitive","kind":"cube","name":"prop","size":0.2,"center":[2,0,0]},
        {"op":"constraint_add","object":"post","joint":"grip","constraint":{"type":"child_of","target_object":"prop"}},
        {"op":"add_empty","name":"group"},
        {"op":"parent","objects":["post","prop"],"to":"group"},
        look
    ]));
    near(place(&r), [0.0, 1.0, 0.0]);
    let r = apply(json!([
        {"op":"set_transform","object":"group","translate":[3,0,1],"rotate_deg":[0,0,90],"scale":2},
        look
    ]));
    let moved = place(&r);
    near(moved, [1.0, 0.0, 1.0]);
    // Opened again.
    assert_eq!(place(&apply(json!([look]))), moved);
    // The prop alone still carries the joint, and undo works across files.
    let r = apply(json!([{"op":"transform","object":"prop","target":"object","translate":[0,0,4]}, look]));
    near(place(&r), [1.0, 0.0, 5.0]);
    assert_eq!(place(&apply(json!([{"op":"undo"}, look]))), moved);
    near(place(&apply(json!([{"op":"undo"}, look]))), [0.0, 1.0, 0.0]);
}

/// Runs `meshforge ARGS` with `kib` of address space.
#[cfg(target_os = "linux")]
fn run_walled(dir: &Path, args: &[&str], kib: u64) -> Run {
    run_walled_on(2, dir, args, kib)
}

/// The same, sharing the work among `threads`.
#[cfg(target_os = "linux")]
fn run_walled_on(threads: u32, dir: &Path, args: &[&str], kib: u64) -> Run {
    let o = Command::new("sh")
        .args(["-c", &format!("ulimit -v {kib} && exec \"$0\" \"$@\"")])
        .arg(BIN)
        .args(args)
        .env("RAYON_NUM_THREADS", threads.to_string())
        .env("MALLOC_ARENA_MAX", "2")
        .current_dir(dir)
        .output()
        .unwrap();
    Run {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

/// The list of crossing faces is only a faster way to count them: where there
/// is no room for it, `validate` counts without, and says the same.
#[test]
#[cfg(target_os = "linux")]
#[cfg_attr(debug_assertions, ignore = "slow without optimisation")]
fn crossing_faces_are_counted_without_room_for_a_list() {
    let d = tmpdir("crossing");
    // The lowest limit at which a call succeeds, MB; one above it may still be
    // refused. The list of 1,000 crossing cubes takes 64 MB.
    let lowest = |cubes: usize| {
        let call = format!(
            r#"[{{"op":"create_primitive","kind":"cube","name":"a"}},
                {{"op":"array","object":"a","count":{cubes},"offset":[0.0005,0.0003,0.0002]}},
                {{"op":"query","object":"a","include":["validate"]}}]"#
        );
        let want = run_in(&d, &["apply", "--full", "-e", &call], None);
        assert_eq!(want.code, 0, "{}", want.stderr);
        let mut lowest = None;
        for mb in (60..240).step_by(12) {
            let r = run_walled(&d, &["apply", "--full", "-e", &call], mb << 10);
            assert_eq!(r.stdout.lines().count(), 1, "{mb} MB: {}", r.stderr);
            if r.code == 0 {
                assert!(r.stdout == want.stdout, "{mb} MB: {}", r.stdout);
                lowest = lowest.or(Some(mb));
            } else {
                assert_eq!(assert_fixable(&r, 1)["error"]["code"], "too_much_work", "{mb} MB");
            }
        }
        lowest.expect("a call that succeeds")
    };
    let (few, many) = (lowest(2), lowest(1000));
    println!("2 cubes from {few} MB, 1,000 from {many} MB");
    // Below `few - 12` not even two cubes fit, so there the list has less than
    // 60 MB.
    assert!(many <= few + 48, "2 cubes from {few} MB, 1,000 from {many} MB");
}

/// Where the system gives `make` no memory or no threads, it says so and does
/// not call that a bug.
#[test]
#[cfg(target_os = "linux")]
fn make_without_room_for_threads_is_no_bug() {
    let d = tmpdir("make_threads");
    let call = ["make", include_str!("recipes/car.json"), "-o", "out"];
    let (mut refused, mut threads) = (0, 0);
    for mb in (70..130).step_by(2) {
        let r = run_walled_on(8, &d, &call, mb << 10);
        assert_eq!(r.stdout.lines().count(), 1, "{mb} MB: {}", r.stderr);
        if r.json()["error"].is_null() {
            continue;
        }
        let j = assert_fixable(&r, 1);
        assert_eq!(j["error"]["code"], "too_much_work", "{mb} MB: {j}");
        refused += 1;
        // The threads that share the work, not the one that watches it.
        threads += u32::from(j["error"]["message"].as_str().unwrap().contains("no room for them"));
    }
    println!("{refused} refused, {threads} for want of threads");
    assert!(threads > 0, "{refused} refused");
}

/// Wherever the system stops handing out memory, a call ends with one reply,
/// and the session file is the old one or the new one, as the reply says.
#[test]
#[cfg(target_os = "linux")]
fn refused_memory_is_an_error_and_keeps_the_session() {
    let d = tmpdir("refused");
    let run = |args: &[&str]| assert_eq!(run_in(&d, args, None).code, 0, "{args:?}");
    let ball = r#"{"op":"create_primitive","kind":"uv_sphere","name":"a","segments":64,"rings":48}"#;
    run(&["apply", "--session", "s.mfs", "-e", ball]);
    let old = std::fs::read(d.join("s.mfs")).unwrap();
    let more = r#"{"op":"subdivide","object":"a","levels":3}"#;
    let call = ["apply", "--session", "s.mfs", "-e", more, "-o", "a.glb"];
    run(&call);
    let new = std::fs::read(d.join("s.mfs")).unwrap();
    assert_ne!(old, new);
    let (mut refused, mut done) = (0, 0);
    let limits = (80..160).step_by(5);
    for mb in limits.chain([180, 210, 250, 300, 360, 430, 520, 1000, 4000]) {
        std::fs::write(d.join("s.mfs"), &old).unwrap();
        let r = run_walled(&d, &call, mb << 10);
        assert!(!r.stdout.is_empty(), "{mb} MB: no reply: {}", r.stderr);
        let j = r.json();
        assert_eq!(r.stdout.lines().count(), 1, "{mb}: {}", r.stdout);
        let now = std::fs::read(d.join("s.mfs")).unwrap();
        if j["ok"] == true {
            assert_eq!(r.code, 0, "{mb}: {j}");
            assert!(now == new, "{mb}: {j}");
            done += 1;
        } else {
            assert_fixable(&r, 1);
            assert_eq!(j["error"]["code"], "too_much_work", "{mb}: {j}");
            let hint = j["error"]["hint"].as_str().unwrap();
            assert!(!hint.contains("nothing was written"), "{mb}: {hint}");
            let saved = j["session_saved"].as_bool().unwrap();
            assert!(now == *if saved { &new } else { &old }, "{mb}: {j}");
            refused += 1;
        }
        let left = std::fs::read_dir(&d).unwrap();
        let left = left.filter(|f| f.as_ref().unwrap().file_name().to_string_lossy().contains(".tmp"));
        assert_eq!(left.count(), 0, "{mb}");
    }
    assert!(refused > 3 && done > 0, "{refused} refused, {done} done");
    // Other commands that work on a session.
    std::fs::write(d.join("s.mfs"), &new).unwrap();
    for cmd in ["info", "validate", "check"] {
        let mut refused = 0;
        for mb in (60..130).step_by(5) {
            let r = run_walled(&d, &[cmd, "s.mfs"], mb << 10);
            assert!(!r.stdout.is_empty(), "{cmd}, {mb} MB: {}", r.stderr);
            if r.json()["error"].is_null() {
                continue;
            }
            let j = assert_fixable(&r, 1);
            assert_eq!(j["error"]["code"], "too_much_work", "{cmd}: {j}");
            assert!(j["session_saved"].is_null(), "{cmd}: {j}");
            refused += 1;
        }
        assert!(refused > 0, "{cmd}");
    }
    assert!(std::fs::read(d.join("s.mfs")).unwrap() == new);
}
