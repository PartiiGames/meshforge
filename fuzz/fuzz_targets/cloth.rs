//! `ops::cloth` on arbitrary meshes and options (self-collision on and
//! off): building and stepping a
//! `ClothSim` must never panic; it either refuses (bad options, no faces)
//! or runs, and then pins stay exactly in place, positions stay finite (or
//! the run reports `Unstable`), the frame count is right and two runs give
//! the same bits.
#![no_main]

use libfuzzer_sys::fuzz_target;
use meshforge::ops::cloth::{ClothCollider, ClothError, ClothOptions, ClothSim};
use meshforge::Mesh;

fn mesh(it: &mut impl Iterator<Item = u8>) -> Option<Mesh> {
    let n = it.next()? as usize % 32 + 3;
    let positions: Vec<[f32; 3]> = (0..n)
        .map(|_| {
            let t = it.next().unwrap_or(0);
            let s = it.next().unwrap_or(0);
            [
                (t & 7) as f32 * 0.1,
                ((t >> 3) & 7) as f32 * 0.1,
                (s & 7) as f32 * 0.1 + (s >> 6) as f32 * 1e-4,
            ]
        })
        .collect();
    let nf = it.next()? as usize % 24 + 1;
    let faces: Vec<Vec<u32>> = (0..nf)
        .map(|_| {
            let len = 3 + it.next().unwrap_or(0) as usize % 3;
            (0..len)
                .map(|_| it.next().unwrap_or(0) as u32 % n as u32)
                .collect()
        })
        .collect();
    Mesh::from_polygons(&positions, &faces).ok()
}

fuzz_target!(|data: &[u8]| {
    let mut it = data.iter().copied();
    let (Some(a), Some(b), Some(c)) = (it.next(), it.next(), it.next()) else {
        return;
    };
    let Some(cloth) = mesh(&mut it) else { return };
    let collider = mesh(&mut it).and_then(|m| ClothCollider::new(&m));
    let opts = {
        let mut o = ClothOptions::default();
        o.substeps = (a % 8) as u32;
        o.stretch = [0.0, 10.0, 5000.0, 1e9][(a >> 3) as usize & 3];
        o.bend = [0.0, 1e-6, 1e-3, 10.0][(a >> 5) as usize & 3];
        o.density = [0.01, 0.15, 5.0, -1.0][(b & 3) as usize];
        o.damping = (b >> 2 & 7) as f32;
        o.thickness = [0.0, 0.005, 0.05, 1.0][(b >> 5) as usize & 3];
        o.friction = (c & 3) as f32 * 0.5;
        o.attachments = c & 4 == 0;
        o.self_collision = c & 8 == 0;
        o
    };
    let pins: Vec<u32> = cloth
        .vertices()
        .map(|v| v.raw())
        .filter(|v| (v + c as u32) % 5 == 0)
        .collect();
    let frames = (c >> 4) as u32 % 6 + 1;
    let cols: Vec<&ClothCollider> = collider.iter().collect();
    let run = || -> Result<Vec<[f32; 3]>, ClothError> {
        let mut sim = ClothSim::new(&cloth, &pins, &opts)?;
        let ran = sim.run(frames, false, &cols)?;
        assert_eq!(ran, frames);
        let r = sim.report(&cols);
        assert_eq!(r.pins_moved, 0);
        assert!(sim.positions().iter().flatten().all(|x| x.is_finite()));
        Ok(sim.positions().to_vec())
    };
    match (run(), run()) {
        (Ok(x), Ok(y)) => assert!(x
            .iter()
            .zip(&y)
            .all(|(p, q)| p.map(f32::to_bits) == q.map(f32::to_bits))),
        (Err(e), Err(f)) => assert_eq!(e, f),
        (x, y) => panic!("two runs differ: {x:?} vs {y:?}"),
    }
});
