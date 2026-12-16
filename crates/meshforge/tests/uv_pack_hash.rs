//! Packed UVs at ordinary margins, pinned bit for bit: the wide-margin work
//! on the packer (coarser rasters, margin retries) must not move them.

#![cfg(feature = "uv")]

use meshforge::attr::AttrDomain;
use meshforge::uv::{unwrap, ChartMode, UnwrapOptions, UvQuality};
use meshforge::Mesh;

/// `n` separate triangles of mixed size and orientation (one chart each).
fn soup(n: usize, seed: u64) -> Mesh {
    let mut s = seed;
    let mut rnd = move || {
        s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (s >> 33) as f32 / (1u64 << 31) as f32
    };
    let mut pos = Vec::new();
    let mut faces = Vec::new();
    for i in 0..n as u32 {
        let c = [4.0 * rnd(), 4.0 * rnd(), 4.0 * rnd()];
        let r = 0.05 + 0.3 * rnd();
        for _ in 0..3 {
            pos.push([
                c[0] + r * (rnd() - 0.5),
                c[1] + r * (rnd() - 0.5),
                c[2] + r * (rnd() - 0.5),
            ]);
        }
        faces.push([3 * i, 3 * i + 1, 3 * i + 2]);
    }
    Mesh::from_polygons(&pos, &faces).unwrap()
}

/// FNV-1a over the bits of every corner UV, face by face.
fn uv_hash(m: &Mesh) -> u64 {
    let uv = m
        .attr(AttrDomain::Corner, "uv0")
        .unwrap()
        .as_vec2()
        .unwrap();
    let mut h = 0xcbf29ce484222325u64;
    for f in m.faces() {
        for c in m.face_halfedges(f) {
            for x in uv[c.index()] {
                for b in x.to_bits().to_le_bytes() {
                    h = (h ^ b as u64).wrapping_mul(0x100000001b3);
                }
            }
        }
    }
    h
}

#[test]
fn ordinary_margin_layouts_are_unchanged() {
    // Recorded on main before the wide-margin fix (a148581), x86_64 Linux.
    // Torus re-pinned on branch perf-uv: ARAP now stops at a 1e-3 relative
    // step (was 1e-5) and its local step uses sqrt instead of hypot.
    // perf-uv-small: standard packing on a 150k-texel floor (was 250k), the
    // few-chart extras up to 5 charts, patches from 4096 faces: cube, torus
    // and soup Auto re-pinned; project unchanged.
    // Cube and torus re-pinned on perf-uv-seg: the standard quality default
    // (sharp-edge cuts, ARAP only on stretched charts) and the packer's
    // extra strategies; the soup (one chart per triangle, > 64 charts) and
    // project mode are unchanged.
    // The layouts use sin/cos/atan2 from the platform libm, so other
    // targets may differ in the last bit: there the hashes are printed only.
    let cases: [(&str, Mesh, ChartMode, f32, u64); 8] = [
        (
            "cube",
            Mesh::cube(1.0),
            ChartMode::Auto,
            0.005,
            0xefee535582c56e61,
        ),
        (
            "cube",
            Mesh::cube(1.0),
            ChartMode::Auto,
            0.02,
            0x5471cbdc13c314b1,
        ),
        (
            "torus",
            Mesh::torus(0.5, 0.15, 24, 12),
            ChartMode::Auto,
            0.005,
            0xfca00a66668746ab,
        ),
        (
            "torus",
            Mesh::torus(0.5, 0.15, 24, 12),
            ChartMode::Auto,
            0.02,
            0x2e74ff4156c7da7b,
        ),
        (
            "soup152",
            soup(152, 7),
            ChartMode::Auto,
            0.005,
            0x0882efa6b43efd8f,
        ),
        (
            "soup152",
            soup(152, 7),
            ChartMode::Auto,
            0.02,
            0x2c157a803fbe5367,
        ),
        (
            "soup152",
            soup(152, 7),
            ChartMode::Project,
            0.005,
            0x9e0b1054d2a95d7e,
        ),
        (
            "soup152",
            soup(152, 7),
            ChartMode::Project,
            0.02,
            0x3f122ed44ee5d95b,
        ),
    ];
    let mut bad = Vec::new();
    for (name, mut m, charts, margin, want) in cases {
        unwrap(
            &mut m,
            &UnwrapOptions {
                charts,
                margin,
                ..Default::default()
            },
        )
        .unwrap();
        let got = uv_hash(&m);
        println!("UVHASH (\"{name}\", {charts:?}, {margin}, {got:#018x})");
        if got != want {
            bad.push((name, charts, margin, got, want));
        }
    }
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        assert!(bad.is_empty(), "packed UVs moved: {bad:?}");
    }
}

