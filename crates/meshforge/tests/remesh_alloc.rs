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

fn sized(s: [f32; 3], at: [f32; 3]) -> Mesh {
    let mut m = Mesh::cube(1.0);
    for p in m.positions_mut() {
        for a in 0..3 {
            p[a] = p[a] * s[a] + at[a];
        }
    }
    m
}

/// Needles along the grid lines cross thousands of them with hardly any
/// area: they are counted, and refused before the crossings are stored.
#[test]
fn needles_are_refused_before_they_are_crossed() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let h = 1.0 / 8000.0;
    let slab = sized([1.0, 4.0 * h, 4.0 * h], [0.0; 3]);
    let needle = sized([1.0, 1e-8, 1e-8], [0.0; 3]);
    for n in [100, 1000, 4000] {
        let mut parts = vec![&slab];
        parts.resize(n + 1, &needle);
        let m = join_meshes(&parts).unwrap();
        let mut o = VoxelRemeshOptions::new(h);
        o.max_faces = Some(200_000);
        let (r, used) = peak(|| voxel_remesh(&m, &o).map(|(m, _)| m.num_faces()));
        println!("[remesh] {n} needles: {r:?}, peak {} MiB", used >> 20);
        match r {
            Ok(_) => assert!(n < 4000 && used < 1 << 30, "{n}: {used}"),
            Err(VoxelRemeshError::TooMuchMemory { bytes, limit, .. }) => {
                assert!(n > 100 && bytes > limit, "{n}: {bytes}");
                assert!(used < 32 << 20, "{n}: {used} B to refuse");
            }
            Err(e) => panic!("{n}: {e}"),
        }
    }
}

/// A wide, almost empty grid needs its bit slices once per block that runs:
/// the estimate holds with more threads than blocks run at once.
#[cfg(feature = "rayon")]
#[test]
fn more_threads_need_no_more_memory() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let far = |d: f32| {
        join_meshes(&[&sized([1.0; 3], [0.0; 3]), &sized([1.0; 3], [64.0, d, d])]).unwrap()
    };
    let m = far(5500.0);
    let mut o = VoxelRemeshOptions::new(1.0);
    o.max_memory = 0;
    let Err(VoxelRemeshError::TooMuchMemory { bytes, .. }) = voxel_remesh(&m, &o) else {
        panic!("not refused");
    };
    o.max_memory = VoxelRemeshOptions::new(1.0).max_memory;
    let mut out: Option<Mesh> = None;
    for threads in [1, 4, 32, 64] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        let (r, used) = pool.install(|| peak(|| voxel_remesh(&m, &o)));
        let r = r.unwrap().0;
        println!(
            "[remesh] {threads} threads: peak {} MiB, estimate {} MiB",
            used >> 20,
            bytes >> 20
        );
        assert!(used < bytes, "{threads} threads: {used} of {bytes}");
        if let Some(first) = &out {
            assert_eq!(first.positions(), r.positions());
        }
        out = Some(r);
    }
}

fn run(s: &mut meshforge::command::Session, c: serde_json::Value) -> serde_json::Value {
    serde_json::from_str(&s.apply_json(&c.to_string())).unwrap()
}

/// Boxes `(centre x, sizes)` as a base64 OBJ file.
fn boxes_obj(boxes: &[(f64, [f64; 3])]) -> String {
    use std::fmt::Write;
    let mut t = String::new();
    for (i, (x, s)) in boxes.iter().enumerate() {
        for k in 0..8 {
            let p = |a: usize| (((k >> a) & 1) as f64 - 0.5) * s[a];
            writeln!(t, "v {} {} {}", x + p(0), p(1), p(2)).unwrap();
        }
        for q in [
            [0, 4, 6, 2],
            [1, 3, 7, 5],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 2, 3, 1],
            [4, 5, 7, 6],
        ] {
            let q = q.map(|v| v + 1 + 8 * i);
            writeln!(t, "f {} {} {} {}", q[0], q[1], q[2], q[3]).unwrap();
        }
    }
    let code = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in t.as_bytes().chunks(3) {
        let n = c.iter().fold(0u32, |n, &b| n << 8 | b as u32) << (8 * (3 - c.len()));
        for k in 0..4 {
            let digit = code[(n >> (18 - 6 * k)) as usize & 63] as char;
            out.push(if k <= c.len() { digit } else { '=' });
        }
    }
    out
}

