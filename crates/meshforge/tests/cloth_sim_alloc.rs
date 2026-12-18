//! The cloth share of `cloth_simulate`'s memory estimate
//! (`CLOTH_BYTES_PER_VERTEX` and `CLOTH_SELF_BYTES_PER_VERTEX`,
//! `meshforge::ops::cloth::budget`) against the heap a `ClothSim` really holds at its
//! peak (built, then a few frames onto a ball, which rebuilds the
//! self-collision lists), measured with a counting global allocator (so
//! this test lives in its own binary), per cloth vertex.
//!
//! (The `unsafe` here is the test harness's allocator wrapper; the library
//! itself is `#![forbid(unsafe_code)]`.)

use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim, SelfExclusion};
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

/// The tests share the counting allocator: they take this lock so one
/// test's allocations never land in another's peak.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

const PER_VERTEX: usize = meshforge::ops::cloth::budget::CLOTH_BYTES_PER_VERTEX as usize;
const SELF_PER_VERTEX: usize = meshforge::ops::cloth::budget::CLOTH_SELF_BYTES_PER_VERTEX as usize;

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
    peak_per_vertex_with(m, col, self_collision, SelfExclusion::Rings)
}

/// [`peak_per_vertex`] with the self-collision exclusion `ex`.
fn peak_per_vertex_with(m: &Mesh, col: &ClothCollider, self_collision: bool, ex: SelfExclusion) -> f64 {
    let mut opts = ClothOptions::default();
    opts.self_collision = self_collision;
    opts.self_exclusion = ex;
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
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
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
    }
    assert!(fails.is_empty(), "{fails:?}");
}

const SELF_REST_PER_VERTEX: usize = meshforge::ops::cloth::budget::CLOTH_SELF_REST_BYTES_PER_VERTEX as usize;

/// The rest exclusion (`SelfExclusion::Rest`) against its share of the
/// estimate: each vertex keeps its near triangles as candidates (and the
/// old list is alive while a rebuild finds the new one), on the same
/// cloths, draped 24 frames onto the ball.
#[test]
fn rest_exclusion_peak_fits_the_estimate() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let ball = ClothCollider::new(&Mesh::uv_sphere(0.3, 48, 24)).unwrap();
    let mut sphere = Mesh::uv_sphere(0.35, 64, 32);
    for q in sphere.positions_mut() {
        q[1] += 0.8;
    }
    let mut cone = Mesh::cone(0.3, 0.3, 4000, true);
    for q in cone.positions_mut() {
        q[1] += 0.8;
    }
    // The cone's rim vertices are 0.5 mm apart against a 21 mm contact
    // edge: hundreds of candidates each, outside the estimate (13,961
    // bytes per vertex above the rings, measured). Held under its own
    // bound so it cannot grow unseen.
    let cases: [(&str, Mesh, f64); 6] = [
        ("quad sheet 80x80", sheet(80, 1.2, 0.4, false), 0.0),
        ("triangle sheet 80x80", sheet(80, 1.2, 0.4, true), 0.0),
        ("uv sphere 64x32 as cloth", sphere, 0.0),
        ("6000-gon", ngon(6000, 0.3, 0.8), 0.0),
        ("cone 4000 segments, capped", cone, 16384.0),
        ("1 cm sheet and a 1 km strap", sheet_with_strap(1000.0), 0.0),
    ];
    let est = (PER_VERTEX + SELF_PER_VERTEX + SELF_REST_PER_VERTEX) as f64;
    let mut fails = Vec::new();
    for (name, m, bound) in &cases {
        let lim = if *bound > 0.0 { *bound } else { est };
        let rings = peak_per_vertex_with(m, &ball, true, SelfExclusion::Rings);
        let rest = peak_per_vertex_with(m, &ball, true, SelfExclusion::Rest);
        eprintln!("{name}: {} vertices; peak with self-collision {rings:.0} B/vertex (rings), {rest:.0} (rest)", m.num_vertices());
        if rest > lim {
            fails.push(format!("{name}: {rest:.0} > {lim:.0} bytes per vertex with the rest exclusion"));
        }
    }
    assert!(fails.is_empty(), "{fails:?}");
}

const STIFF_PER_VERTEX: usize = meshforge::ops::cloth::budget::CLOTH_STIFF_BYTES_PER_VERTEX as usize;
const SHAPE_PER_VERTEX_LEVEL: usize = meshforge::ops::cloth::budget::CLOTH_SHAPE_BYTES_PER_VERTEX_LEVEL as usize;

