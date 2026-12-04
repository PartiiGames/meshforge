//! Determinism gate (hlab: a fresh build must be byte-identical to the
//! preset GLB, and threading must change no byte).
//!
//! `auto_weights_with` and `transfer_weights_with` are hashed (FNV-1a 64 over
//! every joint index and every weight's f32 bits, plus the 8-wide rows when
//! present) on the CC0 MakeHuman body (phone, game, full; the default and
//! `AutoWeightsOptions::for_correctives_runtime()`), the CC0 base-layer
//! garments (shorts, top) transferred from it, and synthetic meshes. The hash
//! is compared
//!
//! - across repeated runs,
//! - across rayon thread pools of 1, 2, 4 and 8 threads in one process
//!   (`ThreadPoolBuilder::install`, only with the `rayon` feature),
//! - against the constants below, so the same constants must come out with
//!   `--no-default-features --features weights` (rayon off) and with
//!   `--features rayon`.
//!
//! The constants are per target family: native (aarch64 / x86_64) and wasm32
//! differ in the last bits (see `docs/auto-weights-design.md` §13), and each
//! target is deterministic on its own. A change to the constants must be
//! deliberate: rerun with `MESHFORGE_PRINT_HASHES=1 -- --nocapture` and paste.
//!
//! Numeric only: nothing here renders or exports the (nude) CC0 body.
#![allow(clippy::needless_range_loop)]

mod common;
#[path = "support/garments.rs"]
mod garments;
use common::*;
use meshforge::weights::{
    auto_weights_with, transfer_weights_with, AutoWeightsOptions, Influences4, ShoulderStyle,
    SkinnedMeshRef, TransferOptions, TriMeshRef, WeightsOutput,
};
use meshforge::{Point3, Skeleton};

fn fnv(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= b as u64;
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

/// FNV-1a 64 over every row: joints (u16 LE) then weights (f32 bits LE),
/// then the 8-wide rows if any.
fn hash_out(o: &WeightsOutput) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    hash_rows(&mut h, &o.weights);
    if let Some(w8) = &o.weights8 {
        for (j, w) in w8 {
            for k in 0..8 {
                fnv(&mut h, &j[k].to_le_bytes());
                fnv(&mut h, &w[k].to_bits().to_le_bytes());
            }
        }
    }
    h
}

fn hash_rows(h: &mut u64, rows: &[Influences4]) {
    for (j, w) in rows {
        for k in 0..4 {
            fnv(h, &j[k].to_le_bytes());
            fnv(h, &w[k].to_bits().to_le_bytes());
        }
    }
}

struct Case {
    name: String,
    run: Box<dyn Fn() -> u64 + Send + Sync>,
}

fn cc0_present() -> bool {
    cc0_dir().join("body_phone.obj").exists()
}

fn auto_case(name: &str, p: Vec<Point3>, t: Vec<[u32; 3]>, s: Skeleton, o: AutoWeightsOptions) -> Case {
    Case {
        name: name.to_string(),
        run: Box::new(move || {
            let idx = flat(&t);
            let out = auto_weights_with(&TriMeshRef::new(&p, &idx), &s, &o).unwrap();
            hash_out(&out)
        }),
    }
}

