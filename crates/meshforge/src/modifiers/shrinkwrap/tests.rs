//! Shrinkwrap tests against Blender's Shrinkwrap modifier on small inputs
//! (its outputs, read back as data).

use super::*;
use crate::math::Point3;
use crate::mesh::Mesh;

include!("blender_data.rs");

/// The probe target: a 2 x 2 x 2 cube at the origin.
fn cube() -> Mesh {
    Mesh::from_polygons(
        &[
            [-1.0, -1.0, -1.0],
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, -1.0],
            [-1.0, -1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
        ],
        &[
            &[0, 3, 2, 1][..],
            &[4, 5, 6, 7],
            &[0, 1, 5, 4],
            &[1, 2, 6, 5],
            &[2, 3, 7, 6],
            &[3, 0, 4, 7],
        ],
    )
    .unwrap()
}

fn points(ps: &[Point3]) -> Mesh {
    let mut m = Mesh::new();
    for &p in ps {
        m.add_vertex(p);
    }
    m
}

const PROBE: [Point3; 7] = [
    [0.0, 0.0, 3.0],
    [0.0, 0.0, 0.5],
    [2.0, 2.0, 2.0],
    [0.5, 0.5, 0.9],
    [0.3, 0.2, -1.5],
    [0.0, 1.5, 0.2],
    [0.9, 0.95, 0.99],
];

fn snap_of(s: &str) -> SnapMode {
    match s {
        "ON_SURFACE" => SnapMode::OnSurface,
        "INSIDE" => SnapMode::Inside,
        "OUTSIDE" => SnapMode::Outside,
        "OUTSIDE_SURFACE" => SnapMode::OutsideSurface,
        "ABOVE_SURFACE" => SnapMode::AboveSurface,
        _ => panic!("{s}"),
    }
}

fn check(got: &Mesh, want: &[Point3], skip: &[usize], what: &str) {
    for (i, w) in want.iter().enumerate() {
        if skip.contains(&i) {
            continue;
        }
        let g = got.positions()[i];
        assert!(
            (0..3).all(|k| (g[k] - w[k]).abs() < 2e-4),
            "{what}: vertex {i} at {g:?}, Blender {w:?}"
        );
    }
}

#[test]
fn points_onto_a_cube_match_blender() {
    let t = cube();
    let mut n = 0;
    for &(method, snap, offset, want) in POINTS {
        let mut o = WrapOptions {
            offset,
            ..Default::default()
        };
        // Nearest vertex: points 0, 1 and 5 lie as near to several corners
        // (Blender and we break the tie differently).
        let mut skip: &[usize] = &[];
        match method {
            "NEAREST_SURFACEPOINT" => o.snap = snap_of(snap),
            "PROJECT" => {
                o.method = WrapMethod::Project;
                o.snap = snap_of(snap);
                o.axis = Some([0.0, 0.0, 1.0]);
                o.negative = true;
            }
            "NEAREST_VERTEX" => {
                o.method = WrapMethod::NearestVertex;
                skip = &[0, 1, 5];
            }
            _ => panic!("{method}"),
        }
        let mut m = points(&PROBE);
        shrinkwrap_to(&mut m, &t, &o);
        check(&m, want, skip, &format!("{method} {snap} {offset}"));
        n += 1;
    }
    assert_eq!(n, 22);
    for &(snap, offset, want) in POINTS2 {
        let mut m = points(&[
            [0.0, 0.0, 1.0],
            [0.3, 0.2, 1.0],
            [0.0, 0.0, 3.0],
            [0.5, 0.5, 0.9],
        ]);
        let o = WrapOptions {
            offset,
            snap: snap_of(snap),
            ..Default::default()
        };
        shrinkwrap_to(&mut m, &t, &o);
        check(&m, want, &[], &format!("surface points {snap} {offset}"));
    }
    // A vertex on a target vertex gets no offset.
    let mut m = points(&[[1.0, 1.0, 1.0], [0.0, 0.0, 2.0]]);
    let o = WrapOptions {
        method: WrapMethod::NearestVertex,
        offset: 0.1,
        ..Default::default()
    };
    shrinkwrap_to(&mut m, &t, &o);
    check(&m, NV_ON_VERTEX, &[1], "on a vertex");
}

