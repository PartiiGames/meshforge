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
                let r = knife_surface(&mut m, &p, &KnifeOptions::default());
                skipped += r
                    .unwrap_or_else(|e| panic!("round {round}: {e} ({p:?})"))
                    .skipped;
            }
            m.validate().unwrap();
        }
        upright(&m, 4.0, &format!("round {round}"));
        assert_eq!(skipped, 0, "round {round}");
    }
}

/// Every face the right way up by itself (a turned-over one would hide in
/// the sum), the flat area kept.
fn upright(m: &Mesh, area: f32, what: &str) {
    m.validate().unwrap();
    let mut a = 0.0;
    for f in m.faces() {
        let z = 0.5 * m.face_newell(f)[2];
        // (Slivers thinner than f32 can tell may come out as nothing.)
        assert!(z > -1e-6, "{what}: {f:?} is turned over: {z}");
        a += z;
    }
    assert!((a - area).abs() < 1e-3, "{what}: area {a} vs {area}");
}

/// A star polygon {n/k}: every segment crosses 2 (k - 1) others.
fn star(n: u32, k: u32, r: f64) -> Vec<Point3> {
    (0..n)
        .map(|i| {
            let a = std::f64::consts::TAU * ((i as u64 * k as u64) % n as u64) as f64 / n as f64;
            [(r * libm::cos(a)) as f32, (r * libm::sin(a)) as f32, 0.0]
        })
        .collect()
}

#[test]
fn long_segments_do_not_fill_the_index() {
    let view = project::View::new(DOWN.direction);
    for (n, k) in [(4001, 2000), (4001, 1000), (4001, 1)] {
        let o = project::Outline::from_points(&view, &star(n, k, 0.8), true, 1e-5);
        let len = o.index_len();
        assert!(len <= 64 * n as usize + 4096, "{{{n}/{k}}}: {len} entries");
    }
}

/// An L: three quarters of a grid as one concave face.
fn ell(n: u32) -> Mesh {
    let mut m = grid(n);
    let fs: Vec<FaceId> = m.faces().collect();
    let mut keep = Vec::new();
    for f in fs {
        let (x, y) = m.face_vertices(f).fold((0.0, 0.0), |s, v| {
            (s.0 + m.position(v)[0], s.1 + m.position(v)[1])
        });
        if x > 0.0 && y > 0.0 {
            m.delete_face(f, true).unwrap();
        } else {
            keep.push(f);
        }
    }
    crate::ops::dissolve_faces(&mut m, &keep);
    assert_eq!(m.num_faces(), 1);
    m
}