fn cases() -> Vec<Case> {
    let mut v = Vec::new();

    // Synthetic: a two-bone bent arm, a three-bone twist limb, a sphere on
    // a short chain (heat with a lot of ties), a jittered grid.
    let (p, t) = cylinder(0.0, 2.0, 0.2, 24, 40);
    let s = chain_skeleton(&["LeftArm", "LeftForeArm", "LeftHand"], &[0.0, 1.0, 2.0]);
    v.push(auto_case("synth/cylinder", p, t, s, AutoWeightsOptions::default()));
    let (p, t) = cylinder(0.0, 2.0, 0.2, 32, 60);
    let s = chain_skeleton(
        &["LeftForeArm", "LeftForeArmTwist", "LeftHand"],
        &[0.0, 1.0, 2.0],
    );
    v.push(auto_case(
        "synth/twist8",
        p,
        t,
        s,
        AutoWeightsOptions {
            max_influences: 8,
            ..Default::default()
        },
    ));
    // A blobby voxel body (lots of equal-distance ties) on a short chain.
    let filled = |x: i32, y: i32, z: i32| -> bool {
        let (x, y, z) = (x as f32, y as f32, z as f32);
        x * x / 64.0 + y * y / 9.0 + z * z / 9.0 < 1.0 || (x - 6.0).powi(2) + y * y + z * z < 16.0
    };
    let (p, t) = voxel_surface(&filled, [-10, -6, -6], [12, 6, 6], 0.1, 3);
    let s = chain_skeleton(&["Spine", "Spine1", "Neck"], &[-0.6, 0.0, 0.6]);
    v.push(auto_case("synth/voxel", p, t, s, AutoWeightsOptions::default()));
    if !cc0_present() {
        eprintln!("determinism: testdata/cc0 absent, CC0 cases skipped");
        return v;
    }
    for tier in ["phone", "game", "full"] {
        let b = cc0_body(tier);
        v.push(auto_case(
            &format!("cc0/{tier}"),
            b.positions.clone(),
            b.tris.clone(),
            b.skel.clone(),
            AutoWeightsOptions::default(),
        ));
        v.push(auto_case(
            &format!("cc0/{tier}/correctives"),
            b.positions.clone(),
            b.tris.clone(),
            b.skel.clone(),
            AutoWeightsOptions::for_correctives_runtime(),
        ));
        if tier == "game" {
            v.push(auto_case(
                "cc0/game/hlab-shoulder",
                b.positions.clone(),
                b.tris.clone(),
                b.skel.clone(),
                AutoWeightsOptions {
                    shoulder_style: ShoulderStyle::Hlab,
                    ..Default::default()
                },
            ));
        }
    }
    // Transfer: the game body's weights onto the CC0 base layer (shorts, top).
    let b = cc0_body("game");
    let idx = flat(&b.tris);
    let body_w = auto_weights_with(
        &TriMeshRef::new(&b.positions, &idx),
        &b.skel,
        &AutoWeightsOptions::default(),
    )
    .unwrap()
    .weights;
    for g in ["shorts", "top"] {
        let (gp, gt) = load_obj(&std::fs::read_to_string(cc0_dir().join(format!("{g}.obj"))).unwrap());
        let (bp, bi, bw) = (b.positions.clone(), idx.clone(), body_w.clone());
        v.push(Case {
            name: format!("cc0/transfer/{g}"),
            run: Box::new(move || {
                let gi = flat(&gt);
                let src = SkinnedMeshRef {
                    mesh: TriMeshRef::new(&bp, &bi),
                    weights: &bw,
                };
                let out =
                    transfer_weights_with(&src, &TriMeshRef::new(&gp, &gi), &TransferOptions::default())
                        .unwrap();
                hash_out(&out)
            }),
        });
        // The garment preset (cuff cap + loose blend, design §15).
        let (gp, gt) = load_obj(&std::fs::read_to_string(cc0_dir().join(format!("{g}.obj"))).unwrap());
        let (bp, bi, bw, sk) = (b.positions.clone(), idx.clone(), body_w.clone(), b.skel.clone());
        v.push(Case {
            name: format!("cc0/transfer/{g}/garments"),
            run: Box::new(move || {
                let gi = flat(&gt);
                let src = SkinnedMeshRef {
                    mesh: TriMeshRef::new(&bp, &bi),
                    weights: &bw,
                };
                let opts = TransferOptions::for_garments(&sk);
                let out = transfer_weights_with(&src, &TriMeshRef::new(&gp, &gi), &opts).unwrap();
                hash_out(&out)
            }),
        });
        // The W2 garment rules (design §21.4).
        let (gp, gt) = load_obj(&std::fs::read_to_string(cc0_dir().join(format!("{g}.obj"))).unwrap());
        let (bp, bi, bw, sk) = (b.positions.clone(), idx.clone(), body_w.clone(), b.skel.clone());
        v.push(Case {
            name: format!("cc0/transfer/{g}/v2"),
            run: Box::new(move || {
                let gi = flat(&gt);
                let src = SkinnedMeshRef {
                    mesh: TriMeshRef::new(&bp, &bi),
                    weights: &bw,
                };
                let out = transfer_weights_with(&src, &TriMeshRef::new(&gp, &gi), &TransferOptions::for_garments_v2(&sk)).unwrap();
                hash_out(&out)
            }),
        });
    }
    // Generated garments fitted to the game body (design §21.5).
    for g in garments::synth_garments(&b.positions, &b.skel) {
        let (bp, bi, bw, sk) = (b.positions.clone(), idx.clone(), body_w.clone(), b.skel.clone());
        v.push(Case {
            name: format!("cc0/garment/{}/v2", g.name),
            run: Box::new(move || {
                let gi = flat(&g.tris);
                let src = SkinnedMeshRef {
                    mesh: TriMeshRef::new(&bp, &bi),
                    weights: &bw,
                };
                let out = transfer_weights_with(&src, &TriMeshRef::new(&g.positions, &gi), &TransferOptions::for_garments_v2(&sk)).unwrap();
                hash_out(&out)
            }),
        });
    }
    v
}

