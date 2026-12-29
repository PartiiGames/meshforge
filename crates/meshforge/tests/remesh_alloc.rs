//! `voxel_remesh` and `skin_mesh` stay within the memory they estimate
//! before building, measured with a counting global allocator (so this test
//! lives in its own binary).
//!
//! (The `unsafe` here is the test harness's allocator wrapper; the library
//! itself is `#![forbid(unsafe_code)]`.)
#![cfg(all(feature = "command", feature = "decimate"))]

use meshforge::attr::{AttrData, AttrDomain};
use meshforge::ops::{
    join_meshes, predict_skin_faces, skin_mesh, voxel_remesh, SkinParams, VoxelRemeshError,
    VoxelRemeshOptions,
};
use meshforge::Mesh;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

struct Counting;
static CUR: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// One measurement at a time.
static ONE: Mutex<()> = Mutex::new(());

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

/// `f`'s result and its peak beyond what was in use.
fn peak<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let base = CUR.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let r = f();
    (r, (PEAK.load(Ordering::Relaxed) - base) as u64)
}

fn moved(m: &Mesh, d: [f32; 3]) -> Mesh {
    let mut m = m.clone();
    for p in m.positions_mut() {
        for a in 0..3 {
            p[a] += d[a];
        }
    }
    m
}

#[test]
fn a_remesh_stays_within_its_estimate() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let ball = Mesh::ico_sphere(1.0, 4);
    // Thirty shells in each other: crossings without faces.
    let shells: Vec<Mesh> = (0..30)
        .map(|i| Mesh::ico_sphere(1.0 - 0.01 * i as f32, 3))
        .collect();
    let shells = join_meshes(&shells.iter().collect::<Vec<_>>()).unwrap();
    // Two specks far apart: grid lines without faces.
    let speck = Mesh::cube(0.05);
    let far = join_meshes(&[&speck, &moved(&speck, [20.0, 20.0, 0.0])]).unwrap();
    let mut layers = ball.clone();
    for k in 0..4 {
        let v = vec![[0.0f32; 3]; layers.vertex_slots()];
        layers
            .set_attr(AttrDomain::Vertex, &format!("v{k}"), AttrData::Vec3(v))
            .unwrap();
        let c = vec![[0.0f32; 4]; layers.halfedge_slots()];
        layers
            .set_attr(AttrDomain::Corner, &format!("color{k}"), AttrData::Vec4(c))
            .unwrap();
    }
    let dense = Mesh::ico_sphere(1.0, 7);
    type Set = fn(&mut VoxelRemeshOptions);
    let cases: [(&str, &Mesh, f32, Set); 11] = [
        ("ball 0.1", &ball, 0.1, |_| ()),
        ("ball 0.02", &ball, 0.02, |_| ()),
        ("ball 0.006", &ball, 0.006, |_| ()),
        ("ball project", &ball, 0.01, |o| o.project = true),
        ("ball adaptive", &ball, 0.01, |o| o.adaptivity = 0.5),
        ("shells", &shells, 0.01, |_| ()),
        ("specks", &far, 0.005, |_| ()),
        ("layers", &layers, 0.01, |_| ()),
        ("layers adaptive", &layers, 0.01, |o| o.adaptivity = 0.5),
        ("dense input", &dense, 0.1, |_| ()),
        ("dense project", &dense, 0.1, |o| o.project = true),
    ];
    let mut bad = Vec::new();
    for (name, m, v, set) in cases {
        let mut o = VoxelRemeshOptions::new(v);
        set(&mut o);
        // Two checks: the grid before it is crossed, the faces before they
        // are built.
        let mut refused = |limit: u64| {
            o.max_memory = limit;
            let (r, used) = peak(|| voxel_remesh(m, &o));
            let Err(VoxelRemeshError::TooMuchMemory { bytes, .. }) = r else {
                panic!("{name}: not refused at {limit}");
            };
            (bytes, used)
        };
        let (grid, small) = refused(0);
        // Just enough for the grid: refused with the whole estimate, or fine.
        o.max_memory = grid + 1;
        let (r, used) = peak(|| voxel_remesh(m, &o).map(|_| ()));
        assert!(used <= grid + 1, "{name}: {used} B of {grid}");
        let bytes = match r {
            Err(VoxelRemeshError::TooMuchMemory { bytes, .. }) => bytes,
            _ => grid,
        };
        o.max_memory = u64::MAX;
        let (r, used) = peak(|| voxel_remesh(m, &o));
        let (out, r) = r.unwrap();
        println!(
            "[remesh] {name}: {} faces, {} grid faces, peak {used} B ({:.0} a face), estimate {bytes} B ({:.2}x), refusal {small} B",
            out.num_faces(),
            r.grid_faces,
            used as f64 / r.grid_faces as f64,
            bytes as f64 / used as f64
        );
        if used > bytes || bytes > 4 * used {
            bad.push(name);
        }
    }
    assert!(bad.is_empty(), "outside 1x to 4x of the estimate: {bad:?}");
}

#[test]
fn a_skin_stays_within_its_estimate() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // A long tube, a comb of joints, single points, and long cut tubes.
    let line = |n: u32, step: f32| -> Vec<[f32; 3]> {
        (0..n).map(|i| [step * i as f32, 0.0, 0.0]).collect()
    };
    let mut comb = line(2000, 1.0);
    let mut edges: Vec<[u32; 2]> = (1..2000).map(|i| [i - 1, i]).collect();
    for i in 0..2000u32 {
        for y in [1.0, -1.0] {
            edges.push([i, comb.len() as u32]);
            comb.push([i as f32, y, 0.0]);
        }
    }
    for (name, points, edges, radius) in [
        ("tube", line(5000, 1.0), None, 0.5),
        ("comb", comb, Some(edges), 0.1),
        ("points", line(5000, 1.0), Some(vec![]), 0.1),
        ("cuts", line(200, 1.0), None, 0.002),
    ] {
        for armature in [false, true] {
            let p = SkinParams {
                points: points.clone(),
                edges: edges.clone(),
                radius,
                ..Default::default()
            };
            let faces = predict_skin_faces(&p);
            let (o, used) = peak(|| skin_mesh(&p, armature).unwrap());
            println!(
                "[skin] {name} armature {armature}: {} faces, predicted {faces}, peak {used} B, {:.0} a predicted face",
                o.mesh.num_faces(),
                used as f64 / faces as f64
            );
            assert!(used < 300 * faces, "{name}: {used} for {faces} faces");
        }
    }
    // The most a skeleton can ask for is refused before it is built.
    let p = SkinParams {
        points: line(16_384, 1.0),
        radius: 1e-4,
        ..Default::default()
    };
    let (e, used) = peak(|| skin_mesh(&p, true).unwrap_err());
    assert!(e.reason.contains("MiB"), "{e}");
    assert!(used < 20_000_000, "{used} to refuse");
}
