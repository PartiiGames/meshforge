//! `io::png::decode_with_limit` on arbitrary bytes: an error or a raster
//! whose data matches its size and stays in 0..=1, never a panic, never a
//! raster over the limit; sampling it (every channel role, luma) never
//! panics and stays in 0..=1.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // A small limit keeps allocations fuzz-sized; the header check runs
    // before any inflate.
    const LIMIT: u64 = 1 << 16;
    let Ok(r) = meshforge::io::png::decode_with_limit(data, LIMIT) else { return };
    assert!(r.width as u64 * r.height as u64 <= LIMIT, "{} x {} over the limit", r.width, r.height);
    assert!((1..=4).contains(&r.channels));
    assert_eq!(r.data.len() as u64, r.width as u64 * r.height as u64 * r.channels as u64);
    assert!(r.data.iter().all(|x| (0.0..=1.0).contains(x)), "value out of 0..=1");
    for uv in [[0.0, 0.0], [0.5, 0.25], [-3.7, 12.1], [f32::NAN, 1.0]] {
        for ch in 0..5 {
            let v = r.sample(uv, ch);
            assert!((0.0..=1.0).contains(&v), "sample {v}");
        }
        let l = r.sample_luma(uv);
        assert!((-1e-6..=1.0 + 1e-6).contains(&l), "luma {l}");
    }
});
