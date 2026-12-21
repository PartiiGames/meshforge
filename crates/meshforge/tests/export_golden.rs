//! Golden glTF export: changes to the exporter must not change what it
//! writes for content they do not touch. Two pins, both FNV-1a 64 of the
//! BIN chunk's bytes and of the JSON chunk parsed and written back with
//! sorted keys:
//!
//! - `default_export_is_unchanged` (shading commands): a curved mesh with
//!   UV seams and UVs, exported with the default normals, writes what
//!   origin/main 81e79863 wrote (where the default was `auto` at 30
//!   degrees). Pins measured there, crate and workspace builds alike (boat
//!   bx_cbyeyss2).
//! - `glb_without_keys_or_actions_is_unchanged` (shape keys and animation):
//!   a scene without shape keys or actions, through the command API and the
//!   library, writes what main 81e7986 wrote (crate and workspace builds,
//!   boat bx_8cbkpcb3). Native only.
//!
//! The JSON chunk is compared as parsed JSON (keys sorted), not as bytes:
//! meshforge-cli turns on serde_json's `preserve_order`, and in a workspace
//! build that feature unification changes the key order of the written JSON
//! (on main too). The BIN chunk is compared byte for byte. Both hold in
//! every build. A change to a pin must be deliberate: rerun with
//! `MESHFORGE_PRINT_HASHES=1 -- --nocapture` and paste.
#![cfg(feature = "command")]

use meshforge::command::Session;
use serde_json::{json, Value};

#[test]
#[cfg(feature = "uv")]
fn default_export_is_unchanged() {
    // FNV-1a 64 of the BIN chunk's bytes, and of the JSON chunk written
    // back with sorted keys (serde_json's compact form).
    const WANT_BIN: u64 = 0x64c4_9dfe_72ac_b6d6;
    const WANT_JSON: u64 = 0x4b8b_9bb2_2cca_ddc5;
    let batch = r#"[{"op":"create_primitive","kind":"cylinder","name":"can","segments":24},{"op":"mark_seam","object":"can","select":{"edges":"border","of":{"tag":"top"}}},{"op":"subdivide","object":"can","levels":1},{"op":"uv_unwrap","object":"can"},{"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":20,"rings":10,"center":[3,0,0]},{"op":"export_glb","objects":["can","ball"]}]"#;
    let mut s = Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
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
    let doc: Value = serde_json::from_slice(json).unwrap();
    let mut canon = String::new();
    canonical(&doc, &mut canon);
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

/// Session `export_glb` of a cube with a material, a sphere and a
/// cylinder: (JSON, BIN).
#[cfg(not(target_arch = "wasm32"))]
const SESSION_GLB: (u64, u64) = (0xa8828e657ac70029, 0xd1834e1adabe30cb);
/// Library `export_glb` of the same three meshes as one scene: (JSON, BIN).
#[cfg(not(target_arch = "wasm32"))]
const SCENE_GLB: (u64, u64) = (0xd8fd5bb798d2ffd8, 0x06e2bfa3d06d0d3d);

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// `v` as JSON text with every object's keys sorted.
fn canonical(v: &Value, out: &mut String) {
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
                canonical(&m[k], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(x, out);
            }
            out.push(']');
        }
        _ => out.push_str(&v.to_string()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// (hash of the JSON chunk with sorted keys, hash of the BIN chunk bytes).
fn glb_hashes(glb: &[u8]) -> (u64, u64) {
    let word = |o: usize| u32::from_le_bytes(glb[o..o + 4].try_into().unwrap()) as usize;
    assert_eq!(&glb[0..4], b"glTF");
    let jn = word(12);
    assert_eq!(&glb[16..20], b"JSON");
    let json: Value = serde_json::from_slice(&glb[20..20 + jn]).unwrap();
    let mut text = String::new();
    canonical(&json, &mut text);
    let rest = &glb[20 + jn..];
    let bin: &[u8] = if rest.len() >= 8 {
        assert_eq!(&rest[4..8], b"BIN\0");
        let bn = u32::from_le_bytes(rest[0..4].try_into().unwrap()) as usize;
        &rest[8..8 + bn]
    } else {
        &[]
    };
    (fnv(text.as_bytes()), fnv(bin))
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

#[cfg(not(target_arch = "wasm32"))]
fn ok(s: &mut Session, cmd: Value) -> Value {
    let out: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out["result"].clone()
}

#[cfg(not(target_arch = "wasm32"))]
fn session() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"crate","size":1.0}),
    );
    ok(
        &mut s,
        json!({"op":"set_material","object":"crate","name":"wood","color":[0.55,0.38,0.2],"metallic":0,"roughness":0.8}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":16,"rings":8,"center":[2,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"pillar","radius":0.25,"height":3,"segments":24,"center":[-2,1.5,0]}),
    );
    s
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn glb_without_keys_or_actions_is_unchanged() {
    let mut s = session();
    let r = ok(&mut s, json!({"op":"export_glb"}));
    let glb = b64_decode(r["glb_base64"].as_str().unwrap());
    let session = glb_hashes(&glb);

    let mut scene = meshforge::Scene::new();
    for n in ["crate", "ball", "pillar"] {
        scene.add_object(n, s.object(n).unwrap().mesh.clone(), None);
    }
    let lib = glb_hashes(&meshforge::io::gltf::export_glb(&scene).unwrap());

    if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
        println!(
            "GLB_GOLDEN session {:#018x} {:#018x} scene {:#018x} {:#018x}",
            session.0, session.1, lib.0, lib.1
        );
    }
    assert_eq!(session.0, SESSION_GLB.0, "session export_glb JSON changed");
    assert_eq!(session.1, SESSION_GLB.1, "session export_glb BIN changed");
    assert_eq!(lib.0, SCENE_GLB.0, "gltf::export_glb JSON changed");
    assert_eq!(lib.1, SCENE_GLB.1, "gltf::export_glb BIN changed");
}
