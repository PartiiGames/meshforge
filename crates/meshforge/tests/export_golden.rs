//! The default glTF export of an object no shading command touched must not
//! change: a curved mesh with UV seams and UVs, exported with the default
//! normals, writes the BIN chunk origin/main wrote before the shading
//! commands landed (origin/main 81e79863, where the default was `auto` at
//! 30 degrees) and the same glTF JSON.
//!
//! The JSON chunk is compared as parsed JSON (keys sorted), not as bytes:
//! meshforge-cli turns on serde_json's `preserve_order`, and in a workspace
//! build that feature unification changes the key order of the written JSON
//! (on main too). The BIN chunk is compared byte for byte. Both hold in
//! every build, so the test runs in all of them. `MESHFORGE_PRINT_HASHES=1`
//! prints the hashes. Pins measured at origin/main 81e79863 with this file,
//! default-features and workspace builds alike (boat bx_cbyeyss2).
#![cfg(all(feature = "command", feature = "uv"))]

#[test]
fn default_export_is_unchanged() {
    // FNV-1a 64 of the BIN chunk's bytes, and of the JSON chunk written
    // back with sorted keys (serde_json's compact form).
    const WANT_BIN: u64 = 0x64c4_9dfe_72ac_b6d6;
    const WANT_JSON: u64 = 0x4b8b_9bb2_2cca_ddc5;
    let batch = r#"[{"op":"create_primitive","kind":"cylinder","name":"can","segments":24},{"op":"mark_seam","object":"can","select":{"edges":"border","of":{"tag":"top"}}},{"op":"subdivide","object":"can","levels":1},{"op":"uv_unwrap","object":"can"},{"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":20,"rings":10,"center":[3,0,0]},{"op":"export_glb","objects":["can","ball"]}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let results = v["results"].as_array().expect("batch results");
    let glb = results
        .last()
        .and_then(|r| r["glb_base64"].as_str())
        .expect("export reply");
    let bytes = b64_decode(glb);
    assert_eq!(&bytes[..4], b"glTF");
    let chunk = |at: usize| -> (&[u8], &[u8]) {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        (&bytes[at + 4..at + 8], &bytes[at + 8..at + 8 + len])
    };
    let (kind, json) = chunk(12);
    assert_eq!(kind, b"JSON");
    let (kind, bin) = chunk(20 + json.len());
    assert_eq!(kind, b"BIN\0");
    let doc: serde_json::Value = serde_json::from_slice(json).unwrap();
    let mut canon = String::new();
    write_sorted(&doc, &mut canon);
    let (hb, hj) = (fnv(bin), fnv(canon.as_bytes()));
    if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
        println!(
            "EXPORT_GOLDEN bin 0x{hb:016x} ({} bytes) json 0x{hj:016x} ({} bytes sorted)",
            bin.len(),
            canon.len()
        );
    }
    assert_eq!(hb, WANT_BIN, "default export BIN chunk changed: 0x{hb:016x}");
    assert_eq!(hj, WANT_JSON, "default export glTF JSON changed: 0x{hj:016x}");
}

fn fnv(b: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &x in b {
        h ^= x as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// Compact JSON with every object's keys sorted, whatever order the map
/// keeps them in.
fn write_sorted(v: &serde_json::Value, out: &mut String) {
    use serde_json::Value;
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                write_sorted(&m[k], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_sorted(x, out);
            }
            out.push(']');
        }
        x => out.push_str(&x.to_string()),
    }
}

fn b64_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| -> u32 {
        match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' => 62,
            _ => 63,
        }
    };
    let bytes: Vec<u8> = s.bytes().filter(|&c| c != b'=').collect();
    let mut out = Vec::new();
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c) << (18 - 6 * i);
        }
        for i in 0..chunk.len() - 1 {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    out
}
