//! W1 gate measurement: weld, robust Laplacian, BVH, Cholesky factor and an
//! 80-bone batched solve on real meshes, with time and peak heap per step.
//!
//! Native (single thread, release):
//!   cargo run --release --manifest-path bench-weights/Cargo.toml -- [--pcg] [paths.glb...]
//!   ... -- --transfer [paths.glb...]   W3: transfer_weights per part (prepared source)
//!   ... -- --auto [paths.glb | cc0:<tier>...]   W2: auto_weights end to end on
//!       every skinned object merged (body + garments + hair), or the CC0
//!       MakeHuman body tier (phone/game/full) merged with its shorts and top.
//!       Prints the input stage's heap peak (and, in wasm, the linear memory)
//!       separately: the GLB import is not part of auto_weights.
//!   ... -- --auto --dump-raw <paths.glb>   writes <path>.raw (positions,
//!       indices, skeleton) next to each GLB; a `.raw` path then runs
//!       auto_weights without the GLB import in the same wasm instance, as
//!       hlab calls it with in-memory meshes. `.raw` files of hlab samples
//!       stay in the git-ignored testdata/hlab.
//!   ... -- --auto --dump-weights ...   with BENCH_WEIGHTS_OUT=<prefix>,
//!       writes each input's 4-influence rows to <prefix>.<name>.w4.
//!   ... -- --det-hash   the CC0 determinism hashes (tests/determinism.rs), to
//!       compare native with wasm32.
//!   ... -- --crease [case...]   the crease-crossing cloth benchmark
//!       (src/crease.rs): crossings, strain and ms/frame before and after
//!       untangling, and a hash of the result.
//! wasm (WASI under node, see bench-weights/run-wasm.sh):
//!   the same program built for wasm32-wasip1.
//!
//! With no paths it scans `testdata/hlab/*/{phone,game,hero}.glb` (git-ignored,
//! all-rights-reserved samples: `scripts/fetch-hlab-samples.sh`) and skips
//! when they are absent.
//!
//! The heat system is a proxy of W2's: `A = K + M·H` with `H_v = 1/d_v²`,
//! `d_v` = distance to the nearest bone segment (parent joint → joint), no
//! visibility. Fill-in, and so factor time and memory, depend only on the
//! pattern, which is the real one. The visibility step casts one segment
//! query per vertex towards that segment, to size W2's ray cost.
//!
//! Peak heap is measured by a counting global allocator (this example only;
//! the library itself has no unsafe code).
#![allow(clippy::needless_range_loop)]

use meshforge::weights::bvh::Bvh;
use meshforge::weights::laplacian::{robust_laplacian, Laplacian, LaplacianOptions};
use meshforge::weights::post::TopK;
use meshforge::weights::solver::{FaerLlt, LltAnalysis, Pcg, PcgOptions, SpdSolver, RHS_BATCH};
use meshforge::weights::weld::{extract, weld, Shells};
use meshforge::weights::{
    auto_weights_with, AutoWeightsOptions,
    transfer_weights_prepared, Influences4, SkinnedMeshRef, TransferOptions, TransferSource,
    TriMeshRef,
};
use meshforge::Point3;
use std::alloc::{GlobalAlloc, Layout, System};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

mod crease;
mod drape;
mod det;

