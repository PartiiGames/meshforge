//! Every session file meshforge 0.6.0 could save must open, and be what it
//! was. `data/sessions-0.6.0` holds files the released 0.6.0 wrote and what
//! it said was in them (`make.py` there makes both); each is opened here with
//! the current program and compared: every object's faces, vertices, tags,
//! seams, sharp marks, modifiers, selection and pose, and all that a GLB of
//! the session holds (UVs, colours, weights, materials per face, images,
//! joints, clips).

use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_meshforge");

/// Files in the corpus: a lost one must not go unseen.
const CASES: usize = 52;

/// Whether numbers must agree to the last bit: on the machine type that made
/// the corpus. Elsewhere `sin` and the like may round otherwise.
const EXACT: bool = cfg!(all(target_os = "linux", target_arch = "x86_64"));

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
    let files = std::fs::read_dir(data())
        .unwrap()
        .filter(|f| {
            f.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "mfs")
        })
        .count();
    assert_eq!((cases.len(), files), (CASES, CASES));
    cases
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("meshforge-060-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Runs the program; the JSON it prints, or its error text.
fn run_with(dir: &Path, args: &[&str], stdin: &str) -> Result<Value, String> {
    let mut c = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run meshforge");
    // (An early exit closes the pipe: the exit code tells.)
    let _ = c.stdin.take().unwrap().write_all(stdin.as_bytes());
    let o = c.wait_with_output().unwrap();
    if !o.status.success() {
        let e = String::from_utf8_lossy(&o.stderr).into_owned();
        return Err(e.lines().take(2).collect::<Vec<_>>().join(" "));
    }
    Ok(serde_json::from_slice(&o.stdout).unwrap_or(Value::Null))
}

fn run(dir: &Path, args: &[&str]) -> Result<Value, String> {
    run_with(dir, args, "")
}

/// The results of a batch (two commands or more).
fn ask(dir: &Path, file: &str, cmds: &[Value]) -> Result<Vec<Value>, String> {
    let args = ["apply", "-", "--session", file, "--full"];
    let v = run_with(dir, &args, &json!(cmds).to_string())?;
    Ok(v["results"].as_array().expect("results").clone())
}

fn fnv(raw: impl IntoIterator<Item = u8>) -> String {
    let h = raw.into_iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    });
    format!("{h:016x}")
}

/// Whole numbers, as `make.py` writes them.
fn ints(v: &[u32]) -> Value {
    json!({"n": v.len(), "hash": fnv(v.iter().flat_map(|x| x.to_le_bytes()))})
}

/// Numbers, as `make.py` writes them.
fn floats(v: &[f32]) -> Value {
    let mixed: f64 = v
        .iter()
        .enumerate()
        .map(|(i, &x)| {
            let w = (i as u32).wrapping_mul(2_654_435_761);
            x as f64 * (w as f64 / 2_147_483_648.0 - 1.0)
        })
        .sum();
    let size: f64 = v.iter().map(|x| x.abs() as f64).sum();
    json!({"n": v.len(), "bits": fnv(v.iter().flat_map(|x| x.to_le_bytes())),
        "sum": mixed, "size": size})
}

