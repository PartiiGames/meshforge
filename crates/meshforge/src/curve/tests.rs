use super::mesh::{normal, section_points, MITER_LIMIT};
use super::sample::{cross, d3, dot, f3, len, sub};
use super::*;

fn curve(splines: Vec<Spline>) -> Curve {
    Curve {
        splines,
        ..Curve::default()
    }
}

fn wavy(kind: SplineType) -> Spline {
    let mut s = Spline::new(
        kind,
        &[
            [0.0, 0.0, 0.0],
            [1.0, 2.0, 0.5],
            [3.0, 1.0, 2.0],
            [4.0, -1.0, 1.0],
            [2.0, -2.0, -1.0],
        ],
    );
    s.resolution = 7;
    s
}

fn square(c: f32, r: f32) -> Spline {
    let mut s = Spline::new(
        SplineType::Poly,
        &[
            [c - r, -r, 0.0],
            [c + r, -r, 0.0],
            [c + r, r, 0.0],
            [c - r, r, 0.0],
        ],
    );
    s.cyclic = true;
    s
}

/// Closed, manifold, consistently wound and outward (positive volume).
fn solid(m: &crate::Mesh) -> f64 {
    m.validate().expect("valid");
    assert!(m.boundary_loops().is_empty(), "open edges");
    let mut v = 0.0;
    for f in m.faces() {
        let p: Vec<_> = m.face_vertices(f).map(|v| m.position(v)).collect();
        for k in 1..p.len() - 1 {
            let q = [p[0], p[k], p[k + 1]].map(|q| q.map(|x| x as f64));
            v += dot(q[0], cross(q[1], q[2])) / 6.0;
        }
    }
    assert!(v > 0.0, "volume {v}");
    v
}

#[test]
fn automatic_vector_and_aligned_handles() {
    let mut s = Spline::new(
        SplineType::Bezier,
        &[[0.0; 3], [1.0, 1.0, 0.0], [3.0, 1.0, 0.0]],
    );
    let near = |a: Point3, b: [f64; 3]| {
        assert!(
            len(sub(a.map(|x| x as f64), b)) < 2e-5,
            "{a:?} against {b:?}"
        )
    };
    // Blender 5.0.1's handles for the same points.
    s.points[1].right_type = HandleType::Vector;
    s.update_handles();
    near(s.points[1].left, [0.489902794, 0.788710832, 0.0]);
    near(s.points[1].right, [1.666666746, 1.0, 0.0]);
    s.points[1].left_type = HandleType::Vector;
    s.points[1].right_type = HandleType::Auto;
    s.update_handles();
    near(s.points[1].right, [1.721386432, 1.298807978, 0.0]);
    s.points[1].right_type = HandleType::Aligned;
    s.points[1].right = [1.7, 1.0, 0.0];
    s.update_handles();
    near(s.points[1].left, [0.666666626, 0.666666626, 0.0]);
    near(s.points[1].right, [1.494974732, 1.494974732, 0.0]);
}

/// Next to a near neighbour the handle towards a far one stays short, as
/// Blender 5.0.1's do (a row of bench-blender/auto_handle_fit.py's record).
#[test]
fn automatic_handles_do_not_overshoot_a_near_neighbour() {
    let row: [[f64; 3]; 4] = [
        [
            -0.06902216374874115,
            -0.014594723470509052,
            0.31634166836738586,
        ],
        [2.9030215740203857, -3.947145700454712, 2.726140022277832],
        [
            -0.08412348479032516,
            0.07586060464382172,
            0.056392498314380646,
        ],
        [
            0.4206174314022064,
            -0.3793030083179474,
            -0.28196248412132263,
        ],
    ];
    let mut s = Spline::new(SplineType::Bezier, &[f3(row[0]), [0.0; 3], f3(row[1])]);
    s.update_handles();
    for (h, want) in [(s.points[1].left, row[2]), (s.points[1].right, row[3])] {
        assert!(len(sub(d3(h), want)) < 1e-6, "{h:?} against {want:?}");
    }
    // A neighbour in the same place does not shorten the other side's.
    let mut s = Spline::new(SplineType::Bezier, &[[0.0; 3], [0.0; 3], [1.0, 2.0, 3.0]]);
    s.update_handles();
    let want = [0.39041152596473694, 0.7808230519294739, 1.1712346076965332];
    assert!(len(sub(d3(s.points[1].right), want)) < 1e-6);
}

