use super::*;
use crate::attr::{AttrData, AttrDomain, AttrKind, MATERIAL, UV0};
use crate::handles::{FaceId, VertId};
use crate::math::{cross, dot, sub, Point3};
use crate::mesh::Mesh;

fn tri_points(m: &Mesh, f: FaceId) -> [Point3; 3] {
    let v: Vec<Point3> = m.face_vertices(f).map(|v| m.position(v)).collect();
    assert_eq!(v.len(), 3, "face {f:?} is a triangle");
    [v[0], v[1], v[2]]
}

fn face_min_angle(m: &Mesh, f: FaceId) -> f32 {
    let [a, b, c] = tri_points(m, f);
    min_angle(a, b, c)
}

fn has_edge(m: &Mesh, a: u32, b: u32) -> bool {
    m.find_halfedge(VertId::new(a), VertId::new(b)).is_some()
}

fn total_area(m: &Mesh) -> f64 {
    m.faces().map(|f| m.face_area(f) as f64).sum()
}

fn degree_count(m: &Mesh, d: usize) -> usize {
    m.faces().filter(|&f| m.face_degree(f) == d).count()
}

/// Signed area (z) of a CCW polygon in the XY plane.
fn shoelace(p: &[Point3]) -> f64 {
    let n = p.len();
    (0..n)
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % n]);
            a[0] as f64 * b[1] as f64 - b[0] as f64 * a[1] as f64
        })
        .sum::<f64>()
        * 0.5
}

/// Every face's triangles face +Z; returns their total area.
fn check_up_triangles(m: &Mesh) -> f64 {
    let mut area = 0.0;
    for f in m.faces() {
        let [a, b, c] = tri_points(m, f);
        let z = cross(sub(b, a), sub(c, a))[2];
        assert!(z > 0.0, "triangle {f:?} keeps the polygon's orientation");
        area += 0.5 * z as f64;
    }
    area
}

fn sheared_grid() -> Mesh {
    let mut m = Mesh::grid(4, 4, 4.0, 4.0);
    for p in m.positions_mut() {
        p[0] += 0.3 * p[1];
    }
    m
}

// ----- triangulate_faces ----------------------------------------------------

#[test]
fn grid_triangulates_with_uvs() {
    let src = Mesh::grid(4, 3, 4.0, 3.0);
    let mut uv_of = vec![[f32::NAN; 2]; src.vertex_slots()];
    let suv = src
        .attr(AttrDomain::Corner, UV0)
        .unwrap()
        .as_vec2()
        .unwrap();
    for h in src.halfedges() {
        if src.face(h).is_some() {
            uv_of[src.from_vertex(h).index()] = suv[h.index()];
        }
    }
    let mut m = src.clone();
    let r = triangulate_faces(&mut m, None, QuadMethod::Beauty, NgonMethod::Beauty);
    m.validate().unwrap();
    assert_eq!(r.triangulated, 12);
    assert_eq!(m.num_faces(), 24);
    assert_eq!(degree_count(&m, 3), 24);
    assert_eq!(r.new_faces.len(), 24);
    assert_eq!(m.num_vertices(), src.num_vertices());
    for v in src.vertices() {
        assert_eq!(r.vertex_map[v.index()], Some(v));
    }
    for f in src.faces() {
        assert!(r.face_map[f.index()].is_some());
    }
    let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            assert_eq!(uv[h.index()], uv_of[m.from_vertex(h).index()]);
        }
    }
    assert!((total_area(&m) - 12.0).abs() < 1e-4);
}

#[test]
fn fixed_and_alternate_pick_different_diagonals() {
    // grid 1x1: the quad is [0, 1, 3, 2].
    let mut a = Mesh::grid(1, 1, 1.0, 1.0);
    triangulate_faces(&mut a, None, QuadMethod::Fixed, NgonMethod::Clip);
    a.validate().unwrap();
    assert!(has_edge(&a, 0, 3) && !has_edge(&a, 1, 2));
    for f in a.faces() {
        let vs: Vec<u32> = a.face_vertices(f).map(|v| v.raw()).collect();
        assert!(vs.contains(&0) && vs.contains(&3));
    }
    let mut b = Mesh::grid(1, 1, 1.0, 1.0);
    triangulate_faces(&mut b, None, QuadMethod::FixedAlternate, NgonMethod::Clip);
    b.validate().unwrap();
    assert!(has_edge(&b, 1, 2) && !has_edge(&b, 0, 3));
    for f in b.faces() {
        let vs: Vec<u32> = b.face_vertices(f).map(|v| v.raw()).collect();
        assert!(vs.contains(&1) && vs.contains(&2));
    }
}

