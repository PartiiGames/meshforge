//! A soft crown sewn from six flat gores (`examples/support/crown.rs`,
//! `sew_panels`) at rest at its pattern (`ClothSim::with_rest`,
//! `ClothRest::from_panels`: pattern lengths, flat inside every panel)
//! against at rest in its start shape (`ClothSim::new`): on a head form it
//! fills out, and off the head, at a soft bending, it gives way under its
//! own weight where the start-shape rest holds the dome up. Release only (a 1.6k-vertex crown,
//! 360 frames per run).

#[path = "../examples/support/crown.rs"]
mod crown;

use meshforge::ops::cloth::{fabric_preset, ClothCollider, ClothRest, ClothSim, RestPanels};
use meshforge::{Mesh, Point3};

struct Run {
    on: f32,
    gap_mean: f32,
    contact: f32,
    off_crown: f32,
    off_top: f32,
}

fn run(c: &crown::Crown, pattern: bool) -> Run {
    let head = crown::head(c, 0.95 * c.radius as f32);
    let head_col = ClothCollider::new(&head).unwrap();
    let mut slab = Mesh::cube(1.0);
    for q in slab.positions_mut() {
        *q = [q[0], q[1] * 0.1 - 0.05, q[2]];
    }
    let table = ClothCollider::new(&slab).unwrap();
    let mut opts = fabric_preset("twill").unwrap().options();
    opts.thickness = 0.002;
    // A soft twill (the preset bends at 2e-5 N·m).
    opts.bend = 1.2e-5;
    let rest = pattern.then(|| ClothRest::from_panels(RestPanels::from_sewn(&c.sewn)));
    let mk = |m: &Mesh, pins: &[u32]| match &rest {
        Some(r) => ClothSim::with_rest(m, r, pins, &opts).unwrap(),
        None => ClothSim::new(m, pins, &opts).unwrap(),
    };
    // On the head, the band held.
    let mut sim = mk(&c.mesh, &c.band);
    for _ in 0..120 {
        sim.step_frame(&[&head_col]).unwrap();
    }
    let on: Vec<Point3> = sim.positions().to_vec();
    let (rr, top) = (c.radius as f32 - 0.003, 0.95 * c.radius as f32);
    let gaps: Vec<f32> = on
        .iter()
        .enumerate()
        .filter(|(v, p)| c.band.binary_search(&(*v as u32)).is_err() && p[1] >= 0.01)
        .map(|(_, p)| {
            let r = ((p[0] / rr).powi(2) + (p[1] / top).powi(2) + (p[2] / rr).powi(2)).sqrt();
            let d = ((p[0] - p[0] / r).powi(2) + (p[1] - p[1] / r).powi(2) + (p[2] - p[2] / r).powi(2)).sqrt();
            if r >= 1.0 { d } else { -d }
        })
        .collect();
    // Off the head: set on a table 4 degrees tilted, nothing held.
    let t = 4f32.to_radians();
    let mut put: Vec<Point3> = on.iter().map(|p| [p[0], t.cos() * p[1] - t.sin() * p[2], t.sin() * p[1] + t.cos() * p[2]]).collect();
    let low = put.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
    for p in &mut put {
        p[1] += opts.thickness + 0.001 - low;
    }
    let mut m = c.mesh.clone();
    m.positions_mut().copy_from_slice(&put);
    let mut sim = mk(&m, &[]);
    for _ in 0..240 {
        sim.step_frame(&[&table]).unwrap();
    }
    let off = sim.positions();
    Run {
        on: crown::top_height(c, &on),
        gap_mean: gaps.iter().sum::<f32>() / gaps.len() as f32,
        contact: gaps.iter().filter(|&&d| d < 0.006).count() as f32 / gaps.len() as f32,
        off_crown: crown::crown_height(c, off),
        off_top: crown::top_height(c, off),
    }
}

#[test]
#[cfg_attr(debug_assertions, ignore = "release only (a 1.6k-vertex crown, 360 frames per run)")]
fn a_soft_crown_at_its_pattern_fills_the_head_and_no_longer_holds_its_start_shape_off_it() {
    let c = crown::crown(0.58, 0.095, 6, 0.006);
    let start = run(&c, false);
    let pat = run(&c, true);
    eprintln!(
        "start: on {:.4} gap {:.2} mm contact {:.3} off crown {:.4} top {:.4}",
        start.on, start.gap_mean * 1e3, start.contact, start.off_crown, start.off_top
    );
    eprintln!(
        "pattern: on {:.4} gap {:.2} mm contact {:.3} off crown {:.4} top {:.4}",
        pat.on, pat.gap_mean * 1e3, pat.contact, pat.off_crown, pat.off_top
    );
    // On the head: the pattern rest touches and sits closer (mean gap).
    assert!(pat.contact > 0.95 && pat.gap_mean < start.gap_mean, "on head: pattern {:.3} / {:.2} mm, start {:.3} / {:.2} mm", pat.contact, pat.gap_mean * 1e3, start.contact, start.gap_mean * 1e3);
    // Off it, at this soft bending: the start-shape rest holds the dome (it
    // rests in that shape), the pattern rest gives way (the crown point
    // falls in: a bistable shell; set down 4 degrees tilted it stood within
    // 2 % from bend 1.5e-5 up and fell in below).
    assert!(start.off_top > 0.95 * start.on, "start rest: {} -> {}", start.on, start.off_top);
    assert!(pat.off_crown < 0.5 * pat.on, "pattern rest: crown point {} -> {}", pat.on, pat.off_crown);
}
