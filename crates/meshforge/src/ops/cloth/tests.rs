use super::*;
use crate::Mesh;

/// Horizontal `size` x `size` sheet at height `y`, `n` x `n` quads, rows
/// along +Z, normals up (+Y).
fn sheet(n: u32, size: f32, y: f32) -> Mesh {
    let w = n + 1;
    let mut p = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            p.push([
                -0.5 * size + size * i as f32 / n as f32,
                y,
                -0.5 * size + size * j as f32 / n as f32,
            ]);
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

#[test]
fn dihedral_gradient_matches_finite_differences() {
    let mut x: Vec<Point3> = vec![
        [0.1, 0.3, -0.7],
        [0.9, -0.2, 0.4],
        [-0.3, 0.05, 0.1],
        [0.6, 0.4, 0.2],
    ];
    let v = [0, 1, 2, 3];
    let (_, g) = dihedral(&x, v).unwrap();
    for k in 0..4 {
        for c in 0..3 {
            let eps = 1e-3f32;
            let o = x[k][c];
            x[k][c] = o + eps;
            let (tp, _) = dihedral(&x, v).unwrap();
            x[k][c] = o - eps;
            let (tm, _) = dihedral(&x, v).unwrap();
            x[k][c] = o;
            let fd = (tp - tm) / (2.0 * eps);
            assert!(
                (fd - g[k][c]).abs() < 2e-3 * (1.0 + fd.abs()),
                "vertex {k} axis {c}: fd {fd} analytic {}",
                g[k][c]
            );
        }
    }
}

#[test]
fn hanging_sheet_keeps_pins_and_barely_stretches() {
    let m = sheet(24, 1.0, 1.0);
    let n = 25u32;
    let pins = [0, n - 1];
    let mut sim = ClothSim::new(&m, &pins, &ClothOptions::default()).unwrap();
    sim.run(48, false, &[]).unwrap();
    let r = sim.report(&[]);
    assert_eq!(r.pins_moved, 0);
    assert_eq!(r.pinned, 2);
    assert!(r.max_strain < 0.10, "max strain {}", r.max_strain);
    assert!(r.p95_strain < 0.03, "p95 strain {}", r.p95_strain);
    // It fell: the free far edge hangs well below the pins.
    let low = sim
        .positions()
        .iter()
        .map(|p| p[1])
        .fold(f32::INFINITY, f32::min);
    assert!(low < 0.3, "lowest point {low}");
}

#[test]
fn same_result_every_run() {
    let m = sheet(16, 1.0, 1.0);
    let a = {
        let mut s = ClothSim::new(&m, &[0, 16], &ClothOptions::default()).unwrap();
        s.run(20, false, &[]).unwrap();
        hash(s.positions())
    };
    let b = {
        let mut s = ClothSim::new(&m, &[0, 16], &ClothOptions::default()).unwrap();
        s.run(20, false, &[]).unwrap();
        hash(s.positions())
    };
    assert_eq!(a, b);
}

#[test]
fn sheet_drapes_over_sphere_without_passing_through() {
    let ball = Mesh::uv_sphere(0.3, 48, 24);
    let col = ClothCollider::new(&ball).unwrap();
    assert!(col.is_closed());
    let m = sheet(40, 1.2, 0.4);
    let opts = ClothOptions::default();
    let mut sim = ClothSim::new(&m, &[], &opts).unwrap();
    sim.run(72, false, &[&col]).unwrap();
    let r = sim.report(&[&col]);
    assert_eq!(r.penetrations, 0, "max depth {}", r.max_penetration);
    // The centre rests on top of the ball, the corners hang below its equator.
    let c = sim.positions()[(20 * 41 + 20) as usize];
    assert!((c[1] - 0.3).abs() < 0.03, "centre at {c:?}");
    let corner = sim.positions()[0];
    assert!(corner[1] < 0.0, "corner at {corner:?}");
    assert!(r.max_strain < 0.2, "max strain {}", r.max_strain);
}

#[test]
fn free_fall_without_constraints_violations() {
    // No gravity, no motion: a flat sheet stays exactly where it is.
    let m = sheet(8, 1.0, 0.0);
    let opts = ClothOptions {
        gravity: [0.0; 3],
        ..Default::default()
    };
    let mut sim = ClothSim::new(&m, &[], &opts).unwrap();
    sim.run(10, false, &[]).unwrap();
    for (a, b) in sim.positions().iter().zip(m.positions()) {
        assert_eq!(a, b);
    }
    assert_eq!(sim.rest_frame(), Some(1));
}

#[test]
fn comes_to_rest_and_stops_early() {
    let ball = Mesh::uv_sphere(0.3, 32, 16);
    let col = ClothCollider::new(&ball).unwrap();
    let m = sheet(20, 1.0, 0.35);
    let mut sim = ClothSim::new(&m, &[], &ClothOptions::default()).unwrap();
    let ran = sim.run(2000, true, &[&col]).unwrap();
    assert!(ran < 2000, "never came to rest");
    assert!(sim.rest_frame().is_some());
}

#[test]
fn rejects_bad_options_and_pins() {
    let m = sheet(2, 1.0, 0.0);
    let bad = ClothOptions {
        substeps: 0,
        ..Default::default()
    };
    assert!(matches!(
        ClothSim::new(&m, &[], &bad),
        Err(ClothError::BadOption("substeps", _))
    ));
    let bad = ClothOptions {
        density: f32::NAN,
        ..Default::default()
    };
    assert!(ClothSim::new(&m, &[], &bad).is_err());
    assert_eq!(
        ClothSim::new(&m, &[99], &ClothOptions::default()).err(),
        Some(ClothError::BadPin(99))
    );
    assert_eq!(
        ClothSim::new(&Mesh::new(), &[], &ClothOptions::default()).err(),
        Some(ClothError::NoFaces)
    );
}

#[test]
fn resolution_barely_changes_the_drape() {
    // Physical stiffness: a coarse and a fine sheet hang to nearly the same
    // depth (the far corners, pinned at the near ones).
    let depth = |n: u32| {
        let m = sheet(n, 1.0, 1.0);
        let mut s = ClothSim::new(&m, &[0, n], &ClothOptions::default()).unwrap();
        s.run(72, false, &[]).unwrap();
        s.positions()
            .iter()
            .map(|p| p[1])
            .fold(f32::INFINITY, f32::min)
    };
    let (a, b) = (depth(16), depth(32));
    assert!((a - b).abs() < 0.05, "coarse {a} fine {b}");
}

#[test]
fn flat_hinges_use_isometric_bending_with_the_dihedral_scale() {
    // Two triangles in a plane share edge 2-3; fold one by a small angle.
    let p = vec![
        [0.3f32, 0.0, 0.9],
        [0.6, 0.0, -0.8],
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.1],
    ];
    let m = Mesh::from_polygons(&p, &[[2u32, 0, 3], [3, 1, 2]]).unwrap();
    let sim = ClothSim::new(&m, &[], &ClothOptions::default()).unwrap();
    assert_eq!(sim.iso.items.len(), 1);
    assert_eq!(sim.bend.items.len(), 0);
    let k = sim.iso.items[0];
    let at = |x: &[Point3]| {
        let mut v = [0.0f32; 3];
        for m in 0..4 {
            v = add(v, scale(x[k.v[m] as usize], k.c[m]));
        }
        length(v)
    };
    assert!(at(&p) < 1e-6);
    // Rotate vertex 1 about the edge by 0.02 rad: |K| = |e| θ.
    let (e0, e1) = (p[2], p[3]);
    let ax = scale(sub(e1, e0), 1.0 / length(sub(e1, e0)));
    let t = 0.02f32;
    let v = sub(p[1], e0);
    let r = add(
        add(scale(v, t.cos()), scale(cross(ax, v), t.sin())),
        scale(ax, dot(ax, v) * (1.0 - t.cos())),
    );
    let mut q = p.clone();
    q[1] = add(e0, r);
    let want = length(sub(e1, e0)) * t;
    assert!((at(&q) - want).abs() < 0.01 * want, "{} vs {want}", at(&q));
}