#[test]
fn through_a_concave_corner() {
    // Into the inner corner and on along the edge that starts there.
    let mut m = ell(2);
    let p = [[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
    let r = knife_surface(&mut m, &p, &KnifeOptions::default()).unwrap();
    upright(&m, 3.0, "surface");
    assert_eq!((m.num_faces(), r.skipped, r.trimmed), (2, 0, 0));
    let mut m = ell(2);
    let o = KnifeProjectOptions {
        closed: false,
        ..DOWN
    };
    knife_project(&mut m, &p, &o).unwrap();
    upright(&m, 3.0, "project");
    assert_eq!(m.num_faces(), 2);
}

/// Lines through faces with inner corners: random groups of a grid's faces
/// merged, the grid still whole, so every way over it exists.
#[test]
fn random_cuts_through_concave_faces() {
    let mut seed = 0x1234_5677u32;
    let mut rnd = move |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % n
    };
    for round in 0..200 {
        let mut m = grid(4);
        for _ in 0..3 {
            let fs: Vec<FaceId> = m.faces().collect();
            let mut at = fs[rnd(fs.len() as u32) as usize];
            let mut some = vec![at];
            for _ in 0..4 {
                let near: Vec<FaceId> = m
                    .face_halfedges(at)
                    .filter_map(|h| m.face(h.twin()))
                    .collect();
                at = near[rnd(near.len() as u32) as usize];
                some.push(at);
            }
            crate::ops::dissolve_faces(&mut m, &some);
        }
        upright(&m, 4.0, "input");
        // Every other round on a lattice: through corners, along edges.
        let step = if round % 2 == 0 { 4 } else { 1000 };
        let p: Vec<Point3> = (0..2 + rnd(4))
            .map(|_| [0, 1].map(|_| rnd(2 * step + 1) as f32 / step as f32 - 1.0))
            .map(|q| [q[0], q[1], 0.0])
            .collect();
        for over in [false, true] {
            let mut c = m.clone();
            let r = if over {
                knife_surface(&mut c, &p, &KnifeOptions::default())
            } else {
                let o = KnifeProjectOptions {
                    closed: false,
                    ..DOWN
                };
                knife_project(&mut c, &p, &o)
            };
            let what = format!("round {round}, over {over}, {p:?}");
            let r = r.unwrap_or_else(|e| panic!("{what}: {e}"));
            upright(&c, 4.0, &what);
            assert_eq!(r.skipped, 0, "{what}");
        }
    }
}

/// A line that returns to its first point, given as that point again (or a
/// point given twice), has no loose ends there.
#[test]
fn extending_a_line_that_closes_itself() {
    let o = KnifeProjectOptions {
        closed: false,
        ends: KnifeEnds::Extend,
        ..DOWN
    };
    let t = [
        [-0.3, -0.3, 0.0],
        [0.3, -0.3, 0.0],
        [0.0, 0.3, 0.0],
        [-0.3, -0.3, 0.0],
    ];
    let mut want = grid(1);
    knife_project(&mut want, &t[..3], &DOWN).unwrap();
    let mut m = grid(1);
    knife_project(&mut m, &t, &o).unwrap();
    assert_eq!(counts(&m), counts(&want), "project");
    let s = KnifeOptions {
        ends: KnifeEnds::Extend,
        ..Default::default()
    };
    let mut m = grid(1);
    knife_surface(&mut m, &t, &s).unwrap();
    assert_eq!(counts(&m), counts(&want), "surface");
    // Twice the same point in the middle of a line.
    let l = [
        [-0.3, 0.1, 0.0],
        [0.1, 0.1, 0.0],
        [0.1, 0.1, 0.0],
        [0.3, -0.2, 0.0],
    ];
    for over in [false, true] {
        let mut m = grid(1);
        if over {
            knife_surface(&mut m, &l, &s).unwrap();
        } else {
            knife_project(&mut m, &l, &o).unwrap();
        }
        assert_eq!(m.num_faces(), 2, "over {over}");
    }
}

/// Far from the origin the vertices themselves are rounded more coarsely
/// than 5 millionths of the size: a line from corner to corner still goes
/// through the ones between.
#[test]
fn far_from_the_origin() {
    for at in [
        [5000.0f32, 3000.0, 0.0],
        [70000.0, -20000.0, 0.0],
        [300.0, -200.0, 90000.0],
    ] {
        let mut m = grid(10);
        for p in m.positions_mut() {
            for k in 0..3 {
                p[k] += at[k];
            }
        }
        let p = [m.position(VertId(0)), m.position(VertId(120))];
        let o = KnifeProjectOptions {
            closed: false,
            ..DOWN
        };
        let mut a = m.clone();
        let r = knife_project(&mut a, &p, &o).unwrap();
        a.validate().unwrap();
        assert_eq!((r.new_vertices.len(), a.num_faces()), (0, 110), "{at:?}");
        let r = knife_surface(&mut m, &p, &KnifeOptions::default()).unwrap();
        m.validate().unwrap();
        assert_eq!((r.new_vertices.len(), m.num_faces()), (0, 110), "{at:?}");
    }
}

/// The limit the docs name: a piece half behind something is cut whole or
/// not at all, by its middle.
#[test]
fn half_hidden_pieces_go_by_their_middle() {
    for (x, cut) in [(0.2f32, true), (-0.2, false)] {
        // A floor over [-1, 1], and a roof above it from `x` to 3.
        let pos = [
            [-1.0, -1.0, 0.0],
            [1.0, -1.0, 0.0],
            [1.0, 1.0, 0.0],
            [-1.0, 1.0, 0.0],
            [x, -2.0, 1.0],
            [3.0, -2.0, 1.0],
            [3.0, 2.0, 1.0],
            [x, 2.0, 1.0],
        ];
        let mut m = Mesh::from_polygons(&pos, &[vec![0, 1, 2, 3], vec![4, 5, 6, 7]]).unwrap();
        let o = KnifeProjectOptions {
            closed: false,
            ..DOWN
        };
        let p = [[-2.0, 0.1, 0.0], [4.0, 0.1, 0.0]];
        let r = knife_project(&mut m, &p, &o).unwrap();
        let floor = r.new_vertices.iter().filter(|&&v| m.position(v)[2] == 0.0);
        assert_eq!(floor.count(), if cut { 2 } else { 0 }, "roof from {x}");
    }
}

/// Refused cuts leave the mesh alone, and the prediction (what the command
/// budget reads) is never below what a cut leaves.
#[test]
fn limits_and_predictions() {
    // {1001/500}: half a million crossings, over the limit.
    let p = star(1001, 500, 0.8);
    let mut m = grid(1);
    let before = m.clone();
    assert_eq!(
        knife_project(&mut m, &p, &DOWN),
        Err(KnifeError::TooComplex)
    );
    let over = KnifeOptions {
        closed: true,
        ..Default::default()
    };
    assert_eq!(
        knife_surface(&mut m, &p, &over),
        Err(KnifeError::TooComplex)
    );
    assert_eq!(m, before);
    assert_eq!(predict_knife_faces(&m, Ok(&p), &DOWN), None);
    for (n, k) in [(5, 2), (31, 15), (60, 7)] {
        for g in [1, 3] {
            let p = star(n, k, 0.8);
            for over in [false, true] {
                let mut m = grid(g);
                let o = KnifeOptions {
                    closed: true,
                    ..Default::default()
                };
                let (most, r) = if over {
                    let most = predict_knife_surface_faces(&m, &p, &o);
                    (most, knife_surface(&mut m, &p, &o))
                } else {
                    let most = predict_knife_faces(&m, Ok(&p), &DOWN);
                    (most, knife_project(&mut m, &p, &DOWN))
                };
                assert_eq!(r.unwrap().skipped, 0);
                upright(&m, 4.0, "star");
                let (f, most) = (m.num_faces() as u64, most.unwrap());
                assert!(f <= most && most <= 4 * f, "{{{n}/{k}}}: {f}, {most}");
            }
        }
    }
}

/// A small cut in a face with very many corners that are near but behind a
/// slot, and many separate outlines in one wall, are cut fast.
#[test]
fn helpers_past_many_nodes() {
    // A wall with a slot 0.01 wide, its right side 25,000 points.
    let mut p: Vec<Point3> = vec![[-10.0, -1.0, 0.0], [10.0, -1.0, 0.0], [10.0, 10.0, 0.0]];
    p.extend((0..25_000).map(|i| [0.01, 10.0 - 10.0 * i as f32 / 24_999.0, 0.0]));
    p.extend([[0.0, 0.0, 0.0], [0.0, 10.0, 0.0], [-10.0, 10.0, 0.0]]);
    let face: Vec<u32> = (0..p.len() as u32).collect();
    let mut m = Mesh::from_polygons(&p, &[face]).unwrap();
    let area = 0.5 * m.face_newell(FaceId(0))[2];
    let ring: Vec<Point3> = circle(16, 0.2)
        .iter()
        .map(|q| [q[0] - 0.5, q[1] + 5.0, 0.0])
        .collect();
    let o = KnifeProjectOptions {
        closed: true,
        through: true,
        ..DOWN
    };
    let t = std::time::Instant::now();
    let r = knife_project(&mut m, &ring, &o).unwrap();
    println!("LIMIT slot: {:?}", t.elapsed());
    assert_eq!((m.num_faces(), r.inside.len(), r.skipped), (3, 1, 0));
    assert!(t.elapsed().as_secs() < 30, "{:?}", t.elapsed());
    m.validate().unwrap();
    let now: f32 = m.faces().map(|f| 0.5 * m.face_newell(f)[2]).sum();
    assert!((now - area).abs() < 1e-2, "{now} {area}");

    let mut m = grid(1);
    let t = std::time::Instant::now();
    let r = knife_project_mesh(&mut m, &windows(100), &DOWN).unwrap();
    println!("LIMIT windows: {:?}", t.elapsed());
    assert_eq!((r.inside.len(), r.skipped, r.trimmed), (10_000, 0, 0));
    assert!(t.elapsed().as_secs() < 30, "{:?}", t.elapsed());
    upright(&m, 4.0, "windows");

    let p = star(201, 100, 0.8);
    let mut m = grid(256);
    let r = knife_project(&mut m, &p, &DOWN).unwrap();
    // (In the middle crossings are closer together than the threshold.)
    assert!(r.skipped * 1000 < m.num_faces(), "{}", r.skipped);
    upright(&m, 4.0, "star over many faces");
}

/// Many points on one straight line within one face are no work.
#[test]
fn dense_straight_lines() {
    for k in 0..2 {
        let p: Vec<Point3> = (0..60_000)
            .map(|i| {
                let mut q = [0.1, 0.1, 0.0];
                q[k] = -1.5 + 3.0 * i as f32 / 59_999.0;
                q
            })
            .collect();
        let mut m = grid(1);
        let t = std::time::Instant::now();
        knife_project(
            &mut m,
            &p,
            &KnifeProjectOptions {
                closed: false,
                ..DOWN
            },
        )
        .unwrap();
        println!("LIMIT straight {k}: {:?}", t.elapsed());
        assert_eq!(m.num_faces(), 2);
        assert!(t.elapsed().as_secs() < 30, "{:?}", t.elapsed());
        upright(&m, 4.0, "straight");
    }
}

/// Whatever the limit, a cut works as without one or leaves the mesh as it
/// was, edges split before the refusal included.
#[test]
fn a_refusal_halfway_changes_nothing() {
    let line = |n: u32, k: u32| (star(n, k, 0.83), KnifeEnds::Trim);
    for (p, ends) in [line(5, 2), line(31, 15), (star(9, 4, 0.7), KnifeEnds::Join)] {
        let m = grid(12);
        let (view, thr) = view_of(&m, &DOWN).unwrap();
        let o = project::Outline::from_points(&view, &p, ends == KnifeEnds::Trim, thr);
        let pieces = project::pieces(&m, &view, &o, None, thr).unwrap();
        let mut whole = m.clone();
        arrange::apply(&mut whole, &pieces, thr, ends).unwrap();
        let (mut refused, mut cut) = (0, 0);
        for steps in (0..25).map(|k| 1u64 << k) {
            for crossings in [3, 1 << 18] {
                let mut x = m.clone();
                let work = Work { steps, crossings };
                match arrange::apply_with(&mut x, &pieces, thr, ends, work) {
                    Ok(_) => {
                        assert!(x == whole, "{steps} {crossings}");
                        cut += 1;
                    }
                    Err(e) => {
                        assert_eq!(e, KnifeError::TooComplex);
                        assert!(x == m, "{steps} {crossings}: changed");
                        refused += 1;
                    }
                }
            }
        }
        assert!(refused > 5 && cut > 0, "{refused} refused, {cut} cut");
    }
}

/// A line that runs under something: its ends there are loose for a cut of
/// the visible side, and so carried on.
#[test]
fn hidden_ends_carried_on_are_predicted() {
    let mut m = grid(1);
    let mut roof = Mesh::grid(1, 1, 0.5, 0.5);
    for p in roof.positions_mut() {
        p[2] = 1.0;
    }
    m = crate::ops::join_meshes(&[&m, &roof]).unwrap();
    // Spokes in and out again, joined under the roof only: carried on from
    // there, each crosses the others.
    let at = |i: u32, r: f32, turn: f32| {
        let (y, x) = (std::f32::consts::TAU * i as f32 / 24.0 + turn).sin_cos();
        [r * x, r * y, 0.0]
    };
    let p: Vec<Point3> = (0..24)
        .step_by(2)
        .flat_map(|i| {
            let (a, b) = (i, i + 1);
            [
                at(a, 2.0, 0.0),
                at(a, 0.1, 0.3),
                at(b, 0.1, 0.3),
                at(b, 2.0, 0.0),
            ]
        })
        .collect();
    let o = KnifeProjectOptions {
        ends: KnifeEnds::Extend,
        closed: false,
        ..DOWN
    };
    let most = predict_knife_faces(&m, Ok(&p), &o).unwrap();
    knife_project(&mut m, &p, &o).unwrap();
    m.validate().unwrap();
    assert!(m.num_faces() > 100, "{}", m.num_faces());
    assert!(m.num_faces() as u64 <= most, "{} > {most}", m.num_faces());
}

/// Work that comes to nothing is counted as well: hopeless cuts are refused
/// in seconds.
#[test]
fn refusals_do_not_take_long() {
    let quick = |what: &str, cut: &mut dyn FnMut()| {
        let t = std::time::Instant::now();
        cut();
        println!("LIMIT {what}: {:?}", t.elapsed());
        assert!(t.elapsed().as_secs() < 20, "{what}: {:?}", t.elapsed());
    };
    // 20,000 sheets on top of each other, a long line through all.
    let (mut pos, mut fs) = (Vec::new(), Vec::new());
    for k in 0..20_000u32 {
        for q in [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]] {
            pos.push([q[0], q[1], k as f32 * 1e-3]);
        }
        fs.push(vec![4 * k, 4 * k + 1, 4 * k + 2, 4 * k + 3]);
    }
    let mut m = Mesh::from_polygons(&pos, &fs).unwrap();
    let o = KnifeProjectOptions {
        through: true,
        ..DOWN
    };
    quick("sheets", &mut || {
        let r = knife_project(&mut m, &circle(65_536, 0.8), &o);
        assert_eq!(r, Err(KnifeError::TooComplex));
    });
    // A face with 20,000 corners and a line of 60,000 points over it.
    let rim = circle(20_000, 1.0);
    let mut m = Mesh::from_polygons(&rim, &[(0..20_000).collect::<Vec<u32>>()]).unwrap();
    quick("large face", &mut || {
        let _ = knife_surface(&mut m, &star(60_001, 3, 0.8), &KnifeOptions::default());
    });
}