/// A cube-sphere of `6 n²` quads: integer grid points normalised with `sqrt`
/// only, so the input is bit-identical on every target (unlike the
/// `sin`/`cos` primitives).
fn cube_sphere(n: u32) -> Mesh {
    let mut pos: Vec<[f32; 3]> = Vec::new();
    let mut faces: Vec<[u32; 4]> = Vec::new();
    let mut idx = std::collections::HashMap::new();
    let n = n as i64;
    for axis in 0..3 {
        for sign in [-1i64, 1] {
            for i in 0..n {
                for j in 0..n {
                    let q = |a: i64, b: i64| {
                        let mut p = [0i64; 3];
                        p[axis] = sign * n;
                        p[(axis + 1) % 3] = 2 * a - n;
                        p[(axis + 2) % 3] = 2 * b - n;
                        p
                    };
                    let mut c = [q(i, j), q(i + 1, j), q(i + 1, j + 1), q(i, j + 1)];
                    if sign < 0 {
                        c.reverse();
                    }
                    faces.push(c.map(|p| {
                        *idx.entry(p).or_insert_with(|| {
                            let v = p.map(|x| x as f64);
                            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                            pos.push(v.map(|x| (x / l) as f32));
                            (pos.len() - 1) as u32
                        })
                    }));
                }
            }
        }
    }
    Mesh::from_polygons(&pos, &faces).unwrap()
}

/// Meshes from 2048 faces segment on patches (`uv/segment_patch.rs`,
/// standard quality). Pinned like the layouts above; with the `rayon`
/// feature also checked identical in pools of 1, 2, 4 and 8 threads. The cube-sphere (bit-identical input everywhere) is
/// pinned on every target, wasm32 included; the `sin`/`cos` primitives
/// only on x86_64 Linux (their inputs differ in the last bits elsewhere).
#[test]
fn patch_path_layouts_are_pinned_and_thread_independent() {
    type Case = (&'static str, fn() -> Mesh, u64, bool);
    // torus256x128 re-pinned on perf-uv-smallseg: the patch angle now scales
    // with the angle between neighbouring faces (3 x 2.8 = 8.4 degrees on
    // this torus, was 5); the cube-sphere and the 256 x 128 sphere keep 5
    // degrees and 16-face patches, so their layouts are unchanged.
    // cube_sphere74, sphere256x128 and torus256x128 (32,768+ faces)
    // re-pinned on parity-uv-6: from 16,384 faces the Lloyd floods run per
    // region (4 regions here; each chart seeded in every region it covers),
    // so the charts differ.
    // cube_sphere52 (16,224 faces, one region) pins the layout just below
    // the threshold; cube_sphere105 (66,150 faces) the 8-region split.
    let cases: [Case; 5] = [
        (
            "cube_sphere52",
            || cube_sphere(52),
            0x36ebb0fade019711,
            true,
        ),
        (
            "cube_sphere105",
            || cube_sphere(105),
            0xb48145589adfab4d,
            true,
        ),
        (
            "cube_sphere74",
            || cube_sphere(74),
            0xd4e9357f5484ed64,
            true,
        ),
        (
            "sphere256x128",
            || Mesh::uv_sphere(1.0, 256, 128),
            // Re-pinned for polar caps and stereographic sector projection.
            0x5ca924173504b13b,
            false,
        ),
        (
            "torus256x128",
            || Mesh::torus(0.5, 0.15, 256, 128),
            0x746f5960bafd2296,
            false,
        ),
    ];
    let run = |make: fn() -> Mesh| {
        let mut m = make();
        assert!(m.num_faces() >= 2048, "the patch path starts at 2048 faces");
        unwrap(&mut m, &UnwrapOptions::default()).unwrap();
        uv_hash(&m)
    };
    let x86 = cfg!(all(target_os = "linux", target_arch = "x86_64"));
    let mut bad = Vec::new();
    for (name, make, want, everywhere) in cases {
        let got = run(make);
        println!("UVHASH patch (\"{name}\", {got:#018x})");
        #[cfg(feature = "rayon")]
        for threads in [1usize, 2, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let h = pool.install(|| run(make));
            assert_eq!(
                h, got,
                "{name}: {threads} threads differ from the default pool"
            );
        }
        if got != want && (everywhere || x86) {
            bad.push((name, got, want));
        }
    }
    assert!(bad.is_empty(), "patch-path UVs moved: {bad:?}");
}

/// `quality: high` keeps the layouts from before the quality presets byte
/// for byte (same charts, flattening and packing): these are main's pins of
/// `ordinary_margin_layouts_are_unchanged` before the standard default.
#[test]
fn high_quality_layouts_equal_the_previous_default() {
    let cases: [(&str, Mesh, u64); 2] = [
        ("cube", Mesh::cube(1.0), 0xbedf51170eded2b2),
        ("torus", Mesh::torus(0.5, 0.15, 24, 12), 0xb0be18bf15869631),
    ];
    let mut bad = Vec::new();
    for (name, mut m, want) in cases {
        unwrap(
            &mut m,
            &UnwrapOptions {
                margin: 0.005,
                quality: UvQuality::High,
                ..Default::default()
            },
        )
        .unwrap();
        let got = uv_hash(&m);
        println!("UVHASH high (\"{name}\", {got:#018x})");
        if got != want {
            bad.push((name, got, want));
        }
    }
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        assert!(bad.is_empty(), "high-quality UVs moved from main: {bad:?}");
    }
}

