//! The fixture shirt through `ClothEngine` natively: the same pinned hash as
//! the wasm build through the JS wrapper (web/test/cloth.test.mjs). The
//! fixture is written by web/test/make-cloth-fixture.mjs. In tests/ (not
//! packaged), so the published crate's sources need no fixture file.
#![cfg(feature = "cloth")]

use meshforge_wasm::ClothEngine;

/// The hash web/test/cloth.test.mjs checks too (wasm32, through the JS
/// wrapper): FNV-1a 64 over the positions' little-endian bytes after the
/// fixture's frames. Re-pin both together, only on purpose.
const SHIRT_HASH: u64 = 0x53ed_fec3_2899_696f;

/// The fixture shirt (web/test/make-cloth-fixture.mjs) on its turning
/// form, pinned to it, 8 substeps at 30 fps: the same bits here
/// (native) and in the browser build.
#[test]
fn pinned_shirt_hash() {
    let b: &[u8] = include_bytes!("fixtures/cloth-shirt.bin");
    let mut at = 0usize;
    let mut word = || {
        let w = u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        at += 4;
        w
    };
    assert_eq!(word(), 0x5343_464d, "magic MFCS");
    assert_eq!(word(), 1, "version");
    let [nv, ni, nf, np, nfv, nft, frames] = [(); 7].map(|_| word() as usize);
    let f32s = |w: &mut dyn FnMut() -> u32, n: usize| (0..n).map(|_| f32::from_bits(w())).collect::<Vec<f32>>();
    let u32s = |w: &mut dyn FnMut() -> u32, n: usize| (0..n).map(|_| w()).collect::<Vec<u32>>();
    let pos = f32s(&mut word, nv * 3);
    let idx = u32s(&mut word, ni);
    let sizes = u32s(&mut word, nf);
    let pins = u32s(&mut word, np);
    let fpos = f32s(&mut word, nfv * 3);
    let ftri = u32s(&mut word, nft * 3);
    let mats = f32s(&mut word, frames * 16);
    assert_eq!(at, b.len(), "fixture length");
    let mut e = ClothEngine::new(&pos, &idx, Some(sizes), r#"{"preset":"cotton","substeps":8,"fps":30}"#)
        .unwrap_or_else(|_| panic!("engine"));
    assert_eq!(e.add_collider(&fpos, &ftri).ok(), Some(0));
    assert_eq!(e.pin(&pins, 0).ok(), Some(np as u32));
    for m in mats.chunks_exact(16) {
        assert!(e.set_collider_transform(0, m).is_ok());
        assert!(e.step(1).is_ok());
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in e.positions() {
        for byte in v.to_le_bytes() {
            h = (h ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    let rep: serde_json::Value = serde_json::from_str(&e.report_json()).unwrap_or(serde_json::Value::Null);
    assert_eq!(rep["penetrations"], 0, "{rep}");
    assert_eq!(h, SHIRT_HASH, "got {h:#018x}");
}
