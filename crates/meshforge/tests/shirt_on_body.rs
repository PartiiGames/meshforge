//! A T-shirt on a real body: hlab's rc7.1 sample wearers in `testdata/hlab/`
//! (`scripts/fetch-hlab-samples.sh`; skinned, mixamo rig, the skin cut
//! away under their own clothes, so the collider is the dressed surface).
//! Every test skips (passes, saying so) when the samples are missing.
//!
//! - `shirt_places_on_hlab_bodies` (debug-fast): the body loads and poses
//!   (arms 40 degrees down), its sizes come out in range, and the shirt
//!   sewn on a capsule of those sizes ends with no point inside the body
//!   after the lift.
//! - `shirt_drapes_smoothly_on_hlab_bodies` (`--ignored`, release): the
//!   full drape on all four samples; in the planes within 2 cm of the
//!   shoulder joint the shoulder line from the neckline over the shoulder
//!   and down the sleeve dips less than 2 mm below the neck-to-shoulder
//!   chord, never rises again after falling (1 mm), turns less than 40
//!   degrees per 1 cm step; at most 5 points poke through, strain below
//!   0.4, fewer than 50 crossing triangle pairs. Every gate of every body
//!   is checked before the test fails, listing all that failed.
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
        let b = load_body(&bytes, &LoadOptions { arm_deg: None, ..LoadOptions::default() }).unwrap();
        // As in the file: hlab's bind is an A-pose, arms 47 to 49 degrees down.
        for k in 0..2 {
            assert!((47.0..49.5).contains(&b.arm_deg_in_file[k]), "{name} arm {k} at {} deg", b.arm_deg_in_file[k]);
        }
        assert!((b.arm_deg - b.arm_deg_in_file[0]).abs() < 0.1, "{name} arms moved: {}", b.arm_deg);
        // Posed to 40 degrees (the default), straight out to the sides.
        let b40 = load_body(&bytes, &LoadOptions::default()).unwrap();
        for k in 0..2 {
            let d = meshforge::math::normalize(meshforge::math::sub(b40.elbows[k], b40.shoulders[k]));
            let deg = libm::asinf(-d[1]).to_degrees();
            assert!((deg - 40.0).abs() < 0.5, "{name} arm {k} at {deg} deg");
            assert!(d[2].abs() < 1e-3, "{name} arm {k} not straight out: {d:?}");
        }
        // hlab's sockets: the shoulder tops sit above and outside the
        // joints, the neck's front socket above them, in front.
        for (k, sock) in ["socket_shoulder_l", "socket_shoulder_r"].iter().enumerate() {
            let s = b.socket(sock).unwrap_or_else(|| panic!("{name}: no {sock}"));
            let j = b.shoulders[k];
            assert!(s[1] > j[1] + 0.02 && s[0].abs() > j[0].abs(), "{name} {sock} {s:?} joint {j:?}");
        }
        let nf = b.socket("socket_neck_front").unwrap();
        assert!(nf[1] > b.shoulders[0][1] + 0.04 && nf[2] > 0.03, "{name} neck front {nf:?}");
        assert!(b.dropped_triangles > 0, "{name}: no hair dropped");
        let m = measure(&b);
        eprintln!("{name}: {m:?}");
        assert!((1.4..2.1).contains(&m.height), "{name} height {}", m.height);
        assert!((0.7..1.4).contains(&m.chest), "{name} chest {}", m.chest);
        assert!(m.waist < m.chest + 0.1, "{name} waist {}", m.waist);
        assert!((0.2..0.4).contains(&m.arm_girth), "{name} arm {}", m.arm_girth);
        assert!((0.28..0.5).contains(&m.shoulder_width), "{name} shoulders {}", m.shoulder_width);
        assert!((0.04..0.1).contains(&m.arm_reach), "{name} arm reach {}", m.arm_reach);
        let m40 = measure(&b40);
        let (g, _, lift) = place_on_body(&b40, &m40, 2000, b40.arm_deg, &PlaceOptions::default()).unwrap();
        eprintln!("{name}: lift {lift:?}");
        assert_eq!(lift.inside_after, 0, "{name}: shirt points left inside the body");
        assert!(g.positions.iter().all(|p| p.iter().all(|c| c.is_finite())));
    }
}

