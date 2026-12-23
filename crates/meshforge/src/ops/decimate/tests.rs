use super::quality::{compare, QualityOptions};
use super::*;
use crate::attr::{AttrData, AttrDomain, AttrKind};
use crate::skin::Influence;
use crate::Point3;

fn q() -> QualityOptions {
    QualityOptions {
        samples: 20_000,
        seed: 1,
    }
}

/// Grid in z = 0 with UVs split along x = 0.5 (two charts: a seam).
pub(super) fn seam_grid(n: u32) -> Mesh {
    let mut m = Mesh::grid(n, n, 1.0, 1.0);
    let uv = m.attr(AttrDomain::Corner, "uv0").cloned();
    let mut uv = uv.unwrap_or_else(|| AttrData::new(AttrKind::Vec2, m.halfedge_slots()));
    let faces: Vec<_> = m.faces().collect();
    for f in faces {
        let c = m.face_centroid(f);
        let right = c[0] > 0.0;
        for h in m.face_halfedges(f).collect::<Vec<_>>() {
            let p = m.position(m.from_vertex(h));
            let u = p[0] + 0.5;
            let v = p[1] + 0.5;
            let val = if right {
                [0.6 + 0.4 * (u - 0.5) * 2.0, v]
            } else {
                [u, v]
            };
            uv.as_vec2_mut().unwrap()[h.index()] = val;
        }
    }
    m.set_attr(AttrDomain::Corner, "uv0", uv).unwrap();
    m
}

/// Sphere with deterministic radial noise of relative amplitude `amp`.
pub(super) fn noisy_sphere(seg: u32, rings: u32, amp: f32) -> Mesh {
    let mut m = Mesh::uv_sphere(1.0, seg, rings);
    let mut s = 12345u32;
    for p in m.positions_mut() {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        let r = 1.0 + amp * ((s % 2001) as f32 / 1000.0 - 1.0);
        *p = [p[0] * r, p[1] * r, p[2] * r];
    }
    m
}

fn check_consistent(m: &Mesh) {
    m.validate().unwrap();
    for d in [AttrDomain::Vertex, AttrDomain::Corner, AttrDomain::Face] {
        for n in m.attr_names(d) {
            assert_eq!(m.attr(d, n).unwrap().len(), m.domain_len(d), "{n}");
        }
    }
    for f in m.faces() {
        assert_eq!(m.face_degree(f), 3);
    }
}

#[test]
fn sphere_half() {
    let src = Mesh::uv_sphere(1.0, 64, 32);
    let mut m = src.clone();
    let r = decimate(
        &mut m,
        DecimateTarget::Ratio(0.5),
        &DecimateOptions::default(),
    )
    .unwrap();
    check_consistent(&m);
    assert_eq!(r.triangles_before, 64 * 32 * 2 - 128);
    assert!(r.reached_target);
    assert!(r.triangles_after <= r.target_triangles);
    assert!(r.triangles_after + 2 >= r.target_triangles);
    let rep = compare(&src, &m, &q());
    assert_eq!(rep.flipped_faces, 0);
    assert!(rep.hausdorff < 0.005, "{rep:?}");
    // The UV seam (u = 0 / 1 meridian) survives.
    assert!(rep.seam_max_dev < 1e-4, "{rep:?}");
    assert!(rep.uv_stretch_simplified.unwrap() < 1.2 * rep.uv_stretch_reference.unwrap());
}

#[test]
fn sphere_tenth_and_triangle_target() {
    let src = Mesh::uv_sphere(1.0, 64, 32);
    let mut m = src.clone();
    let r = decimate(
        &mut m,
        DecimateTarget::Triangles(400),
        &DecimateOptions::default(),
    )
    .unwrap();
    check_consistent(&m);
    assert!(
        r.triangles_after == 400 || r.triangles_after == 399,
        "{r:?}"
    );
    let rep = compare(&src, &m, &q());
    assert_eq!(rep.flipped_faces, 0);
    assert!(rep.hausdorff < 0.03, "{rep:?}");
}

