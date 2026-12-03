//! H2 hair features on synthetic grooms: atlas tiles, the hairline and
//! parting bands, baby cards and root sink, the parting guard, blended chain weights under the run
//! clip, and the head fit.

use meshforge::hair::alpha::{alpha_coverage, TexturedCards};
use meshforge::hair::fit::{fit_heads, map_guides, map_scalp, Affine};
use meshforge::hair::motion::{run_cards, ChainRig};
use meshforge::hair::physics::{HeadClip, PhysicsOptions};
use meshforge::hair::synth::{groom, Style, SynthGroom, SynthOptions};
use meshforge::hair::{cards_from_guides, AtlasTile, BandOptions, CardKind, CardOptions, PartingPlane, Tier, TileKind};

fn small(style: Style) -> SynthGroom {
    groom(style, &SynthOptions { strands: 1200, per_clump: 6, head_segments: 48 })
}

fn tiles() -> Vec<AtlasTile> {
    let mut t = Vec::new();
    for (i, k) in [TileKind::Dense, TileKind::Clump, TileKind::Clump, TileKind::Fly].into_iter().enumerate() {
        let u = i as f32 * 0.1;
        t.push(AtlasTile { kind: k, rect: [u, 0.0, u + 0.1, 0.5], width: 0.01 + 0.01 * (i == 0) as u32 as f32, length: 0.3 });
    }
    t
}

#[test]
fn tiles_bound_every_uv() {
    let g = small(Style::Long);
    let o = CardOptions { tier: Tier::Game, head: Some(g.head.clone()), tiles: tiles(), ..Default::default() };
    let c = cards_from_guides(&g.guides, &g.scalp, &o);
    assert!(c.report.triangles <= c.report.budget);
    for card in &c.cards {
        let t = &o.tiles[card.strip as usize];
        for v in card.first_vertex..card.first_vertex + 2 * card.rows {
            let uv = c.uvs[v as usize];
            assert!(uv[0] >= t.rect[0] - 1e-6 && uv[0] <= t.rect[2] + 1e-6 && uv[1] >= t.rect[1] - 1e-6 && uv[1] <= t.rect[3] + 1e-6, "{uv:?} {t:?}");
        }
    }
}

#[test]
fn bands_cover_the_parting_and_hairline() {
    let mut g = small(Style::CentrePart);
    g.scalp.plane = Some(PartingPlane { x: g.center[0], from_z: g.center[2] - 0.03 });
    let mut o = CardOptions { tier: Tier::Game, head: Some(g.head.clone()), fill_gaps: false, ..Default::default() };
    let bare = cards_from_guides(&g.guides, &g.scalp, &o);
    o.band = BandOptions { hairline: true, parting: true, parting_guard: true, ..Default::default() };
    let band = cards_from_guides(&g.guides, &g.scalp, &o);
    assert!(band.report.band_cards > 10, "{:?}", band.report);
    assert!(band.cards.iter().any(|c| c.kind == CardKind::Band));
    assert!(band.report.triangles <= band.report.budget, "{:?}", band.report);
    let cov = |c: &meshforge::hair::HairCards| {
        let tc = TexturedCards { positions: &c.positions, triangles: &c.triangles, uvs: &c.uvs, texture: None, cutoff: 0.5 };
        alpha_coverage(&g.scalp, Some(&g.head), &tc, 192, 0.012)
    };
    let (a, b) = (cov(&bare), cov(&band));
    assert!(b.parting.bare_px < a.parting.bare_px, "{:?} -> {:?}", a.parting, b.parting);
    assert!(b.hairline.bare_px <= a.hairline.bare_px, "{:?} -> {:?}", a.hairline, b.hairline);
    // The guard: no guide card rooted near the parting crosses it near
    // its root.
    let pl = g.scalp.plane.unwrap();
    for c in band.cards.iter().filter(|c| c.kind == CardKind::Guide) {
        let a0 = c.first_vertex as usize;
        let r = [(band.positions[a0][0] + band.positions[a0 + 1][0]) * 0.5, 0.0, band.positions[a0][2]];
        if r[2] <= pl.from_z || (r[0] - pl.x).abs() > 0.02 || (r[0] - pl.x).abs() < 1e-4 {
            continue;
        }
        let s = (r[0] - pl.x).signum();
        for p in band.positions.iter().skip(a0).take(4.min(2 * c.rows as usize)) {
            if p[2] > pl.from_z {
                assert!(s * (p[0] - pl.x) >= 0.0004, "card crosses the parting: {p:?}");
            }
        }
    }
}

