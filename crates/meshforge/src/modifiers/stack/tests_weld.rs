//! Weld, smooth and cast stages (mod-weld track), checked against Blender
//! 5.0.1's own results where the algorithm is defined the same.

use super::blender_probe as bp;
use super::*;

fn max_diff(a: &[Point3Like], b: &[[f32; 3]]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .flat_map(|(p, q)| (0..3).map(move |k| (p[k] - q[k]).abs()))
        .fold(0.0, f32::max)
}

type Point3Like = [f32; 3];

fn positions(m: &Mesh) -> Vec<[f32; 3]> {
    m.vertices().map(|v| m.position(v)).collect()
}

fn run(kind: ModifierKind, base: &Mesh) -> (Mesh, StageInfo) {
    let mut st = ModifierStack::new();
    st.push(kind);
    let ev = st.evaluate(base);
    ((*ev.mesh).clone(), ev.stages[0].clone())
}

fn smooth_grid() -> Mesh {
    let n = 5u32;
    let mut f = Vec::new();
    for y in 0..n - 1 {
        for x in 0..n - 1 {
            f.push([
                y * n + x,
                y * n + x + 1,
                (y + 1) * n + x + 1,
                (y + 1) * n + x,
            ]);
        }
    }
    Mesh::from_polygons(bp::SMOOTH_IN, &f).unwrap()
}

fn smooth(factor: f32, repeat: u32, axes: Option<&str>) -> ModifierKind {
    ModifierKind::Smooth {
        factor,
        repeat,
        axes: axes.map(str::to_string),
    }
}

#[test]
fn smooth_matches_blender() {
    let g = smooth_grid();
    assert_eq!(positions(&g), bp::SMOOTH_IN, "vertex order kept");
    for (k, want) in [
        (smooth(0.5, 1, None), bp::SMOOTH_A),
        (smooth(0.8, 4, None), bp::SMOOTH_B),
        (smooth(1.5, 2, Some("xz")), bp::SMOOTH_C),
        (smooth(-0.4, 3, Some("z")), bp::SMOOTH_D),
    ] {
        let (m, info) = run(k.clone(), &g);
        assert!(info.error.is_none(), "{info:?}");
        let d = max_diff(&positions(&m), want);
        // Same formula; only the order of the float sums differs.
        assert!(d < 2e-6, "{k:?}: max vertex difference {d}");
        assert_eq!(m.num_faces(), g.num_faces());
    }
}

#[test]
fn smooth_no_ops_warn() {
    let g = smooth_grid();
    for k in [smooth(0.5, 0, None), smooth(0.0, 3, None)] {
        let (m, info) = run(k, &g);
        assert_eq!(positions(&m), bp::SMOOTH_IN);
        assert!(info.warnings[0].contains("nothing to smooth"), "{info:?}");
    }
}

fn cast_kind(
    shape: CastShape,
    factor: f32,
    radius: f32,
    size: f32,
    from_radius: bool,
    axes: &str,
    center: bool,
) -> ModifierKind {
    ModifierKind::Cast {
        shape,
        factor,
        radius,
        size,
        size_from_radius: from_radius,
        axes: Some(axes.into()),
        center: center.then_some([0.5, -0.25, 0.75]),
        // Blender's cylinder runs along Z.
        cylinder_axis: Some(ModAxis::Z),
    }
}

