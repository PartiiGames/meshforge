//! Every session file meshforge 0.6.0 could save must open, and be what it
//! was. `data/sessions-0.6.0` holds files the released 0.6.0 wrote and what
//! it said was in them (`make.py` there makes both); each is opened here with
//! the current program and compared.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_meshforge");

/// Results that differ from 0.6.0 on purpose: the case, the one field that
/// does, and why.
const DIFFERENT: &[(&str, &str, &str)] = &[
    (
        "dissolve_border_ids",
        "uv",
        "corners on an open border keep their UVs; 0.6.0 set them to (0, 0)",
    ),
    (
        "dissolve_limited",
        "uv",
        "corners on an open border keep their UVs; 0.6.0 set them to (0, 0)",
    ),
];

fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/sessions-0.6.0")
}

fn expected() -> Vec<(String, Value)> {
    let text = std::fs::read_to_string(data().join("expected.json")).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    let cases: Vec<_> = v
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    assert!(cases.len() >= 40, "{} cases", cases.len());
    cases
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("meshforge-060-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Runs the program; the JSON it prints, or its error text.
fn run(dir: &Path, args: &[&str]) -> Result<Value, String> {
    let o = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run meshforge");
    if !o.status.success() {
        let e = String::from_utf8_lossy(&o.stderr).into_owned();
        return Err(e.lines().take(2).collect::<Vec<_>>().join(" "));
    }
    Ok(serde_json::from_slice(&o.stdout).unwrap_or(Value::Null))
}

/// `info` of a session, in the form of `expected.json`.
fn session(dir: &Path, file: &str) -> Result<Value, String> {
    let v = run(dir, &["info", file])?;
    let objects: Vec<Value> = v["object_details"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| {
            let side = |k: &str| match &o["bbox"] {
                Value::Null => json!([]),
                b => b[k].clone(),
            };
            json!({
                "name": o["name"], "vertices": o["vertices"], "edges": o["edges"],
                "faces": o["faces"], "triangles": o["triangles"],
                "selected": o["selection"]["count"], "min": side("min"), "max": side("max"),
            })
        })
        .collect();
    let h = &v["session"]["history"];
    Ok(json!({"objects": objects, "undo": h["undo"], "redo": h["redo"]}))
}

/// What a GLB holds, in the form of `expected.json`.
fn glb(path: &Path) -> Value {
    let raw = std::fs::read(path).unwrap();
    let n = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
    let d: Value = serde_json::from_slice(&raw[20..20 + n]).unwrap();
    let bin = &raw[28 + n..];
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let int = |v: &Value| v.as_u64().unwrap_or(0) as usize;
    let floats = |i: &Value| -> Vec<f64> {
        let a = &d["accessors"][int(i)];
        assert_eq!(a["componentType"], 5126);
        let wide = match a["type"].as_str().unwrap() {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            _ => 4,
        };
        let at =
            int(&d["bufferViews"][int(&a["bufferView"])]["byteOffset"]) + int(&a["byteOffset"]);
        bin[at..at + 4 * wide * int(&a["count"])]
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()) as f64)
            .collect()
    };
    let mut objects = Vec::new();
    for node in list(&d["nodes"]) {
        if node["mesh"].is_null() {
            continue;
        }
        let mut placed = json!({});
        for k in ["translation", "rotation", "scale", "matrix", "children"] {
            if !node[k].is_null() {
                placed[k] = node[k].clone();
            }
        }
        let ps = list(&d["meshes"][int(&node["mesh"])]["primitives"]);
        let bound = |k: &str, pick: fn(f64, f64) -> f64| -> Vec<f64> {
            let all: Vec<Vec<f64>> = ps
                .iter()
                .map(|p| {
                    list(&d["accessors"][int(&p["attributes"]["POSITION"])][k])
                        .iter()
                        .map(|x| x.as_f64().unwrap())
                        .collect()
                })
                .collect();
            (0..3)
                .map(|i| all.iter().map(|b| b[i]).reduce(pick).unwrap())
                .collect()
        };
        let tris: usize = ps
            .iter()
            .filter(|p| p["mode"].as_u64().unwrap_or(4) == 4)
            .map(|p| int(&d["accessors"][int(&p["indices"])]["count"]) / 3)
            .sum();
        let uvs: Vec<f64> = ps
            .iter()
            .filter(|p| !p["attributes"]["TEXCOORD_0"].is_null())
            .flat_map(|p| floats(&p["attributes"]["TEXCOORD_0"]))
            .collect();
        let mean = |at: usize| uvs.iter().skip(at).step_by(2).sum::<f64>() / (uvs.len() / 2) as f64;
        let uv = if uvs.is_empty() {
            vec![]
        } else {
            vec![mean(0), mean(1)]
        };
        objects.push(
            json!({"name": node["name"], "triangles": tris, "uv": uv, "placed": placed,
            "min": bound("min", f64::min), "max": bound("max", f64::max)}),
        );
    }
    let mut clips = Vec::new();
    for a in list(&d["animations"]) {
        let channels: Vec<Value> = list(&a["channels"])
            .iter()
            .map(|c| {
                let s = &a["samplers"][int(&c["sampler"])];
                json!({"node": d["nodes"][int(&c["target"]["node"])]["name"],
                    "path": c["target"]["path"], "times": floats(&s["input"]), "values": floats(&s["output"])})
            })
            .collect();
        clips.push(json!({"name": a["name"], "channels": channels}));
    }
    let names: Vec<Value> = list(&d["materials"])
        .iter()
        .map(|m| m["name"].clone())
        .collect();
    json!({"objects": objects, "clips": clips, "materials": names, "images": list(&d["images"]).len()})
}