/// Seam mode (standard quality), pinned: a cube-sphere slit along half a
/// great circle (one strongly stretched disk: SLIM refines it after ARAP)
/// and the same cube-sphere cut at every edge (216 one-face charts: the
/// fast raster packer for 128 or more seam charts). The seams path uses no
/// platform trigonometry (SLIM's SVD and the packer's rectangle rotation
/// are sqrt-only), and the cube-sphere input is bit-identical everywhere,
/// so the hashes are checked on every target, wasm32 included.
#[test]
fn seam_mode_layouts_are_pinned() {
    use meshforge::uv::Flatten;
    let slit = || {
        let mut m = cube_sphere(8);
        let es: Vec<_> = m
            .edges()
            .filter(|&e| {
                let (a, b) = m.edge_vertices(e);
                let (p, q) = (m.position(a), m.position(b));
                p[0] == 0.0 && q[0] == 0.0 && p[2] >= 0.0 && q[2] >= 0.0
            })
            .collect();
        assert!(!es.is_empty());
        for e in es {
            m.set_seam(e, true);
        }
        m
    };
    let all = || {
        let mut m = cube_sphere(6);
        let es: Vec<_> = m.edges().collect();
        for e in es {
            m.set_seam(e, true);
        }
        m
    };
    let cases: [(&str, Mesh, Flatten, u64); 3] = [
        (
            "slit_isometric",
            slit(),
            Flatten::Isometric,
            0x2322de3ecc9b4cb1,
        ),
        (
            "slit_conformal",
            slit(),
            Flatten::Conformal,
            0xe147a0daa3b9e342,
        ),
        ("all_edges", all(), Flatten::Isometric, 0xb1e9ca3a8a5adb12),
    ];
    let mut bad = Vec::new();
    for (name, mut m, flatten, want) in cases {
        let r = unwrap(
            &mut m,
            &UnwrapOptions {
                charts: ChartMode::Seams,
                flatten,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r.flipped, 0, "{name}");
        let got = uv_hash(&m);
        println!("SEAMHASH (\"{name}\", {got:#018x}) charts {}", r.charts);
        if got != want {
            bad.push((name, got, want));
        }
    }
    assert!(bad.is_empty(), "seam layouts moved: {bad:?}");
    // SLIM ran on the slit: its worst stretch is below ARAP's alone
    // (quality high: ARAP on every chart, no SLIM).
    let worst = |quality| {
        let mut m = slit();
        unwrap(
            &mut m,
            &UnwrapOptions {
                charts: ChartMode::Seams,
                quality,
                ..Default::default()
            },
        )
        .unwrap();
        meshforge::uv::measure(&m, "uv0").unwrap().max_stretch
    };
    let (std_max, high_max) = (worst(UvQuality::Standard), worst(UvQuality::High));
    assert!(std_max < high_max, "SLIM {std_max} vs ARAP {high_max}");
}

/// A crumpled `n x n` grid: heights from an integer hash, so the input is
/// bit-identical on every target. One seam chart that folds: the unwrap
/// bisects it many times (deep bisection of a single chart).
fn crumpled(n: u32, amp: f32) -> Mesh {
    let mut pos = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            let mut h = (i as u64).wrapping_mul(0x9e3779b97f4a7c15)
                ^ (j as u64).wrapping_mul(0xc2b2ae3d27d4eb4f);
            h ^= h >> 29;
            h = h.wrapping_mul(0xbf58476d1ce4e5b9);
            h ^= h >> 32;
            let z = (h % 1024) as f32 / 1024.0 * amp;
            pos.push([i as f32 / n as f32, j as f32 / n as f32, z]);
        }
    }
    let w = n + 1;
    let mut faces = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            faces.push([a, a + 1, a + w + 1, a + w]);
        }
    }
    Mesh::from_polygons(&pos, &faces).unwrap()
}