#[test]
#[ignore = "full drape: run in release with --include-ignored"]
fn shirt_drapes_smoothly_on_hlab_bodies() {
    let mut fails = Vec::new();
    for name in BODIES {
        let Some(bytes) = sample(name) else { return };
        let b = load_body(&bytes, &LoadOptions::default()).unwrap();
        let m = measure(&b);
        // The collider: the body with its armpit webs; poke-through is
        // counted against the body alone.
        let raw = ClothCollider::from_triangles(b.positions.clone(), b.triangles.clone()).unwrap();
        let bw = b.with_armpit_webs(&ArmpitWebs::default());
        let col = ClothCollider::from_triangles(bw.positions.clone(), bw.triangles.clone()).unwrap();
        let d = DrapeOptions::default();
        let po = PlaceOptions { grow_from: d.grow_from, ..PlaceOptions::default() };
        let (g, _, _) = place_on_body(&bw, &m, 6000, b.arm_deg, &po).unwrap();
        let start = g.positions.clone();
        let dr = drape(&g, &start, &[&col], Some(&bw), &d).unwrap();
        let (poke, deepest) = pokes(&dr.positions, &raw);
        assert!(dr.self_collision_radius.is_some(), "{name}: self-collision off");
        let mut profs = shoulder_profiles(
            (&dr.positions, &g.triangles),
            (&b.positions, &b.triangles),
            b.shoulders,
            b.arm_deg,
            &[0.0, 0.02, -0.02, 0.04, -0.04],
            0.01,
            body_anchors(&b, &m),
        );
        seam_corners(&mut profs, &dr.positions, &armhole_edges(&g), b.shoulders);
        let mut fail = |what: String| fails.push(format!("{name}: {what}"));
        for p in &profs {
            eprintln!(
                "{name} side {} dz {:+.0} cm: shirt len {:.3} turn {:.1} at seam {:.1} concave {:.1} dip {:.1} mm rise {:.1} mm | body turn {:.1} concave {:.1} dip {:.1} mm",
                p.side,
                p.dz * 100.0,
                p.shirt.length,
                p.shirt.max_turn_deg,
                p.seam_turn_deg,
                p.shirt.max_concave_deg,
                p.shirt.dip * 1e3,
                p.shirt.dip_rise * 1e3,
                p.body.max_turn_deg,
                p.body.max_concave_deg,
                p.body.dip * 1e3
            );
            let at = format!("side {} dz {:+.0} cm", p.side, p.dz * 100.0);
            if p.shirt.length <= 0.15 {
                fail(format!("{at}: outline too short ({:.3} m)", p.shirt.length));
            }
            // Gated across the shoulder (planes within 2 cm of the joint);
            // the outer planes run onto the chest and back, and are reported.
            if p.dz.abs() < 0.03 {
                if p.shirt.dip >= SMOOTH_DIP {
                    fail(format!("{at}: dip {:.2} mm", p.shirt.dip * 1e3));
                }
                if p.shirt.dip_rise >= SMOOTH_RISE {
                    fail(format!("{at}: dip-then-rise {:.2} mm", p.shirt.dip_rise * 1e3));
                }
                if p.shirt.max_turn_deg >= SMOOTH_TURN_DEG {
                    fail(format!("{at}: turn {:.1} deg", p.shirt.max_turn_deg));
                }
                if p.seam.is_none() {
                    fail(format!("{at}: no armhole seam in the plane"));
                }
            }
        }
        eprintln!(
            "{name}: max strain {:.3} poke {poke} (deepest {:.1} mm) crossings {} (start, half, grown, loose, end {:?}; sleeve-sleeve, sleeve-body, body-body {:?})",
            dr.report.max_strain,
            deepest * 1e3,
            dr.crossings,
            dr.crossings_track,
            dr.crossing_panels
        );
        if poke > MAX_POKE {
            fail(format!("poke-through {poke}"));
        }
        if dr.report.max_strain >= MAX_STRAIN {
            fail(format!("max strain {:.3}", dr.report.max_strain));
        }
        if dr.crossings >= MAX_CROSSINGS {
            fail(format!("{} crossing triangle pairs", dr.crossings));
        }
    }
    assert!(fails.is_empty(), "{} gates failed:\n{}", fails.len(), fails.join("\n"));
}

/// hlab's rc7.1 sample wearers.
const BODIES: [&str; 4] = ["hero-man", "hero-woman", "person-1113-00", "person-1113-01"];
/// Most shirt vertices more than 1 mm inside the body (without its webs).
const MAX_POKE: usize = 5;
/// Strain below this (|length / pattern length - 1|, worst edge).
const MAX_STRAIN: f32 = 0.4;
/// Crossing triangle pairs (the shirt through itself) below this.
const MAX_CROSSINGS: usize = 50;
/// Most a smooth shoulder line may dip below its neck-to-shoulder chord (m;
/// the capsule form's shirt dips 7.8 to 9.7 mm in every plane).
const SMOOTH_DIP: f32 = 0.002;
/// Most it may rise again after falling, neck to shoulder top (m).
const SMOOTH_RISE: f32 = 0.001;
/// Largest turn between 1 cm steps anywhere on the outline (degrees): no
/// corner, the arc over the shoulder included.
const SMOOTH_TURN_DEG: f32 = 30.0;