#[test]
fn smooth_target_normals_match_blender() {
    let f: Vec<&[u32]> = ICO_F.iter().map(|x| &x[..]).collect();
    let ico = Mesh::from_polygons(ICO_V, &f).unwrap();
    for (snap, want) in [
        (SnapMode::OnSurface, ICO_ON_SURFACE),
        (SnapMode::OutsideSurface, ICO_OUTSIDE_SURFACE),
        (SnapMode::AboveSurface, ICO_ABOVE_SURFACE),
    ] {
        let mut m = points(&[[0.2, 0.1, 0.3], [0.9, 0.3, 0.6], [0.1, 0.0, 1.5]]);
        let o = WrapOptions {
            offset: 0.1,
            snap,
            ..Default::default()
        };
        shrinkwrap_to(&mut m, &ico, &o);
        check(&m, want, &[], &format!("ico {snap:?}"));
    }
}

/// The probe grid: 3 x 3 vertices at z = 2.5 over the cube, the centre one
/// pulled down to z = -2.5.
fn probe_grid() -> Mesh {
    let mut pos = Vec::new();
    for j in 0..3 {
        for i in 0..3 {
            pos.push([
                (-0.5 + 0.5 * i as f32) * 0.8 + 0.05,
                (-0.5 + 0.5 * j as f32) * 0.8,
                2.5,
            ]);
        }
    }
    pos[4] = [0.05, 0.0, -2.5];
    Mesh::from_polygons(
        &pos,
        &[
            &[0, 1, 4, 3][..],
            &[1, 2, 5, 4],
            &[3, 4, 7, 6],
            &[4, 5, 8, 7],
        ],
    )
    .unwrap()
}

#[test]
fn projection_matches_blender() {
    let t = cube();
    let z = Some([0.0, 0.0, 1.0]);
    let p = |f: &dyn Fn(&mut WrapOptions)| {
        let mut o = WrapOptions {
            method: WrapMethod::Project,
            axis: z,
            ..Default::default()
        };
        f(&mut o);
        o
    };
    for (o, want, what) in [
        (
            p(&|o| {
                o.positive = false;
                o.negative = true
            }),
            PROJ_Z_NEG,
            "z negative",
        ),
        (p(&|_| {}), PROJ_Z_POS, "z positive"),
        (
            p(&|o| {
                o.negative = true;
                o.cull = CullFace::Back
            }),
            PROJ_Z_BOTH_CULLBACK,
            "cull back",
        ),
        (
            p(&|o| {
                o.negative = true;
                o.cull = CullFace::Front
            }),
            PROJ_Z_BOTH_CULLFRONT,
            "cull front",
        ),
        (
            p(&|o| {
                o.negative = true;
                o.cull = CullFace::Front;
                o.invert_cull = true
            }),
            PROJ_Z_BOTH_CULLFRONT_INV,
            "cull front, inverted",
        ),
        (
            p(&|o| {
                o.negative = true;
                o.axis = Some([1.0, 0.0, 1.0])
            }),
            PROJ_XZ,
            "x and z",
        ),
        (
            p(&|o| {
                o.negative = true;
                o.offset = 0.1
            }),
            PROJ_Z_BOTH_OFF,
            "offset",
        ),
        (
            p(&|o| {
                o.negative = true;
                o.offset = 0.1;
                o.snap = SnapMode::AboveSurface
            }),
            PROJ_Z_BOTH_OFF_ABOVE,
            "above surface",
        ),
    ] {
        let mut m = probe_grid();
        shrinkwrap_to(&mut m, &t, &o);
        check(&m, want, &[], what);
    }
    // Along each vertex's own normal: an octahedron inside the cube.
    let octa = Mesh::from_polygons(
        &[
            [0.5, 0.0, 0.0],
            [-0.5, 0.0, 0.0],
            [0.0, 0.5, 0.0],
            [0.0, -0.5, 0.0],
            [0.0, 0.0, 0.5],
            [0.0, 0.0, -0.5],
        ],
        &[
            &[0, 2, 4][..],
            &[2, 1, 4],
            &[1, 3, 4],
            &[3, 0, 4],
            &[2, 0, 5],
            &[1, 2, 5],
            &[3, 1, 5],
            &[0, 3, 5],
        ],
    )
    .unwrap();
    let n = |f: &dyn Fn(&mut WrapOptions)| {
        let mut o = WrapOptions {
            method: WrapMethod::Project,
            ..Default::default()
        };
        f(&mut o);
        o
    };
    for (o, want, what) in [
        (n(&|_| {}), OCTA_POS, "normal"),
        (
            n(&|o| {
                o.positive = false;
                o.negative = true
            }),
            OCTA_NEG,
            "normal, negative",
        ),
        (
            n(&|o| {
                o.negative = true;
                o.offset = 0.1
            }),
            OCTA_BOTH_OFF,
            "normal, offset",
        ),
        (
            n(&|o| o.cull = CullFace::Back),
            OCTA_POS_CULLBACK,
            "normal, cull back",
        ),
        (
            n(&|o| o.cull = CullFace::Front),
            OCTA_POS_CULLFRONT,
            "normal, cull front",
        ),
        (n(&|o| o.limit = 0.5), OCTA_POS_LIMIT, "normal, limit"),
    ] {
        let mut m = octa.clone();
        let r = shrinkwrap_to(&mut m, &t, &o);
        check(&m, want, &[], what);
        if o.cull == CullFace::Back {
            assert_eq!((r.moved, r.missed), (0, 6), "{what}");
        }
    }
    // A short limit misses.
    let mut m = octa.clone();
    let r = shrinkwrap_to(&mut m, &t, &n(&|o| o.limit = 0.4));
    assert_eq!((r.moved, r.missed), (0, 6));
}

