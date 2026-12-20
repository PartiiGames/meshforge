use super::*;

/// A UV sphere without its top `rows` face rows: one open loop of `seg`.
fn open_sphere(seg: u32, rings: u32, cut_z: f32) -> Mesh {
    let mut m = Mesh::uv_sphere(1.0, seg, rings);
    let cut: Vec<FaceId> = m
        .faces()
        .filter(|&f| m.face_centroid(f)[1] > cut_z)
        .collect();
    for f in cut {
        m.delete_face(f, true).unwrap();
    }
    m
}

fn the_loop(m: &Mesh) -> HalfEdgeId {
    let l = m.boundary_loops();
    assert_eq!(l.len(), 1);
    l[0][0]
}

#[test]
fn ngon_and_triangle_fill_close_the_hole() {
    for (tri, beauty) in [(false, false), (true, false), (true, true)] {
        let mut m = open_sphere(16, 8, 0.5);
        let h = the_loop(&m);
        let r = fill_holes(&mut m, &[h, h], tri, beauty).unwrap();
        m.validate().unwrap();
        assert!(m.boundary_loops().is_empty());
        assert_eq!(r.unfilled, 0);
        assert_eq!(r.faces.len(), if tri { 14 } else { 1 });
        for &f in &r.faces {
            assert!(m.face_normal(f)[1] > 0.99, "cap faces up");
        }
    }
}

#[test]
fn beauty_avoids_slivers() {
    // A long thin loop: plain ear clipping makes fans, beauty evens them.
    let mut pts = Vec::new();
    for i in 0..10 {
        pts.push([i as f32, 0.0, 0.0]);
    }
    for i in (0..10).rev() {
        pts.push([i as f32, 1.0, 0.0]);
    }
    let ring: Vec<u32> = (0..20).collect();
    let rev: Vec<u32> = ring.iter().rev().copied().collect();
    let min_angle = |beauty: bool| {
        // One face: its other side is the open loop to fill.
        let mut m = Mesh::from_polygons(&pts, std::slice::from_ref(&rev)).unwrap();
        let h = the_loop(&m);
        let r = fill_holes(&mut m, &[h], true, beauty).unwrap();
        let mut worst = 180.0f32;
        for &f in &r.faces {
            let v: Vec<_> = m.face_vertices(f).map(|v| m.position(v)).collect();
            for k in 0..3 {
                let a = sub(v[(k + 1) % 3], v[k]);
                let b = sub(v[(k + 2) % 3], v[k]);
                worst = worst.min(crate::math::angle(a, b).to_degrees());
            }
        }
        worst
    };
    assert!(min_angle(true) > min_angle(false) - 1e-3);
    assert!(min_angle(true) > 40.0, "{}", min_angle(true));
}

#[test]
fn grid_fill_makes_quads() {
    let mut m = open_sphere(16, 8, 0.5);
    let h = the_loop(&m);
    let f0 = m.num_faces();
    let r = grid_fill(&mut m, h, None, 0).unwrap();
    m.validate().unwrap();
    assert!(m.boundary_loops().is_empty());
    assert_eq!(r.faces.len(), 4 * 4);
    assert_eq!(r.new_vertices.len(), 3 * 3);
    assert_eq!(m.num_faces(), f0 + 16);
    assert_eq!(m.euler_characteristic(), 2);
    for &f in &r.faces {
        assert_eq!(m.face_degree(f), 4);
        assert!(m.face_normal(f)[1] > 0.5);
    }
    // Span 2: 2 x 6.
    let mut m = open_sphere(16, 8, 0.5);
    let h = the_loop(&m);
    let r = grid_fill(&mut m, h, Some(2), 3).unwrap();
    assert_eq!(r.faces.len(), 12);
    m.validate().unwrap();
}

#[test]
fn grid_fill_refuses_bad_spans() {
    let mut m = open_sphere(15, 8, 0.5);
    let h = the_loop(&m);
    let before = m.clone();
    assert!(matches!(
        grid_fill(&mut m, h, None, 0),
        Err(FillError::BadSpan { .. })
    ));
    let mut m2 = open_sphere(16, 8, 0.5);
    let h2 = the_loop(&m2);
    assert!(grid_fill(&mut m2, h2, Some(8), 0).is_err());
    assert_eq!(m, before);
    let inner = m.halfedges().find(|&x| !m.is_boundary_halfedge(x)).unwrap();
    assert_eq!(
        grid_fill(&mut m, inner, None, 0),
        Err(FillError::NotBoundary)
    );
}

