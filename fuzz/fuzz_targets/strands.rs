//! `strands` on arbitrary small surfaces and options must never panic: it
//! returns an error or valid strands (layout, attributes in range, finite,
//! roots on their triangles), the same twice (determinism), and children
//! whose lengths stay within the guides' range when guides are straight;
//! then every grooming op on the children keeps roots and point counts,
//! gives valid finite strands and is deterministic.
#![no_main]

mod common;

use common::{any_primitive, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::strands::metrics::root_offset_max;
use meshforge::strands::groom::*;
use meshforge::strands::{
    generate, interpolate, Curves, DistributeOptions, GenerateOptions, InterpolateOptions, Surface,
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
    // Grooming on the children, op picked by the input.
    let roots: Vec<_> = (0..c.len()).map(|i| c.strand(i)[0]).collect();
    let weight: Vec<f32> = if b.bool() { (0..c.len()).map(|_| b.f32_in(0.0, 1.0)).collect() } else { Vec::new() };
    let run = |c: &mut Curves, b: &mut common::Bytes| -> bool {
        let r = match b.u8() % 8 {
            0 => trim(c, &TrimOptions { length: Some(b.f32_in(0.0, 0.5)), factor: 1.0, random: b.f32_in(0.0, 1.0), seed: 1, weight: weight.clone() }),
            1 => smooth(c, &SmoothOptions { amount: b.f32_in(0.0, 1.0), iterations: b.below(30) as u32, weight: b.f32_in(0.0, 1.0), lock_tips: b.bool(), preserve_length: b.bool(), strand_weight: weight.clone() }),
            2 => straighten(c, &StraightenOptions { amount: b.f32_in(0.0, 1.0), shape: b.f32_in(-5.0, 5.0), preserve_length: b.bool(), weight: weight.clone() }),
            3 => {
                let gi = c.guide_index.clone();
                clump(c, &g, &gi, &ClumpOptions { factor: b.f32_in(0.0, 1.0), shape: b.f32_in(-5.0, 5.0), tip_spread: b.f32_in(0.0, 0.1), seed: 2, preserve_length: b.bool(), weight: weight.clone() })
            }
            4 => frizz(c, &FrizzOptions { distance: b.f32_in(0.0, 0.1), shape: b.f32_in(-5.0, 5.0), cumulative: b.bool(), seed: 3, preserve_length: b.bool(), weight: weight.clone() }),
            5 => curl(c, &CurlOptions { radius: b.f32_in(0.0, 0.05), frequency: b.f32_in(-100.0, 100.0), start: b.f32_in(0.0, 1.0), random_phase: b.f32_in(0.0, 1.0), seed: 4, preserve_length: b.bool(), weight: weight.clone() }),
            6 => comb(c, &CombOptions { direction: vec![[b.f32_in(-1.0, 1.0), b.f32_in(-1.0, 1.0), b.f32_in(-1.0, 1.0)]], normal: Vec::new(), amount: b.f32_in(0.0, 1.0), lift: b.f32_in(0.0, 1.0), shape: b.f32_in(-5.0, 5.0), weight: weight.clone() }),
            _ => clump_centres(c, b.f32_in(0.0, 0.5), 5).map(|_| ()),
        };
        r.is_ok()
    };
    let mut b2 = Bytes::new(b.rest());
    let mut b3 = Bytes::new(b.rest());
    let mut c2 = c.clone();
    let mut c3 = c.clone();
    let ok2 = run(&mut c2, &mut b2);
    let ok3 = run(&mut c3, &mut b3);
    assert_eq!(ok2, ok3);
    assert_eq!(c2, c3, "grooming is deterministic");
    if ok2 {
        c2.validate().expect("groomed strands validate");
        assert_eq!(c2.offsets, c.offsets);
        for (i, r) in roots.iter().enumerate() {
            assert_eq!(c2.strand(i)[0], *r, "root {i} moved");
        }
    }
});