/// Deep bisection of one chart: the pieces of each bisection are flattened
/// in parallel and joined in piece order, so the layout is pinned and the
/// same in pools of 1, 2, 4 and 8 threads.
#[test]
fn deep_bisection_layout_is_pinned_and_thread_independent() {
    let want = 0x51174fa4ccfe1a6bu64;
    let run = || {
        let mut m = crumpled(40, 0.12);
        let r = unwrap(
            &mut m,
            &UnwrapOptions {
                charts: ChartMode::Seams,
                ..Default::default()
            },
        )
        .unwrap();
        (uv_hash(&m), r.splits, r.charts)
    };
    let (got, splits, charts) = run();
    println!("UVHASH deep (\"crumpled40\", {got:#018x}) splits {splits} charts {charts}");
    assert!(splits >= 20, "the case must bisect deeply: {splits} splits");
    #[cfg(feature = "rayon")]
    for threads in [1usize, 2, 4, 8] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        assert_eq!(pool.install(run).0, got, "{threads} threads differ");
    }
    assert_eq!(got, want, "deep-bisection UVs moved: {got:#018x}");
}

/// Timing of single-chart deep bisection (the UV gate runs it with
/// `--ignored` and logs the lines): median of 5 at 1, 4 and 8 threads.
/// With the pieces of each bisection in parallel, more threads must not be
/// slower than one: a loose check (4 or 8 threads at most 1.5x the
/// one-thread median) that catches a serial regression, skipped on a box
/// with fewer than 4 CPUs.
#[cfg(feature = "rayon")]
#[test]
#[ignore]
fn deep_bisection_timing() {
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    if cpus < 4 {
        println!("DEEPTIME thread check skipped: {cpus} CPUs");
    }
    for (name, n) in [("crumpled50", 50u32), ("crumpled100", 100)] {
        let base = crumpled(n, 0.12);
        let mut one = 0.0;
        for threads in [1usize, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let mut ms: Vec<f64> = (0..5)
                .map(|_| {
                    let mut m = base.clone();
                    let t = std::time::Instant::now();
                    pool.install(|| {
                        unwrap(
                            &mut m,
                            &UnwrapOptions {
                                charts: ChartMode::Seams,
                                ..Default::default()
                            },
                        )
                    })
                    .unwrap();
                    t.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            ms.sort_by(f64::total_cmp);
            println!("DEEPTIME {name} threads {threads} median_ms {:.1}", ms[2]);
            if threads == 1 {
                one = ms[2];
            } else if cpus >= 4 {
                assert!(
                    ms[2] <= 1.5 * one,
                    "{name}: {threads} threads {:.1} ms vs 1 thread {one:.1} ms",
                    ms[2]
                );
            }
        }
    }
}
