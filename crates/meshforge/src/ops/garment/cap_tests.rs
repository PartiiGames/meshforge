use super::*;
use crate::ops::garment::{edge_report, sew_panels};

fn small(panels: CapPanels, structured: bool) -> CapParams {
    let base = if structured { CapParams::default() } else { CapParams::soft() };
    CapParams { panels, target_vertices: 1500, ..base }
}

#[test]
fn six_panel_pattern_has_the_drafted_sizes() {
    let p = CapParams::default();
    let pat = cap_pattern(&p).unwrap();
    assert_eq!(pat.panels.len(), 6);
    assert_eq!(pat.front, vec![true, true, false, false, false, false]);
    let c = p.circumference as f64;
    let r = c / (2.0 * PI);
    let prof = Profile::new(r, p.crown_height as f64);
    for panel in &pat.panels {
        // The band is a sixth of the head, the tip on the centre line at
        // the profile's arc length, the sides as long as each other.
        assert!((edge_length(&panel.edges[0].segs) - c / 6.0).abs() < 1e-12);
        let (l, rt) = (edge_length(&panel.edges[2].segs), edge_length(&panel.edges[1].segs));
        assert!((l - rt).abs() < 1e-12, "{l} {rt}");
        // Sides about 2.7 % longer than the profile, the centre (the tip's
        // height) a little shorter.
        assert!(rt / prof.length() > 1.02 && rt / prof.length() < 1.035, "{rt} {}", prof.length());
        let Seg::Cubic(_, _, c2, tip) = *panel.edges[1].segs.last().unwrap() else { panic!() };
        assert_eq!(tip[0], 0.0);
        assert!(tip[1] < prof.length() && tip[1] > 0.95 * prof.length(), "{tip:?}");
        // The tip's angle: half of it is atan((α/2) / ((1 + sqrt(1 - (α/2)²)) / 2)),
        // 59.0° in all for 60° panels.
        let half = libm::atan2(c2[0] - tip[0], tip[1] - c2[1]);
        let a2 = PI / 6.0;
        let want = libm::atan(a2 / ((1.0 + (1.0 - a2 * a2).sqrt()) / 2.0));
        assert!((half - want).abs() < 1e-9, "{half} {want}");
        assert!((2.0 * half.to_degrees() - 59.0).abs() < 0.05);
    }
    // A little less cloth than the dome (the centre is short).
    let area: f64 = pat
        .panels
        .iter()
        .map(|p| {
            let poly: Vec<[f64; 2]> = p
                .edges
                .iter()
                .flat_map(|e| {
                    let s = sample(&e.segs, 2000);
                    s[..s.len() - 1].to_vec()
                })
                .collect();
            mesh2d::signed_area(&poly)
        })
        .sum();
    assert!(area < prof.area() && area > 0.96 * prof.area(), "{area} {}", prof.area());
}

#[test]
fn cut_lines_are_the_allowance_outside() {
    for panels in [CapPanels::Five, CapPanels::Six] {
        let pat = cap_pattern(&CapParams { panels, seam_allowance: 0.012, ..Default::default() }).unwrap();
        let cuts = pat.cut_lines();
        assert_eq!(cuts.len(), pat.panels.len());
        for (p, cut) in pat.panels.iter().zip(&cuts) {
            let seam: Vec<[f64; 2]> = p
                .edges
                .iter()
                .flat_map(|e| {
                    let s = sample(&e.segs, 400);
                    s[..s.len() - 1].to_vec()
                })
                .collect();
            assert!(mesh2d::signed_area(cut) > mesh2d::signed_area(&seam));
            // Every cut point is at least the allowance from the seam line
            // (less a little for the sampling), and the bottom 1.2 cm below.
            for q in cut {
                let d = (0..seam.len())
                    .map(|i| mesh2d::seg_dist(*q, seam[i], seam[(i + 1) % seam.len()]))
                    .fold(f64::INFINITY, f64::min);
                assert!(d > 0.012 - 2e-4, "{q:?} {d}");
                assert!(d < 0.025, "{q:?} {d}");
            }
            assert!(cut.iter().any(|q| (q[1] + 0.012).abs() < 1e-5));
        }
        let none = cap_pattern(&CapParams { panels, seam_allowance: 0.0, ..Default::default() }).unwrap().cut_lines();
        assert!(none[0].iter().all(|q| q[1] >= -1e-12));
    }
}