/// How long lines near the limits take (run by hand).
#[test]
#[ignore = "a timing print"]
fn limits_timing() {
    let hatch: Vec<Point3> = (0..20_000)
        .map(|i| {
            let y = -0.9 + 1.8 * (i / 2) as f32 / 10_000.0;
            [if (i + i / 2) % 2 == 0 { -0.9 } else { 0.9 }, y, 0.0]
        })
        .collect();
    let zigzag: Vec<Point3> = (0..65_536)
        .map(|i| {
            [
                -0.9 + 1.8 * i as f32 / 65_536.0,
                if i % 2 == 0 { -0.9 } else { 0.9 },
                0.0,
            ]
        })
        .collect();
    let lines = [
        ("star 201", star(201, 100, 0.8)),
        ("star 401", star(401, 200, 0.8)),
        ("star 601", star(601, 300, 0.8)),
        ("star 65535", star(65_535, 32_767, 0.8)),
        ("circle 65536", circle(65_536, 0.8)),
        ("hatch", hatch),
        ("zigzag 65536", zigzag),
    ];
    for g in [1, 256] {
        for (what, p) in &lines {
            let mut m = grid(g);
            let t = std::time::Instant::now();
            let r = knife_project(&mut m, p, &DOWN).map(|r| (m.num_faces(), r.skipped));
            println!("LIMIT grid {g} {what}: {:?} {r:?}", t.elapsed());
        }
    }
    // A small cut in a large mesh, beside a copy of that mesh.
    let g = grid(256);
    for (what, p) in [
        ("circle 256", circle(256, 0.8)),
        ("star 9", star(9, 4, 0.8)),
    ] {
        let t = std::time::Instant::now();
        for _ in 0..20 {
            knife_project(&mut g.clone(), &p, &DOWN).unwrap();
        }
        println!("LIMIT copy and {what}: {:?}", t.elapsed() / 20);
    }
    let t = std::time::Instant::now();
    for _ in 0..20 {
        std::hint::black_box(g.clone());
    }
    println!("LIMIT copy alone: {:?}", t.elapsed() / 20);
    for k in [30u32, 100, 125] {
        let c = windows(k);
        let mut m = grid(1);
        let t = std::time::Instant::now();
        let r = knife_project_mesh(&mut m, &c, &DOWN).map(|r| (m.num_faces(), r.skipped));
        println!("LIMIT islands {}: {:?} {r:?}", k * k, t.elapsed());
    }
}

