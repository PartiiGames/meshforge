//! `ops::fit` on arbitrary meshes: `shrinkwrap` (both modes, any offset and
//! smoothing) and `poke_through` must never panic, `shrinkwrap` must keep
//! the topology and leave a mesh that passes `validate()` with finite
//! positions, and `poke_through`'s counts must be consistent.
#![no_main]

use libfuzzer_sys::fuzz_target;
use meshforge::ops::fit::{
    poke_through, shrinkwrap, FitTarget, PokeOptions, ShrinkwrapOptions, WrapMode,
};
use meshforge::{Mesh, VertId};

fn mesh(it: &mut impl Iterator<Item = u8>) -> Option<Mesh> {
    let n = it.next()? as usize % 32 + 3;
    let positions: Vec<[f32; 3]> = (0..n)
        .map(|_| {
            let t = it.next().unwrap_or(0);
            let s = it.next().unwrap_or(0);
            [
                (t & 7) as f32 * 0.25,
                ((t >> 3) & 7) as f32 * 0.25,
                (s & 7) as f32 * 0.25 + (s >> 6) as f32 * 1e-4,
            ]
        })
        .collect();
    let nf = it.next()? as usize % 24 + 1;
    let faces: Vec<Vec<u32>> = (0..nf)
        .map(|_| {
            let len = 3 + it.next().unwrap_or(0) as usize % 2;
            (0..len)
                .map(|_| it.next().unwrap_or(0) as u32 % n as u32)
                .collect()
        })
        .collect();
    Mesh::from_polygons(&positions, &faces).ok()
}

fuzz_target!(|data: &[u8]| {
    let mut it = data.iter().copied();
    let Some(opts_byte) = it.next() else { return };
    let (Some(mut obj), Some(body)) = (mesh(&mut it), mesh(&mut it)) else {
        return;
    };
    let Some(target) = FitTarget::new(&body) else {
        return;
    };
    let (v0, f0) = (obj.num_vertices(), obj.num_faces());
    let verts: Vec<VertId> = obj
        .vertices()
        .filter(|v| v.raw() % 3 != 2 || opts_byte & 1 == 0)
        .collect();
    let opts = ShrinkwrapOptions {
        offset: (opts_byte >> 4) as f32 * 0.05 - 0.4,
        mode: if opts_byte & 2 == 0 {
            WrapMode::Nearest
        } else {
            WrapMode::Project
        },
        smooth: ((opts_byte >> 2) & 3) as u32,
    };
    let r = shrinkwrap(&mut obj, &target, &verts, &opts);
    assert_eq!((obj.num_vertices(), obj.num_faces()), (v0, f0));
    assert!(r.moved + r.missed <= verts.len());
    assert!(r.max_displacement.is_finite());
    for v in obj.vertices() {
        assert!(
            obj.position(v).iter().all(|x| x.is_finite()),
            "{:?}",
            obj.position(v)
        );
    }
    if let Err(e) = obj.validate() {
        panic!("invalid mesh after shrinkwrap: {e:?}");
    }
    let p = poke_through(
        &obj,
        &target,
        &PokeOptions {
            clearance: (opts_byte & 0x30) as f32 * 0.002,
            max_samples: 3,
            ..Default::default()
        },
    );
    assert_eq!(p.vertices, obj.num_vertices());
    assert!(p.inside <= p.vertices && p.samples.len() <= p.inside.min(3));
    assert!(p.crossing_points.len() <= p.crossings.min(3));
    assert_eq!(p.clean(), p.inside == 0 && p.crossings == 0);
});
