use super::*;
use crate::attr::{AttrData, AttrDomain, MATERIAL, UV0};
use crate::handles::HalfEdgeId;
use crate::skin::{Influence, SkinWeights};

/// `n` x `n` quads over [-1, 1]^2 in the XY plane facing +Z, with
/// `uv0 = (x, y)`.
fn grid(n: u32) -> Mesh {
    let mut pos = Vec::new();
    let mut fs = Vec::new();
    let c = |i: u32| -1.0 + 2.0 * i as f32 / n as f32;
    for j in 0..=n {
        for i in 0..=n {
            pos.push([c(i), c(j), 0.0]);
            if i < n && j < n {
                let a = j * (n + 1) + i;
                fs.push(vec![a, a + 1, a + n + 2, a + n + 1]);
            }
        }
    }
    with_uv(Mesh::from_polygons(&pos, &fs).unwrap())
}

fn with_uv(mut m: Mesh) -> Mesh {
    let uv: Vec<[f32; 2]> = (0..m.halfedge_slots() as u32)
        .map(|h| {
            let p = m.position(m.from_vertex(HalfEdgeId(h)));
            [p[0], p[1]]
        })
        .collect();
    m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv))
        .unwrap();
    m
}

fn circle(m: u32, r: f64) -> Vec<Point3> {
    (0..m)
        .map(|i| {
            let a = 2.0 * std::f64::consts::PI * (i as f64 + 0.3) / m as f64;
            [
                (r * libm::cos(a) + 0.013) as f32,
                (r * libm::sin(a) + 0.007) as f32,
                1.0,
            ]
        })
        .collect()
}

const DOWN: KnifeProjectOptions = KnifeProjectOptions {
    direction: [0.0, 0.0, -1.0],
    through: false,
    closed: true,
    ends: KnifeEnds::Trim,
    threshold: None,
};

/// Valid, the flat area kept, every face the right way up and every
/// corner's UV its position.
fn sound(m: &Mesh, area: f32) {
    m.validate().unwrap();
    let mut a = 0.0;
    let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    for f in m.faces() {
        let n = m.face_newell(f);
        assert!(n[2] > 0.0, "{f:?} is turned over or flat: {n:?}");
        a += 0.5 * n[2];
        for h in m.face_halfedges(f) {
            let p = m.position(m.from_vertex(h));
            let u = uv[h.index()];
            assert!(
                (p[0] - u[0]).abs() < 2e-5 && (p[1] - u[1]).abs() < 2e-5,
                "{p:?} vs {u:?}"
            );
        }
    }
    assert!((a - area).abs() < 1e-4, "area {a} vs {area}");
}

fn counts(m: &Mesh) -> (usize, usize, usize) {
    (m.num_faces(), m.num_vertices(), m.num_edges())
}

fn polygon_area(p: &[Point3]) -> f32 {
    let n = p.len();
    0.5 * (0..n)
        .map(|i| p[i][0] * p[(i + 1) % n][1] - p[i][1] * p[(i + 1) % n][0])
        .sum::<f32>()
}

fn area_of(m: &Mesh, fs: &[FaceId]) -> f32 {
    fs.iter().map(|&f| m.face_area(f)).sum()
}

/// Counts measured on Blender 5.0.1 (the outline as a prism through the
/// grid, `mesh.intersect`).
#[test]
fn closed_outlines_match_blender_counts() {
    for (n, k, r, want) in [
        (8, 12, 0.6, (84, 113, 196)),
        (64, 64, 0.6, (4248, 4441, 8688)),
        (8, 8, 0.05, (68, 93, 160)),
        (2, 6, 0.2, (8, 19, 26)),
    ] {
        let mut m = grid(n);
        let c = circle(k, r);
        let res = knife_project(&mut m, &c, &DOWN).unwrap();
        sound(&m, 4.0);
        assert_eq!(counts(&m), want, "n {n}, {k} corners: {res:?}");
        assert_eq!((res.trimmed, res.skipped), (0, 0));
        let (a, b) = (area_of(&m, &res.inside), polygon_area(&c));
        assert!((a - b).abs() < 1e-4, "inside {a} vs {b}");
        // The same line over the surface.
        let mut s = grid(n);
        let o = KnifeOptions {
            closed: true,
            ..Default::default()
        };
        let sr = knife_surface(&mut s, &c, &o).unwrap();
        sound(&s, 4.0);
        assert_eq!(counts(&s), want, "surface, n {n}, {k} corners");
        let a = area_of(&s, &sr.inside);
        assert!((a - b).abs() < 1e-4, "surface: inside {a} vs {b}");
    }
}

