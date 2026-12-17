//! A T-shirt on a real body: hlab's rc7.1 sample wearers in `testdata/hlab/`
//! (`scripts/fetch-hlab-samples.sh`; skinned, mixamo rig, the skin cut
//! away under their own clothes, so the collider is the dressed surface).
//! Every test skips (passes, saying so) when the samples are missing.
//!
//! - `shirt_places_on_hlab_bodies` (debug-fast): the body loads and poses
//!   (arms 40 degrees down), its sizes come out in range, and the shirt
//!   sewn on a capsule of those sizes ends with no point inside the body
//!   after the lift.
//! - `shirt_drapes_smoothly_on_hlab_body` (`--ignored`, release): the full
//!   drape on hero-man; in the planes within 2 cm of the shoulder joint
//!   the shoulder line from the neckline over the shoulder and down the
//!   sleeve dips less than 2 mm below the neck-to-shoulder chord, never
//!   rises again after falling (1 mm), turns less than 40 degrees per 1 cm
//!   step; at most 5 points poke through, strain below 0.6.
//!
//! `cargo test --release --test shirt_on_body -- --include-ignored --nocapture`

#[path = "../examples/support/shirt_body.rs"]
mod shirt_body;
use meshforge::ops::cloth::ClothCollider;
use shirt_body::*;
use std::path::PathBuf;

fn sample(name: &str) -> Option<Vec<u8>> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/hlab").join(name).join("game.glb");
    match std::fs::read(&p) {
        Ok(b) => Some(b),
        Err(_) => {
            eprintln!("SKIP: {} not found (hlab samples: scripts/fetch-hlab-samples.sh)", p.display());
            None
        }
    }
}

#[test]
fn shirt_places_on_hlab_bodies() {
    for name in ["hero-man", "hero-woman"] {
        let Some(bytes) = sample(name) else { return };
        let b = load_body(&bytes, &LoadOptions::default()).unwrap();
        // Posed: both upper arms 40 degrees below horizontal.
        for k in 0..2 {
            let d = meshforge::math::normalize(meshforge::math::sub(b.elbows[k], b.shoulders[k]));
            let deg = libm::asinf(-d[1]).to_degrees();
            assert!((deg - 40.0).abs() < 0.5, "{name} arm {k} at {deg} deg");
            assert!(d[2].abs() < 1e-3, "{name} arm {k} not straight out: {d:?}");
        }
        assert!(b.dropped_triangles > 0, "{name}: no hair dropped");
        let m = measure(&b);
        eprintln!("{name}: {m:?}");
        assert!((1.4..2.1).contains(&m.height), "{name} height {}", m.height);
        assert!((0.7..1.4).contains(&m.chest), "{name} chest {}", m.chest);
        assert!(m.waist < m.chest + 0.1, "{name} waist {}", m.waist);
        assert!((0.2..0.4).contains(&m.arm_girth), "{name} arm {}", m.arm_girth);
        assert!((0.28..0.5).contains(&m.shoulder_width), "{name} shoulders {}", m.shoulder_width);
        let (g, _, lift) = place_on_body(&b, &m, 2000, 40.0, DrapeOptions::default().grow_from).unwrap();
        eprintln!("{name}: lift {lift:?}");
        assert_eq!(lift.inside_after, 0, "{name}: shirt points left inside the body");
        assert!(g.positions.iter().all(|p| p.iter().all(|c| c.is_finite())));
    }
}

#[test]
#[ignore = "full drape: run in release with --include-ignored"]
fn shirt_drapes_smoothly_on_hlab_body() {
    let Some(bytes) = sample("hero-man") else { return };
    let b = load_body(&bytes, &LoadOptions::default()).unwrap();
    let m = measure(&b);
    let col = ClothCollider::from_triangles(b.positions.clone(), b.triangles.clone()).unwrap();
    let d = DrapeOptions::default();
    let (g, _, _) = place_on_body(&b, &m, 6000, 40.0, d.grow_from).unwrap();
    let start = g.positions.clone();
    let dr = drape(&g, &start, &[&col], Some(&b), &d).unwrap();
    let profs = shoulder_profiles((&dr.positions, &g.triangles), (&b.positions, &b.triangles), b.shoulders, 40.0, &[0.0, 0.02, -0.02, 0.04, -0.04], 0.01);
    for p in &profs {
        eprintln!(
            "side {} dz {:+.0} cm: shirt len {:.3} turn {:.1} concave {:.1} dip {:.1} mm rise {:.1} mm | body turn {:.1} concave {:.1} dip {:.1} mm",
            p.side,
            p.dz * 100.0,
            p.shirt.length,
            p.shirt.max_turn_deg,
            p.shirt.max_concave_deg,
            p.shirt.dip * 1e3,
            p.shirt.dip_rise * 1e3,
            p.body.max_turn_deg,
            p.body.max_concave_deg,
            p.body.dip * 1e3
        );
        assert!(p.shirt.length > 0.15, "outline too short: {p:?}");
        // Gated across the shoulder (planes within 2 cm of the joint);
        // the outer planes run onto the chest and back, and are reported.
        if p.dz.abs() < 0.03 {
            assert!(p.shirt.dip < SMOOTH_DIP, "dip {} mm", p.shirt.dip * 1e3);
            assert!(p.shirt.dip_rise < SMOOTH_RISE, "dip-then-rise {} mm", p.shirt.dip_rise * 1e3);
            assert!(p.shirt.max_turn_deg < SMOOTH_TURN_DEG, "turn {} deg", p.shirt.max_turn_deg);
        }
    }
    // Crossings (sleeve folds pinched at the underarm as the arms grow in)
    // are reported, not gated: an open issue.
    eprintln!("report {:?} poke {} crossings {}", dr.report.max_strain, dr.poke_through, dr.crossings);
    assert!(dr.poke_through <= 5, "poke-through {}", dr.poke_through);
    assert!(dr.report.max_strain < 0.6, "max strain {}", dr.report.max_strain);
}

/// Most a smooth shoulder line may dip below its neck-to-shoulder chord (m;
/// the capsule form's shirt dips 7.8 to 9.7 mm in every plane).
const SMOOTH_DIP: f32 = 0.002;
/// Most it may rise again after falling, neck to shoulder top (m).
const SMOOTH_RISE: f32 = 0.001;
/// Largest turn between 1 cm steps (degrees; cloth wrinkles turn 15 to 35).
const SMOOTH_TURN_DEG: f32 = 40.0;
