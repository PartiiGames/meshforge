//! The boolean's `max_faces` cap bounds its intersection pass: two dense
//! boxes whose coplanar tops cross pairwise (millions of intersection
//! points, gigabytes uncapped) must be refused quickly while allocating
//! little. Measured with a counting global allocator, so this test lives
//! in its own binary.
//!
//! (The `unsafe` here is the test harness's allocator wrapper; the library
//! itself is `#![forbid(unsafe_code)]`.)

#![cfg(feature = "boolean")]

use meshforge::ops::{boolean, BooleanError, BooleanOp, BooleanOptions};
use meshforge::Mesh;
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

/// The unit box with its top and bottom split into `2n` long thin
/// triangles, across x (or across y with `swap`).
fn strip_box(n: u32, swap: bool) -> Mesh {
    let mut p: Vec<[f32; 3]> = Vec::new();
    let v = |i: u32, y: u32, z: u32| 4 * i + 2 * y + z;
    for i in 0..=n {
        for y in 0..2 {
            for z in 0..2 {
                let x = i as f32 / n as f32;
                let (x, y) = if swap { (y as f32, x) } else { (x, y as f32) };
                p.push([x, y, z as f32]);
            }
        }
    }
    let mut f: Vec<Vec<u32>> = Vec::new();
    for i in 0..n {
        let (a, b, c, d) = (v(i, 0, 1), v(i + 1, 0, 1), v(i + 1, 1, 1), v(i, 1, 1));
        f.push(vec![a, b, c]);
        f.push(vec![a, c, d]);
        let (a, b, c, d) = (v(i, 0, 0), v(i + 1, 0, 0), v(i + 1, 1, 0), v(i, 1, 0));
        f.push(vec![a, c, b]);
        f.push(vec![a, d, c]);
        f.push(vec![v(i, 0, 0), v(i + 1, 0, 0), v(i + 1, 0, 1), v(i, 0, 1)]);
        f.push(vec![v(i, 1, 0), v(i, 1, 1), v(i + 1, 1, 1), v(i + 1, 1, 0)]);
    }
    f.push(vec![v(0, 0, 0), v(0, 0, 1), v(0, 1, 1), v(0, 1, 0)]);
    f.push(vec![v(n, 0, 0), v(n, 1, 0), v(n, 1, 1), v(n, 0, 1)]);
    if swap {
        for face in &mut f {
            face.reverse();
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
fn dense_coplanar_boolean_is_refused_with_bounded_memory() {
    // 2000 x 2000 crossing top triangles (and as many bottom ones): about
    // 8 million candidate pairs and tens of millions of points uncapped.
    let a = strip_box(1000, false);
    let b = strip_box(1000, true);
    let o = BooleanOptions {
        max_faces: Some(200_000),
        ..Default::default()
    };
    let base = CUR.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let t = std::time::Instant::now();
    let r = boolean(&a, &b, BooleanOp::Union, &o);
    let elapsed = t.elapsed();
    let peak = PEAK.load(Ordering::Relaxed) - base;
    assert!(
        matches!(r, Err(BooleanError::BudgetExceeded { limit: 200_000, .. })),
        "{:?}",
        r.map(|m| m.num_faces())
    );
    // Operands, BVH and at most ~17k point records: a few MB. Uncapped it
    // is gigabytes.
    assert!(peak < 64 << 20, "peak extra allocation {peak} bytes");
    // Generous (debug builds, shared machines); uncapped it takes minutes.
    assert!(elapsed.as_secs() < 20, "{elapsed:?}");
    eprintln!("boolean refused in {elapsed:?}, peak extra allocation {peak} bytes");
}