#[test]
fn error_target_stops() {
    let src = Mesh::uv_sphere(1.0, 64, 32);
    let mut m = src.clone();
    let r = decimate(
        &mut m,
        DecimateTarget::Error(0.002),
        &DecimateOptions::default(),
    )
    .unwrap();
    check_consistent(&m);
    assert!(r.triangles_after < r.triangles_before);
    assert!(r.max_error <= 0.002);
    let mut m2 = src.clone();
    let r2 = decimate(
        &mut m2,
        DecimateTarget::Error(0.01),
        &DecimateOptions::default(),
    )
    .unwrap();
    assert!(r2.triangles_after < r.triangles_after);
}

#[test]
fn grid_boundary_is_kept() {
    // Bumped so the grid is not trivially planar.
    let mut src2 = Mesh::grid(40, 40, 2.0, 2.0);
    for p in src2.positions_mut() {
        p[2] = 0.1 * (p[0] * 3.0).sin() * (p[1] * 2.0).cos();
    }
    let mut m = src2.clone();
    let o = DecimateOptions {
        uv_weight: 0.0,
        ..Default::default()
    };
    let r = decimate(&mut m, DecimateTarget::Ratio(0.2), &o).unwrap();
    check_consistent(&m);
    assert!(r.reached_target);
    let rep = compare(&src2, &m, &q());
    assert_eq!(rep.flipped_faces, 0);
    assert!(rep.boundary_max_dev < 1e-3, "{rep:?}");
    // The four corners stay.
    for c in [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]] {
        assert!(m.vertices().any(|v| {
            let p = m.position(v);
            (p[0] - c[0]).abs() < 1e-6 && (p[1] - c[1]).abs() < 1e-6
        }));
    }
}

#[test]
fn uv_seam_collapses_only_along_itself() {
    let src = seam_grid(30);
    let mut m = src.clone();
    let r = decimate(
        &mut m,
        DecimateTarget::Ratio(0.1),
        &DecimateOptions::default(),
    )
    .unwrap();
    check_consistent(&m);
    assert!(r.reached_target, "{r:?}");
    let rep = compare(&src, &m, &q());
    assert!(rep.seam_max_dev < 1e-6, "{rep:?}");
    assert!(rep.seam_length.1 > 0.99 * rep.seam_length.0, "{rep:?}");
    // Every seam corner still has UVs from its own chart.
    let uv = m
        .attr(AttrDomain::Corner, "uv0")
        .unwrap()
        .as_vec2()
        .unwrap();
    for f in m.faces() {
        let c = m.face_centroid(f);
        for h in m.face_halfedges(f) {
            let u = uv[h.index()][0];
            if c[0] > 0.0 {
                assert!(u >= 0.6 - 1e-4, "right chart u = {u}");
            } else {
                assert!(u <= 0.5 + 1e-4, "left chart u = {u}");
            }
        }
    }
}

#[test]
fn locked_vertices_and_faces_stay() {
    let src = noisy_sphere(48, 24, 0.02);
    let mut m = src.clone();
    let lockf: Vec<FaceId> = src.faces().take(200).collect();
    let mut lockv: Vec<VertId> = Vec::new();
    for &f in &lockf {
        lockv.extend(src.face_vertices(f));
    }
    let o = DecimateOptions {
        locked_faces: lockf.clone(),
        ..Default::default()
    };
    let r = decimate(&mut m, DecimateTarget::Ratio(0.2), &o).unwrap();
    check_consistent(&m);
    for v in lockv {
        let nv = r.vertex_map[v.index()].expect("locked vertex survives");
        assert_eq!(m.position(nv), src.position(v));
    }
}