/// Where `now` differs from `was`: paths and both values.
fn compare(at: &str, was: &Value, now: &Value, out: &mut Vec<(String, String)>) {
    match (was, now) {
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            if (a - b).abs() > 2e-5 * (1.0 + a.abs()) {
                out.push((at.into(), format!("{at}: was {a}, now {b}")));
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                compare(&format!("{at}/{i}"), a, b, out);
            }
        }
        (Value::Object(a), Value::Object(b)) if a.len() == b.len() => {
            for (k, a) in a {
                compare(
                    &format!("{at}/{k}"),
                    a,
                    b.get(k).unwrap_or(&Value::Null),
                    out,
                );
            }
        }
        _ if was == now => {}
        _ => {
            let short = |v: &Value| v.to_string().chars().take(160).collect::<String>();
            out.push((
                at.into(),
                format!("{at}: was {}, now {}", short(was), short(now)),
            ));
        }
    }
}

/// Opens `file` and lists what is not as in 0.6.0.
fn check(dir: &Path, file: &str, was: &Value) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    compare("session", &was["session"], &session(dir, file)?, &mut out);
    let cmd = r#"{"op":"query"}"#;
    run(
        dir,
        &["apply", "--session", file, "-o", "out.glb", "-e", cmd],
    )?;
    compare("glb", &was["glb"], &glb(&dir.join("out.glb")), &mut out);
    Ok(out)
}

#[test]
fn sessions_of_060_open_and_are_what_they_were() {
    let d = tmpdir("open");
    let mut bad = 0;
    for (name, was) in expected() {
        let file = format!("{name}.mfs");
        std::fs::copy(data().join(&file), d.join(&file)).unwrap();
        let mut verdict = |text: String, ok: bool| {
            bad += !ok as usize;
            println!("CASE {name}: {text}");
        };
        let found = match check(&d, &file, &was) {
            Err(e) => {
                verdict(format!("DOES NOT OPEN: {e}"), false);
                continue;
            }
            Ok(x) => x,
        };
        let known = DIFFERENT.iter().find(|x| x.0 == name);
        let other: Vec<&str> = found
            .iter()
            .filter(|(at, _)| !known.is_some_and(|k| at.split('/').any(|p| p == k.1)))
            .map(|x| x.1.as_str())
            .collect();
        if !other.is_empty() {
            verdict(format!("DIFFERS: {}", other.join("; ")), false);
        } else if let Some((_, field, why)) = known {
            // A listed difference that is gone must leave the list.
            verdict(format!("same but for {field}: {why}"), !found.is_empty());
        } else {
            verdict("same".into(), true);
        }
    }
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(bad, 0, "see the CASE lines above");
}

