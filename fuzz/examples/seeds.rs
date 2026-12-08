//! Writes seed corpora and the command dictionary for the fuzz targets:
//!
//! * `corpus/command_batch/`: every JSON example in docs/command-api.md
//!   (whole blocks, and each command of an array on its own);
//! * `dicts/command_batch.dict`: the op names, keys and string values seen
//!   in those examples, as libFuzzer dictionary entries;
//! * `corpus/png/`: the PNG groom maps inlined in docs/command-api.md;
//! * `corpus/text/`: the generated TrueType fixtures (plain, hostile and
//!   CFF) behind a few option/text prefixes;
//! * `corpus/<target>/`: every past crash input kept in `regressions/<target>/`
//!   (committed; replay one with `cargo fuzz run <target> regressions/<target>/<file>`).
//!
//! Run from `fuzz/`: `cargo run --example seeds` (any toolchain).

use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;

fn walk(v: &Value, words: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                words.insert(format!("\"{k}\":"));
                walk(x, words);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| walk(x, words)),
        Value::String(s) if s.len() < 24 => {
            words.insert(format!("\"{s}\""));
        }
        _ => {}
    }
}

fn main() {
    let docs = fs::read_to_string("../docs/command-api.md").expect("run from fuzz/");
    let dir = "corpus/command_batch";
    fs::create_dir_all(dir).unwrap();
    fs::create_dir_all("dicts").unwrap();
    let mut words = BTreeSet::new();
    let mut n = 0;
    let mut write = |s: &str| {
        fs::write(format!("{dir}/doc{n:03}.json"), s).unwrap();
        n += 1;
    };
    for block in docs.split("```json").skip(1) {
        let body = block.split("```").next().unwrap_or("").trim();
        let Ok(v) = serde_json::from_str::<Value>(body) else {
            continue;
        };
        walk(&v, &mut words);
        write(&v.to_string());
        if let Value::Array(a) = &v {
            for c in a {
                write(&c.to_string());
            }
        }
    }
    // Inline examples in backticks: `{"op":...}`.
    for part in docs.split('`') {
        if part.starts_with("{\"op\"") {
            if let Ok(v) = serde_json::from_str::<Value>(part) {
                walk(&v, &mut words);
                write(&v.to_string());
            }
        }
    }
    // Textures: real image bytes (the docs' base64 is a placeholder), then
    // texture maps and vertex colours on them.
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let tex = format!(
        r#"[{{"op":"create_primitive","kind":"cube","name":"c"}},{{"op":"load_image","name":"a","data":"{png}"}},{{"op":"load_image","name":"u","uri":"t/u.jpg"}},{{"op":"set_material","object":"c","name":"m","base_color_texture":{{"image":"a","scale":[2,2],"rotation_deg":30,"wrap_u":"clamp"}},"normal_texture":{{"image":"a","strength":0.5}},"emissive_texture":{{"image":"u"}},"alpha_mode":"mask","double_sided":true}},{{"op":"paint_vertex_colors","object":"c","gradient":{{"colors":[[0,0,0],[1,1,1]],"from":[0,0,0],"to":[0,1,0]}}}},{{"op":"subdivide","object":"c","levels":1}},{{"op":"export_glb"}}]"#
    );
    walk(&serde_json::from_str::<Value>(&tex).unwrap(), &mut words);
    write(&tex);
    // generate_texture: a preset, a recipe, a triplanar bake and a bad
    // recipe, fuzz-sized (size <= 64, as command_batch requires).
    for t in [
        r##"[{"op":"create_primitive","kind":"cube","name":"c"},{"op":"generate_texture","preset":"stone","size":32,"seed":3,"object":"c","uv_scale":[2,2]},{"op":"export_glb"}]"##,
        r##"[{"op":"generate_texture","name":"cells","size":32,"recipe":{"seed":7,"tileable":true,"fields":[{"name":"n","layers":[{"pattern":{"type":"noise","scale":4,"detail":3}},{"pattern":{"type":"voronoi","scale":5,"metric":"manhattan"},"blend":"overlay","opacity":0.5}]},{"name":"w","layers":[{"pattern":{"type":"wave","kind":"rings","scale":3}}]}],"base_color":[{"field":"n","ramp":[{"pos":0,"color":"#202020"},{"pos":1,"color":"#e0c080"}]}],"roughness":{"field":"w"},"height":{"field":"n","depth":0.01},"normal":{},"ao":{"radius":0.05,"directions":4,"steps":4},"wear":{"amount":0.3}}}]"##,
        r##"[{"op":"create_primitive","kind":"cube","name":"c"},{"op":"uv_unwrap","object":"c"},{"op":"generate_texture","preset":"brick","size":32,"object":"c","projection":"triplanar","scale":0.5,"sharpness":8}]"##,
        r##"[{"op":"generate_texture","size":16,"recipe":{"fields":[{"name":"a","layers":[{"pattern":{"type":"field","name":"a"}}]}],"height":{"field":"missing"},"ao":{"directions":99}}}]"##,
    ] {
        walk(&serde_json::from_str::<Value>(t).unwrap(), &mut words);
        write(t);
    }
    // import_bytes: a textured GLB, and the same as .gltf with a broken
    // data-URI image added (the per-image error path).
    let dir_ib = "corpus/import_bytes";
    fs::create_dir_all(dir_ib).unwrap();
    {
        use meshforge::io::gltf::{export_glb_with, ExportOptions, Image, Material, TextureRef};
        let png_bytes = [
            0x89u8, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0,
            1, 0, 0, 0, 1, 8, 6, 0, 0, 0,
        ];
        let mut cube = meshforge::Mesh::cube(1.0);
        let n = cube.face_slots();
        let _ = cube.set_attr(
            meshforge::AttrDomain::Face,
            meshforge::attr::MATERIAL,
            meshforge::AttrData::I32(vec![0; n]),
        );
        let glb = export_glb_with(
            &meshforge::Scene::from_mesh("c", cube),
            &ExportOptions {
                materials: vec![Material {
                    name: "m".into(),
                    base_color_texture: Some(TextureRef::new(0)),
                    ..Default::default()
                }],
                images: vec![Image::embedded("a", png_bytes.to_vec())],
                ..Default::default()
            },
        )
        .unwrap();
        fs::write(format!("{dir_ib}/textured.glb"), &glb).unwrap();
        let jl = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let mut doc: Value = serde_json::from_slice(&glb[20..20 + jl]).unwrap();
        doc["images"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"uri": "data:image/png,abc"}));
        fs::write(format!("{dir_ib}/bad-image.gltf"), doc.to_string()).unwrap();
    }
    // png: the docs' inline groom maps (2 x 1 grey, 1 x 1 RGB flow).
    let dir_png = "corpus/png";
    fs::create_dir_all(dir_png).unwrap();
    fs::write(format!("{dir_png}/grey.png"), [137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1, 8, 0, 0, 0, 0, 209, 73, 32, 86, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 112, 248, 15, 0, 1, 130, 1, 64, 58, 72, 160, 180, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130]).unwrap();
    fs::write(format!("{dir_png}/flow.png"), [137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 218, 99, 248, 223, 208, 0, 0, 4, 129, 2, 0, 187, 169, 156, 92, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130]).unwrap();
    let dict: String = words
        .iter()
        .map(|w| {
            let esc: String = w
                .bytes()
                .map(|c| match c {
                    b'"' | b'\\' => format!("\\{}", c as char),
                    0x20..=0x7e => (c as char).to_string(),
                    _ => format!("\\x{c:02X}"),
                })
                .collect();
            format!("\"{esc}\"\n")
        })
        .collect();
    fs::write("dicts/command_batch.dict", dict).unwrap();
    println!("command_batch: {n} seeds, {} dictionary words", words.len());

    let dir = "corpus/text";
    fs::create_dir_all(dir).unwrap();
    let fonts = [
        ("font", meshforge::text::fixture::font()),
        ("stress", meshforge::text::fixture::stress_font()),
        ("cff", meshforge::text::fixture::cff_font()),
    ];
    // flags, size, depth, (letter spacing), (bevel), bevel_segments,
    // curve_segments, then the text length and text (see text.rs).
    let prefixes: [&[u8]; 4] = [
        &[0x00, 8, 4, 1, 7, 4, b'O', b'H', b'I', b'O'],
        &[0xc0, 8, 4, 8, 2, 7, 4, b'H', b'O', b'I', b'O'],
        &[0x20, 8, 4, 1, 23, 5, b'O', 0x80, b'H', b'I', b'g'],
        &[0x80, 16, 8, 1, 3, 3, b'I', b'O', b'H'],
    ];
    let mut k = 0;
    for (name, f) in &fonts {
        for p in prefixes {
            let mut v = p.to_vec();
            v.extend_from_slice(f);
            fs::write(format!("{dir}/{name}{k}"), v).unwrap();
            k += 1;
        }
    }
    println!("text: {k} seeds");

    // uv_unwrap: one twisted pentagon (polygon-soup path, Auto charts,
    // near-default options) that reaches the single-face fallback
    // (`flatten_single_face`); meshforge's
    // `uv::tests::single_face_fallback_warns_and_stays_finite` is the same
    // face and options.
    let dir = "corpus/uv_unwrap";
    fs::create_dir_all(dir).unwrap();
    // Flags (polygon soup), 5 vertices, their grid coordinates.
    let mut v: Vec<u8> = vec![1, 2, 0];
    v.extend_from_slice(&[13, 12, 14, 5, 8, 12, 5, 4, 0, 12, 14, 9, 1, 7, 10]);
    // One face of 5 corners: 0, 1, 2, 3, 4.
    v.extend_from_slice(&[0, 0, 2, 0, 0, 0, 1, 0, 2, 0, 3, 0, 4, 0]);
    // Auto, no seams, deviation 11.25, 12 ARAP, margin 0.0125, arbitrary
    // rotation, angle limit 67.5, area weight 0.
    v.extend_from_slice(&[0, 0, 0, 0, 2, 12, 0, 1, 2, 0, 6, 0]);
    fs::write(format!("{dir}/single-face-fallback"), v).unwrap();
    println!("uv_unwrap: 1 seed");

    // Past crash inputs seed the corpus of their target.
    match copy_regressions("regressions", "corpus") {
        Ok(r) => println!("regressions: {r} seeds"),
        Err(e) => {
            eprintln!("seeds: {e}");
            std::process::exit(1);
        }
    }
}

