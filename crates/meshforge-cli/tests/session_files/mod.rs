//! Reads a corpus of session files that a released meshforge wrote, and says
//! what a file holds and where that differs from what it held then.
#![allow(dead_code)] // each test program uses a part of it

use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

pub const BIN: &str = env!("CARGO_BIN_EXE_meshforge");

/// Whether numbers must agree to the last bit: on the machine type that made
/// the corpus. Elsewhere `sin` and the like may round otherwise.
pub const EXACT: bool = cfg!(all(target_os = "linux", target_arch = "x86_64"));

/// The corpus of `version`.
pub fn data(version: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    d.join(format!("sessions-{version}"))
}

/// Its `n` cases: a lost file must not go unseen.
pub fn expected(version: &str, n: usize) -> Vec<(String, Value)> {
    let text = std::fs::read_to_string(data(version).join("expected.json")).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    let cases: Vec<_> = v
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let files = std::fs::read_dir(data(version))
        .unwrap()
        .filter(|f| {
            f.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "mfs")
        })
        .count();
    assert_eq!((cases.len(), files), (n, n));
    cases
}

pub fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("meshforge-sessions-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Threads the program may use; 0: its own choice.
pub static THREADS: AtomicUsize = AtomicUsize::new(0);

/// Runs the program; the JSON it prints, or its error text.
pub fn run_with(dir: &Path, args: &[&str], stdin: &str) -> Result<Value, String> {
    let mut c = Command::new(BIN)
        .args(args)
        .env("RAYON_NUM_THREADS", THREADS.load(Relaxed).to_string())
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

pub fn run(dir: &Path, args: &[&str]) -> Result<Value, String> {
    run_with(dir, args, "")
}

/// The results of a batch (two commands or more).
pub fn ask(dir: &Path, file: &str, cmds: &[Value]) -> Result<Vec<Value>, String> {
    let args = ["apply", "-", "--session", file, "--full"];
    let v = run_with(dir, &args, &json!(cmds).to_string())?;
    Ok(v["results"].as_array().expect("results").clone())
}

pub fn fnv(raw: impl IntoIterator<Item = u8>) -> String {
    let h = raw.into_iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    });
    format!("{h:016x}")
}

/// Whole numbers, as `make.py` writes them.
pub fn ints(v: &[u32]) -> Value {
    json!({"n": v.len(), "hash": fnv(v.iter().flat_map(|x| x.to_le_bytes()))})
}

