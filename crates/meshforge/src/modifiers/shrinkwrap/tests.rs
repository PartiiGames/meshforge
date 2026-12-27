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

#[test]
fn project_onto_a_copy_of_itself_stays() {
    // Every vertex lies on the target: projecting backwards or both ways,
    // along the normals or an axis, with or without an offset, moves
    // nothing (Blender's Shrinkwrap leaves such a host in place: probe 3).
    let t = Mesh::uv_sphere(1.0, 24, 12);
    for (negative, positive, axis, offset) in [
        (true, false, None, 0.0),
        (true, true, None, 0.0),
        (true, false, None, 0.05),
        (true, true, None, 0.05),
        (true, true, Some([0.0, 0.0, 1.0]), 0.0),
    ] {
        let mut m = t.clone();
        let o = WrapOptions {
            method: WrapMethod::Project,
            negative,
            positive,
            axis,
            offset,
            ..Default::default()
        };
        let r = shrinkwrap_to(&mut m, &t, &o);
        assert_eq!((r.moved, r.missed), (0, 0), "{o:?}");
        assert_eq!(m.positions(), t.positions(), "{o:?}");
    }
}

#[test]
fn on_surface_points_stay_far_from_the_origin() {
    // Edge midpoints of a sphere moved far from the origin lie on it only
    // to f32 rounding of the large coordinates. The host is each face's
    // polygon of edge midpoints (unshared, so every host vertex has its
    // face's normal): projecting backwards along it must hit the surface at
    // distance 0 and leave every vertex.
    for shift in [0.0f32, 50.0, 500.0, -3000.0] {
        let mut t = Mesh::uv_sphere(1.0, 24, 12);
        for p in t.positions_mut() {
            p[0] += shift;
        }
        let mut mids = Vec::new();
        let mut faces = Vec::new();
        for f in t.faces() {
            let vs: Vec<Point3> = t.face_vertices(f).map(|v| t.position(v)).collect();
            let first = mids.len() as u32;
            for k in 0..vs.len() {
                let (a, b) = (vs[k], vs[(k + 1) % vs.len()]);
                mids.push([
                    (a[0] + b[0]) / 2.0,
                    (a[1] + b[1]) / 2.0,
                    (a[2] + b[2]) / 2.0,
                ]);
            }
            faces.push((first..mids.len() as u32).collect::<Vec<u32>>());
        }
        let host = Mesh::from_polygons(&mids, &faces).unwrap();
        for offset in [0.0, 0.05] {
            let mut m = host.clone();
            let o = WrapOptions {
                method: WrapMethod::Project,
                positive: false,
                negative: true,
                offset,
                ..Default::default()
            };
            let r = shrinkwrap_to(&mut m, &t, &o);
            assert_eq!((r.moved, r.missed), (0, 0), "shift {shift}, {o:?}");
            assert_eq!(m.positions(), host.positions(), "shift {shift}, {o:?}");
        }
    }
}