#[test]
fn frames_are_orthonormal_on_every_kind() {
    for kind in [SplineType::Poly, SplineType::Bezier, SplineType::Nurbs] {
        for cyclic in [false, true] {
            for twist in [TwistMode::Minimum, TwistMode::ZUp, TwistMode::YUp] {
                let mut s = wavy(kind);
                s.cyclic = cyclic;
                s.points[1].tilt_deg = 70.0;
                s.update_handles();
                let p = path(&s, twist, false).unwrap();
                assert_eq!(p.len(), s.samples());
                assert_eq!(p.cyclic, cyclic);
                for i in 0..p.len() {
                    let (t, l, u) = (p.tangents[i], p.left[i], p.up[i]);
                    assert!(len(sub(cross(l, u), t)) < 1e-9, "{kind:?} {twist:?} {i}");
                    assert!((len(u) - 1.0).abs() < 1e-9);
                }
            }
        }
    }
}

#[test]
fn a_clamped_nurbs_meets_its_ends_and_weights_pull() {
    let s = wavy(SplineType::Nurbs);
    let p = path(&s, TwistMode::Minimum, false).unwrap();
    let at = |i: usize| s.points[i].pos.map(|x| x as f64);
    assert!(len(sub(p.points[0], at(0))) < 1e-12);
    assert!(len(sub(p.points[p.len() - 1], at(4))) < 1e-12);
    let near = |s: &Spline| {
        path(s, TwistMode::Minimum, false)
            .unwrap()
            .points
            .iter()
            .map(|q| len(sub(*q, at(2))))
            .fold(f64::MAX, f64::min)
    };
    let mut w = s.clone();
    w.points[2].weight = 10.0;
    assert!(near(&w) < 0.5 * near(&s));
    // Order 2 is the control polygon.
    let mut l = s.clone();
    l.order = 2;
    for q in path(&l, TwistMode::Minimum, false).unwrap().points {
        let d = (0..4)
            .map(|i| {
                let (a, b) = (at(i), at(i + 1));
                let e = sub(b, a);
                let t = (dot(sub(q, a), e) / dot(e, e)).clamp(0.0, 1.0);
                len(sub(q, [0, 1, 2].map(|k| a[k] + e[k] * t)))
            })
            .fold(f64::MAX, f64::min);
        assert!(d < 1e-9, "{d}");
    }
}

#[test]
fn repeated_points_and_reversals_keep_a_path() {
    let pts = [
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.5, 0.0, 0.0],
    ];
    let p = path(
        &Spline::new(SplineType::Poly, &pts),
        TwistMode::Minimum,
        false,
    )
    .unwrap();
    assert_eq!(p.len(), 3);
    assert!(p.up.iter().all(|u| (len(*u) - 1.0).abs() < 1e-12));
    let one = Spline::new(SplineType::Bezier, &[[1.0; 3], [1.0; 3]]);
    assert!(path(&one, TwistMode::Minimum, false).is_none());
    assert!(path(
        &Spline::new(SplineType::Poly, &[]),
        TwistMode::Minimum,
        false
    )
    .is_none());
}

#[test]
fn tubes_are_closed_solids() {
    for kind in [SplineType::Poly, SplineType::Bezier, SplineType::Nurbs] {
        for cyclic in [false, true] {
            for extrude in [0.0, 0.05] {
                let mut s = wavy(kind);
                s.cyclic = cyclic;
                s.update_handles();
                let c = curve(vec![s]);
                let o = CurveMeshOptions {
                    bevel_depth: 0.05,
                    bevel_resolution: 1,
                    extrude,
                    ..Default::default()
                };
                let r = curve_to_mesh(&c, &o).unwrap();
                solid(&r.mesh);
                assert!(r.mesh.num_faces() as u64 <= predict_curve_faces(&c, &o));
                let n: u32 = r.parts.iter().map(|p| p.1[1]).sum();
                assert_eq!(n as usize, r.mesh.num_faces());
                assert_eq!(
                    r.mesh.num_vertices(),
                    c.num_samples() * section_points(&o),
                    "{kind:?} {cyclic} {extrude}"
                );
            }
        }
    }
}