/// `k` x `k` separate squares.
fn windows(k: u32) -> Mesh {
    let mut pos = Vec::new();
    let mut fs = Vec::new();
    for i in 0..k * k {
        let (x, y) = ((i % k) as f32, (i / k) as f32);
        let a = pos.len() as u32;
        for (u, v) in [(0.2, 0.2), (0.8, 0.2), (0.8, 0.8), (0.2, 0.8)] {
            let s = 1.8 / k as f32;
            pos.push([(x + u) * s - 0.9, (y + v) * s - 0.9, 0.0]);
        }
        fs.push(vec![a, a + 1, a + 2, a + 3]);
    }
    Mesh::from_polygons(&pos, &fs).unwrap()
}

/// Rows of windows cut into one wall.
#[test]
fn many_outlines_in_one_face() {
    let mut m = grid(1);
    let r = knife_project_mesh(&mut m, &windows(20), &DOWN).unwrap();
    sound(&m, 4.0);
    assert_eq!((r.inside.len(), r.skipped, r.trimmed), (400, 0, 0));
}

/// UVs that are a linear function of the position, seen from `c`.
fn plan(p: Point3, c: Point3) -> [f64; 2] {
    let d: [f64; 3] = std::array::from_fn(|k| p[k] as f64 - c[k] as f64);
    [d[0] + 0.3 * d[2], d[1] - 0.2 * d[2]]
}

