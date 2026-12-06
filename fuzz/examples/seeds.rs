//! Writes seed corpora and the command dictionary for the fuzz targets:
//!
//! * `corpus/command_batch/`: every JSON example in docs/command-api.md
//!   (whole blocks, and each command of an array on its own);
//! * `dicts/command_batch.dict`: the op names, keys and string values seen
//!   in those examples, as libFuzzer dictionary entries;
//! * `corpus/text/`: the generated TrueType fixtures (plain, hostile and
//!   CFF) behind a few option/text prefixes.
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
}
