//! Output hashes of `decimate` (default options, Hausdorff guard on unless
//! `--no-guard`) on the decimate-quality inputs, for same-output checks of
//! speed changes: two builds print the same lines iff every output mesh
//! (positions, faces, attributes, skin; as exported .glb bytes) is equal.
//!
//! ```sh
//! cargo run --release -p meshforge-bench --bin decimate-hash -- [--only sphere,body,hlab] [--threads 4]
//! ```
//!
//! Inputs: the spheres and seam grid of decimate-quality at 50 % and 10 %,
//! the CC0 body (with its base layer in the scene; only the body is
//! decimated and hashed), and hlab samples from the git-ignored
//! `testdata/hlab/` at their shipped tiers' triangle counts. Nothing is
//! written to disk.

use meshforge::attr::AttrDomain;
use meshforge::io::gltf::{export_glb, import_with, ImportOptions};
use meshforge::io::obj::import_obj;
use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
use meshforge::{Mesh, Scene};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn obj(path: &Path) -> Mesh {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    import_obj(&b).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn noisy(mut m: Mesh, amp: f32) -> Mesh {
    let mut s = 12345u32;
    for p in m.positions_mut() {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        let r = 1.0 + amp * ((s % 2001) as f32 / 1000.0 - 1.0);
        *p = [p[0] * r, p[1] * r, p[2] * r];
    }
    m
}

fn seam_grid() -> Mesh {
    let mut m = Mesh::grid(100, 100, 2.0, 2.0);
    let faces: Vec<_> = m.faces().collect();
    let mut uv = m
        .attr(AttrDomain::Corner, "uv0")
        .cloned()
        .expect("grid has uv0");
    for f in faces {
        let right = m.face_centroid(f)[0] > 0.0;
        for h in m.face_halfedges(f).collect::<Vec<_>>() {
            let p = m.position(m.from_vertex(h));
            let (u, v) = (p[0] * 0.5 + 0.5, p[1] * 0.5 + 0.5);
            uv.as_vec2_mut().expect("vec2")[h.index()] = if right {
                [0.55 + 0.9 * (u - 0.5), v]
            } else {
                [u * 0.9, v]
            };
        }
    }
    m.set_attr(AttrDomain::Corner, "uv0", uv).expect("len");
    for p in m.positions_mut() {
        p[2] = 0.08 * (3.0 * p[0]).sin() * (2.0 * p[1]).cos() + 0.03 * (9.0 * p[1]).sin();
    }
    m
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn main() {
    let mut threads = 4;
    let mut only: Vec<String> = Vec::new();
    let mut opts = DecimateOptions::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut v = || it.next().expect("value");
        match a.as_str() {
            "--threads" => threads = v().parse().expect("n"),
            "--only" => only = v().split(',').map(String::from).collect(),
            "--no-guard" => opts.hausdorff_guard = false,
            x => panic!("unknown flag {x}"),
        }
    }
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()
        .expect("pool");
    let want = |n: &str| only.is_empty() || only.iter().any(|o| n.starts_with(o.as_str()));
    // (name, scene, object, targets)
    let mut cases: Vec<(String, Scene, String, Vec<DecimateTarget>)> = Vec::new();
    let ratios = vec![DecimateTarget::Ratio(0.5), DecimateTarget::Ratio(0.1)];
    let mut single = |name: &str, m: Mesh| {
        if want(name) {
            cases.push((
                name.into(),
                Scene::from_mesh(name, m),
                name.into(),
                ratios.clone(),
            ));
        }
    };
    let mut plain = Mesh::uv_sphere(1.0, 128, 64);
    plain.remove_attr(AttrDomain::Corner, "uv0");
    single("plain_sphere", plain);
    single("sphere", Mesh::uv_sphere(1.0, 128, 64));
    single("noisy_sphere", noisy(Mesh::uv_sphere(1.0, 128, 64), 0.01));
    single("seam_grid", seam_grid());
    if want("bench_sphere") {
        let mut m = Mesh::uv_sphere(1.0, 1024, 512);
        m.remove_attr(AttrDomain::Corner, "uv0");
        single("bench_sphere", m);
    }
    if want("body") {
        let dir = root().join("testdata/cc0/makehuman");
        let mut s = Scene::new();
        s.add_object("body", obj(&dir.join("body_full.obj")), None);
        // Base layer: always in the same scene as the body.
        s.add_object("shorts", obj(&dir.join("shorts.obj")), None);
        s.add_object("top", obj(&dir.join("top.obj")), None);
        cases.push(("body".into(), s, "body".into(), ratios.clone()));
    }
    if want("hlab") {
        let dir = root().join("testdata/hlab");
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
            .unwrap_or_default();
        dirs.sort();
        if dirs.is_empty() {
            eprintln!("SKIP hlab: {} not found", dir.display());
        }
        for d in dirs {
            let name = format!("hlab/{}", d.file_name().unwrap().to_string_lossy());
            if !want(&name) {
                continue;
            }
            let Ok(hero) = std::fs::read(d.join("hero.glb")) else {
                continue;
            };
            let (scene, _) = import_with(&hero, &ImportOptions::default(), None).expect("hero");
            let object = scene.objects[0].name.clone();
            let mut targets = Vec::new();
            for tier in ["mobile", "game", "phone", "crowd"] {
                let Ok(b) = std::fs::read(d.join(format!("{tier}.glb"))) else {
                    continue;
                };
                let (ts, _) = import_with(&b, &ImportOptions::default(), None).expect("tier");
                let m = &ts.objects[0].mesh;
                targets.push(DecimateTarget::Triangles(m.triangulate().len()));
            }
            cases.push((name, scene, object, targets));
        }
    }
    for (name, scene, object, targets) in cases {
        let src = scene
            .objects
            .iter()
            .find(|o| o.name == object)
            .expect("object")
            .mesh
            .clone();
        for t in targets {
            let mut m = src.clone();
            let t0 = Instant::now();
            let r = decimate(&mut m, t, &opts).expect("decimate");
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            let bytes = export_glb(&Scene::from_mesh("out", m)).expect("export");
            println!(
                "{name} {t:?}: tris {} -> {} collapses {} max_err {:e} hash {:016x} ({ms:.0} ms)",
                r.triangles_before,
                r.triangles_after,
                r.collapses,
                r.max_error,
                fnv(&bytes)
            );
        }
    }
}