struct Counting;
static CUR: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards to the system allocator unchanged and only updates counters.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            let c = CUR.fetch_add(l.size(), Relaxed) + l.size();
            PEAK.fetch_max(c, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l);
        CUR.fetch_sub(l.size(), Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = System.realloc(p, l, new);
        if !q.is_null() {
            if new >= l.size() {
                let c = CUR.fetch_add(new - l.size(), Relaxed) + (new - l.size());
                PEAK.fetch_max(c, Relaxed);
            } else {
                CUR.fetch_sub(l.size() - new, Relaxed);
            }
        }
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn mark() -> usize {
    let c = CUR.load(Relaxed);
    PEAK.store(c, Relaxed);
    c
}
fn peak_since(base: usize) -> f64 {
    (PEAK.load(Relaxed).saturating_sub(base)) as f64 / (1 << 20) as f64
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn live_mb() -> f64 {
    CUR.load(Relaxed) as f64 / (1 << 20) as f64
}

/// wasm linear memory size in MB (it only grows: the high-water mark so
/// far); `None` on native.
fn linmem_mb() -> Option<f64> {
    #[cfg(target_arch = "wasm32")]
    {
        Some(core::arch::wasm32::memory_size(0) as f64 * 65536.0 / (1 << 20) as f64)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

fn fmt_lin() -> String {
    linmem_mb().map_or("-".into(), |m| format!("{m:.1}"))
}

struct Bone {
    a: Point3,
    b: Point3,
}

fn bones_of(scene: &meshforge::Scene) -> Vec<Bone> {
    let Some(sk) = scene.skeletons.first() else {
        return Vec::new();
    };
    let pos = |i: usize| {
        let m = &sk.bones[i].bind;
        [m[12], m[13], m[14]]
    };
    let skip = |n: &str| {
        n == "Root" || n.starts_with("ik_") || n.starts_with("socket_") || n.contains("weapon")
    };
    let mut out = Vec::new();
    for (i, b) in sk.bones.iter().enumerate() {
        if let Some(p) = b.parent {
            if !skip(&b.name) && !skip(&sk.bones[p as usize].name) {
                out.push(Bone {
                    a: pos(p as usize),
                    b: pos(i),
                });
            }
        }
    }
    out
}

fn seg_closest(p: Point3, s: &Bone) -> (Point3, f32) {
    let d = [s.b[0] - s.a[0], s.b[1] - s.a[1], s.b[2] - s.a[2]];
    let w = [p[0] - s.a[0], p[1] - s.a[1], p[2] - s.a[2]];
    let dd = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    let t = if dd > 0.0 {
        ((w[0] * d[0] + w[1] * d[1] + w[2] * d[2]) / dd).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let c = [s.a[0] + t * d[0], s.a[1] + t * d[1], s.a[2] + t * d[2]];
    let e = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
    (c, e[0] * e[0] + e[1] * e[1] + e[2] * e[2])
}

#[derive(Default)]
struct Row {
    label: String,
    tris: usize,
    verts: usize,
    weld_ms: f64,
    lap_ms: f64,
    flips: usize,
    nonmanifold: usize,
    bvh_ms: f64,
    rays_ms: f64,
    visible: f64,
    symbolic_ms: f64,
    numeric_ms: f64,
    supernodal: bool,
    factor_mb: f64,
    factor_peak_mb: f64,
    solve_ms: f64,
    solve_peak_mb: f64,
    pipeline_peak_mb: f64,
    pcg_ms: f64,
    pcg_iters: usize,
}

fn run(
    label: &str,
    pos: &[Point3],
    tris_in: &[[u32; 3]],
    bones: &[Bone],
    nrhs: usize,
    pcg: bool,
    verbose: bool,
) -> Row {
    let mut row = Row {
        label: label.to_string(),
        tris: tris_in.len(),
        ..Default::default()
    };
    let base = mark();
    let idx: Vec<u32> = tris_in.iter().flatten().copied().collect();
    let base = base.max(mark());
    let t = Instant::now();
    let b0 = mark();
    let w = weld(&TriMeshRef::new(pos, &idx), 1e-5);
    row.weld_ms = ms(t);
    if verbose {
        eprintln!(
            "  [{label}] weld peak {:.1} MB, live {:.1} MB",
            peak_since(b0),
            (CUR.load(Relaxed) - b0) as f64 / 1048576.0
        );
    }
    let n = w.num_vertices();
    row.verts = n;

    let t = Instant::now();
    let b0 = mark();
    let lap: Laplacian = robust_laplacian(&w.positions, &w.tris, &LaplacianOptions::default());
    row.lap_ms = ms(t);
    if verbose {
        eprintln!(
            "  [{label}] laplacian peak {:.1} MB, live {:.1} MB",
            peak_since(b0),
            (CUR.load(Relaxed) - b0) as f64 / 1048576.0
        );
    }
    row.flips = lap.stats.flips;
    row.nonmanifold = lap.stats.nonmanifold_edges;

    // Proxy heat attachment: nearest bone segment (brute force, untimed).
    let mut target = vec![[0f32; 3]; n];
    let mut h = vec![0f64; n];
    let mut owner = vec![0u16; n];
    for v in 0..n {
        let mut best = (f32::INFINITY, 0usize, [0f32; 3]);
        for (b, s) in bones.iter().enumerate() {
            let (c, d2) = seg_closest(w.positions[v], s);
            if d2 < best.0 {
                best = (d2, b, c);
            }
        }
        target[v] = best.2;
        owner[v] = best.1 as u16;
        h[v] = 1.0 / (best.0 as f64).max(1e-8);
    }

    let t = Instant::now();
    let b0 = mark();
    let bvh = Bvh::new(&w.positions, &w.tris);
    row.bvh_ms = ms(t);
    if verbose {
        eprintln!(
            "  [{label}] bvh peak {:.1} MB, live {:.1} MB",
            peak_since(b0),
            (CUR.load(Relaxed) - b0) as f64 / 1048576.0
        );
    }
    let t = Instant::now();
    let mut vis = 0usize;
    for v in 0..n {
        let o = w.positions[v];
        let d = [
            target[v][0] - o[0],
            target[v][1] - o[1],
            target[v][2] - o[2],
        ];
        if !bvh.intersect_any(o, d, 1e-3, 1.0) {
            vis += 1;
        }
    }
    row.rays_ms = ms(t);
    row.visible = vis as f64 / n.max(1) as f64;

    // A = K + M·H.
    let mut a = lap.stiffness.clone();
    let mh: Vec<f64> = lap.mass.iter().zip(&h).map(|(m, h)| m * h).collect();
    a.add_diag(&mh);
    drop(bvh);

    let fbase = mark();
    let t = Instant::now();
    let an = LltAnalysis::new(&a).expect("analysis");
    row.symbolic_ms = ms(t);
    row.supernodal = an.is_supernodal();
    let t = Instant::now();
    let llt: FaerLlt = an.factor(&a).expect("SPD");
    row.numeric_ms = ms(t);
    row.factor_peak_mb = peak_since(fbase);
    row.factor_mb = llt.memory_bytes() as f64 / (1 << 20) as f64;

    // 80 bones, solved in batches of 16, folded into a top-8 (as W2 will).
    let nb = bones.len().max(1);
    let sbase = mark();
    let t = Instant::now();
    let mut topk = TopK::new(n, 8);
    let mut buf = vec![0f64; n * RHS_BATCH];
    let mut done = 0;
    while done < nrhs {
        let k = RHS_BATCH.min(nrhs - done);
        let ids: Vec<u16> = (0..k).map(|c| ((done + c) % nb) as u16).collect();
        let cols = &mut buf[..n * k];
        for (c, &b) in ids.iter().enumerate() {
            for v in 0..n {
                cols[c * n + v] = if owner[v] == b { mh[v] } else { 0.0 };
            }
        }
        llt.solve_in_place(cols, k);
        topk.fold_batch(&ids, cols, None);
        done += k;
    }
    let sw = topk.into_skin_weights();
    row.solve_ms = ms(t);
    row.solve_peak_mb = peak_since(sbase);
    if verbose {
        eprintln!(
            "  [{label}] before solve live {:.1} MB above base",
            (sbase - base) as f64 / 1048576.0
        );
    }
    std::hint::black_box(&sw);
    drop(sw);
    drop(buf);

    if pcg {
        let p = Pcg::new(
            &a,
            PcgOptions {
                rel_tol: 1e-6,
                ..Default::default()
            },
        );
        let mut cols = vec![0f64; n * nrhs];
        for c in 0..nrhs {
            let b = (c % nb) as u16;
            for v in 0..n {
                cols[c * n + v] = if owner[v] == b { mh[v] } else { 0.0 };
            }
        }
        let t = Instant::now();
        let st = p.solve_in_place_stats(&mut cols, nrhs);
        row.pcg_ms = ms(t);
        row.pcg_iters = st.iterations;
    }
    drop(llt);
    row.pipeline_peak_mb = peak_since(base);
    row
}

/// One material's triangles with weights (hlab GLBs: skin, clothes, hair).
struct Part {
    p: Vec<Point3>,
    i: Vec<u32>,
    w: Vec<Influences4>,
}

fn parts_of(scene: &meshforge::Scene) -> Option<(Part, Vec<Part>)> {
    let obj = scene
        .objects
        .iter()
        .find(|o| o.mesh.skin_weights().is_some())?;
    let m = &obj.mesh;
    let (j, w) = m.skin_weights()?.to_fixed4();
    let rows: Vec<Influences4> = j.into_iter().zip(w).collect();
    let mat = m
        .attr(meshforge::AttrDomain::Face, "material")
        .and_then(|a| a.as_i32());
    let mut faces = Vec::new();
    for f in m.faces() {
        let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32).collect();
        let k = mat.map_or(0, |a| a[f.index()]);
        for t in 1..vs.len().saturating_sub(1) {
            faces.push((k, [vs[0], vs[t], vs[t + 1]]));
        }
    }
    let pos = m.positions();
    let sub = |keep: &dyn Fn(i32) -> bool| {
        let mut map = vec![u32::MAX; pos.len()];
        let mut part = Part {
            p: Vec::new(),
            i: Vec::new(),
            w: Vec::new(),
        };
        for (k, t) in &faces {
            if keep(*k) {
                for &v in t {
                    if map[v as usize] == u32::MAX {
                        map[v as usize] = part.p.len() as u32;
                        part.p.push(pos[v as usize]);
                        part.w.push(rows[v as usize]);
                    }
                    part.i.push(map[v as usize]);
                }
            }
        }
        part
    };
    let nmat = faces.iter().map(|f| f.0).max().unwrap_or(0).max(0) + 1;
    Some((
        sub(&|_| true),
        (0..nmat).map(|k| sub(&|x| x == k)).collect(),
    ))
}

/// W3 transfer timing: prepare the source once, then one call per part.
/// Two cases: whole mesh -> every material part (matching dominates), and
/// the cut skin -> clothes (a third of the garment inpainted).
fn run_transfer(name: &str, scene: &meshforge::Scene) {
    let Some((all, parts)) = parts_of(scene) else {
        eprintln!("{name}: no skinned mesh");
        return;
    };
    let opts = TransferOptions::default();
    let base = mark();
    let t = Instant::now();
    let src = SkinnedMeshRef {
        mesh: TriMeshRef::new(&all.p, &all.i),
        weights: &all.w,
    };
    let prep = TransferSource::new(&src).expect("valid source");
    let prep_ms = ms(t);
    let t = Instant::now();
    let mut verts = 0;
    for part in &parts {
        let dst = TriMeshRef::new(&part.p, &part.i);
        let (o, _) = transfer_weights_prepared(&prep, &dst, &opts).expect("transfer");
        verts += o.weights.len();
        std::hint::black_box(&o);
    }
    let parts_ms = ms(t);
    let peak = peak_since(base);
    drop(prep);
    // Cut skin -> clothes: inpainting-heavy.
    let (mut inp_ms, mut inp_peak, mut inp_n) = (0.0, 0.0, 0);
    if parts.len() > 1 {
        let skin = &parts[0];
        let b0 = mark();
        let t = Instant::now();
        let src = SkinnedMeshRef {
            mesh: TriMeshRef::new(&skin.p, &skin.i),
            weights: &skin.w,
        };
        let prep = TransferSource::new(&src).expect("valid source");
        let dst = TriMeshRef::new(&parts[1].p, &parts[1].i);
        let (o, st) = transfer_weights_prepared(&prep, &dst, &opts).expect("transfer");
        inp_ms = ms(t);
        inp_peak = peak_since(b0);
        inp_n = st.shells.iter().map(|s| s.inpainted).sum::<usize>();
        std::hint::black_box(&o);
    }
    println!(
        "{:<26} {:>7} {:>6} | {:>7.2} {:>3} {:>6} {:>8.2} {:>7.1} | {:>8.2} {:>6} {:>7.1}",
        name,
        all.i.len() / 3,
        all.p.len(),
        prep_ms,
        parts.len(),
        verts,
        parts_ms,
        peak,
        inp_ms,
        inp_n,
        inp_peak
    );
}

/// Mesh and skeleton for `--auto`.
struct AutoInput {
    pos: Vec<Point3>,
    idx: Vec<u32>,
    skel: meshforge::Skeleton,
}

fn auto_from_glb(bytes: &[u8]) -> Option<AutoInput> {
    let scene = meshforge::io::gltf::import(bytes).ok()?;
    let mut a = AutoInput {
        pos: Vec::new(),
        idx: Vec::new(),
        skel: meshforge::Skeleton::new(),
    };
    for o in &scene.objects {
        if o.mesh.skin_weights().is_none() {
            continue;
        }
        if a.skel.is_empty() {
            a.skel = scene.skeletons[o.skeleton?].clone();
        }
        let m = &o.mesh;
        let off = a.pos.len() as u32;
        a.pos.extend_from_slice(m.positions());
        for f in m.faces() {
            let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32 + off).collect();
            for t in 1..vs.len().saturating_sub(1) {
                a.idx.extend_from_slice(&[vs[0], vs[t], vs[t + 1]]);
            }
        }
    }
    (!a.pos.is_empty()).then_some(a)
}

fn cc0_root() -> Option<PathBuf> {
    [
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../testdata/cc0/makehuman"),
        PathBuf::from("testdata/cc0/makehuman"),
        PathBuf::from("/cc0/makehuman"),
    ]
    .into_iter()
    .find(|p| p.join("skeleton.txt").exists())
}

fn obj_into(text: &str, a: &mut AutoInput) {
    let off = a.pos.len() as u32;
    for l in text.lines() {
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => {
                let v: Vec<f32> = it.take(3).filter_map(|x| x.parse().ok()).collect();
                a.pos.push([v[0], v[1], v[2]]);
            }
            Some("f") => {
                let f: Vec<u32> = it
                    .filter_map(|x| x.split('/').next()?.parse::<u32>().ok())
                    .map(|i| i - 1 + off)
                    .collect();
                for k in 1..f.len().saturating_sub(1) {
                    a.idx.extend_from_slice(&[f[0], f[k], f[k + 1]]);
                }
            }
            _ => {}
        }
    }
}

/// CC0 MakeHuman body tier plus its shorts and top (testdata/cc0/makehuman).
fn auto_from_cc0(tier: &str) -> Option<AutoInput> {
    let d = cc0_root()?;
    let mut a = AutoInput {
        pos: Vec::new(),
        idx: Vec::new(),
        skel: meshforge::Skeleton::new(),
    };
    for f in [format!("body_{tier}.obj"), "shorts.obj".into(), "top.obj".into()] {
        obj_into(&std::fs::read_to_string(d.join(f)).ok()?, &mut a);
    }
    for l in std::fs::read_to_string(d.join("skeleton.txt")).ok()?.lines() {
        if l.starts_with('#') || l.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        let parent: i32 = f[1].parse().ok()?;
        let p: Vec<f32> = f[2..5].iter().filter_map(|x| x.parse().ok()).collect();
        let mut m = meshforge::math::MAT4_IDENTITY;
        m[12] = p[0];
        m[13] = p[1];
        m[14] = p[2];
        a.skel
            .add_bone(f[0], (parent >= 0).then_some(parent as u16), m)
            .ok()?;
    }
    Some(a)
}

/// W2: auto_weights end to end; best time of `repeat`, peak heap of the call.
fn run_auto(name: &str, a: &AutoInput, repeat: usize, dump_weights: bool) {
    let mesh = TriMeshRef::new(&a.pos, &a.idx);
    let opts = AutoWeightsOptions::default();
    let mut best = f64::INFINITY;
    let mut peak = 0f64;
    let mut out = None;
    for _ in 0..repeat.max(1) {
        drop(out.take());
        let base = mark();
        let t = Instant::now();
        let o = auto_weights_with(&mesh, &a.skel, &opts).expect("auto_weights");
        best = best.min(ms(t));
        peak = peak.max(peak_since(base));
        out = Some(o);
    }
    let o = out.unwrap();
    if dump_weights {
        // Raw f32 weights (4 joints u16 + 4 weights f32 per vertex) on
        // stdout's side channel: the file given by BENCH_WEIGHTS_OUT.
        if let Ok(path) = std::env::var("BENCH_WEIGHTS_OUT") {
            let mut b = Vec::with_capacity(o.weights.len() * 24);
            for (j, w) in &o.weights {
                for x in j {
                    b.extend_from_slice(&x.to_le_bytes());
                }
                for x in w {
                    b.extend_from_slice(&x.to_le_bytes());
                }
            }
            let f = format!("{path}.{}.w4", name.replace('/', "_"));
            std::fs::write(&f, b).expect("write weights");
        }
    }
    let r = &o.report;
    let stage = |n: &str| r.timings_ms.iter().find(|x| x.0 == n).map_or(0.0, |x| x.1);
    let tier_ok = |t: f64, mb: f64| if best <= t && peak <= mb { "ok" } else { "--" };
    println!(
        "{:<26} {:>7} {:>6} {:>4} {:>5} | {:>8.1} {:>7.1} {:>6} | {:>6.1} {:>6.1} {:>6.1} {:>6.1} {:>6.1} {:>6.1} | {:>5} {:>4} {:>4}",
        name,
        a.idx.len() / 3,
        a.pos.len(),
        a.skel.len(),
        r.shells.len(),
        best,
        peak,
        fmt_lin(),
        stage("attach"),
        stage("factor"),
        stage("solve"),
        stage("passes"),
        stage("shell passes"),
        r.total_ms() - stage("attach") - stage("factor") - stage("solve") - stage("passes") - stage("shell passes"),
        tier_ok(80.0, 15.0),
        tier_ok(150.0, 30.0),
        tier_ok(1000.0, 80.0),
    );
}



/// Raw in-memory input (positions, indices, skeleton), little-endian, so
/// wasm can run auto_weights without the GLB import in the same instance
/// (hlab passes in-memory meshes). Written by `--auto --dump-raw`.
fn raw_write(a: &AutoInput) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(b"MWR1");
    for n in [a.pos.len(), a.idx.len(), a.skel.len()] {
        b.extend_from_slice(&(n as u32).to_le_bytes());
    }
    for p in &a.pos {
        for x in p {
            b.extend_from_slice(&x.to_le_bytes());
        }
    }
    for i in &a.idx {
        b.extend_from_slice(&i.to_le_bytes());
    }
    for bone in &a.skel.bones {
        b.extend_from_slice(&(bone.name.len() as u32).to_le_bytes());
        b.extend_from_slice(bone.name.as_bytes());
        b.extend_from_slice(&bone.parent.map_or(-1i32, |p| p as i32).to_le_bytes());
        for x in bone.bind {
            b.extend_from_slice(&x.to_le_bytes());
        }
    }
    b
}

fn raw_read(b: &[u8]) -> Option<AutoInput> {
    let mut o = 4usize;
    if b.get(..4)? != b"MWR1" {
        return None;
    }
    let u32_at = |o: &mut usize| -> Option<u32> {
        let v = u32::from_le_bytes(b.get(*o..*o + 4)?.try_into().ok()?);
        *o += 4;
        Some(v)
    };
    let (np, ni, nb) = (u32_at(&mut o)?, u32_at(&mut o)?, u32_at(&mut o)?);
    let f = |o: &mut usize| -> Option<f32> {
        let v = f32::from_le_bytes(b.get(*o..*o + 4)?.try_into().ok()?);
        *o += 4;
        Some(v)
    };
    let mut a = AutoInput {
        pos: Vec::with_capacity(np as usize),
        idx: Vec::with_capacity(ni as usize),
        skel: meshforge::Skeleton::new(),
    };
    for _ in 0..np {
        a.pos.push([f(&mut o)?, f(&mut o)?, f(&mut o)?]);
    }
    for _ in 0..ni {
        a.idx.push(u32_at(&mut o)?);
    }
    for _ in 0..nb {
        let l = u32_at(&mut o)? as usize;
        let name = std::str::from_utf8(b.get(o..o + l)?).ok()?.to_string();
        o += l;
        let parent = u32_at(&mut o)? as i32;
        let mut m = [0f32; 16];
        for x in &mut m {
            *x = f(&mut o)?;
        }
        a.skel
            .add_bone(&name, (parent >= 0).then_some(parent as u16), m)
            .ok()?;
    }
    Some(a)
}

fn default_paths() -> Vec<PathBuf> {
    let roots = [
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../testdata/hlab"),
        PathBuf::from("testdata/hlab"),
        PathBuf::from("/hlab"),
    ];
    let mut out = Vec::new();
    for root in roots {
        let Ok(rd) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = rd
            .filter_map(|d| d.ok())
            .map(|d| d.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for d in dirs {
            for tier in ["phone", "game", "hero"] {
                let p = d.join(format!("{tier}.glb"));
                if p.exists() {
                    out.push(p);
                }
            }
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

fn main() {
    let mut pcg = false;
    let mut nrhs = 80;
    let mut repeat = 1usize;
    let mut verbose = false;
    let mut transfer = false;
    let mut auto = false;
    let mut dump_raw = false;
    let mut dump_weights = false;
    let mut paths = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--pcg" => pcg = true,
            "--rhs" => nrhs = args.next().and_then(|s| s.parse().ok()).unwrap_or(80),
            "--repeat" => repeat = args.next().and_then(|s| s.parse().ok()).unwrap_or(1),
            "-v" => verbose = true,
            "--transfer" => transfer = true,
            "--auto" => auto = true,
            "--dump-raw" => dump_raw = true,
            "--dump-weights" => dump_weights = true,
            "--det-hash" => {
                det::run();
                return;
            }
            "--drape" => {
                drape::run_cli(&args.collect::<Vec<_>>());
                return;
            }
            "--crease" => {
                crease::run(&args.collect::<Vec<_>>());
                return;
            }
            _ => paths.push(PathBuf::from(a)),
        }
    }
    if auto {
        if paths.is_empty() {
            paths = ["cc0:phone", "cc0:game", "cc0:full"].map(PathBuf::from).to_vec();
            paths.extend(default_paths());
        }
        println!(
            "{:<26} {:>7} {:>6} {:>4} {:>5} | {:>8} {:>7} {:>6} | {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} | {:>5} {:>4} {:>4}",
            "mesh (auto_weights)", "tris", "verts", "jnt", "shell", "total ms", "peak MB", "lin MB",
            "attach", "factor", "solve", "pass", "shells", "other", "phone", "game", "hero"
        );
        for p in &paths {
            let s = p.to_string_lossy();
            let ibase = mark();
            let (name, input) = if let Some(tier) = s.strip_prefix("cc0:") {
                (format!("cc0-makehuman/{tier}+gar"), auto_from_cc0(tier))
            } else {
                let name = format!(
                    "{}/{}",
                    p.parent()
                        .and_then(Path::file_name)
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default(),
                    p.file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default()
                );
                let input = if s.ends_with(".raw") {
                    std::fs::read(p).ok().and_then(|b| raw_read(&b))
                } else {
                    std::fs::read(p).ok().and_then(|b| auto_from_glb(&b))
                };
                (name, input)
            };
            eprintln!(
                "  [{name}] input: heap peak {:.1} MB, live {:.1} MB, linear memory {} MB",
                peak_since(ibase),
                live_mb() - ibase as f64 / (1 << 20) as f64,
                fmt_lin()
            );
            if dump_raw {
                if let Some(a) = &input {
                    let out = p.with_extension("raw");
                    std::fs::write(&out, raw_write(a)).expect("write raw");
                    eprintln!("  wrote {}", out.display());
                    continue;
                }
            }
            match input {
                Some(a) => run_auto(&name, &a, repeat, dump_weights),
                None => eprintln!("{name}: cannot load (missing file or no skinned mesh)"),
            }
        }
        return;
    }
    if paths.is_empty() {
        paths = default_paths();
    }
    if paths.is_empty() {
        eprintln!("SKIP: no hlab samples (run scripts/fetch-hlab-samples.sh)");
        return;
    }
    if transfer {
        println!(
            "{:<26} {:>7} {:>6} | {:>7} {:>3} {:>6} {:>8} {:>7} | {:>8} {:>6} {:>7}",
            "mesh (transfer)",
            "tris",
            "verts",
            "prep ms",
            "prt",
            "dst v",
            "parts ms",
            "peak MB",
            "skin->cl",
            "inp v",
            "peak MB"
        );
        for p in &paths {
            let Ok(bytes) = std::fs::read(p) else {
                eprintln!("cannot read {}", p.display());
                continue;
            };
            let scene = meshforge::io::gltf::import(&bytes).expect("glb import");
            drop(bytes);
            let name = format!(
                "{}/{}",
                p.parent()
                    .and_then(Path::file_name)
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default(),
                p.file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default()
            );
            for _ in 0..repeat {
                run_transfer(&name, &scene);
            }
        }
        return;
    }
    println!(
        "{:<26} {:>7} {:>6} | {:>6} {:>6} {:>6} | {:>6} {:>7} {:>5} | {:>6} {:>6} {:>2} {:>7} {:>7} | {:>7} {:>6} | {:>7}{}",
        "mesh", "tris", "verts", "weld", "lapl", "flips", "bvh", "rays", "vis%", "symb", "numer", "SN", "L MB", "fac pk", "solve", "sol pk", "pipe pk",
        if pcg { "  pcg ms (iters)" } else { "" }
    );
    for p in paths {
        let Ok(bytes) = std::fs::read(&p) else {
            eprintln!("cannot read {}", p.display());
            continue;
        };
        let scene = meshforge::io::gltf::import(&bytes).expect("glb import");
        drop(bytes);
        let bones = bones_of(&scene);
        let name = format!(
            "{}/{}",
            p.parent()
                .and_then(Path::file_name)
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
            p.file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default()
        );
        // All objects merged into one triangle list (hlab GLBs: body + garments).
        let mut pos = Vec::new();
        let mut tris = Vec::new();
        for o in &scene.objects {
            let t = o.mesh.to_tri_mesh();
            let off = pos.len() as u32;
            pos.extend_from_slice(&t.positions);
            tris.extend(
                t.indices
                    .chunks_exact(3)
                    .map(|c| [c[0] + off, c[1] + off, c[2] + off]),
            );
        }
        drop(scene);
        for rep in 0..repeat {
            let tag = if repeat > 1 {
                format!("#{}", rep + 1)
            } else {
                String::new()
            };
            let rows = {
                let mut rows = vec![run(
                    &format!("{name} all{tag}"),
                    &pos,
                    &tris,
                    &bones,
                    nrhs,
                    pcg,
                    verbose,
                )];
                // Largest shell by area (the body).
                let idx: Vec<u32> = tris.iter().flatten().copied().collect();
                let w = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
                let sh = Shells::new(&w.positions, &w.tris);
                // Largest shell by triangle count. In these post-cut samples that
                // is the head (the torso and limbs under the clothes are deleted).
                let big =
                    (0..sh.count()).max_by_key(|&s| (sh.shell_tris(s).len(), std::cmp::Reverse(s)));
                if let Some(s) = big {
                    if sh.count() > 1 {
                        let sub = extract(&w.positions, &w.tris, sh.shell_tris(s));
                        rows.push(run(
                            &format!("{name} shell{tag}"),
                            &sub.positions,
                            &sub.tris,
                            &bones,
                            nrhs,
                            pcg,
                            verbose,
                        ));
                    }
                }
                rows
            };
            for r in rows {
                println!(
                "{:<26} {:>7} {:>6} | {:>6.1} {:>6.1} {:>6} | {:>6.1} {:>7.1} {:>5.1} | {:>6.1} {:>6.1} {:>2} {:>7.1} {:>7.1} | {:>7.1} {:>6.1} | {:>7.1}{}",
                r.label, r.tris, r.verts, r.weld_ms, r.lap_ms, r.flips, r.bvh_ms, r.rays_ms, 100.0 * r.visible,
                r.symbolic_ms, r.numeric_ms, if r.supernodal { "S" } else { "s" }, r.factor_mb, r.factor_peak_mb,
                r.solve_ms, r.solve_peak_mb, r.pipeline_peak_mb,
                if pcg { format!("  {:>8.1} ({})", r.pcg_ms, r.pcg_iters) } else { String::new() }
            );
                let _ = r.nonmanifold;
            }
        }
    }
}