#[test]
fn cast_matches_blender() {
    use CastShape::{Cuboid, Cylinder, Sphere};
    let cases: &[(ModifierKind, &[[f32; 3]])] = &[
        (
            cast_kind(Sphere, 0.7, 0.0, 0.0, false, "xyz", false),
            bp::CAST_SPHERE_AUTO,
        ),
        (
            cast_kind(Sphere, 1.0, 3.0, 0.0, false, "xyz", false),
            bp::CAST_SPHERE_RAD,
        ),
        (
            cast_kind(Sphere, 1.0, 3.0, 0.0, true, "xyz", false),
            bp::CAST_SPHERE_RAD_SIZE,
        ),
        (
            cast_kind(Sphere, 0.6, 0.0, 1.5, false, "xz", false),
            bp::CAST_SPHERE_XZ,
        ),
        (
            cast_kind(Sphere, 0.9, 2.0, 0.0, false, "xyz", true),
            bp::CAST_SPHERE_CENTER,
        ),
        (
            cast_kind(Cylinder, 1.0, 0.0, 0.0, false, "xyz", false),
            bp::CAST_CYL_AUTO,
        ),
        (
            cast_kind(Cylinder, -0.5, 2.2, 0.0, false, "xyz", false),
            bp::CAST_CYL_RAD,
        ),
        (
            cast_kind(Cylinder, 0.8, 0.0, 1.2, false, "xy", true),
            bp::CAST_CYL_CENTER,
        ),
        (
            cast_kind(Cuboid, 1.0, 0.0, 0.0, false, "xyz", false),
            bp::CAST_CUBE_AUTO,
        ),
        (
            cast_kind(Cuboid, 0.75, 2.5, 0.0, false, "xyz", false),
            bp::CAST_CUBE_RAD,
        ),
        (
            cast_kind(Cuboid, 1.0, 0.0, 1.25, false, "xy", false),
            bp::CAST_CUBE_SIZE_XY,
        ),
        (
            cast_kind(Cuboid, 0.5, 0.0, 0.0, false, "xyz", true),
            bp::CAST_CUBE_CENTER,
        ),
    ];
    for (k, want) in cases {
        let o = k.cast_options().unwrap();
        let mut p = bp::CAST_IN.to_vec();
        super::super::cast::cast_points(&mut p, |_| true, &o);
        let d = max_diff(&p, want);
        assert!(d < 2e-6, "{k:?}: max vertex difference {d}");
        // The point at the origin stays when the centre is the origin.
        if o.center == [0.0; 3] {
            assert_eq!(p[0], [0.0; 3]);
        }
    }
}

#[test]
fn cast_cube_to_sphere_through_the_stack() {
    let mut base = Mesh::cube(2.0);
    ops::subdivide_catmull_clark(&mut base, 3);
    // Back to a cube shape: subdivision rounds it, so push it out first.
    let (cube, _) = run(
        ModifierKind::Cast {
            shape: CastShape::Cuboid,
            factor: 1.0,
            radius: 0.0,
            size: 1.0,
            size_from_radius: true,
            axes: None,
            center: None,
            cylinder_axis: None,
        },
        &base,
    );
    for p in positions(&cube) {
        let m = p[0].abs().max(p[1].abs()).max(p[2].abs());
        assert!((m - 1.0).abs() < 1e-6, "{p:?}");
    }
    let (sphere, info) = run(
        ModifierKind::Cast {
            shape: CastShape::Sphere,
            factor: 1.0,
            radius: 0.0,
            size: 0.0,
            size_from_radius: true,
            axes: None,
            center: None,
            cylinder_axis: None,
        },
        &cube,
    );
    assert!(info.error.is_none() && info.warnings.is_empty(), "{info:?}");
    let ps = positions(&sphere);
    let lens: Vec<f64> = ps
        .iter()
        .map(|p| (p.iter().map(|&x| x as f64 * x as f64).sum::<f64>()).sqrt())
        .collect();
    let mean = lens.iter().sum::<f64>() / lens.len() as f64;
    for l in &lens {
        assert!(
            (l - lens[0]).abs() < 1e-5,
            "all on one sphere: {l} vs {}",
            lens[0]
        );
    }
    // The size is the mean distance of the cube's vertices.
    let cube_mean = positions(&cube)
        .iter()
        .map(|p| (p.iter().map(|&x| x as f64 * x as f64).sum::<f64>()).sqrt())
        .sum::<f64>()
        / ps.len() as f64;
    assert!((mean - cube_mean).abs() < 1e-5);
    assert_eq!(sphere.num_faces(), cube.num_faces());
    sphere.validate().unwrap();
    // Factor 0: unchanged, with a warning.
    let (same, info) = run(
        ModifierKind::Cast {
            shape: CastShape::Sphere,
            factor: 0.0,
            radius: 0.0,
            size: 0.0,
            size_from_radius: true,
            axes: None,
            center: None,
            cylinder_axis: None,
        },
        &cube,
    );
    assert_eq!(positions(&same), positions(&cube));
    assert!(info.warnings[0].contains("factor is 0"), "{info:?}");
}

