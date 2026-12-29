//! Outlines that cross very often are refused before their crossings fill
//! the memory, measured with a counting global allocator (so this test
//! lives in its own binary).
//!
//! (The `unsafe` here is the test harness's allocator wrapper; the library
//! itself is `#![forbid(unsafe_code)]`.)

use meshforge::curve::{curve_to_mesh, Curve, CurveMeshOptions, Spline, SplineType};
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

/// One closed outline running back and forth: nearly every pair of its
/// segments crosses. MESHFORGE_ZIGZAG=n: another number of points, only
/// measured.
#[test]
fn a_zigzag_outline_is_refused_in_little_memory() {
    let only: Option<usize> = std::env::var("MESHFORGE_ZIGZAG")
        .ok()
        .map(|n| n.parse().unwrap());
    let sizes = only.map_or(vec![1_000, 10_000, 20_000], |n| vec![n]);
    for n in sizes {
        let points: Vec<[f32; 3]> = (0..n)
            .map(|i| match i % 2 {
                0 => [0.0, i as f32, 0.0],
                _ => [1000.0, -(i as f32) - 0.5, 0.0],
            })
            .collect();
        let mut s = Spline::new(SplineType::Poly, &points);
        s.cyclic = true;
        let c = Curve {
            splines: vec![s],
            flat: true,
            ..Default::default()
        };
        let base = CUR.load(Ordering::Relaxed);
        PEAK.store(base, Ordering::Relaxed);
        let t = std::time::Instant::now();
        let r = curve_to_mesh(&c, &CurveMeshOptions::default());
        let peak = PEAK.load(Ordering::Relaxed) - base;
        let e = r.map(|m| m.mesh.num_faces()).unwrap_err();
        eprintln!(
            "[zigzag] {n} points: peak {:.1} MB, {:.0} ms, {e:?}",
            peak as f64 / 1e6,
            t.elapsed().as_secs_f64() * 1e3
        );
        assert_eq!(e.0, "fill");
        assert!(only.is_some() || peak < 200_000_000, "{n} points: {peak}");
    }
}