/// An `n` x `n` sheet folded like an accordion every `fold` columns, the
/// layers one edge apart: at rest it packs vertices in 3D, much tighter
/// than a cluster (the worst case for shape matching's memberships).
fn accordion(n: u32, fold: u32, e: f32) -> Mesh {
    let w = n + 1;
    let mut p: Vec<Point3> = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            let (k, r) = (i / fold, i % fold);
            let x = if k % 2 == 0 { r } else { fold - 1 - r };
            p.push([x as f32 * e, j as f32 * e, k as f32 * e]);
        }
    }
    let mut f: Vec<Vec<u32>> = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            f.push(vec![a, a + 1, a + w + 1, a + w]);
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
fn shape_matching_peak_fits_the_estimate() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let ball = ClothCollider::new(&Mesh::uv_sphere(0.3, 48, 24)).unwrap();
    let cases: [(&str, Mesh, f32); 3] = [
        ("quad sheet 80x80", sheet(80, 1.2, 0.4, false), 0.0),
        ("accordion 80x80, folds of 8", accordion(80, 8, 0.01), 0.0),
        ("accordion 80x80, folds of 8, radius 8 edges", accordion(80, 8, 0.01), 0.08),
    ];
    let mut fails = Vec::new();
    for (name, m, radius) in &cases {
        for levels in [1u32, 3, 4] {
            let n = m.vertex_slots();
            let mut opts = ClothOptions::default();
            opts.shape_stiffness = vec![1e5; n];
            opts.shape_levels = levels;
            opts.shape_radius = *radius;
            opts.solver_iterations = 2;
            opts.substeps = 8;
            let base = CUR.load(Ordering::Relaxed);
            PEAK.store(base, Ordering::Relaxed);
            let mut sim = ClothSim::new(m, &[0], &opts).unwrap();
            for _ in 0..4 {
                sim.step_frame(&[&ball]).unwrap();
            }
            let peak = (PEAK.load(Ordering::Relaxed) - base) as f64 / m.num_vertices() as f64;
            let capped = sim.shape_capped();
            drop(sim);
            let lim = (PER_VERTEX + STIFF_PER_VERTEX + levels as usize * SHAPE_PER_VERTEX_LEVEL) as f64;
            eprintln!("{name}, {levels} level(s): peak {peak:.0} B/vertex (estimate {lim:.0}), {capped} memberships capped");
            if peak > lim {
                fails.push(format!("{name}, {levels} levels: {peak:.0} > {lim:.0}"));
            }
        }
    }
    assert!(fails.is_empty(), "{fails:?}");
}