#[test]
fn open_lines_trim_or_extend() {
    let line = [[-0.8, 0.1, 0.5], [0.33, 0.27, 0.5], [0.55, -0.71, 0.5]];
    let open = KnifeProjectOptions {
        closed: false,
        ..DOWN
    };
    let mut m = grid(8);
    let r = knife_project(&mut m, &line, &open).unwrap();
    sound(&m, 4.0);
    assert_eq!(counts(&m), (74, 93, 166));
    assert_eq!((r.trimmed, r.skipped), (2, 0));
    assert!(r.inside.is_empty());
    // Ends kept: measured on Blender 5.0.1 (Intersect (Knife) with a wall).
    let mut j = grid(8);
    let o = KnifeProjectOptions {
        ends: KnifeEnds::Join,
        ..open
    };
    let r = knife_project(&mut j, &line, &o).unwrap();
    sound(&j, 4.0);
    assert_eq!(counts(&j), (76, 95, 170));
    assert_eq!((r.trimmed, r.skipped), (0, 0));
    assert_eq!(r.cut_edges.len(), 13);
    // A line inside one face, joined at both ends.
    let mut j = grid(1);
    let r = knife_surface(
        &mut j,
        &[[0.1, 0.1, 0.0], [0.5, 0.2, 0.0]],
        &KnifeOptions {
            ends: KnifeEnds::Join,
            ..Default::default()
        },
    )
    .unwrap();
    sound(&j, 4.0);
    assert_eq!(
        (counts(&j).0, r.new_vertices.len(), r.cut_edges.len()),
        (2, 2, 1)
    );
    let mut e = grid(8);
    let o = KnifeProjectOptions {
        ends: KnifeEnds::Extend,
        ..open
    };
    let r = knife_project(&mut e, &line, &o).unwrap();
    sound(&e, 4.0);
    assert_eq!((counts(&e).0, r.trimmed), (76, 0));
    // A line wholly inside one face: nothing, or a cut right across.
    let short = [[0.02, 0.05, 0.0], [0.2, 0.1, 0.0]];
    let mut m = grid(2);
    let before = m.clone();
    let r = knife_surface(&mut m, &short, &KnifeOptions::default()).unwrap();
    assert_eq!((r.trimmed, r.split_faces), (1, 0));
    assert_eq!(m, before);
    let o = KnifeOptions {
        ends: KnifeEnds::Extend,
        ..Default::default()
    };
    let r = knife_surface(&mut m, &short, &o).unwrap();
    sound(&m, 4.0);
    assert_eq!((r.split_faces, counts(&m).0), (1, 5));
}

