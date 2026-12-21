use super::*;

/// Tiny deterministic LCG (Knuth's MMIX constants).
struct Rng(u64);

impl Rng {
    fn next_f64(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, n: usize) -> usize {
        ((self.next_f64() * n as f64) as usize).min(n - 1)
    }
}

fn f64p(p: Point3) -> [f64; 3] {
    [p[0] as f64, p[1] as f64, p[2] as f64]
}

/// The hull's triangles as positions, in face order.
fn triangles(r: &HullResult) -> Vec<[Point3; 3]> {
    let m = &r.mesh;
    m.faces()
        .map(|f| {
            let v: Vec<Point3> = m.face_vertices(f).map(|v| m.position(v)).collect();
            assert_eq!(v.len(), 3, "hull faces are triangles");
            [v[0], v[1], v[2]]
        })
        .collect()
}

fn volume(r: &HullResult) -> f64 {
    triangles(r)
        .iter()
        .map(|t| {
            let (a, b, c) = (f64p(t[0]), f64p(t[1]), f64p(t[2]));
            dot(&a, &cross(&b, &c)) / 6.0
        })
        .sum()
}

/// Closed, valid, manifold genus-0 surface; vertices map back to the input.
fn check_hull(points: &[Point3], r: &HullResult) {
    let m = &r.mesh;
    assert!(m.validate().is_ok(), "{:?}", m.validate());
    assert!(m.boundary_loops().is_empty(), "hull is closed");
    assert_eq!(m.euler_characteristic(), 2);
    assert_eq!(m.num_vertices(), r.hull_vertices.len());
    assert_eq!(
        m.num_faces(),
        2 * m.num_vertices() - 4,
        "closed triangle sphere"
    );
    assert_eq!(r.interior_points, points.len() - r.hull_vertices.len());
    assert!(
        r.hull_vertices.windows(2).all(|w| w[0] < w[1]),
        "sorted, unique"
    );
    for (i, &h) in r.hull_vertices.iter().enumerate() {
        assert_eq!(
            m.position(VertId::new(i as u32)),
            points[h as usize],
            "output vertex {i} is input point {h}"
        );
    }
    // Every input point is inside or on every face plane (exact).
    for t in triangles(r) {
        let (a, b, c) = (f64p(t[0]), f64p(t[1]), f64p(t[2]));
        for (i, &p) in points.iter().enumerate() {
            assert!(
                orient(&a, &b, &c, &f64p(p)) >= 0.0,
                "point {i} {p:?} is outside face {t:?}"
            );
        }
    }
    assert!(volume(r) > 0.0, "faces point outwards");
}

/// Triangles as bit patterns, each rotated to its smallest corner, sorted.
fn canonical(r: &HullResult) -> Vec<[[u32; 3]; 3]> {
    let bits = |p: Point3| [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()];
    let mut out: Vec<[[u32; 3]; 3]> = triangles(r)
        .iter()
        .map(|t| {
            let b = [bits(t[0]), bits(t[1]), bits(t[2])];
            (0..3)
                .map(|k| [b[k], b[(k + 1) % 3], b[(k + 2) % 3]])
                .min()
                .unwrap()
        })
        .collect();
    out.sort_unstable();
    out
}

fn cube_corners() -> Vec<Point3> {
    let mut v = Vec::new();
    for x in [-1.0, 1.0] {
        for y in [-1.0, 1.0] {
            for z in [-1.0, 1.0] {
                v.push([x, y, z]);
            }
        }
    }
    v
}

#[test]
fn cube_with_interior_face_and_edge_points() {
    // Face and edge points first, so the extreme-point search meets them
    // before the corners.
    let mut pts: Vec<Point3> = vec![
        [-1.0, 0.25, 1.0], // edge
        [1.0, 0.0, 0.0],   // face centre
        [0.0, -1.0, 0.5],  // face
        [1.0, 1.0, 0.0],   // edge midpoint
        [0.0, -1.0, -1.0], // edge midpoint
        [-1.0, -0.5, 0.5], // face
        [0.0, 0.0, 1.0],   // face centre
        [0.0, 0.0, -1.0],  // face centre
        [0.5, 1.0, -0.75], // face
        [-1.0, 1.0, 0.3],  // edge
    ];
    let first_corner = pts.len() as u32;
    pts.extend(cube_corners());
    pts.extend([
        [0.0, 0.0, 0.0],
        [0.5, 0.2, -0.3],
        [-0.9, 0.9, 0.9],
        [0.999, -0.999, 0.5],
        [1.0, 0.5, 0.5], // face again, after the corners
    ]);
    let r = convex_hull(&pts).unwrap();
    check_hull(&pts, &r);
    assert_eq!(r.mesh.num_vertices(), 8);
    assert_eq!(r.mesh.num_faces(), 12);
    let expect: Vec<u32> = (first_corner..first_corner + 8).collect();
    assert_eq!(r.hull_vertices, expect);
    assert_eq!(r.interior_points, pts.len() - 8);
    assert!((volume(&r) - 8.0).abs() < 1e-12, "volume {}", volume(&r));
}

