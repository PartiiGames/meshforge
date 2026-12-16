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
    let ball = Mesh::uv_sphere(R, 48, 24);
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

/// A 40 cm sheet 2 cm above the ball's top, no gravity, pulled at
/// `strength` 1/s for `frames` frames: its positions, the centre's height
/// each frame and the last report.
fn drape(strength: f32, frames: u32) -> (Vec<Point3>, Vec<f32>, ClothReport) {
    let m = sheet(32, 0.4, R + 0.02);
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

#[test]
fn a_sheet_settles_onto_a_sphere_cap_keeping_its_folds() {
    let (x, h, r) = drape(4.0, 96);
    let d = r.target_distance.expect("target distance");
    // Near the surface where it can lie on it: a flat sheet cannot cover a
    // sphere's cap without folds, so its edges stand off, but most of it
    // lies on the ball.
    let mut along: Vec<f32> = x.iter().map(|p| (length(*p) - R).abs()).collect();
    along.sort_by(f32::total_cmp);
    let median = along[along.len() / 2];
    assert!(median < 1e-3, "median distance {median} m; {d:?}");
    assert!(d.p95 < 0.01, "{d:?}");
    // Its lengths held, not stretched onto the ball: folds, not strain.
    assert!(r.p95_strain < 0.03, "p95 strain {} {d:?}", r.p95_strain);
    assert!(d.max > 1e-3, "no folds left: {d:?}");
    // The centre comes down steadily onto the ball and stops there: no
    // overshoot below the surface, no ringing.
    for w in h.windows(2) {
        assert!(w[1] <= w[0] + 1e-6, "centre rose: {h:?}");
    }
    assert!(h.iter().all(|&y| y > R - 1e-4), "centre went inside the ball: {h:?}");
    assert!((h[h.len() - 1] - R).abs() < 1e-3, "centre at {} for {R}", h[h.len() - 1]);
    assert!(r.rms_speed < 0.01, "still moving at {} m/s", r.rms_speed);
}

#[test]
fn the_pull_is_deterministic_and_off_at_zero() {
    let a = drape(4.0, 12);
    let b = drape(4.0, 12);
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
        pool.install(|| hash(&drape(4.0, 8).0))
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
    let ball = Mesh::uv_sphere(R, 48, 24);
    let col = ClothCollider::new(&ball).unwrap();
    let cases = [(0.0f32, 0.2f32, false, false), (0.0, 0.4, false, false), (0.0, 0.4, true, false), (0.01, 0.4, true, true)];
    for (lift, size, grav, with_col) in cases {
        for st in [0.0f32, 5.0, 20.0, 60.0] {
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
                substeps: 16,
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
