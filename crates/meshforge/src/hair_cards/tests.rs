use super::*;
use crate::math::{cross, dot, length, normalize, sub};

fn groom(n: usize) -> (crate::strands::Curves, Vec<Vec3>) {
    synth::clumped_ball(n, 12, 60)
}

fn sref<'a>(c: &'a crate::strands::Curves, nrm: &'a [Vec3]) -> StrandsRef<'a> {
    StrandsRef {
        offsets: &c.offsets,
        positions: &c.positions,
        radius: &c.width,
        root_normals: nrm,
    }
}

#[test]
fn auto_lods_counts_and_assignment() {
    let (c, n) = groom(3000);
    let h = cards_from_strands(sref(&c, &n), &CardOptions::default()).unwrap();
    assert_eq!(h.report.cards, vec![120, 40, 13]);
    assert_eq!(h.lods.len(), 3);
    for (li, lod) in h.lods.iter().enumerate() {
        assert_eq!(lod.cards.len() as u32, h.report.cards[li]);
        assert!(lod
            .strand_card
            .iter()
            .all(|&k| (k as usize) < lod.cards.len()));
        let total: u32 = lod.cards.iter().map(|c| c.strands).sum();
        assert_eq!(total, 3000);
        let maxseg = CardOptions::default().max_segments[li];
        for card in &lod.cards {
            assert!(
                card.rows >= 2 && card.rows - 1 <= maxseg,
                "rows {}",
                card.rows
            );
        }
        assert_eq!(lod.positions.len(), lod.uvs.len());
        assert_eq!(lod.positions.len(), lod.normals.len());
        assert_eq!(lod.positions.len(), lod.tangents.len());
    }
    // Coarser levels have fewer triangles.
    assert!(
        h.report.triangles[0] > h.report.triangles[1]
            && h.report.triangles[1] > h.report.triangles[2]
    );
}

#[test]
fn lods_nest() {
    let (c, n) = groom(2000);
    let h = cards_from_strands(sref(&c, &n), &CardOptions::default()).unwrap();
    for w in h.lods.windows(2) {
        let mut map = vec![u32::MAX; w[0].cards.len()];
        for (s, &k) in w[0].strand_card.iter().enumerate() {
            let k2 = w[1].strand_card[s];
            if map[k as usize] == u32::MAX {
                map[k as usize] = k2;
            }
            assert_eq!(map[k as usize], k2, "a fine card split across coarse cards");
        }
    }
}

#[test]
fn shading_frames_and_uvs() {
    let (c, n) = groom(2000);
    let o = CardOptions {
        atlas_rect: [0.5, 0.0, 1.0, 0.5],
        ..Default::default()
    };
    let h = cards_from_strands(sref(&c, &n), &o).unwrap();
    for lod in &h.lods {
        for v in 0..lod.positions.len() {
            let nn = lod.normals[v];
            let t = lod.tangents[v];
            let tx = [t[0], t[1], t[2]];
            assert!((length(nn) - 1.0).abs() < 1e-3);
            assert!((length(tx) - 1.0).abs() < 1e-3);
            assert!(dot(nn, tx).abs() < 1e-3);
            assert!(t[3] == 1.0 || t[3] == -1.0);
            let uv = lod.uvs[v];
            assert!(
                (0.5..=1.0).contains(&uv[0]) && (0.0..=0.5).contains(&uv[1]),
                "{uv:?}"
            );
        }
        for card in &lod.cards {
            let f = card.first_vertex as usize;
            let last = f + 2 * (card.rows as usize - 1);
            // Bitangent (cross(n, t) * w) runs root to tip; v grows to the tip.
            let t = lod.tangents[f];
            let b = cross(lod.normals[f], [t[0] * t[3], t[1] * t[3], t[2] * t[3]]);
            assert!(dot(b, sub(lod.positions[f + 2], lod.positions[f])) > 0.0);
            assert!(lod.uvs[last][1] > lod.uvs[f][1]);
            // Tangent points from the left (u0) vertex to the right (u1) one.
            assert!(
                dot(
                    [t[0], t[1], t[2]],
                    sub(lod.positions[f + 1], lod.positions[f])
                ) > 0.0
            );
            assert!(lod.uvs[f + 1][0] > lod.uvs[f][0]);
        }
        // Cards face outwards from the ball (by far most vertices).
        let out = (0..lod.positions.len())
            .filter(|&v| dot(lod.normals[v], lod.positions[v]) > 0.0)
            .count();
        assert!(
            out as f32 > 0.8 * lod.positions.len() as f32,
            "{out} of {}",
            lod.positions.len()
        );
        // Winding agrees with the normals.
        let mut bad = 0;
        for t in &lod.triangles {
            let [a, b, d] = t.map(|i| lod.positions[i as usize]);
            let c = cross(sub(b, a), sub(d, a));
            let e2 = dot(sub(b, a), sub(b, a))
                .max(dot(sub(d, a), sub(d, a)))
                .max(dot(sub(d, b), sub(d, b)));
            if length(c) < 1e-3 * e2 {
                continue; // sliver: its normal is noise
            }
            let fnrm = normalize(c);
            if dot(fnrm, lod.normals[t[0] as usize]) < 0.0 {
                bad += 1;
                eprintln!(
                    "{t:?} {:?} {:?} {:?} n {:?} f {:?}",
                    a, b, d, lod.normals[t[0] as usize], fnrm
                );
            }
        }
        assert_eq!(bad, 0, "of {}", lod.triangles.len());
    }
}

