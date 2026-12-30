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

/// A small sphere drape with self-collision: the folds round the ball
/// cross and are released (crossed regions are not enforced), and nothing
/// is flung (the loop-1 blow-ups came from enforcing them).
#[test]
fn sphere_drape_with_self_collision_does_not_blow_up() {
    let ball = Mesh::uv_sphere(0.3, 32, 16);
    let col = ClothCollider::new(&ball).unwrap();
    let m = sheet(30, 1.2, 0.4);
    let run = |self_collision: bool| {
        let opts = ClothOptions { self_collision, ..Default::default() };
        let mut sim = ClothSim::new(&m, &[], &opts).unwrap();
        let mut most_contacts = 0;
        for _ in 0..120 {
            sim.step_frame(&[&col]).unwrap();
            most_contacts = most_contacts.max(sim.selfc.as_ref().map_or(0, |c| c.contacts));
        }
        let r = sim.report(&[&col]);
        let far = sim.positions().iter().map(|p| length(*p)).fold(0.0f32, f32::max);
        let mut out = m.clone();
        sim.write_back(&mut out);
        let crossings = crate::ops::self_intersections(&out, usize::MAX).count;
        (far, r.max_strain, r.penetrations, most_contacts, crossings)
    };
    let (far, strain, pen, contacts, crossings) = run(true);
    let (_, strain_off, _, _, crossings_off) = run(false);
    eprintln!(
        "sphere n=30: on: farthest {far:.3} m, max strain {strain:.3}, most contacts {contacts}, crossings {crossings}; off: strain {strain_off:.3}, crossings {crossings_off}"
    );
    // The sheet's corner is 0.85 m from the centre at the start.
    assert!(far.is_finite() && far < 1.0, "a vertex is {far} m from the ball's centre");
    assert!(strain < 0.3, "max strain {strain}");
    assert_eq!(pen, 0);
    assert!(contacts < m.positions().len() as u32, "{contacts} contacts in a substep");
}

/// The self-collision candidates of ordinary cloth stay far below the limit
/// where a simulation is refused: a sheet folding over a ball, and a closed
/// pillow falling flat on it, layer on layer.
#[test]
fn ordinary_cloth_is_far_below_the_candidate_limit() {
    let ball = Mesh::uv_sphere(0.3, 32, 16);
    let col = ClothCollider::new(&ball).unwrap();
    let mut pillow = Mesh::uv_sphere(0.35, 64, 32);
    for p in pillow.positions_mut() {
        p[1] += 0.7;
    }
    let frames = if cfg!(debug_assertions) { 12 } else { 72 };
    for (what, m) in [("sheet", sheet(60, 1.2, 0.4)), ("pillow", pillow)] {
        let opts = ClothOptions { self_collision: true, ..Default::default() };
        let mut sim = ClothSim::new(&m, &[], &opts).unwrap();
        let mut most = 0;
        for _ in 0..frames {
            sim.step_frame(&[&col]).unwrap();
            most = most.max(sim.selfc.as_ref().map_or(0, |c| c.candidates()));
        }
        let n = m.num_vertices();
        let factor = selfcol::max_candidates(n) / most.max(1);
        eprintln!("{what}: {n} vertices, at most {most} candidates ({:.1} a vertex), 1 / {factor} of the limit", most as f32 / n as f32);
        assert!(factor > 20, "{what}: {most} candidates");
    }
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
    // Tiny density or fps would make inf/NaN masses or steps.
    for (k, o) in [
        (
            "density",
            ClothOptions {
                density: 1e-30,
                ..Default::default()
            },
        ),
        (
            "fps",
            ClothOptions {
                fps: 1e-30,
                ..Default::default()
            },
        ),
    ] {
        assert!(
            matches!(ClothSim::new(&m, &[], &o), Err(ClothError::BadOption(b, _)) if b == k),
            "{k}"
        );
    }
}

#[test]
fn zero_area_vertex_moves_instead_of_pinning() {
    // A sheet plus a degenerate (zero-area) triangle hanging off a corner
    // at a new vertex: that vertex gets the smallest mass and falls.
    let base = sheet(2, 1.0, 0.0);
    let mut p: Vec<Point3> = base.positions().to_vec();
    let mut f: Vec<Vec<u32>> = base
        .faces()
        .map(|fc| base.face_vertices(fc).map(|v| v.raw()).collect())
        .collect();
    p.push([2.0, 0.0, -0.5]); // collinear with corners 0..2 along x
    let new = (p.len() - 1) as u32;
    f.push(vec![0, 2, new]);
    let m = Mesh::from_polygons(&p, &f).unwrap();
    let mut sim = ClothSim::new(&m, &[], &ClothOptions::default()).unwrap();
    sim.run(6, false, &[]).unwrap();
    assert!(sim.positions()[new as usize][1] < -0.01, "{:?}", sim.positions()[new as usize]);
    // No pins: every live vertex moved.
    assert_eq!(sim.moved_vertices(), sim.positions().len());
}