/// The first-frame streak (L45c man run sheets): cards skinned to chain
/// bones that the run rig did not have stayed at their bind position while
/// the head ran on. No vertex may leave its card's reach in any frame.
#[test]
fn run_keeps_every_vertex_within_its_card_reach() {
    let g = small(Style::Long);
    let o = CardOptions { tier: Tier::Game, head: Some(g.head.clone()), ..Default::default() };
    let c = cards_from_guides(&g.guides, &g.scalp, &o);
    let pivot = [g.center[0], g.center[1] - 0.1, g.center[2]];
    let clip = HeadClip::run(pivot, 60.0);
    let popts = PhysicsOptions { root_frame_damping: true, ..Default::default() };
    let w = clip.run_window();
    let keep: Vec<usize> = (0..6).map(|i| w.start + i * (w.end - w.start) / 6).collect();
    let rig = ChainRig::from_skeleton(&c.skeleton, &o.rig.head_bone);
    let ok = run_cards(&rig, c.skeleton.bones.len(), &c.positions, &c.triangles, &c.weights, &g.colliders, &clip, &popts, w.clone(), 2, &keep);
    assert_eq!(ok.excursion.over, 0, "{:?}", ok.excursion);
    assert_eq!(ok.excursion.unbound, 0, "{:?}", ok.excursion);
    assert!(ok.excursion.frames as usize >= keep.len());
    // The bug: a rig that only knows the head (the chains' bones missing).
    let head = rig.head as usize;
    let mut sk = c.skeleton.clone();
    sk.bones.truncate(head + 1);
    let bad_rig = ChainRig::from_skeleton(&sk, &o.rig.head_bone);
    let bad = run_cards(&bad_rig, sk.bones.len(), &c.positions, &c.triangles, &c.weights, &g.colliders, &clip, &popts, w, 2, &keep);
    assert!(bad.excursion.unbound > 0, "{:?}", bad.excursion);
    assert!(bad.excursion.over > 0 && bad.excursion.max_over_mm > 1000.0, "{:?}", bad.excursion);
}

#[test]
fn blended_chains_flare_less_on_the_run() {
    let g = small(Style::Long);
    let mut o = CardOptions { tier: Tier::Game, head: Some(g.head.clone()), ..Default::default() };
    let run = |o: &CardOptions| {
        let c = cards_from_guides(&g.guides, &g.scalp, o);
        let rig = ChainRig::from_skeleton(&c.skeleton, &o.rig.head_bone);
        assert!(!rig.bones.is_empty());
        let pivot = [g.center[0], g.center[1] - 0.1, g.center[2]];
        let clip = HeadClip::run(pivot, 60.0);
        let popts = PhysicsOptions { root_frame_damping: true, ..Default::default() };
        run_cards(&rig, c.skeleton.bones.len(), &c.positions, &c.triangles, &c.weights, &g.colliders, &clip, &popts, clip.run_window(), 3, &[])
    };
    let hard = run(&o);
    o.rig.blend_chains = true;
    let soft = run(&o);
    assert!(hard.physics.stable && soft.physics.stable, "{:?} {:?}", hard.physics, soft.physics);
    assert!(soft.flare.p95_mm < hard.flare.p95_mm, "{:?} vs {:?}", soft.flare, hard.flare);
}

