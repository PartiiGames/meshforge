//! Knife cuts (over the surface, projected, by another mesh's outline) on
//! small primitives and on ones with merged, concave faces, moved up to far
//! from the origin, with arbitrary points, ends and thresholds. The input is
//! read and every cut checked by the file the library's own tests use.
#![no_main]

extern crate meshforge;

#[path = "../../crates/meshforge/src/ops/knife/check.rs"]
mod check;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let seen = check::run(data);
    assert!(seen.lost.is_empty(), "{:?}", seen.lost);
});
