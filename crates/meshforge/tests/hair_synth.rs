//! Hair cards on the synthetic grooms: budgets, determinism, cleanup,
//! rig, metrics, and the committed fixture.

use meshforge::hair::synth::{groom, Style, SynthGroom, SynthOptions};
use meshforge::hair::{self, cards_from_guides, CardKind, CardOptions, MetricsInput, MetricsOptions, Tier};

fn small(style: Style) -> SynthGroom {
    groom(
        style,
        &SynthOptions {
            strands: 1200,
            per_clump: 6,
            head_segments: 48,
        },
    )
}

fn opts(g: &SynthGroom, tier: Tier) -> CardOptions {
    CardOptions {
        tier,
        head: Some(g.head.clone()),
        ..Default::default()
    }
}

#[test]
fn every_style_and_tier_lands_under_budget() {
    for style in Style::ALL {
        let g = small(style);
        for tier in [Tier::Hero, Tier::Game, Tier::Phone] {
            let c = cards_from_guides(&g.guides, &g.scalp, &opts(&g, tier));
            let r = &c.report;
            assert!(r.triangles <= r.budget, "{} {}: {r:?}", style.name(), r.tier);
            assert!(r.cards as usize <= tier.max_cards() as usize);
            assert!(r.triangles > r.budget / 4, "{} {} used too little: {r:?}", style.name(), r.tier);
            assert_eq!(c.positions.len(), c.uvs.len());
            assert_eq!(c.positions.len(), c.weights.len());
            for uv in &c.uvs {
                assert!((0.0..=1.0).contains(&uv[0]) && (0.0..=1.0).contains(&uv[1]));
            }
            for (_, w) in &c.weights {
                assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-5);
            }
            let m = c.to_mesh();
            eprintln!("{} {}: {} vertices, {} copies", style.name(), r.tier, c.positions.len(), m.vertex_slots() - c.positions.len());
            keeps_values(&c, &m);
        }
    }
}

#[test]
fn deterministic() {
    let g = small(Style::Bob);
    let a = cards_from_guides(&g.guides, &g.scalp, &opts(&g, Tier::Game));
    let b = cards_from_guides(&g.guides, &g.scalp, &opts(&g, Tier::Game));
    assert_eq!(a.positions, b.positions);
    assert_eq!(a.triangles, b.triangles);
    assert_eq!(a.weights, b.weights);
}

#[test]
fn short_is_rigid_long_has_chains() {
    let s = small(Style::Short);
    let c = cards_from_guides(&s.guides, &s.scalp, &opts(&s, Tier::Game));
    assert!(c.chains.is_empty());
    assert!(c.weights.iter().all(|(j, w)| w[0] == 1.0 && j[0] == c.weights[0].0[0]));
    let l = small(Style::Long);
    let c = cards_from_guides(&l.guides, &l.scalp, &opts(&l, Tier::Game));
    assert!(c.chains.len() >= 4, "{}", c.chains.len());
    assert!(c.skeleton.bones.iter().any(|b| b.name == "hair_0_0"));
    assert!(c.skeleton.bones.iter().any(|b| b.name == "hair_0_3"));
    assert!(c.cards.iter().any(|k| k.chain.is_some()));
    // The same skeleton on every tier.
    let h = cards_from_guides(&l.guides, &l.scalp, &opts(&l, Tier::Hero));
    let names = |x: &hair::HairCards| x.skeleton.bones.iter().map(|b| b.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&c), names(&h));
}

#[test]
fn cleanup_metrics_hold() {
    for style in Style::ALL {
        let g = small(style);
        let c = cards_from_guides(&g.guides, &g.scalp, &opts(&g, Tier::Game));
        let m = hair::measure(
            &MetricsInput {
                card_positions: &c.positions,
                card_triangles: &c.triangles,
                guides: Some(&g.guides),
                scalp: &g.scalp,
                head: Some(&g.head),
                chains: &c.chains,
                colliders: Some(&g.colliders),
            },
            &MetricsOptions {
                coverage_res: 128,
                overdraw_res: 128,
                ..Default::default()
            },
        );
        let st = m.stray.as_ref().unwrap();
        assert_eq!(st.stray_cards, 0, "{}: {st:?}", style.name());
        assert_eq!(m.intersections.card_head_cards, 0, "{}: {:?}", style.name(), m.intersections);
        assert!(m.physics.stable, "{}: {:?}", style.name(), m.physics);
        assert_eq!(m.cards, c.cards.len() as u32);
    }
}

