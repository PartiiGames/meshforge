//! `hair_cards` on arbitrary small strand sets and options must never
//! panic: it returns an error or cards with finite positions, normals,
//! tangents and UVs, every strand on one card per level, coarse levels
//! that merge whole fine cards, the same twice (determinism); the bake of
//! the finest level (union or coverage alpha, from one byte) and its
//! silhouette run too, and a coverage alpha map is never above the union
//! one (one 8-bit step of rounding).
#![no_main]

mod common;

use common::Bytes;
use libfuzzer_sys::fuzz_target;
use meshforge::hair_cards::{bake, cards_from_strands, silhouette, CardOptions, StrandsRef};

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let n = b.below(60);
    let scale = [1e-4f32, 0.1, 10.0, 1e6][b.below(4)];
    let mut offsets = vec![0u32];
    let mut pos = Vec::new();
    for _ in 0..n {
        let np = b.below(10);
        let mut p = [
            b.f32_in(-1.0, 1.0),
            b.f32_in(-1.0, 1.0),
            b.f32_in(-1.0, 1.0),
        ];
        for _ in 0..np {
            pos.push(p.map(|c| c * scale));
            if b.bool() {
                p = [
                    p[0] + b.f32_in(-0.3, 0.3),
                    p[1] + b.f32_in(-0.3, 0.3),
                    p[2] + b.f32_in(-0.3, 0.3),
                ];
            }
        }
        offsets.push(pos.len() as u32);
    }
    let radius: Vec<[f32; 2]> = if b.bool() {
        (0..n)
            .map(|_| [b.f32_in(-0.01, 0.05) * scale, b.f32_in(-0.01, 0.05) * scale])
            .collect()
    } else {
        Vec::new()
    };
    let normals: Vec<[f32; 3]> = if b.bool() {
        (0..n)
            .map(|_| {
                [
                    b.f32_in(-1.0, 1.0),
                    b.f32_in(-1.0, 1.0),
                    b.f32_in(-1.0, 1.0),
                ]
            })
            .collect()
    } else {
        Vec::new()
    };
    let levels = b.below(4);
    let mut cards = Vec::new();
    let mut c = 1 + b.below(80) as u32;
    for _ in 0..levels {
        cards.push(c);
        c = (c / (1 + b.below(4) as u32)).max(1);
    }
    let o = CardOptions {
        cards,
        max_segments: (0..1 + b.below(3))
            .map(|_| 1 + b.below(70) as u32)
            .collect(),
        bend_tolerance: vec![b.f32_in(0.0, 0.2)],
        atlas_grid: [1 + b.below(8) as u32, 1 + b.below(8) as u32],
        min_width: b.f32_in(0.0, 0.05) * scale,
        max_width: if b.bool() {
            b.f32_in(0.0, 0.1) * scale
        } else {
            0.0
        },
        length_percentile: b.f32_in(0.0, 1.0),
        ..Default::default()
    };
    let s = StrandsRef {
        offsets: &offsets,
        positions: &pos,
        radius: &radius,
        root_normals: &normals,
    };
    let Ok(h) = cards_from_strands(s, &o) else {
        return;
    };
    for lod in &h.lods {
        assert!(lod
            .positions
            .iter()
            .chain(&lod.normals)
            .flatten()
            .all(|c| c.is_finite()));
        assert!(lod.tangents.iter().flatten().all(|c| c.is_finite()));
        assert!(lod.uvs.iter().flatten().all(|c| c.is_finite()));
        assert!(lod
            .triangles
            .iter()
            .flatten()
            .all(|&i| (i as usize) < lod.positions.len()));
        assert_eq!(lod.strand_card.len(), n);
    }
    for w in h.lods.windows(2) {
        let mut map = vec![u32::MAX; w[0].cards.len()];
        for (sidx, &k) in w[0].strand_card.iter().enumerate() {
            if k == u32::MAX {
                assert_eq!(w[1].strand_card[sidx], u32::MAX);
                continue;
            }
            let k2 = w[1].strand_card[sidx];
            if map[k as usize] == u32::MAX {
                map[k as usize] = k2;
            }
            assert_eq!(map[k as usize], k2, "a fine card split across coarse cards");
        }
    }
    assert_eq!(
        cards_from_strands(s, &o).unwrap().lods,
        h.lods,
        "deterministic"
    );
    let coverage = b.bool();
    if let Some(l0) = h.lods.first() {
        let bake_with = |alpha| {
            bake::bake(
                s,
                &[],
                &h,
                o.atlas_grid,
                &bake::BakeOptions {
                    size: [64, 32],
                    alpha,
                    ..Default::default()
                },
            )
        };
        let t = bake_with(if coverage { bake::CardAlpha::Coverage } else { bake::CardAlpha::Union });
        let _ = silhouette::compare_textured(&s, l0, &t, 0.5, 32);
        if coverage {
            let u = bake_with(bake::CardAlpha::Union);
            assert!(
                t.alpha.iter().zip(&u.alpha).all(|(c, u)| *c <= u.saturating_add(1)),
                "coverage alpha above union"
            );
        }
    }
});