#[test]
fn cap_cut_lines_are_simple_across_crown_heights() {
    for panels in [CapPanels::Five, CapPanels::Six] {
        for ratio in [0.3, 0.33, 0.5, 1.0, 1.246, 1.5, 2.0, 2.5] {
            for seam_allowance in [0.0, 0.01, 0.012, 0.03] {
                let circumference = 0.64;
                let crown_height = ratio * (circumference / std::f32::consts::TAU);
                let p = CapParams { panels, circumference, crown_height, seam_allowance, ..Default::default() };
                let pat = cap_pattern(&p).unwrap();
                let band: f64 = pat.panels.iter().flat_map(|p| &p.edges)
                    .filter(|e| e.finish == Finish::Hem).map(|e| edge_length(&e.segs)).sum();
                assert!((band - circumference as f64).abs() < 1e-12);
                for (panel, line) in pat.panels.iter().zip(pat.cut_lines()) {
                    assert_eq!(mesh2d::outline_fault(&line), None, "{} {ratio} {seam_allowance}", panel.name);
                }
            }
        }
    }
}

#[test]
fn sewn_cap_is_manifold_one_band_loop_crown_point_welded() {
    let pat = cap_pattern(&CapParams::default()).unwrap();
    let s = sew_panels(&pat.panels, &pat.seams, 0.006).unwrap();
    let (boundary, nonman) = edge_report(&s.triangles);
    assert_eq!(nonman, 0);
    let (order, band) = band_loop(&pat, &s).unwrap();
    assert_eq!(order.len(), 6);
    assert_eq!(boundary, band.len(), "the band is the only open edge");
    // All six tips are one vertex.
    let tips: Vec<u32> = (0..6)
        .map(|pi| {
            let e = &s.edge_points[pi][1];
            s.panel_vertex[pi][*e.last().unwrap() as usize]
        })
        .collect();
    assert!(tips.iter().all(|&t| t == tips[0]), "{tips:?}");
    // Euler characteristic of a disc: V - E + F = 1.
    let e = crate::ops::garment::edge_counts(&s.triangles).len();
    assert_eq!(s.vertex_count as i64 - e as i64 + s.triangles.len() as i64, 1);
}

fn check_cap(c: &Cap, circumference: f64, crown: Option<f64>, seam_tol: f32, p95: f32) {
    let m = &c.measure;
    let (boundary, nonman) = edge_report(&c.triangles);
    assert_eq!(nonman, 0);
    assert_eq!(boundary, c.band.len());
    assert!(c.positions.iter().flatten().all(|v| v.is_finite()));
    assert!((m.pattern_circumference as f64 / circumference - 1.0).abs() < 1e-6, "{m:?}");
    // The finished band within 0.5 % of the pattern's (hatlab's size
    // target; measured -0.01 % on every drafted variant at 3,000 vertices).
    assert!((m.circumference as f64 / circumference - 1.0).abs() < 0.005, "{m:?}");
    if let Some(h) = crown {
        // The block a little lower than asked (less cloth than the dome),
        // the sewn crown point within 3 % of it.
        assert!(m.block_height as f64 > 0.95 * h && (m.block_height as f64) < h, "{m:?}");
        assert!((m.crown_height as f64 / h - 1.0).abs() < 0.03, "{m:?}");
    }
    // Over the head everywhere, and never lower than its top.
    assert!(m.crown_height > m.head_top, "{m:?}");
    for q in &c.positions {
        let d = c.head.distance([q[0] as f64, q[1] as f64, q[2] as f64]);
        assert!(d > 0.0, "{q:?} {d}");
    }
    // The stand-off at every height below the head's top, at least the
    // cloth's clearance less a little.
    assert_eq!(m.stand_off.len(), 4, "{m:?}");
    assert!(m.stand_off.iter().all(|q| q[1] > 0.002), "{m:?}");
    // Sewn at most 5 % long, short
    // by at most `seam_tol`: the
    // smoothed crown is held a little shorter than its pattern (see
    // `CapMeasure::p95_compression`), the seams with it.
    for s in &m.seams {
        assert!((s.flat_a / s.flat_b - 1.0).abs() < 1e-3, "{s:?}");
        assert!(s.sewn / s.flat_a < 1.05 && s.sewn / s.flat_a > 1.0 - seam_tol, "{s:?}");
        // Short by no more than the crown's compression, give or take.
        assert!(1.0 - s.sewn / s.flat_a <= m.p95_compression + 0.03, "{s:?} {}", m.p95_compression);
    }
    assert!(m.p95_strain < p95, "{m:?}");
    assert_eq!(c.block.is_some(), c.structured);
}

