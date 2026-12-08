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
            // Bitangent (cross(n, t) * w) runs tip to root (toward decreasing
            // v, glTF / MikkTSpace); v grows to the tip.
            let t = lod.tangents[f];
            let b = cross(lod.normals[f], [t[0] * t[3], t[1] * t[3], t[2] * t[3]]);
            assert!(dot(b, sub(lod.positions[f + 2], lod.positions[f])) < 0.0);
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

/// A card with more members than it samples for its shape, whose longest
/// members are the ones skipped: the card must stay on its strands (it
/// used to run its last rows to the origin) and keep its length (the
/// first fix capped it at the sampled strands', 0.05).
#[test]
fn card_stays_on_strands_when_long_members_are_skipped() {
    // 40 straight strands up from y = 1; one card samples 32 of them (an
    // even stride), skipping 4, 9, ..., 39. Those 8 are twice as long, so
    // the 90 % length is longer than every sampled strand.
    let n = 40;
    let (mut offsets, mut positions, mut radius) = (vec![0u32], Vec::new(), Vec::new());
    for i in 0..n {
        let len = if i % 5 == 4 { 0.1 } else { 0.05 };
        let (x, z) = ((i % 8) as f32 * 0.001, (i / 8) as f32 * 0.001);
        for k in 0..5 {
            positions.push([x, 1.0 + len * k as f32 / 4.0, z]);
        }
        radius.push([1e-4, 5e-5]);
        offsets.push(positions.len() as u32);
    }
    let normals = vec![[0.0, 1.0, 0.0]; n];
    let s = StrandsRef { offsets: &offsets, positions: &positions, radius: &radius, root_normals: &normals };
    let o = CardOptions { cards: vec![1], ..Default::default() };
    let h = cards_from_strands(s, &o).unwrap();
    let lod = &h.lods[0];
    assert_eq!(lod.cards.len(), 1);
    assert!(lod.cards[0].length <= 0.101, "length {}", lod.cards[0].length);
    for p in &lod.positions {
        assert!(p[1] > 0.99 && p[1] < 1.11, "vertex off the strands: {p:?}");
    }
    // ... and keeps its intended length (the 90 % length, 0.1): the
    // unsampled long strands still reach the card's tip.
    let top = lod.positions.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
    assert!(top > 1.09, "card stops at y {top}");
    assert!(lod.cards[0].length > 0.09, "length {}", lod.cards[0].length);
}

