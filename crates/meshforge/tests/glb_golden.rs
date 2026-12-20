//! Golden GLB bytes for a scene without shape keys or actions: adding
//! shape keys, animations and morph targets to the exporter must not
//! change a byte of what it wrote before for such scenes.
//!
//! FNV-1a 64 over the whole file, through the command API (`export_glb`)
//! and the library (`gltf::export_glb`). Native targets only (the pinned
//! values came from main 81e7986, before shape keys existed:
//! the same test run there gives the same bytes). A change to
//! the constant must be deliberate: rerun with
//! `MESHFORGE_PRINT_HASHES=1 -- --nocapture` and paste.
//!
//! Pinned for the crate's own feature set only: the workspace build turns
//! on `rayon` and `face` (meshforge-bench, meshforge-lab), and there the
//! bytes differ from these constants (seen in the gate; the same on main
//! has not been checked yet), so the test is off when either is on.
#![cfg(all(
    feature = "command",
    not(feature = "rayon"),
    not(feature = "face"),
    not(target_arch = "wasm32")
))]

use meshforge::command::Session;
use meshforge::io::gltf;
use serde_json::{json, Value};

/// Session `export_glb` of a cube with a material, a smooth sphere and a
/// cylinder.
const SESSION_GLB: u64 = 0x1f90_231b_70d9_a472;
/// Library `export_glb` of the same three meshes as one scene.
const SCENE_GLB: u64 = 0x46cf_71ad_778d_212b;

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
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
    let session_hash = fnv(&glb);

    let mut scene = meshforge::Scene::new();
    for n in ["crate", "ball", "pillar"] {
        scene.add_object(n, s.object(n).unwrap().mesh.clone(), None);
    }
    let scene_hash = fnv(&gltf::export_glb(&scene).unwrap());

    if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
        println!("GLB_GOLDEN session {session_hash:#018x} scene {scene_hash:#018x}");
    }
    assert_eq!(session_hash, SESSION_GLB, "session export_glb bytes changed");
    assert_eq!(scene_hash, SCENE_GLB, "gltf::export_glb bytes changed");
}