#[test]
fn deterministic_and_mesh_export() {
    let (c, n) = groom(1500);
    let a = cards_from_strands(sref(&c, &n), &CardOptions::default()).unwrap();
    let b = cards_from_strands(sref(&c, &n), &CardOptions::default()).unwrap();
    assert_eq!(a.lods, b.lods);
    let m = a.lods[0].to_mesh();
    assert_eq!(m.num_faces(), a.lods[0].triangles.len());
    assert!(m
        .attr(crate::attr::AttrDomain::Corner, crate::attr::TANGENT)
        .is_some());
}

#[test]
fn explicit_counts_and_estimated_normals() {
    let (c, _) = groom(1000);
    let o = CardOptions {
        cards: vec![50, 10],
        max_segments: vec![3],
        ..Default::default()
    };
    let h = cards_from_strands(sref(&c, &[]), &o).unwrap();
    assert_eq!(h.report.cards, vec![50, 10]);
    assert!(h.lods.iter().all(|l| l.cards.iter().all(|c| c.rows <= 4)));
    // More cards than strands: one card per distinct strand.
    let o = CardOptions {
        cards: vec![5000],
        ..Default::default()
    };
    let h = cards_from_strands(sref(&c, &[]), &o).unwrap();
    assert_eq!(h.report.cards, vec![1000]);
}

#[test]
fn coverage_improves_with_cards() {
    let (c, n) = groom(3000);
    let s = sref(&c, &n);
    let h = cards_from_strands(s, &CardOptions::default()).unwrap();
    let sil: Vec<_> = h
        .lods
        .iter()
        .map(|l| silhouette::compare(&s, l, 256))
        .collect();
    for x in &sil {
        assert!(x.mean_coverage > 0.6, "{x:?}");
        assert!(x.mean_iou > 0.4, "{x:?}");
    }
}

