//! `strands` on arbitrary small surfaces and options must never panic: it
//! returns an error or valid strands (layout, attributes in range, finite,
//! roots on their triangles), the same twice (determinism), and children
//! whose lengths stay within the guides' range when guides are straight;
//! then every grooming op on the children keeps roots and point counts,
//! gives valid finite strands and is deterministic. Texture groom maps
//! (density, length, brush growth, flow directions) ride along on random
//! small images through the primitive's uv0.
#![no_main]

mod common;

use common::{any_primitive, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::strands::metrics::root_offset_max;
use meshforge::strands::groom::*;
use meshforge::strands::{
    generate, interpolate, Channel, Curves, DistributeOptions, GenerateOptions, InterpolateOptions, RootTexture,
    Surface,
};
use std::sync::Arc;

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
    // A random small map through uv0 (when the primitive has one).
    let tex: Option<RootTexture> = if b.bool() {
        let (w, h, ch) = (1 + b.below(6) as u32, 1 + b.below(6) as u32, 1 + b.below(4) as u32);
        let data = (0..w * h * ch).map(|_| b.f32_in(-0.5, 1.5)).collect();
        let img = meshforge::io::image::Raster { width: w, height: h, channels: ch, data };
        let channel = [Channel::R, Channel::G, Channel::B, Channel::A, Channel::Luma][b.below(5)];
        RootTexture::new(&mesh, "uv0", Arc::new(img), channel, b.bool()).ok()
    } else {
        None
    };
    let dist = DistributeOptions {
        count: if b.bool() { Some(b.below(3000) as u32) } else { None },
        density: b.f32_in(0.0, 2000.0),
        seed: b.u16() as u32,
        face_mask,
        vertex_weight,
        min_distance: if b.bool() { b.f32_in(0.0, 0.3) } else { 0.0 },
        density_texture: if b.bool() { tex.clone() } else { None },
    };
    let go = GenerateOptions {
        distribute: dist.clone(),
        length: b.f32_in(0.0, 0.5),
        length_random: b.f32_in(0.0, 1.0),
        points: b.below(20) as u32,
        width: [b.f32_in(0.0, 0.01), b.f32_in(0.0, 0.01)],
        length_map: if b.bool() { (0..mesh.vertex_slots()).map(|_| b.f32_in(-0.5, 1.5)).collect() } else { Vec::new() },
        length_texture: if b.bool() { tex.clone() } else { None },
    };
    let Ok(g) = generate(&surface, &go) else { return };
    g.validate().expect("generate output validates");
    assert!(root_offset_max(&g, &surface.positions) < 1e-4);
    assert_eq!(generate(&surface, &go).unwrap(), g, "generate is deterministic");
    if let Some(t) = &tex {
        for r in &g.roots {
            let v = t.value(r);
            assert!((0.0..=1.0).contains(&v), "map value {v} out of 0..=1");
            let d = t.flow_direction(r, &surface.positions);
            let l = d.iter().map(|x| x * x).sum::<f32>();
            assert!(l == 0.0 || (l - 1.0).abs() < 1e-3, "flow direction is unit or zero, got {d:?}");
        }
    }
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
    // Ok(set_changed) or Err: set_changed when a brush added or removed strands.
    let run = |c: &mut Curves, b: &mut common::Bytes| -> Result<bool, ()> {
        let mut set_changed = false;
        let r = match b.u8() % 9 {
            0 => trim(c, &TrimOptions { length: Some(b.f32_in(0.0, 0.5)), factor: 1.0, random: b.f32_in(0.0, 1.0), seed: 1, weight: weight.clone() }),
            1 => smooth(c, &SmoothOptions { amount: b.f32_in(0.0, 1.0), iterations: b.below(30) as u32, weight: b.f32_in(0.0, 1.0), lock_tips: b.bool(), preserve_length: b.bool(), strand_weight: weight.clone() }),
            2 => straighten(c, &StraightenOptions { amount: b.f32_in(-1.0, 1.0), shape: b.f32_in(-1.0, 1.0), preserve_length: b.bool(), mode: if b.bool() { StraightenMode::Line } else { StraightenMode::Root }, weight: weight.clone() }),
            3 => {
                let gi = c.guide_index.clone();
                clump(c, &g, &gi, &ClumpOptions { factor: b.f32_in(0.0, 1.0), shape: b.f32_in(-1.0, 1.0), tip_spread: b.f32_in(0.0, 0.1), seed: 2, preserve_length: b.bool(), weight: weight.clone() })
            }
            4 => frizz(c, &FrizzOptions { distance: b.f32_in(0.0, 0.1), shape: b.f32_in(-1.0, 1.0), cumulative: b.bool(), seed: 3, preserve_length: b.bool(), weight: weight.clone() }),
            5 => {
                let n = c.len() as u32;
                let ids: Vec<u32> = (0..n).collect();
                let (g, m) = if b.bool() { guide_map(c, b.f32_in(0.0, 0.5), 3).unwrap_or((ids.clone(), ids.clone())) } else { (ids.clone(), ids) };
                let o = CurlOptions { radius: b.f32_in(0.0, 0.05), frequency: b.f32_in(-100.0, 100.0), start: b.f32_in(0.0, 1.0), random_offset: b.f32_in(0.0, 1.0), subdivision: b.below(4) as u32, seed: 4, weight: weight.clone(), ..Default::default() };
                match curl(c, &m, &g, &o) {
                    Ok(nc) => {
                        set_changed = true; // more points per strand
                        *c = nc;
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            6 => comb(c, &CombOptions { direction: vec![[b.f32_in(-1.0, 1.0), b.f32_in(-1.0, 1.0), b.f32_in(-1.0, 1.0)]], normal: Vec::new(), amount: b.f32_in(0.0, 1.0), lift: b.f32_in(0.0, 1.0), shape: b.f32_in(-1.0, 1.0), weight: weight.clone() }),
            7 => clump_centres(c, b.f32_in(0.0, 0.5), 5).map(|_| ()),
            _ => {
                use meshforge::strands::brush::*;
                let np = 1 + b.below(4);
                let st = Stroke {
                    points: (0..np).map(|_| [b.f32_in(-1.0, 1.0), b.f32_in(-1.0, 1.0), b.f32_in(-1.0, 1.0)]).collect(),
                    radius: b.f32_in(0.0, 1.0),
                    falloff: [Falloff::Smooth, Falloff::Linear, Falloff::Constant][b.below(3)],
                    strength: b.f32_in(0.0, 1.0),
                };
                if b.below(8) == 0 {
                    // Selection paint on the surface's vertices.
                    let mut w: Vec<f32> = (0..surface.positions.len()).map(|_| b.f32_in(0.0, 1.0)).collect();
                    let r = paint_vertex_weights(&surface.positions, &st, &mut w, b.f32_in(0.0, 1.0));
                    if r.is_ok() {
                        assert!(w.iter().all(|x| (0.0..=1.0).contains(x)), "painted weights stay in 0..=1");
                    }
                    return r.map(|_| false).map_err(|_| ());
                }
                let br = match b.below(11) {
                    0 => Brush::Comb { lift: b.f32_in(0.0, 1.0) },
                    1 => Brush::GrowShrink { factor: b.f32_in(0.0, 3.0) },
                    2 => Brush::Cut { length: b.f32_in(0.0, 0.3) },
                    3 => Brush::Pinch,
                    4 => Brush::Puff,
                    5 => Brush::Smooth { iterations: b.below(10) as u32 },
                    6 => {
                        set_changed = true;
                        Brush::Delete
                    }
                    7 => {
                        set_changed = true;
                        Brush::Add { count: b.below(500) as u32, length: b.f32_in(0.0, 0.2), points: b.below(12) as u32, seed: 1 }
                    }
                    8 => {
                        set_changed = true;
                        Brush::Density { density: b.f32_in(0.0, 3000.0), seed: 2 }
                    }
                    9 => Brush::SnakeHook,
                    _ => {
                        // Moves roots (count kept).
                        set_changed = true;
                        Brush::Slide
                    }
                };
                let mask: Vec<f32> = if b.below(2) == 0 { Vec::new() } else { (0..c.len()).map(|_| b.f32_in(0.0, 1.0)).collect() };
                let faces: Option<Vec<bool>> = if b.below(2) == 0 { None } else { Some((0..surface.face_shell.len()).map(|_| b.below(2) == 0).collect()) };
                stroke_masked(c, Some(&surface), &st, &br, &StrokeMask { strands: mask, faces, vertex_weight: None, texture: tex.clone() }).map(|_| ())
            }
        };
        r.map(|_| set_changed).map_err(|_| ())
    };
    let mut b2 = Bytes::new(b.rest());
    let mut b3 = Bytes::new(b.rest());
    let mut c2 = c.clone();
    let mut c3 = c.clone();
    let ok2 = run(&mut c2, &mut b2);
    let ok3 = run(&mut c3, &mut b3);
    assert_eq!(ok2, ok3);
    assert_eq!(c2, c3, "grooming is deterministic");
    if ok2.is_ok() {
        c2.validate().expect("groomed strands validate");
    }
    // Brushes that add or delete change the strand list; the rest keep
    // every root and point count.
    if ok2 == Ok(false) {
        assert_eq!(c2.offsets, c.offsets);
        for (i, r) in roots.iter().enumerate() {
            assert_eq!(c2.strand(i)[0], *r, "root {i} moved");
        }
    }
});
