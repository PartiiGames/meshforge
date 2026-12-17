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
//!   drape on hero-man; the shoulder line from the neckline over the
//!   shoulder and down the sleeve has no dip below the neck-to-shoulder
//!   chord and no sharp turn, nothing pokes through, strain stays low.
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
        assert!((0.2..0.45).contains(&m.arm_girth), "{name} arm {}", m.arm_girth);
        assert!((0.28..0.5).contains(&m.shoulder_width), "{name} shoulders {}", m.shoulder_width);
        let col = ClothCollider::from_triangles(b.positions.clone(), b.triangles.clone()).unwrap();
        let (g, _, lift) = place_on_body(&b, &m, &col, 2000, 40.0).unwrap();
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
    let (g, _, _) = place_on_body(&b, &m, &col, 6000, 40.0).unwrap();
    let d = DrapeOptions::default();
    let start = g.positions.clone();
    let dr = drape(&g, &start, &[&col], &d).unwrap();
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
        assert!(p.shirt.dip < SMOOTH_DIP, "dip {} mm", p.shirt.dip * 1e3);
        assert!(p.shirt.dip_rise < SMOOTH_DIP, "dip-then-rise {} mm", p.shirt.dip_rise * 1e3);
        assert!(p.shirt.max_turn_deg < SMOOTH_TURN_DEG, "turn {} deg", p.shirt.max_turn_deg);
    }
    eprintln!("report {:?} poke {} crossings {}", dr.report.max_strain, dr.poke_through, dr.crossings);
    assert_eq!(dr.poke_through, 0);
    assert!(dr.report.max_strain < 0.3, "max strain {}", dr.report.max_strain);
}

/// Most a smooth shoulder line may dip below its neck-to-shoulder chord (m).
const SMOOTH_DIP: f32 = 0.002;
/// Largest turn between 1 cm steps of a smooth shoulder line (degrees).
const SMOOTH_TURN_DEG: f32 = 30.0;
