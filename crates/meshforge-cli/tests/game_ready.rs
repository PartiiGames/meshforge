//! `meshforge check`, `meshforge make` and textures in the preview, through
//! the built binary.

use meshforge::io::{gltf, png};
use meshforge::math::MAT4_IDENTITY;
use meshforge::skin::Influence;
use meshforge::{Mesh, Scene, Skeleton, SkinWeights};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

const SCHEMA: &str = include_str!("../src/check_schema.json");

struct Run {
    code: i32,
    out: String,
    err: String,
}

impl Run {
    fn json(&self) -> Value {
        serde_json::from_str(self.out.trim())
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}\n{}", self.out, self.err))
    }
}

fn mf(dir: &Path, args: &[&str]) -> Run {
    let o = Command::new(env!("CARGO_BIN_EXE_meshforge"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    Run {
        code: o.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("meshforge-ready-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn files(d: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(d)
        .map(|r| {
            r.flatten()
                .map(|f| f.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The part of JSON Schema that check_schema.json uses.
fn validate(s: &Value, v: &Value, at: &str) {
    for k in s.as_object().unwrap().keys() {
        assert!(
            [
                "$schema",
                "title",
                "description",
                "type",
                "enum",
                "const",
                "required",
                "additionalProperties",
                "properties",
                "items"
            ]
            .contains(&k.as_str()),
            "this validator does not know '{k}'"
        );
    }
    if let Some(c) = s.get("const") {
        assert_eq!(c, v, "{at}");
    }
    if let Some(e) = s["enum"].as_array() {
        assert!(e.contains(v), "{at}: {v} is not one of {e:?}");
    }
    let types: Vec<&str> = match &s["type"] {
        Value::String(t) => vec![t],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    let is = |t: &str| match t {
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        "integer" => v.is_u64() || v.is_i64(),
        "number" => v.is_number(),
        "string" => v.is_string(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        _ => panic!("{t}"),
    };
    assert!(
        types.is_empty() || types.iter().any(|t| is(t)),
        "{at}: {v} is not {types:?}"
    );
    if let Some(o) = v.as_object() {
        for r in s["required"].as_array().into_iter().flatten() {
            assert!(o.contains_key(r.as_str().unwrap()), "{at}: no {r}");
        }
        for (k, x) in o {
            match s["properties"].get(k) {
                Some(p) => validate(p, x, &format!("{at}.{k}")),
                None => assert_ne!(s["additionalProperties"], json!(false), "{at}: extra {k}"),
            }
        }
    }
    if let (Some(a), Some(i)) = (v.as_array(), s.get("items")) {
        for (n, x) in a.iter().enumerate() {
            validate(i, x, &format!("{at}[{n}]"));
        }
    }
}

/// Fits the schema and is consistent with itself and the exit code.
fn valid(j: &Value, code: i32) {
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    validate(&schema, j, "$");
    let ids: Vec<&Value> = j["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["id"])
        .collect();
    let all = schema["properties"]["checks"]["items"]["properties"]["id"]["enum"]
        .as_array()
        .unwrap();
    assert_eq!(ids, all.iter().collect::<Vec<_>>(), "every check, in order");
    let mut failed = Vec::new();
    for c in j["checks"].as_array().unwrap() {
        assert_eq!(c["ok"] == json!(false), c["fix"].is_string(), "{c}");
        if c["ok"] == json!(false) {
            failed.push(c["id"].clone());
        }
    }
    assert_eq!(j["failed"], json!(failed));
    assert_eq!(j["ok"], json!(failed.is_empty()));
    assert_eq!(code, if failed.is_empty() { 0 } else { 3 }, "{j}");
}

fn entry<'a>(j: &'a Value, id: &str) -> &'a Value {
    j["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap()
}

fn failed(j: &Value) -> Vec<&str> {
    j["failed"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect()
}

/// Builds `cmds` into `name`.glb.
fn build(dir: &Path, name: &str, cmds: Value) -> String {
    let out = format!("{name}.glb");
    std::fs::write(dir.join("cmds.json"), cmds.to_string()).unwrap();
    let r = mf(dir, &["apply", "cmds.json", "-o", &out]);
    assert_eq!(r.code, 0, "{}\n{}", r.out, r.err);
    out
}

fn check(dir: &Path, args: &[&str]) -> Value {
    let r = mf(dir, &[&["check"], args].concat());
    let j = r.json();
    valid(&j, r.code);
    j
}

fn cube(name: &str, size: [f32; 3], c: [f32; 3]) -> Value {
    json!({"op":"create_primitive","kind":"cube","name":name,"size":size,"center":c})
}

fn finish(name: &str) -> [Value; 2] {
    [
        json!({"op":"uv_unwrap","object":name}),
        json!({"op":"set_material","object":name,"name":"wood","color":[0.4,0.2,0.1]}),
    ]
}

#[test]
fn check_passes_parts_that_touch_or_overlap() {
    let d = tmp("pass");
    let mut cmds = vec![
        cube("body", [2.0, 0.5, 1.0], [0.0, 0.5, 0.0]),
        // Touches the ground and the body; sunk into the body.
        cube("wheel", [0.5, 0.5, 0.2], [0.8, 0.25, 0.6]),
        cube("cab", [0.8, 0.5, 0.8], [0.0, 0.9, 0.0]),
    ];
    for n in ["body", "wheel", "cab"] {
        cmds.extend(finish(n));
    }
    let f = build(&d, "cart", json!(cmds));
    let j = check(&d, &[&f]);
    assert_eq!(failed(&j), Vec::<&str>::new(), "{j}");
    assert_eq!(j["triangles"], 36);
    assert_eq!(j["files"], Value::Null);
    assert!(entry(&j, "skin_weights")["value"].is_null());
    // The same model as text, and by its session.
    let r = mf(&d, &["check", &f, "--text"]);
    assert_eq!(r.code, 0);
    assert!(r.out.starts_with("cart: pass"), "{}", r.out);
}

#[test]
fn check_finds_each_problem() {
    let d = tmp("problems");
    // An OBJ without UVs or materials.
    std::fs::write(
        d.join("t.obj"),
        "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 3 2\nf 1 2 4\nf 2 3 4\nf 1 4 3\n",
    )
    .unwrap();
    let j = check(&d, &["t.obj"]);
    assert_eq!(failed(&j), ["uvs", "materials"], "{j}");
    assert_eq!(entry(&j, "uvs")["value"], 1.0);
    // Floating, off the ground, no material.
    let f = build(
        &d,
        "a",
        json!([
            cube("a", [1.0; 3], [0.0, 1.5, 0.0]),
            cube("b", [0.2; 3], [0.0, 2.6, 0.0]),
        ]),
    );
    let j = check(&d, &[&f]);
    assert_eq!(failed(&j), ["materials", "floating", "ground"], "{j}");
    assert_eq!(entry(&j, "ground")["value"], 1.0);
    assert!(entry(&j, "floating")["fix"]
        .as_str()
        .unwrap()
        .contains("'b'"));
    // The suggested move holds it up.
    let fix = entry(&j, "floating")["fix"].as_str().unwrap();
    let cmds: Vec<Value> = fix
        .match_indices("{\"op\"")
        .map(|(i, _)| {
            serde_json::Deserializer::from_str(&fix[i..])
                .into_iter::<Value>()
                .next()
                .unwrap()
                .unwrap()
        })
        .collect();
    std::fs::write(d.join("fix.json"), json!(cmds).to_string()).unwrap();
    let r = mf(&d, &["apply", "fix.json", "--in", &f, "-o", "a2.glb"]);
    assert_eq!(r.code, 0, "{}", r.out);
    assert_eq!(entry(&check(&d, &["a2.glb"]), "floating")["ok"], true);
    // Open and inside out.
    let mut cmds = vec![cube("a", [1.0; 3], [0.0, 0.5, 0.0])];
    cmds.extend(finish("a"));
    let mut open = cmds.clone();
    open.push(json!({"op":"select","object":"a","select":{"faces_facing":[0,1,0]}}));
    open.push(json!({"op":"delete_faces","object":"a"}));
    assert_eq!(
        failed(&check(&d, &[&build(&d, "open", json!(open))])),
        ["open_surfaces"]
    );
    // ... which a double-sided material allows.
    open.push(json!({"op":"set_material","object":"a","name":"wood","double_sided":true}));
    assert!(failed(&check(&d, &[&build(&d, "sheet", json!(open))])).is_empty());
    let mut inside = cmds.clone();
    inside.push(json!({"op":"flip_normals","object":"a","target":"object"}));
    assert_eq!(
        failed(&check(&d, &[&build(&d, "inside", json!(inside))])),
        ["inside_out"]
    );
    // Limits.
    let f = build(&d, "ok", json!(cmds));
    let j = check(&d, &[&f, "--max-triangles", "5", "--max-bytes", "100"]);
    assert_eq!(failed(&j), ["triangles", "file_size"]);
    assert_eq!(
        (&j["budget"], &entry(&j, "triangles")["limit"]),
        (&json!("custom"), &json!(5))
    );
    // Two materials on an animal.
    let mut two = cmds.clone();
    two.push(json!({"op":"set_material","object":"a","name":"red","color":[1,0,0],"faces":[0]}));
    let f = build(&d, "two", json!(two));
    assert_eq!(
        failed(&check(&d, &[&f, "--budget", "animal"])),
        ["material_count"]
    );
    assert!(failed(&check(&d, &[&f, "--budget", "vehicle"])).is_empty());
}

#[test]
fn check_reads_skins_and_bad_files() {
    let d = tmp("skin");
    let mut sk = Skeleton::new();
    for i in 0..5u16 {
        sk.add_bone(&format!("j{i}"), i.checked_sub(1), MAT4_IDENTITY)
            .unwrap();
    }
    let make = |w: &[(u16, f32)]| {
        let p = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        let mut m = Mesh::from_triangles(&p, &[0, 2, 1, 0, 1, 3, 1, 2, 3, 0, 3, 2]).unwrap();
        let mut sw = SkinWeights::new(4);
        for v in 0..4 {
            let i: Vec<Influence> = w
                .iter()
                .map(|&(bone, weight)| Influence { bone, weight })
                .collect();
            sw.set(v, &i).unwrap();
        }
        m.set_skin_weights(sw).unwrap();
        let mut s = Scene::new();
        let k = s.add_skeleton(sk.clone());
        s.add_object("a", m, Some(k));
        let o = gltf::ExportOptions {
            max_influences: 8,
            ..Default::default()
        };
        gltf::export_glb_with(&s, &o).unwrap()
    };
    let ids = |j: &Value| -> Vec<String> {
        failed(j)
            .iter()
            .filter(|f| f.starts_with("skin"))
            .map(|s| s.to_string())
            .collect()
    };
    std::fs::write(d.join("good.glb"), make(&[(0, 0.5), (1, 0.5)])).unwrap();
    let j = check(&d, &["good.glb", "--budget", "animal"]);
    assert_eq!(
        (ids(&j).len(), &entry(&j, "skin_influences")["value"]),
        (0, &json!(2))
    );
    std::fs::write(
        d.join("five.glb"),
        make(&[(0, 0.2), (1, 0.2), (2, 0.2), (3, 0.2), (4, 0.2)]),
    )
    .unwrap();
    assert_eq!(ids(&check(&d, &["five.glb"])), ["skin_influences"]);

    // Weights that do not sum to 1: halve them in the file.
    let mut b = make(&[(0, 1.0)]);
    let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
    let j: Value = serde_json::from_slice(&b[20..20 + n]).unwrap();
    let a = &j["meshes"][0]["primitives"][0]["attributes"]["WEIGHTS_0"];
    let a = &j["accessors"][a.as_u64().unwrap() as usize];
    let v = &j["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
    let at = 28
        + n
        + (v["byteOffset"].as_u64().unwrap_or(0) + a["byteOffset"].as_u64().unwrap_or(0)) as usize;
    let one: &[u8] = match a["componentType"].as_u64().unwrap() {
        5126 => &[0, 0, 0, 63],
        5123 => &[0, 128],
        _ => &[128],
    };
    let step = v["byteStride"]
        .as_u64()
        .map_or(one.len() * 4, |s| s as usize);
    for k in 0..a["count"].as_u64().unwrap() as usize {
        b[at + k * step..][..one.len()].copy_from_slice(one);
    }
    std::fs::write(d.join("half.glb"), b).unwrap();
    assert_eq!(ids(&check(&d, &["half.glb"])), ["skin_weights"]);

    // Exit 1: not readable; 2: usage.
    std::fs::write(d.join("junk.glb"), b"not a glb").unwrap();
    for f in ["junk.glb", "none.glb", "none.mfs"] {
        let r = mf(&d, &["check", f]);
        assert_eq!(r.code, 1, "{f}: {}", r.out);
        assert_eq!(r.json()["ok"], false);
        assert!(r.json()["error"]["message"].is_string());
    }
    assert_eq!(mf(&d, &["check", "good.glb", "--budget", "boat"]).code, 2);
    assert_eq!(mf(&d, &["check"]).code, 2);
    // --schema is the document itself.
    let r = mf(&d, &["check", "--schema"]);
    assert_eq!(
        (r.code, r.json()),
        (0, serde_json::from_str(SCHEMA).unwrap())
    );
}

fn load(d: &Path, name: &str, px: &[u8], w: u32, h: u32) -> Value {
    let mut raw = Vec::new();
    for row in px.chunks_exact(w as usize * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |ty: &[u8; 4], data: &[u8]| {
        let body = [&ty[..], data].concat();
        let mut crc = !0u32;
        for &x in &body {
            crc ^= u32::from(x);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
            }
        }
        b.extend_from_slice(&(data.len() as u32).to_be_bytes());
        b.extend_from_slice(&body);
        b.extend_from_slice(&(!crc).to_be_bytes());
    };
    let head = [&w.to_be_bytes()[..], &h.to_be_bytes()[..], &[8, 6, 0, 0, 0]].concat();
    chunk(b"IHDR", &head);
    chunk(
        b"IDAT",
        &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6),
    );
    chunk(b"IEND", &[]);
    std::fs::write(d.join(name), b).unwrap();
    json!({"op":"load_image","name":name,"path":name})
}

#[test]
fn check_reads_textures() {
    let d = tmp("tex");
    let big = load(&d, "big.png", &vec![200; 1025 * 4], 1025, 1);
    let mut cmds = vec![cube("a", [1.0; 3], [0.0, 0.5, 0.0]), big];
    cmds.extend(finish("a"));
    cmds.push(json!({"op":"set_material","object":"a","name":"wood","base_color_texture":{"image":"big.png"}}));
    let f = build(&d, "big", json!(cmds));
    let j = check(&d, &[&f]);
    assert_eq!(failed(&j), ["texture_size"], "{j}");
    assert_eq!(entry(&j, "texture_size")["value"], 1025);
    // Broken pixels behind a good header: check fails, the preview says so.
    let mut b = std::fs::read(d.join("big.png")).unwrap();
    let n = b.len();
    b.truncate(n - 30);
    std::fs::write(d.join("big.png"), &b).unwrap();
    let f = build(&d, "broken", json!(cmds));
    let j = check(&d, &[&f, "--max-texture", "2048"]);
    assert_eq!(failed(&j), ["textures_readable"], "{j}");
    let r = mf(&d, &["preview", &f, "-o", "p.png", "--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let w = r.json()["warnings"][0].as_str().unwrap().to_string();
    assert!(w.contains("is not drawn"), "{w}");
    assert!(r.err.contains("is not drawn"), "{}", r.err);
}

#[test]
fn preview_draws_the_texture_of_a_glb_and_a_session() {
    let d = tmp("draw");
    // Left half red, right half green.
    let mut px = Vec::new();
    for _ in 0..8 {
        for x in 0..8 {
            px.extend_from_slice(if x < 4 {
                &[255, 0, 0, 255]
            } else {
                &[0, 255, 0, 255]
            });
        }
    }
    let cmds = json!([
        {"op":"create_primitive","kind":"grid","name":"g","size_x":1,"size_y":1},
        load(&d, "rg.png", &px, 8, 8),
        {"op":"set_material","object":"g","color":[1,1,1],"base_color_texture":{"image":"rg.png"}},
    ]);
    let f = build(&d, "g", cmds);
    assert_eq!(
        mf(&d, &["apply", "cmds.json", "--session", "g.mfs"]).code,
        0
    );
    for style in ["debug", "beauty"] {
        for (f, o) in [(f.as_str(), "1.png"), ("g.mfs", "2.png")] {
            let r = mf(
                &d,
                &[
                    "preview", f, "-o", o, "--views", "front", "--size", "128", "--style", style,
                    "--json",
                ],
            );
            assert_eq!(r.code, 0, "{}", r.err);
            assert!(r.json().get("warnings").is_none(), "{}", r.out);
            let img = png::decode(&std::fs::read(d.join(o)).unwrap()).unwrap();
            let at = |x: usize| {
                let i = (64 * img.width as usize + x) * img.channels as usize;
                [img.data[i], img.data[i + 1]]
            };
            let (l, r) = (at(40), at(88));
            assert!(l[0] > 0.4 && l[1] < 0.2, "{style} {o}: {l:?}");
            assert!(r[1] > 0.4 && r[0] < 0.2, "{style} {o}: {r:?}");
        }
    }
}

const ALL: [&str; 4] = ["NAME.glb", "NAME.json", "NAME.png", "NAME_far.glb"];

fn named(n: &str) -> Vec<String> {
    ALL.iter().map(|f| f.replace("NAME", n)).collect()
}

#[test]
fn make_writes_four_files_and_the_same_json() {
    let d = tmp("make");
    let r = mf(&d, &["make", r#"{"kind":"barrel"}"#, "-o", "out"]);
    let j = r.json();
    valid(&j, r.code);
    assert_eq!(r.code, 0, "{j}");
    assert_eq!(files(&d.join("out")), named("barrel"));
    let on_disk: Value =
        serde_json::from_slice(&std::fs::read(d.join("out/barrel.json")).unwrap()).unwrap();
    assert_eq!(on_disk, j);
    assert_eq!(j["files"]["glb"], "out/barrel.glb");
    let len = |f: &str| std::fs::metadata(d.join("out").join(f)).unwrap().len();
    assert_eq!(j["bytes"], len("barrel.glb"));
    assert_eq!(j["far"]["bytes"], len("barrel_far.glb"));
    // The far file holds what the reply says, with UVs and the materials.
    let far = check(&d, &["out/barrel_far.glb"]);
    assert_eq!(far["triangles"], j["far"]["triangles"]);
    assert!(j["far"]["triangles"].as_u64() <= j["far"]["target"].as_u64());
    assert_eq!(entry(&far, "materials")["value"], 0);
    // Alone, `check` agrees with `make` on everything but the far version.
    let near = check(&d, &["out/barrel.glb"]);
    for (a, b) in near["checks"]
        .as_array()
        .unwrap()
        .iter()
        .zip(j["checks"].as_array().unwrap())
    {
        assert!(a == b || a["id"] == "far_triangles", "{a} {b}");
    }
}

/// The JSON of a GLB.
fn glb_json(b: &[u8]) -> Value {
    let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&b[20..20 + n]).unwrap()
}

/// Both files have the same nodes: names, parents, places and roles.
fn same_nodes(near: &[u8], far: &[u8]) {
    let (a, b) = (glb_json(near), glb_json(far));
    assert_eq!(a["nodes"], b["nodes"]);
    assert_eq!(a["scenes"], b["scenes"]);
    assert_eq!(a["skins"][0]["joints"], b["skins"][0]["joints"]);
    let clips = |g: &Value| -> Vec<Value> {
        let list = g["animations"].as_array().unwrap().iter();
        list.map(|a| a["name"].clone()).collect()
    };
    assert_eq!(clips(&a), clips(&b));
}

/// The time limit is for a release build on a machine that has nothing else
/// to do. (`make_stops_at_its_limits` tests the limit.)
const SLOW: [&str; 2] = ["--max-seconds", "3600"];

/// An animal passes as it comes, with its own far version and creature.json,
/// which holds what the result does.
#[test]
fn make_builds_a_dog_and_its_creature_json() {
    let d = tmp("dog");
    let make =
        |recipe: &str, out: &str| mf(&d, &[&["make", recipe, "-o", out][..], &SLOW[..]].concat());
    let r = make(
        r##"{"kind":"dog","name":"rex","leg_length":0.3,"coat":"#3b2a22"}"##,
        "out",
    );
    let j = r.json();
    assert_eq!(r.code, 0, "{j}");
    valid(&j, r.code);
    assert_eq!(j["budget"], "animal");
    let mut all = named("rex");
    all.insert(0, "creature.json".into());
    assert_eq!(files(&d.join("out")), all);
    assert_eq!(j["files"]["creature"], "out/creature.json");
    let read = |f: &str| std::fs::read(d.join("out").join(f)).unwrap();
    let c: Value = serde_json::from_slice(&read("creature.json")).unwrap();
    assert_eq!(c, j["creature"]);
    assert_eq!(
        (&c["file"], &c["species"], &c["roles_version"]),
        (&json!("rex.glb"), &json!("dog"), &json!("1.0"))
    );
    assert_eq!(c["bytes"], read("rex.glb").len());
    assert_eq!(c["far"]["file"], "rex_far.glb");
    assert_eq!(c["far"]["bytes"], read("rex_far.glb").len());
    assert_eq!(c["clips"], json!(["idle", "walk"]));
    assert!(c["walk_speed_mps"].as_f64().unwrap() > 0.0);
    // Each role's joint is a node of both files, with its role.
    for f in ["rex.glb", "rex_far.glb"] {
        let b = read(f);
        let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
        let g: Value = serde_json::from_slice(&b[20..20 + n]).unwrap();
        for (role, node) in c["roles"].as_object().unwrap() {
            let mut nodes = g["nodes"].as_array().unwrap().iter();
            assert!(
                nodes.any(|n| n["name"] == *node && n["extras"]["role"] == json!(role)),
                "{f}: {role}"
            );
        }
        let clips = g["animations"].as_array().unwrap().iter();
        assert_eq!(
            clips.map(|a| a["name"].clone()).collect::<Vec<_>>(),
            ["idle", "walk"],
            "{f}"
        );
    }
    // The far version is the animal's own: what the op's NAME_far exports,
    // under the animal's name.
    let own = r##"[{"op":"animal","species":"dog","name":"rex","leg_length":0.3,"coat":"#3b2a22"},
        {"op":"export_glb","objects":["rex_far"],"include_hidden":true,"path":"own.glb"}]"##;
    let r = mf(&d, &["apply", "-e", own]);
    assert_eq!(r.code, 0, "{}", r.out);
    let (own, far) = (
        std::fs::read(d.join("own.glb")).unwrap(),
        read("rex_far.glb"),
    );
    let text = glb_json(&own).to_string().replace("rex_far", "rex");
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        glb_json(&far)
    );
    let bin = |b: &[u8]| {
        let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
        b[20 + n..].to_vec()
    };
    assert!(bin(&own) == bin(&far));
    same_nodes(&read("rex.glb"), &far);

    // By species, and by a kind of its own.
    for (recipe, out) in [
        (r#"{"kind":"animal","species":"cat","seed":4}"#, "animal"),
        (r#"{"kind":"fox"}"#, "fox"),
    ] {
        let r = make(recipe, out);
        assert_eq!(r.code, 0, "{recipe}: {}", r.out);
        valid(&r.json(), 0);
    }
    // A prop has no creature.json, and nothing to say about one.
    let r = make(r#"{"kind":"crate"}"#, "crate");
    assert_eq!(r.json()["files"]["creature"], Value::Null);
    assert!(!r.json()["warnings"].to_string().contains("creature.json"));
    assert_eq!(files(&d.join("crate")), named("crate"));
    // In the place of the dog, the dog's is left, and named.
    let old = read("creature.json");
    let r = make(r#"{"kind":"crate","name":"rex"}"#, "out");
    let j = r.json();
    assert_eq!((r.code, &j["files"]["creature"]), (0, &Value::Null), "{j}");
    let w = j["warnings"].to_string();
    assert!(w.contains("out/creature.json"), "{w}");
    assert!(read("creature.json") == old);
    let written: Value = serde_json::from_slice(&read("rex.json")).unwrap();
    assert_eq!(written["warnings"], j["warnings"]);
    // The result keeps to the schema without a walk, too.
    let recipe = r#"{"name":"stay","budget":"animal","commands":[{"op":"animal","name":"stay"},{"op":"delete_action","action":"walk"}]}"#;
    let j = make(recipe, "stay").json();
    valid(&j, 0);
    assert_eq!(j["creature"]["walk_speed_mps"], Value::Null);
}

/// A car and a dog in one recipe: all files, and well under 1 GB of memory.
#[test]
fn make_builds_a_car_and_a_dog_together() {
    let d = tmp("street");
    let recipe = r#"{"name":"street","budget":{"triangles":20000,"bytes":4000000},"commands":[{"op":"vehicle"},{"op":"animal"},{"op":"set_transform","object":"dog","translate":[2,0,0]}]}"#;
    let o = Command::new(env!("CARGO_BIN_EXE_meshforge"))
        .args([&["make", recipe, "-o", "out"][..], &SLOW[..]].concat())
        .env("MESHFORGE_REPORT_RSS", "1")
        .current_dir(&d)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    let j: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {err}"));
    valid(&j, o.status.code().unwrap());
    assert_eq!(j["ok"], true, "{j}");
    let mut all = named("street");
    all.insert(0, "creature.json".into());
    assert_eq!(files(&d.join("out")), all);
    let c = std::fs::read(d.join("out/creature.json")).unwrap();
    let c: Value = serde_json::from_slice(&c).unwrap();
    assert_eq!((&c, &c["file"]), (&j["creature"], &json!("street.glb")));
    if cfg!(target_os = "linux") {
        let peak = err.split_once("rss_peak_kib=").expect("peak memory").1;
        let peak: u64 = peak.split_whitespace().next().unwrap().parse().unwrap();
        println!("peak memory of a car and a dog: {} MB", peak / 1024);
        assert!(peak < 900 * 1024, "{peak} KiB");
    }
}

/// An animal placed by the recipe: both files have it there, creature.json
/// has its new size, and two animals have none.
#[test]
fn make_moves_an_animal_whole() {
    let d = tmp("moved-dog");
    let make = |more: &str, out: &str| {
        let recipe = format!(
            r#"{{"name":"rex","budget":"animal","commands":[{{"op":"animal","name":"rex"}}{more}]}}"#
        );
        let r = mf(&d, &[&["make", &recipe, "-o", out][..], &SLOW[..]].concat());
        let read = |f: &str| std::fs::read(d.join(out).join(f)).unwrap();
        (r.json(), read("rex.glb"), read("rex_far.glb"))
    };
    let (was, ..) = make("", "was");
    let (j, near, far) = make(
        r#",{"op":"set_transform","object":"rex","translate":[2,0,1],"rotate_deg":[0,90,0],"scale":2}"#,
        "moved",
    );
    valid(&j, 0);
    same_nodes(&near, &far);
    for k in ["height_m", "walk_speed_mps"] {
        let (a, b) = (&was["creature"][k], &j["creature"][k]);
        let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
        assert!((b - 2.0 * a).abs() < 1e-4, "{k}: {a} {b}");
    }
    assert_eq!(
        j["creature"]["far"]["triangles"],
        was["creature"]["far"]["triangles"]
    );
    let (j, near, far) = make(r#",{"op":"delete_action","action":"walk"}"#, "stay");
    valid(&j, 0);
    same_nodes(&near, &far);

    let (j, ..) = make(
        r#",{"op":"duplicate","object":"rex","name":"bo","translate":[1,0,0]}"#,
        "two",
    );
    assert_eq!(j["creature"], Value::Null, "{j}");
    assert!(j["warnings"].to_string().contains("2 animals"), "{j}");
    assert!(!d.join("two").join("creature.json").exists());
}

#[test]
fn make_exits_3_and_keeps_the_files_when_a_check_fails() {
    let d = tmp("make3");
    let r = mf(
        &d,
        &[
            "make",
            r#"{"kind":"barrel","name":"keg one","budget":{"triangles":50}}"#,
            "-o",
            "out",
        ],
    );
    let j = r.json();
    assert_eq!(r.code, 3, "{j}");
    valid(&j, r.code);
    assert_eq!(failed(&j), ["triangles"]);
    assert_eq!(files(&d.join("out")), named("keg_one"));
    // A far version that cannot get there: 120 boxes have no quarter.
    let mut c = vec![cube("box", [0.1; 3], [0.0, 0.05, 0.0])];
    c.extend(finish("box"));
    c.push(json!({"op":"array","object":"box","count":120,"offset":[0.2,0,0]}));
    let recipe = json!({"commands":c,"name":"box"}).to_string();
    let r = mf(&d, &["make", &recipe, "-o", "far"]);
    let j = r.json();
    valid(&j, r.code);
    assert_eq!((r.code, failed(&j)), (3, vec!["far_triangles"]), "{j}");
    assert_eq!(files(&d.join("far")), named("box"));
}

#[test]
fn make_leaves_nothing_behind_when_it_fails() {
    let d = tmp("make1");
    for (recipe, code) in [
        (r#"{"kind":"spaceship"}"#, 1),
        (r#"{"kind":"barrel","staves":"many"}"#, 1),
        (
            r#"{"commands":[{"op":"create_primitive","kind":"cube"},{"op":"extrud"}]}"#,
            1,
        ),
        (r#"{"commands":[]}"#, 1),
        (r#"{"kind":"barrel""#, 1),
        (r#"{"name":"x"}"#, 1),
        ("missing.json", 1),
    ] {
        let r = mf(&d, &["make", recipe, "-o", "out"]);
        assert_eq!(r.code, code, "{recipe}: {}", r.out);
        let j = r.json();
        assert_eq!(j["ok"], false);
        assert!(
            j["error"]["message"].is_string() && j["error"]["hint"].is_string(),
            "{j}"
        );
        assert!(
            !d.join("out").exists(),
            "{recipe}: {:?}",
            files(&d.join("out"))
        );
    }
    assert_eq!(mf(&d, &["make"]).code, 2);
    assert_eq!(mf(&d, &["make", "{}", "--nope"]).code, 2);
    // The last file cannot be written: the others go too, what was there stays.
    std::fs::create_dir_all(d.join("busy/barrel.json")).unwrap();
    std::fs::write(d.join("busy/keep.txt"), "x").unwrap();
    let r = mf(&d, &["make", r#"{"kind":"barrel"}"#, "-o", "busy"]);
    assert_eq!(r.code, 1, "{}", r.out);
    assert_eq!(files(&d.join("busy")), ["barrel.json", "keep.txt"]);
    // An unknown kind names the kinds and the way out.
    let r = mf(&d, &["make", r#"{"kind":"spaceship"}"#]);
    assert!(
        r.out.contains("barrel") && r.out.contains("commands"),
        "{}",
        r.out
    );
}

#[test]
fn make_reads_and_writes_no_file_a_recipe_names() {
    let d = tmp("files");
    load(&d, "real.png", &[255; 16], 2, 2);
    // A readable font or image is refused just the same.
    let gltf = json!({"asset":{"version":"2.0"},
        "images":[{"uri":"real.png"}],"textures":[{"source":0}],
        "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
        "buffers":[{"byteLength":60,"uri":"data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAAAAAAAAAAAAAAAIA/AAAAAAAAAAAAAIA/"}],
        "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":24}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1},"material":0}]}],
        "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0});
    let gltf = b64(gltf.to_string().as_bytes());
    for (cmd, field) in [
        (
            json!({"op":"load_image","name":"a","path":"real.png"}),
            "path",
        ),
        (
            json!({"op":"load_image","name":"a","uri":"real.png"}),
            "uri",
        ),
        (
            json!({"op":"load_font","name":"a","path":"real.png"}),
            "path",
        ),
        (json!({"op":"import_gltf","name":"z","data":gltf}), "data"),
    ] {
        let r = mf(
            &d,
            &[
                "make",
                &json!({"commands":[cube("a", [1.0; 3], [0.0, 0.5, 0.0]), cmd]}).to_string(),
                "-o",
                "out",
            ],
        );
        let j = r.json();
        assert_eq!((r.code, &j["ok"]), (1, &json!(false)), "{j}");
        assert_eq!(
            (&j["error"]["code"], &j["error"]["field"]),
            (&json!("file_access"), &json!(field)),
            "{j}"
        );
        assert!(j["error"]["hint"].is_string());
        assert!(!d.join("out").exists());
    }
    // An export command is a mistake, wherever it is, and writes nothing.
    for (at, op) in [(0, "export_glb"), (1, "export_stl"), (2, "export_obj")] {
        let mut c = vec![
            cube("a", [1.0; 3], [0.0, 0.5, 0.0]),
            cube("b", [1.0; 3], [2.0, 0.5, 0.0]),
        ];
        c.insert(at, json!({"op":op,"path":"stolen.glb"}));
        let r = mf(
            &d,
            &["make", &json!({"commands":c}).to_string(), "-o", "out"],
        );
        let j = r.json();
        assert_eq!(
            (r.code, &j["error"]["code"], &j["failed_index"]),
            (1, &json!("file_access"), &json!(at)),
            "{j}"
        );
        let m = j["error"]["message"].as_str().unwrap();
        assert!(m.contains(&format!("command {at} ({op})")), "{m}");
        assert_eq!(files(&d), ["real.png"]);
    }
    // Bytes are fine.
    let mut c = vec![
        cube("a", [1.0; 3], [0.0, 0.5, 0.0]),
        json!({"op":"load_image","name":"i","data":b64(&std::fs::read(d.join("real.png")).unwrap())}),
    ];
    c.extend(finish("a"));
    c.push(
        json!({"op":"set_material","object":"a","name":"wood","base_color_texture":{"image":"i"}}),
    );
    let r = mf(
        &d,
        &["make", &json!({"commands":c}).to_string(), "-o", "out"],
    );
    let j = r.json();
    valid(&j, r.code);
    assert_eq!(r.code, 0, "{j}");
    assert_eq!(files(&d), ["out", "real.png"]);
    // Not for an agent.
    let r = mf(
        &d,
        &[
            "make",
            "--agent",
            &json!({"commands":c}).to_string(),
            "-o",
            "no",
        ],
    );
    let j = r.json();
    assert_eq!(
        (r.code, &j["error"]["code"], &j["error"]["field"]),
        (1, &json!("raw_data"), &json!("data")),
        "{j}"
    );
    assert_eq!(j["failed_index"], 1);
    assert_eq!(files(&d), ["out", "real.png"]);
}

/// `--agent` makes the same files and the same result.
#[test]
fn make_for_an_agent() {
    let d = tmp("agent");
    for (recipe, code) in [
        (r#"{"kind":"barrel","budget":"prop"}"#, 0),
        (
            r#"{"name":"barrel","commands":[{"op":"create_primitive","kind":"cube"}]}"#,
            3,
        ),
    ] {
        let run = |more: &[&str]| {
            let r = mf(&d, &[&["make", recipe, "-o", "out"], more].concat());
            assert_eq!(r.code, code, "{}", r.out);
            valid(&r.json(), code);
            (r.json(), std::fs::read(d.join("out/barrel.glb")).unwrap())
        };
        assert!(run(&[]) == run(&["--agent"]), "{recipe}");
    }
    let r = mf(
        &d,
        &[
            "make",
            "--agent",
            r#"{"kind":"barrel","budget":{"triangles":9000}}"#,
            "-o",
            "no",
        ],
    );
    assert_eq!((r.code, &r.json()["error"]["field"]), (1, &json!("budget")));
    // Neither text of a refused size names a limit to raise.
    let sphere = json!([{"op":"create_primitive","kind":"uv_sphere","segments":2000,"rings":2000}]);
    let under_array = json!([{"op":"create_primitive","kind":"cube","name":"a"},
        {"op":"set_modifiers","object":"a","modifiers":[{"type":"array","count":300,"offset":[2,0,0]}]},
        {"op":"subdivide","object":"a","levels":4}]);
    let both = [&[][..], &["--agent"]];
    for (commands, more) in [&sphere, &under_array].iter().flat_map(|c| both.map(|m| (*c, m))) {
        let r = run_make(&d, &json!({ "commands": commands }), more);
        assert_eq!(
            (r.code, &r.json()["error"]["code"]),
            (1, &json!("budget_exceeded"))
        );
        for w in ["set_limits", "max_faces", "max-faces"] {
            assert!(!r.out.contains(w) && !r.err.contains(w), "{w}: {}", r.out);
        }
    }
    assert!(!d.join("no").exists());
}

fn b64(b: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    b.chunks(3)
        .flat_map(|c| {
            let n = c.iter().fold(0u32, |n, &x| n << 8 | u32::from(x)) << (8 * (3 - c.len()));
            (0..4).map(move |i| match i <= c.len() {
                true => A[(n >> (18 - 6 * i) & 63) as usize] as char,
                false => '=',
            })
        })
        .collect()
}

#[test]
fn make_seeds_and_every_kind() {
    let d = tmp("kinds");
    let kinds = meshforge::command::schema::op_spec("asset")
        .and_then(|o| o.fields.iter().find(|f| f.name == "kind"))
        .map(|f| f.enum_values)
        .expect("asset kinds");
    let mut bad = Vec::new();
    for k in kinds {
        let r = mf(
            &d,
            &["make", &json!({"kind":k,"seed":3}).to_string(), "-o", k],
        );
        let j = r.json();
        if r.code == 0 || r.code == 3 {
            valid(&j, r.code);
        }
        println!("{k}: {} {} far {}", j["triangles"], j["bytes"], j["far"]);
        if r.code != 0 {
            bad.push(format!("{k}: exit {} {} {}", r.code, j["failed"], r.out));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    let tree = |seed: u32, o: &str| {
        let r = mf(
            &d,
            &[
                "make",
                &json!({"kind":"tree","seed":seed}).to_string(),
                "-o",
                o,
            ],
        );
        assert_eq!(r.code, 0, "{}", r.out);
        std::fs::read(d.join(o).join("tree.glb")).unwrap()
    };
    let a = tree(1, "s1");
    assert!(a == tree(1, "s2") && a != tree(2, "s3"));
}

#[test]
fn the_documented_schema_and_examples_are_real() {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/cli.md");
    let Ok(t) = std::fs::read_to_string(docs) else {
        return; // a packaged crate has no docs
    };
    let block = |mark: &str| -> Value {
        let s = t
            .split(&format!("<!-- {mark} -->"))
            .nth(1)
            .unwrap_or_else(|| panic!("{mark}"));
        let s = s
            .split("```json\n")
            .nth(1)
            .unwrap()
            .split("```")
            .next()
            .unwrap();
        serde_json::from_str(s).unwrap()
    };
    assert_eq!(
        block("check-schema"),
        serde_json::from_str::<Value>(SCHEMA).unwrap()
    );
    let d = tmp("docs");
    for (mark, recipe, code) in [
        ("make-pass", r#"{"kind":"barrel"}"#, 0),
        (
            "make-fail",
            r#"{"name":"lamp","commands":[{"op":"asset","kind":"lamp_post","name":"lamp"},{"op":"create_primitive","kind":"uv_sphere","name":"moth","radius":0.03,"center":[0.5,2.6,0]}]}"#,
            3,
        ),
    ] {
        assert!(t.contains(recipe), "{recipe}");
        let r = mf(&d, &["make", recipe, "-o", "out"]);
        assert_eq!(r.code, code, "{}", r.out);
        println!("{mark}: {}", r.out);
        assert_eq!(
            block(mark),
            r.json(),
            "{mark}: docs/cli.md is not the real output"
        );
    }
}

fn run_make(d: &Path, recipe: &Value, more: &[&str]) -> Run {
    std::fs::write(d.join("r.json"), recipe.to_string()).unwrap();
    mf(d, &[&["make", "r.json", "-o", "out"], more].concat())
}

/// The recipes Lindii's builder sends.
#[test]
fn make_builds_the_builders_recipes() {
    let d = tmp("builder");
    for (name, recipe) in [
        ("car", include_str!("recipes/car.json")),
        ("animal", include_str!("recipes/animal.json")),
    ] {
        let r = run_make(&d, &serde_json::from_str(recipe).unwrap(), &[]);
        assert_eq!(r.code, 0, "{name}: {}", r.out);
        valid(&r.json(), 0);
    }
}

#[test]
fn make_stops_at_its_limits() {
    let d = tmp("limits");
    // Forty boxes, each with a 4096 texture of its own.
    let mut c = Vec::new();
    for i in 0..40 {
        let n = format!("b{i}");
        c.push(json!({"op":"create_primitive","kind":"cube","name":n,"size":0.5,"center":[i, 0.25, 0]}));
        c.push(json!({"op":"generate_texture","name":n,"preset":"wood","size":4096,"object":n}));
    }
    let r = run_make(&d, &json!({"commands": c}), &[]);
    assert_eq!(
        (r.code, &r.json()["error"]["code"]),
        (1, &json!("too_much_work")),
        "{}",
        r.out
    );
    assert_eq!(r.json()["failed_index"], 5);
    // Out of time: nothing written, and the usual error. A minute is what
    // it has if nothing is said.
    let help = mf(&d, &["make", "--help"]).out;
    let (_, about) = help.split_once("--max-seconds").expect("in the help");
    assert!(about.contains("[default: 60]"), "{help}");
    let slow = json!({"commands": [
        {"op":"create_primitive","kind":"uv_sphere","name":"a","segments":300,"rings":300},
        {"op":"generate_texture","preset":"wood","size":4096,"object":"a"}]});
    let r = run_make(&d, &slow, &["--max-seconds", "1"]);
    assert_eq!(
        (r.code, &r.json()["error"]["code"]),
        (1, &json!("too_much_work")),
        "{}",
        r.out
    );
    assert_eq!(files(&d), ["r.json"]);
    // An old model stays as it was.
    assert_eq!(
        run_make(&d, &json!({"kind":"crate","name":"x"}), &[]).code,
        0
    );
    let old = std::fs::read(d.join("out/x.glb")).unwrap();
    std::fs::remove_file(d.join("out/x.png")).unwrap();
    std::fs::create_dir(d.join("out/x.png")).unwrap();
    assert_eq!(
        run_make(&d, &json!({"kind":"barrel","name":"x"}), &[]).code,
        1
    );
    assert_eq!(std::fs::read(d.join("out/x.glb")).unwrap(), old);
    assert_eq!(files(&d.join("out")).len(), 4);
}

/// Within every limit known beforehand, but not within 900 MB: two spheres
/// of 193,600 faces, kept as they were at every step, and a big light bake.
fn hungry() -> Value {
    let mut c = Vec::new();
    for n in ["a", "b"] {
        c.push(json!({"op":"create_primitive","kind":"uv_sphere","name":n,"radius":0.5,"segments":440,"rings":440,"center":[0,0.5,0]}));
    }
    for i in 0..11 {
        for n in ["a", "b"] {
            c.push(json!({"op":"transform","object":n,"target":"object","translate":[0,0.001,0]}));
            c.push(json!({"op":"checkpoint","name":format!("{n}{i}")}));
        }
    }
    c.push(cube("c", [1.0; 3], [3.0, 0.5, 0.0]));
    c.push(json!({"op":"uv_lightmap","object":"c"}));
    c.push(json!({"op":"bake_lightmap","objects":["c"],"size":2048,"samples":2,"bounces":1,"denoise":4,"lights":[{"type":"sun","direction":[0.3,0.5,-1]}]}));
    json!({ "commands": c })
}

/// Our message, not the end of the process by someone else.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "only Linux tells a process how much memory it has"
)]
fn make_for_an_agent_stops_at_900_mb() {
    let d = tmp("memory");
    let r = run_make(&d, &hungry(), &["--agent"]);
    let j = r.json();
    assert_eq!(
        (r.code, &j["error"]["code"]),
        (1, &json!("too_much_work")),
        "{j}"
    );
    let m = j["error"]["message"].as_str().unwrap();
    assert!(m.contains("900 MB of memory"), "{m}");
    let h = j["error"]["hint"].as_str().unwrap();
    assert!(h.contains("smaller images"), "{h}");
    assert_eq!(files(&d), ["r.json"]);
    // Text, too, and nothing on stdout.
    let r = run_make(&d, &hungry(), &["--agent", "--text"]);
    assert_eq!((r.code, &r.out[..]), (1, ""));
    assert!(
        r.err.contains("900 MB of memory") && r.err.contains("fix: "),
        "{}",
        r.err
    );
}

/// `make - --agent` as a tool runs it, with `kib` of address space.
fn walled(d: &Path, recipe: &Value, kib: u64) -> Run {
    let name = d.join("r.json");
    std::fs::write(&name, recipe.to_string()).unwrap();
    let o = Command::new("sh")
        .args([
            "-c",
            &format!("ulimit -v {kib} && exec \"$0\" make - --agent -o out"),
        ])
        .arg(env!("CARGO_BIN_EXE_meshforge"))
        .env("RAYON_NUM_THREADS", "4")
        .env("MALLOC_ARENA_MAX", "2")
        .stdin(std::fs::File::open(&name).unwrap())
        .current_dir(d)
        .output()
        .unwrap();
    Run {
        code: o.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

/// Where the system refuses memory before our limit, the process still ends
/// with an answer.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "only Linux enforces ulimit -v")]
fn make_for_an_agent_answers_when_memory_is_refused() {
    let d = tmp("wall");
    let images = json!({"commands": [cube("a", [1.0; 3], [0.0, 0.5, 0.0]),
        {"op":"generate_texture","name":"t","preset":"wood","size":2048,"object":"a"}]});
    for (what, recipe, kib) in [
        ("spheres", hungry(), 1 << 20),
        ("spheres", hungry(), 400 << 10),
        // Less than the 288 MB it uses: a build without a pool of threads has
        // room for it at 300.
        ("images", images, 240 << 10),
    ] {
        let r = walled(&d, &recipe, kib);
        assert_eq!(r.code, 1, "{what} {kib}: {}\n{}", r.out, r.err);
        let j = r.json();
        assert_eq!(j["error"]["code"], "too_much_work", "{what} {kib}: {j}");
        let m = j["error"]["message"].as_str().unwrap();
        assert!(m.contains("memory"), "{m}");
        assert!(!j["error"]["hint"].as_str().unwrap().is_empty());
        assert_eq!(files(&d), ["r.json"], "{what} {kib}");
    }
    // Models as they are asked for have room.
    for k in ["barrel", "tree", "car", "dog", "cat", "fox"] {
        let r = walled(&d, &json!({ "kind": k }), 1 << 20);
        assert_eq!(r.code, 0, "{k}: {}\n{}", r.out, r.err);
        valid(&r.json(), 0);
    }
}

/// The main thread's stack only takes the arguments and gives the answer.
/// Where it cannot grow the process dies without a word, so the work must
/// not need more of it than the refusal of a recipe does.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "ulimit -s is Linux's")]
fn make_for_an_agent_does_not_need_the_main_stack() {
    let d = tmp("stack");
    let run = |kib: u32, recipe: &str| {
        let o = Command::new("sh")
            .args([
                "-c",
                &format!("ulimit -s {kib} && exec \"$0\" make \"$1\" --agent -o out"),
            ])
            .args([env!("CARGO_BIN_EXE_meshforge"), recipe])
            .current_dir(&d)
            .output()
            .unwrap();
        // A full stack has a reply too, `internal`: not the one that is meant.
        let answered = serde_json::from_slice::<Value>(&o.stdout)
            .is_ok_and(|j| j["error"]["code"] != "internal");
        (o.status.code().filter(|_| answered), o)
    };
    let least = (128..4096)
        .step_by(8)
        .find(|&kib| run(kib, r#"{"kind":"nothing"}"#).0 == Some(1))
        .expect("a stack that will do");
    println!("a refusal takes {least} KiB of stack");
    // Where the stack starts is random: two runs do not need quite the same.
    let kib = least + 16;
    for kind in ["chair", "dog"] {
        let (code, o) = run(kib, &json!({ "kind": kind }).to_string());
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(code, Some(0), "{kind}, {kib} KiB: {:?} {err}", o.status);
    }
}

/// Big, but within the limits known beforehand: made, and failed by its
/// budget. How long that takes is the machine's affair.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimization")]
fn make_builds_big_models() {
    let d = tmp("big");
    let sphere = json!({"commands": [
        {"op":"create_primitive","kind":"uv_sphere","name":"a","radius":0.5,"segments":400,"rings":300,"center":[0,0.5,0]},
        {"op":"set_material","object":"a","name":"red","color":[1,0,0]}]});
    // Sixteen thousand boxes, wound inwards.
    let cubes = json!({"commands": [
        {"op":"create_primitive","kind":"cube","name":"a","size":0.5,"center":[0,0.25,0]},
        {"op":"set_material","object":"a","name":"red","color":[1,0,0]},
        {"op":"flip_normals","object":"a","target":"object"},
        {"op":"array","object":"a","count":100,"offset":[1,0,0]},
        {"op":"array","object":"a","count":160,"offset":[0,0,1]}]});
    for (name, recipe, bad) in [
        ("sphere", sphere, "triangles"),
        ("cubes", cubes, "inside_out"),
    ] {
        let t = std::time::Instant::now();
        let r = run_make(&d, &recipe, &SLOW);
        println!("{name}: {:?}", t.elapsed());
        assert_eq!(r.code, 3, "{name}: {}", r.out);
        assert!(failed(&r.json()).contains(&bad), "{name}: {}", r.out);
    }
}