#[test]
fn shortest_and_longest_diagonal() {
    // Diagonal 0-2 is sqrt(10), 1-3 is sqrt(5).
    let p: Vec<Point3> = vec![
        [0.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [3.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let src = Mesh::from_polygons(&p, &[[0u32, 1, 2, 3]]).unwrap();
    let mut s = src.clone();
    triangulate_faces(
        &mut s,
        None,
        QuadMethod::ShortestDiagonal,
        NgonMethod::Beauty,
    );
    s.validate().unwrap();
    assert!(has_edge(&s, 1, 3) && !has_edge(&s, 0, 2));
    let mut l = src.clone();
    triangulate_faces(
        &mut l,
        None,
        QuadMethod::LongestDiagonal,
        NgonMethod::Beauty,
    );
    l.validate().unwrap();
    assert!(has_edge(&l, 0, 2) && !has_edge(&l, 1, 3));
}

#[test]
fn dart_quad_beauty_never_flips() {
    // Reflex corner at 1: only the 1-3 cut keeps both triangles up.
    let p: Vec<Point3> = vec![
        [0.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [4.0, 0.0, 0.0],
        [2.0, 3.0, 0.0],
    ];
    let mut m = Mesh::from_polygons(&p, &[[0u32, 1, 2, 3]]).unwrap();
    triangulate_faces(&mut m, None, QuadMethod::Beauty, NgonMethod::Beauty);
    m.validate().unwrap();
    assert_eq!(m.num_faces(), 2);
    assert!(has_edge(&m, 1, 3));
    let area = check_up_triangles(&m);
    assert!((area - shoelace(&p)).abs() < 1e-5);
}

#[test]
fn cylinder_caps_clip_and_beauty() {
    let src = Mesh::cylinder(1.0, 2.0, 16, true);
    let caps: Vec<FaceId> = src.faces().filter(|&f| src.face_degree(f) == 16).collect();
    assert_eq!(caps.len(), 2);
    let cap_area: f64 = caps.iter().map(|&f| src.face_area(f) as f64).sum();
    let cap_normals: Vec<_> = caps.iter().map(|&f| src.face_normal(f)).collect();
    let mut mins = Vec::new();
    for method in [NgonMethod::Clip, NgonMethod::Beauty] {
        let mut m = src.clone();
        let r = triangulate_faces(&mut m, Some(&caps), QuadMethod::Beauty, method);
        m.validate().unwrap();
        assert_eq!(r.triangulated, 2);
        assert_eq!(m.num_faces(), 16 + 2 * 14);
        assert_eq!(degree_count(&m, 4), 16);
        assert_eq!(r.new_faces.len(), 28);
        let area: f64 = r.new_faces.iter().map(|&f| m.face_area(f) as f64).sum();
        assert!(
            (area - cap_area).abs() < 1e-4,
            "{method:?}: {area} vs {cap_area}"
        );
        let mut min = f32::INFINITY;
        for &f in &r.new_faces {
            let n = m.face_normal(f);
            assert!(
                cap_normals.iter().any(|&c| dot(n, c) > 0.99),
                "{method:?}: triangle faces like its cap"
            );
            min = min.min(face_min_angle(&m, f));
        }
        mins.push(min);
    }
    assert!(
        mins[1] >= mins[0] - 1e-6,
        "beauty {} vs clip {}",
        mins[1],
        mins[0]
    );
}

#[test]
fn concave_ngons_keep_orientation_and_area() {
    let l_shape: Vec<Point3> = vec![
        [0.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 2.0, 0.0],
        [0.0, 2.0, 0.0],
    ];
    let arrow: Vec<Point3> = vec![
        [0.0, 1.0, 0.0],
        [3.0, 1.0, 0.0],
        [3.5, 0.0, 0.0],
        [5.0, 2.0, 0.0],
        [3.5, 4.0, 0.0],
        [3.0, 3.0, 0.0],
        [0.0, 3.0, 0.0],
    ];
    for p in [&l_shape, &arrow] {
        let poly: Vec<u32> = (0..p.len() as u32).collect();
        for method in [NgonMethod::Clip, NgonMethod::Beauty] {
            let mut m = Mesh::from_polygons(p, std::slice::from_ref(&poly)).unwrap();
            let r = triangulate_faces(&mut m, None, QuadMethod::Beauty, method);
            m.validate().unwrap();
            assert_eq!(m.num_faces(), p.len() - 2);
            assert_eq!(r.new_faces.len(), p.len() - 2);
            let area = check_up_triangles(&m);
            assert!((area - shoelace(p)).abs() < 1e-4, "{method:?}: {area}");
        }
    }
}

#[test]
fn sphere_triangulates_quads_only() {
    let src = Mesh::uv_sphere(1.0, 8, 4);
    let mut m = src.clone();
    let r = triangulate_faces(&mut m, None, QuadMethod::Beauty, NgonMethod::Beauty);
    m.validate().unwrap();
    assert_eq!(r.triangulated, 16);
    assert_eq!(m.num_faces(), 16 + 32);
    assert_eq!(degree_count(&m, 3), 48);
}

#[test]
fn unsplit_faces_keep_corner_order() {
    let src = Mesh::cylinder(1.0, 1.0, 8, true);
    let mut m = src.clone();
    let r = triangulate_faces(
        &mut m,
        Some(&[FaceId::new(8)]),
        QuadMethod::Beauty,
        NgonMethod::Beauty,
    );
    m.validate().unwrap();
    for f in src.faces().filter(|f| f.raw() != 8) {
        let nf = r.face_map[f.index()].unwrap();
        let old: Vec<VertId> = src.face_vertices(f).collect();
        // Vertex ids are the identity here (nothing was split).
        let new: Vec<VertId> = m.face_vertices(nf).collect();
        assert_eq!(old, new);
    }
}

#[test]
fn selection_subset_dead_and_empty() {
    let src = Mesh::grid(4, 3, 4.0, 3.0);
    let mut m = src.clone();
    let r = triangulate_faces(
        &mut m,
        Some(&[FaceId::new(0), FaceId::new(5), FaceId::new(999)]),
        QuadMethod::Beauty,
        NgonMethod::Beauty,
    );
    m.validate().unwrap();
    assert_eq!(r.triangulated, 2);
    assert_eq!(m.num_faces(), 14);
    assert_eq!(degree_count(&m, 4), 10);
    assert_eq!(r.new_faces.len(), 4);

    for sel in [&[][..], &[FaceId::new(999)][..]] {
        let mut m = src.clone();
        let r = triangulate_faces(&mut m, Some(sel), QuadMethod::Beauty, NgonMethod::Beauty);
        assert_eq!(m, src);
        assert_eq!(r.triangulated, 0);
        assert!(r.new_faces.is_empty());
        assert_eq!(r.face_map.len(), src.face_slots());

        let mut m = src.clone();
        let r = tris_to_quads(&mut m, Some(sel), &TrisToQuadsOptions::default());
        assert_eq!(m, src);
        assert_eq!(r.joined, 0);
    }
    // Triangles only: nothing to split.
    let mut t = Mesh::cube(1.0);
    triangulate_faces(&mut t, None, QuadMethod::Fixed, NgonMethod::Clip);
    let before = t.clone();
    let r = triangulate_faces(&mut t, None, QuadMethod::Fixed, NgonMethod::Clip);
    assert_eq!(t, before);
    assert_eq!(r.triangulated, 0);
}

#[test]
fn degenerate_inputs_do_not_panic() {
    // A collinear pentagon, a quad with two corners at one position and a
    // zero-area triangle.
    let p: Vec<Point3> = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [4.0, 0.0, 0.0],
        [10.0, 0.0, 0.0],
        [11.0, 0.0, 0.0],
        [11.0, 0.0, 0.0],
        [10.0, 1.0, 0.0],
        [20.0, 0.0, 0.0],
        [21.0, 0.0, 0.0],
        [22.0, 0.0, 0.0],
    ];
    let faces: Vec<Vec<u32>> = vec![vec![0, 1, 2, 3, 4], vec![5, 6, 7, 8], vec![9, 10, 11]];
    for ngon in [NgonMethod::Clip, NgonMethod::Beauty] {
        for quad in [
            QuadMethod::Beauty,
            QuadMethod::Fixed,
            QuadMethod::FixedAlternate,
            QuadMethod::ShortestDiagonal,
            QuadMethod::LongestDiagonal,
        ] {
            let mut m = Mesh::from_polygons(&p, &faces).unwrap();
            triangulate_faces(&mut m, None, quad, ngon);
            m.validate().unwrap();
            tris_to_quads(&mut m, None, &TrisToQuadsOptions::default());
            m.validate().unwrap();
        }
    }
}

// ----- tris_to_quads -------------------------------------------------------

#[test]
fn flat_grid_round_trips_to_quads() {
    let mut m = Mesh::grid(8, 8, 1.0, 1.0);
    triangulate_faces(&mut m, None, QuadMethod::Beauty, NgonMethod::Beauty);
    assert_eq!(m.num_faces(), 128);
    let before = m.clone();
    let r = tris_to_quads(&mut m, None, &TrisToQuadsOptions::default());
    m.validate().unwrap();
    assert_eq!(r.joined, 64);
    assert_eq!(r.new_faces.len(), 64);
    assert_eq!(m.num_faces(), 64);
    assert_eq!(degree_count(&m, 4), 64);
    assert!((total_area(&m) - 1.0).abs() < 1e-5);
    for f in before.faces() {
        assert!(r.face_map[f.index()].is_some());
    }
}

#[test]
fn cube_rejoins_within_its_sides() {
    let mut m = Mesh::cube(2.0);
    triangulate_faces(&mut m, None, QuadMethod::Fixed, NgonMethod::Clip);
    assert_eq!(m.num_faces(), 12);
    let r = tris_to_quads(&mut m, None, &TrisToQuadsOptions::default());
    m.validate().unwrap();
    assert_eq!(r.joined, 6);
    assert_eq!(m.num_faces(), 6);
    for f in m.faces() {
        assert_eq!(m.face_degree(f), 4);
        let n = m.face_normal(f);
        assert!(
            n.iter().any(|c| c.abs() > 0.999),
            "quad lies on one cube side"
        );
        assert!((m.face_area(f) - 4.0).abs() < 1e-5);
    }
}

/// Grid 2x1 (unit cells) cut 0-2: faces 0,1 from cell 0 (diagonal 0-4),
/// faces 2,3 from cell 1 (diagonal 1-5).
fn two_cells() -> Mesh {
    let mut m = Mesh::grid(2, 1, 2.0, 1.0);
    let r = triangulate_faces(&mut m, None, QuadMethod::Fixed, NgonMethod::Clip);
    assert_eq!(r.new_faces, (0..4).map(FaceId::new).collect::<Vec<_>>());
    assert!(has_edge(&m, 0, 4) && has_edge(&m, 1, 5));
    m
}

#[test]
fn seams_block_joins() {
    let mut m = two_cells();
    let e = m
        .find_halfedge(VertId::new(0), VertId::new(4))
        .unwrap()
        .edge();
    m.set_seam(e, true);
    let src = m.clone();
    let r = tris_to_quads(&mut m, None, &TrisToQuadsOptions::default());
    m.validate().unwrap();
    assert_eq!(r.joined, 1);
    assert_eq!(m.num_faces(), 3);
    assert!(has_edge(&m, 0, 4));
    assert!(m.is_seam(
        m.find_halfedge(VertId::new(0), VertId::new(4))
            .unwrap()
            .edge()
    ));
    let mut m = src.clone();
    let opts = TrisToQuadsOptions {
        respect_seams: false,
        ..Default::default()
    };
    let r = tris_to_quads(&mut m, None, &opts);
    m.validate().unwrap();
    assert_eq!(r.joined, 2);
    assert_eq!(m.num_faces(), 2);
    assert!(!m.has_seams());
}

#[test]
fn materials_block_joins() {
    let mut m = two_cells();
    m.add_attr(AttrDomain::Face, MATERIAL, AttrKind::I32);
    if let Some(AttrData::I32(v)) = m.attr_mut(AttrDomain::Face, MATERIAL) {
        v[0] = 1;
    }
    let src = m.clone();
    let r = tris_to_quads(&mut m, None, &TrisToQuadsOptions::default());
    m.validate().unwrap();
    assert_eq!(r.joined, 1);
    assert_eq!(m.num_faces(), 3);
    let mat = m
        .attr(AttrDomain::Face, MATERIAL)
        .unwrap()
        .as_i32()
        .unwrap();
    let mut sorted: Vec<i32> = m.faces().map(|f| mat[f.index()]).collect();
    sorted.sort_unstable();
    assert_eq!(sorted, vec![0, 0, 1]);
    let mut m = src.clone();
    let opts = TrisToQuadsOptions {
        respect_materials: false,
        ..Default::default()
    };
    assert_eq!(tris_to_quads(&mut m, None, &opts).joined, 2);
    m.validate().unwrap();
}

#[test]
fn uvs_block_joins_when_respected() {
    let mut m = two_cells();
    // Move face 0's uv at vertex 0 (an end of its diagonal 0-4).
    let h = m
        .face_halfedges(FaceId::new(0))
        .find(|&h| m.from_vertex(h) == VertId::new(0))
        .unwrap();
    m.attr_mut(AttrDomain::Corner, UV0)
        .unwrap()
        .as_vec2_mut()
        .unwrap()[h.index()] = [9.0, 9.0];
    let src = m.clone();
    let opts = TrisToQuadsOptions {
        respect_uvs: true,
        ..Default::default()
    };
    assert_eq!(tris_to_quads(&mut m, None, &opts).joined, 1);
    m.validate().unwrap();
    let mut m = src.clone();
    assert_eq!(
        tris_to_quads(&mut m, None, &TrisToQuadsOptions::default()).joined,
        2
    );
    m.validate().unwrap();
    // The quad's corner at vertex 0 comes from face 0's corner.
    let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    let f = m
        .faces()
        .find(|&f| m.face_vertices(f).any(|v| v == VertId::new(0)))
        .unwrap();
    let h = m
        .face_halfedges(f)
        .find(|&h| m.from_vertex(h) == VertId::new(0))
        .unwrap();
    assert_eq!(uv[h.index()], [9.0, 9.0]);
}

#[test]
fn selection_limits_joins() {
    let mut m = two_cells();
    let r = tris_to_quads(
        &mut m,
        Some(&[FaceId::new(0), FaceId::new(1), FaceId::new(2)]),
        &TrisToQuadsOptions::default(),
    );
    m.validate().unwrap();
    assert_eq!(r.joined, 1);
    assert_eq!(m.num_faces(), 3);
    assert_eq!(degree_count(&m, 4), 1);
    assert_eq!(r.new_faces.len(), 1);
    // Both triangles map to the quad, which takes face 0's place.
    assert_eq!(r.face_map[0], Some(FaceId::new(0)));
    assert_eq!(r.face_map[1], Some(FaceId::new(0)));
    assert_eq!(r.new_faces[0], FaceId::new(0));
}

#[test]
fn shape_threshold_on_sheared_grid() {
    let mut src = sheared_grid();
    triangulate_faces(&mut src, None, QuadMethod::Fixed, NgonMethod::Clip);
    assert_eq!(src.num_faces(), 32);
    let mut m = src.clone();
    let opts = TrisToQuadsOptions {
        shape_threshold_deg: 0.0,
        ..Default::default()
    };
    let r = tris_to_quads(&mut m, None, &opts);
    assert_eq!(r.joined, 0);
    assert_eq!(m, src);
    let mut m = src.clone();
    let r = tris_to_quads(&mut m, None, &TrisToQuadsOptions::default());
    m.validate().unwrap();
    assert_eq!(r.joined, 16);
    assert_eq!(degree_count(&m, 4), 16);
    assert_eq!(m.num_faces(), 16);
    assert!((total_area(&m) - 16.0).abs() < 1e-3);
}

#[test]
fn face_threshold_zero_still_joins_flat_pairs_only() {
    // A 90 degree fold: with threshold 0 the bent pair stays, flat pairs join.
    let mut m = Mesh::cube(2.0);
    triangulate_faces(&mut m, None, QuadMethod::Fixed, NgonMethod::Clip);
    let opts = TrisToQuadsOptions {
        face_threshold_deg: 0.0,
        ..Default::default()
    };
    let r = tris_to_quads(&mut m, None, &opts);
    m.validate().unwrap();
    assert_eq!(r.joined, 6);
}

#[test]
fn deterministic() {
    let run = || {
        let mut m = Mesh::cylinder(1.0, 2.0, 24, true);
        triangulate_faces(&mut m, None, QuadMethod::Beauty, NgonMethod::Beauty);
        let mut q = Mesh::uv_sphere(1.0, 12, 6);
        triangulate_faces(&mut q, None, QuadMethod::ShortestDiagonal, NgonMethod::Clip);
        let r = tris_to_quads(&mut q, None, &TrisToQuadsOptions::default());
        (m, q, r)
    };
    let (a, b, c) = run();
    let (x, y, z) = run();
    assert_eq!(a, x);
    assert_eq!(b, y);
    assert_eq!(c, z);
    a.validate().unwrap();
    b.validate().unwrap();
}

#[test]
fn collinear_corners_never_make_zero_area_triangles() {
    // Convex outline with straight corners next to corner 0: a fan from
    // corner 0 would give the zero-area triangle (0, 1, 2).
    let shapes: Vec<Vec<Point3>> = vec![
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 2.0, 0.0],
            [0.0, 2.0, 0.0],
        ],
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
            [3.0, 1.0, 0.0],
            [3.0, 2.0, 0.0],
            [0.0, 2.0, 0.0],
            [0.0, 1.0, 0.0],
        ],
    ];
    for p in &shapes {
        let poly: Vec<u32> = (0..p.len() as u32).collect();
        for method in [NgonMethod::Clip, NgonMethod::Beauty] {
            let mut m = Mesh::from_polygons(p, std::slice::from_ref(&poly)).unwrap();
            triangulate_faces(&mut m, None, QuadMethod::Beauty, method);
            m.validate().unwrap();
            assert_eq!(m.num_faces(), p.len() - 2);
            // check_up_triangles asserts every triangle has positive area.
            let area = check_up_triangles(&m);
            assert!((area - shoelace(p)).abs() < 1e-4, "{method:?}: {area}");
        }
    }
}

