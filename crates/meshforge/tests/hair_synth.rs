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