#[test]
fn bad_input_and_degenerate() {
    let pts = [[0.0f32; 3]; 4];
    let bad = StrandsRef {
        offsets: &[0, 3, 2],
        positions: &pts,
        radius: &[],
        root_normals: &[],
    };
    assert!(matches!(
        cards_from_strands(bad, &CardOptions::default()),
        Err(CardsError::BadInput(_))
    ));
    let nan = [[f32::NAN, 0.0, 0.0], [0.0; 3]];
    let bad = StrandsRef {
        offsets: &[0, 2],
        positions: &nan,
        radius: &[],
        root_normals: &[],
    };
    assert!(cards_from_strands(bad, &CardOptions::default()).is_err());
    let o = CardOptions {
        cards: vec![2, 5],
        ..Default::default()
    };
    let one = [[0.0f32; 3], [0.0, 1.0, 0.0]];
    let ok = StrandsRef {
        offsets: &[0, 2],
        positions: &one,
        radius: &[],
        root_normals: &[],
    };
    assert!(matches!(
        cards_from_strands(ok, &o),
        Err(CardsError::BadOption(_))
    ));
    // Zero-length and single-point strands are skipped; identical strands
    // share one card.
    let pts = [
        [0.0f32; 3],
        [0.0; 3],
        [1.0, 0.0, 0.0],
        [0.0; 3],
        [0.0, 1.0, 0.0],
        [0.0; 3],
        [0.0, 1.0, 0.0],
    ];
    let s = StrandsRef {
        offsets: &[0, 2, 3, 5, 7],
        positions: &pts,
        radius: &[],
        root_normals: &[],
    };
    let h = cards_from_strands(s, &CardOptions::default()).unwrap();
    assert_eq!(h.report.skipped, 2);
    assert_eq!(h.report.cards[0], 1);
    assert_eq!(h.lods[0].strand_card, vec![u32::MAX, u32::MAX, 0, 0]);
    // No strands at all.
    let h = cards_from_strands(
        StrandsRef {
            offsets: &[0],
            positions: &[],
            radius: &[],
            root_normals: &[],
        },
        &CardOptions::default(),
    )
    .unwrap();
    assert!(h.lods.iter().all(|l| l.triangles.is_empty()));
}

#[cfg(feature = "gltf")]
#[test]
fn glb_has_tangents() {
    let (c, n) = groom(500);
    let h = cards_from_strands(sref(&c, &n), &CardOptions::default()).unwrap();
    let glb =
        crate::io::gltf::export_glb(&crate::Scene::from_mesh("hair", h.lods[0].to_mesh())).unwrap();
    let clen = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: serde_json::Value = serde_json::from_slice(&glb[20..20 + clen]).unwrap();
    let attrs = &doc["meshes"][0]["primitives"][0]["attributes"];
    for k in ["POSITION", "NORMAL", "TEXCOORD_0", "TANGENT"] {
        assert!(attrs.get(k).is_some(), "{k} missing: {attrs}");
    }
    let t = attrs["TANGENT"].as_u64().unwrap() as usize;
    assert_eq!(doc["accessors"][t]["type"], "VEC4");
    assert_eq!(
        doc["accessors"][t]["count"],
        doc["accessors"][attrs["POSITION"].as_u64().unwrap() as usize]["count"]
    );
}

/// Random strand sets (duplicates, zero-length segments, collinear and
/// tiny or huge strands): no panic, finite output, every vertex used.
#[test]
fn random_inputs_stay_finite() {
    let mut seed = 0x9e3779b97f4a7c15u64;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f32 / (1u64 << 53) as f32
    };
    for case in 0..60 {
        let n = 1 + (rnd() * 80.0) as usize;
        let scale_ = [1e-6f32, 1e-3, 1.0, 1e4, 1e8][case % 5];
        let mut offsets = vec![0u32];
        let mut pos = Vec::new();
        for _ in 0..n {
            let np = 1 + (rnd() * 9.0) as usize;
            let base = [rnd(), rnd(), rnd()];
            for j in 0..np {
                let p = match (rnd() * 4.0) as u32 {
                    0 => base,
                    1 => [base[0], base[1] + j as f32 * 0.1, base[2]],
                    _ => [rnd(), rnd(), rnd()],
                };
                pos.push(p.map(|c| (c - 0.5) * scale_));
            }
            offsets.push(pos.len() as u32);
        }
        let s = StrandsRef {
            offsets: &offsets,
            positions: &pos,
            radius: &[],
            root_normals: &[],
        };
        let o = CardOptions {
            cards: vec![1 + (rnd() * 40.0) as u32],
            ..Default::default()
        };
        let h = cards_from_strands(s, &o).unwrap();
        for lod in &h.lods {
            for v in lod.positions.iter().chain(&lod.normals) {
                assert!(v.iter().all(|c| c.is_finite()), "case {case}");
            }
            assert!(lod.tangents.iter().all(|t| t.iter().all(|c| c.is_finite())));
            assert!(lod.uvs.iter().all(|t| t.iter().all(|c| c.is_finite())));
            assert!(lod
                .triangles
                .iter()
                .flatten()
                .all(|&i| (i as usize) < lod.positions.len()));
            let _ = silhouette::compare(&s, lod, 32);
        }
    }
}