#[test]
fn fill_cards_close_the_parting() {
    let g = small(Style::CentrePart);
    let mut o = opts(&g, Tier::Game);
    o.fill_gaps = false;
    let bare = cards_from_guides(&g.guides, &g.scalp, &o);
    o.fill_gaps = true;
    let filled = cards_from_guides(&g.guides, &g.scalp, &o);
    assert!(filled.cards.iter().any(|c| c.kind == CardKind::Fill));
    let cov = |c: &hair::HairCards| hair::metrics::coverage_gaps(&g.scalp, Some(&g.head), &c.positions, &c.triangles, 128);
    let (a, b) = (cov(&bare), cov(&filled));
    assert!(b.parting_bare_px < a.parting_bare_px, "{} -> {}", a.parting_bare_px, b.parting_bare_px);
    assert!(b.total_bare_px < a.total_bare_px);
}

#[test]
fn fixture_loads_and_builds() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/hair");
    let g = hair::json::read_guides(&std::fs::read(format!("{dir}/synth_bob_small.guides.json")).unwrap()).unwrap();
    let s = hair::json::read_scalp(&std::fs::read(format!("{dir}/synth_bob_small.scalp.json")).unwrap()).unwrap();
    assert!(g.strands.len() > 100);
    let c = cards_from_guides(&g, &s, &CardOptions::default());
    assert!(c.report.triangles <= Tier::Game.triangle_budget());
    assert_eq!(c.report.rerooted, 0, "roots come with triangles");
}

#[cfg(feature = "gltf")]
#[test]
fn exports_skinned_glb() {
    let g = small(Style::Long);
    let c = cards_from_guides(&g.guides, &g.scalp, &opts(&g, Tier::Phone));
    let glb = meshforge::io::gltf::export_glb(&c.to_scene("hair_cards")).unwrap();
    let back = meshforge::io::gltf::import(&glb).unwrap();
    let m = &back.objects[0].mesh;
    assert_eq!(m.num_faces(), c.triangles.len());
    assert!(m.skin_weights().is_some());
    assert!(m.attr(meshforge::AttrDomain::Corner, meshforge::attr::UV0).is_some());
    assert_eq!(back.skeletons[0].bones.len(), c.skeleton.bones.len());
}

/// Odd grooms on odd scalps: guides without length, of one point, many at
/// one place, on scalps of one triangle, without area, laid over each
/// other, or far from the origin. The cards are finite and make a valid
/// mesh.
#[test]
fn odd_grooms_make_whole_cards() {
    use meshforge::hair::{Guides, Scalp, Strand};
    let mut state = 7u64;
    let mut below = |n: usize| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) as usize % n
    };
    let mut cut = 0;
    for round in 0..1000 {
        let far = [0.0f32, 0.0, 1e3, 1e6][below(4)];
        let base: Vec<[f32; 3]> = match below(4) {
            0 => vec![[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.0, -0.1]],
            1 => vec![[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.2, 0.0, 0.0]],
            2 => vec![[0.05, 0.0, 0.0]; 3],
            _ => vec![[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 1e-7, -1e-7]],
        };
        let copies = 1 + below(3) as u32;
        let scalp = Scalp {
            positions: (0..copies)
                .flat_map(|_| base.iter().map(|p| [p[0] + far, p[1], p[2]]))
                .collect(),
            triangles: (0..copies).map(|k| [3 * k, 3 * k + 1, 3 * k + 2]).collect(),
            ..Default::default()
        };
        let mut guides = Guides::default();
        for g in 0..1 + below(8) as u32 {
            let n = [1, 2, 2, 5, 20][below(5)];
            let step = [0.0f32, 1e-7, 0.01, 1.0][below(4)];
            let x = far + below(100) as f32 * 1e-3;
            let one = Strand {
                points: (0..n).map(|k| [x, k as f32 * step, 0.0]).collect(),
                clump: g,
                kind: "scalp".into(),
                ..Default::default()
            };
            guides.strands.extend(vec![one; [1, 1, 12][below(3)]]);
        }
        let o = CardOptions {
            tier: [
                Tier::Phone,
                Tier::Custom {
                    triangles: 60,
                    max_cards: 5,
                },
            ][below(2)],
            ..Default::default()
        };
        let c = cards_from_guides(&guides, &scalp, &o);
        for x in c.positions.iter().chain(&c.normals) {
            assert!(x.iter().all(|v| v.is_finite()), "round {round}: {x:?}");
        }
        assert!(c.uvs.iter().flatten().all(|v| v.is_finite()), "round {round}");
        let m = c.to_mesh();
        m.validate().unwrap_or_else(|e| panic!("round {round}: {e:?}"));
        assert_eq!(m.num_faces(), c.triangles.len(), "round {round}");
        cut += usize::from(m.vertex_slots() > c.positions.len());
        keeps_values(&c, &m);
    }
    // Cards whose winding turns between two rows did come up.
    assert!(cut > 1, "{cut}");
}

