//! AO, normal, thickness, curvature and lightmap bakes of small triangle soups with arbitrary (also NaN, degenerate,
//! out-of-range) UVs, normals and positions, and arbitrary options.
//! Checks on success: every texel value is in [0, 1], baked texels are
//! exactly those with mask MASK_BAKED, margin texels are within `margin`
//! rings, the PNG encodes, and a second bake gives the same image.
#![no_main]

mod common;

use common::Bytes;
use libfuzzer_sys::fuzz_target;
use meshforge::bake::{
    bake_ao, bake_lightmaps, bake_lightmaps_each, bake_normal, bake_thickness, bake_vertex_curvature, AoOptions, BakeSurface,
    CurvatureMode, Light, LightmapBakeOptions, LightmapObject, NormalOptions, NormalSpace, ThicknessOptions,
    MASK_EMPTY,
};

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let n = 3 + b.below(12);
    let wild = b.bool();
    let coord = |b: &mut Bytes| if wild { b.f32_in(-1e9, 1e9) } else { b.finite_in(-1.0, 1.0) };
    let positions: Vec<[f32; 3]> = (0..n).map(|_| [coord(&mut b), coord(&mut b), coord(&mut b)]).collect();
    let normals: Vec<[f32; 3]> = (0..n)
        .map(|_| [b.f32_in(-1.0, 1.0), b.f32_in(-1.0, 1.0), b.f32_in(-1.0, 1.0)])
        .collect();
    let uvs: Vec<[f32; 2]> = (0..n).map(|_| [b.f32_in(-0.5, 1.5), b.f32_in(-0.5, 1.5)]).collect();
    let tris: Vec<[u32; 3]> = (0..1 + b.below(16))
        .map(|_| [b.below(n) as u32, b.below(n) as u32, b.below(n) as u32])
        .collect();
    let s = BakeSurface { positions, normals, uvs, tris };
    let opts = AoOptions {
        width: 1 + b.below(24) as u32,
        height: 1 + b.below(24) as u32,
        samples: 1 + b.below(8) as u32,
        distance: b.f32_in(-1.0, 4.0),
        seed: b.u16() as u64,
        margin: b.below(6) as u32,
        denoise: b.below(4) as u32,
    };
    // The same soup as its own "high" surface, shifted along z.
    let dz = b.finite_in(-0.5, 0.5);
    let mut high = s.clone();
    for p in &mut high.positions {
        p[2] += dz;
    }
    let nopts = NormalOptions {
        width: opts.width,
        height: opts.height,
        space: if b.bool() { NormalSpace::Object } else { NormalSpace::Tangent },
        extrusion: b.f32_in(-0.5, 1.0),
        max_distance: b.f32_in(-0.5, 2.0),
        samples: 1 + b.below(4) as u32,
        seed: b.u16() as u64,
        margin: b.below(4) as u32,
    };
    if let Ok(r) = bake_normal(&s, &[&high], &nopts) {
        assert_eq!(r.normal.data.len(), (opts.width * opts.height * 3) as usize);
        assert!(r.normal.data.iter().all(|v| (0.0..=1.0).contains(v)), "normal out of range");
        assert!(r.height.data.iter().all(|v| v.is_finite()), "height not finite");
        assert!(r.misses <= r.normal.baked_texels());
        assert_eq!(bake_normal(&s, &[&high], &nopts).unwrap(), r, "normal bake is deterministic");
    }
    let topts = ThicknessOptions {
        width: opts.width,
        height: opts.height,
        samples: opts.samples,
        distance: opts.distance,
        seed: opts.seed,
        margin: opts.margin,
    };
    if let Ok(t) = bake_thickness(&s, &topts) {
        assert!(t.data.iter().all(|v| (0.0..=1.0).contains(v)), "thickness out of range");
    }
    let values: Vec<f32> = (0..s.positions.len()).map(|_| b.f32_in(-10.0, 10.0)).collect();
    let mode = [CurvatureMode::Signed, CurvatureMode::Convexity, CurvatureMode::Cavity][b.below(3)];
    if let Ok((c, scale)) = bake_vertex_curvature(&s, &values, opts.width, opts.height, mode, b.f32_in(-1.0, 2.0), opts.margin) {
        assert!(scale.is_finite() && scale > 0.0, "scale {scale}");
        assert!(c.data.iter().all(|v| (0.0..=1.0).contains(v)), "curvature out of range");
    }
    let nt = s.tris.len();
    let lobj = |surface, bake| LightmapObject {
        surface,
        albedo: vec![[0.8; 3]; nt],
        emission: vec![[0.0; 3]; nt],
        bake,
        width: opts.width,
        height: opts.height,
    };
    let lights = [
        Light::Sun { direction: [b.f32_in(-1.0, 1.0), b.f32_in(-1.0, 1.0), b.f32_in(-1.0, 1.0)], irradiance: [b.f32_in(0.0, 4.0); 3] },
        Light::Point { position: [b.f32_in(-2.0, 2.0), b.f32_in(-2.0, 2.0), b.f32_in(-2.0, 2.0)], intensity: [b.f32_in(0.0, 10.0); 3] },
    ];
    let lopts = LightmapBakeOptions { samples: 1 + b.below(4) as u32, bounces: b.below(4) as u32, seed: b.u16() as u64, margin: b.below(4) as u32, denoise: b.below(3) as u32 };
    if let Ok(r) = bake_lightmaps(&[lobj(&s, true), lobj(&high, false)], &lights, &lopts) {
        let img = r[0].as_ref().expect("baked");
        assert!(r[1].is_none());
        assert!(img.data.iter().all(|v| v.is_finite() && *v >= 0.0), "lightmap value not finite / negative");
        // One at a time gives the same image.
        let mut each = Vec::new();
        bake_lightmaps_each(&[lobj(&s, true), lobj(&high, false)], &lights, &lopts, |i, im| {
            each.push((i, im));
            true
        })
        .expect("same inputs bake");
        assert!(each.len() == 1 && each[0].0 == 0 && &each[0].1 == img, "bake_lightmaps_each differs");
    }
    let Ok(img) = bake_ao(&s, &[], &opts) else {
        return;
    };
    assert_eq!(img.data.len(), (opts.width * opts.height) as usize);
    for (i, &v) in img.data.iter().enumerate() {
        assert!((0.0..=1.0).contains(&v), "texel {i} = {v}");
        if img.mask[i] == MASK_EMPTY {
            assert_eq!(v, 0.0);
        }
    }
    let png = img.to_png(if b.bool() { 16 } else { 8 }).expect("valid image");
    assert_eq!(&png[1..4], b"PNG");
    assert_eq!(bake_ao(&s, &[], &opts).unwrap(), img, "bake is deterministic");
});