/// A star outline with `m` corners (every other one pulled in): not convex.
fn star(m: usize) -> Vec<Point3> {
    (0..m)
        .map(|i| {
            let t = i as f64 / m as f64 * std::f64::consts::TAU;
            let r = if i % 2 == 0 { 1.0 } else { 0.9 };
            [(r * t.cos()) as f32, (r * t.sin()) as f32, 0.0]
        })
        .collect()
}

#[test]
fn large_ngon_work_estimate() {
    let ring = |m: usize| -> Vec<Point3> {
        (0..m)
            .map(|i| {
                let t = i as f64 / m as f64 * std::f64::consts::TAU;
                [t.cos() as f32, t.sin() as f32, 0.0]
            })
            .collect()
    };
    let one = |p: &Vec<Point3>| {
        let poly: Vec<u32> = (0..p.len() as u32).collect();
        Mesh::from_polygons(p, std::slice::from_ref(&poly)).unwrap()
    };
    // A 50k-corner convex ring is a fan: linear work, even with Beauty
    // (no flips above MAX_FLIP_CORNERS), and it runs.
    let mut disc = one(&ring(50_000));
    let f = disc.faces().next().unwrap();
    assert_eq!(triangulate_work(&disc, f, NgonMethod::Beauty), 50_000);
    triangulate_faces(&mut disc, None, QuadMethod::Beauty, NgonMethod::Beauty);
    disc.validate().unwrap();
    assert_eq!(disc.num_faces(), 49_998);
    // A 50k-corner star needs clipping: quadratic work (the command layer
    // refuses it before running).
    let s = one(&star(50_000));
    let f = s.faces().next().unwrap();
    assert_eq!(triangulate_work(&s, f, NgonMethod::Clip), 10_000_000_000);
    // A small star gets flips on top.
    let s = one(&star(100));
    let f = s.faces().next().unwrap();
    assert_eq!(triangulate_work(&s, f, NgonMethod::Beauty), 50_000);
}