/// Recorded hashes: (case, native, wasm32). `0` = not recorded for that
/// target yet (the test then only checks run-to-run and thread equality).
const EXPECTED: &[(&str, u64, u64)] = &[
    // Synthetic inputs are built with std sin/cos, which may differ by an
    // ulp between targets, so they carry no wasm hash.
    ("synth/cylinder", 0xd879b94917183f2b, 0),
    ("synth/twist8", 0x3bfb1147039261c1, 0),
    ("synth/voxel", 0x7591af60e3b7d4e5, 0),
    // CC0 cases: wasm32 (with and without simd128) measured equal to
    // native (bench-weights --det-hash under node; spine spread, design
    // §20, its back cap §20.5, the belly §20.7: boat sandbox bx_3y2vh9vh, x86_64, simd128 on
    // and off).
    ("cc0/phone", 0x72410eac678a0f89, 0x72410eac678a0f89),
    ("cc0/phone/correctives", 0x72410eac678a0f89, 0x72410eac678a0f89),
    ("cc0/game", 0xce06f2361c18ccf6, 0xce06f2361c18ccf6),
    ("cc0/game/correctives", 0xa337605782685b57, 0xa337605782685b57),
    ("cc0/game/hlab-shoulder", 0xe287a43bfee7ff28, 0xe287a43bfee7ff28),
    ("cc0/full", 0xe34c53e1d77fc9be, 0xe34c53e1d77fc9be),
    ("cc0/full/correctives", 0x0401329a584e42e1, 0x0401329a584e42e1),
    ("cc0/transfer/shorts", 0x4afcbd75bb12e420, 0x4afcbd75bb12e420),
    ("cc0/transfer/top", 0x241a33acd71a838d, 0x241a33acd71a838d),
    ("cc0/transfer/shorts/garments", 0xb1decc41b8f74613, 0),
    ("cc0/transfer/top/garments", 0x6d4122ef7e949b9c, 0),
    // The W2 garment rules and the generated garments (design §21.4, §21.5):
    // wasm32 measured equal to native, simd128 on and off (boat bx_gu3uh6j7).
    ("cc0/transfer/shorts/v2", 0x5a26acce11bc09da, 0x5a26acce11bc09da),
    ("cc0/transfer/top/v2", 0x6a867b5a12d040d2, 0x6a867b5a12d040d2),
    ("cc0/garment/tee/v2", 0x28db76e7fa9c5483, 0x28db76e7fa9c5483),
    ("cc0/garment/skirt/v2", 0x449f51ea08bcc20b, 0x449f51ea08bcc20b),
    ("cc0/garment/cape/v2", 0xa278874fc5e48c24, 0xa278874fc5e48c24),
    ("cc0/garment/hooded/v2", 0xed1426cf45bdb5f1, 0xed1426cf45bdb5f1),
];

fn expected(name: &str) -> Option<u64> {
    let e = EXPECTED.iter().find(|e| e.0 == name)?;
    let h = if cfg!(target_family = "wasm") { e.2 } else { e.1 };
    (h != 0).then_some(h)
}

#[test]
fn weights_bit_identical_across_runs_and_threads() {
    let print = std::env::var_os("MESHFORGE_PRINT_HASHES").is_some();
    let mut mismatched = Vec::new();
    for c in cases() {
        let h0 = (c.run)();
        let h1 = (c.run)();
        assert_eq!(h0, h1, "{}: two runs differ", c.name);
        #[cfg(feature = "rayon")]
        for threads in [1usize, 2, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let h = pool.install(|| (c.run)());
            assert_eq!(h, h0, "{}: {threads} threads differ from the default pool", c.name);
        }
        if print {
            eprintln!("    (\"{}\", 0x{h0:016x}),", c.name);
        }
        if let Some(e) = expected(&c.name) {
            if e != h0 {
                mismatched.push(format!("{}: got 0x{h0:016x}, recorded 0x{e:016x}", c.name));
            }
        }
    }
    assert!(
        mismatched.is_empty(),
        "weights changed (if deliberate, update EXPECTED):\n{}",
        mismatched.join("\n")
    );
}

/// The default profile's CC0 hashes on main: before the grip work (abcdc1c)
/// and since the hip crease pass (design §16) and the clavicle sternum pass
/// (design §18) and its second pass (§18.4: the ramp ceiling, the arm
/// fade and the trunk band's continuous top-4), and the face pass (§19:
/// the jaw off the upper face, the neck off the face) and the spine spread
/// (§20: the passes' trunk share to the spine chain by height; §20.5: the
/// back cap; §20.7: the belly), the deliberate changes.
/// `AutoWeightsOptions::default()` must stay byte-identical to them, so the
/// plain export does not change.
const MAIN_DEFAULT: &[(&str, u64)] = &[
    ("cc0/phone", 0x72410eac678a0f89),
    ("cc0/game", 0xce06f2361c18ccf6),
    ("cc0/game/hlab-shoulder", 0xe287a43bfee7ff28),
    ("cc0/full", 0xe34c53e1d77fc9be),
    ("cc0/transfer/shorts", 0x4afcbd75bb12e420),
    ("cc0/transfer/top", 0x241a33acd71a838d),
];

#[test]
fn default_profile_equals_main() {
    if !cc0_present() {
        return;
    }
    for c in cases() {
        if let Some(&(_, m)) = MAIN_DEFAULT.iter().find(|e| e.0 == c.name) {
            assert_eq!((c.run)(), m, "{}: default profile differs from main", c.name);
        }
    }
}

#[test]
fn phone_identical_under_both_profiles() {
    if !cc0_present() {
        return;
    }
    let b = cc0_body("phone");
    let idx = flat(&b.tris);
    let mesh = TriMeshRef::new(&b.positions, &idx);
    let d = auto_weights_with(&mesh, &b.skel, &AutoWeightsOptions::default()).unwrap();
    let c = auto_weights_with(&mesh, &b.skel, &AutoWeightsOptions::for_correctives_runtime()).unwrap();
    assert_eq!(hash_out(&d), hash_out(&c), "phone hands must not change under the correctives profile");
}