#[test]
fn icosahedron_and_octahedron() {
    let phi = ((1.0 + 5.0f64.sqrt()) / 2.0) as f32;
    let mut ico = Vec::new();
    for a in [-1.0, 1.0] {
        for b in [-phi, phi] {
            ico.push([0.0, a, b]);
            ico.push([a, b, 0.0]);
            ico.push([b, 0.0, a]);
        }
    }
    let r = convex_hull(&ico).unwrap();
    check_hull(&ico, &r);
    assert_eq!(r.mesh.num_vertices(), 12);
    assert_eq!(r.mesh.num_faces(), 20);
    assert_eq!(r.interior_points, 0);

    let oct: Vec<Point3> = vec![
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let r = convex_hull(&oct).unwrap();
    check_hull(&oct, &r);
    assert_eq!(r.mesh.num_vertices(), 6);
    assert_eq!(r.mesh.num_faces(), 8);
    assert!((volume(&r) - 4.0 / 3.0).abs() < 1e-12);
}

fn ball_points(n: usize, seed: u64) -> Vec<Point3> {
    let mut rng = Rng(seed);
    let mut pts = Vec::with_capacity(n);
    while pts.len() < n {
        let p = [
            rng.next_f64() * 2.0 - 1.0,
            rng.next_f64() * 2.0 - 1.0,
            rng.next_f64() * 2.0 - 1.0,
        ];
        if dot(&p, &p) <= 1.0 {
            pts.push([p[0] as f32, p[1] as f32, p[2] as f32]);
        }
    }
    pts
}

#[test]
fn random_ball() {
    let pts = ball_points(3000, 0x5eed);
    let r = convex_hull(&pts).unwrap();
    check_hull(&pts, &r);
    assert!(r.mesh.num_vertices() > 20);
    assert!(r.interior_points > 2000);
    // Volume close to the unit ball's.
    let v = volume(&r);
    assert!(
        v > 3.0 && v < 4.0 * std::f64::consts::PI / 3.0,
        "volume {v}"
    );
}

#[test]
fn random_cube_cloud() {
    let mut rng = Rng(42);
    let pts: Vec<Point3> = (0..20_000)
        .map(|_| {
            [
                rng.next_f64() as f32,
                rng.next_f64() as f32,
                rng.next_f64() as f32,
            ]
        })
        .collect();
    let r = convex_hull(&pts).unwrap();
    check_hull(&pts, &r);
    let v = volume(&r);
    assert!(v > 0.9 && v <= 1.0, "volume {v}");
}

#[test]
fn fibonacci_sphere_all_extreme() {
    let n = 2000;
    let golden = std::f64::consts::PI * (3.0 - 5.0f64.sqrt());
    let pts: Vec<Point3> = (0..n)
        .map(|i| {
            let y = 1.0 - 2.0 * (i as f64 + 0.5) / n as f64;
            let rad = (1.0 - y * y).sqrt();
            let t = golden * i as f64;
            [(rad * t.cos()) as f32, y as f32, (rad * t.sin()) as f32]
        })
        .collect();
    let r = convex_hull(&pts).unwrap();
    check_hull(&pts, &r);
    assert_eq!(r.mesh.num_vertices(), n);
    assert_eq!(r.interior_points, 0);
    assert_eq!(r.hull_vertices, (0..n as u32).collect::<Vec<_>>());
}

#[test]
fn duplicates_collapse_to_first_occurrence() {
    let corners = cube_corners();
    let mut pts = Vec::new();
    // Each corner three times, interleaved, with interior points between.
    for rep in 0..3 {
        for (k, c) in corners.iter().enumerate() {
            pts.push(*c);
            if (k + rep) % 3 == 0 {
                pts.push([0.1 * k as f32 - 0.4, 0.2, -0.1 * rep as f32]);
            }
        }
    }
    let r = convex_hull(&pts).unwrap();
    check_hull(&pts, &r);
    assert_eq!(r.mesh.num_vertices(), 8);
    assert_eq!(r.mesh.num_faces(), 12);
    for &h in &r.hull_vertices {
        let p = pts[h as usize];
        let first = pts.iter().position(|q| *q == p).unwrap() as u32;
        assert_eq!(h, first, "hull vertex is the first copy");
    }
}

#[test]
fn lattice_is_a_cube() {
    let mut pts = Vec::new();
    for x in 0..6 {
        for y in 0..6 {
            for z in 0..6 {
                pts.push([x as f32, y as f32, z as f32]);
            }
        }
    }
    let r = convex_hull(&pts).unwrap();
    check_hull(&pts, &r);
    assert_eq!(r.mesh.num_vertices(), 8);
    assert_eq!(r.mesh.num_faces(), 12);
    assert_eq!(r.interior_points, 216 - 8);
    for &h in &r.hull_vertices {
        let p = pts[h as usize];
        assert!(p.iter().all(|&c| c == 0.0 || c == 5.0), "corner {p:?}");
    }
    assert!((volume(&r) - 125.0).abs() < 1e-9);
}

#[test]
fn degenerate_inputs() {
    let three: Vec<Point3> = vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    assert_eq!(
        convex_hull(&three).unwrap_err(),
        HullError::TooFewPoints { points: 3 }
    );
    assert_eq!(
        convex_hull(&[]).unwrap_err(),
        HullError::TooFewPoints { points: 0 }
    );

    // 100 points on the tilted plane z = x + y (exact in f32).
    let coplanar: Vec<Point3> = (0..100)
        .map(|i| {
            let (x, y) = ((i % 10) as f32, (i / 10) as f32 * 0.5);
            [x, y, x + y]
        })
        .collect();
    assert_eq!(
        convex_hull(&coplanar).unwrap_err(),
        HullError::Degenerate { kind: "coplanar" }
    );

    // 4 points, 3 distinct.
    let three_distinct: Vec<Point3> = vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0; 3], [0.0, 1.0, 0.0]];
    assert_eq!(
        convex_hull(&three_distinct).unwrap_err(),
        HullError::Degenerate { kind: "coplanar" }
    );

    let collinear: Vec<Point3> = (0..50)
        .map(|i| [i as f32, 2.0 * i as f32 - 7.0, 3.0 * i as f32])
        .collect();
    assert_eq!(
        convex_hull(&collinear).unwrap_err(),
        HullError::Degenerate { kind: "collinear" }
    );

    let same: Vec<Point3> = vec![[0.5, -2.0, 3.0]; 10];
    assert_eq!(
        convex_hull(&same).unwrap_err(),
        HullError::Degenerate { kind: "coincident" }
    );

    let mut nan = cube_corners();
    nan[2][1] = f32::NAN;
    assert_eq!(
        convex_hull(&nan).unwrap_err(),
        HullError::NonFinite { index: 2 }
    );
    let mut inf = cube_corners();
    inf[5][0] = f32::INFINITY;
    assert_eq!(
        convex_hull(&inf).unwrap_err(),
        HullError::NonFinite { index: 5 }
    );
    // Display works for every variant.
    assert!(HullError::Degenerate { kind: "coplanar" }
        .to_string()
        .contains("coplanar"));
}

