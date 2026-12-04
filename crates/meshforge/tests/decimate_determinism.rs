//! Decimation determinism gate: the output of `decimate` (guard on and
//! off) is pinned by hash on a few small inputs, so a speed change that
//! claims byte-identical output is checked by `cargo test`, not by a manual
//! A/B run.
//!
//! The hash is FNV-1a 64 over every output vertex position (f32 bits), every
//! face's vertex ids, and every float corner layer (sorted by name, f32
//! bits). It must not change across repeated runs or rayon pool sizes (1, 2,
//! 4 and 8 threads, with the `rayon` feature), and must equal the constants
//! below. A change to the constants must be deliberate: rerun with
//! `MESHFORGE_PRINT_HASHES=1 cargo test -p meshforge --release --test
//! decimate_determinism -- --nocapture`, paste, and say why in the commit.
//!
//! Native only (the wasm32 column is not measured yet: 0 skips it).
//! Numeric only: nothing here renders or exports the (nude) CC0 body.
// `common` needs the weights module.
#![cfg(all(feature = "decimate", feature = "weights"))]

mod common;
use common::*;
use meshforge::attr::AttrDomain;
use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
use meshforge::Mesh;

fn fnv(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= b as u64;
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

fn hash_mesh(m: &Mesh) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for p in m.positions() {
        for c in p {
            fnv(&mut h, &c.to_bits().to_le_bytes());
        }
    }
    for f in m.faces() {
        fnv(&mut h, b"|");
        for v in m.face_vertices(f) {
            fnv(&mut h, &v.raw().to_le_bytes());
        }
    }
    let mut names: Vec<String> = m.attr_names(AttrDomain::Corner).map(String::from).collect();
    names.sort();
    for n in names {
        fnv(&mut h, n.as_bytes());
        let a = m.attr(AttrDomain::Corner, &n).expect("listed");
        let floats: Vec<f32> = if let Some(v) = a.as_f32() {
            v.to_vec()
        } else if let Some(v) = a.as_vec2() {
            v.iter().flatten().copied().collect()
        } else if let Some(v) = a.as_vec3() {
            v.iter().flatten().copied().collect()
        } else if let Some(v) = a.as_vec4() {
            v.iter().flatten().copied().collect()
        } else {
            Vec::new()
        };
        for x in floats {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    h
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

fn inputs() -> Vec<(&'static str, Mesh, f32)> {
    let mut plain = Mesh::uv_sphere(1.0, 48, 24);
    plain.remove_attr(AttrDomain::Corner, "uv0");
    let mut v = vec![
        ("sphere_uv/0.5", Mesh::uv_sphere(1.0, 48, 24), 0.5),
        ("sphere_uv/0.1", Mesh::uv_sphere(1.0, 48, 24), 0.1),
        ("plain_sphere/0.2", plain, 0.2),
        (
            "noisy_sphere/0.2",
            noisy(Mesh::uv_sphere(1.0, 48, 24), 0.01),
            0.2,
        ),
    ];
    let phone = cc0_dir().join("body_phone.obj");
    if let Ok(text) = std::fs::read_to_string(phone) {
        let (p, t) = load_obj(&text);
        let m = Mesh::from_triangles(&p, &flat(&t)).expect("CC0 phone body");
        v.push(("cc0/phone/0.25", m, 0.25));
    }
    v
}

/// `(case, native, wasm32)`; 0: not recorded.
/// Recorded on main 9375da3 (x86_64); the same values come out of 1d457a9,
/// before the guard speed work, which kept the output byte-identical.
const EXPECTED: &[(&str, u64, u64)] = &[
    ("sphere_uv/0.5/guard", 0xdb8643e199f02065, 0),
    ("sphere_uv/0.5/fast", 0xf523d4da5bda6407, 0),
    ("sphere_uv/0.1/guard", 0x9297e3888e1c12e8, 0),
    ("sphere_uv/0.1/fast", 0xb9fee35392c3bc0f, 0),
    ("plain_sphere/0.2/guard", 0xd2a3e2b0c2f7417b, 0),
    ("plain_sphere/0.2/fast", 0x308d615a2fceca7a, 0),
    ("noisy_sphere/0.2/guard", 0x203943a7eb47d043, 0),
    ("noisy_sphere/0.2/fast", 0x506eb7d0444f8aed, 0),
    ("cc0/phone/0.25/guard", 0x7d4c132d4e2d6c04, 0),
    ("cc0/phone/0.25/fast", 0x7c8203e98c3209c6, 0),
];

fn expected(name: &str) -> Option<u64> {
    let e = EXPECTED.iter().find(|e| e.0 == name)?;
    let h = if cfg!(target_family = "wasm") {
        e.2
    } else {
        e.1
    };
    (h != 0).then_some(h)
}

#[test]
fn decimate_output_pinned_across_runs_and_threads() {
    let print = std::env::var_os("MESHFORGE_PRINT_HASHES").is_some();
    let mut mismatched = Vec::new();
    let mut checked = 0;
    for (name, input, ratio) in inputs() {
        for guard in [true, false] {
            let case = format!("{name}/{}", if guard { "guard" } else { "fast" });
            let run = || {
                let mut m = input.clone();
                let opts = DecimateOptions {
                    hausdorff_guard: guard,
                    ..DecimateOptions::default()
                };
                decimate(&mut m, DecimateTarget::Ratio(ratio), &opts).expect("decimate");
                hash_mesh(&m)
            };
            let h0 = run();
            assert_eq!(run(), h0, "{case}: two runs differ");
            #[cfg(feature = "rayon")]
            for threads in [1usize, 2, 4, 8] {
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap();
                assert_eq!(pool.install(run), h0, "{case}: {threads} threads differ");
            }
            if print {
                eprintln!("    (\"{case}\", 0x{h0:016x}, 0),");
            }
            if let Some(e) = expected(&case) {
                checked += 1;
                if e != h0 {
                    mismatched.push(format!("{case}: got 0x{h0:016x}, recorded 0x{e:016x}"));
                }
            }
        }
    }
    assert!(
        mismatched.is_empty(),
        "decimate output changed (if deliberate, update EXPECTED):\n{}",
        mismatched.join("\n")
    );
    if !cfg!(target_family = "wasm") {
        assert!(checked >= 8, "only {checked} pinned cases ran");
    }
}