#[test]
fn structured_six_panel_cap_measures_like_its_pattern() {
    let p = small(CapPanels::Six, true);
    let c = cap(&p).unwrap();
    check_cap(&c, 0.58, Some(0.115), 0.12, 0.18);
    assert!((c.positions.len() as f64 / 1500.0 - 1.0).abs() < 0.05);
    assert!(c.front_vertex.iter().any(|&f| f));
    // The band is the ring: on y = 0 at the band's radius.
    for &v in &c.band {
        let q = c.positions[v as usize];
        assert!(q[1].abs() < 1e-6 && ((q[0] * q[0] + q[2] * q[2]).sqrt() - c.band_radius).abs() < 1e-5, "{q:?}");
    }
    // Front panels face +Z.
    let fz: f32 = c.positions.iter().zip(&c.front_vertex).filter(|x| *x.1).map(|x| x.0[2]).sum();
    assert!(fz > 0.0);
    let o = c.cloth_options();
    assert_eq!(o.shape_stiffness.len(), c.positions.len());
    o.validate().unwrap();
}

/// Structured: the blocked front stands off the forehead. Soft: on the
/// head, a small stand-off, lower; both smooth.
#[test]
fn structured_stands_off_and_soft_follows_the_head() {
    let st = cap(&small(CapPanels::Six, true)).unwrap();
    let soft = cap(&small(CapPanels::Six, false)).unwrap();
    let (a, b) = (&st.measure, &soft.measure);
    check_cap(&soft, 0.58, None, 0.08, 0.13);
    // Soft: on the head, so its crown is the head's top and the cloth, under
    // the draft's height.
    assert!(b.crown_height > b.head_top + 0.002 && b.crown_height < SOFT_CROWN_HEIGHT, "{b:?}");
    assert!(soft.cloth_options().bend_scale.is_empty());
    let top = |m: &CapMeasure| m.stand_off.last().unwrap()[1];
    // At 1,500 vertices 27 and 11 mm at 74 mm up (26 and 7 at 3,000).
    assert!(top(a) > 0.02 && top(b) < 0.015, "{a:?} {b:?}");
    assert!(a.stand_off.iter().zip(&b.stand_off).all(|(x, y)| x[1] > y[1]), "{a:?} {b:?}");
    assert!(b.crown_height < a.crown_height - 0.015);
    assert!(b.head_contact > 0.85 && a.head_contact < 0.5, "{a:?} {b:?}");
    assert!(b.head_gap_mean < 0.005 && b.head_gap_max < 0.01, "{b:?}");
    // Ripple, at 1,500 vertices (at 3,000: 1.9 mm structured, where the
    // back meets the blocked front, and 1.1 mm soft).
    assert!(a.ripple_max < 0.004, "{}", a.ripple_max);
    assert!(b.ripple_max < 0.0035, "{}", b.ripple_max);
}