/// Puts [`plan`] on every corner. Returns whether all faces are flat.
fn lay_out(m: &mut Mesh, c: Point3) -> bool {
    let uv: Vec<[f32; 2]> = (0..m.halfedge_slots() as u32)
        .map(HalfEdgeId::new)
        .map(|h| match m.is_halfedge_alive(h) {
            true => plan(m.position(m.from_vertex(h)), c).map(|x| x as f32),
            false => [0.0; 2],
        })
        .collect();
    m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv))
        .unwrap();
    let size = m
        .bounding_box()
        .map_or(0.0, |b| crate::math::length(b.size()));
    let flat = |f: FaceId| {
        let n = crate::math::normalize(m.face_newell(f));
        let p: Vec<Point3> = m.face_vertices(f).map(|v| m.position(v)).collect();
        p.iter().all(|&q| {
            let d = crate::math::dot(n, crate::math::sub(q, p[0]));
            d.abs() <= 1e-6 * size
        })
    };
    m.faces().all(flat)
}

/// After a cut of flat faces: every corner's UVs are still those of its
/// position and, with `area`, the faces cover what they did (one that is
/// turned over or overlaps adds to the sum), both to a few f32 steps.
fn kept(before: &Mesh, after: &Mesh, c: Point3, area: bool, what: &str) {
    let b = before.bounding_box().unwrap();
    let far = (b.min.iter().chain(&b.max)).fold(0.0f64, |a, x| a.max(x.abs() as f64));
    let size = crate::math::length(b.size()) as f64;
    let tol = 8.0 * far * f32::EPSILON as f64 + 1e-5 * size;
    let uv = after
        .attr(AttrDomain::Corner, UV0)
        .unwrap()
        .as_vec2()
        .unwrap();
    let sums = |m: &Mesh| {
        m.faces().fold((0.0f64, 0.0f64), |(s, round), f| {
            let p: Vec<Point3> = m.face_vertices(f).map(|v| m.position(v)).collect();
            let r: f64 = (0..p.len())
                .map(|i| crate::math::length(crate::math::sub(p[i], p[(i + 1) % p.len()])) as f64)
                .sum();
            let a = 0.5 * crate::math::length(m.face_newell(f)) as f64;
            (s + a, round + r)
        })
    };
    for f in after.faces() {
        for h in after.face_halfedges(f) {
            let p = after.position(after.from_vertex(h));
            let (u, q) = (uv[h.index()], plan(p, c));
            assert!(
                (0..2).all(|k| (u[k] as f64 - q[k]).abs() <= tol),
                "{what}: {f:?} at {p:?} has UV {u:?}, not {q:?}"
            );
        }
    }
    let ((a, _), (z, round)) = (sums(before), sums(after));
    assert!(
        !area || (z - a).abs() <= tol * round,
        "{what}: area {a} -> {z}, more than {} off",
        tol * round
    );
}