/// The direct build and the general one give the same mesh.
#[test]
fn the_fast_tube_is_the_general_tube() {
    let a = wavy(SplineType::Bezier);
    let mut b = a.clone();
    b.points.iter_mut().for_each(|p| p.pos[0] += 50.0);
    b.update_handles();
    let o = CurveMeshOptions {
        bevel_depth: 0.1,
        ..Default::default()
    };
    let one = curve_to_mesh(&curve(vec![a.clone()]), &o).unwrap().mesh;
    let two = curve_to_mesh(&curve(vec![a, b]), &o).unwrap().mesh;
    let n = one.num_vertices();
    assert_eq!(two.num_vertices(), 2 * n);
    let faces = |m: &crate::Mesh, k: usize| -> Vec<Vec<usize>> {
        m.faces()
            .take(k)
            .map(|f| {
                m.face_vertices(f)
                    .map(|v| m.position(v))
                    .map(|p| m.vertices().position(|w| m.position(w) == p).unwrap())
                    .collect()
            })
            .collect()
    };
    let k = one.num_faces();
    assert_eq!(faces(&one, k), faces(&two, k));
    let uv = |m: &crate::Mesh| -> Vec<[f32; 2]> {
        let l = m
            .attr(crate::AttrDomain::Corner, crate::attr::UV0)
            .and_then(|d| d.as_vec2())
            .unwrap();
        m.faces()
            .take(k)
            .flat_map(|f| m.face_halfedges(f).map(|h| l[h.index()]))
            .collect()
    };
    assert_eq!(uv(&one), uv(&two));
}

#[test]
fn radius_and_taper_reach_zero_as_tips() {
    let mut s = wavy(SplineType::Poly);
    s.points[0].radius = 0.0;
    s.points[2].radius = 0.0;
    s.points[4].radius = 0.0;
    let o = CurveMeshOptions {
        bevel_depth: 0.05,
        bevel_resolution: 1,
        ..Default::default()
    };
    let r = curve_to_mesh(&curve(vec![s.clone()]), &o).unwrap();
    solid(&r.mesh);
    // Two rings of 6, four tips: two spindles.
    assert_eq!((r.mesh.num_vertices(), r.mesh.num_faces()), (16, 24));
    // A taper from 1 to 0 overrides the radii: one cone tip, one cap.
    let taper = curve(vec![Spline::new(
        SplineType::Poly,
        &[[3.0, 1.0, 0.0], [8.0, 0.0, 0.0]],
    )]);
    let o = CurveMeshOptions {
        taper: Some(&taper),
        ..o
    };
    let r = curve_to_mesh(&curve(vec![s]), &o).unwrap();
    solid(&r.mesh);
    assert_eq!(r.parts.len(), 2);
    assert_eq!(r.parts[1], (Part::CapStart, [24, 1]));
    let all_zero = curve(vec![Spline::new(
        SplineType::Poly,
        &[[0.0; 3], [1.0, 0.0, 0.0]],
    )]);
    let o = CurveMeshOptions {
        taper: Some(&all_zero),
        ..o
    };
    let e = curve_to_mesh(&curve(vec![wavy(SplineType::Poly)]), &o).unwrap_err();
    assert_eq!(e.0, "taper");
}