#[test]
fn skin_weights_interpolated_and_normalised() {
    let mut src = Mesh::uv_sphere(1.0, 48, 24);
    let mut w = SkinWeights::new(src.vertex_slots());
    for v in src.vertices().collect::<Vec<_>>() {
        let y = src.position(v)[1];
        let t = (y * 0.5 + 0.5).clamp(0.0, 1.0);
        w.set(
            v.index(),
            &[
                Influence { bone: 1, weight: t },
                Influence {
                    bone: 2,
                    weight: 1.0 - t,
                },
            ],
        )
        .unwrap();
    }
    src.set_skin_weights(w).unwrap();
    let mut m = src.clone();
    decimate(
        &mut m,
        DecimateTarget::Ratio(0.15),
        &DecimateOptions::default(),
    )
    .unwrap();
    check_consistent(&m);
    let sk = m.skin_weights().unwrap();
    for v in m.vertices() {
        let s: f32 = sk.get(v.index()).iter().map(|i| i.weight).sum();
        assert!((s - 1.0).abs() < 1e-4, "sum {s}");
    }
    let rep = compare(&src, &m, &q());
    assert!(rep.weight_error_mean.unwrap() < 0.01, "{rep:?}");
    assert!(rep.weight_error_max.unwrap() < 0.05, "{rep:?}");
}

#[test]
fn quads_and_ngons_are_triangulated() {
    let src = Mesh::cylinder(1.0, 2.0, 64, true);
    let mut m = src.clone();
    let r = decimate(
        &mut m,
        DecimateTarget::Ratio(0.3),
        &DecimateOptions::default(),
    )
    .unwrap();
    check_consistent(&m);
    assert!(r.reached_target, "{r:?}");
    let rep = compare(&src, &m, &q());
    assert_eq!(rep.flipped_faces, 0);
}

#[test]
fn nonmanifold_input_works() {
    // Three fins on one edge, plus a bow-tie vertex: the builder cuts/splits them.
    let p: Vec<Point3> = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.5, 1.0, 0.0],
        [0.5, -1.0, 0.0],
        [0.5, 0.0, 1.0],
        [2.0, 1.0, 0.0],
        [2.0, -1.0, 0.0],
    ];
    let f = vec![
        vec![0u32, 1, 2],
        vec![1, 0, 3],
        vec![0, 1, 4],
        vec![1, 5, 6],
    ];
    let src = Mesh::from_polygons(&p, &f).unwrap();
    let mut m = src.clone();
    decimate(
        &mut m,
        DecimateTarget::Triangles(1),
        &DecimateOptions::default(),
    )
    .unwrap();
    check_consistent(&m);
    // Subdivided version of a non-manifold mesh.
    let mut big = noisy_sphere(32, 16, 0.0);
    let n = big.num_faces();
    let tri = big.to_triangles();
    let mut tris: Vec<[u32; 3]> = tri.clone();
    tris.push(tri[0]);
    tris.push(tri[n / 2]);
    big = Mesh::from_polygons(big.positions(), &tris).unwrap();
    let mut m = big.clone();
    decimate(
        &mut m,
        DecimateTarget::Ratio(0.25),
        &DecimateOptions::default(),
    )
    .unwrap();
    check_consistent(&m);
}

#[test]
fn tiny_meshes_never_degenerate() {
    for target in [0usize, 1, 2, 4] {
        let mut m = Mesh::cube(1.0);
        decimate(
            &mut m,
            DecimateTarget::Triangles(target),
            &DecimateOptions::default(),
        )
        .unwrap();
        check_consistent(&m);
        assert!(m.num_faces() >= 4);
        let tri = Mesh::from_triangles(&[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], &[0, 1, 2])
            .unwrap();
        let keep = DecimateOptions {
            keep_shells: true,
            ..Default::default()
        };
        let mut t = tri.clone();
        decimate(&mut t, DecimateTarget::Triangles(target), &keep).unwrap();
        check_consistent(&t);
        assert_eq!(t.num_faces(), 1);
        // Without keep_shells an open shell may erode away entirely.
        let mut t = tri.clone();
        decimate(
            &mut t,
            DecimateTarget::Triangles(target),
            &DecimateOptions::default(),
        )
        .unwrap();
        check_consistent(&t);
        assert_eq!(t.num_faces(), if target == 0 { 0 } else { 1 });
    }
    let mut e = Mesh::new();
    let r = decimate(
        &mut e,
        DecimateTarget::Ratio(0.5),
        &DecimateOptions::default(),
    )
    .unwrap();
    assert_eq!(r.triangles_after, 0);
}

