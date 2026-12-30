//! `apply_modifier` needs memory in proportion to the mesh it bakes: the
//! reply must not read the object with the baked modifier still on it, or
//! the modifier would be evaluated a second time. Measured with a counting
//! global allocator, so this test lives in its own binary.
//!
//! (The `unsafe` here is the test harness's allocator wrapper; the library
//! itself is `#![forbid(unsafe_code)]`.)

#![cfg(feature = "command")]

use meshforge::command::Session;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counting;
static CUR: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let c = CUR.fetch_add(l.size(), Relaxed) + l.size();
            PEAK.fetch_max(c, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        CUR.fetch_sub(l.size(), Relaxed);
    }
}

#[global_allocator]
static A: Counting = Counting;

/// (peak, kept) bytes of `cmd`.
fn measured(s: &mut Session, cmd: &str) -> (usize, usize) {
    let base = CUR.load(Relaxed);
    PEAK.store(base, Relaxed);
    let out = s.apply_json(cmd);
    assert!(out.starts_with("{\"ok\":true"), "{cmd}: {out}");
    (
        PEAK.load(Relaxed) - base,
        CUR.load(Relaxed).saturating_sub(base),
    )
}

/// (peak, kept) bytes of baking an array of `n` cubes.
fn bake(n: usize, how: &str) -> (usize, usize) {
    let mut s = Session::new();
    measured(
        &mut s,
        r#"{"op":"create_primitive","kind":"cube","name":"a"}"#,
    );
    measured(
        &mut s,
        &format!(
            r#"{{"op":"add_modifier","object":"a","modifier":{{"type":"array","count":{n},"offset":[2,0,0]}}}}"#
        ),
    );
    let r = measured(
        &mut s,
        &format!(r#"{{"op":"apply_modifier","object":"a",{how}}}"#),
    );
    let o = s.object("a").unwrap();
    assert_eq!((o.mesh.num_faces(), o.modifiers.len()), (6 * n, 0));
    r
}

/// What stays in the session: the baked mesh (the one before it was there
/// already, and is now the undo step's). Tight, because this is what tells
/// a second evaluation of a type that only moves vertices: such a type
/// keeps 1.01 x the mesh, and 1.11 x with its positions held once more. A
/// second evaluation of `weld` shows in neither number: it finds nothing
/// left to weld.
const MAX_KEPT: f64 = 1.05;

/// For a type: commands before the modifier, the modifier, and the most
/// `apply_modifier` may peak at with `index` and with `all`, in sizes of the
/// larger of the mesh before and after it (at most twice what it measured).
#[allow(clippy::type_complexity)]
fn case(ty: &str) -> Option<(&'static [&'static str], &'static str, [f64; 2])> {
    const CUTTER: &[&str] = &[
        r#"{"op":"create_primitive","kind":"cube","name":"b","size":0.8}"#,
        r#"{"op":"transform","object":"b","target":"object","translate":[2,0.4,0]}"#,
    ];
    const PATH: &[&str] =
        &[r#"{"op":"curve_create","name":"b","splines":[{"points":[[0,0,0],[2,1,0],[4,0,0.5]]}]}"#];
    Some(match ty {
        "subdivide" => (&[], r#"{"type":"subdivide","levels":2}"#, [2.5, 2.0]),
        "mirror" => (&[], r#"{"type":"mirror","axis":"x"}"#, [4.0, 3.0]),
        "bevel" => (
            &[],
            r#"{"type":"bevel","width":0.002,"segments":2}"#,
            [5.0, 2.0],
        ),
        "merge" => (&[], r#"{"type":"merge","distance":0.0001}"#, [4.0, 4.0]),
        "transform" => (&[], r#"{"type":"transform","scale":[1,2,1]}"#, [4.0, 4.0]),
        "array" => (
            &[],
            r#"{"type":"array","count":8,"offset":[1.2,0,0]}"#,
            [2.5, 2.0],
        ),
        "solidify" => (&[], r#"{"type":"solidify","thickness":0.02}"#, [5.0, 3.0]),
        "boolean" => (
            CUTTER,
            r#"{"type":"boolean","with":"b","mode":"difference"}"#,
            [16.0, 3.5],
        ),
        "weld" => (&[], r#"{"type":"weld","distance":0.02}"#, [7.0, 3.5]),
        "smooth" => (
            &[],
            r#"{"type":"smooth","factor":0.5,"repeat":3}"#,
            [4.0, 4.0],
        ),
        "cast" => (
            &[],
            r#"{"type":"cast","shape":"cuboid","factor":0.5}"#,
            [4.0, 4.0],
        ),
        "shrinkwrap" => (
            CUTTER,
            r#"{"type":"shrinkwrap","target":"b","offset":0.01}"#,
            [4.0, 4.0],
        ),
        "wireframe" => (&[], r#"{"type":"wireframe","thickness":0.002}"#, [4.0, 2.0]),
        "simple_deform" => (
            &[],
            r#"{"type":"simple_deform","mode":"twist","axis":"z","angle_deg":90}"#,
            [4.0, 4.0],
        ),
        "lattice" => (
            &[],
            r#"{"type":"lattice","resolution":[3,3,3],"points":[{"index":[1,1,2],"offset":[0,0,0.3]}]}"#,
            [4.0, 4.0],
        ),
        "curve_deform" => (PATH, r#"{"type":"curve_deform","curve":"b"}"#, [4.0, 4.0]),
        "wave" => (
            &[],
            r#"{"type":"wave","height":0.1,"width":0.5,"time":10}"#,
            [4.0, 4.0],
        ),
        "remesh" => (&[], r#"{"type":"remesh","voxel_size":0.05}"#, [6.0, 3.0]),
        "decimate" => (&[], r#"{"type":"decimate","ratio":0.5}"#, [14.0, 3.0]),
        "skin" => (
            &[],
            r#"{"type":"skin","points":[[0,0,0],[1,0,0],[1,1,0]],"radius":0.2}"#,
            [6.0, 4.0],
        ),
        _ => return None,
    })
}

/// Bytes of a copy of `a`'s mesh.
fn mesh_bytes(s: &Session) -> usize {
    let base = CUR.load(Relaxed);
    let copy = s.object("a").unwrap().mesh.clone();
    let n = CUR.load(Relaxed) - base;
    drop(copy);
    n
}

/// Every modifier type of the schema: baking it peaks at a fixed multiple
/// of the mesh, and nothing but the baked mesh stays. A new type needs a
/// case above.
fn every_type_takes_memory_in_proportion_to_its_result() {
    let mut failed = Vec::new();
    for spec in meshforge::command::schema::MODIFIER_TYPES {
        let ty = spec.ty;
        let (setup, modifier, limits) = case(ty)
            .unwrap_or_else(|| panic!("no case for modifier type '{ty}': add one to `case`"));
        if ty == "boolean" && !cfg!(feature = "boolean")
            || ty == "decimate" && !cfg!(feature = "decimate")
        {
            continue;
        }
        for (how, limit) in [r#""index":0"#, r#""all":true"#].into_iter().zip(limits) {
            // The second round measures: caches kept per thread are filled.
            let (mut peak, mut kept, mut size) = (0, 0, 0);
            for _ in 0..2 {
                let mut s = Session::new();
                measured(
                    &mut s,
                    r#"{"op":"create_primitive","kind":"uv_sphere","name":"a","segments":64,"rings":32}"#,
                );
                measured(
                    &mut s,
                    r#"{"op":"transform","object":"a","target":"object","translate":[2,0,0]}"#,
                );
                for c in setup {
                    measured(&mut s, c);
                }
                measured(
                    &mut s,
                    &format!(r#"{{"op":"add_modifier","object":"a","modifier":{modifier}}}"#),
                );
                let before = mesh_bytes(&s);
                let faces = s.object("a").unwrap().evaluated().num_faces();
                (peak, kept) = measured(
                    &mut s,
                    &format!(r#"{{"op":"apply_modifier","object":"a",{how}}}"#),
                );
                let o = s.object("a").unwrap();
                assert_eq!((o.mesh.num_faces(), o.modifiers.len()), (faces, 0), "{ty}");
                size = mesh_bytes(&s).max(before);
            }
            let (p, k) = (peak as f64 / size as f64, kept as f64 / size as f64);
            eprintln!("{ty} {how}: mesh {size} bytes, peak {p:.2} x, kept {k:.2} x");
            if p >= limit || k >= MAX_KEPT {
                failed.push(format!("{ty} {how}: peak {p:.2} x (limit {limit}), kept {k:.2} x (limit {MAX_KEPT}) the mesh"));
            }
        }
    }
    assert!(failed.is_empty(), "too much memory:\n{}", failed.join("\n"));
}

fn baking_an_array_takes_memory_in_proportion_to_it() {
    for how in [r#""index":0"#, r#""all":true"#] {
        bake(10, how);
        let (small, _) = bake(100, how);
        let (large, kept) = bake(1000, how);
        eprintln!("{how}: peak {small} bytes for 100 copies, {large} for 1000 ({kept} kept)");
        // Ten times the copies: about ten times the memory, and a few
        // copies of the mesh (about 800 bytes a cube) in all.
        assert!(large < 15 * small, "{how}: {small} -> {large} bytes");
        assert!(large < 8 << 20, "{how}: peak {large} bytes for 1000 cubes");
        // One mesh stays: nothing evaluated is left in the stage cache.
        assert!(kept < 3 << 20, "{how}: {kept} bytes kept for 1000 cubes");
    }
}

/// One test, so that nothing else allocates while it measures.
#[test]
fn apply_modifier_memory() {
    every_type_takes_memory_in_proportion_to_its_result();
    baking_an_array_takes_memory_in_proportion_to_it();
}