/// Clips `p` (counter-clockwise in XY) and checks the triangulation: m - 2
/// triangles, all counter-clockwise, area equal to the polygon's, and the
/// steps within the budget's work units.
fn clip_within_work(p: &[Point3]) -> u64 {
    let m = p.len();
    let mut tris = Vec::new();
    let p2: Vec<[f32; 2]> = p.iter().map(|q| [q[0], q[1]]).collect();
    let steps = ear_clip_steps(&p2, &mut tris);
    assert_eq!(tris.len(), m - 2);
    let mut area = 0.0f64;
    for t in &tris {
        let [a, b, c] = t.map(|i| p[i as usize]);
        let z = cross(sub(b, a), sub(c, a))[2] as f64;
        assert!(z > 0.0, "triangle {t:?} keeps the polygon's orientation");
        area += 0.5 * z;
    }
    let want = shoelace(p);
    assert!((area - want).abs() < 1e-6 * want.abs().max(1.0), "{area} vs {want}");
    let poly: Vec<u32> = (0..m as u32).collect();
    let mesh = Mesh::from_polygons(p, std::slice::from_ref(&poly)).unwrap();
    let f = mesh.faces().next().unwrap();
    let work = triangulate_work(&mesh, f, NgonMethod::Clip);
    assert!(steps <= work, "{m} corners: {steps} steps over {work} work units");
    steps
}