#[test]
fn feature_edges_are_kept() {
    // A finely tessellated cube (12 x 12 x 2 triangles per side).
    let mut pos = Vec::new();
    let mut faces: Vec<[u32; 3]> = Vec::new();
    let n = 12u32;
    let sides: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([-1., -1., 1.], [2., 0., 0.], [0., 2., 0.]),
        ([1., -1., -1.], [-2., 0., 0.], [0., 2., 0.]),
        ([1., -1., 1.], [0., 0., -2.], [0., 2., 0.]),
        ([-1., -1., -1.], [0., 0., 2.], [0., 2., 0.]),
        ([-1., 1., 1.], [2., 0., 0.], [0., 0., -2.]),
        ([-1., -1., -1.], [2., 0., 0.], [0., 0., 2.]),
    ];
    for (o, a, b) in sides {
        let base = pos.len() as u32;
        for j in 0..=n {
            for i in 0..=n {
                let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
                pos.push([
                    o[0] + a[0] * u + b[0] * v,
                    o[1] + a[1] * u + b[1] * v,
                    o[2] + a[2] * u + b[2] * v,
                ]);
            }
        }
        for j in 0..n {
            for i in 0..n {
                let v = base + j * (n + 1) + i;
                faces.push([v, v + 1, v + n + 2]);
                faces.push([v, v + n + 2, v + n + 1]);
            }
        }
    }
    let mut cube = Mesh::from_polygons(&pos, &faces).unwrap();
    crate::ops::merge_by_distance(&mut cube, 1e-5);
    cube.validate().unwrap();
    let mut m = cube.clone();
    let o = DecimateOptions {
        feature_angle_deg: Some(30.0),
        ..Default::default()
    };
    decimate(&mut m, DecimateTarget::Triangles(12), &o).unwrap();
    check_consistent(&m);
    let rep = compare(&cube, &m, &q());
    assert!(rep.hausdorff < 1e-4, "{rep:?} {}", m.num_faces());
}

#[test]
fn invalid_arguments() {
    let mut m = Mesh::cube(1.0);
    let o = DecimateOptions::default();
    for t in [
        DecimateTarget::Ratio(0.0),
        DecimateTarget::Ratio(1.5),
        DecimateTarget::Ratio(f32::NAN),
        DecimateTarget::Error(-1.0),
    ] {
        assert!(matches!(
            decimate(&mut m, t, &o),
            Err(DecimateError::InvalidTarget(_))
        ));
    }
    let bad = DecimateOptions {
        max_influences: 0,
        ..Default::default()
    };
    assert!(decimate(&mut m, DecimateTarget::Ratio(0.5), &bad).is_err());
    let bad = DecimateOptions {
        locked_vertices: vec![VertId(999)],
        ..Default::default()
    };
    assert!(matches!(
        decimate(&mut m, DecimateTarget::Ratio(0.5), &bad),
        Err(DecimateError::DeadElement(_))
    ));
}

/// A wavy grid with a UV seam at x = 0 (like `seam_grid`, not flat).
fn wavy_seam_grid(n: u32) -> Mesh {
    let mut m = seam_grid(n);
    for p in m.positions_mut() {
        p[2] = 0.08 * (6.0 * p[0]).sin() * (4.0 * p[1]).cos();
    }
    m
}