/// Loops closed inside one face become faces joined to the outline.
#[test]
fn islands_inside_one_face() {
    let mut m = grid(1);
    let sq = |x: f32, y: f32, r: f32| -> Vec<Point3> {
        [[-r, -r], [r, -r], [r, r], [-r, r]]
            .iter()
            .map(|d| [x + d[0], y + d[1], 0.0])
            .collect()
    };
    let r = knife_project(&mut m, &sq(0.1, 0.2, 0.3), &DOWN).unwrap();
    sound(&m, 4.0);
    // The square, and the ring around it as two faces.
    assert_eq!(counts(&m), (3, 8, 10));
    assert_eq!((r.inside.len(), r.cut_edges.len()), (1, 4));
    assert!((area_of(&m, &r.inside) - 0.36).abs() < 1e-5);
    // A second and third island, one inside the first.
    let r = knife_project(&mut m, &sq(0.1, 0.2, 0.1), &DOWN).unwrap();
    assert!((area_of(&m, &r.inside) - 0.04).abs() < 1e-5);
    let r = knife_project(&mut m, &sq(-0.7, -0.7, 0.1), &DOWN).unwrap();
    assert!((area_of(&m, &r.inside) - 0.04).abs() < 1e-5);
    sound(&m, 4.0);
    // An outline with a hole, and two parts at once, from a mesh.
    let mut pos = Vec::new();
    for s in [sq(0.0, 0.0, 0.5), sq(0.0, 0.0, 0.25), sq(-0.8, 0.8, 0.1)] {
        pos.extend(s);
    }
    let fs: Vec<Vec<u32>> = vec![
        vec![0, 1, 5, 4],
        vec![1, 2, 6, 5],
        vec![2, 3, 7, 6],
        vec![3, 0, 4, 7],
        vec![8, 9, 10, 11],
    ];
    let cutter = Mesh::from_polygons(&pos, &fs).unwrap();
    let mut m = grid(1);
    let r = knife_project_mesh(&mut m, &cutter, &DOWN).unwrap();
    sound(&m, 4.0);
    assert_eq!((r.skipped, r.trimmed, r.cut_edges.len()), (0, 0, 12));
    assert!((area_of(&m, &r.inside) - 0.79).abs() < 1e-5);
}

#[test]
fn through_vertices_along_edges_and_crossing_itself() {
    // Corner to corner, through vertices only.
    let mut m = grid(4);
    let d = [[-1.0, -1.0, 0.0], [1.0, 1.0, 0.0]];
    let r = knife_surface(&mut m, &d, &KnifeOptions::default()).unwrap();
    sound(&m, 4.0);
    assert_eq!(counts(&m), (20, 25, 44));
    assert!(r.new_vertices.is_empty());
    assert_eq!(r.cut_edges.len(), 4);
    // Along an edge line: nothing to cut, the edges are reported.
    let l = [[-1.0, 0.5, 0.0], [0.5, 0.5, 0.0]];
    let r = knife_surface(&mut m, &l, &KnifeOptions::default()).unwrap();
    assert_eq!((r.split_faces, r.cut_edges.len()), (0, 3));
    let open = KnifeProjectOptions {
        closed: false,
        ..DOWN
    };
    let r = knife_project(&mut m, &l, &open).unwrap();
    assert_eq!((r.split_faces, r.cut_edges.len()), (0, 3));
    assert_eq!(counts(&m), (20, 25, 44));
    // A closed box with one side along an edge line and corners on edges.
    let mut m = grid(2);
    let b = [
        [-0.5, 0.0, 0.0],
        [0.5, 0.0, 0.0],
        [0.5, 0.5, 0.0],
        [-0.5, 0.5, 0.0],
    ];
    let r = knife_project(&mut m, &b, &DOWN).unwrap();
    sound(&m, 4.0);
    assert!((area_of(&m, &r.inside) - 0.5).abs() < 1e-5);
    assert_eq!((r.skipped, r.trimmed), (0, 0));
    // A figure eight inside one face: its crossing becomes a vertex.
    let mut m = grid(1);
    let e = [
        [-0.5, -0.5, 0.0],
        [0.5, 0.5, 0.0],
        [0.5, -0.5, 0.0],
        [-0.5, 0.5, 0.0],
    ];
    let r = knife_project(&mut m, &e, &DOWN).unwrap();
    sound(&m, 4.0);
    assert_eq!((r.new_vertices.len(), r.skipped), (5, 0));
    assert!((area_of(&m, &r.inside) - 0.5).abs() < 1e-5);
}