/// Outlines that are clipped twice stay within the work charged for one.
#[test]
fn clipping_again_stays_within_the_work() {
    let circle = |i: usize, m: usize, r: f64| {
        let a = i as f64 * std::f64::consts::TAU / m as f64;
        [(r * a.cos()) as f32, (r * a.sin()) as f32]
    };
    let m = 8001;
    // It winds round 4000 times: each corner turns left, none is an ear.
    let star: Vec<[f32; 2]> = (0..m).map(|i| circle(i * 4000 % m, m, 1.0)).collect();
    // Teeth whose sides cross those of their neighbours.
    let saw: Vec<[f32; 2]> = (0..m).map(|i| circle(i * 5 % m, m, 1.0 + (i % 2) as f64)).collect();
    // Teeth with corners in line, on a slope, so that rounding decides.
    let mut comb = vec![];
    for i in 0..m / 4 {
        let x = i as f32 / 3.0;
        comb.extend([[x, 0.7 * x], [x + 0.1, 0.7 * x + 9.0], [x + 0.2, 0.7 * x]]);
    }
    comb.extend([[m as f32 / 12.0, 200.0 + m as f32], [0.0, 100.0 + m as f32]]);
    for p in [star, saw, comb] {
        let bound = CLIP_WORK_FACTOR * (p.len() * p.len()) as u64;
        let first = ear_clip_steps(&p, &mut Vec::new());
        let (all, _) = clip_within(&p, first, &mut 0);
        assert!(all <= bound, "{all} steps of {bound}");
        // However little is left.
        for left in [0, 1, p.len() as u64, 10 * p.len() as u64, bound / 7] {
            let (all, tris) = clip_within(&p, bound - left, &mut 0);
            assert!(all <= bound && (left > bound / 8 || tris.is_none()), "{all} of {bound}");
        }
    }
}