#[test]
fn head_fit_moves_the_groom_with_the_head() {
    let g = small(Style::Bob);
    let a = Affine { m: [[0.9, 0.0, 0.0], [0.0, 0.88, 0.0], [0.0, 0.0, 0.92]], t: [0.0, -0.2, 0.01] };
    let moved = meshforge::hair::TriSurface {
        positions: g.head.positions.iter().map(|&p| a.apply(p)).collect(),
        triangles: g.head.triangles.clone(),
    };
    let f = fit_heads(&g.head, &moved, 20);
    assert!(f.rms_mm < 1.0, "{f:?}");
    let gm = map_guides(&g.guides, &f.map);
    let sm = map_scalp(&g.scalp, &f.map, Some(&moved));
    let c = cards_from_guides(&gm, &sm, &CardOptions { tier: Tier::Phone, head: Some(moved.clone()), ..Default::default() });
    assert!(c.report.triangles <= c.report.budget && c.report.cards > 10);
    let d = gm.strands[0].points[0];
    let e = a.apply(g.guides.strands[0].points[0]);
    assert!(((d[0] - e[0]).powi(2) + (d[1] - e[1]).powi(2) + (d[2] - e[2]).powi(2)).sqrt() < 0.002);
}

#[test]
fn rehang_lifts_strands_out_of_the_body_and_keeps_lengths() {
    let mut g = small(Style::Long).guides;
    let head = small(Style::Long).head;
    // A "torso": the head surface scaled up and dropped under the head,
    // so the long strands run through it.
    let (lo, hi) = head.positions.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), p| {
        ([lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])], [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])])
    });
    let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
    let drop = (hi[1] - lo[1]) * 1.1;
    let body = meshforge::hair::TriSurface {
        positions: head.positions.iter().map(|p| [c[0] + 1.3 * (p[0] - c[0]), c[1] - drop + 1.3 * (p[1] - c[1]), c[2] + 1.3 * (p[2] - c[2])]).collect(),
        triangles: head.triangles.clone(),
    };
    let inside = |q: [f32; 3]| {
        let d = [(q[0] - c[0]) / 1.3, (q[1] - (c[1] - drop)) / 1.3, (q[2] - c[2]) / 1.3];
        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() < 0.97 * (hi[1] - lo[1]) / 2.0
    };
    let before: usize = g.strands.iter().flat_map(|s| s.points.iter()).filter(|&&q| inside(q)).count();
    let lens: Vec<Vec<f32>> = g.strands.iter().map(|s| s.points.windows(2).map(|w| dist3(w[0], w[1])).collect()).collect();
    let roots: Vec<[f32; 3]> = g.strands.iter().map(|s| s.points[0]).collect();
    let r = meshforge::hair::fit::rehang(&mut g, &body, 0.003);
    let after: usize = g.strands.iter().flat_map(|s| s.points.iter()).filter(|&&q| inside(q)).count();
    assert!(before > 50, "test setup: {before} points inside");
    assert!(after * 20 <= before, "{after} of {before} still inside ({r:?})");
    for (si, s) in g.strands.iter().enumerate() {
        assert_eq!(s.points[0], roots[si]);
        for (j, w) in s.points.windows(2).enumerate() {
            // Chords of the walked polyline: never longer, a little shorter
            // where the strand bends over the body.
            let d = dist3(w[0], w[1]);
            assert!(d <= lens[si][j] + 1e-4 && d >= 0.9 * lens[si][j], "{d} vs {}", lens[si][j]);
        }
    }
    // Walking from the root, contacts stay shallow.
    assert!(r.max_step_mm < 10.0, "{r:?}");
}