#[test]
fn front_hidden_and_through() {
    // Two floors: only the upper one is cut unless `through`.
    let two = || {
        let a = grid(4);
        let mut pos: Vec<Point3> = a.positions().to_vec();
        pos.extend(a.positions().iter().map(|p| [p[0], p[1], -1.0]));
        let mut fs: Vec<Vec<u32>> = Vec::new();
        for off in [0, 25] {
            for f in a.faces() {
                fs.push(a.face_vertices(f).map(|v| v.0 + off).collect());
            }
        }
        with_uv(Mesh::from_polygons(&pos, &fs).unwrap())
    };
    let c = circle(8, 0.4);
    let mut m = two();
    let r = knife_project(&mut m, &c, &DOWN).unwrap();
    let front = m.num_faces() - 32;
    assert!(front > 0);
    assert!(r.new_vertices.iter().all(|&v| m.position(v)[2] == 0.0));
    let mut m = two();
    let o = KnifeProjectOptions {
        through: true,
        ..DOWN
    };
    let r = knife_project(&mut m, &c, &o).unwrap();
    sound(&m, 8.0);
    assert_eq!(m.num_faces() - 32, 2 * front);
    assert!((area_of(&m, &r.inside) - 2.0 * polygon_area(&c)).abs() < 1e-4);
    // Through a box beside its corner: the cut runs down both side faces.
    let mut m = Mesh::cube(2.0);
    let o = KnifeProjectOptions {
        direction: [0.0, -1.0, 0.0],
        closed: false,
        ..o
    };
    let l = [[-2.0, 5.0, 0.2], [2.0, 5.0, 0.4]];
    let r = knife_project(&mut m, &l, &o).unwrap();
    m.validate().unwrap();
    assert_eq!(counts(&m), (10, 12, 20));
    assert_eq!((r.cut_edges.len(), r.split_faces), (4, 4));
}

#[test]
fn over_the_edges_of_a_box_and_off_a_border() {
    // From the top of a cube down its +X side.
    let mut m = Mesh::cube(2.0);
    let p = [[0.0, 1.0, 0.1], [1.0, 0.0, 0.1]];
    let o = KnifeOptions {
        ends: KnifeEnds::Extend,
        ..Default::default()
    };
    let r = knife_surface(&mut m, &p, &o).unwrap();
    m.validate().unwrap();
    assert_eq!((r.split_faces, counts(&m).0), (2, 8));
    assert_eq!(m.euler_characteristic(), 2);
    // Round the whole box and back.
    let mut m = Mesh::cube(2.0);
    let p = [
        [0.0, 1.0, 0.1],
        [1.0, 0.0, 0.1],
        [0.0, -1.0, 0.1],
        [-1.0, 0.0, 0.1],
    ];
    let c = KnifeOptions {
        closed: true,
        ..Default::default()
    };
    let r = knife_surface(&mut m, &p, &c).unwrap();
    m.validate().unwrap();
    assert_eq!((m.num_faces(), r.trimmed), (10, 0));
    assert!((area_of(&m, &r.inside) - (4.0 + 4.0 * 2.0 * 0.9)).abs() < 1e-4);
    // Over a hole: refused, nothing changed.
    let mut m = grid(4);
    m.delete_face(FaceId(5), false).unwrap();
    let before = m.clone();
    let l = [[-0.9, -0.3, 0.0], [0.9, -0.3, 0.0]];
    let e = knife_surface(&mut m, &l, &KnifeOptions::default());
    assert_eq!(e, Err(KnifeError::OffSurface(0)));
    assert_eq!(m, before);
}

#[test]
fn layers_weights_and_seams_follow() {
    let mut m = grid(2);
    m.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(vec![3, 4, 5, 6]))
        .unwrap();
    let mut w = SkinWeights::new(9);
    for v in 0..9 {
        let x = m.position(VertId(v as u32))[0] * 0.5 + 0.5;
        let i = [(0u16, 1.0 - x), (1, x)].map(|(bone, weight)| Influence { bone, weight });
        w.set(v, &i).unwrap();
    }
    m.set_skin_weights(w).unwrap();
    let seam = m.find_halfedge(VertId(1), VertId(4)).unwrap().edge();
    m.set_seam(seam, true);
    let r = knife_project(&mut m, &circle(6, 0.5), &DOWN).unwrap();
    sound(&m, 4.0);
    let sw = m.skin_weights().unwrap();
    for &v in &r.new_vertices {
        let x = m.position(v)[0] * 0.5 + 0.5;
        let got: f32 = sw
            .get(v.index())
            .iter()
            .filter(|i| i.bone == 1)
            .map(|i| i.weight)
            .sum();
        assert!((got - x).abs() < 1e-4, "{got} vs {x}");
    }
    let mats = m
        .attr(AttrDomain::Face, MATERIAL)
        .unwrap()
        .as_i32()
        .unwrap();
    for f in m.faces() {
        let c = m.face_centroid(f);
        let want = 3 + i32::from(c[0] > 0.0) + 2 * i32::from(c[1] > 0.0);
        assert_eq!(mats[f.index()], want, "{c:?}");
    }
    let len: f32 = m
        .edges()
        .filter(|&e| m.is_seam(e))
        .map(|e| {
            let (a, b) = m.edge_vertices(e);
            (m.position(a)[1] - m.position(b)[1]).abs()
        })
        .sum();
    assert!((len - 1.0).abs() < 1e-5);
}