#[test]
fn a_dense_sphere_lands_on_the_target() {
    // Every vertex of a sphere ends at `offset` from a smaller box.
    let t = cube();
    let mut m = Mesh::uv_sphere(2.0, 48, 24);
    let o = WrapOptions {
        offset: 0.05,
        ..Default::default()
    };
    let before = m.clone();
    let r = shrinkwrap_to(&mut m, &t, &o);
    assert_eq!(r.moved, m.num_vertices());
    let ft = crate::ops::fit::FitTarget::new(&t).unwrap();
    for v in m.vertices() {
        let d = ft.nearest(m.position(v)).unwrap().dist;
        assert!((d - 0.05).abs() < 1e-4, "{d}");
    }
    // Topology and ids unchanged; deleted slots stay untouched.
    assert_eq!(m.num_faces(), before.num_faces());
    let mut g = Mesh::uv_sphere(2.0, 8, 4);
    let last = crate::VertId(g.vertex_slots() as u32 - 1);
    let f: Vec<_> = g.vertex_faces(last).collect();
    for f in f {
        g.delete_face(f, true).unwrap();
    }
    assert!(!g.is_vertex_alive(last));
    let stale = g.positions()[last.index()];
    shrinkwrap_to(&mut g, &t, &o);
    assert_eq!(g.positions()[last.index()], stale);
}

#[test]
fn an_empty_target_moves_nothing() {
    let mut m = points(&PROBE);
    let r = shrinkwrap_to(&mut m, &Mesh::new(), &WrapOptions::default());
    assert_eq!(r, WrapReport::default());
    assert_eq!(m.positions(), &PROBE[..]);
}

#[test]
fn rays_through_box_edges_hit() {
    // A 1.2 box: rays from inside aimed exactly at its edges (where two
    // faces meet at right angles) must hit one of the two faces.
    let mut t = cube();
    for p in t.positions_mut() {
        *p = p.map(|x| x * 0.6);
    }
    for i in 0..40 {
        let f = i as f32 * 0.0137;
        let p = [-0.5987 + f, -0.5987 + 0.5 * f, 0.532 - f];
        let e = [0.6, 0.6, -0.533 + 0.7 * f];
        let mut m = points(&[p]);
        let o = WrapOptions {
            method: WrapMethod::Project,
            axis: Some(crate::math::sub(e, p)),
            ..Default::default()
        };
        let r = shrinkwrap_to(&mut m, &t, &o);
        assert_eq!((r.moved, r.missed), (1, 0), "ray {i} from {p:?}");
    }
}

#[test]
fn nearest_does_not_depend_on_vertex_order() {
    // The bounded searches start from the previous vertex's triangle:
    // reversing the order must give the same bits.
    let t = Mesh::uv_sphere(0.7, 40, 20);
    let m = Mesh::uv_sphere(1.0, 64, 32);
    let ps: Vec<Point3> = m.vertices().map(|v| m.position(v)).collect();
    let rev: Vec<Point3> = ps.iter().rev().copied().collect();
    let o = WrapOptions {
        offset: 0.01,
        ..Default::default()
    };
    let (mut a, mut b) = (points(&ps), points(&rev));
    shrinkwrap_to(&mut a, &t, &o);
    shrinkwrap_to(&mut b, &t, &o);
    let n = ps.len();
    for i in 0..n {
        assert_eq!(a.positions()[i], b.positions()[n - 1 - i], "vertex {i}");
    }
}