#[test]
fn custom_profiles_open_and_closed() {
    let c = curve(vec![wavy(SplineType::Bezier)]);
    let l = |pts: &[[f64; 2]], closed| Profile {
        points: pts.to_vec(),
        closed,
    };
    // Either winding of a closed profile faces outwards.
    let mut pts = vec![[0.1, 0.0], [0.1, 0.05], [-0.05, 0.1]];
    for _ in 0..2 {
        let p = [l(&pts, true)];
        let o = CurveMeshOptions {
            profiles: &p,
            ..Default::default()
        };
        solid(&curve_to_mesh(&c, &o).unwrap().mesh);
        pts.reverse();
    }
    let p = [l(&pts, false)];
    let o = CurveMeshOptions {
        profiles: &p,
        ..Default::default()
    };
    let r = curve_to_mesh(&c, &o).unwrap();
    r.mesh.validate().unwrap();
    assert_eq!(r.mesh.boundary_loops().len(), 1);
    // Profile x is to the right, seen along the curve.
    let line = curve(vec![Spline::new(
        SplineType::Poly,
        &[[0.0; 3], [1.0, 0.0, 0.0]],
    )]);
    let p = [l(&[[0.2, 0.0], [0.2, 0.1]], false)];
    let o = CurveMeshOptions {
        profiles: &p,
        ..Default::default()
    };
    let m = curve_to_mesh(&line, &o).unwrap().mesh;
    assert!(m.vertices().all(|v| m.position(v)[1] == -0.2));
}

fn flat(splines: Vec<Spline>) -> Curve {
    Curve {
        splines,
        flat: true,
        ..Curve::default()
    }
}

#[test]
fn flat_fills_have_holes_and_islands() {
    // A square with a hole, an island in the hole, and one beside it.
    let c = flat(vec![
        square(0.0, 2.0),
        square(0.0, 1.0),
        square(0.0, 0.4),
        square(5.0, 1.0),
    ]);
    let sheet = curve_to_mesh(&c, &CurveMeshOptions::default()).unwrap();
    sheet.mesh.validate().unwrap();
    let area: f64 = sheet
        .mesh
        .faces()
        .map(|f| {
            let p: Vec<_> = sheet
                .mesh
                .face_vertices(f)
                .map(|v| sheet.mesh.position(v))
                .collect();
            assert!((normal(&p)[2] - 1.0).abs() < 1e-9);
            let mut n = [0.0; 3];
            for i in 1..p.len() - 1 {
                let q = [p[0], p[i], p[i + 1]].map(|q| q.map(|x| x as f64));
                n = super::sample::add(n, cross(sub(q[1], q[0]), sub(q[2], q[0])));
            }
            len(n) * 0.5
        })
        .sum();
    let want = 16.0 - 4.0 + 0.64 + 4.0;
    assert!((area - want).abs() < 1e-5, "{area}");
    let o = CurveMeshOptions {
        extrude: 0.5,
        ..Default::default()
    };
    let r = curve_to_mesh(&c, &o).unwrap();
    assert!((solid(&r.mesh) - want).abs() < 1e-5);
    assert!(r.mesh.num_faces() as u64 <= predict_curve_faces(&c, &o));
    let o = CurveMeshOptions {
        bevel_depth: 0.1,
        bevel_resolution: 2,
        ..o
    };
    let r = curve_to_mesh(&c, &o).unwrap();
    assert!(solid(&r.mesh) > want);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let b = r.mesh.bounding_box().unwrap();
    assert!((b.max[0] - 6.1).abs() < 1e-6 && (b.max[2] - 0.6).abs() < 1e-6);
    // No extrusion: the two bevels meet in one ring.
    let o = CurveMeshOptions { extrude: 0.0, ..o };
    solid(&curve_to_mesh(&c, &o).unwrap().mesh);
    // One side only.
    let o = CurveMeshOptions {
        fill: Fill::Front,
        ..o
    };
    let r = curve_to_mesh(&c, &o).unwrap();
    assert_eq!(r.mesh.boundary_loops().len(), 4);
    assert!(!r.parts.iter().any(|p| p.0 == Part::Back));
}

#[test]
fn crossing_outlines_are_merged_and_folds_reported() {
    let o = CurveMeshOptions {
        extrude: 0.5,
        ..Default::default()
    };
    let c = flat(vec![square(0.0, 1.0), square(1.5, 1.0)]);
    let r = curve_to_mesh(&c, &o).unwrap();
    assert!((solid(&r.mesh) - 7.0).abs() < 1e-5);
    assert!(r.warnings[0].contains("merged"), "{:?}", r.warnings);
    // A bevel wider than the hole.
    let c = flat(vec![square(0.0, 1.0), square(0.0, 0.2)]);
    let o = CurveMeshOptions {
        bevel_depth: 0.3,
        ..o
    };
    let r = curve_to_mesh(&c, &o).unwrap();
    assert!(r.warnings[0].contains("folds"), "{:?}", r.warnings);
    r.mesh.validate().unwrap();
}