#[test]
#[ignore]
fn strain_sweep() {
    let m = sheet(100, 1.0, 1.0);
    for (sub, it) in [(32, 2), (32, 4), (32, 8), (24, 8), (48, 2), (64, 4)] {
        let opts = ClothOptions {
            substeps: sub,
            stretch_iterations: it,
            ..Default::default()
        };
        let mut s = ClothSim::new(&m, &[0, 100], &opts).unwrap();
        let t = std::time::Instant::now();
        s.run(48, false, &[]).unwrap();
        let r = s.report(&[]);
        println!(
            "sub {sub} it {it}: {:?} ms, max {:.4} p95 {:.4}",
            t.elapsed().as_millis(),
            r.max_strain,
            r.p95_strain
        );
    }
}

fn disc(rings: u32, s: u32, r: f32, y: f32) -> Mesh {
    let mut p = vec![[0.0, y, 0.0]];
    for k in 1..=rings {
        let rr = r * k as f32 / rings as f32;
        for j in 0..s {
            let a = std::f32::consts::TAU * j as f32 / s as f32;
            p.push([rr * a.cos(), y, -rr * a.sin()]);
        }
    }
    let v = |k: u32, j: u32| 1 + (k - 1) * s + (j % s);
    let mut f: Vec<Vec<u32>> = Vec::new();
    for j in 0..s {
        f.push(vec![0, v(1, j), v(1, j + 1)]);
    }
    for k in 1..rings {
        for j in 0..s {
            f.push(vec![v(k, j), v(k + 1, j), v(k + 1, j + 1), v(k, j + 1)]);
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
#[ignore]
fn cusick_debug() {
    let ped = {
        let mut c = Mesh::cylinder(0.09, 0.1, 128, true);
        for q in c.positions_mut() {
            q[1] -= 0.05;
        }
        c
    };
    let col = ClothCollider::new(&ped).unwrap();
    for jitter in [0.0f32, 1e-4, 1e-3] {
        let mut m = disc(50, 200, 0.15, 0.006);
        for (k, q) in m.positions_mut().iter_mut().enumerate() {
            let h = (k as u32).wrapping_mul(2654435761) >> 8;
            q[1] += jitter * ((h % 1000) as f32 / 1000.0 - 0.5);
        }
        let pins: Vec<u32> = (0..m.positions().len() as u32)
            .filter(|&i| {
                let q = m.positions()[i as usize];
                q[0] * q[0] + q[2] * q[2] <= 0.09 * 0.09 * 1.000001
            })
            .collect();
        let mut s = ClothSim::new(&m, &pins, &ClothOptions::default()).unwrap();
        for f in 0..96 {
            s.step_frame(&[&col]).unwrap();
            if f % 24 == 23 {
                let r = s.report(&[&col]);
                // Shadow radius proxy: mean horizontal radius of the rim.
                let rim: f32 = (0..200)
                    .map(|j| {
                        let q = s.positions()[(1 + 49 * 200 + j) as usize];
                        (q[0] * q[0] + q[2] * q[2]).sqrt()
                    })
                    .sum::<f32>()
                    / 200.0;
                println!(
                    "jit {jitter} f{} max {:.3} p95 {:.4} rms {:.4} rim r {:.4}",
                    f + 1,
                    r.max_strain,
                    r.p95_strain,
                    r.rms_speed,
                    rim
                );
            }
        }
    }
}

#[test]
#[ignore]
fn cusick_worst_edges() {
    let ped = {
        let mut c = Mesh::cylinder(0.09, 0.1, 128, true);
        for q in c.positions_mut() {
            q[1] -= 0.05;
        }
        c
    };
    let col = ClothCollider::new(&ped).unwrap();
    println!("closed {}", col.is_closed());
    let m = disc(50, 200, 0.15, 0.006);
    let mut s = ClothSim::new(&m, &[], &ClothOptions::default()).unwrap();
    for f in 0..3 {
        s.step_frame(&[&col]).unwrap();
        let x = s.positions();
        let mut e: Vec<(f32, u32, u32)> = s
            .edges
            .iter()
            .map(|&(a, b, l)| (length(sub(x[b as usize], x[a as usize])) / l, a, b))
            .collect();
        e.sort_by(|a, b| b.0.total_cmp(&a.0));
        for &(r, a, b) in e.iter().take(4) {
            println!(
                "f{} ratio {r:.2} {a} {:?} {b} {:?}",
                f + 1,
                x[a as usize],
                x[b as usize]
            );
        }
    }
}

/// Same bits on 1 and 4 threads (stretch blocks, colours, collision).
#[cfg(feature = "rayon")]
#[test]
fn thread_count_does_not_change_the_result() {
    let ball = Mesh::uv_sphere(0.3, 48, 24);
    let col = ClothCollider::new(&ball).unwrap();
    let m = sheet(120, 1.2, 0.4);
    let run = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            let mut s = ClothSim::new(&m, &[0, 120], &ClothOptions::default()).unwrap();
            s.run(6, false, &[&col]).unwrap();
            hash(s.positions())
        })
    };
    assert_eq!(run(1), run(4));
}
