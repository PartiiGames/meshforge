//! The face budget is checked before allocating: a 4096 x 4096 UV sphere
//! (16.7M faces, about 4 GB to build) must fail with `budget_exceeded`
//! while allocating almost nothing. Measured with a counting global
//! allocator, so this test lives in its own binary.
//!
//! (The `unsafe` here is the test harness's allocator wrapper; the library
//! itself is `#![forbid(unsafe_code)]`.)

#![cfg(feature = "command")]

use meshforge::command::Session;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;
static CUR: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let c = CUR.fetch_add(l.size(), Ordering::Relaxed) + l.size();
            PEAK.fetch_max(c, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        CUR.fetch_sub(l.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn huge_sphere_is_refused_with_negligible_memory() {
    let mut s = Session::new();
    let cmd = r#"{"op":"create_primitive","kind":"uv_sphere","segments":4096,"rings":4096}"#;
    let base = CUR.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let t = std::time::Instant::now();
    let out = s.apply_json(cmd);
    let elapsed = t.elapsed();
    let peak = PEAK.load(Ordering::Relaxed) - base;
    assert!(out.contains("\"budget_exceeded\""), "{out}");
    assert!(out.contains("\"estimated_faces\":16777216"), "{out}");
    assert!(peak < 64 * 1024, "peak extra allocation {peak} bytes");
    assert!(elapsed.as_millis() < 100, "{elapsed:?}");
    eprintln!("budget_exceeded in {elapsed:?}, peak extra allocation {peak} bytes");
}