/// Off the head, on a table: both keep their shape (structured within a
/// few %; soft too, for now: its bending rest is the shape on the head, see
/// the module docs), neither crumples, nothing goes through the table, and
/// the settled cap is put back facing +Z. At 1,500 vertices (3,000:
/// structured 1.6 % crown loss, soft 2.0 %).
#[test]
fn off_the_head_both_keep_their_shape() {
    let st = cap(&small(CapPanels::Six, true)).unwrap();
    let soft = cap(&small(CapPanels::Six, false)).unwrap();
    let a = st.off_head(&st.cloth_options(), OFF_HEAD_FRAMES).unwrap();
    let b = soft.off_head(&soft.cloth_options(), OFF_HEAD_FRAMES).unwrap();
    let show = |o: &CapOffHead| format!("loss {} ripple {} {} strain {} stand-off {:?}", o.crown_loss, o.ripple_max, o.ripple_sign_changes, o.p95_strain, o.stand_off_loss);
    for (c, o) in [(&st, &a), (&soft, &b)] {
        assert!(o.crown_loss.abs() < 0.05, "{}", show(o));
        assert!(o.stand_off_loss.iter().all(|q| q[1].abs() < 0.006), "{}", show(o));
        assert!(o.ripple_max < 0.002, "{}", show(o));
        assert!(o.positions.iter().all(|q| q[1] > -0.004), "{}", show(o));
        let fz: f32 = o.positions.iter().zip(&c.front_vertex).filter(|x| *x.1).map(|x| x.0[2]).sum::<f32>();
        let fx: f32 = o.positions.iter().zip(&c.front_vertex).filter(|x| *x.1).map(|x| x.0[0]).sum::<f32>();
        assert!(fz > 5.0 * fx.abs(), "{fz} {fx}");
    }
}

#[test]
fn five_panel_caps() {
    let five = cap(&CapParams { circumference: 0.6, crown_height: 0.1, ..small(CapPanels::Five, true) }).unwrap();
    assert_eq!(five.pattern.panels.len(), 5);
    check_cap(&five, 0.6, None, 0.12, 0.22);
    assert!((five.measure.crown_height / 0.1 - 1.0).abs() < 0.035);
    assert!((0.095..0.1).contains(&five.measure.block_height));
    assert!(five.measure.seam_turn_max < SEAM_TURN_WARNING as f32);
}

#[test]
fn shallow_front_stays_close_to_the_forehead() {
    // The head is taller than the requested crown. Check the gap at
    // the lower forehead where the cap still fits the form.
    let p = CapParams { crown_height: 0.03, ..small(CapPanels::Five, true) };
    let c = cap(&p).unwrap();
    let gaps = &c.measure.stand_off;
    assert!(gaps.len() >= 2);
    assert!(gaps[..2].iter().all(|q| (0.0025..0.004).contains(&q[1])), "{gaps:?}");
}

#[test]
fn five_panel_dart_preserves_the_band_and_centre_length() {
    for crown_height in [0.03, 0.095, 0.115, 0.22] {
        let p = CapParams { panels: CapPanels::Five, crown_height, ..Default::default() };
        let pat = cap_pattern(&p).unwrap();
        assert!(pat.check_seams(true).unwrap().is_empty());
        let band: f64 = pat.panels.iter().flat_map(|p| &p.edges)
            .filter(|e| e.finish == Finish::Hem).map(|e| edge_length(&e.segs)).sum();
        assert!((band - p.circumference as f64).abs() < 1e-12);
        let edges = &pat.panels[0].edges;
        assert!((edge_length(&edges[0].segs) + edge_length(&edges[5].segs) - band / 3.0).abs() < 1e-12);
        // Both Bézier tangents are horizontal. Also bound the turn
        // seen by sewing with roughly 6 mm between samples.
        let Seg::Cubic(_, r, _, _) = edges[0].segs[0] else { panic!() };
        let Seg::Cubic(_, _, l, _) = edges[5].segs[0] else { panic!() };
        assert!(l[0] < 0.0 && r[0] > 0.0 && l[1] == 0.0 && r[1] == 0.0);
        let q = sample(&edges[0].segs, 16)[1];
        assert!(2.0 * q[1].atan2(q[0]).abs().to_degrees() < 5.0);
        assert_eq!(pat.seams.last().unwrap(), &Seam { a: (0, 2), b: (0, 3) });
        let apex = edges[3].segs[0].start();
        let tip = edges[2].segs[0].start();
        assert!(apex[0] == 0.0 && apex[1] > 0.0 && tip[0] > 0.0 && tip[1] > apex[1]);
        let centre = apex[1] + edge_length(&edges[2].segs);
        assert!((centre - edge_length(&pat.panels[1].edges[1].segs)).abs() < 1e-5);
    }
}