/// Numbers, as `make.py` writes them.
pub fn floats(v: &[f32]) -> Value {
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

pub fn list(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

pub fn int(v: &Value) -> usize {
    v.as_u64().unwrap_or(0) as usize
}

pub struct Glb {
    pub d: Value,
    bin: Vec<u8>,
}

impl Glb {
    pub fn read(path: &Path) -> Glb {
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
                let mut out = json!({"name": m["name"], "weights": m["weights"], "primitives": ps});
                let names = &m["extras"]["targetNames"];
                if !names.is_null() {
                    out["target_names"] = names.clone();
                }
                out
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
pub fn detail(q: &Value, selection: &Value) -> Value {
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

/// What the session at `file` holds, in the form of `expected.json`: of the
/// objects `was` lists (another list differs anyway), and since the corpus of
/// 0.7.0 the node tree and the checkpoints too.
pub fn holds(dir: &Path, file: &str, was: &Value) -> Result<Value, String> {
    let info = run(dir, &["info", file])?;
    let s = &info["session"];
    let scene = !was["nodes"].is_null();
    let listed = list(&was["objects"]["objects"]);
    let named = |not: &[&str]| -> Vec<Value> {
        let has = |o: &&Value| {
            o["strands"].is_null() && !not.contains(&o["kind"].as_str().unwrap_or("mesh"))
        };
        let all = listed.iter().filter(has);
        all.map(|o| o["name"].clone()).collect()
    };
    let nodes = if scene { named(&[]) } else { Vec::new() };
    let meshes = named(&["empty", "camera", "light"]);
    // One batch for all, as each replays the file; on a copy, whose
    // selections go: `query` lists the selected faces if there are any.
    let copy = "copy.mfs";
    std::fs::copy(dir.join(file), dir.join(copy)).unwrap();
    let ask_each = |names: &[Value], include: Value| -> Vec<Value> {
        let q = |n| json!({"op": "query", "object": n, "limit": 10_000_000, "include": include});
        names.iter().map(q).collect()
    };
    let export = |path: &str, cage: bool| {
        json!({"op": "export_glb", "include_hidden": true, "max_influences": 8,
            "path": path, "apply_modifiers": !cage})
    };
    let mut cmds = vec![
        json!({"op": "query", "include": ["objects"]}),
        export("o.glb", false),
    ];
    if scene {
        cmds.push(json!({"op": "list_checkpoints"}));
    }
    cmds.extend(ask_each(&nodes, json!(["transform"])));
    cmds.extend(ask_each(&meshes, json!(["selection"])));
    let before = cmds.len();
    let own = named(&["empty", "camera", "light", "instances"]);
    cmds.extend(
        (own.iter()).map(|n| json!({"op": "select", "object": n, "select": {"none": true}})),
    );
    let after = cmds.len();
    cmds.extend(ask_each(
        &meshes,
        json!([
            "faces",
            "vertices",
            "tags",
            "seams",
            "shading",
            "modifiers",
            "bbox"
        ]),
    ));
    let r = ask(dir, copy, &cmds)?;
    let q = &r[after..];
    let own: Map<String, Value> = (meshes.iter().zip(q).zip(&r[before - meshes.len()..]))
        .map(|((n, q), sel)| {
            let d = detail(&q["query"], &sel["query"]["selection"]);
            (n.as_str().unwrap().into(), d)
        })
        .collect();
    let mut out = json!({"info": {"history": s["history"], "max_faces": s["max_faces"],
        "max_total_faces": s["max_total_faces"]}, "objects": r[0]["query"], "own": own,
        "glb": Glb::read(&dir.join("o.glb")).summary()});
    if scene {
        let saves = list(&r[2]["checkpoints"]["list"]);
        let saves = saves.iter().map(|c| json!([c["name"], c["objects"]]));
        out["checkpoints"] = saves.collect();
        let nodes = nodes.iter().zip(&r[3..]);
        let nodes = nodes.map(|(n, x)| (n.as_str().unwrap().into(), x["query"]["node"].clone()));
        out["nodes"] = Value::Object(nodes.collect());
    }
    let stacks = |x: &Value| !list(&x["query"]["modifiers"]["stack"]).is_empty();
    if q.iter().any(stacks) {
        ask(dir, file, &[export("c.glb", true), json!({"op": "query"})])?;
        out["cage_glb"] = Glb::read(&dir.join("c.glb")).summary();
    }
    Ok(out)
}

/// Where `now` differs from `was`; `near`: how far single numbers may be off.
pub fn compare(at: &str, was: &Value, now: &Value, near: f64, out: &mut Vec<String>) {
    match (was, now) {
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            if (a - b).abs() > near * (1.0 + a.abs()) {
                out.push(format!("{at}: was {a}, now {b}"));
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                compare(&format!("{at}/{i}"), a, b, near, out);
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
                        near,
                        out,
                    );
                }
            }
            // (The older corpora do not say what the shape keys are called.)
            let new = |k: &&String| !a.contains_key(*k) && *k != "target_names";
            for k in b.keys().filter(new) {
                out.push(format!("{at}/{k}: not there then"));
            }
        }
        _ if was == now => {}
        _ => {
            let short = |v: &Value| v.to_string().chars().take(100).collect::<String>();
            out.push(format!("{at}: was {}, now {}", short(was), short(now)));
        }
    }
}

/// Opens `file` and lists what is not as it was. Since the corpus of 0.7.0
/// single numbers are held to the last bit of an `f32` too, and `then` has
/// commands to go on with and what they led to.
pub fn check(dir: &Path, file: &str, was: &Value) -> Result<(), String> {
    let scene = !was["nodes"].is_null();
    let near = if scene && EXACT { 1e-12 } else { 2e-6 };
    let mut was = was.clone();
    let then = was.as_object_mut().unwrap().remove("then");
    let mut out = Vec::new();
    let mut look = |at: &str, file: &str, was: &Value| -> Result<(), String> {
        let now = holds(dir, file, was).map_err(|e| format!("DOES NOT OPEN: {at} {e}"))?;
        compare(at, was, &now, near, &mut out);
        Ok(())
    };
    look("", file, &was)?;
    for (i, t) in list(&then.unwrap_or_default()).iter().enumerate() {
        let at = format!("then {i}");
        std::fs::copy(dir.join(file), dir.join("then.mfs")).unwrap();
        let args = ["apply", "-", "--session", "then.mfs"];
        run_with(dir, &args, &t["run"].to_string()).map_err(|e| format!("{at}: {e}"))?;
        look(&at, "then.mfs", &t["holds"])?;
    }
    if out.is_empty() {
        return Ok(());
    }
    let n = out.len();
    out.truncate(6);
    Err(format!("DIFFERS in {n}: {}", out.join("; ")))
}

/// Runs `f` on every case, each with its file in a folder of its own, some at
/// a time, and says what is wrong.
fn on_each(
    version: &str,
    cases: Vec<(String, Value)>,
    f: impl Fn(&Path, &str, Value) -> Result<(), String> + Sync,
) -> String {
    let next = AtomicUsize::new(0);
    let some = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let work = || {
        let mut bad = Vec::new();
        loop {
            let i = next.fetch_add(1, Relaxed);
            let Some((name, was)) = cases.get(i) else {
                return bad;
            };
            let d = tmpdir(&format!("{version}-{i}-{:?}", std::thread::current().id()));
            let file = format!("{name}.mfs");
            std::fs::copy(data(version).join(&file), d.join(&file)).unwrap();
            let t = std::time::Instant::now();
            let r = f(&d, &file, was.clone());
            println!("CASE {name}: {:.1?} {r:?}", t.elapsed());
            let _ = std::fs::remove_dir_all(&d);
            bad.extend(r.err().map(|e| format!("{name}: {e}")));
        }
    };
    let bad: Vec<Vec<String>> = std::thread::scope(|s| {
        let ts: Vec<_> = (0..some).map(|_| s.spawn(work)).collect();
        ts.into_iter().map(|t| t.join().unwrap()).collect()
    });
    bad.concat().join("\n")
}

/// Opens every file of a corpus: what is not as it was, or "".
pub fn open_all(version: &str, cases: Vec<(String, Value)>) -> String {
    on_each(version, cases, |d, file, was| check(d, file, &was))
}

/// Files that this version has looked at, several times and in several ways,
/// before it changes them: nothing of them may differ from those it changes
/// at once. (A look used to write the file, with what was missing in it.)
/// `log_060` as in [`open_all_again`].
pub fn change_all_after_looks(
    version: &str,
    cases: Vec<(String, Value)>,
    old: fn(&Value, usize) -> Value,
) -> String {
    let looks = [
        json!([{"op": "query"}]),
        json!([{"op": "query", "objects": "*", "include": ["volume", "closed", "tags"]}, {"op": "list_checkpoints"}]),
        json!([{"op": "export_glb"}]),
        json!([{"op": "query"}]),
    ];
    // (No faces: one of the files is near its face limit.)
    let change = json!([{"op": "create_skeleton", "name": "added now", "joints": [{"name": "j", "head": [0, 0, 0]}]}]);
    on_each(version, cases, |d, file, _| {
        let raw = |f: &str| std::fs::read(d.join(f)).unwrap();
        let apply =
            |f: &str, c: &Value| run_with(d, &["apply", "-", "--session", f], &c.to_string());
        let was = raw(file);
        std::fs::write(d.join("direct.mfs"), &was).unwrap();
        for look in &looks {
            // (Nothing in it to export is no reason to write it either.)
            if apply(file, look).is_err() && look[0]["op"] != "export_glb" {
                return Err(format!("cannot look: {look}"));
            }
            if raw(file) != was {
                return Err(format!("changed by {look}"));
            }
        }
        apply(file, &change)?;
        apply("direct.mfs", &change)?;
        if raw(file) != raw("direct.mfs") {
            return Err("another file than without the looks".into());
        }
        let v = |b: &[u8]| -> Value { serde_json::from_slice(b).unwrap() };
        let (before, now) = (v(&was), v(&raw(file)));
        let n = before["log"].as_array().unwrap().len();
        let got = json!([
            now["version"],
            now["log_060"],
            now["log_070"],
            now["log"].as_array().unwrap().len()
        ]);
        let want = json!([2, old(&before["log_060"], n), n, n + 1]);
        if got != want {
            return Err(format!(
                "format, log_060, log_070, commands {got}, not {want}"
            ));
        }
        if raw(&format!("{file}.v1.bak")) != was || raw("direct.mfs.v1.bak") != was {
            return Err("the copy is not the file".into());
        }
        // And the model that it opens to.
        let info = |f: &str| {
            run(d, &["info", f]).map(|v| {
                (
                    v["totals"].clone(),
                    v["object_details"].clone(),
                    v["skeletons"].clone(),
                )
            })
        };
        let (a, b) = (info(file)?, info("direct.mfs")?);
        if a != b || a.0.is_null() {
            return Err("another model than without the looks".into());
        }
        Ok(())
    })
}

/// The same after this version has added a command to each file, taken it
/// back and saved: the old commands keep replaying by the old rules. (For
/// 0.6.0 it is taken back after the file was opened anew; the larger files of
/// 0.7.0 are opened once for both.)
/// `log_060` of the file must be `old(its log_060, length of its log)`.
pub fn open_all_again(
    version: &str,
    cases: Vec<(String, Value)>,
    old: fn(&Value, usize) -> Value,
) -> String {
    // (No faces: one of the files is near its face limit.)
    let add = json!([
        {"op": "create_skeleton", "name": "added now", "joints": [{"name": "j", "head": [0, 0, 0]}]},
        {"op": "undo"}
    ]);
    let apart = version == "0.6.0";
    on_each(version, cases, |d, file, mut was| {
        let log =
            || -> Value { serde_json::from_slice(&std::fs::read(d.join(file)).unwrap()).unwrap() };
        let before = log();
        let n = before["log"].as_array().unwrap().len();
        // Only looked at, it is not written.
        let raw = || std::fs::read(d.join(file)).unwrap();
        let was_raw = raw();
        let look = json!([{"op": "query"}, {"op": "list_checkpoints"}]).to_string();
        run_with(d, &["apply", "-", "--session", file], &look)?;
        if raw() != was_raw {
            return Err("a query changed the file".into());
        }
        // Saved without a new command, it stays a file of the old format: all
        // that was in it, and nothing more.
        let limit = before["max_total_faces"].as_u64().unwrap_or(1_000_000);
        let (limit_arg, look) = (limit.to_string(), r#"{"op":"query"}"#);
        let args = [
            "apply",
            "--session",
            file,
            "-e",
            look,
            "--max-total-faces",
            &limit_arg,
        ];
        run(d, &args)?;
        let (mut then, mut now) = (before.clone(), log());
        then["max_total_faces"] = json!(limit);
        for v in [&mut then, &mut now] {
            v.as_object_mut().unwrap().remove("meshforge");
        }
        if version == "0.6.0" {
            // (It had no such field, and fewer fields in some commands.)
            then["log_060"] = json!(n);
            now["log"] = then["log"].clone();
        }
        if then != now {
            return Err("a new limit changed more than that".into());
        }
        // (`--max-total-faces` is kept in the file, and `info` shows it.)
        was["info"]["max_total_faces"] = json!(limit);
        let apply = |c: &Value| run_with(d, &["apply", "-", "--session", file], &c.to_string());
        if apart {
            apply(&json!([add[0]]))?;
            apply(&json!([add[1]]))?;
        } else {
            apply(&add)?;
        }
        let saved = log();
        let want = old(&before["log_060"], n);
        if saved["log"].as_array().unwrap().len() != n + 2 || saved["log_060"] != want {
            return Err(format!("log_060 {}, not {want}", saved["log_060"]));
        }
        // All that was there is 0.7.0's or older, in a file 0.7.0 refuses.
        if saved["log_070"] != json!(n) || saved["version"] != json!(2) {
            let (at, v) = (&saved["log_070"], &saved["version"]);
            return Err(format!("log_070 {at} of {n}, version {v}"));
        }
        // The added skeleton is there to redo, and nothing else is.
        was["info"]["history"]["redo"] = json!(1);
        was.as_object_mut().unwrap().remove("then");
        check(d, file, &was)
    })
}
