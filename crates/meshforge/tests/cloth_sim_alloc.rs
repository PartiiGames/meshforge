//! The cloth share of `cloth_simulate`'s memory estimate
//! (`CLOTH_BYTES_PER_VERTEX` and `CLOTH_SELF_BYTES_PER_VERTEX`,
//! command/cloth_cmd.rs) against the heap a `ClothSim` really holds at its
//! peak (built, then a few frames onto a ball, which rebuilds the
//! self-collision lists), measured with a counting global allocator (so
//! this test lives in its own binary), per cloth vertex.
//!
//! (The `unsafe` here is the test harness's allocator wrapper; the library
//! itself is `#![forbid(unsafe_code)]`.)

use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim};
use meshforge::{Mesh, Point3};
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

/// `CLOTH_BYTES_PER_VERTEX` and `CLOTH_SELF_BYTES_PER_VERTEX`
/// (command/cloth_cmd.rs is crate-private).
const PER_VERTEX: usize = 768;
const SELF_PER_VERTEX: usize = 1280;
/// `CLOTH_TRUNCATE_BYTES_PER_VERTEX`.
const TRUNCATE_PER_VERTEX: usize = 2048;

/// Horizontal `n` x `n` sheet of side `size` at height `y`; quads, or
/// triangles (each quad split along a diagonal, alternating).
fn sheet(n: u32, size: f32, y: f32, tris: bool) -> Mesh {
    let w = n + 1;
    let mut p: Vec<Point3> = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            p.push([
                -0.5 * size + size * i as f32 / n as f32,
                y,
                -0.5 * size + size * j as f32 / n as f32,
            ]);
        }
    }
    let mut f: Vec<Vec<u32>> = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            let q = [a, a + w, a + w + 1, a + 1];
            if !tris {
                f.push(q.to_vec());
            } else if (i + j) % 2 == 0 {
                f.push(vec![q[0], q[1], q[2]]);
                f.push(vec![q[0], q[2], q[3]]);
            } else {
                f.push(vec![q[0], q[1], q[3]]);
                f.push(vec![q[1], q[2], q[3]]);
            }
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

/// Peak extra heap of building `m`'s simulation and running it 24 frames
/// onto `col`, per vertex.
fn peak_per_vertex(m: &Mesh, col: &ClothCollider, self_collision: bool) -> f64 {
    peak_with(m, col, self_collision, false)
}

fn peak_with(m: &Mesh, col: &ClothCollider, self_collision: bool, truncate: bool) -> f64 {
    let mut opts = ClothOptions::default();
    opts.self_collision = self_collision;
    opts.truncate = truncate;
    let base = CUR.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let mut sim = ClothSim::new(m, &[], &opts).unwrap();
    for _ in 0..24 {
        sim.step_frame(&[col]).unwrap();
    }
    let peak = PEAK.load(Ordering::Relaxed) - base;
    drop(sim);
    peak as f64 / m.num_vertices() as f64
}

/// A flat `n`-gon of radius `r` at height `y` (one face).
fn ngon(n: u32, r: f32, y: f32) -> Mesh {
    let p: Vec<Point3> = (0..n)
        .map(|i| {
            let t = std::f32::consts::TAU * i as f32 / n as f32;
            [r * t.cos(), y, r * t.sin()]
        })
        .collect();
    Mesh::from_polygons(&p, &[(0..n).collect::<Vec<u32>>()]).unwrap()
}

/// A 1 cm sheet with one long thin triangle (a strap) beside it.
fn sheet_with_strap(len: f32) -> Mesh {
    let s = sheet(40, 0.4, 0.4, false);
    let mut p: Vec<Point3> = s.positions().to_vec();
    let mut f: Vec<Vec<u32>> = s.faces().map(|f| s.face_vertices(f).map(|v| v.raw()).collect()).collect();
    let k = p.len() as u32;
    p.extend([[0.25, 0.4, 0.0], [0.25 + len, 0.45, 0.005], [0.25 + len, 0.45, -0.005]]);
    f.push(vec![k, k + 1, k + 2]);
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
fn cloth_peak_fits_the_estimate() {
    let ball = ClothCollider::new(&Mesh::uv_sphere(0.3, 48, 24)).unwrap();
    let mut sphere = Mesh::uv_sphere(0.35, 64, 32);
    for q in sphere.positions_mut() {
        q[1] += 0.8;
    }
    let mut cone = Mesh::cone(0.3, 0.3, 4000, true);
    for q in cone.positions_mut() {
        q[1] += 0.8;
    }
    // High-valence vertices (poles, a fan's centre, an apex) and oversized
    // triangles must stay within the estimate too.
    let cases: [(&str, Mesh); 7] = [
        ("quad sheet 80x80", sheet(80, 1.2, 0.4, false)),
        ("triangle sheet 80x80", sheet(80, 1.2, 0.4, true)),
        ("uv sphere 64x32 as cloth", sphere),
        ("6000-gon", ngon(6000, 0.3, 0.8)),
        ("cone 4000 segments, capped", cone),
        ("1 cm sheet and a 10 m strap", sheet_with_strap(10.0)),
        ("1 cm sheet and a 1 km strap", sheet_with_strap(1000.0)),
    ];
    let mut fails = Vec::new();
    for (name, m) in &cases {
        let off = peak_per_vertex(m, &ball, false);
        let on = peak_per_vertex(m, &ball, true);
        eprintln!(
            "{name}: {} vertices; peak {off:.0} B/vertex, with self-collision {on:.0}",
            m.num_vertices()
        );
        if off > PER_VERTEX as f64 {
            fails.push(format!("{name}: {off:.0} > {PER_VERTEX} bytes per vertex"));
        }
        let lim = (PER_VERTEX + SELF_PER_VERTEX) as f64;
        if on > lim {
            fails.push(format!(
                "{name}: {on:.0} > {lim:.0} bytes per vertex with self-collision"
            ));
        }
        // Truncation on top, alone and with self-collision.
        let tr = peak_with(m, &ball, false, true);
        let both = peak_with(m, &ball, true, true);
        eprintln!("{name}: with truncate {tr:.0} B/vertex, with both {both:.0}");
        let lim = (PER_VERTEX + TRUNCATE_PER_VERTEX) as f64;
        if tr > lim {
            fails.push(format!("{name}: {tr:.0} > {lim:.0} bytes per vertex with truncate"));
        }
        let lim = (PER_VERTEX + SELF_PER_VERTEX + TRUNCATE_PER_VERTEX) as f64;
        if both > lim {
            fails.push(format!("{name}: {both:.0} > {lim:.0} bytes per vertex with both"));
        }
    }
    assert!(fails.is_empty(), "{fails:?}");
}
