//! Property tests for UV unwrapping: random meshes always unwrap into a
//! valid mesh with a complete UV layer inside the unit square and no
//! flipped triangles.

use meshforge::attr::AttrDomain;
use meshforge::uv::{measure, unwrap, ChartMode, Flatten, PackRotation, UnwrapOptions};
use meshforge::{EdgeId, FaceId, Mesh, Point3};
use proptest::prelude::*;

fn check(m: &Mesh, opts: &UnwrapOptions) -> Result<(), TestCaseError> {
    let mut m = m.clone();
    let r = unwrap(&mut m, opts).map_err(|e| TestCaseError::fail(e.to_string()))?;
    if let Err(e) = m.validate() {
        return Err(TestCaseError::fail(format!("{e:?}")));
    }
    let uv = m
        .attr(AttrDomain::Corner, &opts.layer)
        .unwrap()
        .as_vec2()
        .unwrap();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            let p = uv[h.index()];
            prop_assert!(
                p.iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x)),
                "uv {p:?}"
            );
        }
    }
    let met = measure(&m, &opts.layer).unwrap();
    prop_assert_eq!(met.flipped, 0, "{:?} {:?}", met, r);
    prop_assert_eq!(r.flipped, 0);
    prop_assert_eq!(met.out_of_bounds, 0);
    if m.num_faces() > 0 {
        prop_assert!(r.charts >= 1);
    }
    Ok(())
}

/// Triangle soups on a coarse lattice (shared edges, non-manifold
/// configurations and degenerate triangles are common).
fn soup() -> impl Strategy<Value = Mesh> {
    prop::collection::vec((0i8..4, 0i8..4, 0i8..3), 3..24).prop_flat_map(|p| {
        let pos: Vec<Point3> = p
            .iter()
            .map(|&(x, y, z)| [x as f32, y as f32, z as f32])
            .collect();
        let n = pos.len() as u32;
        prop::collection::vec([0..n, 0..n, 0..n], 1..40)
            .prop_map(move |t| Mesh::from_triangles(&pos, &t.concat()).unwrap())
    })
}

/// Grids and spheres with jittered positions.
fn jittered() -> impl Strategy<Value = Mesh> {
    (
        0u8..3,
        2u32..10,
        2u32..8,
        prop::collection::vec(-0.3f32..0.3, 300),
    )
        .prop_map(|(kind, a, b, j)| {
            let mut m = match kind {
                0 => Mesh::grid(a, b, 1.0, 1.0),
                1 => Mesh::uv_sphere(1.0, a + 2, b + 1),
                _ => Mesh::cylinder(0.5, 1.0, a + 2, b % 2 == 0),
            };
            let nv = m.vertex_slots();
            for (i, p) in m.positions_mut().iter_mut().enumerate().take(nv) {
                for k in 0..3 {
                    p[k] += 0.3 * j[(3 * i + k) % j.len()];
                }
            }
            m
        })
}

/// Cubes after random extrusions (hard-surface shapes with concave corners).
fn extruded() -> impl Strategy<Value = Mesh> {
    prop::collection::vec((0u32..64, -0.5f32..0.8), 0..6).prop_map(|ops| {
        let mut m = Mesh::cube(1.0);
        for (f, d) in ops {
            let faces: Vec<FaceId> = m.faces().collect();
            let f = faces[f as usize % faces.len()];
            let _ = meshforge::ops::extrude_faces(&mut m, &[f], d);
        }
        m
    })
}

fn options() -> impl Strategy<Value = UnwrapOptions> {
    (
        any::<bool>(),
        any::<bool>(),
        0u8..3,
        0.0f32..0.05,
        4.0f32..40.0,
    )
        .prop_map(|(seams, conformal, rot, margin, dev)| UnwrapOptions {
            charts: if seams {
                ChartMode::Seams
            } else {
                ChartMode::Auto
            },
            flatten: if conformal {
                Flatten::Conformal
            } else {
                Flatten::Isometric
            },
            rotation: [
                PackRotation::None,
                PackRotation::Ninety,
                PackRotation::Arbitrary,
            ][rot as usize],
            margin,
            max_deviation_deg: dev,
            ..Default::default()
        })
}

/// Project-mode options (any angle limit and area weight).
fn project_options() -> impl Strategy<Value = UnwrapOptions> {
    (0u8..3, 0.0f32..0.05, 5.0f32..180.0, 0.0f32..=1.0).prop_map(|(rot, margin, angle, aw)| {
        UnwrapOptions {
            charts: ChartMode::Project,
            rotation: [
                PackRotation::None,
                PackRotation::Ninety,
                PackRotation::Arbitrary,
            ][rot as usize],
            margin,
            angle_limit_deg: angle,
            area_weight: aw,
            ..Default::default()
        }
    })
}

/// [`check`] plus: no chart overlaps another or itself.
fn check_no_overlap(m: &Mesh, opts: &UnwrapOptions) -> Result<(), TestCaseError> {
    check(m, opts)?;
    let mut m = m.clone();
    unwrap(&mut m, opts).map_err(|e| TestCaseError::fail(e.to_string()))?;
    let met = measure(&m, &opts.layer).unwrap();
    prop_assert!(met.overlap < 1e-3, "{:?}", met);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn soups_project(m in soup(), o in project_options()) {
        check(&m, &o)?;
    }

    #[test]
    fn jittered_shapes_project(m in jittered(), o in project_options()) {
        check_no_overlap(&m, &o)?;
    }

    #[test]
    fn extruded_cubes_project(m in extruded(), o in project_options(), seam_pick in prop::collection::vec(0u32..400, 0..8)) {
        let edges: Vec<EdgeId> = m.edges().collect();
        let seams = seam_pick.iter().map(|&i| edges[i as usize % edges.len()]).collect();
        check_no_overlap(&m, &UnwrapOptions { seams, ..o })?;
    }

    #[test]
    fn soups_unwrap(m in soup(), o in options()) {
        check(&m, &o)?;
    }

    #[test]
    fn jittered_shapes_unwrap(m in jittered(), o in options()) {
        check(&m, &o)?;
    }

    #[test]
    fn extruded_cubes_unwrap(m in extruded(), o in options(), seam_pick in prop::collection::vec(0u32..400, 0..8)) {
        let edges: Vec<EdgeId> = m.edges().collect();
        let seams = seam_pick.iter().map(|&i| edges[i as usize % edges.len()]).collect();
        check(&m, &UnwrapOptions { seams, keep_existing_seams: true, ..o })?;
    }
}