/// The tree grown alongside preparing the strands (big inputs, threads)
/// is the same as the plain path's: identical cards at every level, with
/// and without a skipped strand.
#[test]
fn overlapped_tree_matches_plain() {
    let (mut c, n) = synth::clumped_ball(30_000, 8, 300);
    let run = |c: &crate::strands::Curves, plain: bool| {
        super::build::FORCE_PLAIN.with(|f| f.set(plain));
        let h = cards_from_strands(sref(c, &n), &CardOptions::default()).unwrap();
        super::build::FORCE_PLAIN.with(|f| f.set(false));
        h
    };
    let same = |a: &HairCards, b: &HairCards| {
        assert_eq!(a.report.cards, b.report.cards);
        for (x, y) in a.lods.iter().zip(&b.lods) {
            assert_eq!(x.positions, y.positions);
            assert_eq!(x.uvs, y.uvs);
            assert_eq!(x.triangles, y.triangles);
            assert_eq!(x.strand_card, y.strand_card);
        }
    };
    let early = run(&c, false);
    // Only with threads (the `rayon` feature) is the tree grown alongside.
    assert_eq!(super::build::USED_EARLY.with(|f| f.get()), cfg!(feature = "rayon"));
    same(&early, &run(&c, true));
    assert!(!super::build::USED_EARLY.with(|f| f.get()));
    // A degenerate strand (all points equal) is skipped: the stride
    // shifts, so the overlapped tree is dropped and the plain path runs.
    let k = 12_345;
    let (a, b) = (c.offsets[k] as usize, c.offsets[k + 1] as usize);
    let p0 = c.positions[a];
    c.positions[a..b].iter_mut().for_each(|p| *p = p0);
    let h = run(&c, false);
    assert_eq!(h.report.skipped, 1);
    assert!(!super::build::USED_EARLY.with(|f| f.get()));
    same(&h, &run(&c, true));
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

fn fnv_alpha(a: &[u8]) -> u64 {
    a.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// The default (union) alpha map, pinned: unchanged by the coverage mode.
#[test]
fn bake_union_alpha_hash() {
    let (c, n) = groom(3000);
    let s = sref(&c, &n);
    let o = CardOptions::default();
    let h = cards_from_strands(s, &o).unwrap();
    let t = bake::bake(s, &[], &h, o.atlas_grid, &bake::BakeOptions { size: [256, 128], ..Default::default() });
    let got = fnv_alpha(&t.alpha);
    if std::env::var("MESHFORGE_PRINT_HASHES").is_ok() {
        eprintln!("union alpha 0x{got:016x}");
    }
    assert_eq!(got, UNION_ALPHA_HASH, "union alpha 0x{got:016x}");
}
const UNION_ALPHA_HASH: u64 = 0xd3ec_0cfd_fc02_6536;

/// The coverage alpha map, pinned.
#[test]
fn bake_coverage_alpha_hash() {
    let (c, n) = groom(3000);
    let s = sref(&c, &n);
    let o = CardOptions::default();
    let h = cards_from_strands(s, &o).unwrap();
    let bo = bake::BakeOptions { size: [256, 128], alpha: bake::CardAlpha::Coverage, ..Default::default() };
    let got = fnv_alpha(&bake::bake(s, &[], &h, o.atlas_grid, &bo).alpha);
    if std::env::var("MESHFORGE_PRINT_HASHES").is_ok() {
        eprintln!("coverage alpha 0x{got:016x}");
    }
    assert_eq!(got, 0xdbf9_ea29_b169_eb3e, "coverage alpha 0x{got:016x}");
}

/// Coverage alpha on several grooms: never above union at any texel (one
/// 8-bit step of rounding), lower on average, equal with one card per
/// cell; the other maps are the same.
#[test]
fn coverage_alpha_properties() {
    for (n, pts, clumps) in [(1500, 12, 40), (3000, 12, 60), (2000, 8, 200), (800, 20, 10)] {
        let (c, nrm) = synth::clumped_ball(n, pts, clumps);
        let s = sref(&c, &nrm);
        let o = CardOptions::default();
        let h = cards_from_strands(s, &o).unwrap();
        let bake_with = |alpha, k| {
            let bo = bake::BakeOptions { size: [256, 128], cards_per_cell: k, alpha, ..Default::default() };
            bake::bake(s, &[], &h, o.atlas_grid, &bo)
        };
        let (u, m) = (bake_with(bake::CardAlpha::Union, 6), bake_with(bake::CardAlpha::Coverage, 6));
        let over = u.alpha.iter().zip(&m.alpha).filter(|(a, b)| **b > a.saturating_add(1)).count();
        assert_eq!(over, 0, "groom {n}: {over} texels above union");
        let sum = |t: &bake::CardTextures| t.alpha.iter().map(|&a| a as u64).sum::<u64>();
        assert!(sum(&m) < sum(&u), "groom {n}: coverage {} vs union {}", sum(&m), sum(&u));
        assert_eq!(u.cell_cards, m.cell_cards);
        assert_eq!((&u.depth, &u.root_tip, &u.id, &u.flow), (&m.depth, &m.root_tip, &m.id, &m.flow), "groom {n}");
        let both = (0..u.alpha.len()).filter(|&i| u.alpha[i] > 0 && m.alpha[i] > 0);
        assert!(both.clone().all(|i| u.color[i] == m.color[i]), "groom {n}: colour differs where both cover");
        let (u1, m1) = (bake_with(bake::CardAlpha::Union, 1), bake_with(bake::CardAlpha::Coverage, 1));
        let far = u1.alpha.iter().zip(&m1.alpha).filter(|(a, b)| a.abs_diff(**b) > 1).count();
        assert_eq!(far, 0, "groom {n}: one card per cell differs at {far} texels");
    }
}

#[test]
fn bake_maps() {
    let (c, n) = groom(3000);
    let s = sref(&c, &n);
    let o = CardOptions::default();
    let h = cards_from_strands(s, &o).unwrap();
    let colors: Vec<[f32; 3]> = (0..c.len()).map(|i| c.color_of(i)).collect();
    let bo = bake::BakeOptions {
        size: [512, 256],
        ..Default::default()
    };
    let t = bake::bake(s, &colors, &h, o.atlas_grid, &bo);
    assert_eq!(t.alpha.len(), 512 * 256);
    if let Ok(dir) = std::env::var("HAIR_CARDS_DUMP") {
        let png = crate::io::png_encode::encode(
            t.width,
            t.height,
            crate::io::png_encode::PngColor::Rgba,
            &t.base_color_rgba().concat(),
        )
        .unwrap();
        std::fs::write(format!("{dir}/bake_color.png"), png).unwrap();
        let png =
            crate::io::png_encode::encode(t.width, t.height, crate::io::png_encode::PngColor::Gray, &t.alpha)
                .unwrap();
        std::fs::write(format!("{dir}/bake_alpha.png"), png).unwrap();
        let png = crate::io::png_encode::encode(
            t.width,
            t.height,
            crate::io::png_encode::PngColor::Rgba,
            &t.data_rgba().concat(),
        )
        .unwrap();
        std::fs::write(format!("{dir}/bake_data.png"), png).unwrap();
    }
    // Every cell has a card at this count and some coverage.
    let [gc, gr] = o.atlas_grid;
    for cell in 0..(gc * gr) as usize {
        assert!(!t.cell_cards[cell].is_empty());
        let (col, row) = (cell as u32 % gc, cell as u32 / gc);
        let (x0, x1, y0, y1) = (
            col * 512 / gc,
            (col + 1) * 512 / gc,
            row * 256 / gr,
            (row + 1) * 256 / gr,
        );
        let mut cov = 0u32;
        for y in y0..y1 {
            for x in x0..x1 {
                cov += (t.alpha[(y * 512 + x) as usize] > 0) as u32;
            }
        }
        assert!(
            cov > (x1 - x0) * (y1 - y0) / 20,
            "cell {cell}: {cov} covered px"
        );
    }
    // Root-tip runs down the cells; flow points mostly root to tip, which is
    // against the bitangent (tip to root): G < 0.5. And mostly along the
    // card, not across (directions in the card's own metric).
    let covered: Vec<usize> = (0..t.alpha.len()).filter(|&i| t.alpha[i] > 32).collect();
    let down = covered.iter().filter(|&&i| t.flow[i][1] < 128).count();
    let along = covered
        .iter()
        .filter(|&&i| (t.flow[i][0] as f32 - 127.5).abs() < (t.flow[i][1] as f32 - 127.5).abs())
        .count();
    assert!(along as f32 > 0.7 * covered.len() as f32, "{along} of {} along", covered.len());
    assert!(
        down as f32 > 0.7 * covered.len() as f32,
        "{down} of {}",
        covered.len()
    );
    let top: f32 = covered
        .iter()
        .filter(|&&i| (i / 512) % 128 < 32)
        .map(|&i| t.root_tip[i] as f32)
        .sum::<f32>()
        / covered
            .iter()
            .filter(|&&i| (i / 512) % 128 < 32)
            .count()
            .max(1) as f32;
    let bottom: f32 = covered
        .iter()
        .filter(|&&i| (i / 512) % 128 >= 96)
        .map(|&i| t.root_tip[i] as f32)
        .sum::<f32>()
        / covered
            .iter()
            .filter(|&&i| (i / 512) % 128 >= 96)
            .count()
            .max(1) as f32;
    assert!(
        top < bottom,
        "root-tip {top} at the top vs {bottom} at the bottom"
    );
    // Deterministic, and the textured silhouette still covers most strands.
    assert_eq!(t, bake::bake(s, &colors, &h, o.atlas_grid, &bo));
    let sil = silhouette::compare_textured(&s, &h.lods[0], &t, 1.0 / 255.0, 256);
    eprintln!("textured silhouette {sil:?}");
    assert!(sil.mean_coverage > 0.5, "{sil:?}");
    // Coverage accuracy: the baked alpha tracks the strands' fractional
    // coverage better than opaque cards, which overshoot (bias > 0).
    let op = silhouette::compare_opacity(&s, &h.lods[0], Some(&t), 128);
    let opaque = silhouette::compare_opacity(&s, &h.lods[0], None, 128);
    eprintln!("opacity {op:?} opaque {opaque:?}");
    assert_eq!(op.mae.len(), silhouette::VIEWS.len());
    assert!(op.mae.iter().chain(&opaque.mae).all(|e| (0.0..=1.0).contains(e)));
    assert!(opaque.mean_bias > 0.0, "{opaque:?}");
    assert!(op.mean_bias <= opaque.mean_bias, "{op:?} vs {opaque:?}");
    let none = bake::CardTextures {
        width: t.width,
        height: t.height,
        alpha: vec![0; t.alpha.len()],
        ..Default::default()
    };
    let empty = silhouette::compare_opacity(&s, &h.lods[0], Some(&none), 128);
    assert!(empty.mean_bias < 0.0, "{empty:?}");
    // PNGs.
    for (img, ch) in [
        (t.base_color_rgba().concat(), crate::io::png_encode::PngColor::Rgba),
        (t.data_rgba().concat(), crate::io::png_encode::PngColor::Rgba),
        (t.alpha.clone(), crate::io::png_encode::PngColor::Gray),
    ] {
        let png = crate::io::png_encode::encode(t.width, t.height, ch, &img).unwrap();
        assert_eq!(&png[1..4], b"PNG");
    }
}

#[test]
fn fur_shells_and_fins() {
    use crate::strands::{generate, DistributeOptions, GenerateOptions, Surface};
    let mut ball = crate::Mesh::uv_sphere(0.1, 32, 16);
    let o = fur::FurOptions {
        layers: 12,
        length: 0.02,
        gravity: 0.0,
        uv_scale: 8.0,
        fin_min_angle_deg: 0.0,
    };
    let sh = fur::shells(&ball, &o).unwrap();
    assert_eq!(sh.positions.len(), 12);
    assert_eq!(sh.cutoffs.len(), 12);
    assert!(sh.cutoffs.windows(2).all(|w| w[0] < w[1]));
    // The outermost layer sits `length` out along the normals (a sphere:
    // radius 0.12 everywhere).
    for p in &sh.positions[11] {
        let r = length(*p);
        assert!((r - 0.12).abs() < 2e-3, "{r}");
    }
    let fins = fur::fins(&ball, &o).unwrap();
    assert_eq!(fins.triangles.len() % 2, 0);
    assert!(fins.triangles.len() >= 2 * ball.num_faces());
    let sharp = fur::fins(
        &ball,
        &fur::FurOptions {
            fin_min_angle_deg: 30.0,
            ..o.clone()
        },
    )
    .unwrap();
    assert!(sharp.triangles.len() < fins.triangles.len());
    assert_eq!(sh.layer_mesh(0).num_faces(), sh.triangles.len());
    assert_eq!(fins.to_mesh().num_faces(), fins.triangles.len());
    // Silhouette against real strands of the same length on the ball.
    let surf = Surface::new(&ball);
    let strands = generate(
        &surf,
        &GenerateOptions {
            distribute: DistributeOptions {
                count: Some(20000),
                seed: 1,
                ..Default::default()
            },
            length: 0.02,
            length_random: 0.0,
            points: 4,
            width: [0.0002, 0.0001],
            ..Default::default()
        },
    )
    .unwrap();
    let s = StrandsRef {
        offsets: &strands.offsets,
        positions: &strands.positions,
        radius: &strands.width,
        root_normals: &[],
    };
    let tex: Vec<u8> = fur::shell_texture(64, 0.5, 0.2, [0.3, 0.2, 0.1], 1)
        .iter()
        .map(|p| p[3])
        .collect();
    let fin_tex: Vec<u8> = fur::fin_texture(64, 32, 48, [0.3, 0.2, 0.1], 1)
        .iter()
        .map(|p| p[3])
        .collect();
    let mut layers: Vec<silhouette::AlphaLayer> = (0..12)
        .map(|k| silhouette::AlphaLayer {
            positions: &sh.positions[k],
            triangles: &sh.triangles,
            uvs: &sh.uvs,
            alpha: &tex,
            width: 64,
            height: 64,
            cutoff: sh.cutoffs[k],
            repeat: true,
        })
        .collect();
    let shells_only = silhouette::compare_layers(&s, &layers, 256);
    layers.push(silhouette::AlphaLayer {
        positions: &fins.positions,
        triangles: &fins.triangles,
        uvs: &fins.uvs,
        alpha: &fin_tex,
        width: 64,
        height: 32,
        cutoff: 0.3,
        repeat: true,
    });
    let with_fins = silhouette::compare_layers(&s, &layers, 256);
    eprintln!("fur silhouette: shells {shells_only:?}\nwith fins {with_fins:?}");
    assert!(with_fins.mean_iou >= shells_only.mean_iou - 1e-6);
    assert!(with_fins.mean_iou > 0.7, "{with_fins:?}");
    // Box projection without uv0 works too.
    ball.remove_attr(crate::attr::AttrDomain::Corner, crate::attr::UV0);
    assert!(fur::shells(&ball, &o).is_ok());
    // Options are checked.
    for bad in [
        fur::FurOptions {
            layers: 0,
            ..o.clone()
        },
        fur::FurOptions {
            length: 0.0,
            ..o.clone()
        },
        fur::FurOptions {
            gravity: 2.0,
            ..o.clone()
        },
        fur::FurOptions {
            uv_scale: f32::NAN,
            ..o.clone()
        },
    ] {
        assert!(fur::shells(&ball, &bad).is_err());
    }
}

/// fuzz target `hair_cards`: a finite but huge strand radius (3e38) made
/// the card width (spread + 2 x radius) infinite.
#[test]
fn huge_radius_stays_finite() {
    let pos = [
        [0.0f32, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.1, 0.0, 0.0],
        [0.1, 1.0, 0.0],
        [0.2, 0.0, 0.0],
        [0.2, 1.0, 0.1],
    ];
    let s = StrandsRef {
        offsets: &[0, 2, 4, 6],
        positions: &pos,
        radius: &[[1.0, 3.1e38], [1250.0, 3.1e38], [3.4e38, 0.0]],
        root_normals: &[],
    };
    let h = cards_from_strands(
        s,
        &CardOptions {
            cards: vec![3, 1],
            ..Default::default()
        },
    )
    .unwrap();
    for lod in &h.lods {
        assert!(lod
            .positions
            .iter()
            .chain(&lod.normals)
            .flatten()
            .all(|c| c.is_finite()));
        assert!(lod.tangents.iter().flatten().all(|c| c.is_finite()));
    }
    let t = bake::bake(
        s,
        &[],
        &h,
        [2, 2],
        &bake::BakeOptions {
            size: [32, 32],
            ..Default::default()
        },
    );
    assert_eq!(t.alpha.len(), 32 * 32);
}