#[test]
fn cylinder_axis_defaults_to_y() {
    let mut base = Mesh::cube(2.0);
    ops::subdivide_catmull_clark(&mut base, 2);
    let k = |axis: Option<ModAxis>| ModifierKind::Cast {
        shape: CastShape::Cylinder,
        factor: 1.0,
        radius: 0.0,
        size: 1.0,
        size_from_radius: true,
        axes: None,
        center: None,
        cylinder_axis: axis,
    };
    let (a, _) = run(k(None), &base);
    let (b, _) = run(k(Some(ModAxis::Y)), &base);
    assert_eq!(positions(&a), positions(&b));
    for (p, q) in positions(&a).iter().zip(positions(&base)) {
        assert_eq!(p[1], q[1], "y is kept along a y cylinder");
        let r = (p[0] * p[0] + p[2] * p[2]).sqrt();
        assert!(
            (r - 1.0).abs() < 1e-6 || (q[0] == 0.0 && q[2] == 0.0),
            "{p:?}"
        );
    }
}

fn weld(distance: f32, mode: WeldMode) -> ModifierKind {
    ModifierKind::Weld { distance, mode }
}

#[test]
fn weld_short_edge_like_blender() {
    // Blender 5.0.1: a pentagon with one 0.05 edge, connected 0.1 -> a
    // quad with the two ends at their midpoint (1, 1.025, 0).
    let p = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 1.05, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let base = Mesh::from_polygons(&p, &[[0u32, 1, 2, 3, 4]]).unwrap();
    for mode in [WeldMode::Connected, WeldMode::All] {
        let (m, info) = run(weld(0.1, mode), &base);
        assert!(info.error.is_none() && info.warnings.is_empty(), "{info:?}");
        m.validate().unwrap();
        let got = positions(&m);
        let want = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.025, 0.0],
            [0.0, 1.0, 0.0],
        ];
        assert!(max_diff(&got, &want) < 1e-7, "{mode:?}: {got:?}");
        assert_eq!(m.num_faces(), 1);
        assert_eq!(m.face_vertices(m.faces().next().unwrap()).count(), 4);
    }
}

#[test]
fn weld_removes_collapsed_faces_like_blender() {
    // Blender 5.0.1, all, 0.05: vertices 1 and 2 merge at (1, 0.005, 0);
    // triangle (0, 1, 2) collapses and goes, (0, 2, 3) stays.
    let p = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 0.01, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let base = Mesh::from_triangles(&p, &[0, 1, 2, 0, 2, 3]).unwrap();
    let mut m = base.clone();
    let r = super::super::weld(&mut m, 0.05, WeldMode::All);
    m.validate().unwrap();
    assert_eq!(r.merged_vertices, 1);
    assert_eq!(r.removed_faces, 1);
    let got = positions(&m);
    assert!(
        max_diff(&got, &[[0.0, 0.0, 0.0], [1.0, 0.005, 0.0], [0.0, 1.0, 0.0]]) < 1e-7,
        "{got:?}"
    );
    assert_eq!(m.num_faces(), 1);
    assert_eq!(r.face_map[0], None);
    assert!(r.face_map[1].is_some());
}