/// A card of two quads whose winding turns between them: the row in the
/// middle is there twice in the mesh, with the same values.
#[test]
fn a_card_that_turns_keeps_its_values() {
    let n = 6usize;
    let c = hair::HairCards {
        positions: (0..n).map(|v| [(v % 2) as f32, (v / 2) as f32, 0.0]).collect(),
        normals: (0..n).map(|v| [0.0, 0.6, [0.8, -0.8][v / 4]]).collect(),
        uvs: (0..n).map(|v| [0.1 + 0.1 * v as f32, 0.9]).collect(),
        triangles: vec![[0, 1, 2], [1, 3, 2], [2, 4, 3], [3, 4, 5]],
        weights: (0..n as u16).map(|v| ([v, v + 1, 0, 0], [0.75, 0.25, 0.0, 0.0])).collect(),
        ..Default::default()
    };
    let m = c.to_mesh();
    m.validate().unwrap();
    assert_eq!((m.num_faces(), m.vertex_slots()), (4, 8));
    keeps_values(&c, &m);
}

/// Every corner of `m` has the UV, normal and weights of the card vertex
/// it was made of, also where the mesh needed a copy of that vertex.
fn keeps_values(c: &hair::HairCards, m: &meshforge::Mesh) {
    use meshforge::attr::{AttrDomain, NORMAL, UV0};
    let uv = m.attr(AttrDomain::Corner, UV0).and_then(|a| a.as_vec2()).unwrap();
    let nrm = m.attr(AttrDomain::Corner, NORMAL).and_then(|a| a.as_vec3()).unwrap();
    let w = m.skin_weights().unwrap();
    for (f, t) in m.faces().zip(&c.triangles) {
        let hs: Vec<_> = m.face_halfedges(f).collect();
        let at = |h: usize| m.from_vertex(hs[h % 3]);
        // The corner the face starts at.
        let k = (0..3)
            .find(|&k| {
                (0..3).all(|i| {
                    let (h, x) = (hs[(i + k) % 3].index(), t[i] as usize);
                    m.position(at(i + k)) == c.positions[x] && uv[h] == c.uvs[x] && nrm[h] == c.normals[x]
                })
            })
            .expect("position, UV and normal of the triangle's corners");
        for (i, &x) in t.iter().enumerate() {
            let (bones, weights) = c.weights[x as usize];
            let mut want: Vec<_> = bones.into_iter().zip(weights).filter(|x| x.1 > 0.0).collect();
            let mut got: Vec<_> = w.get(at(i + k).index()).iter().map(|x| (x.bone, x.weight)).collect();
            want.sort_by_key(|x| x.0);
            got.sort_by_key(|x| x.0);
            assert_eq!(got, want);
        }
    }
}
