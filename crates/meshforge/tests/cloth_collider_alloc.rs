//! The collider share of `cloth_simulate`'s memory estimate
//! (`CLOTH_BYTES_PER_COLLIDER_TRI`, command/cloth_cmd.rs) against the heap
//! `ClothCollider::new` really holds at its peak, measured with a counting
//! global allocator (so this test lives in its own binary), per fanned
//! triangle; plus the evaluated mesh the command builds it from.
//!
//! (The `unsafe` here is the test harness's allocator wrapper; the library
//! itself is `#![forbid(unsafe_code)]`.)

use meshforge::ops::cloth::ClothCollider;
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

/// The counters are global: one measurement at a time.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `CLOTH_BYTES_PER_COLLIDER_TRI` (command/cloth_cmd.rs is crate-private).
const ESTIMATE_PER_TRI: usize = 448;

type MakeMesh = fn() -> Mesh;

fn tris(m: &Mesh) -> usize {
    m.faces().map(|f| m.face_vertices(f).count() - 2).sum()
}

/// (peak extra heap of building `make()`'s mesh, bytes it keeps), and
/// (peak extra heap of `ClothCollider::new`, bytes the collider keeps).
fn measure(make: MakeMesh) -> (usize, usize, usize, usize, usize) {
    let base = CUR.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let m = make();
    let mesh_peak = PEAK.load(Ordering::Relaxed) - base;
    let mesh_kept = CUR.load(Ordering::Relaxed) - base;
    let base = CUR.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let c = ClothCollider::new(&m).unwrap();
    let col_peak = PEAK.load(Ordering::Relaxed) - base;
    let col_kept = CUR.load(Ordering::Relaxed) - base;
    let t = tris(&m);
    drop(c);
    (t, mesh_peak, mesh_kept, col_peak, col_kept)
}

#[test]
fn collider_build_peak_fits_the_estimate() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let cases: [(&str, MakeMesh); 3] = [
        ("uv_sphere 256x128", || Mesh::uv_sphere(0.5, 256, 128)),
        ("uv_sphere 64x32", || Mesh::uv_sphere(0.5, 64, 32)),
        ("cylinder 2048", || Mesh::cylinder(0.5, 1.0, 2048, true)),
    ];
    for (name, make) in cases {
        let (t, mesh_peak, mesh_kept, col_peak, col_kept) = measure(make);
        let per = |b: usize| b as f64 / t as f64;
        eprintln!(
            "{name}: {t} tris; mesh peak {:.0} B/tri, keeps {:.0}; collider build peak {:.0} B/tri, keeps {:.0}",
            per(mesh_peak),
            per(mesh_kept),
            per(col_peak),
            per(col_kept)
        );
        // The estimate covers the collider's build peak with the evaluated
        // mesh it is built from still alive beside it.
        assert!(
            col_peak + mesh_kept <= ESTIMATE_PER_TRI * t,
            "{name}: collider peak {col_peak} + mesh {mesh_kept} bytes > {ESTIMATE_PER_TRI} x {t} tris"
        );
    }
}

/// A union collider (`ClothCollider::union`) is charged its triangles
/// twice: its build peak (shells compacted, one shell's collider while it
/// is tested, then the whole collider) fits 2 x the estimate per triangle.
#[test]
fn union_collider_peak_fits_twice_the_estimate() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    for (name, n, step) in [("8 spheres 64x32", 8usize, 0.3f32), ("64 spheres 32x16", 64, 0.05)] {
        let (seg, rings) = if n == 8 { (64, 32) } else { (32, 16) };
        let mut pos = Vec::new();
        let mut tris = Vec::new();
        for k in 0..n {
            let m = Mesh::uv_sphere(0.5, seg, rings);
            let base = pos.len() as u32;
            let mut map = vec![u32::MAX; m.vertex_slots()];
            for v in m.vertices() {
                map[v.index()] = pos.len() as u32 - base;
                let q = m.positions()[v.index()];
                pos.push([q[0] + k as f32 * step, q[1], q[2]]);
            }
            tris.extend(m.to_triangles().into_iter().map(|t| t.map(|i| base + map[i as usize])));
        }
        let t = tris.len();
        let base = CUR.load(Ordering::Relaxed);
        PEAK.store(base, Ordering::Relaxed);
        let c = ClothCollider::union(pos, tris).unwrap();
        let peak = PEAK.load(Ordering::Relaxed) - base;
        eprintln!("{name}: {t} tris; union build peak {:.0} B/tri (input moved in), keeps {} tris", peak as f64 / t as f64, c.num_triangles());
        assert!(c.num_triangles() < t, "{name}: nothing buried");
        assert!(peak <= 2 * ESTIMATE_PER_TRI * t, "{name}: union peak {peak} bytes > 2 x {ESTIMATE_PER_TRI} x {t} tris");
    }
}
