//! The default glTF export of an object no shading command touched must not
//! change: a curved mesh with UV seams and UVs, exported with the default
//! normals, hashes to the bytes origin/main wrote before the shading
//! commands landed (origin/main 81e79863, where the default was `auto`
//! at 30 degrees; measured there with this file on boat bx_kebyy9bz, and the
//! branch writes the same bytes). `MESHFORGE_PRINT_HASHES=1` prints the hash.

// Measured with meshforge's default features (with and without rayon). A
// workspace build unifies in the bench crate's `face` feature and wrote
// other bytes (boat bx_v66ghans; main not measured that way), so the pin
// applies to the default set only.
#[cfg(all(
    feature = "command",
    feature = "uv",
    not(feature = "face"),
    not(feature = "hair"),
    not(feature = "gpu")
))]
#[test]
fn default_export_is_unchanged() {
    const WANT: u64 = 0x9b04_f5c6_c0d6_2be5;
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
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in glb.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
        println!("EXPORT_GOLDEN 0x{h:016x} ({} base64 bytes)", glb.len());
    }
    assert_eq!(h, WANT, "default export bytes changed: 0x{h:016x}");
}
