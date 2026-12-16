//! Stiff cloth looks the same at any mesh density: the structured six-panel
//! cap (examples/cloth_cap.rs, the _stiff clips' settings) at res 18 (2,161
//! vertices) and res 28 (5,146) settles and starts its head turn with no
//! ripples in the back panels, at most 6 % strain, and the front where it
//! was modelled, at both resolutions.
//!
//! Before stiff-res (main 413ef025) res 28 had 11.7 % strain from frame 2
//! on, 5 mm of front droop and 153 back sign changes at the end of the full
//! clip; the full-clip table for res 18 to 40 is in the workspace's
//! bench-runs/HANDOFF-stiff-res.md and is rerun by
//! `cargo run --release --example cloth_cap -- --res R ...`.

#[path = "../examples/support/cap_scene.rs"]
mod cap_scene;
use cap_scene::*;

fn structured(res: usize, frames: usize) -> (CapResult, CapShape) {
    let mut r = CapRun { res, frames, structured: true, front_bend: 20.0, front_stretch: 3.0, shape_front: 1e5, shape_back: 3e4, ..CapRun::default() };
    r.opts.substeps = 8;
    r.opts.stretch_iterations = 2;
    meshforge::ops::cloth::fabric_preset("twill").unwrap().apply(&mut r.opts);
    let res = run_cap(&r);
    let sh = cap_shape(&res);
    (res, sh)
}

#[test]
fn a_stiff_cap_holds_its_shape_at_two_resolutions() {
    // 36 frames of settle and 12 of the head turn.
    let frames = 48;
    let runs: Vec<(usize, CapResult, CapShape)> = [18, 28]
        .into_iter()
        .map(|res| {
            let (r, s) = structured(res, frames);
            eprintln!(
                "res {res}: {} verts, strain {:.4}, back changes {} (worst {}), spaced {} (worst {}), ripple {:.3} mm, droop {:.2} mm, clusters {}",
                r.cap.v.len(), r.max_strain, s.back_changes, s.back_changes_worst, s.back_changes_spaced, s.back_changes_spaced_worst, s.back_res_max, s.front_droop_max, r.clusters
            );
            (res, r, s)
        })
        .collect();
    // Every check at both resolutions, then one assert: a failure names all.
    let mut bad = Vec::new();
    let mut check = |ok: bool, what: String| {
        if !ok {
            bad.push(what);
        }
    };
    for (res, r, s) in &runs {
        check(r.failed.is_none(), format!("res {res}: failed {:?}", r.failed));
        check((r.pen_head, r.pen_bill) == (0, 0), format!("res {res}: penetrations {} {}", r.pen_head, r.pen_bill));
        check(r.max_strain <= 0.06, format!("res {res}: strain {}", r.max_strain));
        // Sign changes at the res-18 line density (comparable across
        // resolutions); the one-edge count only loosely (it counts ever
        // smaller bumps as the mesh gets finer: 5 at res 28 in the full clip).
        check(s.back_changes_spaced_worst <= 2, format!("res {res}: sign changes (res-18 density) {}", s.back_changes_spaced_worst));
        check(s.back_changes_worst <= 10, format!("res {res}: sign changes (one edge) {}", s.back_changes_worst));
        check(s.back_res_max < 0.2, format!("res {res}: ripple {} mm", s.back_res_max));
        check(s.front_droop_max < 1.0, format!("res {res}: droop {} mm", s.front_droop_max));
    }
    // Within a small band of the 2.2k-vertex result.
    let (d0, d1) = (runs[0].2.front_droop_max, runs[1].2.front_droop_max);
    check((d1 - d0).abs() < 0.5, format!("droop {d0} vs {d1} mm"));
    assert!(bad.is_empty(), "{bad:#?}");
}
