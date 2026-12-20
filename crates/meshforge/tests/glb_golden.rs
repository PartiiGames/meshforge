//! Golden GLB output for a scene without shape keys or actions: adding
//! shape keys, animations and morph targets to the exporter must not
//! change what it writes for such scenes.
//!
//! Through the command API (`export_glb`) and the library
//! (`gltf::export_glb`), two FNV-1a 64 hashes per file: the BIN chunk's
//! bytes exactly, and the JSON chunk parsed as `serde_json::Value` and
//! written back with sorted keys. Key order is left out on purpose: the
//! workspace build turns on serde_json's `preserve_order` (meshforge-cli),
//! which changes the order the exporter's JSON keys come out in, and
//! nothing else. So the test is on in every build. The pinned values came
//! from main 81e7986 (the same test run there, crate and workspace builds)
//! and are native only. A change to them must be deliberate: rerun with
//! `MESHFORGE_PRINT_HASHES=1 -- --nocapture` and paste.
#![cfg(all(feature = "command", not(target_arch = "wasm32")))]

use meshforge::command::Session;
use meshforge::io::gltf;
use serde_json::{json, Value};

/// Session `export_glb` of a cube with a material, a smooth sphere and a
/// cylinder: (JSON, BIN).
const SESSION_GLB: (u64, u64) = (0xa8828e657ac70029, 0xd1834e1adabe30cb);
/// Library `export_glb` of the same three meshes as one scene: (JSON, BIN).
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

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out["result"].clone()
}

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
fn glb_without_keys_or_actions_is_unchanged() {
    let mut s = session();
    let r = ok(&mut s, json!({"op":"export_glb"}));
    let glb = b64_decode(r["glb_base64"].as_str().unwrap());
    let session = glb_hashes(&glb);

    let mut scene = meshforge::Scene::new();
    for n in ["crate", "ball", "pillar"] {
        scene.add_object(n, s.object(n).unwrap().mesh.clone(), None);
    }
    let lib = glb_hashes(&gltf::export_glb(&scene).unwrap());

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
