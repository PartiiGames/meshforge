//! Property tests for bevel: random primitives and randomly extruded shapes
//! go through edge and vertex bevels with random widths, segments and
//! profiles. Every result must validate, keep closed meshes closed (same
//! Euler characteristic and boundary loop count), keep attribute layers and
//! skin weights in sync, and, on convex inputs with clamping, never flip a
//! face.

use meshforge::attr::{AttrDomain, AttrKind};
use meshforge::math::{dot, length, sub};
use meshforge::ops::{
    bevel_edges, bevel_vertices, edges_by_angle, extrude_faces, BevelOptions, WidthMode,
};
use meshforge::{EdgeId, FaceId, Influence, Mesh, SkinWeights, VertId};
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Base {
    Cube,
    Cylinder(u32),
    Grid(u32, u32),
    Sphere(u32, u32),
    /// Cube or grid with random region extrusions: (grid?, steps of (face seed, distance)).
    Extruded(bool, Vec<(u32, f32)>),
}

fn base() -> impl Strategy<Value = Base> {
    prop_oneof![
        Just(Base::Cube),
        (3u32..12).prop_map(Base::Cylinder),
        (1u32..6, 1u32..6).prop_map(|(a, b)| Base::Grid(a, b)),
        (4u32..10, 3u32..7).prop_map(|(a, b)| Base::Sphere(a, b)),
        (
            any::<bool>(),
            prop::collection::vec((0u32..1000, 0.1f32..0.8), 1..4)
        )
            .prop_map(|(g, s)| Base::Extruded(g, s)),
    ]
}

fn build(b: &Base) -> Mesh {
    match b {
        Base::Cube => Mesh::cube(2.0),
        Base::Cylinder(s) => Mesh::cylinder(1.0, 2.0, *s, true),
        Base::Grid(a, b) => Mesh::grid(*a, *b, 2.0, 2.0),
        Base::Sphere(a, b) => Mesh::uv_sphere(1.0, *a, *b),
        Base::Extruded(grid, steps) => {
            let mut m = if *grid {
                Mesh::grid(4, 4, 4.0, 4.0)
            } else {
                Mesh::cube(2.0)
            };
            for &(seed, d) in steps {
                let faces: Vec<FaceId> = m.faces().collect();
                let f = faces[seed as usize % faces.len()];
                extrude_faces(&mut m, &[f], d).unwrap();
            }
            m
        }
    }
}

fn convex(b: &Base) -> bool {
    matches!(b, Base::Cube | Base::Cylinder(_) | Base::Sphere(..))
}

fn decorate(mut m: Mesh) -> Mesh {
    let n = m.vertex_slots();
    let mut w = SkinWeights::new(n);
    for v in 0..n {
        let b = (v % 4) as u16;
        w.set(
            v,
            &[
                Influence {
                    bone: b,
                    weight: 0.75,
                },
                Influence {
                    bone: b + 1,
                    weight: 0.25,
                },
            ],
        )
        .unwrap();
    }
    m.set_skin_weights(w).unwrap();
    let s = m.add_attr(AttrDomain::Vertex, "temp", AttrKind::F32);
    for (i, x) in s.as_f32_mut().unwrap().iter_mut().enumerate() {
        *x = i as f32;
    }
    m.add_attr(AttrDomain::Face, "material", AttrKind::I32);
    m
}

fn check_common(before: &Mesh, m: &Mesh) {
    m.validate().unwrap();
    assert_eq!(m.euler_characteristic(), before.euler_characteristic());
    assert_eq!(m.boundary_loops().len(), before.boundary_loops().len());
    let w = m.skin_weights().unwrap();
    for v in m.vertices() {
        let s: f32 = w.get(v.index()).iter().map(|i| i.weight).sum();
        assert!((s - 1.0).abs() < 1e-3, "weights of {v:?} sum to {s}");
    }
    assert!(m
        .positions()
        .iter()
        .all(|p| p.iter().all(|c| c.is_finite())));
}

/// Original faces keep their orientation; on convex closed inputs, new faces
/// face away from the centre too.
fn check_flips(before: &Mesh, m: &Mesh, convex: bool) {
    for f in before.faces() {
        let (a, b) = (before.face_newell(f), m.face_newell(f));
        if length(a) > 1e-6 && length(b) > 1e-9 {
            assert!(dot(a, b) > 0.0, "original face {f:?} flipped");
        }
    }
    if convex {
        let c = before.bounding_box().unwrap().center();
        for f in m.faces() {
            let n = m.face_newell(f);
            assert!(length(n) > 1e-12, "degenerate face {f:?}");
            assert!(
                dot(n, sub(m.face_centroid(f), c)) > 0.0,
                "face {f:?} points inwards"
            );
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(160))]

    #[test]
    fn edge_bevel_keeps_mesh_valid(
        b in base(),
        pick in prop::collection::vec(any::<bool>(), 64),
        by_angle in any::<bool>(),
        width in 0.01f32..0.6,
        segments in 1u32..6,
        profile in 0.05f32..0.9,
        mode in 0usize..4,
    ) {
        let before = decorate(build(&b));
        let mut m = before.clone();
        let edges: Vec<EdgeId> = if by_angle {
            edges_by_angle(&m, 30.0)
        } else {
            m.edges().filter(|e| pick[e.index() % pick.len()]).collect()
        };
        let mode = [WidthMode::Offset, WidthMode::Width, WidthMode::Depth, WidthMode::Percent][mode];
        let w = if mode == WidthMode::Percent { width * 50.0 } else { width };
        let o = BevelOptions { width_mode: mode, ..Default::default() };
        let r = bevel_edges(&mut m, &edges, w, segments, profile, &o).unwrap();
        check_common(&before, &m);
        prop_assert!(r.clamp_factor > 0.0 && r.clamp_factor <= 1.0);
        // Outward-facing new faces are checked on convex shapes without
        // terminal edge ends that keep their vertex (where that vertex can
        // stick out past the strip's end on a curved surface and fold a
        // sliver triangle; the topology there is the standard one).
        let no_kept_terminals = matches!(b, Base::Cube) || (by_angle && matches!(b, Base::Cylinder(_)));
        // Profiles below 0.25 are concave (the bevel dents inwards), so
        // their corner patches may legitimately face the centre.
        check_flips(&before, &m, convex(&b) && no_kept_terminals && profile >= 0.25);
        for f in &r.new_faces {
            prop_assert!(m.is_face_alive(*f));
        }
        for v in &r.deleted_vertices {
            prop_assert!(!m.is_vertex_alive(*v));
        }
        // Running it again on the result also works.
        let edges = edges_by_angle(&m, 50.0);
        let before2 = m.clone();
        bevel_edges(&mut m, &edges, w * 0.3, 1, 0.5, &o).unwrap();
        check_common(&before2, &m);
    }

    #[test]
    fn vertex_bevel_keeps_mesh_valid(
        b in base(),
        pick in prop::collection::vec(any::<bool>(), 32),
        width in 0.01f32..0.6,
        segments in 1u32..5,
        profile in 0.05f32..0.9,
    ) {
        let before = decorate(build(&b));
        let mut m = before.clone();
        let vs: Vec<VertId> = m.vertices().filter(|v| pick[v.index() % pick.len()]).collect();
        bevel_vertices(&mut m, &vs, width, segments, profile, &BevelOptions::default()).unwrap();
        check_common(&before, &m);
        check_flips(&before, &m, matches!(b, Base::Cube) && profile >= 0.25);
    }
}