#[test]
fn five_panel_positions_are_deterministic() {
    let p = small(CapPanels::Five, true);
    let a = cap(&p).unwrap();
    let b = cap(&p).unwrap();
    assert_eq!(a.positions, b.positions);
    assert_eq!(a.triangles, b.triangles);
    assert_eq!(a.measure.pattern_circumference, p.circumference);
    assert!((a.measure.crown_height / p.crown_height - 1.0).abs() < 0.035);
    assert!((0.95..1.0).contains(&(a.measure.block_height / p.crown_height)));
    let s = &a.sewn;
    let tip = |pi: usize, ei: usize| s.panel_vertex[pi][*s.edge_points[pi][ei].last().unwrap() as usize];
    assert_eq!(tip(0, 1), tip(0, 3));
    assert!((1..5).all(|i| tip(i, 1) == tip(0, 1)));
    // The smooth hem and 25% dart change the five-panel triangulation and sewn positions.
    let bits: Vec<_> = a.positions.iter().flat_map(|q| q.map(f32::to_bits)).collect();
    assert_eq!(format!("{:016x}", fnv_bits(&bits)), "98a177c9b5332bed");
}

#[test]
fn same_params_same_bits() {
    let p = small(CapPanels::Six, true);
    let (a, b) = (cap(&p).unwrap(), cap(&p).unwrap());
    let bits = |c: &Cap| c.positions.iter().flat_map(|q| q.map(f32::to_bits)).collect::<Vec<u32>>();
    assert_eq!(bits(&a), bits(&b));
    assert_eq!(a.triangles, b.triangles);
    assert_eq!(a.measure, b.measure);
    if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for w in bits(&a) {
            for b in w.to_le_bytes() {
                h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
            }
        }
        println!("CAP_HASH {h:016x}");
    }
    assert_eq!(format!("{:016x}", fnv_bits(&bits(&a))), CAP_HASH);
}

