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

#[test]
fn holes_around_a_wide_cylinder_each_get_a_cap() {
    // 300 holes around a radius-50 cylinder (every other side quad gone):
    // neighbours are 1.2 degrees apart and nearly in each other's plane,
    // but none lies inside another, so none are grouped (a chained group's
    // summed normal would cancel).
    let mut m = Mesh::cylinder(50.0, 1.0, 600, true);
    let side: Vec<FaceId> = m
        .faces()
        .filter(|&f| m.face_vertices(f).count() == 4)
        .collect();
    assert_eq!(side.len(), 600);
    for f in side.into_iter().step_by(2) {
        m.delete_face(f, false).unwrap();
    }
    let loops: Vec<HalfEdgeId> = m.boundary_loops().into_iter().map(|l| l[0]).collect();
    assert_eq!(loops.len(), 300);
    let r = fill_holes(&mut m, &loops, false, false).unwrap();
    m.validate().unwrap();
    assert_eq!(r.unfilled, 0);
    assert_eq!(r.faces.len(), 300);
    assert!(m.boundary_loops().is_empty());
    for &f in &r.faces {
        let (c, n) = (m.face_centroid(f), m.face_normal(f));
        assert!(c[0] * n[0] + c[2] * n[2] > 0.0, "caps face out");
    }
}

#[test]
fn an_opening_through_a_thin_panel_gets_a_cap_on_each_face() {
    // A 2 m x 2 m panel 1 cm thick with a 1 m square opening through it:
    // the two rims are opposite and 1 cm apart, with the same outline, so
    // neither lies strictly inside the other: two caps.
    let h = 0.005f32;
    let sq =
        |r: f32, z: f32| -> Vec<Point3> { vec![[-r, -r, z], [r, -r, z], [r, r, z], [-r, r, z]] };
    // Straight through, and tapered (the back opening 0.9 m, inside the
    // front one seen along the panel, but 1 cm off its plane). The panel is
    // tilted 30 degrees about X, so the tapered back rim also lies inside
    // the front rim's box: only the plane test keeps it apart.
    let (sn, cs) = 30f32.to_radians().sin_cos();
    let tilt = |q: Point3| -> Point3 { [q[0], cs * q[1] - sn * q[2], sn * q[1] + cs * q[2]] };
    for (back, tri) in [(0.5, false), (0.5, true), (0.45, false), (0.45, true)] {
        let mut p = sq(1.0, h); // 0..4 front outer
        p.extend(sq(0.5, h)); // 4..8 front inner
        p.extend(sq(1.0, -h)); // 8..12 back outer
        p.extend(sq(back, -h)); // 12..16 back inner
        if back < 0.5 {
            // The back rim's box is inside the front rim's.
            let (f, b) = (&p[4..8], &p[12..16]);
            let (f, b): (Vec<Point3>, Vec<Point3>) = (
                f.iter().map(|&q| tilt(q)).collect(),
                b.iter().map(|&q| tilt(q)).collect(),
            );
            for a in 0..3 {
                let lo = |v: &[Point3]| v.iter().map(|q| q[a]).fold(f32::INFINITY, f32::min);
                let hi = |v: &[Point3]| v.iter().map(|q| q[a]).fold(f32::NEG_INFINITY, f32::max);
                assert!(lo(&b) >= lo(&f) && hi(&b) <= hi(&f), "axis {a}");
            }
        }
        let p: Vec<Point3> = p.into_iter().map(tilt).collect();
        let mut faces: Vec<Vec<u32>> = Vec::new();
        for i in 0..4u32 {
            let j = (i + 1) % 4;
            faces.push(vec![i, j, 4 + j, 4 + i]);
            faces.push(vec![8 + i, 12 + i, 12 + j, 8 + j]);
            faces.push(vec![j, i, 8 + i, 8 + j]);
        }
        let mut m = Mesh::from_polygons(&p, &faces).unwrap();
        let loops: Vec<HalfEdgeId> = m.boundary_loops().into_iter().map(|l| l[0]).collect();
        assert_eq!(loops.len(), 2);
        let r = fill_holes(&mut m, &loops, tri, false).unwrap();
        m.validate().unwrap();
        assert_eq!(r.unfilled, 0);
        assert_eq!(r.faces.len(), if tri { 4 } else { 2 });
        assert!(m.boundary_loops().is_empty());
        assert_eq!(m.euler_characteristic(), 2);
        for &f in &r.faces {
            let (c, n) = (m.face_centroid(f), m.face_normal(f));
            assert!(crate::math::dot(c, n) > 0.0, "caps face out");
        }
    }
}