/// Short lines on small shapes, near and far from the origin, coarse and
/// fine thresholds, all kinds of ends: a cut ends, leaves a valid mesh (a
/// refused one the same mesh) with the UVs and the area it had, and no more
/// faces than predicted. More rounds
/// with `KNIFE_ROUNDS`.
#[test]
fn random_small_cuts_end_and_stay_within_the_prediction() {
    let rounds = std::env::var("KNIFE_ROUNDS").map_or(3000, |x| x.parse().unwrap());
    // 5,571: a point a hair beside an edge. 20,944: a line in a folded face
    // that takes a helper edge more than it has points.
    for round in (0..rounds).chain([5_571, 20_944]) {
        let mut seed = 0x9e37_79b9u32.wrapping_mul(round + 1) | 1;
        let mut rnd = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 4) % n
        };
        let flat = rnd(2) == 0;
        let mut m = match rnd(3) {
            _ if flat => Mesh::grid(1 + rnd(5), 1 + rnd(5), 2.0, 2.0),
            0 => Mesh::cube(1.0),
            1 => Mesh::uv_sphere(1.0, 3 + rnd(9), 2 + rnd(6)),
            _ => Mesh::cylinder(0.5, 1.0, 3 + rnd(9), rnd(2) == 0),
        };
        if rnd(2) == 0 {
            let fs: Vec<FaceId> = m.faces().filter(|_| rnd(3) > 0).collect();
            crate::ops::dissolve_faces(&mut m, &fs);
        }
        let far = [0.0, 0.0, 100.0, 30_000.0][rnd(4) as usize];
        for p in m.positions_mut() {
            p[0] += far;
            p[1] -= 0.5 * far;
        }
        let from = m.bounding_box().unwrap().center();
        let planar = lay_out(&mut m, from);
        for _ in 0..1 + rnd(3) {
            let Some(b) = m.bounding_box() else { break };
            let (c, d) = (b.center(), b.size());
            let s = d[0].max(d[1]).max(d[2]);
            let at = |r: u32| (r as f32 / 16.0 - 0.5) * 1.2 * s;
            let p: Vec<Point3> = (0..2 + rnd(10))
                .map(|_| [c[0] + at(rnd(17)), c[1] + at(rnd(17)), c[2] + at(rnd(17))])
                .collect();
            let o = KnifeProjectOptions {
                direction: match flat {
                    true => [0.0, 0.0, -1.0],
                    false => [1.0, rnd(9) as f32 / 4.0 - 1.0, rnd(9) as f32 / 4.0 - 1.0],
                },
                through: rnd(2) == 0,
                closed: rnd(2) == 0,
                ends: [KnifeEnds::Trim, KnifeEnds::Extend, KnifeEnds::Join][rnd(3) as usize],
                threshold: (rnd(3) == 0).then(|| s * rnd(17) as f32 * 6e-4),
            };
            let over = KnifeOptions {
                closed: o.closed,
                ends: o.ends,
                threshold: o.threshold,
            };
            let before = m.clone();
            let (most, r) = if rnd(2) == 0 {
                let most = predict_knife_surface_faces(&m, &p, &over);
                (most, knife_surface(&mut m, &p, &over))
            } else {
                (
                    predict_knife_faces(&m, Ok(&p), &o),
                    knife_project(&mut m, &p, &o),
                )
            };
            let what = format!("round {round} {o:?}");
            match r {
                Err(_) => assert_eq!(m, before, "{what}"),
                Ok(_) => {
                    m.validate().unwrap_or_else(|e| panic!("{what}: {e:?}"));
                    if planar {
                        // (A wide threshold moves the line, and slivers with it.)
                        kept(&before, &m, from, o.threshold.is_none(), &what);
                    }
                    let f = m.num_faces() as u64;
                    assert!(most.is_some_and(|x| f <= x), "{what}: {f} faces, {most:?}");
                }
            }
        }
    }
}
