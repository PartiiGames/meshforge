use super::*;

fn quad_at(x0: f32) -> Mesh {
    // A unit quad in XY facing +Z, x from x0 to x0 + 1, y -0.5..0.5.
    let mut m = Mesh::grid(1, 1, 1.0, 1.0);
    for p in m.positions_mut() {
        p[0] += x0 + 0.5;
    }
    m
}

fn volume(m: &Mesh) -> f64 {
    m.to_triangles()
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|v| m.positions()[v as usize].map(|x| x as f64));
            (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.0
        })
        .sum()
}

fn opts(angle: f32, steps: u32) -> SpinOptions {
    SpinOptions {
        angle_deg: angle,
        steps,
        ..Default::default()
    }
}

#[test]
fn full_turn_of_a_loose_quad_is_a_closed_outward_ring() {
    let mut m = quad_at(1.0);
    let r = spin(&mut m, &[FaceId(0)], &opts(360.0, 8)).unwrap();
    m.validate().unwrap();
    assert!(r.joined && r.flipped && !r.start_cap);
    assert_eq!((m.num_vertices(), m.num_faces()), (32, 32));
    assert_eq!(r.walls, 32);
    assert!(r.end_faces.is_empty());
    assert!(m.boundary_loops().is_empty());
    assert_eq!(m.euler_characteristic(), 0);
    // An octagonal square ring around Y, major radius 1.5: area x the
    // octagon's centroid path (1.5 x 8 sin(pi/8) ... between 8.4 and 9.5).
    let v = volume(&m);
    assert!(v > 8.0 && v < 9.5, "{v}");
}

#[test]
fn partial_spin_gets_both_caps() {
    let mut m = quad_at(1.0);
    let r = spin(&mut m, &[FaceId(0)], &opts(90.0, 4)).unwrap();
    m.validate().unwrap();
    assert!(!r.joined && r.start_cap);
    assert_eq!((m.num_vertices(), m.num_faces()), (20, 18));
    assert!(m.boundary_loops().is_empty());
    assert_eq!(m.euler_characteristic(), 2);
    assert!(volume(&m) > 0.0);
    assert_eq!(r.end_faces.len(), 1);
    // The end cap is the quad turned 90 degrees about +Y: x -> -z.
    let c = m.face_centroid(r.end_faces[0]);
    assert!(c[0].abs() < 1e-5 && (c[2] + 1.5).abs() < 1e-5, "{c:?}");
    // The other direction too.
    let mut n = quad_at(1.0);
    let r = spin(&mut n, &[FaceId(0)], &opts(-90.0, 4)).unwrap();
    n.validate().unwrap();
    assert!(!r.flipped);
    assert!(n.boundary_loops().is_empty());
    assert!(volume(&n) > 0.0);
}

#[test]
fn profile_on_the_axis_closes_into_a_cylinder() {
    let mut m = quad_at(0.0);
    let r = spin(&mut m, &[FaceId(0)], &opts(360.0, 8)).unwrap();
    m.validate().unwrap();
    assert_eq!(r.on_axis, 2);
    assert_eq!((m.num_vertices(), m.num_faces()), (18, 24));
    assert!(m.boundary_loops().is_empty());
    assert_eq!(m.euler_characteristic(), 2);
    let v = volume(&m);
    // An octagonal prism of circumradius 1, height 1: 2 sqrt 2.
    assert!((v - 2.0 * 2f64.sqrt()).abs() < 1e-4, "{v}");
}

#[test]
fn attached_region_stays_attached() {
    let mut m = Mesh::grid(2, 1, 2.0, 1.0);
    let r = spin(&mut m, &[FaceId(1)], &opts(90.0, 3)).unwrap();
    m.validate().unwrap();
    assert!(!r.start_cap && !r.flipped && !r.joined);
    assert_eq!((m.num_vertices(), m.num_faces()), (12, 11));
    assert_eq!(m.boundary_loops().len(), 1);
    assert!(r.face_map[0].is_some());
    assert_eq!(r.end_faces.len(), 1);
    assert_eq!(r.face_map[1], Some(r.end_faces[0]));
    // A full turn of an attached region does not join.
    let mut m = Mesh::grid(2, 1, 2.0, 1.0);
    let r = spin(&mut m, &[FaceId(1)], &opts(360.0, 6)).unwrap();
    assert!(!r.joined);
    m.validate().unwrap();
}

#[test]
fn screw_climbs_by_offset_per_turn() {
    let mut m = quad_at(1.0);
    let o = SpinOptions {
        angle_deg: 720.0,
        steps: 16,
        offset: 1.0,
        ..Default::default()
    };
    let r = spin(&mut m, &[FaceId(0)], &o).unwrap();
    m.validate().unwrap();
    assert!(!r.joined && r.start_cap);
    assert_eq!((m.num_vertices(), m.num_faces()), (68, 66));
    assert!(m.boundary_loops().is_empty());
    assert_eq!(m.euler_characteristic(), 2);
    assert!(volume(&m) > 0.0);
    let b = m.bounding_box().unwrap();
    assert!((b.max[1] - 2.5).abs() < 1e-5 && (b.min[1] + 0.5).abs() < 1e-5, "{b:?}");
}