#[test]
fn ten_thousand_holes_in_a_grid_fill_within_the_grouping_budget() {
    // A 400 x 400 grid with every fourth face in both directions gone:
    // 10,000 square holes in one plane, none inside another.
    let mut m = Mesh::grid(400, 400, 4.0, 4.0);
    let gone: Vec<FaceId> = m
        .faces()
        .filter(|f| {
            let (i, j) = (f.index() % 400, f.index() / 400);
            i % 4 == 1 && j % 4 == 1
        })
        .collect();
    assert_eq!(gone.len(), 10_000);
    for f in gone {
        m.delete_face(f, false).unwrap();
    }
    let holes: Vec<HalfEdgeId> = m
        .boundary_loops()
        .into_iter()
        .filter(|l| l.len() == 4)
        .map(|l| l[0])
        .collect();
    assert_eq!(holes.len(), 10_000);
    let r = fill_holes(&mut m, &holes, false, false).unwrap();
    m.validate().unwrap();
    assert_eq!(r.unfilled, 0);
    assert_eq!(r.faces.len(), 10_000);
    assert_eq!(m.boundary_loops().len(), 1, "only the grid's border");
    for &f in &r.faces {
        assert!(m.face_normal(f)[2] > 0.99, "caps face up like the grid");
    }
}

#[test]
fn an_outline_with_a_thousand_holes_gets_one_cap_around_them() {
    // An open drum (a 4096-gon rim at z = 0, walls and a floor) with 1000
    // blind square holes (rims at z = 0, inward walls and a floor) inside
    // the rim: one cap with 1000 holes, no face over any hole.
    let (n, r) = (4096u32, 10.0f32);
    let mut p: Vec<Point3> = Vec::new();
    for z in [0.0f32, -1.0] {
        for i in 0..n {
            let t = std::f32::consts::TAU * i as f32 / n as f32;
            p.push([r * t.cos(), r * t.sin(), z]);
        }
    }
    let mut faces: Vec<Vec<u32>> = vec![(n..2 * n).rev().collect()];
    for i in 0..n {
        let j = (i + 1) % n;
        faces.push(vec![n + i, n + j, j, i]);
    }
    let a = 0.05f32;
    let mut holes = 0;
    for gy in 0..25 {
        for gx in 0..40 {
            let (cx, cy) = (
                -6.0 + 12.0 * gx as f32 / 39.0,
                -6.0 + 12.0 * gy as f32 / 24.0,
            );
            let b = p.len() as u32;
            for z in [0.0f32, -0.5] {
                p.extend([
                    [cx - a, cy - a, z],
                    [cx + a, cy - a, z],
                    [cx + a, cy + a, z],
                    [cx - a, cy + a, z],
                ]);
            }
            for i in 0..4u32 {
                let j = (i + 1) % 4;
                faces.push(vec![b + i, b + j, b + 4 + j, b + 4 + i]);
            }
            faces.push(vec![b + 4, b + 5, b + 6, b + 7]);
            holes += 1;
        }
    }
    assert_eq!(holes, 1000);
    let mut m = Mesh::from_polygons(&p, &faces).unwrap();
    m.validate().unwrap();
    let loops: Vec<HalfEdgeId> = m.boundary_loops().into_iter().map(|l| l[0]).collect();
    assert_eq!(loops.len(), 1001);
    let res = fill_holes(&mut m, &loops, false, false).unwrap();
    m.validate().unwrap();
    assert_eq!(res.unfilled, 0);
    // An outline of n and 1000 holes of 4, triangulated: n + 4000 + 2000 - 2.
    assert_eq!(res.faces.len(), n as usize + 4000 + 2000 - 2);
    assert!(m.boundary_loops().is_empty());
    assert_eq!(m.euler_characteristic(), 2);
    // No overlap: the cap's area is the rim's minus the holes'.
    let cap: f64 = res.faces.iter().map(|&f| m.face_area(f) as f64).sum();
    let rim = 0.5 * n as f64 * (r as f64).powi(2) * (std::f64::consts::TAU / n as f64).sin();
    let want = rim - 1000.0 * (2.0 * a as f64).powi(2);
    assert!((cap - want).abs() < 1e-3 * want, "cap {cap} want {want}");
    for &f in &res.faces {
        assert!(m.face_normal(f)[2] > 0.99, "the cap faces up");
    }
}