fn dist3(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[test]
fn tuck_pulls_stray_rows_into_the_mass() {
    let g = small(Style::Long);
    let base = CardOptions { tier: Tier::Hero, head: Some(g.head.clone()), ..Default::default() };
    let a = cards_from_guides(&g.guides, &g.scalp, &base);
    let b = cards_from_guides(&g.guides, &g.scalp, &CardOptions { tuck: 0.0075, ..base.clone() });
    let sa = meshforge::hair::alpha::mass_strays(&a.positions, &a.triangles, 0.008);
    let sb = meshforge::hair::alpha::mass_strays(&b.positions, &b.triangles, 0.008);
    assert!(sb.stray_cards <= sa.stray_cards, "{sa:?} -> {sb:?}");
    assert!(sb.max_off_mm <= sa.max_off_mm + 0.5, "{sa:?} -> {sb:?}");
    assert_eq!(a.triangles.len(), b.triangles.len());
}

/// Loop A: baby strands become flat clumped cards on the scalp (none of
/// their own), and guide card roots sink into the head.
#[test]
fn baby_cards_lie_flat_and_roots_sink() {
    let mut g = small(Style::Long);
    for (i, s) in g.guides.strands.iter_mut().enumerate() {
        if i % 8 == 0 {
            s.kind = "baby".into();
            s.points.truncate(3);
            if s.width.len() > 3 {
                s.width.truncate(3);
            }
        }
    }
    let mut o = CardOptions { tier: Tier::Hero, head: Some(g.head.clone()), fill_gaps: false, ..Default::default() };
    let plain = cards_from_guides(&g.guides, &g.scalp, &o);
    assert_eq!(plain.report.baby_cards, 0);
    o.band.baby_cards = 40;
    let baby = cards_from_guides(&g.guides, &g.scalp, &o);
    assert!((20..=40).contains(&baby.report.baby_cards), "{:?}", baby.report);
    assert!(baby.report.cards < plain.report.cards, "baby strands still get cards: {} vs {}", baby.report.cards, plain.report.cards);
    let r = |p: [f32; 3]| ((p[0] - g.center[0]).powi(2) + (p[1] - g.center[1]).powi(2) + (p[2] - g.center[2]).powi(2)).sqrt();
    let head_r = |p: [f32; 3]| {
        g.head.positions.iter().map(|q| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()).fold(f32::MAX, f32::min)
    };
    for c in baby.cards.iter().filter(|c| c.kind == CardKind::Baby) {
        for v in c.first_vertex..c.first_vertex + 2 * c.rows {
            // Near a head vertex (the synthetic head's vertices are ~13 mm
            // apart) and facing out of the head: lying on the scalp.
            let p = baby.positions[v as usize];
            assert!(head_r(p) < 0.010, "baby card off the scalp: {p:?} {}", head_r(p));
            let n = baby.normals[v as usize];
            let d = [p[0] - g.center[0], p[1] - g.center[1], p[2] - g.center[2]];
            let cos = (n[0] * d[0] + n[1] * d[1] + n[2] * d[2]) / r(p);
            assert!(cos > 0.7, "baby card not lying flat: cos {cos}");
        }
        assert!(c.length > 0.015 && c.length < 0.026, "{}", c.length);
    }
    // Root sink: same cards, root rows 4-8 mm further in, the rest as is.
    o.band.baby_cards = 0;
    o.root_sink = [0.004, 0.008];
    let sunk = cards_from_guides(&g.guides, &g.scalp, &o);
    assert_eq!(sunk.cards.len(), plain.cards.len());
    let mut n = 0;
    for (a, b) in plain.cards.iter().zip(&sunk.cards) {
        assert_eq!(a.first_vertex, b.first_vertex);
        for v in a.first_vertex..a.first_vertex + 2 * a.rows {
            let (p, q) = (plain.positions[v as usize], sunk.positions[v as usize]);
            let d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt();
            if a.kind == CardKind::Guide && v < a.first_vertex + 2 {
                assert!((0.0039..=0.0081).contains(&d), "sink {d}");
                assert!(r(q) < r(p), "sunk outwards");
                n += 1;
            } else {
                assert!(d < 1e-6, "non-root vertex moved {d}");
            }
        }
    }
    assert!(n > 20);
}
