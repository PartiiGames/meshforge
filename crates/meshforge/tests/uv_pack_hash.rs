//! Packed UVs at ordinary margins, pinned bit for bit: the wide-margin work
//! on the packer (coarser rasters, margin retries) must not move them.

#![cfg(feature = "uv")]

use meshforge::attr::AttrDomain;
use meshforge::uv::{unwrap, ChartMode, UnwrapOptions};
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
    // The layouts use sin/cos/atan2 from the platform libm, so other
    // targets may differ in the last bit: there the hashes are printed only.
    let cases: [(&str, Mesh, ChartMode, f32, u64); 8] = [
        (
            "cube",
            Mesh::cube(1.0),
            ChartMode::Auto,
            0.005,
            0xbedf51170eded2b2,
        ),
        (
            "cube",
            Mesh::cube(1.0),
            ChartMode::Auto,
            0.02,
            0x785c8eb29a326dde,
        ),
        (
            "torus",
            Mesh::torus(0.5, 0.15, 24, 12),
            ChartMode::Auto,
            0.005,
            0xb0be18bf15869631,
        ),
        (
            "torus",
            Mesh::torus(0.5, 0.15, 24, 12),
            ChartMode::Auto,
            0.02,
            0x73c237050b5e814d,
        ),
        (
            "soup152",
            soup(152, 7),
            ChartMode::Auto,
            0.005,
            0x85a96f728163926b,
        ),
        (
            "soup152",
            soup(152, 7),
            ChartMode::Auto,
            0.02,
            0xd84f0fe108214d8b,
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

/// Meshes from 32768 faces segment on patches (`uv/segment_patch.rs`):
/// pinned like the layouts above (x86_64 Linux; printed elsewhere), and
/// identical in rayon pools of 1, 2, 4 and 8 threads on every target.
#[test]
fn patch_path_layouts_are_pinned_and_thread_independent() {
    type Case = (&'static str, fn() -> Mesh, u64);
    let cases: [Case; 2] = [
        (
            "sphere256x128",
            || Mesh::uv_sphere(1.0, 256, 128),
            0x2b8ed13927601ec3,
        ),
        (
            "torus256x128",
            || Mesh::torus(0.5, 0.15, 256, 128),
            0xc5999c7e0fb3f6ab,
        ),
    ];
    let run = |make: fn() -> Mesh| {
        let mut m = make();
        assert!(
            m.num_faces() >= 32_768,
            "the patch path starts at 32768 faces"
        );
        unwrap(&mut m, &UnwrapOptions::default()).unwrap();
        uv_hash(&m)
    };
    let mut bad = Vec::new();
    for (name, make, want) in cases {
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
        if got != want {
            bad.push((name, got, want));
        }
    }
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        assert!(bad.is_empty(), "patch-path UVs moved: {bad:?}");
    }
}
