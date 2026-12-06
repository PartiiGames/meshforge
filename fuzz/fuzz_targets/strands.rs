//! `strands` on arbitrary small surfaces and options must never panic: it
//! returns an error or valid strands (layout, attributes in range, finite,
//! roots on their triangles), the same twice (determinism), and children
//! whose lengths stay within the guides' range when guides are straight.
#![no_main]

mod common;

use common::{any_primitive, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::strands::metrics::root_offset_max;
use meshforge::strands::{
    generate, interpolate, DistributeOptions, GenerateOptions, InterpolateOptions, Surface,
};

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let mesh = any_primitive(&mut b);
    let surface = Surface::new(&mesh);
    let mut face_mask = None;
    if b.bool() {
        face_mask = Some((0..mesh.face_slots()).map(|_| b.bool()).collect::<Vec<_>>());
    }
    let mut vertex_weight = None;
    if b.bool() {
        vertex_weight = Some((0..mesh.vertex_slots()).map(|_| b.f32_in(-0.5, 1.5)).collect::<Vec<_>>());
    }
    let dist = DistributeOptions {
        count: if b.bool() { Some(b.below(3000) as u32) } else { None },
        density: b.f32_in(0.0, 2000.0),
        seed: b.u16() as u32,
        face_mask,
        vertex_weight,
        min_distance: if b.bool() { b.f32_in(0.0, 0.3) } else { 0.0 },
    };
    let go = GenerateOptions {
        distribute: dist.clone(),
        length: b.f32_in(0.0, 0.5),
        length_random: b.f32_in(0.0, 1.0),
        points: b.below(20) as u32,
        width: [b.f32_in(0.0, 0.01), b.f32_in(0.0, 0.01)],
    };
    let Ok(g) = generate(&surface, &go) else { return };
    g.validate().expect("generate output validates");
    assert!(root_offset_max(&g, &surface.positions) < 1e-4);
    assert_eq!(generate(&surface, &go).unwrap(), g, "generate is deterministic");
    let io = InterpolateOptions {
        distribute: DistributeOptions {
            count: Some(b.below(3000) as u32),
            seed: b.u16() as u32,
            ..dist
        },
        guides: b.below(40) as u32,
        points: if b.bool() { Some(b.below(20) as u32) } else { None },
        follow_normal: b.bool(),
        part_by_islands: b.bool(),
    };
    let Ok(c) = interpolate(&g, &surface, &io) else { return };
    c.validate().expect("interpolate output validates");
    assert_eq!(interpolate(&g, &surface, &io).unwrap(), c, "interpolate is deterministic");
    if g.is_empty() || c.is_empty() {
        return;
    }
    // Straight guides: children's lengths are a convex blend of guide
    // shapes, so never longer than the longest guide.
    let gmax = (0..g.len()).map(|i| g.strand_length(i)).fold(0.0f32, f32::max);
    for i in 0..c.len() {
        assert!(c.strand_length(i) <= gmax * 1.001 + 1e-6, "child {i} longer than every guide");
    }
});