/// `groups` on vertex loops given as 2D points at z = 0.
fn group_2d(loops: &[&[[f32; 2]]]) -> (Vec<(Vec<usize>, crate::math::Vec3)>, Vec<usize>) {
    let mut m = Mesh::new();
    let ls: Vec<Vec<VertId>> = loops
        .iter()
        .map(|l| l.iter().map(|q| m.add_vertex([q[0], q[1], 0.0])).collect())
        .collect();
    match crate::ops::fill_groups::groups(&m, &ls) {
        crate::ops::fill_groups::Grouping::Groups { groups, open } => (groups, open),
        crate::ops::fill_groups::Grouping::TooMany => panic!("a few loops"),
    }
}

/// A rectangle `[x0, y0, x1, y1]`, clockwise seen from +Z (a hole).
fn cw_rect(r: [f32; 4]) -> Vec<[f32; 2]> {
    let [x0, y0, x1, y1] = r;
    vec![[x0, y1], [x1, y1], [x1, y0], [x0, y0]]
}

#[test]
fn a_loop_crossing_a_concave_outline_is_not_its_hole() {
    // A U-shaped outline (two prongs). A rectangle inside one prong is its
    // hole. One crossing the notch (corners in both prongs), one sticking
    // out past the right prong (its box not inside the U's) and one across
    // the U's base with every corner outside it all cross the outline: the
    // caps would overlap, so both loops are left open.
    let u: [[f32; 2]; 8] = [
        [0.0, 0.0],
        [5.0, 0.0],
        [5.0, 3.0],
        [4.0, 3.0],
        [4.0, 1.0],
        [1.0, 1.0],
        [1.0, 3.0],
        [0.0, 3.0],
    ];
    let (g, t) = group_2d(&[&u, &cw_rect([0.2, 1.5, 0.8, 2.5])]);
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].0, vec![0, 1]);
    assert!(t.is_empty());
    assert!(g[0].1[2] > 0.99, "the outline's normal");
    for r in [
        [0.5, 2.0, 4.5, 2.5],
        [0.5, 2.0, 5.5, 2.5],
        [-1.0, 0.4, 6.0, 0.6],
    ] {
        let (g, t) = group_2d(&[&u, &cw_rect(r)]);
        assert!(g.is_empty(), "{r:?}: {g:?}");
        assert_eq!(t, vec![0, 1], "{r:?}");
    }
}

#[test]
fn a_hole_touching_its_outline_is_left_unfilled() {
    // A square outline and a diamond inside it with one corner on the
    // outline's bottom edge: not a clean hole, and either cap would overlap
    // the other, so both are left open. A diamond clear of the outline is
    // a hole; one beside the outline, or a square sharing only a corner
    // with it from outside, is a face of its own.
    let sq: [[f32; 2]; 4] = [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]];
    let diamond = |cx: f32, cy: f32| {
        vec![
            [cx, cy - 1.0],
            [cx - 1.0, cy],
            [cx, cy + 1.0],
            [cx + 1.0, cy],
        ]
    };
    let (g, t) = group_2d(&[&sq, &diamond(2.0, 1.0)]);
    assert!(g.is_empty(), "{g:?}");
    assert_eq!(t, vec![0, 1]);
    let (g, t) = group_2d(&[&sq, &diamond(2.0, 2.0)]);
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].0, vec![0, 1]);
    assert!(t.is_empty());
    let (g, t) = group_2d(&[&sq, &diamond(6.0, 2.0)]);
    assert_eq!(g.len(), 2);
    assert!(t.is_empty());
    let corner: [[f32; 2]; 4] = [[4.0, 4.0], [6.0, 4.0], [6.0, 6.0], [4.0, 6.0]];
    let (g, t) = group_2d(&[&sq, &corner]);
    assert_eq!(g.len(), 2);
    assert!(t.is_empty());
}

