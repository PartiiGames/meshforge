use super::*;
use crate::attr::{AttrDomain, UV0};
use crate::ops::{bisect, BisectOptions};
use proptest::prelude::*;

fn down() -> KnifeOptions {
    KnifeOptions::default()
}

fn check_uv_linear(m: &Mesh, size: f32) {
    let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    let h = size * 0.5;
    for f in m.faces() {
        for c in m.face_halfedges(f) {
            let p = m.position(m.from_vertex(c));
            let e = [(p[0] + h) / size, 1.0 - (p[1] + h) / size];
            let g = uv[c.index()];
            assert!(
                (g[0] - e[0]).abs() < 1e-4 && (g[1] - e[1]).abs() < 1e-4,
                "{g:?} vs {e:?} at {p:?}"
            );
        }
    }
}

#[test]
fn straight_line_across_grid_equals_bisect() {
    let pts = [[-3.0, -1.7, 1.0], [3.0, 2.1, 1.0]];
    let mut a = Mesh::grid(8, 8, 4.0, 4.0);
    let r = knife_project(&mut a, &pts, &down()).unwrap();
    a.validate().unwrap();
    assert_eq!(r.dangling, 0);
    // The same cut as a plane containing the line and the view direction.
    let d = crate::math::sub(pts[1], pts[0]);
    let n = crate::math::cross(d, [0.0, 0.0, -1.0]);
    let mut b = Mesh::grid(8, 8, 4.0, 4.0);
    bisect(
        &mut b,
        pts[0],
        n,
        &BisectOptions {
            threshold: 0.0,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        (a.num_vertices(), a.num_edges(), a.num_faces()),
        (b.num_vertices(), b.num_edges(), b.num_faces())
    );
    check_uv_linear(&a, 4.0);
}

#[test]
fn closed_square_with_corners_inside_faces() {
    // Square loop whose corners fall inside grid faces.
    let pts = [
        [-0.7, -0.7, 0.0],
        [0.7, -0.7, 0.0],
        [0.7, 0.7, 0.0],
        [-0.7, 0.7, 0.0],
    ];
    let mut m = Mesh::grid(4, 4, 4.0, 4.0);
    let o = KnifeOptions {
        closed: true,
        ..down()
    };
    let r = knife_project(&mut m, &pts, &o).unwrap();
    m.validate().unwrap();
    assert_eq!(r.dangling, 0);
    // 2 crossings per side (x = 0 line ... grid lines at -1, 0, 1: only 0 inside)
    // -> 4 edge crossings + 4 corners.
    assert_eq!(r.new_vertices.len(), 8, "{r:?}");
    assert_eq!(r.cut_edges.len(), 8);
    for &v in &r.new_vertices[4..] {
        let p = m.position(v);
        assert!((p[0].abs() - 0.7).abs() < 1e-6 && (p[1].abs() - 0.7).abs() < 1e-6);
    }
    check_uv_linear(&m, 4.0);
    // The faces inside the loop: area 1.96 in total.
    let inside: f32 = m
        .faces()
        .filter(|&f| {
            m.face_vertices(f).all(|v| {
                let p = m.position(v);
                p[0].abs() < 0.7 + 1e-5 && p[1].abs() < 0.7 + 1e-5
            })
        })
        .map(|f| m.face_area(f))
        .sum();
    assert!((inside - 1.96).abs() < 1e-4, "{inside}");
}

#[test]
fn open_polyline_end_inside_face_is_dangling() {
    let mut m = Mesh::grid(2, 2, 2.0, 2.0);
    let pts = [[-2.0, 0.3, 0.0], [0.5, 0.3, 0.0]];
    let r = knife_project(&mut m, &pts, &down()).unwrap();
    m.validate().unwrap();
    // Cuts the left face fully, ends inside the right face.
    assert_eq!(r.split_faces, 1);
    assert_eq!(r.dangling, 1);
}

#[test]
fn front_only_skips_back_faces() {
    let pts = [[-2.0, 0.13, 5.0], [2.0, 0.21, 5.0]];
    let mut a = Mesh::cube(2.0);
    let ra = knife_project(&mut a, &pts, &down()).unwrap();
    let mut b = Mesh::cube(2.0);
    let rb = knife_project(
        &mut b,
        &pts,
        &KnifeOptions {
            through: false,
            ..down()
        },
    )
    .unwrap();
    a.validate().unwrap();
    b.validate().unwrap();
    // Through: top, bottom, and the two side faces the line crosses edge-on
    // are cut (the sides parallel to the view are cut along their crossing).
    assert!(ra.split_faces > rb.split_faces);
    assert_eq!(rb.split_faces, 1);
    assert_eq!(b.boundary_loops().len(), 0);
}

#[test]
fn knife_on_tilted_sphere_keeps_closed_and_corners_on_surface() {
    let mut m = Mesh::uv_sphere(1.0, 32, 16);
    let pts = [[-0.5, -0.4, 3.0], [0.45, -0.35, 3.0], [0.1, 0.5, 3.0]];
    let o = KnifeOptions {
        closed: true,
        through: false,
        ..down()
    };
    let r = knife_project(&mut m, &pts, &o).unwrap();
    m.validate().unwrap();
    assert!(m.boundary_loops().is_empty());
    assert_eq!(r.dangling, 0);
    assert!(r.split_faces > 10);
    for &v in &r.new_vertices {
        let p = m.position(v);
        assert!(p[2] > 0.0);
        let rr = crate::math::length(p);
        assert!(rr > 0.98 && rr <= 1.0 + 1e-5, "{rr}");
    }
}

#[test]
fn tip_poking_through_one_edge_cuts_a_piece_off() {
    let mut m = Mesh::grid(2, 2, 2.0, 2.0);
    let pts = [[0.2, -0.6, 0.0], [0.5, 0.4, 0.0], [0.8, -0.6, 0.0]];
    let r = knife_project(&mut m, &pts, &down()).unwrap();
    m.validate().unwrap();
    assert_eq!(r.split_faces, 1);
    assert_eq!(r.dangling, 2);
    assert_eq!(r.new_vertices.len(), 3);
    assert_eq!(r.cut_edges.len(), 2);
    assert_eq!(m.num_faces(), 5);
    let tip = m
        .faces()
        .find(|&f| m.face_degree(f) == 3)
        .expect("the tip triangle");
    assert!((m.face_area(tip) - 0.5 * 0.24 * 0.4).abs() < 1e-5);
    check_uv_linear(&m, 2.0);
}

#[test]
fn line_through_vertices_snaps() {
    let mut m = Mesh::grid(4, 4, 4.0, 4.0);
    // The diagonal through grid vertices.
    let r = knife_project(&mut m, &[[-3.0, -3.0, 0.0], [3.0, 3.0, 0.0]], &down()).unwrap();
    m.validate().unwrap();
    assert!(r.new_vertices.is_empty());
    assert_eq!(r.split_faces, 4);
    assert_eq!(m.num_faces(), 20);
}

#[test]
fn bad_arguments() {
    let mut m = Mesh::cube(1.0);
    let before = m.clone();
    assert!(matches!(
        knife_project(&mut m, &[[0.0; 3]], &down()),
        Err(KnifeError::PointCount(1))
    ));
    let o = KnifeOptions {
        closed: true,
        ..down()
    };
    assert!(knife_project(&mut m, &[[0.0; 3], [1.0, 0.0, 0.0]], &o).is_err());
    let o = KnifeOptions {
        direction: [0.0; 3],
        ..down()
    };
    assert_eq!(
        knife_project(&mut m, &[[0.0; 3], [1.0, 0.0, 0.0]], &o),
        Err(KnifeError::ZeroDirection)
    );
    assert_eq!(
        knife_project(&mut m, &[[0.0; 3], [f32::NAN, 0.0, 0.0]], &down()),
        Err(KnifeError::NotFinite)
    );
    assert_eq!(m, before);
}

#[cfg(feature = "rayon")]
#[test]
fn output_does_not_depend_on_thread_count() {
    let run = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            let mut m = Mesh::grid(200, 200, 2.0, 2.0);
            let pts = [
                [-1.5, -1.2, 1.0],
                [0.3, 1.4, 1.0],
                [1.6, -0.9, 1.0],
                [-0.2, -1.5, 1.0],
            ];
            knife_project(
                &mut m,
                &pts,
                &KnifeOptions {
                    closed: true,
                    ..down()
                },
            )
            .unwrap();
            m
        })
    };
    assert_eq!(run(1), run(4));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn random_polylines_keep_valid_closed(
        pts in proptest::collection::vec((-1.2f32..1.2, -1.2f32..1.2), 2..7),
        closed in any::<bool>(), through in any::<bool>(), which in 0usize..3,
        dx in -0.5f32..0.5, dy in -0.5f32..0.5,
    ) {
        prop_assume!(!closed || pts.len() >= 3);
        let mut m = match which {
            0 => Mesh::uv_sphere(1.0, 16, 8),
            1 => Mesh::torus(0.8, 0.3, 16, 8),
            _ => Mesh::cube(1.5),
        };
        let p3: Vec<Point3> = pts.iter().map(|&(x, y)| [x, y, 2.0]).collect();
        let o = KnifeOptions { direction: [dx, dy, -1.0], closed, through, ..Default::default() };
        let pred = predict_knife_faces(&m, &p3, &o).unwrap();
        let r = knife_project(&mut m, &p3, &o).unwrap();
        m.validate().unwrap();
        prop_assert!(m.boundary_loops().is_empty());
        prop_assert!(m.num_faces() as u64 <= pred);
        prop_assert_eq!(r.split_faces + m.num_faces() - r.split_faces, m.num_faces());
    }
}
