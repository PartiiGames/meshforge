//! set_positions, strain on a given shape, state save and restore.

use super::tests_moving::tube;
use super::*;
use crate::Mesh;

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

/// A tube skirt (top ring pinned and bound) on a capped cylinder that turns
/// and moves, self-collision on.
fn skirt(opts: &ClothOptions) -> (ClothSim, Vec<ClothCollider>, Vec<Point3>, Mesh) {
    let body = Mesh::cylinder(0.15, 0.8, 32, true);
    let col = vec![ClothCollider::new_moving(&body).unwrap()];
    let base = col[0].positions().unwrap().to_vec();
    let m = tube(0.16, 0.3, 0.4, 32, 16);
    let pins: Vec<u32> = (0..32).collect();
    let mut sim = ClothSim::new(&m, &pins, opts).unwrap();
    sim.bind_pins(&col[0], 0, &pins).unwrap();
    (sim, col, base, m)
}

fn pose(base: &[Point3], f: u32) -> Vec<Point3> {
    let a = 0.4 * libm::sinf(f as f32 * 0.3);
    let (s, c) = (libm::sinf(a), libm::cosf(a));
    base.iter()
        .map(|p| [c * p[0] + s * p[2] + 0.05 * a, p[1], -s * p[0] + c * p[2]])
        .collect()
}

fn opts() -> ClothOptions {
    ClothOptions {
        self_collision: true,
        substeps: 12,
        ..ClothOptions::default()
    }
}

#[test]
fn restore_then_step_is_bit_identical() {
    for o in [
        opts(),
        // The stiff solver's history too (iterations, Chebyshev).
        ClothOptions {
            solver_iterations: 3,
            chebyshev_rho: 0.9,
            ..opts()
        },
    ] {
        let (mut sim, mut col, base, _) = skirt(&o);
        for f in 1..=6 {
            sim.step_frame_moving(&mut col, &[Some(&pose(&base, f))]).unwrap();
        }
        let saved = sim.state();
        let saved_col = col.clone();
        assert_eq!(saved.frame, 6);
        let run = |sim: &mut ClothSim, col: &mut Vec<ClothCollider>| -> Vec<u64> {
            (7..=14)
                .map(|f| {
                    sim.step_frame_moving(col, &[Some(&pose(&base, f))]).unwrap();
                    let r = sim.report(&[]);
                    hash(sim.positions())
                        ^ hash(sim.velocities()).rotate_left(1)
                        ^ (((r.rms_speed.to_bits() as u64) << 32) | r.max_speed.to_bits() as u64).rotate_left(2)
                })
                .collect()
        };
        let straight = run(&mut sim, &mut col);
        let report = sim.report(&[&col[0]]);
        sim.restore(&saved).unwrap();
        assert_eq!(sim.frame(), 6);
        assert_eq!(hash(sim.positions()), hash(&saved.positions));
        let mut col = saved_col;
        let again = run(&mut sim, &mut col);
        assert_eq!(straight, again, "restored run differs");
        assert_eq!(report, sim.report(&[&col[0]]));
    }
}

#[test]
fn set_positions_then_report_matches_the_stepped_sim() {
    let (mut a, mut col, base, mesh) = skirt(&opts());
    for f in 1..=8 {
        a.step_frame_moving(&mut col, &[Some(&pose(&base, f))]).unwrap();
    }
    let ra = a.report(&[&col[0]]);
    assert!(ra.max_strain > 0.0);
    // A fresh sim of the same cloth put in the same shape.
    let (mut b, _, _, _) = skirt(&opts());
    b.set_positions(a.positions(), Some(a.velocities())).unwrap();
    let rb = b.report(&[&col[0]]);
    // (The stepped sim's `rms_speed` is its last frame's movement; a set
    // shape has no frame behind it, so it reports its velocities' RMS.)
    assert_eq!(
        (rb.max_strain, rb.p95_strain, rb.penetrations, rb.max_penetration, rb.max_speed),
        (ra.max_strain, ra.p95_strain, ra.penetrations, ra.max_penetration, ra.max_speed)
    );
    let v = a.velocities();
    let rms = (a.free.iter().map(|&i| crate::math::dot(v[i as usize], v[i as usize]) as f64).sum::<f64>()
        / a.free.len() as f64)
        .sqrt() as f32;
    assert!((rb.rms_speed - rms).abs() <= 1e-3 * rms.max(1e-3), "{} vs {rms}", rb.rms_speed);
    // Without simulating: the same numbers from the rest mesh and the shape.
    let s = strain_report(&mesh, a.positions(), 5).unwrap();
    assert_eq!((s.max_strain, s.p95_strain), (ra.max_strain, ra.p95_strain));
    let rw = a.report_worst(&[], 5);
    assert_eq!(s.worst_edges, rw.worst_edges);
    assert_eq!((s.max_stretch, s.max_compression), (rw.max_stretch, rw.max_compression));
    assert_eq!(s.worst_edges.len(), 5);
    assert_eq!(s.worst_edges[0].strain.abs(), s.max_strain);
    // At rest: zero strain, and the velocities zeroed.
    b.set_positions(mesh.positions(), None).unwrap();
    assert_eq!(b.report_worst(&[], 0).max_strain, 0.0);
    assert!(b.velocities().iter().all(|v| *v == [0.0; 3]));
    // The set sim steps on.
    b.step_frame_moving(&mut col, &[Some(&pose(&base, 9))]).unwrap();
    assert!(b.positions().iter().flatten().all(|c| c.is_finite()));
}