#[test]
fn a_loop_touching_an_outline_only_through_its_vertices_is_placed() {
    // A square outline with a vertex in the middle of each side. Loops
    // whose every vertex is on the outline, with no proper crossing:
    // a diamond through the four side vertices lies inside (its cap would
    // overlap the outline's); a triangle with one side along the bottom
    // edge (collinear through the side vertex) has its diagonal inside; a
    // copy of the outline lies all along it (the caps would coincide). All
    // three leave both loops open. A rectangle beside the right side,
    // touching it along part of an edge, and one meeting it only at the
    // right side's middle vertex, are faces of their own.
    let sq: [[f32; 2]; 8] = [
        [0.0, 0.0],
        [2.0, 0.0],
        [4.0, 0.0],
        [4.0, 2.0],
        [4.0, 4.0],
        [2.0, 4.0],
        [0.0, 4.0],
        [0.0, 2.0],
    ];
    let diamond: [[f32; 2]; 4] = [[2.0, 0.0], [0.0, 2.0], [2.0, 4.0], [4.0, 2.0]];
    let tri: [[f32; 2]; 3] = [[0.0, 0.0], [4.0, 4.0], [4.0, 0.0]];
    let copy: Vec<[f32; 2]> = sq.iter().rev().copied().collect();
    for (what, l) in [
        ("diamond", &diamond[..]),
        ("triangle", &tri[..]),
        ("copy", &copy[..]),
        ("same-way copy", &sq[..]),
    ] {
        let (g, t) = group_2d(&[&sq, l]);
        assert!(g.is_empty(), "{what}: {g:?}");
        assert_eq!(t, vec![0, 1], "{what}");
    }
    // Beside: collinear contact along x = 4 from y = 1 to 3 (through the
    // side vertex at y = 2), from outside.
    let beside: [[f32; 2]; 4] = [[4.0, 1.0], [6.0, 1.0], [6.0, 3.0], [4.0, 3.0]];
    // Touching only at (4, 2), from outside.
    let wedge: [[f32; 2]; 3] = [[4.0, 2.0], [6.0, 1.0], [6.0, 3.0]];
    for (what, l) in [("beside", &beside[..]), ("wedge", &wedge[..])] {
        let (g, t) = group_2d(&[&sq, l]);
        assert_eq!(g.len(), 2, "{what}: {g:?}");
        assert!(t.is_empty(), "{what}");
    }
}

#[test]
fn a_bisected_pipe_gets_one_cap_with_a_hole() {
    // A thick pipe along Z (outer radius 1, inner 0.5) cut at z = 0.3 with
    // the top cleared and no fill, the inner rim then nudged a rounding
    // step off the plane: filling both rims gives one ring-shaped cap
    // (the inner rim a hole), not a disk over the bore.
    let n = 32u32;
    let mut p: Vec<Point3> = Vec::new();
    for (r, z) in [(1.0f32, -1.0f32), (1.0, 1.0), (0.5, -1.0), (0.5, 1.0)] {
        for i in 0..n {
            let t = std::f32::consts::TAU * i as f32 / n as f32;
            p.push([r * t.cos(), r * t.sin(), z]);
        }
    }
    let (ob, ot, ib, it) = (0, n, 2 * n, 3 * n);
    let mut faces: Vec<Vec<u32>> = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        faces.push(vec![ob + i, ob + j, ot + j, ot + i]);
        faces.push(vec![it + i, it + j, ib + j, ib + i]);
        faces.push(vec![ot + i, ot + j, it + j, it + i]);
        faces.push(vec![ob + i, ib + i, ib + j, ob + j]);
    }
    let mut m = Mesh::from_polygons(&p, &faces).unwrap();
    m.validate().unwrap();
    assert!(m.boundary_loops().is_empty());
    let o = crate::ops::BisectOptions {
        fill: false,
        clear_inner: false,
        clear_outer: true,
        ..Default::default()
    };
    crate::ops::bisect(&mut m, [0.0, 0.0, 0.3], [0.0, 0.0, 1.0], &o).unwrap();
    let rims = m.boundary_loops();
    assert_eq!(rims.len(), 2);
    let mut nudged = 0;
    for l in &rims {
        for &h in l {
            let v = m.from_vertex(h);
            let mut q = m.position(v);
            if q[0].hypot(q[1]) < 0.75 {
                // One ulp above the outer rim's plane.
                q[2] = f32::from_bits(q[2].to_bits() + 1);
                m.set_position(v, q);
                nudged += 1;
            }
        }
    }
    assert_eq!(nudged, n);
    let loops: Vec<HalfEdgeId> = rims.iter().map(|l| l[0]).collect();
    for tri in [false, true] {
        let mut m = m.clone();
        let r = fill_holes(&mut m, &loops, tri, false).unwrap();
        m.validate().unwrap();
        assert_eq!(r.unfilled, 0);
        assert!(m.boundary_loops().is_empty());
        assert_eq!(m.euler_characteristic(), 0, "a ring: one hole through it");
        // One cap: its area is the ring's (a second cap over the bore
        // would add the inner disk), every face facing +Z.
        let cap: f64 = r.faces.iter().map(|&f| m.face_area(f) as f64).sum();
        let ring = 0.5 * n as f64 * (1.0 - 0.25) * (std::f64::consts::TAU / n as f64).sin();
        assert!((cap - ring).abs() < 1e-3 * ring, "cap {cap} ring {ring}");
        for &f in &r.faces {
            assert!(m.face_normal(f)[2] > 0.99, "the cap faces up");
        }
    }
}