/// Added to and saved by this version, a file still opens as it was: its old
/// commands keep replaying by the old rules.
#[test]
fn sessions_of_060_open_again_after_this_version_saved_them() {
    let d = tmpdir("again");
    // (No faces: one of the files is near its face limit.)
    let add = r#"{"op":"create_skeleton","name":"added now","joints":[{"name":"j","head":[0,0,0]}]}"#;
    let mut bad = Vec::new();
    for (name, mut was) in expected() {
        let file = format!("{name}.mfs");
        std::fs::copy(data().join(&file), d.join(&file)).unwrap();
        let log = |f: &str| -> Value {
            serde_json::from_slice(&std::fs::read(d.join(f)).unwrap()).unwrap()
        };
        let n = log(&file)["log"].as_array().unwrap().len();
        for step in [
            vec!["apply", "--session", &file, "-e", add],
            vec!["apply", "--session", &file, "-e", r#"{"op":"undo"}"#],
        ] {
            if let Err(e) = run(&d, &step) {
                bad.push(format!("{name}: {e}"));
            }
        }
        let saved = log(&file);
        if saved["log"].as_array().unwrap().len() != n + 2 || saved["log_060"] != json!(n) {
            bad.push(format!("{name}: log_060 {} of {n}", saved["log_060"]));
        }
        // The added skeleton is there to redo.
        was["session"]["redo"] = json!(1);
        match check(&d, &file, &was) {
            Err(e) => bad.push(format!("{name}: {e}")),
            Ok(x) => {
                let field = DIFFERENT.iter().find(|x| x.0 == name).map(|x| x.1);
                bad.extend(
                    x.into_iter()
                        .filter(|(at, _)| !at.split('/').any(|p| Some(p) == field))
                        .map(|x| format!("{name}: {}", x.1)),
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&d);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The old rules end with the old commands: what is added now follows
/// today's, and says so after another round through the file too.
#[test]
fn commands_added_to_an_old_session_follow_todays_rules() {
    let d = tmpdir("rules");
    for f in [
        "keys_stretch.mfs",
        "asset_limits.mfs",
        "dissolve_border.mfs",
    ] {
        std::fs::copy(data().join(f), d.join(f)).unwrap();
    }
    let apply = |f: &str, cmd: &str| run(&d, &["apply", "--session", f, "-e", cmd]);
    // Its keys turn 'box': 0.6.0 stretched it all the same.
    let stretch = r#"{"op":"transform","object":"box","target":"object","scale":[1,2,1]}"#;
    let e = apply("keys_stretch.mfs", stretch).unwrap_err();
    assert!(e.contains("cannot be stretched or mirrored"), "{e}");
    // A move takes the keys along.
    let slide = r#"{"op":"transform","object":"box","target":"object","translate":[2,0,0]}"#;
    let cmd = r#"{"op":"query"}"#;
    let place = |f: &str| {
        run(&d, &["apply", "--session", f, "-o", "o.glb", "-e", cmd]).unwrap();
        glb(&d.join("o.glb"))["objects"][0]["placed"]["translation"][0].as_f64()
    };
    assert_eq!(place("keys_stretch.mfs"), None);
    apply("keys_stretch.mfs", slide).unwrap();
    assert_eq!(place("keys_stretch.mfs"), Some(2.0));
    // Today's chair, over the 200 faces the file allows.
    let chair = r#"{"op":"asset","kind":"chair","name":"new","center":[9,0,0]}"#;
    let limit = r#"{"op":"set_limits","max_faces":100000,"max_total_faces":100000}"#;
    let e = apply("asset_limits.mfs", chair).unwrap_err();
    assert!(e.contains("200"), "{e}");
    apply("asset_limits.mfs", limit).unwrap();
    apply("asset_limits.mfs", chair).unwrap();
    let s = session(&d, "asset_limits.mfs").unwrap();
    let tris = |i: usize| s["objects"][i]["triangles"].as_u64().unwrap();
    assert_eq!(tris(0), 72);
    assert!(tris(3) > 500, "{s}");
    // A vertex on an open border goes; the file's own dissolve left one.
    let count = || session(&d, "dissolve_border.mfs").unwrap()["objects"][0]["vertices"].as_u64();
    let n = count().unwrap();
    apply(
        "dissolve_border.mfs",
        r#"{"op":"dissolve","object":"g","vertices":[3]}"#,
    )
    .unwrap();
    assert_eq!(count(), Some(n - 1));
    let _ = std::fs::remove_dir_all(&d);
}