/// A plate is 1 thick here, so its volume is its area.
#[test]
fn holes_that_cross_are_one_hole() {
    let area = |splines: Vec<Spline>| {
        let o = CurveMeshOptions {
            extrude: 0.5,
            ..Default::default()
        };
        let r = curve_to_mesh(&flat(splines), &o).unwrap();
        assert!(r.warnings[0].contains("merged"), "{:?}", r.warnings);
        solid(&r.mesh)
    };
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-4, "{a} against {b}");
    let turned = |mut s: Spline| {
        s.points.reverse();
        s
    };
    // A 6 x 6 plate; two 2 x 2 holes share a 1 x 2 strip.
    let (a, b) = (square(0.0, 1.0), square(1.0, 1.0));
    near(area(vec![square(0.0, 3.0), a.clone(), b.clone()]), 30.0);
    near(
        area(vec![b.clone(), turned(a.clone()), square(0.0, 3.0)]),
        30.0,
    );
    // Three of them, all over one strip.
    let c = square(0.5, 1.0);
    near(area(vec![a.clone(), square(0.0, 3.0), c, b.clone()]), 30.0);
    // An island in the joint hole.
    let island = square(0.0, 0.25);
    near(
        area(vec![
            square(0.0, 3.0),
            a.clone(),
            square(1.5, 1.0),
            island.clone(),
        ]),
        29.25,
    );
    // Islands count from the joint hole: one inside both holes, and one
    // across both that is inside neither.
    let joint = |island: f32| {
        let i = square(0.5, island);
        area(vec![
            square(0.0, 3.0),
            square(0.0, 1.0),
            i,
            square(1.0, 1.0),
        ])
    };
    near(joint(0.25), 30.25);
    near(joint(0.75), 32.25);
    // ... and a hole in that one.
    let (i, h) = (square(0.5, 0.75), square(0.5, 0.25));
    near(
        area(vec![
            square(0.0, 3.0),
            square(0.0, 1.0),
            h,
            i,
            square(1.0, 1.0),
        ]),
        32.0,
    );
    // The middle of a five-pointed star drawn in one stroke is filled, so a
    // hole there is a hole.
    let star = {
        let p = [
            [0.0, 3.0],
            [1.8, -2.4],
            [-2.9, 0.9],
            [2.9, 0.9],
            [-1.8, -2.4],
        ];
        let mut s = Spline::new(SplineType::Poly, &p.map(|p| [p[0], p[1], 0.0]));
        s.cyclic = true;
        s
    };
    let whole = area(vec![star.clone()]);
    near(area(vec![star, square(0.0, 0.5)]), whole - 1.0);
    // A second plate over the holes of the first covers them where it lies.
    let over = square(4.0, 3.5);
    // Together 6 x 6 and 7 x 7 less 2.5 x 6; the holes reach -1..2, the
    // second plate starts at 0.5.
    near(
        area(vec![square(0.0, 3.0), a, b, over]),
        36.0 + 49.0 - 15.0 - 3.0,
    );
    // Both lobes of a figure of eight are filled, and a square over one of
    // them adds to it, whichever way it runs.
    let eight = {
        let mut s = Spline::new(
            SplineType::Poly,
            &[
                [-2.0, -1.0, 0.0],
                [2.0, 1.0, 0.0],
                [2.0, -1.0, 0.0],
                [-2.0, 1.0, 0.0],
            ],
        );
        s.cyclic = true;
        s
    };
    near(area(vec![eight.clone()]), 4.0);
    let lobe = area(vec![eight.clone(), square(2.0, 1.0)]);
    near(area(vec![eight, turned(square(2.0, 1.0))]), lobe);
    near(lobe, 2.0 + 4.0 + 0.5);
}

