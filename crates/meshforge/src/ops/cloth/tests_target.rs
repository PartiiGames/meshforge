//! The target pull ([`ClothTarget`]) on a cloth with nothing to do with
//! garments: a flat sheet drawn onto a sphere's cap.

use super::*;
use crate::Mesh;

/// `n` x `n` quads, `size` across, flat at height `y` (normals +Y).
fn sheet(n: u32, size: f32, y: f32) -> Mesh {
    let w = n + 1;
    let mut p = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            p.push([-0.5 * size + size * i as f32 / n as f32, y, -0.5 * size + size * j as f32 / n as f32]);
        }
    }
    let mut f = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            f.push([a, a + w, a + w + 1, a + 1]);
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

fn hash(p: &[Point3]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for q in p {
        for c in q {
            h ^= c.to_bits() as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

const R: f32 = 0.3;

/// The sphere of radius `R` at the origin as a target surface.
fn ball_target(strength: f32) -> ClothTarget {
    // Fine enough that its facets sit within 0.1 mm of the sphere (48 x 24
    // facets sag about 1.3 mm, which would swamp the gaps measured below).
    let ball = Mesh::uv_sphere(R, 192, 96);
    let pos = ball.positions().to_vec();
    let tris: Vec<[u32; 3]> = ball
        .faces()
        .flat_map(|f| {
            let v: Vec<u32> = ball.face_vertices(f).map(|v| v.raw()).collect();
            (1..v.len() - 1).map(move |k| [v[0], v[k], v[k + 1]]).collect::<Vec<_>>()
        })
        .collect();
    ClothTarget::new(pos, tris, strength, 0.1)
}

/// A `size` sheet 2 cm above the target ball's top, no gravity and no
/// collider (the pull alone), at `strength` 1/s for `frames` frames: its
/// positions, the centre's height each frame and the last report.
fn drape(size: f32, strength: f32, frames: u32) -> (Vec<Point3>, Vec<f32>, ClothReport) {
    let m = sheet(32, size, R + 0.02);
    let o = ClothOptions { gravity: [0.0; 3], substeps: 16, target: Some(ball_target(strength)), ..ClothOptions::default() };
    let mut s = ClothSim::new(&m, &[], &o).unwrap();
    let centre = (16 * 33 + 16) as usize;
    let mut h = Vec::new();
    for _ in 0..frames {
        s.step_frame(&[]).unwrap();
        h.push(s.positions()[centre][1]);
    }
    let r = s.report(&[]);
    (s.positions().to_vec(), h, r)
}

/// Sorted distances of `x` from the target ball's surface.
fn gaps(x: &[Point3]) -> Vec<f32> {
    let mut g: Vec<f32> = x.iter().map(|p| (length(*p) - R).abs()).collect();
    g.sort_by(f32::total_cmp);
    g
}

#[test]
fn a_small_sheet_settles_onto_a_sphere_cap_without_overshoot() {
    // 20 cm on a 30 cm ball: lying on it takes under 2 % strain at the rim.
    // A weak pull (20 1/s) leaves the sheet some of its flatness: it bends
    // round the ball, its centre 3.3 mm inside and its rim outside
    // (measured: mean 1.5 mm from the surface, p95 4.1); a firmer one (60)
    // brings it to 0.5 mm. Neither stretches it (p95 0.5 and 1.3 %).
    let (x, h, r) = drape(0.2, 20.0, 96);
    let g = gaps(&x);
    let d = r.target_distance.expect("target distance");
    assert!(d.mean < 2e-3 && d.p95 < 5e-3, "{d:?}");
    assert!(g[g.len() / 2] < 2e-3, "median {}", g[g.len() / 2]);
    assert!(r.p95_strain < 0.01, "p95 strain {}", r.p95_strain);
    // The centre comes down steadily and stops: it never rises by more
    // than a tenth of a millimetre and does not ring.
    for w in h.windows(2) {
        assert!(w[1] <= w[0] + 1e-4, "centre rose: {h:?}");
    }
    assert!((h[h.len() - 1] - R).abs() < 5e-3, "centre at {} for {R}", h[h.len() - 1]);
    assert!(r.rms_speed < 0.01, "still moving at {} m/s", r.rms_speed);
    let (_, _, r60) = drape(0.2, 60.0, 96);
    let d60 = r60.target_distance.expect("target distance");
    assert!(d60.mean < 0.8e-3 && d60.mean < 0.5 * d.mean, "{d60:?} {d:?}");
    assert!(r60.p95_strain < 0.02, "p95 strain {}", r60.p95_strain);
}

#[test]
fn a_large_sheet_keeps_its_folds() {
    // 40 cm on a 30 cm ball: lying flat on it would squeeze the rim about
    // 7 %. A weak pull leaves that to the cloth, which folds instead: half
    // of it within 6 mm of the ball (4.9 measured), the folds standing up
    // to 30 mm off, the strain low (p95 0.5 %).
    let (x, _, r) = drape(0.4, 20.0, 96);
    let g = gaps(&x);
    let d = r.target_distance.expect("target distance");
    assert!(g[g.len() / 2] < 6e-3, "median {}; {d:?}", g[g.len() / 2]);
    assert!(d.max > 0.01, "no folds left: {d:?}");
    assert!(r.p95_strain < 0.02, "ironed flat: p95 strain {} {d:?}", r.p95_strain);
}

#[test]
fn under_gravity_the_pull_hangs_g_over_r_squared_short() {
    // A sheet over a flat target, pulled at r = 40 1/s against gravity:
    // it settles g / r² = 6.13 mm below it (no strain: it only moves).
    let m = sheet(8, 0.3, 0.01);
    let t = ClothTarget::new(vec![[-1.0, 0.0, -1.0], [1.0, 0.0, -1.0], [1.0, 0.0, 1.0], [-1.0, 0.0, 1.0]], vec![[0, 2, 1], [0, 3, 2]], 40.0, 0.05);
    let o = ClothOptions { gravity: [0.0, -9.81, 0.0], substeps: 16, target: Some(t), ..ClothOptions::default() };
    let mut s = ClothSim::new(&m, &[], &o).unwrap();
    s.run(96, false, &[]).unwrap();
    let want = -9.81 / (40.0 * 40.0);
    for p in s.positions() {
        assert!((p[1] - want).abs() < 0.03 * want.abs(), "at {} for {want}", p[1]);
    }
}

#[test]
fn the_pull_is_deterministic_and_off_at_zero() {
    let a = drape(0.4, 20.0, 12);
    let b = drape(0.4, 20.0, 12);
    assert_eq!(hash(&a.0), hash(&b.0));
    // Strength 0: the solver as without a target, bit for bit.
    let m = sheet(16, 0.4, R + 0.02);
    let run = |target: Option<ClothTarget>| {
        let o = ClothOptions { gravity: [0.0, -9.81, 0.0], substeps: 8, target, ..ClothOptions::default() };
        let mut s = ClothSim::new(&m, &[0, 16], &o).unwrap();
        s.run(6, false, &[]).unwrap();
        (hash(s.positions()), s.report(&[]).target_distance)
    };
    let (off, none) = run(None);
    let (zero, d) = run(Some(ball_target(0.0)));
    assert_eq!(off, zero);
    assert!(none.is_none() && d.is_none());
}

#[cfg(feature = "rayon")]
#[test]
fn the_pull_is_the_same_on_any_thread_count() {
    let run = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| hash(&drape(0.4, 20.0, 8).0))
    };
    assert_eq!(run(1), run(4));
}

#[test]
fn bad_targets_are_refused() {
    let m = sheet(4, 0.4, 0.5);
    let bad = |t: ClothTarget| {
        let o = ClothOptions { target: Some(t), ..ClothOptions::default() };
        match ClothSim::new(&m, &[], &o) {
            Err(ClothError::BadOption("target", why)) => why,
            other => panic!("{other:?}"),
        }
    };
    assert!(bad(ball_target(-1.0)).contains("strength"));
    let mut t = ball_target(1.0);
    t.max_dist = 0.0;
    assert!(bad(t).contains("max_dist"));
    let mut t = ball_target(1.0);
    t.triangles.push([0, 1, 1_000_000]);
    assert!(bad(t).contains("index"));
    assert!(bad(ball_target(1.0).with_weights(vec![1.0; 3])).contains("weights"));
    let mut t = ball_target(1.0);
    t.positions[0][0] = f32::NAN;
    assert!(bad(t).contains("non-finite"));
}

/// Sweep: `TARGET_SWEEP=1 cargo test --release tests_target::sweep -- --ignored --nocapture`.
/// A 40 cm sheet dropped under gravity onto a ball of radius `R` (the
/// collider), with a target sphere `lift` above the ball, at several strengths.
#[test]
#[ignore]
fn sweep() {
    // Fine enough that its facets sit within 0.1 mm of the sphere (48 x 24
    // facets sag about 1.3 mm, which would swamp the gaps measured below).
    let ball = Mesh::uv_sphere(R, 192, 96);
    let col = ClothCollider::new(&ball).unwrap();
    let cases = [(0.0f32, 0.2f32, false, false), (0.0, 0.4, false, false), (0.0, 0.4, true, false), (0.01, 0.4, true, true)];
    for (lift, size, grav, with_col) in cases {
        for st in [0.0f32, 5.0, 20.0, 60.0, 200.0] {
            let n = 32u32;
            let m = sheet(n, size, R + lift + 0.02);
            let tgt = {
                let b = Mesh::uv_sphere(R + lift, 48, 24);
                let pos = b.positions().to_vec();
                let tris: Vec<[u32; 3]> = b
                    .faces()
                    .flat_map(|f| {
                        let v: Vec<u32> = b.face_vertices(f).map(|v| v.raw()).collect();
                        (1..v.len() - 1).map(move |k| [v[0], v[k], v[k + 1]]).collect::<Vec<_>>()
                    })
                    .collect();
                ClothTarget::new(pos, tris, st, 0.03)
            };
            let o = ClothOptions {
                gravity: if grav { [0.0, -9.81, 0.0] } else { [0.0; 3] },
                substeps: std::env::var("TARGET_SUBSTEPS").ok().and_then(|v| v.parse().ok()).unwrap_or(16),
                target: (st > 0.0).then_some(tgt),
                ..ClothOptions::default()
            };
            let mut s = ClothSim::new(&m, &[], &o).unwrap();
            let cols: Vec<&ClothCollider> = if with_col { vec![&col] } else { Vec::new() };
            let c = (n / 2 * (n + 1) + n / 2) as usize;
            let mut hs = Vec::new();
            for _ in 0..120 {
                s.step_frame(&cols).unwrap();
                hs.push(s.positions()[c][1]);
            }
            let r = s.report(&cols);
            let x = s.positions();
            // Gap to the target sphere where the cloth is within 35° of the top.
            let mut cap: Vec<f32> = x.iter().filter(|p| p[1] / length(**p) > 0.82).map(|p| length(*p) - (R + lift)).collect();
            cap.sort_by(f32::total_cmp);
            let rise = hs.windows(2).map(|w| w[1] - w[0]).fold(f32::MIN, f32::max);
            let minh = hs.iter().copied().fold(f32::MAX, f32::min);
            println!(
                "lift {lift} size {size} grav {grav} col {with_col} st {st:>4}: cap n {} gap median {:.2} mm p05 {:.2} p95 {:.2}; centre final {:.2} min {:.2} mm (to target), largest rise {:.3} mm; p95 strain {:.4} max {:.4}; rms {:.4}; rest {:?}; td {:?}",
                cap.len(),
                cap.get(cap.len() / 2).copied().unwrap_or(f32::NAN) * 1e3,
                cap.get(cap.len() / 20).copied().unwrap_or(f32::NAN) * 1e3,
                cap.get(cap.len() * 19 / 20).copied().unwrap_or(f32::NAN) * 1e3,
                (hs[hs.len() - 1] - R - lift) * 1e3,
                (minh - R - lift) * 1e3,
                rise * 1e3,
                r.p95_strain,
                r.max_strain,
                r.rms_speed,
                r.rest_frame,
                r.target_distance
            );
        }
    }
}