#[test]
fn bad_shapes_and_states_are_refused() {
    let (mut a, _, _, mesh) = skirt(&opts());
    let n = a.positions().len();
    let before = hash(a.positions());
    assert!(a.set_positions(&vec![[0.0; 3]; n - 1], None).is_err());
    let mut bad = a.positions().to_vec();
    bad[3][1] = f32::NAN;
    assert!(a.set_positions(&bad, None).is_err());
    assert!(a.set_positions(a.positions().to_vec().as_slice(), Some(&[[0.0; 3]; 2])).is_err());
    assert!(strain_report(&mesh, &bad, 1).is_err());
    assert_eq!(hash(a.positions()), before, "a refused call changed nothing");
    // A state from another sim (different options) is refused.
    let other = ClothSim::new(&mesh, &[], &ClothOptions::default()).unwrap();
    assert!(a.restore(&other.state()).is_err());
    // Same counts and options, other cloth: a wider tube (other rest
    // lengths) and the same tube with other pins.
    let wide = ClothSim::new(&tube(0.2, 0.3, 0.4, 32, 16), &(0..32).collect::<Vec<u32>>(), &opts()).unwrap();
    assert_eq!(wide.positions().len(), n);
    assert!(a.restore(&wide.state()).is_err());
    let repinned = ClothSim::new(&mesh, &(1..33).collect::<Vec<u32>>(), &opts()).unwrap();
    assert!(a.restore(&repinned.state()).is_err());
    // A fresh build of the same cloth is the same cloth.
    let twin = ClothSim::new(&mesh, &(0..32).collect::<Vec<u32>>(), &opts()).unwrap();
    assert!(a.restore(&twin.state()).is_ok());
    let mut s = a.state();
    s.positions.pop();
    assert!(a.restore(&s).is_err());
}

/// With a target pull (`ClothOptions::target`): save and restore step on
/// bit for bit, and a state from a sim with another target is refused.
#[test]
fn restore_with_a_target_is_bit_identical_and_checks_the_target() {
    let ring = |r: f32| {
        let m = Mesh::cylinder(r, 0.8, 32, true);
        let tris: Vec<[u32; 3]> = m
            .faces()
            .flat_map(|f| {
                let v: Vec<u32> = m.face_vertices(f).map(|v| v.raw()).collect();
                (1..v.len() - 1).map(move |k| [v[0], v[k], v[k + 1]]).collect::<Vec<_>>()
            })
            .collect();
        ClothTarget::new(m.positions().to_vec(), tris, 30.0, 0.1)
    };
    let with = |t: ClothTarget| ClothOptions {
        target: Some(t),
        ..opts()
    };
    let (mut sim, mut col, base, mesh) = skirt(&with(ring(0.17)));
    for f in 1..=4 {
        sim.step_frame_moving(&mut col, &[Some(&pose(&base, f))]).unwrap();
    }
    let saved = sim.state();
    let saved_col = col.clone();
    let run = |sim: &mut ClothSim, col: &mut Vec<ClothCollider>| -> Vec<u64> {
        (5..=9)
            .map(|f| {
                sim.step_frame_moving(col, &[Some(&pose(&base, f))]).unwrap();
                hash(sim.positions()) ^ hash(sim.velocities()).rotate_left(1)
            })
            .collect()
    };
    let straight = run(&mut sim, &mut col);
    assert!(sim.report(&[&col[0]]).target_distance.is_some());
    sim.restore(&saved).unwrap();
    let mut col = saved_col;
    assert_eq!(straight, run(&mut sim, &mut col), "restored run differs");
    // Same cloth and options but another target (or none): refused.
    let pins: Vec<u32> = (0..32).collect();
    let other = ClothSim::new(&mesh, &pins, &with(ring(0.18))).unwrap();
    assert!(sim.restore(&other.state()).is_err());
    let none = ClothSim::new(&mesh, &pins, &opts()).unwrap();
    assert!(sim.restore(&none.state()).is_err());
    let twin = ClothSim::new(&mesh, &pins, &with(ring(0.17))).unwrap();
    assert!(sim.restore(&twin.state()).is_ok());
}