fn list(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

fn int(v: &Value) -> usize {
    v.as_u64().unwrap_or(0) as usize
}

struct Glb {
    d: Value,
    bin: Vec<u8>,
}

impl Glb {
    fn read(path: &Path) -> Glb {
        let raw = std::fs::read(path).unwrap();
        let n = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
        Glb {
            d: serde_json::from_slice(&raw[20..20 + n]).unwrap(),
            bin: raw.get(28 + n..).unwrap_or(&[]).to_vec(),
        }
    }

    fn view(&self, i: &Value) -> &[u8] {
        let v = &self.d["bufferViews"][int(i)];
        let at = int(&v["byteOffset"]);
        &self.bin[at..at + int(&v["byteLength"])]
    }

    fn accessor(&self, i: &Value) -> Value {
        let a = &self.d["accessors"][int(i)];
        let wide = match a["type"].as_str().unwrap() {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            _ => 16,
        };
        let bytes = |ct: &Value| match ct.as_u64() {
            Some(5121) => 1,
            Some(5123) => 2,
            _ => 4,
        };
        // One number of up to 4 bytes, as its bits.
        let bits = |raw: &[u8], size: usize| -> Vec<u32> {
            raw.chunks_exact(size)
                .map(|b| b.iter().rev().fold(0, |x, &b| x << 8 | b as u32))
                .collect()
        };
        let size = bytes(&a["componentType"]);
        let k = wide * int(&a["count"]);
        let mut v = vec![0; k];
        if !a["bufferView"].is_null() {
            let at = int(&a["byteOffset"]);
            v = bits(&self.view(&a["bufferView"])[at..at + k * size], size);
        }
        let sp = &a["sparse"];
        if !sp.is_null() {
            let (n, isize) = (int(&sp["count"]), bytes(&sp["indices"]["componentType"]));
            let at = bits(&self.view(&sp["indices"]["bufferView"])[..n * isize], isize);
            let to = bits(
                &self.view(&sp["values"]["bufferView"])[..n * wide * size],
                size,
            );
            for (j, x) in at.into_iter().enumerate() {
                let x = x as usize;
                v[x * wide..(x + 1) * wide].copy_from_slice(&to[j * wide..(j + 1) * wide]);
            }
        }
        if a["componentType"] == 5126 {
            floats(&v.into_iter().map(f32::from_bits).collect::<Vec<_>>())
        } else {
            ints(&v)
        }
    }

    fn accessors(&self, of: &Value) -> Value {
        let m: Map<String, Value> = of
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, i)| (k.clone(), self.accessor(i)))
            .collect();
        Value::Object(m)
    }

    /// What it holds, in the form of `expected.json`.
    fn summary(&self) -> Value {
        let d = &self.d;
        let meshes: Vec<Value> = list(&d["meshes"])
            .iter()
            .map(|m| {
                let ps: Vec<Value> = list(&m["primitives"])
                    .iter()
                    .map(|p| {
                        let targets: Vec<Value> = list(&p["targets"])
                            .iter()
                            .map(|t| self.accessors(t))
                            .collect();
                        let indices = match &p["indices"] {
                            Value::Null => Value::Null,
                            i => self.accessor(i),
                        };
                        json!({"mode": p["mode"].as_u64().unwrap_or(4), "material": p["material"],
                            "indices": indices, "attributes": self.accessors(&p["attributes"]),
                            "targets": targets})
                    })
                    .collect();
                json!({"name": m["name"], "weights": m["weights"], "primitives": ps})
            })
            .collect();
        let clips: Vec<Value> = list(&d["animations"])
            .iter()
            .map(|a| {
                let channels: Vec<Value> = list(&a["channels"])
                    .iter()
                    .map(|c| {
                        let s = &a["samplers"][int(&c["sampler"])];
                        json!({"target": c["target"], "interpolation": s["interpolation"],
                            "times": self.accessor(&s["input"]), "values": self.accessor(&s["output"])})
                    })
                    .collect();
                json!({"name": a["name"], "channels": channels})
            })
            .collect();
        let images: Vec<Value> = list(&d["images"])
            .iter()
            .map(|i| {
                let raw = self.view(&i["bufferView"]).iter().copied();
                json!({"name": i["name"], "bits": fnv(raw)})
            })
            .collect();
        let skins: Vec<Value> = list(&d["skins"])
            .iter()
            .map(|s| json!({"joints": s["joints"], "binds": self.accessor(&s["inverseBindMatrices"])}))
            .collect();
        json!({"nodes": d["nodes"], "meshes": meshes, "clips": clips,
            "materials": list(&d["materials"]), "textures": list(&d["textures"]),
            "images": images, "skins": skins})
    }
}