#[test]
fn deterministic_and_order_independent() {
    let pts = ball_points(1500, 7);
    let a = convex_hull(&pts).unwrap();
    let b = convex_hull(&pts).unwrap();
    assert_eq!(a.hull_vertices, b.hull_vertices);
    assert_eq!(a.interior_points, b.interior_points);
    let faces = |r: &HullResult| -> Vec<Vec<u32>> {
        r.mesh
            .faces()
            .map(|f| r.mesh.face_vertices(f).map(|v| v.raw()).collect())
            .collect()
    };
    assert_eq!(faces(&a), faces(&b));
    let pos =
        |r: &HullResult| -> Vec<Point3> { r.mesh.vertices().map(|v| r.mesh.position(v)).collect() };
    assert_eq!(pos(&a), pos(&b));

    // Fisher-Yates shuffle: same hull as positions.
    let mut shuffled = pts.clone();
    let mut rng = Rng(99);
    for i in (1..shuffled.len()).rev() {
        let j = rng.below(i + 1);
        shuffled.swap(i, j);
    }
    let s = convex_hull(&shuffled).unwrap();
    check_hull(&shuffled, &s);
    assert_eq!(canonical(&a), canonical(&s));
}

#[test]
fn mesh_vertices_variant() {
    let pts = ball_points(200, 3);
    let base = convex_hull(&pts).unwrap();
    let m = &base.mesh;
    let n = m.num_vertices() as u32;

    let all = convex_hull_mesh_vertices(m, None).unwrap();
    assert_eq!(all.hull_vertices, (0..n).collect::<Vec<_>>());
    assert_eq!(all.interior_points, 0);
    assert_eq!(canonical(&all), canonical(&base));

    let pick = [
        VertId::new(5),
        VertId::new(1),
        VertId::new(3),
        VertId::new(9),
        VertId::new(1),
    ];
    let sub = convex_hull_mesh_vertices(m, Some(&pick)).unwrap();
    assert_eq!(sub.hull_vertices, vec![1, 3, 5, 9]);
    assert_eq!(sub.interior_points, 0);
    assert_eq!(sub.mesh.num_faces(), 4);
    for (i, &h) in sub.hull_vertices.iter().enumerate() {
        assert_eq!(
            sub.mesh.position(VertId::new(i as u32)),
            m.position(VertId::new(h))
        );
    }

    assert_eq!(
        convex_hull_mesh_vertices(m, Some(&pick[..3])).unwrap_err(),
        HullError::TooFewPoints { points: 3 }
    );
}