#[test]
fn errors_and_determinism() {
    let mut m = quad_at(1.0);
    assert_eq!(spin(&mut m, &[], &opts(90.0, 4)), Err(SpinError::EmptyRegion));
    assert_eq!(spin(&mut m, &[FaceId(7)], &opts(90.0, 4)), Err(SpinError::EmptyRegion));
    assert_eq!(spin(&mut m, &[FaceId(0)], &opts(90.0, 0)), Err(SpinError::BadSteps(0)));
    assert_eq!(spin(&mut m, &[FaceId(0)], &opts(0.0, 4)), Err(SpinError::BadAngle));
    let o = SpinOptions {
        axis: [0.0; 3],
        ..Default::default()
    };
    assert_eq!(spin(&mut m, &[FaceId(0)], &o), Err(SpinError::BadAxis));
    assert_eq!(m, quad_at(1.0));
    let mut c = Mesh::cube(1.0);
    let all: Vec<FaceId> = c.faces().collect();
    assert_eq!(spin(&mut c, &all, &opts(90.0, 4)), Err(SpinError::NoBorder));
    let mut a = Mesh::uv_sphere(0.3, 8, 4);
    for p in a.positions_mut() {
        p[0] += 1.0;
    }
    let mut b = a.clone();
    // The upper half of the sphere (an open bowl).
    let region: Vec<FaceId> = a.faces().take(16).collect();
    spin(&mut a, &region, &opts(180.0, 7)).unwrap();
    spin(&mut b, &region, &opts(180.0, 7)).unwrap();
    assert_eq!(a, b);
    a.validate().unwrap();
    assert!(a.attr(crate::attr::AttrDomain::Corner, "uv0").is_some());
}

#[test]
fn loose_and_attached_groups_are_decided_apart() {
    // Face 1 of a two-quad strip (attached to face 0) plus a loose quad.
    let strip = Mesh::grid(2, 1, 2.0, 1.0);
    let loose = quad_at(3.0);
    let mut m = crate::ops::join_meshes(&[&strip, &loose]).unwrap();
    let r = spin(&mut m, &[FaceId(1), FaceId(2)], &opts(90.0, 3)).unwrap();
    m.validate().unwrap();
    // The loose quad got caps (and a flip, as alone); the strip did not.
    assert!(r.start_cap && r.flipped && !r.joined);
    assert_eq!((m.num_vertices(), m.num_faces()), (12 + 16, 11 + 14));
    // Only the strip stays open: the loose quad is a closed solid.
    assert_eq!(m.boundary_loops().len(), 1);
    assert_eq!(r.end_faces.len(), 2);
    // Same as spinning each on its own.
    let mut a = Mesh::grid(2, 1, 2.0, 1.0);
    spin(&mut a, &[FaceId(1)], &opts(90.0, 3)).unwrap();
    let mut b = quad_at(3.0);
    spin(&mut b, &[FaceId(0)], &opts(90.0, 3)).unwrap();
    assert!((volume(&m) - volume(&a) - volume(&b)).abs() < 1e-6);
}

#[test]
fn seams_survive_flipped_and_unflipped_sweeps() {
    for (angle, flips) in [(90.0, true), (-90.0, false)] {
        let mut m = quad_at(1.0);
        let edges: Vec<_> = m.edges().collect();
        for e in edges {
            m.set_seam(e, true);
        }
        let r = spin(&mut m, &[FaceId(0)], &opts(angle, 4)).unwrap();
        m.validate().unwrap();
        assert_eq!(r.flipped, flips);
        // The end cap keeps its four seams, the start cap its four.
        let end = r.end_faces[0];
        assert!(m.face_halfedges(end).all(|h| m.is_seam(h.edge())), "{angle}");
        assert_eq!(m.seam_edges().len(), 8, "{angle}");
    }
}

#[test]
fn reverse_corners_keeps_edges() {
    let s = Src::copy(0);
    let mut c = vec![(10, s, 1), (11, s, 2), (12, s, 3)];
    reverse_corners(&mut c);
    // Edge 1 ran 10 -> 11; reversed it runs 11 -> 10, leaving corner 11.
    let got: Vec<(u32, u32)> = c.iter().map(|x| (x.0, x.2)).collect();
    assert_eq!(got, vec![(12, 2), (11, 1), (10, 3)]);
}

#[test]
fn every_side_and_facing_sweeps_outwards() {
    // quad_at(x0) faces +Z; the same quad wound the other way faces -Z.
    let facing_down = |x0: f32| {
        let q = quad_at(x0);
        let pos: Vec<Point3> = q.positions().to_vec();
        let mut poly: Vec<u32> = q.face_vertices(FaceId(0)).map(|v| v.raw()).collect();
        poly.reverse();
        Mesh::from_polygons(&pos, &[poly]).unwrap()
    };
    let cases: Vec<(&str, Mesh)> = vec![
        ("+x side, facing +Z", quad_at(1.0)),
        ("-x side, facing +Z", quad_at(-2.0)),
        ("+x side, facing -Z", facing_down(1.0)),
        ("-x side, facing -Z", facing_down(-2.0)),
    ];
    for (label, base) in &cases {
        for angle in [90.0, -90.0, 270.0, -270.0, 360.0, -360.0] {
            let mut m = base.clone();
            let r = spin(&mut m, &[FaceId(0)], &opts(angle, 6)).unwrap();
            m.validate().unwrap();
            assert!(m.boundary_loops().is_empty(), "{label} {angle}");
            let v = volume(&m);
            assert!(v > 0.0, "{label} {angle}: volume {v} (flipped {})", r.flipped);
        }
    }
}