#[test]
fn grid_fill_moves_a_shape_key_inside_like_the_positions() {
    // A curved 6 x 6 grid (z = x^2 + y^2) with a 4 x 2 hole, and a key whose
    // offsets equal the positions: the grid fill's inside is a Coons patch
    // of the rim, so its offsets must be the same patch of the rim's
    // offsets, i.e. equal to the new positions (a 50/50 ruled blend would
    // miss the corner correction on a curved rim).
    let mut m = Mesh::grid(6, 6, 3.0, 3.0);
    let vs: Vec<VertId> = m.vertices().collect();
    for &v in &vs {
        let p = m.position(v);
        m.set_position(v, [p[0], p[1], p[0] * p[0] + 0.5 * p[1] * p[1]]);
    }
    let gone: Vec<FaceId> = m
        .faces()
        .filter(|&f| {
            let c = m.face_centroid(f);
            c[0].abs() < 1.0 && c[1].abs() < 0.5
        })
        .collect();
    assert_eq!(gone.len(), 8);
    for f in gone {
        m.delete_face(f, false).unwrap();
    }
    let pos: Vec<[f32; 3]> = (0..m.vertex_slots() as u32)
        .map(|i| m.position(VertId::new(i)))
        .collect();
    assert!(crate::shape_keys::set_offsets(&mut m, "k", pos));
    let hole = m
        .boundary_loops()
        .into_iter()
        .find(|l| l.len() == 12)
        .expect("the hole")[0];
    let r = grid_fill(&mut m, hole, Some(4), 0).unwrap();
    m.validate().unwrap();
    assert_eq!(r.new_vertices.len(), 3);
    let k = crate::shape_keys::offsets(&m, "k").unwrap();
    assert_eq!(k.len(), m.vertex_slots());
    for &v in &r.new_vertices {
        let (p, o) = (m.position(v), k[v.index()]);
        for x in 0..3 {
            assert!(
                (o[x] - p[x]).abs() < 1e-5,
                "{v:?}: offset {o:?} position {p:?}"
            );
        }
    }
}