/// The same needles in a session, each a little further along x.
#[test]
fn a_session_refuses_needles_before_they_are_crossed() {
    use serde_json::json;
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = meshforge::command::Session::new();
    let mut boxes = vec![(0.0, [1.0, 0.0005, 0.0005])];
    boxes.extend((0..4000).map(|i| (i as f64 * 1e-5, [1.0, 1e-8, 1e-8])));
    let r = run(
        &mut s,
        json!({"op":"import_obj","name":"slab","data":boxes_obj(&boxes)}),
    );
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(s.object("slab").unwrap().mesh.num_faces(), 6 * 4001);
    for c in [
        json!({"op":"remesh","object":"slab","voxel_size":0.000125}),
        json!({"op":"add_modifier","object":"slab","modifier":{"type":"remesh","voxel_size":0.000125}}),
    ] {
        let (r, used) = peak(|| run(&mut s, c.clone()));
        println!(
            "[remesh] session needles, {}: peak {} MiB, {r:.300}",
            c["op"],
            used >> 20
        );
        assert!(used < 64 << 20, "{c}: {used}");
        if c["op"] == "remesh" {
            assert_eq!(r["error"]["code"], "invalid_argument", "{r}");
            assert_eq!(r["error"]["field"], "voxel_size", "{r}");
        } else {
            let left = s.object("slab").unwrap().evaluated().num_faces();
            assert_eq!(left, s.object("slab").unwrap().mesh.num_faces(), "{r}");
        }
    }
}