#[test]
fn deep_comb_and_spiral_clip_within_their_work() {
    // A comb of deep triangular teeth: every valley is a reflex corner.
    // About 8000 corners: 4 m² is just under the triangulate_work cap.
    let teeth = 3998;
    let mut comb: Vec<Point3> = vec![[0.0, 0.0, 0.0], [2.0 * teeth as f32, 0.0, 0.0]];
    for t in (0..teeth).rev() {
        comb.push([2.0 * t as f32 + 2.0, 1.0, 0.0]);
        comb.push([2.0 * t as f32 + 1.0, 50.0, 0.0]);
    }
    comb.push([0.0, 1.0, 0.0]);
    let m = comb.len() as u64;
    // MAX_TRIANGULATE_WORK (command layer) is 1 << 28.
    assert!(4 * m * m <= 1 << 28, "{m}");
    clip_within_work(&comb);
    // A thick spiral of three turns: long reflex runs on its inner arm.
    let k = 1000;
    let arm = |w: f64| -> Vec<Point3> {
        (0..k)
            .map(|i| {
                let t = i as f64 * 0.02;
                let r = 1.0 + 0.1 * t + w;
                [(r * t.cos()) as f32, (r * t.sin()) as f32, 0.0]
            })
            .collect()
    };
    let mut spiral = arm(0.3);
    spiral.extend(arm(0.0).into_iter().rev());
    clip_within_work(&spiral);
}