#[test]
fn grid_fill_keeps_other_float_layers_a_convex_blend() {
    // The 4 x 2 hole of a 6 x 6 grid; a mask layer that is 1 on the rim
    // except 0 at the hole's four corners, and a key with the same values
    // in x. The key gets the Coons weights (ruled 1 + ruled 1 - corners 0
    // = 2 inside); the mask stays a convex blend of the rim, so within
    // its 0..=1 (here exactly 1).
    let mut m = Mesh::grid(6, 6, 3.0, 3.0);
    let gone: Vec<FaceId> = m
        .faces()
        .filter(|&f| {
            let c = m.face_centroid(f);
            c[0].abs() < 1.0 && c[1].abs() < 0.5
        })
        .collect();
    assert_eq!(gone.len(), 8);
    for f in gone {
        m.delete_face(f, false).unwrap();
    }
    let mask: Vec<f32> = (0..m.vertex_slots() as u32)
        .map(|i| {
            let p = m.position(VertId::new(i));
            let corner = (p[0].abs() - 1.0).abs() < 1e-6 && (p[1].abs() - 0.5).abs() < 1e-6;
            if corner {
                0.0
            } else {
                1.0
            }
        })
        .collect();
    let key: Vec<[f32; 3]> = mask.iter().map(|&x| [x, 0.0, 0.0]).collect();
    m.set_attr(
        crate::attr::AttrDomain::Vertex,
        "mask",
        crate::attr::AttrData::F32(mask),
    )
    .unwrap();
    assert!(crate::shape_keys::set_offsets(&mut m, "k", key));
    let hole = m
        .boundary_loops()
        .into_iter()
        .find(|l| l.len() == 12)
        .expect("the hole")[0];
    let r = grid_fill(&mut m, hole, Some(4), 0).unwrap();
    m.validate().unwrap();
    assert_eq!(r.new_vertices.len(), 3);
    let k = crate::shape_keys::offsets(&m, "k").unwrap();
    let Some(crate::attr::AttrData::F32(mask)) = m.attr(crate::attr::AttrDomain::Vertex, "mask")
    else {
        panic!("the mask layer");
    };
    assert_eq!(mask.len(), m.vertex_slots());
    for &v in &r.new_vertices {
        let x = mask[v.index()];
        assert!(
            (0.0..=1.0).contains(&x),
            "{v:?}: mask {x} outside the rim's 0..=1"
        );
        assert!(
            (x - 1.0).abs() < 1e-6,
            "{v:?}: mask {x}, the convex blend is 1"
        );
        assert!(
            (k[v.index()][0] - 2.0).abs() < 1e-5,
            "{v:?}: key {:?}, Coons gives 2",
            k[v.index()]
        );
    }
}

#[test]
fn two_long_loops_sharing_a_long_run_from_outside_fill_apart() {
    // Two strips side by side, 2000 vertices each, sharing their 1000
    // vertices along y = 1 (the same positions, from outside): each is a
    // face of its own, found within the grouping's work.
    let n = 1000;
    let x = |i: usize| i as f32 * 0.01;
    let strip = |y0: f32, y1: f32| -> Vec<[f32; 2]> {
        let mut l: Vec<[f32; 2]> = (0..n).map(|i| [x(i), y0]).collect();
        l.extend((0..n).rev().map(|i| [x(i), y1]));
        l
    };
    let (a, b) = (strip(0.0, 1.0), strip(1.0, 1.9));
    assert_eq!((a.len(), b.len()), (2000, 2000));
    let (g, t) = group_2d(&[&a, &b]);
    assert_eq!(
        g.len(),
        2,
        "{:?}",
        g.iter().map(|x| &x.0).collect::<Vec<_>>()
    );
    assert!(t.is_empty(), "{t:?}");
}

#[test]
fn fill_leaves_loops_without_area_open_and_adds_no_vertices() {
    // A flat bow-tie: its two halves cancel out.
    let p = [
        [0.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let mut q = p.to_vec();
    q.extend(p.map(|a| [a[0], a[1], -1.0]));
    let faces: Vec<Vec<u32>> = (0..4u32)
        .map(|i| vec![i + 4, (i + 1) % 4 + 4, (i + 1) % 4, i])
        .collect();
    let mut m = Mesh::from_polygons(&q, &faces).unwrap();
    let hs: Vec<_> = m.boundary_loops().iter().map(|l| l[0]).collect();
    let r = fill_holes(&mut m, &hs, false, false).unwrap();
    assert_eq!((r.faces.len(), r.unfilled), (0, 2));
    // The open halves of a ring cut through a saddle: `fill` does not
    // rejoin loops there (`bisect` does) or copy the vertex they share.
    let n = crate::math::normalize([-0.21727008, 0.75950265, 0.09412519]);
    for inner in [true, false] {
        let mut m = Mesh::torus(1.0, 0.4, 20, 10);
        let o = crate::ops::BisectOptions {
            clear_inner: inner,
            clear_outer: !inner,
            ..Default::default()
        };
        crate::ops::bisect(&mut m, n.map(|x| x * 0.10348985), n, &o).unwrap();
        let nv = m.vertex_slots();
        let hs: Vec<_> = m.boundary_loops().iter().map(|l| l[0]).collect();
        let r = fill_holes(&mut m, &hs, false, false).unwrap();
        m.validate().unwrap();
        assert!(r.new_vertices.is_empty());
        assert_eq!(m.vertex_slots(), nv);
    }
}