#[test]
fn rays_through_diagonals_and_vertices_match_blender() {
    let down = |pts: &[Point3], target: &Mesh, want: &[Point3], what: &str| {
        let mut m = points(pts);
        let o = WrapOptions {
            method: WrapMethod::Project,
            axis: Some([0.0, 0.0, 1.0]),
            positive: false,
            negative: true,
            ..Default::default()
        };
        let r = shrinkwrap_to(&mut m, target, &o);
        assert_eq!(r.missed, 0, "{what}");
        check(&m, want, &[], what);
    };
    // A quad (two triangles; rays through its diagonal, corners and edges).
    let quad = Mesh::from_polygons(
        &[
            [-1.0, -1.0, 0.0],
            [1.0, -1.0, 0.0],
            [1.0, 1.0, 0.0],
            [-1.0, 1.0, 0.0],
        ],
        &[&[0, 1, 2, 3][..]],
    )
    .unwrap();
    down(QUAD_RAYS_IN, &quad, QUAD_RAYS, "quad");
    // A fan of six triangles (rays through the shared vertices).
    let fan_v: Vec<Point3> = FAN_RAYS[..7].iter().map(|p| [p[0], p[1], 0.0]).collect();
    let fan_f: Vec<[u32; 3]> = (0..6).map(|k| [0, 1 + k, 1 + (k + 1) % 6]).collect();
    let fan_r: Vec<&[u32]> = fan_f.iter().map(|f| &f[..]).collect();
    let fan = Mesh::from_polygons(&fan_v, &fan_r).unwrap();
    // The probe's last ray went through the middle of a rim edge, which the
    // 6-decimal rounding of the data moves off the edge: use the probed
    // vertex rays, plus rays through the middle of every spoke (shared
    // edges; a straight drop, as every probed ray was).
    let mut rays = FAN_RAYS_IN[..7].to_vec();
    let mut want = FAN_RAYS[..7].to_vec();
    for k in 1..7 {
        let q = [fan_v[k][0] / 2.0, fan_v[k][1] / 2.0];
        rays.push([q[0], q[1], 1.0]);
        want.push([q[0], q[1], 0.0]);
    }
    down(&rays, &fan, &want, "fan");
}

#[test]
fn inside_and_outside_beside_a_zero_area_face() {
    // A closed 2-cube whose top front edge carries a zero-area triangle
    // (4, 5, 8) with 8 the edge's midpoint: points near it still get the
    // right side.
    let mut pos = cube().positions().to_vec();
    pos.push([0.0, -1.0, 1.0]);
    let tris: &[&[u32]] = &[
        &[0, 3, 2],
        &[0, 2, 1],
        &[0, 1, 5],
        &[0, 5, 4],
        &[4, 5, 8],
        &[4, 8, 7],
        &[8, 5, 6],
        &[8, 6, 7],
        &[1, 2, 6],
        &[1, 6, 5],
        &[2, 3, 7],
        &[2, 7, 6],
        &[3, 0, 4],
        &[3, 4, 7],
    ];
    let t = Mesh::from_polygons(&pos, tris).unwrap();
    assert!(t.boundary_loops().is_empty());
    let out_pt = [0.0, -1.02, 1.02]; // 0.028 outside the edge
    let in_pt = [0.0, -0.98, 0.98]; // 0.02 inside both faces
    let far_out = [0.0, -1.5, 1.5];
    let run = |p: Point3, snap: SnapMode| {
        let mut m = points(&[p]);
        let o = WrapOptions {
            snap,
            offset: 0.1,
            ..Default::default()
        };
        let r = shrinkwrap_to(&mut m, &t, &o);
        (m.positions()[0], r)
    };
    // Outside: the inside point goes 0.1 outside (through the front or the
    // top face: it is as near to both); the far point stays.
    let (q, _) = run(in_pt, SnapMode::Outside);
    assert!(
        (q[1] + 1.1).abs() < 1e-5 || (q[2] - 1.1).abs() < 1e-5,
        "{q:?}"
    );
    let (q, r) = run(far_out, SnapMode::Outside);
    assert_eq!((q, r.kept), (far_out, 1));
    // Inside: the outside point goes 0.1 inside; a point deep inside stays.
    let (q, _) = run(out_pt, SnapMode::Inside);
    assert!(q[1] > -1.0 && q[2] < 1.0, "{q:?}");
    let (q, r) = run([0.0, -0.5, 0.5], SnapMode::Inside);
    assert_eq!((q, r.kept), ([0.0, -0.5, 0.5], 1));
}