#[test]
fn deep_penetration_is_reported() {
    // A vertex far inside a closed box (beyond 4 x thickness) still counts.
    let mut boxm = Mesh::cube(1.0);
    for q in boxm.positions_mut() {
        q[1] -= 0.5;
    }
    let col = ClothCollider::new(&boxm).unwrap();
    assert!(col.is_closed());
    let m = sheet(2, 0.2, -0.3);
    let sim = ClothSim::new(&m, &[], &ClothOptions::default()).unwrap();
    let r = sim.report(&[&col]);
    assert_eq!(r.penetrations, 9, "{r:?}");
    assert!(r.max_penetration > 0.15, "{r:?}");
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
    // CUSICK_CFG="substeps,iterations,jitter,frames;..." (Y up here).
    let ped = {
        let mut c = Mesh::cylinder(0.09, 0.1, 128, true);
        for q in c.positions_mut() {
            q[1] -= 0.05;
        }
        c
    };
    let col = ClothCollider::new(&ped).unwrap();
    let cols: Vec<&ClothCollider> = if std::env::var_os("CUSICK_NOCOL").is_some() {
        vec![]
    } else {
        vec![&col]
    };
    let cfg = std::env::var("CUSICK_CFG").unwrap_or("32,2,0,96".into());
    for run in cfg.split(';') {
        let v: Vec<f32> = run.split(',').map(|x| x.trim().parse().unwrap()).collect();
        let (substeps, iters, jitter, frames) = (v[0] as u32, v[1] as u32, v[2], v[3] as u32);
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
        let d = ClothOptions::default();
        let o = ClothOptions {
            substeps,
            stretch_iterations: iters,
            damping: v.get(4).copied().unwrap_or(d.damping),
            bend: v.get(5).copied().unwrap_or(d.bend),
            attachments: v.get(6).is_none_or(|&a| a > 0.0),
            shear: v.get(7).copied().unwrap_or(d.shear),
            ..d
        };
        let mut s = ClothSim::new(&m, &pins, &o).unwrap();
        let t0 = std::time::Instant::now();
        let mut prev_x: Vec<Point3> = s.positions().to_vec();
        for f in 0..frames {
            s.step_frame(&cols).unwrap();
            // Mean azimuthal and radial speed of the free vertices (m/s).
            let (mut tang, mut rad, mut cnt) = (0.0f32, 0.0f32, 0usize);
            for (i, (a, b)) in prev_x.iter().zip(s.positions()).enumerate() {
                if pins.binary_search(&(i as u32)).is_ok() {
                    continue;
                }
                let rr = (b[0] * b[0] + b[2] * b[2]).sqrt();
                if rr < 1e-6 {
                    continue;
                }
                let (ex, ez) = (b[0] / rr, b[2] / rr);
                let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
                tang += (ex * dz - ez * dx) * o.fps;
                rad += (ex * dx + ez * dz) * o.fps;
                cnt += 1;
            }
            prev_x = s.positions().to_vec();
            let tang = tang / cnt.max(1) as f32;
            let rad = rad / cnt.max(1) as f32;
            if f % 24 == 23 || f + 1 == frames {
                let r = s.report(&cols);
                let x = s.positions();
                let mut ten: Vec<f32> = Vec::new();
                let mut com: Vec<f32> = Vec::new();
                for &(a, b, l) in &s.edges {
                    let e = length(sub(x[b as usize], x[a as usize])) / l - 1.0;
                    if e >= 0.0 {
                        ten.push(e)
                    } else {
                        com.push(-e)
                    }
                }
                let p95 = |v: &mut Vec<f32>| {
                    v.sort_by(f32::total_cmp);
                    if v.is_empty() {
                        0.0
                    } else {
                        v[((v.len() - 1) as f32 * 0.95) as usize]
                    }
                };
                let n_t = ten.len();
                let n_c = com.len();
                let rim: Vec<f32> = (0..200)
                    .map(|j| {
                        let q = x[(1 + 49 * 200 + j) as usize];
                        (q[0] * q[0] + q[2] * q[2]).sqrt()
                    })
                    .collect();
                let mean_r2 = rim.iter().map(|r| r * r).sum::<f32>() / 200.0;
                let dc = (mean_r2 - 0.0081) / (0.0225 - 0.0081);
                // nodes: local maxima of the 9-point smoothed rim radius
                let sm: Vec<f32> = (0..200)
                    .map(|j| (0..9).map(|k| rim[(j + 200 + k - 4) % 200]).sum::<f32>() / 9.0)
                    .collect();
                let mean = sm.iter().sum::<f32>() / 200.0;
                let nodes = (0..200)
                    .filter(|&j| {
                        sm[j] > mean
                            && (1..=6).all(|k| {
                                sm[j] >= sm[(j + k) % 200] && sm[j] > sm[(j + 200 - k) % 200]
                            })
                    })
                    .count();
                println!(
                    "sub {substeps} it {iters} jit {jitter} shear {} f{} max {:.3} ten p95 {:.4} ({n_t}) comp p95 {:.4} ({n_c}) rms {:.4} dc~ {:.3} nodes {nodes} amp {:.4} t {:.1}s tang {tang:.4} rad {rad:.4}",
                    o.shear, f + 1, r.max_strain, p95(&mut ten), p95(&mut com), r.rms_speed, dc,
                    sm.iter().cloned().fold(0.0, f32::max) - sm.iter().cloned().fold(1.0, f32::min),
                    t0.elapsed().as_secs_f32()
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

/// Hang diagnostics: the benchmark's 1 m sheet pinned at two corners.
/// `HANG_CFG="substeps,iters,damping,frames[,bend,attach]"`. Prints the free
/// vertices' rms speed and the mirror asymmetry (x -> -x) every second.
#[test]
#[ignore]
fn hang_debug() {
    let cfg = std::env::var("HANG_CFG").unwrap_or("32,4,1,240".into());
    for run in cfg.split(';') {
        let v: Vec<f32> = run.split(',').map(|x| x.trim().parse().unwrap()).collect();
        let d = ClothOptions::default();
        let o = ClothOptions {
            substeps: v[0] as u32,
            stretch_iterations: v[1] as u32,
            damping: v[2],
            bend: v.get(4).copied().unwrap_or(d.bend),
            attachments: v.get(5).is_none_or(|&a| a > 0.0),
            stretch: v.get(6).copied().unwrap_or(d.stretch),
            shear: v.get(7).copied().unwrap_or(d.shear),
            attachment_slack: v.get(8).copied().unwrap_or(d.attachment_slack),
            ..d
        };
        let n = 100u32;
        let w = n + 1;
        let m = sheet(n, 1.0, 1.0);
        let mut s = ClothSim::new(&m, &[0, n], &o).unwrap();
        let t0 = std::time::Instant::now();
        let mut prev: Vec<Point3> = s.positions().to_vec();
        for f in 0..v[3] as u32 {
            s.step_frame(&[]).unwrap();
            if f + 1 == v[3] as u32 {
                let x = s.positions();
                let mut sp: Vec<(f32, u32)> = (0..x.len())
                    .map(|i| (length(sub(x[i], prev[i])) * o.fps, i as u32))
                    .collect();
                sp.sort_by(|a, b| b.0.total_cmp(&a.0));
                let rows: Vec<String> = sp[..8].iter().map(|&(v, i)| format!("({},{}) {v:.3}", i % w, i / w)).collect();
                let band = |lo: u32, hi: u32| {
                    let it: Vec<f32> = sp.iter().filter(|p| p.1 / w >= lo && p.1 / w < hi).map(|p| p.0).collect();
                    (it.iter().map(|v| v * v).sum::<f32>() / it.len() as f32).sqrt()
                };
                println!("fastest {rows:?} rms rows 0-10 {:.4} 10-50 {:.4} 50-101 {:.4}", band(0, 10), band(10, 50), band(50, 101));
            }
            prev = s.positions().to_vec();
            if f + 1 == v[3] as u32 {
                println!("{run} sim {:.2}s", t0.elapsed().as_secs_f32());
                // HANG_DUMP=<prefix>: final positions as raw little-endian f32.
                if let Some(d) = std::env::var_os("HANG_DUMP") {
                    let mut b = Vec::new();
                    for q in s.positions() {
                        for c in q {
                            b.extend_from_slice(&c.to_le_bytes());
                        }
                    }
                    let path = format!("{}-{}.f32", d.to_string_lossy(), run.replace(',', "_"));
                    std::fs::write(path, b).unwrap();
                }
            }
            if f % 24 == 23 || (f + 1).is_power_of_two() {
                let x = s.positions();
                let mut asym = 0.0f32;
                for j in 0..w {
                    for i in 0..w {
                        let a = x[(j * w + i) as usize];
                        let b = x[(j * w + n - i) as usize];
                        let e = ((a[0] + b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
                        asym = asym.max(e);
                    }
                }
                let r = s.report(&[]);
                let low = x[(n * w + n / 2) as usize];
                println!("{run} t {:.0}s top-edge sag {:.4} (of width 1)", (f + 1) as f32 / 24.0, top_sag(&x[..w as usize]));
                println!(
                    "{run} t {:.0}s rms {:.4} asym {:.4} max_strain {:.3} p95 {:.4} bottom-mid {:?}",
                    (f + 1) as f32 / 24.0, r.rms_speed, asym, r.max_strain, r.p95_strain, low
                );
            }
        }
    }
}

/// Largest distance of a row of points from the line through its ends.
fn top_sag(row: &[Point3]) -> f32 {
    let (a, b) = (row[0], row[row.len() - 1]);
    let u = sub(b, a);
    let l = length(u);
    row.iter()
        .map(|&p| {
            let r = sub(p, a);
            let t = (r[0] * u[0] + r[1] * u[1] + r[2] * u[2]) / (l * l);
            length([r[0] - t * u[0], r[1] - t * u[1], r[2] - t * u[2]])
        })
        .fold(0.0, f32::max)
}

/// Membrane tests mirroring bench-blender/membrane.py (no attachments):
/// MEMB_CFG="kind,h,a,b,stretch,shear[,substeps,iters]" (kind 0 tensile:
/// a W x b L strip hanging from its top row; 1 shear: an a L x b H panel
/// cantilevered in its own plane from its left column). Prints the strain
/// or the end drop and the effective modulus over the weight (m).
#[test]
#[ignore]
fn membrane_debug() {
    let cfg = std::env::var("MEMB_CFG").unwrap_or("0,0.01,0.04,0.3,5000,500".into());
    for run in cfg.split(';') {
        let v: Vec<f32> = run.split(',').map(|x| x.trim().parse().unwrap()).collect();
        let (h, a, b) = (v[1], v[2], v[3]);
        let (na, nb) = ((a / h).round() as u32, (b / h).round() as u32);
        let w = na + 1;
        let mut p = Vec::new();
        for j in 0..=nb {
            for i in 0..=na {
                p.push([i as f32 * h, -(j as f32) * h, 0.0]);
            }
        }
        let mut f = Vec::new();
        for j in 0..nb {
            for i in 0..na {
                let q = j * w + i;
                f.push([q, q + w, q + w + 1, q + 1]);
            }
        }
        let m = Mesh::from_polygons(&p, &f).unwrap();
        let pins: Vec<u32> = if v[0] == 0.0 { (0..w).collect() } else { (0..=nb).map(|j| j * w).collect() };
        let d = ClothOptions::default();
        let o = ClothOptions {
            stretch: v[4],
            shear: v[5],
            substeps: v.get(6).map_or(32, |&s| s as u32),
            stretch_iterations: v.get(7).map_or(8, |&s| s as u32),
            attachments: false,
            ..d
        };
        let mut s = ClothSim::new(&m, &pins, &o).unwrap();
        s.run(480, false, &[]).unwrap();
        let x = s.positions();
        let rg = o.density * 9.81;
        if v[0] == 0.0 {
            let c = na / 2;
            let mut sum = 0.0;
            for j in 0..nb {
                sum += length(sub(x[((j + 1) * w + c) as usize], x[(j * w + c) as usize]));
            }
            let mean = sum / (nb as f32 * h) - 1.0;
            println!("MEMB tensile {run} mean_strain {mean:.5} k_eff/rho_g {:.2} m (k_eff {:.2} N/m)", b / (2.0 * mean), rg * b / (2.0 * mean));
        } else {
            let mut drop = 0.0;
            for j in 0..=nb {
                drop += -(x[(j * w + na) as usize][1] + j as f32 * h);
            }
            drop /= (nb + 1) as f32;
            println!("MEMB shear {run} drop {drop:.5} G_eff/rho_g {:.3} m (G_eff {:.3} N/m)", a * a / (2.0 * drop), rg * a * a / (2.0 * drop));
        }
    }
}

/// A vertex as near one pin as another is attached to both, so a sheet
/// hung from two mirrored corners is not pulled towards the lower id.
#[test]
fn equally_near_pins_both_attach() {
    let m = sheet(10, 1.0, 1.0);
    let s = ClothSim::new(&m, &[0, 10], &ClothOptions::default()).unwrap();
    // 119 free vertices, plus a second attachment for the 11 of the
    // middle column (x = 0).
    assert_eq!(s.constraint_counts().2, 119 + 11);
    let mut s = s;
    s.run(4, false, &[]).unwrap();
    let x = s.positions();
    let mut asym = 0.0f32;
    for j in 0..11 {
        for i in 0..11 {
            let (a, b) = (x[j * 11 + i], x[j * 11 + 10 - i]);
            asym = asym.max((a[0] + b[0]).abs() + (a[1] - b[1]).abs() + (a[2] - b[2]).abs());
        }
    }
    assert!(asym < 2e-3, "mirror asymmetry {asym}");
}

/// A zero-area collider triangle is never the one a point is judged
/// against: a point inside a ball stays inside even when a degenerate
/// triangle sits right next to it.
#[test]
fn zero_area_collider_triangles_are_skipped() {
    let ball = Mesh::uv_sphere(0.3, 24, 12);
    let mut pos: Vec<Point3> = ball.positions().to_vec();
    let mut tris = ball.to_triangles();
    let o = pos.len() as u32;
    pos.extend([[0.0, 0.05, 0.0], [0.01, 0.05, 0.0], [0.02, 0.05, 0.0]]);
    tris.push([o, o + 1, o + 2]);
    let c = ClothCollider::from_triangles(pos, tris).unwrap();
    let h = c.query([0.01, 0.051, 0.0], 1.0).unwrap();
    assert!(h.signed_distance < -0.2, "{h:?}");
    // Only degenerate triangles: no collider.
    assert!(ClothCollider::from_triangles(vec![[0.0; 3]; 3], vec![[0, 1, 2]]).is_none());
}

/// A sheet hung from its two top corners sags between them: the
/// attachments' slack lets the top edge stretch (with none it stays
/// nearly straight).
#[test]
fn two_pin_sheet_sags_between_the_pins() {
    let n = 40u32;
    let m = sheet(n, 1.0, 1.0);
    let run = |slack: f32| {
        // A limp fabric (Blender's default bending on this sheet).
        let o = ClothOptions {
            attachment_slack: slack,
            bend: 1e-7,
            ..Default::default()
        };
        let mut s = ClothSim::new(&m, &[0, n], &o).unwrap();
        s.run(96, false, &[]).unwrap();
        top_sag(&s.positions()[..(n + 1) as usize])
    };
    let (none, slack) = (run(0.0), run(0.1));
    // Measured: 6.2 % of the span with the default slack, 2.4 % without.
    assert!(slack > 0.04 && slack > 2.0 * none, "sag {slack} with slack, {none} without");
}

/// Two `n` x `n` sheets in one mesh: a 0.6 m one at `y0` and a 0.4 m one
/// above it at `y1`.
fn two_layers(n: u32, y0: f32, y1: f32) -> Mesh {
    let (a, b) = (sheet(n, 0.6, y0), sheet(n, 0.4, y1));
    let mut p: Vec<Point3> = a.positions().to_vec();
    p.extend_from_slice(b.positions());
    let w = n + 1;
    let mut f = Vec::new();
    for off in [0, w * w] {
        for j in 0..n {
            for i in 0..n {
                let q = off + j * w + i;
                f.push([q, q + w, q + w + 1, q + 1]);
            }
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
fn layers_stay_apart_with_self_collision() {
    // Both sheets fall onto a floor; the upper one lands on the lower.
    let floor = ClothCollider::new(&sheet(4, 4.0, 0.0)).unwrap();
    let n = 20;
    let m = two_layers(n, 0.05, 0.1);
    let lower = ((n + 1) * (n + 1)) as usize;
    let run = |self_collision: bool| {
        let opts = ClothOptions { self_collision, ..Default::default() };
        let mut sim = ClothSim::new(&m, &[], &opts).unwrap();
        sim.run(36, false, &[&floor]).unwrap();
        let p = sim.positions();
        let top_low = p[lower..].iter().map(|q| q[1]).fold(f32::INFINITY, f32::min);
        let bottom_high = p[..lower].iter().map(|q| q[1]).fold(f32::NEG_INFINITY, f32::max);
        let mut out = m.clone();
        sim.write_back(&mut out);
        let crossings = crate::ops::self_intersections(&out, usize::MAX).count;
        (top_low, bottom_high, crossings)
    };
    let (top, bottom, crossings) = run(true);
    // radius = min(thickness 0.005, 0.4 x 0.02 m edge) = 0.005.
    assert!(top > bottom + 0.004, "upper sheet's lowest {top} vs lower sheet's highest {bottom}");
    assert_eq!(crossings, 0);
    // Without it the upper sheet falls through to the floor.
    let (top, bottom, _) = run(false);
    assert!(top <= bottom + 0.001, "upper {top}, lower {bottom}");
}

#[test]
fn resumed_self_collision_keeps_resting_layers_apart() {
    // Each `cloth_simulate` call builds a new simulation from the mesh: an
    // upper sheet starting closer to the lower one than the contact
    // distance (0.005) must stay on top across calls.
    let floor = ClothCollider::new(&sheet(4, 4.0, 0.0)).unwrap();
    let n = 20;
    let mut m = two_layers(n, 0.01, 0.0135);
    let lower = ((n + 1) * (n + 1)) as usize;
    let opts = ClothOptions { self_collision: true, ..Default::default() };
    for call in 0..3 {
        if call > 0 {
            // Start the next call closer than the contact distance again.
            let p = m.positions_mut();
            let bottom_high = p[..lower].iter().map(|q| q[1]).fold(f32::NEG_INFINITY, f32::max);
            let top_low = p[lower..].iter().map(|q| q[1]).fold(f32::INFINITY, f32::min);
            for q in &mut p[lower..] {
                q[1] -= top_low - bottom_high - 0.0035;
            }
        }
        let mut sim = ClothSim::new(&m, &[], &opts).unwrap();
        sim.run(24, false, &[&floor]).unwrap();
        sim.write_back(&mut m);
        let p = m.positions();
        let top_low = p[lower..].iter().map(|q| q[1]).fold(f32::INFINITY, f32::min);
        let bottom_high = p[..lower].iter().map(|q| q[1]).fold(f32::NEG_INFINITY, f32::max);
        assert!(top_low > bottom_high + 0.003, "call {call}: upper sheet's lowest {top_low} vs lower's highest {bottom_high}");
        assert_eq!(crate::ops::self_intersections(&m, usize::MAX).count, 0, "call {call}");
    }
}

/// A capped cone as cloth, no gravity, 6 frames: (largest move from the
/// start, seconds).
fn cone_probe(self_collision: bool) -> (f32, f64) {
    let m = Mesh::cone(0.3, 0.4, 2000, true);
    let opts = ClothOptions { self_collision, gravity: [0.0; 3], ..Default::default() };
    let t = std::time::Instant::now();
    let mut sim = ClothSim::new(&m, &[], &opts).unwrap();
    for _ in 0..6 {
        sim.step_frame(&[]).unwrap();
    }
    let moved = sim
        .positions()
        .iter()
        .zip(m.positions())
        .map(|(p, q)| length(sub(*p, *q)))
        .fold(0.0f32, f32::max);
    (moved, t.elapsed().as_secs_f64())
}

#[test]
fn cone_stays_put_with_self_collision() {
    // The apex links to all 2000 base vertices and the base is one fan of
    // slivers: every triangle touching a vertex's direct neighbours is
    // excluded, so nothing pushes the apex through the base, and the
    // contact scale follows the vertex spacing, not the long sides.
    // Times: the faster of two runs each, and a loose bound (a loaded gate
    // stretches both; the crossing search's hub blow-up was 15x).
    let best = |s: bool| {
        let (a, b) = (cone_probe(s), cone_probe(s));
        (a.0, a.1.min(b.1))
    };
    let (off, t_off) = best(false);
    let (on, t_on) = best(true);
    eprintln!("cone: moved {on:.4} m in {t_on:.2} s with self-collision, {off:.4} m in {t_off:.2} s without");
    assert!(on - off < 0.01, "moved {on} m with self-collision, {off} m without");
    assert!(t_on < 6.0 * t_off + 2.0, "{t_on:.2} s with self-collision, {t_off:.2} s without");
}

/// The two layers with every lower-layer vertex linked to the one above it
/// (ladder quads along each row): another cloth with the same slots,
/// whose rings cross the layers.
fn two_layers_linked(n: u32) -> Mesh {
    let m = two_layers(n, 0.05, 0.1);
    let w = n + 1;
    let mut f: Vec<[u32; 4]> = Vec::new();
    for j in 0..w {
        for i in 0..n {
            let q = j * w + i;
            f.push([q, q + 1, q + 1 + w * w, q + w * w]);
        }
    }
    Mesh::from_polygons(m.positions(), &f).unwrap()
}

#[test]
fn self_collision_does_not_depend_on_thread_history() {
    // The candidate search keeps per-thread scratch: a cloth simulated
    // after another one on the same thread must come out the same.
    let floor = ClothCollider::new(&sheet(4, 4.0, 0.0)).unwrap();
    let n = 20;
    let run = |m: &Mesh| {
        let opts = ClothOptions { self_collision: true, ..Default::default() };
        let mut sim = ClothSim::new(m, &[], &opts).unwrap();
        sim.run(36, false, &[&floor]).unwrap();
        sim.positions().to_vec()
    };
    let m = two_layers(n, 0.05, 0.1);
    // With rayon the search runs on the pool's workers: a one-thread pool
    // makes both cloths run on the same worker.
    #[cfg(feature = "rayon")]
    let on_one_thread = |f: &(dyn Fn() -> Vec<Point3> + Sync)| {
        rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap().install(f)
    };
    #[cfg(not(feature = "rayon"))]
    let on_one_thread = |f: &(dyn Fn() -> Vec<Point3> + Sync)| {
        std::thread::scope(|s| s.spawn(f).join().unwrap())
    };
    let fresh = on_one_thread(&|| run(&m));
    let after = on_one_thread(&|| {
        run(&two_layers_linked(n));
        run(&m)
    });
    assert!(fresh == after, "the result depends on what ran before on the thread");
}

/// `memory_bytes` counts the contact planes and scratch, and stays within
/// the per-vertex estimate `cloth_simulate` checks before it runs
/// (`CLOTH_BYTES_PER_VERTEX` + `CLOTH_PLANE_BYTES` per collider).
#[test]
fn memory_bytes_counts_planes_and_fits_the_estimate() {
    use crate::ops::cloth::budget::{
        CLOTH_BYTES_PER_COLLIDER_TRI, CLOTH_BYTES_PER_VERTEX, CLOTH_PLANE_BYTES,
        CLOTH_SELF_BYTES_PER_VERTEX,
    };
    let ball = Mesh::uv_sphere(0.3, 24, 12);
    let col = ClothCollider::new(&ball).unwrap();
    let m = sheet(40, 1.2, 0.4);
    // The collider's kept heap is well inside its per-triangle estimate
    // (which also covers the build-time peak).
    let tris = col.num_triangles() as u64;
    assert!(col.memory_bytes() as u64 * 2 <= tris * CLOTH_BYTES_PER_COLLIDER_TRI, "{} bytes per triangle", col.memory_bytes() as u64 / tris);
    let opts = ClothOptions { self_collision: true, ..Default::default() };
    let mut sim = ClothSim::new(&m, &[], &opts).unwrap();
    let before = sim.memory_bytes();
    sim.step_frame(&[&col]).unwrap();
    let after = sim.memory_bytes();
    let n = m.num_vertices();
    assert!(after >= before + n * 28, "{before} -> {after}");
    assert!(
        (after as u64) <= n as u64 * (CLOTH_BYTES_PER_VERTEX + CLOTH_SELF_BYTES_PER_VERTEX + CLOTH_PLANE_BYTES),
        "{} bytes per vertex",
        after / n
    );
}

#[test]
#[ignore]
fn sphere_debug() {
    // SPHERE_CFG="n,size,radius,frames,damping,shear[,friction,bend,iterations,substeps,self_collision];..." (Y up):
    // the bench's sphere drape (density 0.15, thickness 5 mm, Blender's
    // bending) at any scale; prints the RMS speed of the free vertices on and
    // off the sphere every 24 frames.
    let cfg = std::env::var("SPHERE_CFG").unwrap_or("100,1,0.25,240,1,34.6".into());
    for run in cfg.split(';') {
        let v: Vec<f32> = run.split(',').map(|x| x.trim().parse().unwrap()).collect();
        let (n, size, r, frames) = (v[0] as u32, v[1], v[2], v[3] as u32);
        let ball = Mesh::uv_sphere(r, 64, 32);
        let col = ClothCollider::new(&ball).unwrap();
        let m = sheet(n, size, r + 0.1);
        let d = ClothOptions::default();
        let o = ClothOptions {
            density: 0.15,
            thickness: 0.005,
            bend: v.get(7).copied().unwrap_or(5.3955e-8),
            damping: v[4],
            shear: v[5],
            friction: v.get(6).copied().unwrap_or(d.friction),
            stretch_iterations: v.get(8).map_or(d.stretch_iterations, |&x| x as u32),
            substeps: v.get(9).map_or(d.substeps, |&x| x as u32),
            self_collision: v.get(10).is_none_or(|&x| x > 0.0),
            ..d
        };
        let mut s = ClothSim::new(&m, &[], &o).unwrap();
        let t0 = std::time::Instant::now();
        let mut prev: Vec<Point3> = s.positions().to_vec();
        let mut line = String::new();
        let mut last_d: Vec<Vec3> = Vec::new();
        for f in 0..frames {
            s.step_frame(&[&col]).unwrap();
            if f % 24 == 23 || f + 1 == frames {
                let (mut on, mut non, mut off, mut noff) = (0.0f32, 0usize, 0.0f32, 0usize);
                for (a, b) in prev.iter().zip(s.positions()) {
                    let sp = length(sub(*b, *a)) * o.fps;
                    if length(*b) < r + 0.02 {
                        on += sp * sp;
                        non += 1;
                    } else {
                        off += sp * sp;
                        noff += 1;
                    }
                }
                let all = ((on + off) / (non + noff) as f32).sqrt();
                let nx = s.positions().len() as f32;
                let c = s.positions().iter().fold([0.0f32; 3], |a, q| add(a, *q));
                line += &format!(
                    " f{} {all:.4} (on {:.4}/{non} off {:.4}/{noff}) centroid y {:.4} xz ({:.4},{:.4})",
                    f + 1,
                    (on / non.max(1) as f32).sqrt(),
                    (off / noff.max(1) as f32).sqrt(),
                    c[1] / nx,
                    c[0] / nx,
                    c[2] / nx
                );
            }
            if f + 2 == frames {
                last_d = s.positions().iter().zip(&prev).map(|(b, a)| sub(*b, *a)).collect();
            }
            if f + 1 == frames {
                // Where the last frame's motion is, and whether it reverses
                // (jitter: successive displacements opposed) or keeps going
                // (sliding).
                let x = s.positions();
                let d: Vec<Vec3> = x.iter().zip(&prev).map(|(b, a)| sub(*b, *a)).collect();
                let mut idx: Vec<usize> = (0..x.len()).collect();
                idx.sort_by(|&a, &b| length(d[b]).total_cmp(&length(d[a])));
                let tot: f32 = d.iter().map(|v| dot(*v, *v)).sum();
                let gap = |i: usize| length(x[i]) - r;
                let contact: f32 = (0..x.len()).filter(|&i| gap(i) < 2.0 * o.thickness).map(|i| dot(d[i], d[i])).sum();
                let top = &idx[..x.len() / 100];
                let cosw: f32 = top
                    .iter()
                    .map(|&i| dot(d[i], last_d[i]) / (length(d[i]) * length(last_d[i])).max(1e-12))
                    .sum::<f32>()
                    / top.len() as f32;
                println!(
                    "  last frame: {:.0}% of the motion within 2 thickness of the sphere; fastest 1%: mean cos(d_f, d_f-1) {cosw:.2}",
                    100.0 * contact / tot.max(1e-20)
                );
                for &i in &idx[..10] {
                    let c = dot(d[i], last_d[i]) / (length(d[i]) * length(last_d[i])).max(1e-12);
                    println!(
                        "    v{i} speed {:.3} gap {:.4} y {:.3} rxz {:.3} cos {c:.2}",
                        length(d[i]) * o.fps,
                        gap(i),
                        x[i][1],
                        (x[i][0] * x[i][0] + x[i][2] * x[i][2]).sqrt()
                    );
                }
            }
            prev = s.positions().to_vec();
        }
        let (b, c) = s.selfc.as_ref().map_or((0, 0), |c| (c.builds, c.contacts));
        println!("{run}: {:.2}s self-collision builds {b} contacts at the end {c}{line}", t0.elapsed().as_secs_f32());
    }
}

/// Incline test mirroring bench-blender/friction.py: a 10 cm patch (1 cm
/// edges) on a flat collider tilted by theta about x (gravity -Z), with the
/// bench rows' material (density 0.15, thickness 5 mm, Blender's bending
/// and shear at vertex mass 0.3 kg: `cloth::blender_material` in
/// meshforge-bench). FRICTION_CFG="mu,mu,...;theta,theta,...[;frames[;damping]]"
/// (theta -1: free fall, no collider); with FRICTION_OUT=path, appends a
/// JSON line per run with the centroid's travel down the slope at every
/// frame (bench-blender/friction_fit.py reads both sides).
#[test]
#[ignore]
fn friction_debug() {
    use std::io::Write;
    let cfg = std::env::var("FRICTION_CFG").unwrap_or("0.5;0,5,10,30".into());
    let parts: Vec<&str> = cfg.split(';').collect();
    let num = |s: &str| -> Vec<f32> { s.split(',').map(|x| x.trim().parse().unwrap()).collect() };
    let mus = num(parts[0]);
    let thetas = num(parts[1]);
    let frames: u32 = parts.get(2).map_or(96, |s| s.trim().parse().unwrap());
    let d = ClothOptions::default();
    let damping = parts.get(3).map_or(d.damping, |s| s.trim().parse().unwrap());
    let mut out = std::env::var("FRICTION_OUT").ok().map(|p| {
        std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap()
    });
    let (side, h) = (0.1f32, 0.01f32);
    let (rho, vmass, g) = (0.15f64, 0.3f64, 9.81f64);
    let bend = (rho * g * 0.022 * 0.5 * (h as f64).powi(3) / vmass) as f32;
    let shear = (rho * 1_610.0 * h as f64 / vmass * 4.3) as f32;
    for &mu in &mus {
        for &theta in &thetas {
            let free_fall = theta < 0.0;
            let th = theta.max(0.0).to_radians();
            let (c, s) = (th.cos(), th.sin());
            let (u, v, nrm) = ([1.0f32, 0.0, 0.0], [0.0, c, s], [0.0, -s, c]);
            let at = |a: f32, b: f32, o: f32| add(add(scale(u, a), scale(v, b)), scale(nrm, o));
            let l = 12.0f32;
            let mut pp = Vec::new();
            for j in 0..=40 {
                for i in 0..2 {
                    pp.push(at((i as f32 - 0.5) * 2.0, 1.0 - 2.0 * l * j as f32 / 40.0, 0.0));
                }
            }
            let pf: Vec<[u32; 4]> = (0..40).map(|j| [j * 2, (j + 1) * 2, (j + 1) * 2 + 1, j * 2 + 1]).collect();
            let plane = Mesh::from_polygons(&pp, &pf).unwrap();
            let col = ClothCollider::new(&plane).unwrap();
            let n = (side / h).round() as u32;
            let mut cp = Vec::new();
            for j in 0..=n {
                for i in 0..=n {
                    // Centred on the origin, as in friction.py (f32 positions
                    // 11 m out round away the small speed changes of a slow
                    // slide near breakaway).
                    cp.push(at(-side / 2.0 + i as f32 * h, -side / 2.0 + j as f32 * h, 0.006));
                }
            }
            let w = n + 1;
            let cf: Vec<[u32; 4]> = (0..n)
                .flat_map(|j| (0..n).map(move |i| [j * w + i, j * w + i + 1, (j + 1) * w + i + 1, (j + 1) * w + i]))
                .collect();
            let m = Mesh::from_polygons(&cp, &cf).unwrap();
            let o = ClothOptions {
                gravity: [0.0, 0.0, -9.81],
                density: rho as f32,
                thickness: 0.005,
                bend,
                shear,
                friction: mu,
                damping,
                ..d.clone()
            };
            let mut sim = ClothSim::new(&m, &[], &o).unwrap();
            let cols: Vec<&ClothCollider> = if free_fall { vec![] } else { vec![&col] };
            let travel = |x: &[Point3]| -> (f64, f64) {
                let k = x.len() as f64;
                let cen = x.iter().fold([0.0f64; 3], |a, q| [a[0] + q[0] as f64, a[1] + q[1] as f64, a[2] + q[2] as f64]);
                let cen = [cen[0] / k, cen[1] / k, cen[2] / k];
                let along = if free_fall { -cen[2] } else { -(cen[1] * v[1] as f64 + cen[2] * v[2] as f64) };
                (along, cen[1] * nrm[1] as f64 + cen[2] * nrm[2] as f64)
            };
            let s0 = travel(sim.positions()).0;
            let mut sv = vec![0.0f64];
            let mut gap = 0.0;
            for _ in 0..frames {
                sim.step_frame(&cols).unwrap();
                let (a, gp) = travel(sim.positions());
                sv.push(a - s0);
                gap = gp;
            }
            let f = frames as usize;
            println!(
                "FRIC mu {mu} theta {theta:.2} travel {:.5} v_early {:.5} v_late {:.5} gap {gap:.5}",
                sv[f],
                (sv[24] - sv[12]) * 2.0,
                sv[f] - sv[f - 24]
            );
            if let Some(o) = out.as_mut() {
                let s: Vec<String> = sv.iter().map(|x| format!("{x:.6}")).collect();
                writeln!(
                    o,
                    "{{\"side\": \"meshforge\", \"mu\": {mu}, \"damping\": {damping}, \"theta\": {theta}, \"fps\": 24.0, \"s\": [{}], \"gap\": {gap}}}",
                    s.join(", ")
                )
                .unwrap();
            }
        }
    }
}

/// Free fall mirroring bench-blender/airdrag.py: the 10 cm patch of
/// `friction_debug` (1 cm edges, the rows' material), no collider, gravity
/// -Z. AIRDRAG_CFG="damping,damping,...[;frames]"; with AIRDRAG_OUT=path,
/// appends a JSON line per run with the centroid's drop at every frame
/// (bench-blender/airdrag_fit.py fits both sides).
#[test]
#[ignore]
fn airdrag_debug() {
    use std::io::Write;
    let cfg = std::env::var("AIRDRAG_CFG").unwrap_or("1;96".into());
    let parts: Vec<&str> = cfg.split(';').collect();
    let dampings: Vec<f32> = parts[0].split(',').map(|x| x.trim().parse().unwrap()).collect();
    let frames: u32 = parts.get(1).map_or(96, |s| s.trim().parse().unwrap());
    let mut out = std::env::var("AIRDRAG_OUT")
        .ok()
        .map(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap());
    let (side, h) = (0.1f32, 0.01f32);
    let n = (side / h).round() as u32;
    let w = n + 1;
    let mut cp = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            cp.push([-side / 2.0 + i as f32 * h, -side / 2.0 + j as f32 * h, 0.0]);
        }
    }
    let cf: Vec<[u32; 4]> = (0..n)
        .flat_map(|j| (0..n).map(move |i| [j * w + i, j * w + i + 1, (j + 1) * w + i + 1, (j + 1) * w + i]))
        .collect();
    let m = Mesh::from_polygons(&cp, &cf).unwrap();
    let (rho, vmass, g) = (0.15f64, 0.3f64, 9.81f64);
    for &damping in &dampings {
        let o = ClothOptions {
            gravity: [0.0, 0.0, -9.81],
            density: rho as f32,
            bend: (rho * g * 0.022 * 0.5 * (h as f64).powi(3) / vmass) as f32,
            shear: (rho * 1_610.0 * h as f64 / vmass * 4.3) as f32,
            damping,
            ..ClothOptions::default()
        };
        let mut sim = ClothSim::new(&m, &[], &o).unwrap();
        let drop = |x: &[Point3]| -> f64 { -x.iter().map(|q| q[2] as f64).sum::<f64>() / x.len() as f64 };
        let s0 = drop(sim.positions());
        let mut sv = vec![0.0f64];
        for _ in 0..frames {
            sim.step_frame(&[]).unwrap();
            sv.push(drop(sim.positions()) - s0);
        }
        let f = frames as usize;
        println!("DRAG damping {damping} speed over last second {:.4}", sv[f] - sv[f - 24]);
        if let Some(o) = out.as_mut() {
            let s: Vec<String> = sv.iter().map(|x| format!("{x:.6}")).collect();
            writeln!(o, "{{\"side\": \"meshforge\", \"damping\": {damping}, \"fps\": 24.0, \"s\": [{}]}}", s.join(", ")).unwrap();
        }
    }
}

/// `sheet(n, ..)` with its vertex order shuffled (seeded Fisher-Yates;
/// faces remapped). Returns the mesh and each old index's new index.
fn shuffled_sheet(n: u32, seed: u64) -> (Mesh, Vec<u32>) {
    let w = n + 1;
    let count = (w * w) as usize;
    let mut order: Vec<u32> = (0..count as u32).collect();
    let mut s = seed;
    for i in (1..count).rev() {
        s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        order.swap(i, (s >> 33) as usize % (i + 1));
    }
    // order[new] = old
    let mut to_new = vec![0u32; count];
    for (new, &old) in order.iter().enumerate() {
        to_new[old as usize] = new as u32;
    }
    let old = |j: u32, i: u32| [-0.5 + i as f32 / n as f32, 1.0, -0.5 + j as f32 / n as f32];
    let p: Vec<Point3> = order.iter().map(|&o| old(o / w, o % w)).collect();
    let mut f = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            f.push([a, a + w, a + w + 1, a + 1].map(|v| to_new[v as usize]));
        }
    }
    (Mesh::from_polygons(&p, &f).unwrap(), to_new)
}

#[test]
fn scattered_small_cloth_uses_long_blocks_with_the_same_bits() {
    let n = 30u32;
    // Ordered: small enough for the short blocks, and they interleave.
    let m = sheet(n, 1.0, 1.0);
    let sim = ClothSim::new(&m, &[0, n], &ClothOptions::default()).unwrap();
    assert!(sim.stretch.len() < SMALL_STRETCH && sim.stretch.len() > 4 * SMALL_BLOCK);
    assert!(
        sim.small_blocks,
        "ordered grid should keep the short blocks"
    );

    // Shuffled: every short block alone in its colour, so the long ones.
    let (m, to_new) = shuffled_sheet(n, 12288);
    let pins = [to_new[0], to_new[n as usize]];
    let mut long = ClothSim::new(&m, &pins, &ClothOptions::default()).unwrap();
    assert!(!long.small_blocks, "shuffled grid should fall back");
    let short = colour_blocks(&long.stretch, long.x.len(), SMALL_BLOCK);
    let nshort: usize = short.iter().map(Vec::len).sum();
    assert_eq!(nshort, short.len(), "every short block has its own colour");
    assert!(nshort > 1);

    // The same cloth forced through the short blocks: same bits.
    let mut forced = long.clone();
    forced.blocks = short;
    forced.small_blocks = true;
    long.run(20, false, &[]).unwrap();
    forced.run(20, false, &[]).unwrap();
    assert_eq!(hash(long.positions()), hash(forced.positions()));
}

/// A strip 0.1 m x 0.02 m in the XZ plane (20 x 4 quads), clamped at its
/// x = 0 end (its first two columns pinned; one pinned row is a hinge): a
/// cantilever.
fn cantilever() -> (Mesh, Vec<u32>) {
    let (nx, nz) = (20u32, 4u32);
    let mut p = Vec::new();
    for j in 0..=nz {
        for i in 0..=nx {
            p.push([0.1 * i as f32 / nx as f32, 0.0, 0.02 * j as f32 / nz as f32]);
        }
    }
    let w = nx + 1;
    let mut f = Vec::new();
    for j in 0..nz {
        for i in 0..nx {
            let a = j * w + i;
            f.push([a, a + w, a + w + 1, a + 1]);
        }
    }
    let pins = (0..=nz).flat_map(|j| [j * w, j * w + 1]).collect();
    (Mesh::from_polygons(&p, &f).unwrap(), pins)
}

fn tip_drop(m: &Mesh, pins: &[u32], o: &ClothOptions) -> f32 {
    let mut s = ClothSim::new(m, pins, o).unwrap();
    s.run(48, false, &[]).unwrap();
    // Lowest point (the free end), below the pinned edge at y = 0.
    -s.positions().iter().map(|p| p[1]).fold(f32::INFINITY, f32::min)
}

#[test]
fn unit_stiffness_scales_give_the_same_bits_as_none() {
    let (m, pins) = cantilever();
    let base = ClothOptions { bend: 1e-6, ..Default::default() };
    let run = |o: &ClothOptions| {
        let mut s = ClothSim::new(&m, &pins, o).unwrap();
        s.run(24, false, &[]).unwrap();
        hash(s.positions())
    };
    let n = m.vertex_slots();
    let ones = ClothOptions { bend_scale: vec![1.0; n], stretch_scale: vec![1.0; n], ..base.clone() };
    assert_eq!(run(&base), run(&ones));
}

#[test]
fn stiffer_region_bends_less_and_softer_region_more() {
    let (m, pins) = cantilever();
    let base = ClothOptions { bend: 1e-6, ..Default::default() };
    let n = m.vertex_slots();
    let d0 = tip_drop(&m, &pins, &base);
    let stiff = ClothOptions { bend_scale: vec![100.0; n], ..base.clone() };
    let soft = ClothOptions { bend_scale: vec![0.01; n], ..base.clone() };
    let (ds, dw) = (tip_drop(&m, &pins, &stiff), tip_drop(&m, &pins, &soft));
    // At the default 32 substeps a stiff hinge under-converges (100x the
    // bend lifts the tip only a few millimetres), so the margins are small.
    assert!(ds < d0 - 0.003, "stiff {ds} vs {d0}");
    assert!(dw >= d0, "soft {dw} vs {d0}");
    // 100x on the half next to the pins only: stiffer than none
    let half: Vec<f32> = m.positions().iter().map(|p| if p[0] <= 0.05 { 100.0 } else { 1.0 }).collect();
    let dh = tip_drop(&m, &pins, &ClothOptions { bend_scale: half, ..base.clone() });
    // (the root carries the moment: stiffening it does nearly all the work)
    assert!(dh < d0 - 0.003, "half {dh}, none {d0}, all {ds}");
    // Stretch scale: a sheet hung from one edge stretches more under its
    // own weight where it is softer.
    let m = sheet(10, 1.0, 0.0);
    let pins: Vec<u32> = (0..=10).collect();
    let n = m.vertex_slots();
    let hang = ClothOptions { stretch: 200.0, shear: 50.0, attachments: false, ..Default::default() };
    let lo = |o: &ClothOptions| {
        let mut s = ClothSim::new(&m, &pins, o).unwrap();
        s.run(96, false, &[]).unwrap();
        s.report(&[]).p95_strain
    };
    let e0 = lo(&hang);
    let e1 = lo(&ClothOptions { stretch_scale: vec![0.1; n], ..hang.clone() });
    assert!(e1 > 2.0 * e0, "strain {e1} vs {e0}");
}

#[test]
fn rejects_bad_stiffness_scales() {
    let m = sheet(2, 1.0, 0.0);
    let n = m.vertex_slots();
    for (k, o) in [
        ("bend_scale", ClothOptions { bend_scale: vec![1.0; n + 1], ..Default::default() }),
        ("stretch_scale", ClothOptions { stretch_scale: vec![1.0; 2], ..Default::default() }),
        ("bend_scale", ClothOptions { bend_scale: vec![-1.0; n], ..Default::default() }),
        ("stretch_scale", ClothOptions { stretch_scale: vec![f32::NAN; n], ..Default::default() }),
    ] {
        assert!(
            matches!(ClothSim::new(&m, &[], &o), Err(ClothError::BadOption(b, _)) if b == k),
            "{k}"
        );
    }
}

/// An axis-aligned box from `lo` to `hi` as 12 triangles appended to
/// `pos`/`tris`, wound outwards (`inward`: inside out, a cavity).
fn push_box(pos: &mut Vec<Point3>, tris: &mut Vec<[u32; 3]>, lo: Point3, hi: Point3, inward: bool) {
    push_fine_box(pos, tris, lo, hi, 1, inward);
}

/// [`push_box`] with each side split into `n` x `n` quads.
fn push_fine_box(pos: &mut Vec<Point3>, tris: &mut Vec<[u32; 3]>, lo: Point3, hi: Point3, n: u32, inward: bool) {
    let mut index: std::collections::HashMap<[u32; 3], u32> = std::collections::HashMap::new();
    let mut vert = |q: [f32; 3], pos: &mut Vec<Point3>| -> u32 {
        *index.entry(q.map(f32::to_bits)).or_insert_with(|| {
            pos.push(q);
            pos.len() as u32 - 1
        })
    };
    // Each side: axis k at lo (s = 0) or hi (s = 1); (u, v) the other two
    // axes, ordered so u x v points out.
    for k in 0..3 {
        for side in 0..2 {
            let (u, v) = if side == 1 { ((k + 1) % 3, (k + 2) % 3) } else { ((k + 2) % 3, (k + 1) % 3) };
            let at = |i: u32, j: u32| {
                let mut q = [0.0; 3];
                q[k] = if side == 1 { hi[k] } else { lo[k] };
                q[u] = lo[u] + (hi[u] - lo[u]) * i as f32 / n as f32;
                q[v] = lo[v] + (hi[v] - lo[v]) * j as f32 / n as f32;
                q
            };
            for i in 0..n {
                for j in 0..n {
                    let a = vert(at(i, j), pos);
                    let b = vert(at(i + 1, j), pos);
                    let c = vert(at(i + 1, j + 1), pos);
                    let d = vert(at(i, j + 1), pos);
                    for mut t in [[a, b, c], [a, c, d]] {
                        if inward {
                            t.swap(1, 2);
                        }
                        tris.push(t);
                    }
                }
            }
        }
    }
}

#[test]
fn a_union_collider_skips_buried_faces_only() {
    // Two overlapping boxes: the second's faces inside the first are
    // buried, so a point in the first by the second's buried face reads
    // inside; the plain collider says outside there.
    // Burial goes by each triangle's centre, so the union is as exact as
    // the triangles crossing the other shell's surface are small: 5 cm
    // here.
    let (mut p, mut t) = (Vec::new(), Vec::new());
    push_fine_box(&mut p, &mut t, [-0.5; 3], [0.5; 3], 20, false);
    push_fine_box(&mut p, &mut t, [0.3, -0.2, -0.2], [1.2, 0.2, 0.2], 18, false);
    let q = [0.28, 0.0, 0.0];
    let plain = ClothCollider::from_triangles(p.clone(), t.clone()).unwrap();
    assert!(plain.query(q, 1.0).unwrap().signed_distance > 0.0);
    let u = ClothCollider::union(p.clone(), t.clone()).unwrap();
    assert!(u.is_closed());
    let h = u.query(q, 1.0).unwrap();
    assert!(h.signed_distance < -0.15, "{}", h.signed_distance);
    // The first box's centre (nearest the buried face) reads inside too.
    let h = u.query([0.0; 3], 2.0).unwrap();
    assert!(h.signed_distance < -0.25, "{}", h.signed_distance);
    // The arm and the outside are as before.
    for (q, inside) in [([1.0, 0.0, 0.0], true), ([1.0, 0.3, 0.0], false), ([0.0, 0.0, 0.7], false), ([-0.4, 0.0, 0.0], true)] {
        let a = plain.query(q, 2.0).unwrap().signed_distance;
        let b = u.query(q, 2.0).unwrap().signed_distance;
        assert_eq!(b < 0.0, inside, "{q:?} {b}");
        assert!((a - b).abs() < 1e-6, "{q:?} {a} {b}");
    }
    // One shell, or shells apart: the same collider as from_triangles.
    let (mut p1, mut t1) = (Vec::new(), Vec::new());
    push_box(&mut p1, &mut t1, [-0.5; 3], [0.5; 3], false);
    push_box(&mut p1, &mut t1, [2.0; 3], [3.0; 3], false);
    let a = ClothCollider::from_triangles(p1.clone(), t1.clone()).unwrap();
    let b = ClothCollider::union(p1, t1).unwrap();
    assert_eq!(a.triangles(), b.triangles());
}

#[test]
fn a_union_keeps_cavities() {
    // A hollow box: an outer box and an inner one wound inside out. The
    // inner shell overlaps the outer one but is a cavity: kept, and it
    // buries nothing, so a point in the cavity reads outside (positive)
    // and one in the wall inside.
    let (mut p, mut t) = (Vec::new(), Vec::new());
    push_box(&mut p, &mut t, [-0.5; 3], [0.5; 3], false);
    push_box(&mut p, &mut t, [-0.3; 3], [0.3; 3], true);
    let u = ClothCollider::union(p.clone(), t.clone()).unwrap();
    assert_eq!(u.triangles().len(), t.len());
    let h = u.query([0.0, 0.0, 0.0], 1.0).unwrap();
    assert!((h.signed_distance - 0.3).abs() < 1e-5, "{}", h.signed_distance);
    let h = u.query([0.0, 0.0, 0.4], 1.0).unwrap();
    assert!(h.signed_distance < 0.0, "{}", h.signed_distance);
    // A solid box inside the cavity is kept too (not buried by the outer
    // box's volume: the cavity is not solid).
    push_box(&mut p, &mut t, [-0.1; 3], [0.1; 3], false);
    let u = ClothCollider::union(p, t.clone()).unwrap();
    assert_eq!(u.triangles().len(), t.len());
    assert!(u.query([0.0; 3], 1.0).unwrap().signed_distance < 0.0);
}

#[test]
fn a_cavity_counts_only_for_the_shell_around_it() {
    // Hollow box H (cavity C), a solid bar S from inside the cavity out
    // through H's wall (its box does not contain C's), and a small box X
    // inside both S and C. X is buried in S: C is H's cavity, not S's, so
    // it does not keep X out of S. (Counting every overlapping cavity, X
    // would stay.)
    let (mut p, mut t) = (Vec::new(), Vec::new());
    push_box(&mut p, &mut t, [-1.0; 3], [1.0; 3], false);
    push_box(&mut p, &mut t, [-0.5; 3], [0.5; 3], true);
    push_box(&mut p, &mut t, [0.3, -0.2, -0.2], [1.5, 0.2, 0.2], false);
    let x0 = t.len();
    push_box(&mut p, &mut t, [0.35, -0.05, -0.05], [0.45, 0.05, 0.05], false);
    let x: Vec<[u32; 3]> = t[x0..].to_vec();
    let u = ClothCollider::union(p, t).unwrap();
    let kept = u.triangles();
    let left: Vec<&[u32; 3]> = x.iter().filter(|xt| kept.iter().any(|k| {
        let mut a = **xt;
        let mut b = *k;
        a.sort_unstable();
        b.sort_unstable();
        a == b
    })).collect();
    assert!(left.is_empty(), "{} of X's {} triangles kept", left.len(), x.len());
}

#[test]
fn a_union_caps_its_shells_and_stays_fast() {
    use std::time::Instant;
    // 8000 overlapping boxes: refused at once, naming the cap.
    let (mut p, mut t) = (Vec::new(), Vec::new());
    for i in 0..8000 {
        let o = i as f32 * 1e-4;
        push_box(&mut p, &mut t, [o, 0.0, 0.0], [o + 0.5, 0.5, 0.5], false);
    }
    let t0 = Instant::now();
    let e = ClothCollider::union(p, t).err().unwrap();
    assert!(matches!(e, UnionError::TooManyShells(n) if n == MAX_UNION_SHELLS + 1), "{e}");
    assert!(e.to_string().contains(&MAX_UNION_SHELLS.to_string()), "{e}");
    assert!(t0.elapsed().as_secs_f32() < 1.0, "{:?}", t0.elapsed());
    // 64 boxes all overlapping each other: allowed, and quick.
    let (mut p, mut t) = (Vec::new(), Vec::new());
    for i in 0..MAX_UNION_SHELLS {
        let o = i as f32 * 0.01;
        push_box(&mut p, &mut t, [o, o, 0.0], [o + 0.5, o + 0.5, 0.5], false);
    }
    let t0 = Instant::now();
    let u = ClothCollider::union(p, t.clone()).unwrap();
    assert!(t0.elapsed().as_secs_f32() < 1.0, "{:?}", t0.elapsed());
    assert!(u.triangles().len() < t.len());
    // Every point inside some box reads inside the union.
    for i in 0..MAX_UNION_SHELLS {
        let c = i as f32 * 0.01 + 0.25;
        assert!(u.query([c, c, 0.25], 1.0).unwrap().signed_distance < 0.0, "{i}");
    }
}

#[test]
fn a_union_judges_orientation_by_its_closed_shells_only() {
    // A large open quad far from the origin has a big signed "volume"
    // that depends on where the origin is; it must not turn the solids
    // into cavities.
    let (mut p, mut t) = (Vec::new(), Vec::new());
    push_fine_box(&mut p, &mut t, [-0.5; 3], [0.5; 3], 10, false);
    push_fine_box(&mut p, &mut t, [0.3, -0.2, -0.2], [1.2, 0.2, 0.2], 9, false);
    for flip in [false, true] {
        let (mut p, mut t) = (p.clone(), t.clone());
        let b = p.len() as u32;
        p.extend([[-50.0, -40.0, -50.0], [50.0, -40.0, -50.0], [50.0, -40.0, 50.0], [-50.0, -40.0, 50.0]]);
        if flip {
            t.extend([[b, b + 1, b + 2], [b, b + 2, b + 3]]);
        } else {
            t.extend([[b, b + 2, b + 1], [b, b + 3, b + 2]]);
        }
        let u = ClothCollider::union(p, t).unwrap();
        assert!(u.buried_triangles() > 0, "flip {flip}: nothing buried");
    }
    // Errors say which case.
    assert_eq!(ClothCollider::union(vec![], vec![]).err(), Some(UnionError::NoTriangles));
    assert_eq!(ClothCollider::union(vec![[0.0; 3]], vec![[0, 1, 2]]).err(), Some(UnionError::IndexOutOfRange));
}

#[test]
fn sheet_settles_on_box() {
    let col = ClothCollider::new(&Mesh::cube(1.0)).unwrap();
    let mut sim = ClothSim::new(&sheet(6, 0.4, 0.55), &[], &ClothOptions::default()).unwrap();
    assert!(sim.run_until_rest(60, &[&col]).unwrap() < 60);
    assert!(sim.rest_frame().is_some());
    assert!(sim.positions().iter().all(|p| (0.499..0.52).contains(&p[1])));
}

#[test]
fn pinned_sheet_settles_despite_substep_motion() {
    let col = ClothCollider::new(&Mesh::cube(1.0)).unwrap();
    // Hold the corners just above the contact skin. Alternating stretch
    // sweeps leave substep motion even after frame endpoints settle.
    let opts = ClothOptions {
        substeps: 16,
        stretch_iterations: 1,
        friction: 0.1,
        rest_speed: 0.0001,
        ..Default::default()
    };
    let mut sim = ClothSim::new(&sheet(6, 0.4, 0.51), &[0, 6, 42, 48], &opts).unwrap();
    assert!(sim.run_until_rest(60, &[&col]).unwrap() < 60);
    for _ in 0..5 {
        assert!(sim.rest_frame().is_some());
        assert!(sim.rms_speed < opts.rest_speed);
        let sum: f64 = sim.free.iter().map(|&i| {
            let v = sim.v[i as usize];
            dot(v, v) as f64
        }).sum();
        let speed = (sum / sim.free.len() as f64).sqrt() as f32;
        assert!(speed >= opts.rest_speed, "substep RMS {speed}");
        sim.step_frame(&[&col]).unwrap();
    }
    assert!(sim.positions().iter().all(|p| (0.499..0.52).contains(&p[1])));
}

#[test]
fn taut_tethers_only_limit_extension() {
    let o = ClothOptions { euclidean_tethers: true, ..Default::default() };
    let mut sim = ClothSim::new(&sheet(1, 1.0, 0.0), &[0], &o).unwrap();
    sim.x[1][0] += 1.0;
    sim.x[2][2] -= 0.25;
    sim.limit_attachments();
    assert_eq!(sim.x[1][0], 0.5);
    assert_eq!(sim.x[2][2], 0.25);
}

#[test]
fn high_strain_requires_stiff_material_and_excessive_deformation() {
    for stretch in [9999.0, 10000.0] {
        let o = ClothOptions { stretch, ..Default::default() };
        let mut sim = ClothSim::new(&sheet(1, 1.0, 0.0), &[], &o).unwrap();
        assert!(!sim.report(&[]).high_strain);
        sim.x[1][0] += 1.0;
        assert_eq!(sim.report(&[]).high_strain, stretch >= 1e4);
    }
}

#[test]
fn constraint_permutation_preserves_order_including_overflow() {
    // Two disjoint fans, each using all colours and then the serial range.
    let n = MAX_COLORS + 3;
    let ordered = color((0..2 * n).collect(), |&i| [(i / n) as u32; 4], 2);
    let mut expected = Vec::new();
    for i in 0..MAX_COLORS {
        expected.extend([i, n + i]);
    }
    expected.extend(MAX_COLORS..n);
    expected.extend(n + MAX_COLORS..2 * n);
    assert_eq!(ordered.items, expected);
    assert_eq!(ordered.serial_from, 2 * MAX_COLORS);
    assert_eq!(ordered.ranges.last(), Some(&(2 * MAX_COLORS, 2 * n)));
}

#[cfg(not(feature = "gpu"))]
#[test]
fn stretch_schedule_preserves_endpoint_order() {
    // A full window sharing a hub, then independent chains spanning
    // multiple windows, a block boundary and a partial final window.
    let mut items: Vec<_> = (0..BLOCK + 37)
        .map(|k| Stretch {
            i: if k < 128 { 0 } else { (k % 31) as u32 },
            j: 31 + (k % 23) as u32,
            rest: k as f32,
            ..Stretch::default()
        })
        .collect();
    let original = items.clone();
    schedule_stretch(&mut items, 54);
    for (before, after) in original.chunks(BLOCK).zip(items.chunks(BLOCK)) {
        for v in 0..54 {
            let sequence = |edges: &[Stretch]| {
                edges.iter().filter(|k| k.i == v || k.j == v).map(|k| k.rest).collect::<Vec<_>>()
            };
            assert_eq!(sequence(before), sequence(after));
        }
    }
}

/// Builds the sim with its stretch constraints left in mesh order.
#[cfg(not(feature = "gpu"))]
fn mesh_order_sim(m: &Mesh, pins: &[u32], o: &ClothOptions) -> ClothSim {
    MESH_ORDER_STRETCH.with(|f| f.set(true));
    let s = ClothSim::new(m, pins, o);
    MESH_ORDER_STRETCH.with(|f| f.set(false));
    s.unwrap()
}

#[cfg(not(feature = "gpu"))]
#[test]
fn scheduled_stretch_gives_the_same_bits_as_mesh_order() {
    let check = |m: &Mesh, pins: &[u32], frames: u32| {
        let o = ClothOptions::default();
        let mut scheduled = ClothSim::new(m, pins, &o).unwrap();
        assert!(!scheduled.small_blocks, "should take the scheduled (long block) path");
        let mesh = mesh_order_sim(m, pins, &o);
        let ends = |s: &ClothSim| s.stretch.iter().map(|k| (k.i, k.j)).collect::<Vec<_>>();
        assert_ne!(ends(&scheduled), ends(&mesh), "the schedule should reorder something");
        // The fingerprint is over mesh order, so the schedule leaves it alone.
        assert_eq!(scheduled.topo, mesh.topo);
        // Same blocks, mesh-order constraints: the unscheduled sweep.
        let mut restored = scheduled.clone();
        restored.stretch = mesh.stretch.clone();
        scheduled.run(frames, false, &[]).unwrap();
        restored.run(frames, false, &[]).unwrap();
        assert_eq!(hash(scheduled.positions()), hash(restored.positions()));
    };
    // Ordered, over `SMALL_STRETCH` constraints: the long blocks.
    let n = 64u32;
    let m = sheet(n, 1.0, 1.0);
    assert!(mesh_order_sim(&m, &[0, n], &ClothOptions::default()).stretch.len() > SMALL_STRETCH);
    check(&m, &[0, n], 6);
    // Shuffled and small: the long-block fallback.
    let n = 30u32;
    let (m, to_new) = shuffled_sheet(n, 12288);
    check(&m, &[to_new[0], to_new[n as usize]], 20);
}