/// A grid whose faces each own their 4 corners, every vertex nudged by
/// at most `noise` per axis.
fn noisy_split_grid(n: u32, noise: f32) -> Mesh {
    let g = Mesh::grid(n, n, 2.0, 2.0);
    let mut p = Vec::new();
    let mut f = Vec::new();
    for face in g.faces() {
        let base = p.len() as u32;
        for v in g.face_vertices(face) {
            let i = p.len() as u64;
            let mut q = g.position(v);
            for (k, c) in q.iter_mut().enumerate() {
                let h = (i * 3 + k as u64).wrapping_mul(2654435761) % (1 << 32);
                *c += noise * (2.0 * h as f32 / 4294967296.0 - 1.0);
            }
            p.push(q);
        }
        f.push([base, base + 1, base + 2, base + 3]);
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
fn weld_noisy_split_grid_welds_back() {
    let n = 12;
    let base = noisy_split_grid(n, 1e-4);
    let (m, info) = run(weld(1e-3, WeldMode::All), &base);
    assert!(info.error.is_none() && info.warnings.is_empty(), "{info:?}");
    m.validate().unwrap();
    assert_eq!(m.num_vertices(), ((n + 1) * (n + 1)) as usize);
    assert_eq!(m.num_faces(), (n * n) as usize);
    assert_eq!(m.boundary_loops().len(), 1, "one open border, no seams");
    // Each merged vertex is the mean of its copies: within the noise of
    // the grid point.
    let g = Mesh::grid(n, n, 2.0, 2.0);
    let mut gp = positions(&g);
    let mut mp = positions(&m);
    let key = |p: &[f32; 3]| {
        (
            (p[0] * 1000.0).round() as i64,
            (p[1] * 1000.0).round() as i64,
        )
    };
    gp.sort_by_key(key);
    mp.sort_by_key(key);
    let d = max_diff(&mp, &gp);
    assert!(d <= 1.2e-4, "{d}");
    // Connected: the copies share no edge, so nothing welds.
    let (c, info) = run(weld(1e-3, WeldMode::Connected), &base);
    assert_eq!(c.num_vertices(), base.num_vertices());
    assert!(info.warnings[0].contains("long or shorter; nothing welded"), "{info:?}");
    // Too small a distance: nothing welds, the mesh is untouched.
    let (u, info) = run(weld(1e-6, WeldMode::All), &base);
    assert_eq!(positions(&u), positions(&base));
    assert!(info.warnings[0].contains("nothing welded"), "{info:?}");
}

#[test]
fn weld_then_merge_differ_on_a_chain() {
    // Merge by distance joins the whole chain (transitive); weld only
    // the first pair (0 and 0.6 at 0.3), as Blender's Weld does.
    let p = [
        [0.0, 0.0, 0.0],
        [0.6, 0.0, 0.0],
        [1.2, 0.0, 0.0],
        [0.6, 5.0, 0.0],
    ];
    let base = Mesh::from_triangles(&p, &[0, 1, 3, 1, 2, 3]).unwrap();
    let mut w = base.clone();
    let r = super::super::weld(&mut w, 0.7, WeldMode::All);
    assert_eq!(r.merged_vertices, 1);
    let mut mg = base.clone();
    let r2 = ops::merge_by_distance(&mut mg, 0.7);
    assert_eq!(r2.merged_vertices, 2);
    assert!(positions(&w).contains(&[0.3, 0.0, 0.0]));
    assert!(positions(&w).contains(&[1.2, 0.0, 0.0]));
}

#[test]
fn bad_parameters_name_their_field() {
    let cases: Vec<(ModifierKind, &str)> = vec![
        (weld(-1.0, WeldMode::All), "distance"),
        (weld(f32::NAN, WeldMode::All), "distance"),
        (smooth(11.0, 1, None), "factor"),
        (smooth(0.5, 1001, None), "repeat"),
        (smooth(0.5, 1, Some("w")), "axes"),
        (smooth(0.5, 1, Some("")), "axes"),
        (
            ModifierKind::Cast {
                shape: CastShape::Sphere,
                factor: 0.5,
                radius: -1.0,
                size: 0.0,
                size_from_radius: true,
                axes: None,
                center: None,
                cylinder_axis: None,
            },
            "radius",
        ),
        (
            ModifierKind::Cast {
                shape: CastShape::Sphere,
                factor: 0.5,
                radius: 0.0,
                size: f32::INFINITY,
                size_from_radius: true,
                axes: None,
                center: None,
                cylinder_axis: None,
            },
            "size",
        ),
        (
            ModifierKind::Cast {
                shape: CastShape::Sphere,
                factor: 0.5,
                radius: 0.0,
                size: 0.0,
                size_from_radius: true,
                axes: None,
                center: Some([f32::NAN, 0.0, 0.0]),
                cylinder_axis: None,
            },
            "center",
        ),
    ];
    let base = Mesh::cube(1.0);
    for (k, field) in cases {
        assert_eq!(k.validate().unwrap_err().field, field, "{k:?}");
        // A bad stage passes its input through with the error.
        let (m, info) = run(k, &base);
        assert_eq!(m.num_faces(), 6);
        assert!(
            info.error.as_deref().unwrap().starts_with(field),
            "{info:?}"
        );
    }
}

#[test]
fn faces_are_predicted() {
    let base = Mesh::cube(1.0);
    for k in [
        weld(0.1, WeldMode::All),
        smooth(0.5, 2, None),
        ModifierKind::Cast {
            shape: CastShape::Cuboid,
            factor: 0.5,
            radius: 0.0,
            size: 0.0,
            size_from_radius: true,
            axes: None,
            center: None,
            cylinder_axis: None,
        },
    ] {
        assert_eq!(k.predict_faces(&base), Some(6), "{k:?}");
    }
}

#[test]
fn weld_stage_equals_the_op_and_keeps_the_face_limit() {
    let base = noisy_split_grid(8, 1e-4);
    for mode in [WeldMode::All, WeldMode::Connected] {
        let (m, info) = run(weld(1e-3, mode), &base);
        let mut w = base.clone();
        super::super::weld(&mut w, 1e-3, mode);
        assert_eq!(positions(&m), positions(&w), "{mode:?}");
        assert_eq!(m.num_faces(), w.num_faces());
        assert_eq!(info.vertices, w.num_vertices());
    }
    let mut st = ModifierStack::new();
    st.push(weld(1e-3, WeldMode::All));
    st.set_face_limit(Some(10));
    let ev = st.evaluate(&base);
    let e = ev.stages[0].error.as_deref().unwrap();
    assert!(is_limit_refusal(e), "{e}");
    assert_eq!(ev.mesh.num_vertices(), base.num_vertices());
    st.set_face_limit(Some(64));
    let ev = st.evaluate(&base);
    assert!(ev.stages[0].error.is_none());
    assert_eq!(ev.mesh.num_vertices(), 81);
}

/// Smooth with a factor of -10 over 1000 passes grows without bound: the
/// stage fails and passes its input through, and a weld after it runs on
/// that finite input instead of panicking.
#[test]
fn non_finite_smooth_fails_and_a_weld_after_it_runs() {
    let g = smooth_grid();
    let mut st = ModifierStack::new();
    st.push(smooth(-10.0, 1000, None));
    st.push(weld(1e-3, WeldMode::All));
    st.push(weld(1e-3, WeldMode::Connected));
    let ev = st.evaluate(&g);
    let e = ev.stages[0].error.as_deref().expect("smooth fails");
    assert!(e.contains("NonFinitePosition"), "{e}");
    assert!(
        ev.stages[1].error.is_none() && ev.stages[2].error.is_none(),
        "{:?}",
        ev.stages
    );
    assert_eq!(positions(&ev.mesh), bp::SMOOTH_IN);
    // A cast whose size overflows fails the same way.
    let (m, info) = run(
        cast_kind(CastShape::Sphere, 10.0, 0.0, 3e38, false, "xyz", false),
        &g,
    );
    assert!(
        info.error.as_deref().unwrap().contains("NonFinitePosition"),
        "{info:?}"
    );
    assert_eq!(positions(&m), bp::SMOOTH_IN);
}

/// Weld and merge leave a mesh with a non-finite position as it is (the
/// rebuild used to panic on it).
#[test]
fn weld_and_merge_leave_non_finite_meshes_alone() {
    let mut g = smooth_grid();
    g.pos[3][1] = f32::NAN;
    let before = positions(&g);
    for mode in [WeldMode::All, WeldMode::Connected] {
        let mut w = g.clone();
        let r = super::super::weld(&mut w, 10.0, mode);
        assert_eq!(r.merged_vertices, 0);
        assert_eq!(w.num_vertices(), g.num_vertices());
        let (_, info) = run(weld(10.0, mode), &g);
        assert!(
            info.error.as_deref().unwrap().contains("non-finite"),
            "{info:?}"
        );
    }
    let mut m = g.clone();
    let r = crate::ops::merge_by_distance(&mut m, 10.0);
    assert_eq!(r.merged_vertices, 0);
    let after = positions(&m);
    assert_eq!(after.len(), before.len());
    assert!(after[3][1].is_nan());
}

/// A weld that merges every vertex leaves an empty mesh, through the stack
/// and through `weld`.
#[test]
fn weld_can_empty_the_mesh() {
    let tri = Mesh::from_polygons(
        &[[0.0, 0.0, 0.0], [0.01, 0.0, 0.0], [0.0, 0.01, 0.0]],
        &[[0, 1, 2]],
    )
    .unwrap();
    for mode in [WeldMode::All, WeldMode::Connected] {
        let mut w = tri.clone();
        let r = super::super::weld(&mut w, 1.0, mode);
        assert_eq!(r.merged_vertices, 2, "{mode:?}");
        assert_eq!(r.removed_faces, 1);
        assert_eq!(r.face_map, [None]);
        assert_eq!(w.num_faces(), 0);
        assert!(w.validate().is_ok());
        let (m, info) = run(weld(1.0, mode), &tri);
        assert!(info.error.is_none(), "{info:?}");
        assert_eq!(m.num_faces(), 0);
        assert_eq!(info.faces, 0);
    }
}

/// Dead vertex slots are skipped: smoothing a mesh with holes in its slots
/// gives the positions of smoothing its compacted copy, and a weld maps the
/// dead slots to nothing.
#[test]
fn smooth_and_weld_skip_dead_slots() {
    let mut g = Mesh::grid(4, 4, 2.0, 2.0);
    let f0 = g.faces().next().unwrap();
    g.delete_face(f0, true).unwrap();
    assert!(g.v_he.contains(&crate::mesh::DEAD));
    let mut c = g.clone();
    c.compact();
    let (a, ia) = run(smooth(0.7, 4, None), &g);
    let (b, _) = run(smooth(0.7, 4, None), &c);
    assert!(ia.error.is_none(), "{ia:?}");
    assert_eq!(a.v_he.len(), g.v_he.len(), "ids kept");
    let d = max_diff(&positions(&a), &positions(&b));
    assert!(d < 1e-6, "{d}");

    let mut s = noisy_split_grid(2, 0.0);
    let f0 = s.faces().next().unwrap();
    s.delete_face(f0, true).unwrap();
    let dead: Vec<usize> = (0..s.v_he.len())
        .filter(|&v| s.v_he[v] == crate::mesh::DEAD)
        .collect();
    assert_eq!(dead.len(), 4);
    for mode in [WeldMode::All, WeldMode::Connected] {
        let mut w = s.clone();
        let r = super::super::weld(&mut w, 1e-3, mode);
        for &v in &dead {
            assert_eq!(r.vertex_map[v], None);
        }
        assert!(w.validate().is_ok());
        if mode == WeldMode::All {
            // The 3 x 3 corners less the one only the deleted quad had.
            assert_eq!(w.num_vertices(), 8);
        }
    }
}

/// A cuboid cast on a flat grid (no extent along z): finite, still flat,
/// and with factor 1 every vertex but the centre lands on the rectangle's
/// border.
#[test]
fn cuboid_cast_on_a_flat_grid() {
    let g = Mesh::grid(6, 4, 3.0, 2.0);
    let (m, info) = run(
        cast_kind(CastShape::Cuboid, 1.0, 0.0, 0.0, false, "xyz", false),
        &g,
    );
    assert!(info.error.is_none(), "{info:?}");
    for p in positions(&m) {
        assert!(p.iter().all(|c| c.is_finite()), "{p:?}");
        assert_eq!(p[2], 0.0);
        if p[0] != 0.0 || p[1] != 0.0 {
            let on = ((p[0].abs() - 1.5).abs() < 1e-5 && p[1].abs() <= 1.0 + 1e-5)
                || ((p[1].abs() - 1.0).abs() < 1e-5 && p[0].abs() <= 1.5 + 1e-5);
            assert!(on, "{p:?}");
        }
    }
}

/// Marked seams and sharp edges stay marked when their welded ends still
/// share an edge.
#[test]
fn weld_keeps_seams_and_sharp_edges() {
    let mut s = noisy_split_grid(2, 0.0);
    let find = |m: &Mesh, a: [f32; 2], b: [f32; 2]| {
        m.edges()
            .find(|&e| {
                let (u, v) = m.edge_vertices(e);
                let (p, q) = (m.position(u), m.position(v));
                let is = |p: [f32; 3], a: [f32; 2]| {
                    (p[0] - a[0]).abs() < 1e-6 && (p[1] - a[1]).abs() < 1e-6
                };
                (is(p, a) && is(q, b)) || (is(p, b) && is(q, a))
            })
            .unwrap()
    };
    // Each split quad has its own copy of a shared edge; mark one copy.
    let e = find(&s, [-1.0, -1.0], [0.0, -1.0]);
    s.set_seam(e, true);
    let e = find(&s, [0.0, -1.0], [0.0, 0.0]);
    s.set_sharp(e, true);
    // (Split quads share no edges, so only mode `all` welds them.)
    let (m, info) = run(weld(1e-3, WeldMode::All), &s);
    assert!(info.error.is_none(), "{info:?}");
    assert_eq!(m.num_vertices(), 9);
    assert_eq!(m.num_seams(), 1);
    assert_eq!(m.num_sharp(), 1);
    assert!(m.is_seam(find(&m, [-1.0, -1.0], [0.0, -1.0])));
    assert!(m.is_sharp(find(&m, [0.0, -1.0], [0.0, 0.0])));
    // Connected: a 3 x 1 strip whose middle column of edges is short; the
    // marked long edges across it keep their marks, one welded end each.
    let mut t = Mesh::from_polygons(
        &[
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0005, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
            [1.0005, 1.0, 0.0],
            [2.0, 1.0, 0.0],
        ],
        &[[0, 1, 5, 4], [1, 2, 6, 5], [2, 3, 7, 6]],
    )
    .unwrap();
    let e = find(&t, [0.0, 0.0], [1.0, 0.0]);
    t.set_seam(e, true);
    let e = find(&t, [1.0005, 1.0], [2.0, 1.0]);
    t.set_sharp(e, true);
    let (m, info) = run(weld(1e-3, WeldMode::Connected), &t);
    assert!(info.error.is_none(), "{info:?}");
    assert_eq!((m.num_vertices(), m.num_faces()), (6, 2));
    assert_eq!((m.num_seams(), m.num_sharp()), (1, 1));
    assert!(m.is_seam(find(&m, [0.0, 0.0], [1.00025, 0.0])));
    assert!(m.is_sharp(find(&m, [1.00025, 1.0], [2.0, 1.0])));
    // Merge by distance does not carry them (documented).
    let mut g = s.clone();
    crate::ops::merge_by_distance(&mut g, 1e-3);
    assert_eq!(g.num_seams() + g.num_sharp(), 0);
}