#[test]
fn fan_closes_each_loop_around_its_centre() {
    let mut m = Mesh::cylinder(1.0, 2.0, 12, false);
    let loops: Vec<HalfEdgeId> = m.boundary_loops().into_iter().map(|l| l[0]).collect();
    assert_eq!(loops.len(), 2);
    let f0 = m.num_faces();
    let r = fill_fan(&mut m, &[loops[0], loops[1], loops[0]]).unwrap();
    m.validate().unwrap();
    assert_eq!(r.unfilled, 0);
    assert_eq!(r.faces.len(), 24);
    assert_eq!(r.new_vertices.len(), 2);
    assert_eq!(m.num_faces(), f0 + 24);
    assert!(m.boundary_loops().is_empty());
    assert_eq!(m.euler_characteristic(), 2);
    for &v in &r.new_vertices {
        let p = m.position(v);
        assert!(
            p[0].abs() < 1e-5 && p[2].abs() < 1e-5,
            "centre on the axis: {p:?}"
        );
    }
    // Caps face away from the middle.
    for &f in &r.faces {
        let (c, n) = (m.face_centroid(f), m.face_normal(f));
        assert!(c[1] * n[1] > 0.0);
    }
}

#[test]
fn filled_corners_take_the_neighbours_uvs() {
    use crate::attr::{AttrData, AttrDomain, UV0};
    let uv = |m: &Mesh, h: HalfEdgeId| match m.attr(AttrDomain::Corner, UV0).unwrap() {
        AttrData::Vec2(v) => v[h.index()],
        _ => unreachable!(),
    };
    for kind in 0..4 {
        let mut m = open_sphere(16, 8, 0.5);
        let h = the_loop(&m);
        let v0 = uv(&m, m.next(h.twin()))[1];
        let f_old = m.face_slots() as u32;
        let r = match kind {
            0 => fill_holes(&mut m, &[h], false, false),
            1 => fill_holes(&mut m, &[h], true, true),
            2 => fill_fan(&mut m, &[h]),
            _ => grid_fill(&mut m, h, Some(4), 0),
        }
        .unwrap();
        let mut on_loop = 0;
        for &f in &r.faces {
            for x in m.face_halfedges(f) {
                let got = uv(&m, x);
                assert!(got.iter().all(|c| c.is_finite()));
                // Every loop vertex and the new ones blended from them
                // have the cut row's v.
                assert!((got[1] - v0).abs() < 1e-5, "kind {kind}: {got:?} vs v {v0}");
                let t = x.twin();
                if m.face(t).is_some_and(|g| g.raw() < f_old) {
                    assert_eq!(got, uv(&m, m.next(t)), "kind {kind}");
                    // The far end: the old face's value there, unless the
                    // next corner sits on a UV seam and follows its own
                    // edge (one corner cannot hold both sides).
                    let nx = m.next(x);
                    let far = uv(&m, nx);
                    assert!(
                        far == uv(&m, t) || far == uv(&m, m.next(nx.twin())),
                        "kind {kind}: {far:?}"
                    );
                    on_loop += 1;
                }
            }
        }
        assert_eq!(on_loop, 16, "kind {kind}");
    }
}

#[test]
fn open_tube_and_sphere_open_at_both_poles_get_a_cap_per_rim() {
    // The rims' normals cancel when summed: each rim is filled along its own.
    let tube = || Mesh::cylinder(1.0, 2.0, 16, false);
    let poles = || {
        let mut m = Mesh::uv_sphere(1.0, 16, 8);
        let cut: Vec<FaceId> = m
            .faces()
            .filter(|&f| m.face_centroid(f)[1].abs() > 0.8)
            .collect();
        for f in cut {
            m.delete_face(f, true).unwrap();
        }
        m
    };
    for make in [&tube as &dyn Fn() -> Mesh, &poles] {
        for tri in [false, true] {
            let mut m = make();
            let loops: Vec<HalfEdgeId> = m.boundary_loops().into_iter().map(|l| l[0]).collect();
            assert_eq!(loops.len(), 2);
            let n: usize = loops.iter().map(|&h| m.loop_halfedges(h).count()).sum();
            let r = fill_holes(&mut m, &loops, tri, false).unwrap();
            m.validate().unwrap();
            assert_eq!(r.unfilled, 0);
            assert!(m.boundary_loops().is_empty(), "closed");
            assert_eq!(m.euler_characteristic(), 2);
            assert_eq!(r.faces.len(), if tri { n - 4 } else { 2 });
            // Each cap faces away from the middle.
            for &f in &r.faces {
                let (c, nf) = (m.face_centroid(f), m.face_normal(f));
                assert!(crate::math::dot(c, nf) > 0.0, "cap faces out");
            }
        }
    }
}