/// One command that makes many live stages grow stops at the first that
/// takes the session over its limit, and keeps none of them.
#[test]
fn growing_live_stages_stop_at_the_limit() {
    use serde_json::json;
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let limits = |n: usize| {
        let mut s = meshforge::command::Session::new();
        for i in 0..n {
            for c in [
                json!({"op":"create_primitive","kind":"cube","name":format!("o{i}"),"size":0.01}),
                json!({"op":"set_modifiers","object":format!("o{i}"),"modifiers":[
                    {"type":"skin","points":[[0,0,0],[1,0,0]],"radius":0.5},
                    {"type":"remesh","voxel_size":0.0039}]}),
            ] {
                let r = run(&mut s, c);
                assert_eq!(r["ok"], true, "{r}");
            }
        }
        (s, json!({"op":"set_limits","max_faces":16000000}))
    };
    let curve = |n: usize| {
        let mut s = meshforge::command::Session::new();
        let path = |x: f32| json!([{"points":[[0,0,0],[x,0,0]]}]);
        let r = run(
            &mut s,
            json!({"op":"curve_create","name":"path","splines":path(0.01)}),
        );
        assert_eq!(r["ok"], true, "{r}");
        for i in 0..n {
            for c in [
                json!({"op":"create_primitive","kind":"cube","name":format!("o{i}"),"size":0.2}),
                json!({"op":"set_modifiers","object":format!("o{i}"),"modifiers":[
                    {"type":"curve_deform","curve":"path","stretch":true,"bounds":true},
                    {"type":"remesh","voxel_size":0.01}]}),
            ] {
                let r = run(&mut s, c);
                assert_eq!(r["ok"], true, "{r}");
            }
        }
        (
            s,
            json!({"op":"curve_edit","object":"path","splines":path(15.0)}),
        )
    };
    // Each live object is read by a host; `deep`: through another live one.
    let operands = |n: usize, deep: bool| {
        let (mut s, c) = curve(n);
        for i in 0..n {
            let mut target = format!("o{i}");
            if deep {
                let name = format!("m{i}");
                for c in [
                    json!({"op":"create_primitive","kind":"cube","name":name,"size":0.2}),
                    json!({"op":"set_modifiers","object":name,"modifiers":[
                        {"type":"curve_deform","curve":"path","stretch":true,"bounds":true},
                        {"type":"remesh","voxel_size":0.01},
                        {"type":"shrinkwrap","target":target}]}),
                ] {
                    let r = run(&mut s, c);
                    assert_eq!(r["ok"], true, "{r}");
                }
                target = name;
            }
            for c in [
                json!({"op":"create_primitive","kind":"cube","name":format!("h{i}"),"size":0.1}),
                json!({"op":"add_modifier","object":format!("h{i}"),"modifier":{"type":"shrinkwrap","target":target}}),
            ] {
                let r = run(&mut s, c);
                assert_eq!(r["ok"], true, "{r}");
            }
        }
        (s, c)
    };
    for (name, n, (mut s, c)) in [
        ("set_limits", 5, limits(5)),
        ("set_limits", 10, limits(10)),
        ("curve_edit", 20, curve(20)),
        ("curve_edit", 100, curve(100)),
        ("curve_edit, operands", 20, operands(20, false)),
        ("curve_edit, operands", 100, operands(100, false)),
        ("curve_edit, operands of operands", 20, operands(20, true)),
    ] {
        let was = s.total_faces();
        let start = CUR.load(Ordering::Relaxed);
        let (r, used) = peak(|| run(&mut s, c));
        let kept = CUR.load(Ordering::Relaxed).saturating_sub(start);
        println!(
            "[remesh] {name} over {n} live objects: peak {} MiB, kept {kept} B",
            used >> 20
        );
        assert_eq!(r["error"]["limit_kind"], "total", "{r}");
        assert!(used < 250 << 20, "{name} {n}: {used}");
        assert!(kept < 1 << 20, "{name} {n}: kept {kept}");
        assert_eq!(s.total_faces(), was);
    }
}

/// A live operand that many hosts read is held once and counted once.
#[test]
fn a_shared_live_operand_counts_once() {
    use serde_json::json;
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = meshforge::command::Session::new();
    let path = |x: f32| json!([{"points":[[0,0,0],[x,0,0]]}]);
    let mut all = vec![
        json!({"op":"curve_create","name":"path","splines":path(0.01)}),
        json!({"op":"create_primitive","kind":"cube","name":"live","size":0.2}),
        json!({"op":"set_modifiers","object":"live","modifiers":[
            {"type":"curve_deform","curve":"path","stretch":true,"bounds":true},
            {"type":"remesh","voxel_size":0.01}]}),
        json!({"op":"set_limits","max_total_faces":200000}),
    ];
    for i in 0..20 {
        all.push(json!({"op":"create_primitive","kind":"cube","name":format!("h{i}"),"size":0.1}));
        all.push(json!({"op":"add_modifier","object":format!("h{i}"),"modifier":{"type":"shrinkwrap","target":"live"}}));
    }
    for c in all {
        let r = run(&mut s, c);
        assert_eq!(r["ok"], true, "{r}");
    }
    let (r, used) = peak(|| {
        run(
            &mut s,
            json!({"op":"curve_edit","object":"path","splines":path(15.0)}),
        )
    });
    assert_eq!(r["ok"], true, "{r}");
    println!(
        "[remesh] one live operand of 20: {} faces, peak {} MiB",
        s.total_faces(),
        used >> 20
    );
    let live = s.object("live").unwrap().evaluated().num_faces() as u64;
    assert!(live > 100_000, "{live}");
    assert_eq!(s.total_faces(), live + 20 * 6);
    assert!(used < 100 << 20, "{used}");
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