/// Phase times of the shrinkwrap_project_sphere and deform_bend_bar bench
/// rows (their inputs rebuilt here), for the perf track: run with
/// `--release --features rayon -- --ignored --nocapture`.
#[test]
#[ignore]
fn profile_bench_rows() {
    use std::time::Instant;
    let med = |f: &mut dyn FnMut()| {
        let mut v: Vec<f64> = (0..15)
            .map(|_| {
                let t = Instant::now();
                f();
                t.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        v.sort_by(f64::total_cmp);
        v[7]
    };
    let sphere = Mesh::uv_sphere(1.0, 448, 224);
    let cube = {
        let n = 32usize;
        let (mut p, mut f) = (Vec::new(), Vec::<Vec<u32>>::new());
        for axis in 0..3 {
            for side in [-0.6f32, 0.6] {
                let b = p.len() as u32;
                for j in 0..=n {
                    for i in 0..=n {
                        let mut q = [0.0; 3];
                        q[axis] = side;
                        q[(axis + 1) % 3] = -0.6 + 1.2 * i as f32 / n as f32;
                        q[(axis + 2) % 3] = -0.6 + 1.2 * j as f32 / n as f32;
                        p.push(q);
                    }
                }
                let w = (n + 1) as u32;
                for j in 0..n as u32 {
                    for i in 0..n as u32 {
                        let a = b + j * w + i;
                        f.push(if side > 0.0 { vec![a, a + 1, a + w + 1, a + w] } else { vec![a, a + w, a + w + 1, a + 1] });
                    }
                }
            }
        }
        // Unwelded sides are fine for timing the rays.
        Mesh::from_polygons(&p, &f).unwrap()
    };
    let mut out = Vec::new();
    out.push(("hash sphere", med(&mut || {
        std::hint::black_box(crate::modifiers::mesh_content_hash(&sphere));
    })));
    out.push(("copy positions", med(&mut || {
        std::hint::black_box(crate::modifiers::moved::copy(sphere.positions()));
    })));
    out.push(("vertex normals", med(&mut || {
        std::hint::black_box(sphere.vertex_normals());
    })));
    use super::target::WrapTarget;
    use crate::math::scale;
    out.push(("WrapTarget::new (side normals)", med(&mut || {
        std::hint::black_box(WrapTarget::new(&cube, true, true));
    })));
    out.push(("WrapTarget::new (face normals only)", med(&mut || {
        std::hint::black_box(WrapTarget::new(&cube, false, true));
    })));
    out.push(("WrapTarget::new (no normals)", med(&mut || {
        std::hint::black_box(WrapTarget::new(&cube, false, false));
    })));
    let tm = cube.to_tri_mesh();
    let tris: Vec<[u32; 3]> = tm.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    out.push(("Bvh::new (serial)", med(&mut || {
        std::hint::black_box(crate::weights::bvh::Bvh::new(&tm.positions, &tris));
    })));
    out.push(("Bvh::new_par 2048", med(&mut || {
        std::hint::black_box(crate::weights::bvh::Bvh::new_par(&tm.positions, &tris, 2048));
    })));
    let bvh = crate::weights::bvh::Bvh::new(&tm.positions, &tris);
    let nr = sphere.vertex_normals();
    let ps = sphere.positions().to_vec();
    let inf = f32::INFINITY;
    // Visits per ray of the padded walk.
    let mut cs = [0u64; 5];
    for v in 0..ps.len() {
        let c = bvh.padded_walk_counts(ps[v], scale(nr[v], -1.0), -1e-6, inf);
        for k in 0..5 {
            cs[k] += c[k] as u64;
        }
    }
    let per = |k: usize| cs[k] as f64 / ps.len() as f64;
    eprintln!(
        "PROFILE walk per ray: interior {:.2}, box tests {:.2}, leaves {:.2}, triangle tests {:.2}, accepted {:.2}",
        per(0), per(1), per(2), per(3), per(4)
    );
    // The walks agree bit for bit on these rays (normals and an axis).
    use crate::weights::bvh::{Bvh, RayHit};
    let pairs = bvh.pair_boxes();
    eprintln!("PROFILE pair boxes: {} KiB for {} triangles", pairs.memory_bytes() / 1024, tris.len());
    let hb = |h: Option<RayHit>| h.map(|h| (h.t.to_bits(), h.tri, h.bary.map(f32::to_bits)));
    for v in 0..ps.len() {
        for d in [scale(nr[v], -1.0), [0.0, 0.0, -1.0]] {
            let r = hb(bvh.intersect_closest_padded_ref(ps[v], d, -1e-6, inf));
            assert_eq!(r, hb(bvh.intersect_closest_padded(ps[v], d, -1e-6, inf)), "vertex {v}");
            assert_eq!(r, hb(bvh.intersect_closest_padded_serial_leaf(ps[v], d, -1e-6, inf)), "vertex {v}");
            assert_eq!(r, hb(bvh.intersect_closest_padded_pairs(&pairs, ps[v], d, -1e-6, inf)), "vertex {v}");
            assert_eq!(r, hb(bvh.intersect_closest_padded_pairs_serial_leaf(&pairs, ps[v], d, -1e-6, inf)), "vertex {v}");
        }
    }
    type Walk<'a> = Box<dyn Fn(&Bvh, Point3, crate::math::Vec3, f32, f32) -> Option<RayHit> + Sync + 'a>;
    let walks: [(&str, Walk); 5] = [
        ("old walk", Box::new(|b: &Bvh, o, d, a, z| b.intersect_closest_padded_ref(o, d, a, z))),
        ("new walk, leaf one by one", Box::new(|b: &Bvh, o, d, a, z| b.intersect_closest_padded_serial_leaf(o, d, a, z))),
        ("new walk", Box::new(|b: &Bvh, o, d, a, z| b.intersect_closest_padded(o, d, a, z))),
        ("pair walk, leaf one by one", Box::new(|b: &Bvh, o, d, a, z| b.intersect_closest_padded_pairs_serial_leaf(&pairs, o, d, a, z))),
        ("pair walk", Box::new(|b: &Bvh, o, d, a, z| b.intersect_closest_padded_pairs(&pairs, o, d, a, z))),
    ];
    for (name, w) in walks {
        let k: &'static str = Box::leak(format!("rays ({name}), 4 threads").into_boxed_str());
        out.push((k, med(&mut || {
            std::hint::black_box(crate::ops::util::collect(ps.len(), |v| w(&bvh, ps[v], scale(nr[v], -1.0), -1e-6, inf)));
        })));
        let k: &'static str = Box::leak(format!("rays ({name}), serial").into_boxed_str());
        out.push((k, med(&mut || {
            std::hint::black_box((0..ps.len()).map(|v| w(&bvh, ps[v], scale(nr[v], -1.0), -1e-6, inf)).collect::<Vec<_>>());
        })));
    }
    let o = WrapOptions {
        method: WrapMethod::Project,
        offset: 0.01,
        positive: false,
        negative: true,
        ..WrapOptions::default()
    };
    let wt = WrapTarget::new(&cube, false, false).unwrap();
    out.push(("ray_first collect (prebuilt target)", med(&mut || {
        std::hint::black_box(crate::ops::util::collect(ps.len(), |v| {
            wt.ray_first(ps[v], scale(nr[v], -1.0), inf, false, false)
        }));
    })));
    out.push(("write_runs rays (prebuilt target; + clone)", med(&mut || {
        let mut m = sphere.clone();
        let (t, pos) = crate::modifiers::moved::split(&mut m);
        std::hint::black_box(super::imp::write_runs(t, pos, |v, p, _| {
            match wt.ray_first(p, scale(nr[v], -1.0), inf, false, false) {
                Some((h, ..)) => Ok(h),
                None => Err(true),
            }
        }));
    })));
    out.push(("shrinkwrap_to, axis -z (no normals)", med(&mut || {
        let mut m = sphere.clone();
        let o = WrapOptions { axis: Some([0.0, 0.0, 1.0]), ..o };
        std::hint::black_box(shrinkwrap_to(&mut m, &cube, &o));
    })));
    // The whole wrap and the bench's path, each with the wrap's phases.
    use super::imp::prof;
    let phases = |label: &str| {
        let log = std::mem::take(&mut *prof::LOG.lock().unwrap());
        let mut names: Vec<&str> = Vec::new();
        for (n, _) in &log {
            if !names.contains(n) {
                names.push(n);
            }
        }
        for n in names {
            let mut v: Vec<f64> = log.iter().filter(|x| x.0 == n).map(|x| x.1).collect();
            v.sort_by(f64::total_cmp);
            eprintln!("PROFILE   [{label}] {n:<34} {:9.3} ms (median of {})", v[v.len() / 2], v.len());
        }
    };
    prof::LOG.lock().unwrap().clear();
    prof::ON.store(true, std::sync::atomic::Ordering::Relaxed);
    out.push(("shrinkwrap_to (whole)", med(&mut || {
        let mut m = sphere.clone();
        std::hint::black_box(shrinkwrap_to(&mut m, &cube, &o));
    })));
    phases("shrinkwrap_to");
    let kind = crate::modifiers::ModifierKind::Shrinkwrap {
        target: "target".into(),
        mode: WrapMethod::Project,
        snap: SnapMode::OnSurface,
        offset: 0.01,
        axis: None,
        positive: Some(false),
        negative: Some(true),
        cull: Some(CullFace::Off),
        invert_cull: None,
        limit: Some(0.0),
    };
    let ca = std::sync::Arc::new(cube.clone());
    out.push(("stack evaluate_view (bench path)", med(&mut || {
        let mut st = crate::modifiers::ModifierStack::new();
        st.push(kind.clone());
        st.set_operand("target", crate::modifiers::Operand::Mesh(ca.clone()));
        std::hint::black_box(st.evaluate_view(&sphere).stages.len());
    })));
    prof::ON.store(false, std::sync::atomic::Ordering::Relaxed);
    phases("stack");
    out.push(("  sphere clone (in the lines above)", med(&mut || {
        std::hint::black_box(sphere.clone());
    })));
    // deform_bend_bar's input: 64 vertices a ring, 1601 rings.
    let bar = |scramble: bool| {
        let (m, r) = (16usize, 1600usize);
        let s = 4 * m;
        let nv = s * (r + 1);
        let perm = |i: usize| if scramble { i * 7919 % nv } else { i };
        let mut p = vec![[0.0f32; 3]; nv];
        for k in 0..=r {
            for i in 0..s {
                let (side, j) = (i / m, (i % m) as f32 / m as f32);
                let h = 0.25f32;
                let q = match side {
                    0 => [-h + 2.0 * h * j, -h],
                    1 => [h, -h + 2.0 * h * j],
                    2 => [h - 2.0 * h * j, h],
                    _ => [-h, h - 2.0 * h * j],
                };
                p[perm(k * s + i)] = [q[0], q[1], -2.0 + 4.0 * k as f32 / r as f32];
            }
        }
        let mut f: Vec<Vec<u32>> = Vec::new();
        for k in 0..r {
            for i in 0..s {
                let a = k * s + i;
                let b = k * s + (i + 1) % s;
                f.push([a, b, b + s, a + s].map(|x| perm(x) as u32).to_vec());
            }
        }
        Mesh::from_polygons(&p, &f).unwrap()
    };
    let bp = crate::modifiers::deform::SimpleDeformParams {
        angle_deg: Some(90.0),
        axis: crate::modifiers::ModAxis::X,
        ..crate::modifiers::deform::SimpleDeformParams::new(crate::modifiers::deform::SimpleDeformMode::Bend)
    };
    for (name, scr) in [("bend bar (rings in order)", false), ("bend bar (scrambled: no shared angles)", true)] {
        let b = bar(scr);
        out.push((name, med(&mut || {
            let mut m = b.clone();
            std::hint::black_box(crate::modifiers::deform::simple_deform(&mut m, &bp).unwrap());
        })));
    }
    let b = bar(false);
    out.push(("  bar clone (in the lines above)", med(&mut || {
        std::hint::black_box(b.clone());
    })));
    out.push(("hash bar", med(&mut || {
        std::hint::black_box(crate::modifiers::mesh_content_hash(&b));
    })));
    for (k, v) in out {
        eprintln!("PROFILE {k:<40} {v:9.3} ms");
    }
}