#[test]
fn flat_walls_are_mitred_within_the_limit() {
    let o = CurveMeshOptions {
        bevel_depth: 0.1,
        bevel_resolution: 0,
        fill: Fill::None,
        ..Default::default()
    };
    let r = curve_to_mesh(&flat(vec![square(0.0, 1.0)]), &o).unwrap();
    solid(&r.mesh);
    let b = r.mesh.bounding_box().unwrap();
    assert!((b.max[0] - 1.1).abs() < 1e-6, "{b:?}");
    let sharp = Spline::new(
        SplineType::Poly,
        &[[0.0; 3], [2.0, 0.0, 0.0], [0.0, 0.05, 0.0]],
    );
    let m = curve_to_mesh(&flat(vec![sharp]), &o).unwrap().mesh;
    assert!(m.bounding_box().unwrap().max[0] as f64 <= 2.0 + 0.1 * MITER_LIMIT + 1e-6);
}

#[test]
fn nothing_to_build_is_an_error() {
    let c = curve(vec![wavy(SplineType::Bezier)]);
    let none = CurveMeshOptions::default();
    assert_eq!(curve_to_mesh(&c, &none).unwrap_err().0, "bevel_depth");
    assert_eq!(
        curve_to_mesh(&Curve::default(), &none).unwrap_err().0,
        "object"
    );
    // One-point splines are skipped.
    let c = curve(vec![
        Spline::new(SplineType::Poly, &[[0.0; 3]]),
        wavy(SplineType::Poly),
    ]);
    let o = CurveMeshOptions {
        extrude: 0.1,
        ..none
    };
    assert_eq!(curve_to_mesh(&c, &o).unwrap().skipped, vec![0]);
}

#[test]
fn checks_name_the_field() {
    let mut s = wavy(SplineType::Nurbs);
    s.order = 9;
    assert_eq!(s.check().unwrap_err().0, "order");
    s.order = 3;
    s.points[1].weight = 0.0;
    assert_eq!(s.check().unwrap_err().0, "weights");
    s.points[1].weight = 1.0;
    s.points[1].pos[2] = f32::NAN;
    assert_eq!(s.check().unwrap_err().0, "points");
    s.points[1].pos[2] = 0.0;
    s.resolution = 0;
    assert_eq!(curve(vec![s]).check().unwrap_err().1, "resolution");
}

/// The library, without the command layer's checks: errors, never a panic
/// or a huge allocation.
#[test]
fn unchecked_input_is_refused() {
    let tube = CurveMeshOptions {
        bevel_depth: 0.1,
        ..Default::default()
    };
    let good = curve(vec![wavy(SplineType::Bezier)]);
    assert!(curve_to_mesh(&good, &tube).is_ok());
    let spoil: [fn(&mut Spline); 6] = [
        |s| s.points[1].pos[0] = f32::NAN,
        |s| s.points[1].radius = f32::INFINITY,
        |s| s.points[0].tilt_deg = f32::NAN,
        |s| s.resolution = u32::MAX,
        |s| s.resolution = 0,
        |s| s.points.clear(),
    ];
    for (i, f) in spoil.iter().enumerate() {
        let mut c = good.clone();
        f(&mut c.splines[0]);
        assert!(path(&c.splines[0], c.twist, c.flat).is_none(), "{i}");
        assert_eq!(curve_to_mesh(&c, &tube).unwrap_err().0, "object", "{i}");
        let t = CurveMeshOptions {
            taper: Some(&c),
            ..tube.clone()
        };
        assert_eq!(curve_to_mesh(&good, &t).unwrap_err().0, "taper", "{i}");
    }
    for (o, f) in [
        (
            CurveMeshOptions {
                bevel_depth: f64::NAN,
                ..tube.clone()
            },
            "bevel_depth",
        ),
        (
            CurveMeshOptions {
                extrude: f64::INFINITY,
                ..tube.clone()
            },
            "extrude",
        ),
        (
            CurveMeshOptions {
                offset: 1e300,
                ..tube.clone()
            },
            "offset",
        ),
        (
            CurveMeshOptions {
                bevel_resolution: u32::MAX,
                ..tube.clone()
            },
            "bevel_resolution",
        ),
    ] {
        assert_eq!(curve_to_mesh(&good, &o).unwrap_err().0, f);
    }
}