#[test]
fn refusals_leave_the_mesh() {
    let mut m = grid(2);
    let before = m.clone();
    let p = [[0.0; 3], [1.0, 0.0, 0.0]];
    let o = KnifeOptions::default();
    assert_eq!(
        knife_surface(&mut m, &p[..1], &o),
        Err(KnifeError::PointCount(1))
    );
    let c = KnifeOptions { closed: true, ..o };
    assert_eq!(
        knife_surface(&mut m, &p, &c),
        Err(KnifeError::PointCount(2))
    );
    let n = [[0.0; 3], [f32::NAN, 0.0, 0.0]];
    assert_eq!(knife_surface(&mut m, &n, &o), Err(KnifeError::NotFinite));
    let z = KnifeProjectOptions {
        direction: [0.0; 3],
        closed: false,
        ..DOWN
    };
    assert_eq!(
        knife_project(&mut m, &p, &z),
        Err(KnifeError::ZeroDirection)
    );
    assert_eq!(
        knife_surface(&mut Mesh::new(), &p, &o),
        Err(KnifeError::NoFaces)
    );
    // Seen edge-on a flat cutter has no outline.
    let side = KnifeProjectOptions {
        direction: [0.0, 0.0, 1.0],
        ..DOWN
    };
    let wall = Mesh::from_polygons(
        &[
            [0.0, 0.0, 0.0],
            [0.5, 0.0, 0.0],
            [0.5, 0.0, 1.0],
            [0.0, 0.0, 1.0],
        ],
        &[vec![0u32, 1, 2, 3]],
    )
    .unwrap();
    assert_eq!(
        knife_project_mesh(&mut m, &wall, &side),
        Err(KnifeError::NoOutline)
    );
    // Beside the mesh: nothing happens.
    let far: Vec<Point3> = circle(5, 0.2)
        .iter()
        .map(|p| [p[0] + 9.0, p[1], 0.0])
        .collect();
    let r = knife_project(&mut m, &far, &DOWN).unwrap();
    assert_eq!(r, KnifeResult::default());
    assert_eq!(m, before);
}

/// Loose arms and the stem they share go; a corner a hair past an edge
/// leaves no trace.
#[test]
fn loose_branches_and_stubs() {
    let mut m = grid(1);
    // Up into the face, then to and fro: a T hanging on the lower edge.
    let t = [
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.4, 0.0, 0.0],
        [-0.4, 0.0, 0.0],
    ];
    let o = KnifeProjectOptions {
        closed: false,
        ..DOWN
    };
    let r = knife_project(&mut m, &t, &o).unwrap();
    sound(&m, 4.0);
    assert_eq!((m.num_faces(), r.split_faces, r.skipped), (1, 0, 0));
    assert!(r.cut_edges.is_empty(), "{r:?}");
    assert!(r.trimmed > 0);
    for ends in [KnifeEnds::Trim, KnifeEnds::Join] {
        let mut m = grid(2);
        // Corners 2e-5 past the line x = 0 (the threshold is 1.4e-5).
        let p = [[-0.5, 0.08, 0.0], [2e-5, 0.1, 0.0], [-0.5, 0.12, 0.0]];
        let r = knife_project(&mut m, &p, &KnifeProjectOptions { ends, ..DOWN }).unwrap();
        sound(&m, 4.0);
        assert_eq!((r.trimmed, r.skipped), (0, 0), "{ends:?}");
        for e in m.edges() {
            let h = e.halfedge(0);
            let (a, b) = (m.position(m.from_vertex(h)), m.position(m.to_vertex(h)));
            assert!(
                crate::math::length(crate::math::sub(a, b)) > 1e-3,
                "{ends:?}"
            );
        }
    }
}

