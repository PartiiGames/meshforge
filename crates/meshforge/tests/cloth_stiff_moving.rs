//! Stiff cloth (shape matching, solver iterations) through a moving frame:
//! `ClothSim::step_frame_moving` gives pinned bits, the same with and
//! without the `gpu` feature (whose build shares the frame's halves with
//! the GPU backend) and with or without rayon. Public API only, so the
//! same file runs at any commit that has these options.

use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim};
use meshforge::{Mesh, Point3};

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

/// A 12x12 cloth pinned at two corners, one pin bound to a ball that
/// moves under it for `frames` frames.
fn run(opts: &ClothOptions, frames: u32) -> u64 {
    let ball = Mesh::uv_sphere(0.12, 24, 12);
    let rest: Vec<Point3> = ball.positions().to_vec();
    let pose = |f: u32| -> Vec<Point3> {
        rest.iter().map(|p| [p[0] + 0.02 * f as f32, p[1] - 0.15, p[2] + 0.01 * f as f32]).collect()
    };
    let mut cols = vec![ClothCollider::from_triangles_moving(pose(0), ball.to_triangles()).unwrap()];
    let mut cloth = Mesh::grid(12, 12, 0.5, 0.5);
    for p in cloth.positions_mut() {
        *p = [p[0], 0.0, p[1]];
    }
    let mut o = opts.clone();
    if !o.shape_stiffness.is_empty() {
        o.shape_stiffness = vec![o.shape_stiffness[0]; cloth.vertex_slots()];
    }
    let mut sim = ClothSim::new(&cloth, &[0, 12], &o).unwrap();
    assert_eq!(sim.bind_pins(&cols[0], 0, &[12]).unwrap(), 1);
    for f in 1..=frames {
        let p = pose(f);
        sim.step_frame_moving(&mut cols, &[Some(&p)]).unwrap();
    }
    hash(sim.positions())
}

#[test]
fn stiff_cloth_through_moving_frames_gives_pinned_bits() {
    let mut plain = ClothOptions::default();
    plain.substeps = 8;
    let mut shape = plain.clone();
    shape.shape_stiffness = vec![1e5];
    let mut iters = plain.clone();
    iters.solver_iterations = 3;
    let mut both = shape.clone();
    both.solver_iterations = 2;
    let got = [run(&plain, 6), run(&shape, 6), run(&iters, 6), run(&both, 6)];
    eprintln!("hashes: {got:#018x?}");
    // The options change the result (the stiff path runs) ...
    assert_ne!(got[0], got[1]);
    assert_ne!(got[0], got[2]);
    assert_ne!(got[1], got[3]);
    // ... and give these bits (stiff-fast 41eb847 before gpu-cloth merged;
    // the two with shape matching from stiff-res, which changed its pin
    // weight, default radius and pass order and added a bounded stretch
    // sweep and a contact pass after the contact pass, with friction from
    // the pushes the sweep leaves: was 0x2c96cfdc1faac757 and
    // 0xc3821a3ef0bdd406).
    let want: [u64; 4] = [0x7e04bb2317014e26, 0x189024521dbca64d, 0x4e503e988b95c9f7, 0x091d68ca95b31caa];
    assert_eq!(got, want, "{got:#018x?}");
}