/// Dotfiles and README files are notes, not inputs.
fn is_note(name: &str) -> bool {
    name.starts_with('.') || name.starts_with("README")
}

/// Copies `regressions/<target>/<file>` to `corpus/<target>/<file>`.
/// Anything else (a stray file at the top, a nested folder, a broken
/// symlink) is an error, not silently dropped.
fn copy_regressions(src: &str, dst: &str) -> Result<usize, String> {
    let rd = match fs::read_dir(src) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(format!("{src}: {e}")),
    };
    let mut r = 0;
    for t in rd {
        let t = t.map_err(|e| format!("{src}: {e}"))?;
        let name = t.file_name().to_string_lossy().into_owned();
        if is_note(&name) {
            continue;
        }
        let path = t.path();
        let md = fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !md.is_dir() {
            return Err(format!("{}: expected a folder per fuzz target", path.display()));
        }
        let out = format!("{dst}/{name}");
        fs::create_dir_all(&out).map_err(|e| format!("{out}: {e}"))?;
        for f in fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))? {
            let f = f.map_err(|e| format!("{}: {e}", path.display()))?;
            let fname = f.file_name().to_string_lossy().into_owned();
            if is_note(&fname) {
                continue;
            }
            let fp = f.path();
            let md = fs::metadata(&fp).map_err(|e| format!("{}: {e} (broken symlink?)", fp.display()))?;
            if !md.is_file() {
                return Err(format!("{}: expected a file (nested folders are not read)", fp.display()));
            }
            fs::copy(&fp, format!("{out}/{fname}")).map_err(|e| format!("{}: {e}", fp.display()))?;
            r += 1;
        }
    }
    Ok(r)
}