#[test]
fn seams_off_lets_seams_move() {
    let src = wavy_seam_grid(40);
    let mut on = src.clone();
    let mut off = src.clone();
    let o = DecimateOptions {
        preserve_seams: false,
        ..Default::default()
    };
    decimate(&mut on, DecimateTarget::Ratio(0.05), &Default::default()).unwrap();
    let r = decimate(&mut off, DecimateTarget::Ratio(0.05), &o).unwrap();
    check_consistent(&off);
    assert!(r.reached_target, "{r:?}");
    let (a, b) = (compare(&src, &on, &q()), compare(&src, &off, &q()));
    // Kept exactly with seams on, free to move with seams off...
    assert!(a.seam_max_dev < 1e-6, "{a:?}");
    assert!(b.seam_max_dev > 1e-4, "{b:?}");
    // ...at a similar shape error (the seam here is a straight line, so
    // keeping it costs little), with UVs finite and not stretched.
    assert!(b.hausdorff <= a.hausdorff * 1.5, "on {a:?}\noff {b:?}");
    assert!(b.mean <= a.mean * 1.2, "on {a:?}\noff {b:?}");
    let s = b.uv_stretch_simplified.unwrap();
    assert!(s.is_finite() && s < 2.0, "{b:?}");
    let uv = off.attr(AttrDomain::Corner, "uv0").unwrap().as_vec2().unwrap();
    for f in off.faces() {
        for h in off.face_halfedges(f) {
            assert!(uv[h.index()].iter().all(|x| x.is_finite()));
        }
    }
}

/// A sphere plus two small open cards (2 triangles each): one lying on the
/// sphere, one far from it.
fn sphere_with_cards() -> (Mesh, usize) {
    let mut s = Mesh::uv_sphere(1.0, 32, 16);
    s.discard_attr(AttrDomain::Corner, "uv0");
    let mut pos: Vec<Point3> = s.positions().to_vec();
    let mut idx: Vec<u32> = s
        .triangulate()
        .iter()
        .flat_map(|t| t.map(|h| s.from_vertex(h).raw()))
        .collect();
    let sphere_tris = idx.len() / 3;
    for (z, w) in [(1.002f32, 0.05f32), (1.8, 0.05)] {
        let b = pos.len() as u32;
        pos.extend([[-w, -w, z], [w, -w, z], [w, w, z], [-w, w, z]]);
        idx.extend([b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    (Mesh::from_triangles(&pos, &idx).unwrap(), sphere_tris)
}

#[test]
fn far_small_shells_stay() {
    let (src, sphere_tris) = sphere_with_cards();
    let mut m = src.clone();
    let r = decimate(
        &mut m,
        DecimateTarget::Triangles(sphere_tris / 8),
        &DecimateOptions::default(),
    )
    .unwrap();
    check_consistent(&m);
    assert!(r.reached_target, "{r:?}");
    let has_card = |z: f32| {
        m.faces().any(|f| {
            m.face_vertices(f)
                .all(|v| (m.position(v)[2] - z).abs() < 0.01 && m.position(v)[0].abs() < 0.06)
        })
    };
    // Removing the far card would leave a 0.8-unit hole: it stays (the
    // card lying on the surface may go or stay; either costs little).
    assert!(has_card(1.8));
    let rep = compare(&src, &m, &q());
    assert!(rep.hausdorff < 0.02, "{rep:?}");
}

#[test]
fn hausdorff_guard_bounds_the_error() {
    // A noisy sphere at a tenth: the tracked-point guard keeps the
    // two-sided Hausdorff distance close to the reported error.
    let src = noisy_sphere(64, 32, 0.01);
    let mut m = src.clone();
    let r = decimate(&mut m, DecimateTarget::Ratio(0.1), &Default::default()).unwrap();
    check_consistent(&m);
    let rep = compare(&src, &m, &q());
    assert!(rep.hausdorff < 0.006, "{rep:?}");
    assert!(r.max_error > 0.0 && r.max_error < 0.01, "{r:?}");
}

#[test]
fn quadric_only_mode_still_works() {
    let src = noisy_sphere(64, 32, 0.01);
    let mut m = src.clone();
    let o = DecimateOptions {
        hausdorff_guard: false,
        ..Default::default()
    };
    let r = decimate(&mut m, DecimateTarget::Ratio(0.1), &o).unwrap();
    check_consistent(&m);
    assert!(r.reached_target, "{r:?}");
    let rep = compare(&src, &m, &q());
    assert!(rep.hausdorff < 0.02, "{rep:?}");
}