/// One object's own mesh, from `query`, in the form of `expected.json`.
fn detail(q: &Value, selection: &Value) -> Value {
    let id = |v: &Value| v.as_u64().unwrap() as u32;
    let mut faces: Vec<u32> = Vec::new();
    let mut tags: Vec<String> = Vec::new();
    for f in list(&q["faces"]) {
        let vs = list(&f["vertices"]);
        faces.extend([id(&f["id"]), vs.len() as u32]);
        faces.extend(vs.iter().map(id));
        let names: Vec<String> = list(&f["tags"])
            .iter()
            .map(|t| t.as_str().unwrap().to_string())
            .collect();
        tags.push(format!("{}:{}", f["id"], names.join(",")));
    }
    let vs = list(&q["vertices"]);
    let ids: Vec<u32> = vs.iter().map(|v| id(&v["id"])).collect();
    let at: Vec<f32> = vs
        .iter()
        .flat_map(|v| list(&v["position"]))
        .map(|x| x.as_f64().unwrap() as f32)
        .collect();
    let mut out = json!({"faces": ints(&faces), "face_tags": fnv(tags.join(";").into_bytes()),
        "vertices": ints(&ids), "positions": floats(&at)});
    for k in [
        "tags",
        "seams",
        "shading",
        "modifiers",
        "bbox",
        "cage_bbox",
        "pose",
    ] {
        if !q[k].is_null() {
            out[k] = q[k].clone();
        }
    }
    for k in ["seams", "shading"] {
        let es: Vec<u32> = list(&out[k]["edges"])
            .iter()
            .flat_map(list)
            .map(|x| id(&x))
            .collect();
        out[k]["edges"] = ints(&es);
    }
    let sel: Vec<u32> = list(&selection["ids"]).iter().map(id).collect();
    out["selection"] = selection.clone();
    out["selection"]["ids"] = ints(&sel);
    out
}

/// What the session at `file` holds, in the form of `expected.json`.
fn holds(dir: &Path, file: &str) -> Result<Value, String> {
    let info = run(dir, &["info", file])?;
    let s = &info["session"];
    let two = json!({"op": "query", "include": ["objects"]});
    let all = ask(dir, file, &[two.clone(), two.clone()])?[0]["query"].clone();
    let meshes: Vec<Value> = list(&all["objects"])
        .iter()
        .filter(|o| o["strands"].is_null())
        .map(|o| o["name"].clone())
        .collect();
    let each = |f: &dyn Fn(&Value) -> Value| -> Vec<Value> {
        std::iter::once(two.clone())
            .chain(meshes.iter().map(f))
            .collect()
    };
    let sel = ask(
        dir,
        file,
        &each(&|n| json!({"op": "query", "object": n, "include": ["selection"]})),
    )?;
    // `query` lists the selected faces if there are any: ask a copy of the
    // file with nothing selected.
    let copy = "copy.mfs";
    std::fs::copy(dir.join(file), dir.join(copy)).unwrap();
    ask(
        dir,
        copy,
        &each(&|n| json!({"op": "select", "object": n, "select": {"none": true}})),
    )?;
    let q = ask(
        dir,
        copy,
        &each(&|n| {
            json!({"op": "query", "object": n, "limit": 10_000_000, "include":
            ["faces", "vertices", "tags", "seams", "shading", "modifiers", "bbox"]})
        }),
    )?;
    let mut own = Map::new();
    for (i, n) in meshes.iter().enumerate() {
        let d = detail(&q[i + 1]["query"], &sel[i + 1]["query"]["selection"]);
        own.insert(n.as_str().unwrap().into(), d);
    }
    let glb = |cage: bool| -> Result<Value, String> {
        let export = json!({"op": "export_glb", "include_hidden": true, "max_influences": 8,
            "path": "o.glb", "apply_modifiers": !cage});
        ask(dir, file, &[export, json!({"op": "query"})])?;
        Ok(Glb::read(&dir.join("o.glb")).summary())
    };
    let mut out = json!({"info": {"history": s["history"], "max_faces": s["max_faces"],
        "max_total_faces": s["max_total_faces"]}, "objects": all, "own": own, "glb": glb(false)?});
    let stacks = |x: &Value| !list(&x["query"]["modifiers"]["stack"]).is_empty();
    if q.iter().any(stacks) {
        out["cage_glb"] = glb(true)?;
    }
    Ok(out)
}

