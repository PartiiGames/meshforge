//! The face budget is checked before allocating: a 4096 x 4096 UV sphere
//! (16.7M faces, about 4 GB to build) must fail with `budget_exceeded`
//! while allocating almost nothing. Measured with a counting global
//! allocator, so this test lives in its own binary. And an edit that is
//! refused for the modifiers on its mesh must not build them.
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

/// One test at a time: they count the same memory.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Peak memory of `cmd` on a sphere of 512 faces with these modifiers.
fn subdivide_under(modifiers: &str, limit: u32) -> (usize, String) {
    let mut s = Session::new();
    let setup = format!(
        r#"[{{"op":"set_limits","max_faces":{limit}}},{{"op":"create_primitive","kind":"uv_sphere","name":"a","segments":32,"rings":16}},{{"op":"set_modifiers","object":"a","modifiers":{modifiers}}}]"#
    );
    let out = s.apply_json(&setup);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let base = CUR.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let out = s.apply_json(r#"{"op":"subdivide","object":"a","levels":3}"#);
    (PEAK.load(Ordering::Relaxed) - base, out)
}

/// 9.5 million faces, over a gigabyte when they were built.
#[test]
fn an_edit_under_a_large_array_is_refused_before_the_array_is_built() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (alone, out) = subdivide_under("[]", 200_000);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let (peak, out) = subdivide_under(r#"[{"type":"array","count":300,"offset":[2,0,0]}]"#, 200_000);
    assert!(out.contains("\"budget_exceeded\""), "{out}");
    assert!(out.contains("\"estimated_faces\":9523200"), "{out}");
    eprintln!("peak {peak} bytes, {alone} for the mesh alone");
    assert!(peak < alone + alone / 4, "{peak} bytes, {alone} for the mesh alone");
}

/// A wave makes a flat grid of 900 faces sharp all over; a bevel of 64 segments
/// on that makes about 2 million. It must be foreseen from the wave's
/// positions: on the flat grid there is nothing to bevel.
#[test]
fn a_bevel_after_moved_vertices_is_refused_before_it_is_built() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    let out = s.apply_json(r#"{"op":"create_primitive","kind":"grid","name":"a","nx":30,"ny":30}"#);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let base = CUR.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let out = s.apply_json(
        r#"{"op":"set_modifiers","object":"a","modifiers":[{"type":"wave","height":1.0,"width":0.03,"narrowness":60.0,"time":100.0},{"type":"bevel","width":0.0001,"segments":64,"angle_deg":30}]}"#,
    );
    let peak = PEAK.load(Ordering::Relaxed) - base;
    eprintln!("bevel after a wave: peak {peak} bytes");
    assert!(out.contains("\"budget_exceeded\""), "{out}");
    assert!(peak < 4_000_000, "{peak} bytes");
}

#[test]
fn huge_sphere_is_refused_with_negligible_memory() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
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
