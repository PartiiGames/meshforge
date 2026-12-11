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
    let mut opts = ClothOptions::default();
    opts.self_collision = self_collision;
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

#[test]
fn cloth_peak_fits_the_estimate() {
    let ball = ClothCollider::new(&Mesh::uv_sphere(0.3, 48, 24)).unwrap();
    // (name, mesh, how many times the estimate its self-collision peak may
    // take: a UV sphere's poles join 64 edges, so the vertices near them
    // have far more neighbours within four links than on a sheet).
    let cases: [(&str, Mesh, f64); 3] = [
        ("quad sheet 80x80", sheet(80, 1.2, 0.4, false), 1.0),
        ("triangle sheet 80x80", sheet(80, 1.2, 0.4, true), 1.0),
        (
            "uv sphere 64x32 as cloth",
            {
                let mut m = Mesh::uv_sphere(0.35, 64, 32);
                for q in m.positions_mut() {
                    q[1] += 0.8;
                }
                m
            },
            2.0,
        ),
    ];
    let mut fails = Vec::new();
    for (name, m, slack) in &cases {
        let off = peak_per_vertex(m, &ball, false);
        let on = peak_per_vertex(m, &ball, true);
        eprintln!(
            "{name}: {} vertices; peak {off:.0} B/vertex, with self-collision {on:.0}",
            m.num_vertices()
        );
        if off > PER_VERTEX as f64 {
            fails.push(format!("{name}: {off:.0} > {PER_VERTEX} bytes per vertex"));
        }
        let lim = slack * (PER_VERTEX + SELF_PER_VERTEX) as f64;
        if on > lim {
            fails.push(format!(
                "{name}: {on:.0} > {lim:.0} bytes per vertex with self-collision"
            ));
        }
    }
    assert!(fails.is_empty(), "{fails:?}");
}