fn fnv_bits(w: &[u32]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in w {
        for b in x.to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}

/// The 1,500-vertex structured cap's position hash (native; the command's
/// cap is pinned in wasm too: `cap_positions_hash_is_pinned`).
const CAP_HASH: &str = "36cccc4881556a9a";

/// A custom pattern of straight-line outlines (the way user panels come
/// in): the built-in six panels flattened to polylines and renamed.
#[test]
fn a_custom_polyline_pattern_drops_in() {
    let base = cap_pattern(&CapParams::default()).unwrap();
    let panels: Vec<Panel> = base
        .panels
        .iter()
        .enumerate()
        .map(|(i, p)| Panel {
            name: format!("p{i}"),
            edges: p
                .edges
                .iter()
                .map(|e| {
                    let pts = sample(&e.segs, 24);
                    PanelEdge {
                        name: e.name.clone(),
                        segs: pts.windows(2).map(|w| Seg::Line(w[0], w[1])).collect(),
                        finish: e.finish,
                    }
                })
                .collect(),
        })
        .collect();
    let pat = CapPattern::new(panels, base.seams.clone(), vec![true, true, false, false, false, false], 0.01);
    let c = cap_from_pattern(&pat, true, 1200).unwrap();
    check_cap(&c, 0.58, None, 0.12, 0.18);
    // The same block as the drafted cap's, less a little where chords cut
    // the curved sides.
    assert!(c.measure.block_height > 0.105 && c.measure.block_height < 0.113, "{:?}", c.measure);
}

/// A seam 3 % off is sewn with a warning, refused when strict.
#[test]
fn seam_length_mismatch_is_reported() {
    let mut pat = cap_pattern(&CapParams::default()).unwrap();
    assert!(pat.seam_mismatches().unwrap().is_empty());
    assert_eq!(pat.check_seams(true).unwrap(), Vec::<String>::new());
    // Stretch side_r 3 % taller: its two seams mismatch.
    for e in &mut pat.panels[2].edges {
        for s in &mut e.segs {
            let f = |q: [f64; 2]| [q[0], q[1] * 1.03];
            *s = match *s {
                Seg::Line(a, b) => Seg::Line(f(a), f(b)),
                Seg::Cubic(a, b, c, d) => Seg::Cubic(f(a), f(b), f(c), f(d)),
            };
        }
    }
    let w = pat.seam_mismatches().unwrap();
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(w[0].contains("front_r.right+side_r.left"), "{w:?}");
    match pat.check_seams(true) {
        Err(GarmentError::BadOption(f, why)) => {
            assert_eq!(f, "strict_seams");
            assert!(why.contains("side_r.right+back_r.left"), "{why}");
        }
        other => panic!("{other:?}"),
    }
    let c = cap_from_pattern(&pat, true, 1000).unwrap();
    let seam_w: Vec<String> = c.warnings.iter().filter(|w| w.contains("% apart")).cloned().collect();
    assert_eq!(seam_w, w);
}

#[test]
fn bad_input_is_refused() {
    for (p, field) in [
        (CapParams { circumference: 0.1, ..Default::default() }, "circumference"),
        (CapParams { crown_height: f32::NAN, ..Default::default() }, "crown_height"),
        (CapParams { crown_height: 0.25, circumference: 0.4, ..Default::default() }, "crown_height"),
        (CapParams { seam_allowance: 0.05, ..Default::default() }, "seam_allowance"),
        (CapParams { target_vertices: 100, ..Default::default() }, "target_vertices"),
    ] {
        match cap(&p) {
            Err(GarmentError::BadOption(f, _)) => assert_eq!(f, field),
            other => panic!("{p:?}: {other:?}"),
        }
    }
    // A panel sewn to nothing: a second open loop.
    let mut pat = cap_pattern(&CapParams::default()).unwrap();
    pat.panels.push(pat.panels[0].clone());
    pat.front.push(false);
    let e = cap_from_pattern(&pat, false, 1000).unwrap_err();
    assert!(e.to_string().contains("one loop"), "{e}");
    // Front flags must match the panels.
    let mut pat = cap_pattern(&CapParams::default()).unwrap();
    pat.front.pop();
    assert!(matches!(cap_from_pattern(&pat, false, 1000), Err(GarmentError::BadPattern(_))));
    // Too little cloth for the band.
    let mut pat = cap_pattern(&CapParams { crown_height: 0.04, ..Default::default() }).unwrap();
    for p in &mut pat.panels {
        for e in &mut p.edges {
            for s in &mut e.segs {
                let f = |q: [f64; 2]| [q[0], q[1] * 0.3];
                *s = match *s {
                    Seg::Line(a, b) => Seg::Line(f(a), f(b)),
                    Seg::Cubic(a, b, c, d) => Seg::Cubic(f(a), f(b), f(c), f(d)),
                };
            }
        }
    }
    let e = cap_from_pattern(&pat, false, 1000).unwrap_err();
    assert!(e.to_string().contains("area"), "{e}");
    // Far too much cloth for the band: refused before sewing.
    let mut pat = cap_pattern(&CapParams::default()).unwrap();
    for p in &mut pat.panels {
        for e in &mut p.edges {
            for s in &mut e.segs {
                let f = |q: [f64; 2]| [q[0], q[1] * 8.0];
                *s = match *s {
                    Seg::Line(a, b) => Seg::Line(f(a), f(b)),
                    Seg::Cubic(a, b, c, d) => Seg::Cubic(f(a), f(b), f(c), f(d)),
                };
            }
        }
    }
    let e = cap_from_pattern(&pat, false, 1000).unwrap_err();
    assert!(e.to_string().contains("more than a crown"), "{e}");
    // Malformed patterns are refused, not panicked on: a seam naming a
    // missing edge, an empty edge.
    let mut pat = cap_pattern(&CapParams::default()).unwrap();
    pat.seams[0].b = (9, 1);
    assert!(matches!(cap_from_pattern(&pat, false, 1000), Err(GarmentError::BadPattern(ref w)) if w.contains("missing edge")));
    assert!(matches!(pat.seam_mismatches(), Err(GarmentError::BadPattern(_))));
    assert!(matches!(pat.check_seams(true), Err(GarmentError::BadPattern(_))));
    let mut pat = cap_pattern(&CapParams::default()).unwrap();
    pat.panels[2].edges[1].segs.clear();
    assert!(matches!(cap_from_pattern(&pat, false, 1000), Err(GarmentError::BadPattern(ref w)) if w.contains("empty edge")));
    assert!(matches!(pat.seam_mismatches(), Err(GarmentError::BadPattern(_))));
    // Structured with no front panel: made, with a warning.
    let mut pat = cap_pattern(&CapParams { target_vertices: 800, ..Default::default() }).unwrap();
    pat.front = vec![false; pat.panels.len()];
    let c = cap_from_pattern(&pat, true, 800).unwrap();
    assert!(c.warnings.iter().any(|w| w.contains("no panel is marked front")), "{:?}", c.warnings);
}

/// The seam lines' largest turn and the roughness on and off them, at
/// 3,000 vertices (the default). Before the shaped crown was smoothed
/// (the relaxation is length-only, so spare cloth folded into a sawtooth
/// along the seams) the six-panel caps turned 50° (structured) and 70°
/// (soft) between 4.5 mm segments, with 0.63 and 0.93 mm roughness on the
/// seams against 0.20 and 0.65 off them.
#[test]
fn six_panel_seams_are_smooth() {
    let s = cap(&CapParams::default()).unwrap();
    let f = cap(&CapParams::soft()).unwrap();
    for (c, turn) in [
        // Structured: about 30° measured, at one kink on the centre back
        // seam where the panels put back on the head meet the blocked
        // front's (8° with the back left blocked, but then the back stands
        // off the head: see `structured_back_follows_the_head`).
        (&s, 35.0),
        // Soft: 22° measured.
        (&f, 30.0),
    ] {
        let m = &c.measure;
        assert!(m.seam_turn_max < turn, "{m:?}");
        // On the seams no rougher than twice the rest (1.9 and 1.2
        // measured; 3.1 and 1.4 before).
        assert!(m.roughness_seam < 2.0 * m.roughness_off_seam, "{m:?}");
        assert!(m.roughness_seam < 0.4e-3, "{m:?}");
    }
    // The smoothing's price, until the solver's rest is apart from its
    // start: the crown is held shorter than its pattern (soft 10 %
    // measured), and says so.
    assert!(f.measure.p95_compression < 0.12, "{:?}", f.measure);
    for c in [&s, &f] {
        assert!(!c.warnings.iter().any(|w| w.contains(" turns ")), "{:?}", c.warnings);
        assert!(c.measure.p95_compression > COMPRESSION_WARNING as f32, "{:?}", c.measure);
        assert!(c.warnings.iter().any(|w| w.contains("95 % of its edges are at most")), "{:?}", c.warnings);
    }
}

#[test]
fn five_panel_seams_are_smooth() {
    for p in [CapParams { panels: CapPanels::Five, ..Default::default() }, CapParams { panels: CapPanels::Five, ..CapParams::soft() }] {
        let c = cap(&p).unwrap();
        // Check the outer front seams and the dart more tightly.
        let limit = if p.structured { 35.0 } else { 30.0 };
        assert!(c.measure.seam_turn_max < limit, "{:?}", c.measure);
        let xs: Vec<_> = c.positions.iter().map(|q| q.map(f64::from)).collect();
        let front: Vec<Vec<u32>> = c.pattern.seams.iter()
            .filter(|s| s.a.0 == 0 || s.b.0 == 0)
            .map(|s| c.sewn.edge_points[s.a.0][s.a.1].iter().map(|&l| c.sewn.panel_vertex[s.a.0][l as usize]).collect())
            .collect();
        assert_eq!(front.len(), 3);
        assert!(seam_turn(&xs, &front) < 25.0);
        // Measured 2.2% low structured and 4.5% low soft on the head.
        let tolerance = if p.structured { 0.035 } else { 0.05 };
        assert!((c.measure.crown_height / p.crown_height - 1.0).abs() < tolerance);
        assert!((0.95..1.0).contains(&(c.measure.block_height / p.crown_height)));
    }
}

/// Only a structured cap's stiffened front holds the blocked shape: the
/// other panels are on the head, as a soft cap's are (68 % within 6 mm
/// measured at 3,000 vertices, 47 % at 1,500; 8 % when they kept the
/// blocked shape).
#[test]
fn structured_back_follows_the_head() {
    let s = cap(&CapParams { target_vertices: 1500, ..Default::default() }).unwrap();
    let m = |c: &Cap| (c.measure.back_head_contact, c.measure.back_head_gap_mean, c.measure.head_contact);
    assert!(s.measure.back_head_contact > 0.4, "{:?}", m(&s));
    assert!(s.measure.back_head_gap_mean < 0.009, "{:?}", m(&s));
    let f = cap(&CapParams { target_vertices: 1500, ..CapParams::soft() }).unwrap();
    assert!(f.measure.back_head_contact > 0.9, "{:?}", m(&f));
}