/// Where `now` differs from `was`.
fn compare(at: &str, was: &Value, now: &Value, out: &mut Vec<String>) {
    match (was, now) {
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            if (a - b).abs() > 2e-6 * (1.0 + a.abs()) {
                out.push(format!("{at}: was {a}, now {b}"));
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                compare(&format!("{at}/{i}"), a, b, out);
            }
        }
        (Value::Object(a), Value::Object(b)) if a.contains_key("sum") => {
            let f = |m: &Map<String, Value>, k: &str| m.get(k).and_then(Value::as_f64);
            let near = |k: &str| {
                let (Some(x), Some(y), Some(size)) = (f(a, k), f(b, k), f(a, "size")) else {
                    return false;
                };
                (x - y).abs() <= 2e-6 * (1.0 + size)
            };
            if a.get("n") != b.get("n") || !near("sum") || !near("size") {
                out.push(format!("{at}: other numbers"));
            } else if EXACT && a.get("bits") != b.get("bits") {
                out.push(format!("{at}: other last bits"));
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            for (k, a) in a {
                if k != "bits" || EXACT {
                    compare(
                        &format!("{at}/{k}"),
                        a,
                        b.get(k).unwrap_or(&Value::Null),
                        out,
                    );
                }
            }
            for k in b.keys().filter(|k| !a.contains_key(*k)) {
                out.push(format!("{at}/{k}: not there in 0.6.0"));
            }
        }
        _ if was == now => {}
        _ => {
            let short = |v: &Value| v.to_string().chars().take(100).collect::<String>();
            out.push(format!("{at}: was {}, now {}", short(was), short(now)));
        }
    }
}

/// Opens `file` and lists what is not as in 0.6.0.
fn check(dir: &Path, file: &str, was: &Value) -> Result<(), String> {
    let mut out = Vec::new();
    compare(
        "",
        was,
        &holds(dir, file).map_err(|e| format!("DOES NOT OPEN: {e}"))?,
        &mut out,
    );
    if out.is_empty() {
        return Ok(());
    }
    let n = out.len();
    out.truncate(6);
    Err(format!("DIFFERS in {n}: {}", out.join("; ")))
}

#[test]
fn sessions_of_060_open_and_are_what_they_were() {
    let d = tmpdir("open");
    let mut bad = 0;
    for (name, was) in expected() {
        let file = format!("{name}.mfs");
        std::fs::copy(data().join(&file), d.join(&file)).unwrap();
        let r = check(&d, &file, &was);
        bad += r.is_err() as usize;
        println!("CASE {name}: {}", r.err().unwrap_or("same".into()));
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
    let add =
        r#"{"op":"create_skeleton","name":"added now","joints":[{"name":"j","head":[0,0,0]}]}"#;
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
        was["info"]["history"]["redo"] = json!(1);
        if let Err(e) = check(&d, &file, &was) {
            bad.push(format!("{name}: {e}"));
        }
    }
    let _ = std::fs::remove_dir_all(&d);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The old rules end with the old commands: what is added now follows
/// today's, after another round through the file too.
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
        Glb::read(&d.join("o.glb")).d["nodes"][0]["translation"][0].as_f64()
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
    let info = |f: &str| run(&d, &["info", f]).unwrap()["object_details"].clone();
    let s = info("asset_limits.mfs");
    assert_eq!(s[0]["triangles"], 72);
    assert!(s[3]["triangles"].as_u64().unwrap() > 500, "{s}");
    // A vertex on an open border goes; the file's own dissolve left one.
    let count = || info("dissolve_border.mfs")[0]["vertices"].as_u64().unwrap();
    let n = count();
    apply(
        "dissolve_border.mfs",
        r#"{"op":"dissolve","object":"g","vertices":[3]}"#,
    )
    .unwrap();
    assert_eq!(count(), n - 1);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn log_060_must_be_a_count() {
    let d = tmpdir("count");
    let file = data().join("keys_stretch.mfs");
    let old: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let open = |n: Value| {
        let mut v = old.clone();
        v["log_060"] = n;
        std::fs::write(d.join("a.mfs"), v.to_string()).unwrap();
        run(&d, &["info", "a.mfs"]).map(|_| ())
    };
    for n in [
        json!(null),
        json!(-1),
        json!("4"),
        json!(2.5),
        json!(4.0),
        json!(true),
        json!([4]),
    ] {
        let e = open(n.clone()).unwrap_err();
        assert!(e.contains("log_060 must be a whole number"), "{n}: {e}");
    }
    // Its four commands are old ones: also said with a larger number, one
    // whose low 32 bits are 0 included.
    for n in [json!(4), json!(5), json!(1u64 << 32), json!(u64::MAX)] {
        open(n.clone()).unwrap_or_else(|e| panic!("{n}: {e}"));
    }
    // The stretch as today's command.
    let e = open(json!(3)).unwrap_err();
    assert!(e.contains("cannot be stretched or mirrored"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}