/// `layers` copies of an `n` x `n` quad sheet of edge `e`, stacked `gap`
/// apart in one mesh: with a gap well under the cluster radius, every
/// vertex sits in far more clusters than on a flat sheet.
fn stack(layers: u32, n: u32, e: f32, gap: f32) -> Mesh {
    let w = n + 1;
    let mut p: Vec<Point3> = Vec::new();
    let mut f: Vec<Vec<u32>> = Vec::new();
    for l in 0..layers {
        let o = l * w * w;
        for j in 0..=n {
            for i in 0..=n {
                p.push([i as f32 * e, l as f32 * gap, j as f32 * e]);
            }
        }
        for j in 0..n {
            for i in 0..n {
                let a = o + j * w + i;
                f.push(vec![a, a + 1, a + w + 1, a + w]);
            }
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

/// Peak heap per vertex, memberships capped, mean clusters per vertex
/// (over levels), and the median ms per frame of 3 runs of 4 frames
/// (`still`: without gravity, so every frame does the same work).
fn shape_run(m: &Mesh, levels: u32, stiffness: f32, still: bool) -> (f64, usize, f32, f64) {
    let n = m.vertex_slots();
    let mut opts = ClothOptions::default();
    if still {
        opts.gravity = [0.0; 3];
    }
    opts.shape_stiffness = vec![stiffness; n];
    opts.shape_levels = levels;
    opts.solver_iterations = 2;
    opts.substeps = 8;
    let base = CUR.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let mut sim = ClothSim::new(m, &[0], &opts).unwrap();
    let mut ms = Vec::new();
    for _ in 0..if still { 3 } else { 1 } {
        let t = std::time::Instant::now();
        for _ in 0..4 {
            sim.step_frame(&[]).unwrap();
        }
        ms.push(t.elapsed().as_secs_f64() * 1e3 / 4.0);
    }
    ms.sort_by(f64::total_cmp);
    let ms = ms[ms.len() / 2];
    let peak = (PEAK.load(Ordering::Relaxed) - base) as f64 / m.num_vertices() as f64;
    let capped = sim.shape_capped();
    let per_vertex = sim.shape_clusters().1;
    drop(sim);
    (peak, capped, per_vertex, ms)
}

/// The densest packing we could build (`MAX_CLUSTERS_PER_VERTEX` is 32;
/// the greedy centres, over 0.6 r apart, put a vertex in at most 26
/// clusters in every case measured: stacks, a solid cube of vertices and
/// random clouds). The level's kept arrays are 20 bytes per
/// membership, 80 per cluster and up to 37 per vertex plus one u32 per
/// level (757 bytes per vertex plus that u32 at the membership cap).
/// See the Level::memory_bytes test in ops::cloth::shape. Here: the whole call's peak.
#[test]
fn densest_shape_matching_fits_the_estimate() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // 30 layers of a 30x30 sheet half an edge apart, default radius (4
    // edges): every vertex reaches a full ball of others.
    let e = 0.02;
    let m = stack(30, 30, e, 0.5 * e);
    // A flat sheet of about the same vertex count, for the time per level.
    let flat = sheet(169, 169.0 * e, 0.0, false);
    let mut fails = Vec::new();
    let (no_shape, _, _, _) = shape_run(&m, 1, 0.0, false);
    for levels in [1u32, 3, 4] {
        let (peak, capped, per_vertex, _) = shape_run(&m, levels, 1e5, false);
        let lim = (PER_VERTEX + STIFF_PER_VERTEX + levels as usize * SHAPE_PER_VERTEX_LEVEL) as f64;
        eprintln!(
            "stack 30 x 30x30, {levels} level(s): peak {peak:.0} B/vertex (estimate {lim:.0}; {no_shape:.0} without shape), {per_vertex:.1} clusters per vertex over the levels, {capped} memberships capped"
        );
        if peak > lim {
            fails.push(format!("{levels} levels: {peak:.0} > {lim:.0}"));
        }
    }
    // Time per shape-matching level against a base pass (the work charge
    // counts each level as one more pass), the cloth held still so every
    // frame does the same work. Printed only (a debug build's times say
    // little; run in release on a quiet machine for the figures).
    for (name, mesh) in [("stack", &m), ("flat sheet 169x169", &flat)] {
        let (_, _, _, base) = shape_run(mesh, 1, 0.0, true);
        let (_, _, c1, one) = shape_run(mesh, 1, 1e5, true);
        let (_, _, _, three) = shape_run(mesh, 3, 1e5, true);
        let per_level = (three - one) / 2.0;
        eprintln!(
            "{name} ({} vertices): no shape {base:.1} ms/frame, 1 level {one:.1} ({c1:.1} clusters per vertex), 3 levels {three:.1}; one level {:.2} base passes, {:.2} scaled to 32 clusters per vertex",
            mesh.num_vertices(),
            per_level / base,
            per_level / base * 32.0 / c1 as f64
        );
    }
    assert!(fails.is_empty(), "{fails:?}");
}

const REST_PER_VERTEX: usize = meshforge::ops::cloth::budget::CLOTH_REST_BYTES_PER_VERTEX as usize;

/// A rest apart from the start (`ClothSim::with_rest`): the rest data (a
/// pattern's triangles and corners as `cloth_simulate` builds them from the
/// corner UVs, or rest positions) and the build's rest scratch fit
/// `CLOTH_REST_BYTES_PER_VERTEX` beside the cloth's own estimate.
#[test]
fn rest_peak_fits_the_estimate() {
    use meshforge::ops::cloth::{ClothRest, RestPanels};
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let ball = ClothCollider::new(&Mesh::uv_sphere(0.3, 48, 24)).unwrap();
    let mut fails = Vec::new();
    for n in [40u32, 80, 120] {
        let m = sheet(n, 1.2, 0.4, true);
        for kind in ["pattern", "positions"] {
            let base = CUR.load(Ordering::Relaxed);
            PEAK.store(base, Ordering::Relaxed);
            let rest = if kind == "pattern" {
                let tris = m.to_triangles();
                // Two panels (left and right halves), as UV islands.
                let corners: Vec<[[f64; 2]; 3]> = tris
                    .iter()
                    .map(|t| {
                        let right = t.iter().map(|&v| m.positions()[v as usize][0]).sum::<f32>() > 0.0;
                        t.map(|v| {
                            let p = m.positions()[v as usize];
                            [p[0] as f64 + if right { 5.0 } else { 0.0 }, p[2] as f64]
                        })
                    })
                    .collect();
                ClothRest::from_panels(RestPanels::new(tris, corners, Vec::new()))
            } else {
                ClothRest::from_positions(m.positions().to_vec())
            };
            let mut sim = ClothSim::with_rest(&m, &rest, &[], &ClothOptions::default()).unwrap();
            drop(rest);
            for _ in 0..4 {
                sim.step_frame(&[&ball]).unwrap();
            }
            let peak = (PEAK.load(Ordering::Relaxed) - base) as f64 / m.num_vertices() as f64;
            drop(sim);
            eprintln!("{kind} rest, triangle sheet {n}x{n}: peak {peak:.0} B/vertex");
            let lim = (PER_VERTEX + REST_PER_VERTEX) as f64;
            if peak > lim {
                fails.push(format!("{kind} {n}: {peak:.0} > {lim:.0}"));
            }
        }
    }
    assert!(fails.is_empty(), "{fails:?}");
}

/// Peak extra heap of one capped crossing scan of `m` (16 pairs kept), per
/// triangle, and the scan.
fn crossing_peak_per_tri(m: &Mesh) -> (f64, meshforge::ops::cloth::Crossings) {
    let tris: usize = m.faces().map(|f| m.face_vertices(f).count() - 2).sum();
    let base = CUR.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let c = meshforge::ops::cloth::crossings_capped(m, meshforge::ops::cloth::CROSSING_MAX_TESTS, 16);
    let peak = PEAK.load(Ordering::Relaxed) - base;
    (peak as f64 / tris as f64, c)
}

/// A triangle sheet's topology with its vertices thrown at random into a
/// cube of side `size`: a cloth crumpled into a ball, passing through
/// itself everywhere, most boxes overlapping most others.
fn crumpled(n: u32, size: f32) -> Mesh {
    let s = sheet(n, 1.0, 0.0, true);
    let r = |i: u32, k: u32| (((i * 3 + k).wrapping_mul(2654435761) >> 8) as f32 / (1u32 << 24) as f32) * size;
    let p: Vec<Point3> = (0..s.positions().len() as u32).map(|i| [r(i, 0), r(i, 1), r(i, 2)]).collect();
    let f: Vec<Vec<u32>> = s.faces().map(|f| s.face_vertices(f).map(|v| v.raw()).collect()).collect();
    Mesh::from_polygons(&p, &f).unwrap()
}

/// Two `n`-gons (one face each) with their corners thrown at random into
/// one cube of side `size`: crumpled into each other, nearly every
/// triangle of one crossing many of the other (one face pair, millions of
/// triangle pairs).
fn crumpled_ngons(n: u32, size: f32) -> Mesh {
    let r = |i: u32, k: u32| (((i * 3 + k).wrapping_mul(2654435761) >> 8) as f32 / (1u32 << 24) as f32) * size;
    let p: Vec<Point3> = (0..2 * n).map(|i| [r(i, 0), r(i, 1), r(i, 2)]).collect();
    let f = vec![(0..n).collect::<Vec<u32>>(), (n..2 * n).collect::<Vec<u32>>()];
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
fn crossing_scan_peak_fits_the_estimate() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let per_tri = meshforge::ops::cloth::budget::CROSSING_BYTES_PER_TRI as f64;
    for (what, m) in [
        ("80x80 triangle sheet", sheet(80, 1.0, 0.0, true)),
        ("80x80 quad sheet", sheet(80, 1.0, 0.0, false)),
        ("6000-gon", ngon(6000, 0.5, 0.0)),
        ("60x60 sheet crumpled into a ball", crumpled(60, 0.1)),
        ("two 3000-gons crumpled into each other", crumpled_ngons(3000, 0.1)),
    ] {
        let (b, c) = crossing_peak_per_tri(&m);
        println!("crossing scan {what}: {b:.1} bytes per triangle; {} crossings, {} tests, complete {}", c.count, c.tests, c.complete);
        assert!(b <= per_tri, "{what}: {b:.1} bytes per triangle");
        assert!(c.pairs.len() <= 16 && c.tests <= meshforge::ops::cloth::CROSSING_MAX_TESTS);
    }
}