/// Corners a little more than the threshold off a grid line: the short way
/// from there to the line is a cut like any other, so the line stays closed.
#[test]
fn corners_beside_edges_leave_no_gap() {
    let thr = 8f64.sqrt() * 5e-6;
    let mut rng = 7u32;
    let mut next = || {
        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (rng >> 8) as f64 / (1u32 << 24) as f64
    };
    for round in 0..60 {
        let n = 12;
        let p: Vec<Point3> = (0..n)
            .map(|i| {
                let a = std::f64::consts::TAU * (i as f64 + 0.6 * next()) / n as f64;
                let r = 0.5 + 0.3 * next();
                let mut q = [r * a.cos(), r * a.sin()];
                // Beside a line of the 16 x 16 grid, on either side.
                let k = usize::from(next() < 0.5);
                let off = thr * (1.05 + 2.0 * next()) * if next() < 0.5 { -1.0 } else { 1.0 };
                q[k] = (q[k] * 8.0).round() / 8.0 + off;
                [q[0] as f32, q[1] as f32, 0.0]
            })
            .collect();
        for over in [false, true] {
            let mut m = grid(16);
            let r = if over {
                let o = KnifeOptions {
                    closed: true,
                    ..Default::default()
                };
                knife_surface(&mut m, &p, &o).unwrap()
            } else {
                knife_project(&mut m, &p, &DOWN).unwrap()
            };
            sound(&m, 4.0);
            assert_eq!((r.trimmed, r.skipped), (0, 0), "{round} {over}");
            let mut deg = std::collections::HashMap::new();
            for e in &r.cut_edges {
                let h = e.halfedge(0);
                *deg.entry(m.from_vertex(h)).or_insert(0) += 1;
                *deg.entry(m.to_vertex(h)).or_insert(0) += 1;
            }
            assert!(deg.values().all(|&d| d > 1), "{round} {over}: a gap");
            let (a, b) = (area_of(&m, &r.inside), polygon_area(&p).abs());
            assert!((a - b).abs() < 1e-3, "{round} {over}: {a} {b}");
        }
    }
}

/// Random polylines over random surfaces: always valid, the surface's area
/// and shape kept.
#[test]
fn random_cuts_keep_the_surface() {
    let mut seed = 0x9e37_79b9u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed % 20001) as f32 / 10000.0 - 1.0
    };
    for round in 0..200 {
        let mut m = grid(1 + round % 5);
        let mut skipped = 0;
        for cut in 0..3 {
            let k = 3 + (round + cut) % 9;
            let mut p: Vec<Point3> = (0..k).map(|_| [rnd() * 1.1, rnd() * 1.1, 0.0]).collect();
            if round % 3 == 0 {
                // Snap to a lattice: vertices, edges, overlaps.
                p.iter_mut()
                    .flatten()
                    .for_each(|x| *x = (*x * 4.0).round() * 0.25);
            }
            let o = KnifeProjectOptions {
                closed: cut != 1,
                ends: [KnifeEnds::Trim, KnifeEnds::Extend, KnifeEnds::Join]
                    [(round as usize / 3) % 3],
                ..DOWN
            };
            skipped += knife_project(&mut m, &p, &o).unwrap().skipped;
            if cut == 2 {
                let _ = knife_surface(&mut m, &p, &KnifeOptions::default());
            }
            m.validate().unwrap();
        }
        let a: f32 = m.faces().map(|f| 0.5 * m.face_newell(f)[2]).sum();
        assert!((a - 4.0).abs() < 1e-3, "round {round}: area {a}");
        assert_eq!(skipped, 0, "round {round}");
    }
}
