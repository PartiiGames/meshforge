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
        assert_eq!((res.trimmed, res.stubs), (0, 0));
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
    assert_eq!((r.trimmed, r.stubs), (2, 0));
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
    assert_eq!((r.trimmed, r.stubs), (0, 0));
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
    assert_eq!((r.stubs, r.trimmed, r.cut_edges.len()), (0, 0, 12));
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
    assert_eq!((r.stubs, r.trimmed), (0, 0));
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
    assert_eq!((r.new_vertices.len(), r.trimmed), (5, 0));
    let a = area_of(&m, &r.inside);
    assert!((a - 0.5).abs() < 1e-5, "{a} {r:?} {:?}", m.positions());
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
    assert_eq!((m.num_faces(), r.split_faces, r.stubs), (1, 0, 0));
    assert!(r.cut_edges.is_empty(), "{r:?}");
    assert!(r.trimmed > 0);
    for ends in [KnifeEnds::Trim, KnifeEnds::Join] {
        let mut m = grid(2);
        // Corners 2e-5 past the line x = 0 (the threshold is 1.4e-5).
        let p = [[-0.5, 0.08, 0.0], [2e-5, 0.1, 0.0], [-0.5, 0.12, 0.0]];
        let r = knife_project(&mut m, &p, &KnifeProjectOptions { ends, ..DOWN }).unwrap();
        sound(&m, 4.0);
        assert_eq!((r.trimmed, r.stubs), (0, 0), "{ends:?}");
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
            assert_eq!((r.trimmed, r.stubs), (0, 0), "{round} {over}");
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
            let r = knife_project(&mut m, &p, &o).unwrap();
            let loose = o.closed && r.trimmed + r.stubs > 0;
            assert!(!loose, "round {round}: {r:?}");
            if cut == 2 {
                knife_surface(&mut m, &p, &KnifeOptions::default())
                    .unwrap_or_else(|e| panic!("round {round}: {e} ({p:?})"));
            }
            m.validate().unwrap();
        }
        upright(&m, 4.0, &format!("round {round}"));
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
        let o = project::Outline::from_points(&view, &star(n, k, 0.8), true, 1e-5).unwrap();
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
    assert_eq!((m.num_faces(), r.stubs, r.trimmed), (2, 0, 0));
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
            r.unwrap_or_else(|e| panic!("{what}: {e}"));
            upright(&c, 4.0, &what);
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

/// Of a closed line what is half in sight or more is cut and selected, and no
/// less: whichever corner the faces start at, and wherever the rim of what is
/// before them runs.
#[test]
fn half_in_sight_is_enough() {
    // A roof over the left of a floor over [-1, 1], up to `x`.
    let cut = |x: f32, p: &[Point3], by: usize| {
        let pos = [
            [-1.0, -1.0, 0.0],
            [1.0, -1.0, 0.0],
            [1.0, 1.0, 0.0],
            [-1.0, 1.0, 0.0],
            [-3.0, -2.0, 1.0],
            [x, -2.0, 1.0],
            [x, 2.0, 1.0],
            [-3.0, 2.0, 1.0],
        ];
        let mut faces = vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]];
        faces.iter_mut().for_each(|f| f.rotate_left(by));
        let mut m = Mesh::from_polygons(&pos, &faces).unwrap();
        let r = knife_project(&mut m, p, &DOWN).unwrap();
        let low = |v: VertId| m.position(v)[2] == 0.0;
        let cut = r
            .cut_edges
            .iter()
            .any(|e| low(m.from_vertex(e.halfedge(0))));
        let inside = (r.inside.iter()).any(|&f| m.face_vertices(f).all(low));
        (cut, inside)
    };
    let square = |s: f32| [[-s, -s, 0.0], [s, -s, 0.0], [s, s, 0.0], [-s, s, 0.0]];
    for by in 0..4 {
        for (x, seen) in [
            (-0.9, true),
            (-0.1, true),
            (0.0, true),
            (0.1, false),
            (0.9, false),
        ] {
            // All round the floor, which is not cut; and a square in it, whose
            // line and inside are in sight by as much.
            assert_eq!(
                cut(x, &square(1.5), by),
                (false, seen),
                "roof to {x}, from {by}"
            );
            let got = cut(0.5 * x, &square(0.5), by);
            assert_eq!(got, (seen, seen), "square, roof to {x}, from {by}");
        }
    }
}

/// Refused cuts leave the mesh alone, and the prediction (what the command
/// budget reads) is what a cut leaves.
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
                let r = r.unwrap();
                assert_eq!((r.trimmed, r.stubs), (0, 0), "{{{n}/{k}}}");
                upright(&m, 4.0, "star");
                let (f, most) = (m.num_faces() as u64, most.unwrap());
                assert_eq!(f, most, "{{{n}/{k}}}, over {over}");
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
    assert_eq!((m.num_faces(), r.inside.len(), r.trimmed), (3, 1, 0));
    assert!(t.elapsed().as_secs() < 30, "{:?}", t.elapsed());
    m.validate().unwrap();
    let now: f32 = m.faces().map(|f| 0.5 * m.face_newell(f)[2]).sum();
    assert!((now - area).abs() < 1e-2, "{now} {area}");

    let mut m = grid(1);
    let t = std::time::Instant::now();
    let r = knife_project_mesh(&mut m, &windows(100), &DOWN).unwrap();
    println!("LIMIT windows: {:?}", t.elapsed());
    assert_eq!((r.inside.len(), r.stubs, r.trimmed), (10_000, 0, 0));
    assert!(t.elapsed().as_secs() < 30, "{:?}", t.elapsed());
    upright(&m, 4.0, "windows");

    let p = star(201, 100, 0.8);
    let mut m = grid(256);
    let r = knife_project(&mut m, &p, &DOWN).unwrap();
    assert_eq!((r.trimmed, r.stubs), (0, 0));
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
        let o = project::Outline::from_points(&view, &p, ends == KnifeEnds::Trim, thr).unwrap();
        let cuts = || project::cuts(&m, &view, &o, None, thr).unwrap();
        let mut whole = m.clone();
        cells::apply(
            &mut whole,
            cuts(),
            thr,
            ends,
            &cells::Stop::Border,
            &mut Work::new(),
        )
        .unwrap();
        let (mut refused, mut cut) = (0, 0);
        for steps in (0..25).map(|k| 1u64 << k) {
            for crossings in [3, 1 << 18] {
                let mut x = m.clone();
                let mut work = Work { steps, crossings };
                match cells::apply(&mut x, cuts(), thr, ends, &cells::Stop::Border, &mut work) {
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
    assert_eq!(m.num_faces() as u64, most);
    assert!(most > 100, "{most}");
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
            let r = knife_project(&mut m, p, &DOWN).map(|r| (m.num_faces(), r.trimmed));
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
        let r = knife_project_mesh(&mut m, &c, &DOWN).map(|r| (m.num_faces(), r.trimmed));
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
    assert_eq!((r.inside.len(), r.stubs, r.trimmed), (400, 0, 0));
}

/// Inputs the fuzz target stopped at (they are in `fuzz/regressions/knife`
/// too). 3210ce2d: a line whose plane lies nearly flat to a face, where
/// corners far from the line counted as on it, and a part ran over a notch.
/// 9095b4da: two corners nearer to each other than the snapping distance,
/// where a path was put in at the wrong one. 62fb0645, 8545c405 and c4fa2cfe:
/// a threshold of 0 at 30,000 from the origin, where the crossings of the
/// rounded line are not those that had been counted.
/// 0000f4f4: a piece of the line was left out of a flat face at an ordinary
/// size. e609c48d: a part turned over near the origin. 5fde3fab: the point
/// that spoke for a face lay in a spike narrower than the snapping distance.
/// 002424e9 and 0017174a: parts whose own triangles overlap. 0000d9a6: so do
/// those of the face before the cut. d6c60a76: a vertex in the middle of a
/// new edge took its UV from the edge's ends. 78e07a84: a long line was made
/// straight bit by bit until it lay over another.
const STOPPED: [(&str, &str); 14] = [
    (
        "3210ce2d",
        "3a2b75dfb6f6fdffffebef3cb6d9040a240000003a25492a00fff9152dffa2fa54ca4f5bdfb6f6fdffffebef\
         3cb6d9040a3a0025002400492a00fff9152dffa2fa54ca4f",
    ),
    (
        "4e22df49",
        "0aff36012cf5f5f5f5f5f5f5f5f5f5f5f5f5a2a25e58b60a0a0a0a06f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5\
         f5f5f5f5f5f5f5f5f5a2a2a2bf",
    ),
    (
        "9095b4da",
        "f6ff20ffeffffffffffffc85000080efff00000000000000ff2679efefefffffff00ffffffffff01ffff5357\
         efd4d4b2efefefefeffc37ffff2679efef7aefafefffff00000800e5d4010000000000000cd0",
    ),
    (
        "62fb0645",
        "0020ff10fffffffffff973ffbf2a7efffffffffffffffefffffe08ffe53d7b000018003af5ba1800a60abab6\
         8700240800001a000000000000000000000000000000000000000000000000000000000000ffffffff004e24\
         012c020000000004d3",
    ),
    (
        "8545c405",
        "2063dfff49006f4fb1ac056e91d050001caa0faa43dffffffffe279f2ef50c0042000000000000c3e9151955\
         555555f55581c3c3c39fc313e91929",
    ),
    (
        "c4fa2cfe",
        "f27027ff6f0000004bfffe575953003600fffdffffffffbdffffffffffffffcf0000f7280001000027ff70ff\
         ff35aaff4f2ffed82800fffffd00ff379723",
    ),
    (
        "5fde3fab",
        "5fde3fab74cd2cc3eda62d7bea81a9200cd9e6419c718fa7a62f379c45885742e7d041e798e80055\
         d049372e68ceafbf987a07b54ca9a03d8290afcc90b6762741bb4edb468d6772adb91bfa96d26521\
         7d03837764d6",
    ),
    (
        "002424e9",
        "002424e9e9e96363bfbfc5f1f1074c4c4c4c4c4c4c4cb2737333339595454590901111ebeb878787\
         9c9c9c9c9c9c9c9c9c9c9c62626243f6f6f6f6f69d942f2f2fa4a4f5f5f5f0f0f073f62222222222\
         befa0b303055555555558c256001010101011f1f1f565656565656c9c9874a4a4acacacacacacaca\
         d2d2d2fba6a6",
    ),
    (
        "0017174a",
        "0017174a4aa437373e8c8c16dc9976b4a3612a2a5cdfdfdf0c0c418d5b96a1effafafac843c6154c\
         4c4c4cf6f6a169f1c32f1111f19b83afaf03e5e3b392368cdd87a87a888c96df358989acacac060f\
         0f7e5373c5d665658d827c7cf84f2de1b6b663632c46460465cf06060606da85846bdfdfdf2e43f3\
         f30606d5d5d5c4c489890687",
    ),
    (
        "0000d9a6",
        "0000d9a6a4f27b7b7b7b7b7b72728963634d9b9b9b645ddbdb9a9a9a9a9a9a9af0cf303030303a1f\
         1f1f0ce29090900707949477c8c888003cfa8cbcbebef9f916d4f1f1f1f16a6a",
    ),
    (
        "d6c60a76",
        "d6c60a76cebdf0f1b35c2ed371e0e5c5ddff758643b999fd355d4fc262ddc0bb6aaead36b5c60852\
         09e3a4fcad17b6eedf4a9ec9b469b418854f1285ae8960895c33318c3745732fe7326617c6beb442\
         ff2a91d1299fe2c83f27979bb33a94a4bb1204f62556ceca56c2bd",
    ),
    (
        "78e07a84",
        "78e07a8465a6910185f29c0d14b2b25619798e6261438beb70af509e230650e1b2420895ea4da85e\
         2f392c45cf69d2e58428db637c6ed8ccc6aa6ce4c90ab07b21aa9fd289835929524309056930ef10\
         12188a36a6ec008c28972431e9373117fc8537f48f3a77f8524046d72828340bcfda3254c64501c5\
         6b2d43e149bdc3a9540ca0ede1fd37a6f4ef2212",
    ),
    (
        "0000f4f4",
        "0000f4f4f438381313afd5d5d5060606de29b2b2b2727217172adfdf2de9190e878787878773737b\
         1010c7d88181813a3a3afbfca8e9e9e9a7a744444444444444444a4a4a4a4a4ac7c70808b87d2865\
         65",
    ),
    (
        "e609c48d",
        "e609c48db3ff77f0df49fe8536f6da43e060495ddcb913ac5244628e818387fb8dc1482de022f73f\
         48a08d552ac8b39912f7d2a3b3a79045e0ae0de829a072b0d9d2a683092ba6ccdefc7b1d01a802f8\
         d2",
    ),
];

#[test]
fn inputs_the_fuzzer_stopped_at() {
    for (name, hex) in STOPPED {
        let run = || check::run(&unhex(hex));
        let seen = std::panic::catch_unwind(run).unwrap_or_else(|e| {
            println!("BAD old {hex}");
            panic!("{name}: {}", said(e))
        });
        // (c4fa2cfe is refused now: its cutter is narrower than the snapping
        // distance at 30,000 from the origin.)
        assert!(seen.cuts + seen.refused > 0, "{name}: {seen:?}");
        assert!(seen.lost.is_empty(), "{name}: {seen:?}");
        assert_eq!(seen.cuts == 0, name == "c4fa2cfe", "{name}: {seen:?}");
    }
}

fn unhex(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

/// What a caught panic said.
fn said(e: Box<dyn std::any::Any + Send>) -> String {
    match e.downcast_ref::<String>() {
        Some(x) => x.clone(),
        None => e.downcast_ref::<&str>().unwrap_or(&"?").to_string(),
    }
}

/// Cuts at which an earlier knife failed a check, each found at random.
#[test]
fn cuts_that_failed_before() {
    let all = include_str!("../../../../../testdata/knife/cuts.txt");
    let all: Vec<&str> = all.lines().filter(|l| !l.starts_with('#')).collect();
    assert!(all.len() >= 403);
    let mut bad = 0;
    for hex in &all {
        // ("Kind:" before it: read as cuts of that kind alone.)
        let run = || match hex.split_once(':') {
            Some((kind, hex)) => {
                let mut kinds = check::Kind::ALL.into_iter();
                let only = kinds.find(|x| format!("{x:?}") == kind);
                assert!(only.is_some(), "no kind {kind}");
                check::run_only(&unhex(hex), only, &mut |_, _, _| {})
            }
            None => check::run(&unhex(hex)),
        };
        let why = match std::panic::catch_unwind(run) {
            Ok(x) => x.lost.first().cloned(),
            Err(e) => Some(said(e)),
        };
        if let Some(why) = why {
            bad += 1;
            let end = why.char_indices().rev().nth(200).map_or(0, |x| x.0);
            println!("BAD old {hex}\n    {}", &why[end..]);
        }
    }
    assert!(bad == 0, "{bad} of {} fail", all.len());
}

/// So many cuts of each kind by itself, on other inputs than the tests
/// above: `KNIFE_CUTS` of each, `KNIFE_SEED`; only `KNIFE_KIND`, if given.
#[test]
fn every_kind_of_cut_by_itself() {
    let var = |k: &str, or: usize| std::env::var(k).map_or(or, |x| x.parse().unwrap());
    let (cuts, seed) = (var("KNIFE_CUTS", 500), var("KNIFE_SEED", 11));
    let one = std::env::var("KNIFE_KIND").ok();
    let mut kinds = check::Kind::ALL.to_vec();
    kinds.retain(|k| one.as_ref().is_none_or(|x| *x == format!("{k:?}")));
    assert!(!kinds.is_empty(), "no kind {one:?}");
    let bad: Vec<String> = std::thread::scope(|s| {
        let all = kinds.into_iter().map(|only| {
            s.spawn(move || {
                let (mut sum, mut bad) = (check::Seen::default(), Vec::new());
                let (mut round, mut passed) = (0, Vec::new());
                let mut stopped = Vec::new();
                // (A failure counts as a cut, so that this ends.)
                // (Coarse ones don't count, and of the shapes far off only 2 in 5
                // are cut: some 10 % of the cuts are coarse, not 21.)
                while sum.cuts - sum.coarse[0] + bad.len() < cuts {
                    round += 1;
                    let data = random_bytes(((seed as u64) << 40) + round);
                    if round % 5 > 1 && check::far_off(&data) {
                        continue;
                    }
                    let run = || check::run_only(&data, Some(only), &mut |_, _, _| {});
                    let why = match std::panic::catch_unwind(run) {
                        Ok(mut x) => {
                            for (_, what) in &mut x.turned_off {
                                let hex = data.iter().map(|x| format!("{x:02x}"));
                                *what = format!("{what}\n    {}", hex.collect::<String>());
                            }
                            for what in &mut x.other_parts {
                                let hex = data.iter().map(|x| format!("{x:02x}"));
                                *what = format!("{only:?}:{} {what}", hex.collect::<String>());
                            }
                            for what in &mut x.larger {
                                let hex = data.iter().map(|x| format!("{x:02x}"));
                                *what = format!("{only:?}:{} {what}", hex.collect::<String>());
                            }
                            for what in &mut x.toss {
                                let hex = data.iter().map(|x| format!("{x:02x}"));
                                *what = format!("{only:?}:{} {what}", hex.collect::<String>());
                            }
                            if x.let_pass != [0; 5] {
                                let hex = data.iter().map(|x| format!("{x:02x}"));
                                passed.push((x.let_pass, hex.collect::<String>()));
                            }
                            if x.stops != [0; 4] {
                                let hex = data.iter().map(|x| format!("{x:02x}"));
                                stopped.push((x.stops, hex.collect::<String>()));
                            }
                            sum.add(&x);
                            x.lost.first().cloned()
                        }
                        Err(e) => Some(said(e)),
                    };
                    if let Some(why) = why {
                        let hex: String = data.iter().map(|x| format!("{x:02x}")).collect();
                        bad.push((hex, why));
                    }
                }
                bad.sort_by_key(|x| x.0.len());
                let mut out = format!(
"KIND {only:?}: {} cuts, {} of them not coarse, {} failures\n",
sum.cuts,
sum.cuts - sum.coarse[0],
bad.len()
);
                sum.lost.clear();
                let mut turned = std::mem::take(&mut sum.turned_off);
                let parts = std::mem::take(&mut sum.other_parts);
                let toss = std::mem::take(&mut sum.toss);
                let larger = std::mem::take(&mut sum.larger);
                out += &format!("  {sum:?}\n");
                let all = sum.again_near.iter().sum::<usize>().max(1);
                out += &format!(
                    "SKIPPED {only:?}: {:.1} % of {all} ordinary cuts not held against the same one numbered otherwise: {:?} (asked, unsure, not rebuilt)\n",
                    100.0 * (all - sum.again_near[0].min(all)) as f64 / all as f64,
                    sum.again_near
                );
                // (A thousandth of the cuts is the most that needs no cause.)
                // (All together. That an open line or one in sight leaves out what
                // it takes there and back, and says so, is what it is to do.)
                let told = matches!(only, check::Kind::Open | check::Kind::Sight);
                let told = if told { sum.let_pass[1] } else { 0 };
                let excused = sum.let_pass.iter().sum::<usize>() - told;
                let much = excused * 1000 > sum.cuts - sum.coarse[0];
                out += &format!(
                    "LET PASS {only:?}: cuts with an end only one of the two has where two stretches of the drawing meet {}, a stretch there and back {}, one partly hidden {}, the same as the cut from one of two places as near {}, an end at an edge of the mesh shorter than the snapping distance {}; {excused} count, of {}{}\n",
                    sum.let_pass[0],
                    sum.let_pass[1],
                    sum.let_pass[2],
                    sum.let_pass[3],
                    sum.let_pass[4],
                    sum.cuts,
                    ["", ": TOO MANY"][usize::from(much)]
                );
                out += &format!(
                    "TOSS {only:?}: {} of {} cuts with two places as near that differ{}\n",
                    toss.len(),
                    sum.cuts,
                    ["", ": NEEDS A RULE"][usize::from(toss.len() * 5000 > sum.cuts)]
                );
                for what in &toss {
                    out += &format!("TOSSED {what}\n");
                }
                out += &format!(
                    "COARSE {only:?}: {} of {} cuts are far from the origin for their size and the reply says so; numbered otherwise {} of them differ, {:.2} %\n",
                    sum.coarse[0],
                    sum.cuts,
                    sum.coarse[1],
                    100.0 * sum.coarse[1] as f64 / sum.coarse[0].max(1) as f64
                );
                let tried = (sum.cuts + sum.refused).max(1);
                let share = |n: usize| 100.0 * n as f64 / tried as f64;
                let names = [
                    "too few points",
                    "off the surface",
                    "no outline",
                    "too small",
                    "nothing inside",
                    "other",
                ];
                out += &format!("REFUSED {only:?}: {} of {tried}", sum.refused);
                for (name, &n) in names.iter().zip(&sum.refusals) {
                    out += &format!(", {name} {n} ({:.2} %)", share(n));
                }
                let [under, twice, bent, more] = sum.measured;
                out += &format!(
                    "; measured from the line drawn: under the limit {under}, up to twice it {twice}, not flat and guessed so {bent}, not flat and guessed to be more {more}\n"
                );
                for what in larger.iter().take(10) {
                    out += &format!("LARGER {what}\n");
                }
                // (Ten of them, spread over the run.)
                let share = 100.0 * stopped.len() as f64 / sum.cuts.max(1) as f64;
                out += &format!(
                    "STOPS {only:?}: loose ends let pass where the line goes on there and back and the cut says so {}, turns back {}, of pieces no longer than the margin {}, as near as that to the rim of what is in sight {}, in {} of {} cuts, {share:.2} %\n",
                    sum.stops[0],
                    sum.stops[1],
                    sum.stops[2],
                    sum.stops[3],
                    stopped.len(),
                    sum.cuts
                );
                for k in 0..stopped.len().min(10) {
                    let (n, hex) = &stopped[k * stopped.len() / stopped.len().min(10)];
                    out += &format!("STOPPED {only:?}:{hex} {n:?}\n");
                }
                out += &format!(
                    "SLIVERS {only:?}: cuts with other parts than numbered otherwise: only ones narrower than the margin {}, wider ones too {}, of {}; {} parts in all; only by edges not of the line {}; faces free to start at another corner {}, not flat {}; cut faces with a reversed triangle {}\n",
                    sum.slivers[0],
                    sum.slivers[1],
                    sum.cuts,
                    sum.slivers[2],
                    sum.slivers[3],
                    sum.turns[0],
                    sum.turns[1],
                    sum.reversed
                );
                for what in parts.iter().take(4) {
                    out += &format!("PARTS {what}\n");
                }
                if only == check::Kind::Sight {
                    let [asked, between, dim, both] = sum.shared;
                    out += &format!(
                        "HALVES {only:?}: of {asked} parts inside {between} are between two and three fifths in sight, {:.2} % ({dim} of them known by less than four fifths), {both} not named as they go on outside; numbered otherwise {} of {} cuts differ by such; faces asked for the line cut {}, left out {}, and not as it meets itself {}\n",
                        100.0 * between as f64 / asked.max(1) as f64,
                        sum.halves,
                        sum.cuts,
                        sum.pieces[0],
                        sum.pieces[1],
                        sum.pieces[2]
                    );
                }
                for (n, hex) in passed.iter().take(10) {
                    out += &format!("PASSED {only:?}:{hex} {n:?}\n");
                }
                if only == check::Kind::Surface {
                    out += &format!(
                        "SHORT {only:?}: {} of {} ends not reached, as they are drawn to and straight back from\n",
                        sum.short_of,
                        2 * sum.joined
                    );
                    out += &format!(
                        "EITHER {only:?}: {} cuts with a step that could go either way round\n",
                        sum.either
                    );
                    // (For information: nothing fails by it.)
                    out += &format!(
                        "REVERSED {only:?}: {:?} (the same, off, off and aimed anew, refused, stopped by an assertion)\n",
                        sum.turned
                    );
                    turned.sort_by(|a, b| b.0.total_cmp(&a.0));
                    for (off, what) in turned.iter().take(5) {
                        let (what, hex) = what.rsplit_once("\n    ").unwrap();
                        out += &format!("REVERSED {off:.1} snapping distances: {what} Surface:{hex}\n");
                    }
                }
                for (hex, why) in bad.iter().take(200) {
                    let end = why.char_indices().rev().nth(200).map_or(0, |x| x.0);
                    out += &format!("BAD {only:?}:{hex}\n    {}\n", &why[end..]);
                }
                print!("{out}");
                (!bad.is_empty()).then(|| format!("{only:?}: {} failures", bad.len()))
            })
        });
        let all: Vec<_> = all.collect();
        all.into_iter().filter_map(|x| x.join().unwrap()).collect()
    });
    assert!(bad.is_empty(), "{bad:?}");
}

/// The one swap of a part's side on a closed shape that the check once
/// missed: each part of each of its cuts in turn.
#[test]
fn a_swapped_side_on_a_closed_shape_is_found() {
    let data = unhex(
        "00a6fb7ddadad47c4c4c4c989bb1b1e7e7e7e7e7e786f0444444aaaae4e4e4412bedededd7d71d6a6af6044444\
         04bdbdbdb15c5c5cbaf77e7e7ececece4040405c4b4b4533a5a5a5b4f5f5f9c5",
    );
    let (mut found, mut missed) = (0, 0);
    for cut in 0..3 {
        for k in 0..400 {
            let (mut at, mut what) = (0, None);
            let seen = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                check::run_with(&data, &mut |x, m, r| {
                    at += 1;
                    if at != cut + 1 || !x.closed {
                        return;
                    }
                    let had = r.inside.clone();
                    let Some((narrow, _)) = spoil("swap", k, x, m, r) else {
                        return;
                    };
                    let f = *(had.iter().find(|f| !r.inside.contains(f)))
                        .or(r.inside.iter().find(|f| !had.contains(f)))
                        .unwrap();
                    let on = |h| r.cut_edges.contains(&crate::handles::EdgeId(h));
                    let sides = m.face_halfedges(f).count();
                    let cut = m.face_halfedges(f).filter(|h| on(h.0 >> 1)).count();
                    what = Some(format!(
                        "cut {at} kind {} closed mesh {} near {} narrow {narrow} {f:?}: {cut} of {sides} edges on the line; inside {} of {}, {} on the line, doubled {} stubs {} narrow {} unsure {}",
                        x.kind,
                        check::closed(x.mesh),
                        x.near,
                        had.len(),
                        m.num_faces(),
                        r.cut_edges.len(),
                        r.doubled,
                        r.stubs,
                        r.narrow,
                        r.unsure
                    ));
                })
            }));
            let Some(what) = what else { continue };
            match seen {
                Err(_) => found += 1,
                Ok(x) => {
                    missed += 1;
                    println!(
                        "MISSED {k} {what}: parted {:?} asked {:?}",
                        x.parted, x.asked[0]
                    );
                }
            }
        }
    }
    println!("{found} found, {missed} missed");
    assert!(found > 0 && missed == 0, "{missed} missed");
}

/// A cutter whose outline has edges shorter than the snapping distance: they
/// are joined up, not dropped.
#[test]
fn a_cutter_finer_than_the_snapping_distance() {
    let mut m = grid(1);
    let c = Mesh::cylinder(0.5, 2.0, 4000, true);
    let mut o = DOWN;
    o.threshold = Some(0.002);
    let mut c = c;
    for p in c.positions_mut() {
        *p = [p[0], -p[2], p[1]];
    }
    let r = knife_project_mesh(&mut m, &c, &o).unwrap();
    sound(&m, 4.0);
    assert_eq!((r.stubs, r.trimmed), (0, 0));
    let a = area_of(&m, &r.inside);
    assert!((a - 0.785).abs() < 0.01, "{a}");
}

/// Bytes for [`check::run`]. Runs of equal ones make equal points and special
/// directions.
fn random_bytes(seed: u64) -> Vec<u8> {
    let mut s = 0x9e37_79b9_7f4a_7c15u64.wrapping_mul(seed);
    let mut rnd = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s >> 8
    };
    let (n, runs) = (40 + rnd() as usize % 120, rnd() % 3);
    let mut last = 0u8;
    (0..n)
        .map(|_| {
            if rnd() % 4 >= runs {
                last = rnd() as u8;
            }
            last
        })
        .collect()
}

/// Makes the fault `kind` in the mesh `m` a cut left, at a place by `k`:
/// whether there was one for it, and whether in a part so narrow (or without
/// area) that all of it is near the line, or itself no larger than the margin;
/// and how large it is, in snapping distances, if that has a meaning.
fn spoil(
    kind: &str,
    k: usize,
    was: &check::Before,
    m: &mut Mesh,
    r: &mut KnifeResult,
) -> Option<(bool, f64)> {
    let before = was.mesh;
    let of = m.attr(AttrDomain::Face, "part_of").unwrap();
    let of = of.as_i32().unwrap().to_vec();
    let mut n = vec![0; before.face_slots()];
    m.faces().for_each(|f| n[of[f.index()] as usize] += 1);
    let parts: Vec<FaceId> = m
        .faces()
        .filter(|f| n[of[f.index()] as usize] > 1)
        .collect();
    // (Of an open line nothing is inside, so no side can be the wrong one:
    // instead an edge beside the line is named that is none of it.)
    if kind == "extra" {
        let mut on = vec![false; m.vertex_slots()];
        for e in &r.cut_edges {
            for k in [0, 1] {
                on[m.from_vertex(e.halfedge(k)).index()] = true;
            }
        }
        let ends = |e: EdgeId| [0, 1].map(|k| on[m.from_vertex(e.halfedge(k)).index()]);
        let some: Vec<EdgeId> = (m.edges())
            .filter(|&e| ends(e).contains(&true) && r.cut_edges.binary_search(&e).is_err())
            .collect();
        let e = *some.get(k % some.len().max(1))?;
        let by = check::away_from(&check::places(m, &[e]), &check::places(m, &r.cut_edges));
        r.cut_edges.push(e);
        r.cut_edges.sort_unstable();
        return Some((by <= 7.72 * was.thr, by / was.thr));
    }
    if parts.is_empty() {
        return None;
    }
    let f = parts[k % parts.len()];
    let around: f32 = (m.face_halfedges(f))
        .map(|h| {
            let [a, b] = [h, m.next(h)].map(|h| m.position(m.from_vertex(h)));
            crate::math::length(crate::math::sub(a, b))
        })
        .sum();
    let narrow = 4.0 * m.face_area(f) as f64 <= 24.0 * was.thr * around as f64;
    match kind {
        "swap" => {
            // (Of a line that is not closed nothing is inside.)
            if r.inside.is_empty() {
                return None;
            }
            match r.inside.binary_search(&f) {
                Ok(i) => drop(r.inside.remove(i)),
                Err(i) => r.inside.insert(i, f),
            }
            Some((narrow, 0.0))
        }
        "name" => {
            if r.cut_edges.is_empty() {
                return None;
            }
            r.cut_edges.remove(k % r.cut_edges.len());
            Some((false, 0.0))
        }
        "join" => {
            let on = |e: &&EdgeId| {
                let [a, b] = [0, 1].map(|k| m.face(e.halfedge(k)));
                a.zip(b)
                    .is_some_and(|(a, b)| a != b && of[a.index()] == of[b.index()])
            };
            let some: Vec<EdgeId> = r.cut_edges.iter().filter(on).copied().collect();
            if some.is_empty() {
                return None;
            }
            let had = m.num_faces();
            crate::ops::dissolve_edges(m, &[some[k % some.len()]]);
            (m.num_faces() < had).then_some((false, 0.0))
        }
        "turn" => {
            crate::ops::flip_faces(m, Some(&[f]));
            Some((narrow, 0.0))
        }
        "uv" => {
            let hs: Vec<usize> = m.face_halfedges(f).map(|h| h.index()).collect();
            let old = FaceId(of[f.index()] as u32);
            let uv = before.attr(AttrDomain::Corner, UV0).unwrap();
            let uv = uv.as_vec2().unwrap();
            // A hundredth of the first triangle the corner lies in.
            let h = hs[k % hs.len()];
            let p = m.position(m.from_vertex(crate::handles::HalfEdgeId(h as u32)));
            let mut tris = Vec::new();
            before.triangulate_face_into(old, &mut tris, &mut Vec::new());
            let (spread, rise, wide_top) = (tris.iter())
                .map(|t| {
                    let c = t.map(|h| before.position(before.from_vertex(h)));
                    let area = |a, b, c| {
                        use crate::math::{cross, length, sub};
                        length(cross(sub(b, a), sub(c, a)))
                    };
                    let x = t.map(|h| uv[h.index()][0]);
                    let wide = x[0].max(x[1]).max(x[2]) - x[0].min(x[1]).min(x[2]);
                    let [a, b, c] = c;
                    let out = area(a, b, p) + area(b, c, p) + area(c, a, p) - area(a, b, c);
                    // How fast it changes over the triangle.
                    let [a, b, c] = [a, b, c].map(|p| p.map(|x| x as f64));
                    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
                    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                    let (e, f) = (sub(b, a), sub(c, a));
                    let (ee, ef, ff) = (dot(e, e), dot(e, f), dot(f, f));
                    let (d, g) = ((x[1] - x[0]) as f64, (x[2] - x[0]) as f64);
                    let det = (ee * ff - ef * ef).max(1e-300);
                    let rise = ((d * d * ff - 2.0 * d * g * ef + g * g * ee) / det).max(0.0);
                    let top = x[0].abs().max(x[1].abs()).max(x[2].abs());
                    (out, (wide, rise.sqrt(), top))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap()
                .1;
            let Some(AttrData::Vec2(uv)) = m.attr_mut(AttrDomain::Corner, UV0) else {
                panic!("UVs are there");
            };
            let had = uv[h][0];
            uv[h][0] += 0.01 * spread;
            // How far on the surface the place with that UV is.
            let by = 0.01 * spread as f64 / rise.max(1e-300);
            let top = wide_top as f64;
            let small = 0.01 * spread as f64 <= 7.72 * was.thr * rise + 1e-5 * top;
            (uv[h][0] != had).then_some((small, by / was.thr))
        }
        "shift" => {
            let old: Vec<[Point3; 2]> = (before.edges())
                .map(|e| [0, 1].map(|k| before.position(before.from_vertex(e.halfedge(k)))))
                .collect();
            let by = 10.0 * was.thr as f32;
            let ends = r
                .cut_edges
                .iter()
                .flat_map(|e| [0, 1].map(|k| e.halfedge(k)));
            let mut some: Vec<(VertId, Point3)> = Vec::new();
            for v in ends.map(|h| m.from_vertex(h)) {
                if v.index() < before.vertex_slots() {
                    continue;
                }
                let p = m.position(v);
                for &[a, b] in &old {
                    let (ab, ap) = (crate::math::sub(b, a), crate::math::sub(p, a));
                    let long = crate::math::length(ab);
                    let t = crate::math::dot(ap, ab) / (long * long);
                    let on: Point3 = std::array::from_fn(|k| a[k] + t * ab[k]);
                    let off = crate::math::length(crate::math::sub(on, p));
                    if off <= 0.1 * by && t > 0.0 && (1.0 - t) * long > 2.0 * by {
                        some.push((v, std::array::from_fn(|k| p[k] + ab[k] * by / long)));
                    }
                }
            }
            if some.is_empty() {
                return None;
            }
            let (v, p) = some[k % some.len()];
            // (Along the line, or nearly, it is not off it.)
            let line = check::places(m, &r.cut_edges);
            let off = line.iter().fold(f64::INFINITY, |x: f64, &e| {
                x.min(check::from_edge(p.map(|x| x as f64), e))
            });
            m.positions_mut()[v.index()] = p;
            Some((off <= 7.72 * was.thr, off / was.thr))
        }
        _ => unreachable!("{kind}"),
    }
}

/// The check finds what is wrong: one fault of a kind made after (or, for a
/// piece of the line left out, in) a cut of each input. More inputs with
/// `KNIFE_SPOIL`. Each kind of cut by itself: of those that must be right
/// (right through, and over the surface) hardly any fault may be missed.
#[test]
fn the_check_finds_faults() {
    let bad: Vec<String> = std::thread::scope(|s| {
        let all = check::Kind::ALL.map(|only| s.spawn(move || find_faults(only)));
        all.into_iter().flat_map(|x| x.join().unwrap()).collect()
    });
    assert!(bad.is_empty(), "{bad:?}");
}

/// What foretelling a cut costs against making it, and how much of that is
/// asking which faces are inside: a line round the middle of a large ball.
/// (Printed: a time is no test.)
#[test]
fn what_foretelling_costs() {
    let line = [
        [-0.4, -0.3, 0.0],
        [0.5, -0.35, 0.0],
        [0.45, 0.4, 0.0],
        [-0.3, 0.5, 0.0],
    ];
    let o = KnifeProjectOptions {
        through: true,
        closed: true,
        ..Default::default()
    };
    for [seg, rings] in [[64, 32], [700, 360]] {
        let m = Mesh::uv_sphere(1.0, seg, rings);
        let least = |f: &mut dyn FnMut() -> u64| {
            let all = (0..5).map(|_| {
                let t = std::time::Instant::now();
                assert!(f() > 0);
                t.elapsed().as_secs_f64() * 1e3
            });
            all.fold(f64::INFINITY, f64::min)
        };
        let told = least(&mut || predict_knife_faces(&m, Ok(&line), &o).unwrap());
        let (view, thr) = view_of(&m, &o).unwrap();
        let outline = project::Outline::from_points(&view, &line, true, thr).unwrap();
        let sides =
            least(&mut || project::inside_faces(&m, &view, &outline, false, thr).len() as u64);
        let mut copies = vec![m.clone(); 5];
        let cut = least(&mut || {
            let mut m = copies.pop().unwrap();
            knife_project(&mut m, &line, &o).unwrap().split_faces as u64
        });
        println!(
            "FORETOLD {} faces: {told:.3} ms, of that {sides:.3} ms which are inside; the cut {cut:.3} ms",
            m.num_faces()
        );
    }
}

/// How a cut hangs together: faces, pieces of the line, their loose ends and
/// how many ways round they have.
fn shape(m: &Mesh, r: &KnifeResult) -> [usize; 4] {
    let mut up: Vec<usize> = (0..m.vertex_slots()).collect();
    let mut ways = vec![0; m.vertex_slots()];
    let (mut pieces, mut round) = (0, 0);
    for e in &r.cut_edges {
        let mut two = [0, 1].map(|k| m.from_vertex(e.halfedge(k)).index());
        for v in &mut two {
            pieces += usize::from(ways[*v] == 0);
            ways[*v] += 1;
            while up[*v] != *v {
                *v = up[*v];
            }
        }
        match two[0] == two[1] {
            true => round += 1,
            false => pieces -= 1,
        }
        up[two[0]] = two[1];
    }
    let loose = ways.iter().filter(|&&n| n == 1).count();
    [m.num_faces(), pieces, loose, round]
}

/// How many parts of the faces are gone, if every one of them is no wider than
/// `margin` in some direction, all of it, and all others are where they were
/// but for so much. (Not counted is one so close to a part still there that it
/// passes for that.)
fn thin_parts_gone(was: &Mesh, now: &Mesh, margin: f64) -> Option<usize> {
    use crate::math::{cross, dot, length, sub};
    let parts = |m: &Mesh| -> Vec<(i32, Vec<Point3>)> {
        let of = m.attr(AttrDomain::Face, "part_of").unwrap();
        let of = of.as_i32().unwrap();
        let at = |f: FaceId| m.face_vertices(f).map(|v| m.position(v)).collect();
        m.faces().map(|f| (of[f.index()], at(f))).collect()
    };
    let near = |a: &[Point3], b: &[Point3]| {
        let b: Vec<[[f64; 3]; 2]> = (0..b.len())
            .map(|i| [b[i], b[(i + 1) % b.len()]].map(|p| p.map(|x| x as f64)))
            .collect();
        a.iter().all(|p| {
            let p = p.map(|x| x as f64);
            b.iter().any(|&e| check::from_edge(p, e) <= margin)
        })
    };
    let now = parts(now);
    let gone: Vec<(i32, Vec<Point3>)> = (parts(was).into_iter())
        .filter(|(f, p)| {
            let same = |x: &&(i32, Vec<Point3>)| x.0 == *f && near(p, &x.1) && near(&x.1, p);
            !now.iter().any(|x| same(&x))
        })
        .collect();
    let thin = |p: &[Point3]| {
        let n = (1..p.len() - 1).fold([0.0; 3], |n, i| {
            let c = cross(sub(p[i], p[0]), sub(p[i + 1], p[0]));
            [n[0] + c[0], n[1] + c[1], n[2] + c[2]]
        });
        // (Of all directions the narrowest is along two of its corners.)
        p.iter().any(|&a| {
            p.iter().any(|&b| {
                let over = cross(n, sub(b, a));
                let long = length(over);
                if long <= 0.0 {
                    return false;
                }
                let at = p.iter().map(|&q| (dot(sub(q, a), over) / long) as f64);
                let (lo, hi) = at.fold((0.0f64, 0.0f64), |m, x| (m.0.min(x), m.1.max(x)));
                hi - lo <= margin
            })
        })
    };
    gone.iter().all(|x| thin(&x.1)).then_some(gone.len())
}

/// All of the cuts of the input in `KNIFE_SHOW`, "Kind:bytes": the mesh before
/// and after each, and what was cut.
#[test]
fn show_a_cut() {
    let Ok(show) = std::env::var("KNIFE_SHOW") else {
        return;
    };
    let (kind, hex) = show.split_once(':').unwrap();
    let only = check::Kind::ALL
        .into_iter()
        .find(|x| format!("{x:?}") == kind);
    check::SHOW.set(true);
    let run = || {
        check::run_only(&unhex(hex), only, &mut |x, m, r| {
            println!("SHOW thr {} kind {} closed {}", x.thr, x.kind, x.closed);
            println!(
                "SHOW trimmed {} doubled {} stubs {} narrow {}",
                r.trimmed, r.doubled, r.stubs, r.narrow
            );
            for (name, m) in [("before", x.mesh), ("after", &*m)] {
                for f in m.faces() {
                    let c: Vec<Point3> = m.face_vertices(f).map(|v| m.position(v)).collect();
                    println!("SHOW {name} {f:?} {c:?}");
                }
            }
            for (e, p) in r.cut_edges.iter().zip(check::places(m, &r.cut_edges)) {
                println!("SHOW cut {e:?} {p:?}");
            }
        })
    };
    match std::panic::catch_unwind(run) {
        Ok(x) => println!("SHOW lost {:?}", x.lost),
        Err(e) => println!("SHOW stops: {}", said(e)),
    }
}

fn find_faults(only: check::Kind) -> Vec<String> {
    use std::collections::BTreeMap;
    use std::fmt::Write;
    let rounds = std::env::var("KNIFE_SPOIL").map_or(300, |x| x.parse().unwrap());
    let input = |round: u64| random_bytes(0x5_0000_0001 + round);
    // (What is found without a fault proves nothing.)
    let clean = |round: u64| {
        std::panic::catch_unwind(|| check::run_only(&input(round), Some(only), &mut |_, _, _| {}))
            .is_ok_and(|x| x.lost.is_empty())
    };
    let good: Vec<u64> = (0..rounds).filter(|&k| clean(k)).collect();
    let mut out = format!("SPOIL {only:?}: {} of {rounds} inputs\n", good.len());
    let (mut bad, mut holds) = (Vec::new(), true);
    let first = ["swap", "extra"][usize::from(matches!(only, check::Kind::Open))];
    for kind in [
        first, "piece", "edge", "join", "turn", "uv", "shift", "name",
    ] {
        // What finds them; faults found and not, for each kind of cut.
        let mut by = BTreeMap::<String, usize>::new();
        let mut count = BTreeMap::<String, [usize; 2]>::new();
        // (Of ordinary cuts, in parts with room.)
        let (mut made, mut missed, mut never) = (0, 0, 0);
        // The same without the classes below the margin.
        let mut all = [0; 2];
        // Faults not found where something is let pass that is not without them.
        let mut through = [0; 10];
        for &round in &good {
            let data = input(round);
            let k = round as usize * 7919 + 13;
            let name = |x: &check::Before, narrow: bool| {
                let over = ["line", "line", "cutter"][x.kind];
                let line = ["open", "closed"][usize::from(x.closed)];
                let size = ["far off or of odd size: ", ""][usize::from(x.near)];
                let shape = ["open", "closed"][usize::from(check::closed(x.mesh))];
                format!(
                    "{size}{}{over}, {line}, {shape} mesh",
                    ["", "narrow: "][usize::from(narrow)]
                )
            };
            let (mut at, mut gap, mut near) = (None, None, false);
            let mut hangs = String::new();
            // The class of a fault no larger than the margin, if it is one.
            let mut below = None;
            let mut part = None;
            let mut unasked = 0;
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Some(first) = ["piece", "edge"].iter().position(|x| *x == kind) {
                    let mut clean = Vec::new();
                    check::run_only(&data, Some(only), &mut |x, m, r| {
                        clean.push((m.clone(), name(x, false), r.clone(), x.thr))
                    });
                    // (Where every cut is refused there is none to spoil.)
                    if clean.is_empty() {
                        return check::Seen::default();
                    }
                    cells::SPOIL.set(Some((first == 0, k)));
                    // (A cut that panics is the one not reached.)
                    at = clean.first().map(|x| x.1.clone());
                    let (mut cut, mut same) = (0, true);
                    let spoilt = check::run_only(&data, Some(only), &mut |_, m, r| {
                        // (One along an edge of the mesh changes only what
                        // is said of it. That the knife is unsure is harm, as
                        // the check stops at it.)
                        let harm =
                            |x: &KnifeResult| (x.cut_edges.clone(), x.inside.clone(), x.unsure);
                        same &= clean
                            .get(cut)
                            .is_some_and(|x| x.0 == *m && harm(&x.2) == harm(r));
                        if !same && gap.is_none() {
                            // How far the line is from where it was.
                            let Some(x) = clean.get(cut) else { return };
                            let two = [(&x.0, &x.2), (&*m, &*r)];
                            let [a_line, b_line] = two.map(|(m, r)| check::places(m, &r.cut_edges));
                            let by = check::away_from(&a_line, &b_line)
                                .max(check::away_from(&b_line, &a_line));
                            gap = Some(by / x.3);
                            let two = [shape(&x.0, &x.2), shape(m, r)];
                            let [a, b] = two;
                            let small = by <= 7.72 * x.3;
                            near = small && a == b;
                            // Parts gone that are no wider than the margin,
                            // and the line whole without them.
                            let gone = thin_parts_gone(&x.0, m, 7.72 * x.3);
                            let whole = a[1..3] == b[1..3];
                            below = Some(match gone {
                                _ if !small => "",
                                Some(n) if whole && n > 0 && a[0] == b[0] + n => {
                                    "part thinner than the snapping margin"
                                }
                                Some(_) if whole && a[0] > b[0] => {
                                    "part thinner than the snapping margin, as widened"
                                }
                                _ => "below the margin, but other parts or ends",
                            })
                            .filter(|x| !x.is_empty());
                            hangs =
                                format!("{two:?} thin parts gone {gone:?} unsure {} doubled {} trimmed {} stubs {} ", r.unsure, r.doubled, r.trimmed, r.stubs);
                            // What of the line is gone, and where it stops.
                            let gone = a_line
                                .iter()
                                .filter(|&&e| check::away_from(&[e], &b_line) > 0.1 * x.3);
                            let gone: Vec<_> = gone.take(4).collect();
                            write!(hangs, "gone {gone:.4?} ").unwrap();
                            at = Some(x.1.clone());
                        }
                        cut += 1;
                        if same {
                            at = clean.get(cut).map(|x| x.1.clone());
                        }
                    });
                    if same {
                        at = None;
                    }
                    cells::SPOIL.set(None);
                    return spoilt;
                }
                let mut cut = 0;
                check::run_only(&data, Some(only), &mut |x, m, r| {
                    cut += 1;
                    if at.is_none() {
                        let had = r.inside.clone();
                        near = false;
                        at = spoil(kind, k, x, m, r).map(|(narrow, size)| match kind {
                            "shift" | "uv" => {
                                (near, gap) = (narrow, Some(size));
                                name(x, false)
                            }
                            _ => name(x, narrow),
                        });
                        let new = r.inside.iter().find(|f| !had.contains(f));
                        part =
                            (had.iter().find(|f| !r.inside.contains(f)).or(new)).map(|&f| (cut, f));
                    }
                })
            }));
            cells::SPOIL.set(None);
            let why = match &result {
                Ok(x) => x.lost.first().cloned(),
                Err(_) => Some(String::new()),
            };
            // A part all of it near the line has no side to ask for.
            if let (Ok(x), Some(f)) = (&result, part) {
                near |= x.unasked.contains(&(f.0, f.1, 2));
                let own = x.unasked.iter().find(|x| (x.0, x.1) == f);
                unasked = own.map_or(0, |x| x.2);
            }
            let excused = (result.as_ref().ok()).map(|x| [&x.let_pass[..], &x.stops[..]].concat());
            let why = match result {
                Err(e) => Some(said(e)),
                Ok(_) => why,
            };
            let Some(at) = at else {
                assert!(why.is_none(), "without a fault: {why:?}");
                continue;
            };
            if !at.contains(':') {
                all[0] += 1;
                all[1] += usize::from(why.is_none());
            }
            let at = match below {
                _ if near && kind == "uv" => format!("UV off by less than the margin: {at}"),
                _ if near => format!("near the line: {at}"),
                Some(class) => format!("{class}: {at}"),
                None => at,
            };
            count.entry(at.clone()).or_default()[usize::from(why.is_none())] += 1;
            made += usize::from(!at.contains(':'));
            if let Some(why) = why {
                // (Past the numbers and names of the cut.)
                let why = why.rsplit("]]: ").next().unwrap();
                let text = why.chars().filter(|c| c.is_alphabetic() || *c == ' ');
                let text: String = text.collect();
                let text: Vec<&str> = text.split_whitespace().take(5).collect();
                *by.entry(text.join(" ")).or_default() += 1;
            } else {
                let excuses = |x: &check::Seen| [&x.let_pass[..], &x.stops[..]].concat();
                let had = excuses(&check::run_only(&data, Some(only), &mut |_, _, _| {}));
                let now = excused.unwrap_or_default();
                let more: Vec<usize> = (now.iter().zip(had))
                    .map(|(n, m)| n.saturating_sub(m))
                    .collect();
                for (n, m) in through.iter_mut().zip(&more) {
                    *n += usize::from(*m > 0);
                }
                let hex: String = data.iter().map(|x| format!("{x:02x}")).collect();
                writeln!(
                    out,
                    "MISSED {only:?} {kind} {at}: gap {gap:.1?} not asked {unasked} let pass {more:?} {hangs}{hex}"
                )
                .unwrap();
                missed += usize::from(!at.contains(':'));
                never += usize::from(!at.contains(':') && at.contains("closed mesh"));
            }
        }
        writeln!(
            out,
            "EXCUSED {only:?} {kind}: faults not found with one more of each excuse (LET PASS, then STOPS): {through:?}"
        )
        .unwrap();
        for (at, [found, missed]) in count {
            writeln!(
                out,
                "SPOIL {only:?} {kind}, {at}: {found} found, {missed} missed"
            )
            .unwrap();
        }
        for (why, n) in by {
            writeln!(out, "SPOIL    {n} by {why:?}").unwrap();
        }
        writeln!(
            out,
            "SPOIL {only:?} {kind}: ordinary {missed} missed of {made}; before the classes below the margin {} of {}",
            all[1], all[0]
        )
        .unwrap();
        let ships = matches!(only, check::Kind::Through | check::Kind::Surface);
        // (A side taken for the other or a piece of the line lost, on a
        // closed mesh, may not be missed at all.)
        let never = ["swap", "piece"].contains(&kind) && never > 0;
        // (An edge left out of the reply alone: only counted yet.)
        let fails = kind != "name" && (missed * 100 > made || never);
        holds &= !fails;
        if ships && fails {
            bad.push(format!("{only:?} {kind}: {missed} missed of {made}"));
        }
    }
    writeln!(
        out,
        "ROW {only:?} {}",
        ["fails", "holds"][usize::from(holds)]
    )
    .unwrap();
    print!("{out}");
    bad
}

/// Random bytes read as cuts ([`check::run`]): lines over the surface,
/// projected ones and outlines of other meshes, near and far from the
/// origin, coarse and fine thresholds, all kinds of ends. More rounds with
/// `KNIFE_ROUNDS`, others with `KNIFE_SEED`.
#[test]
fn random_cuts_keep_what_they_must() {
    let var = |k: &str, or: u64| std::env::var(k).map_or(or, |x| x.parse().unwrap());
    let (rounds, seed) = (var("KNIFE_ROUNDS", 4000), var("KNIFE_SEED", 1));
    let mut sum = check::Seen::default();
    for round in 0..rounds {
        let data = random_bytes(seed.wrapping_mul(1 << 32) + round + 1);
        let seen = std::panic::catch_unwind(|| check::run(&data));
        let lost = seen.as_ref().map_or(&[][..], |s| &s.lost);
        if seen.is_err() || !lost.is_empty() {
            let hex: String = data.iter().map(|x| format!("{x:02x}")).collect();
            panic!("round {round} of seed {seed}, input {hex}: {lost:?}");
        }
        let seen = seen.expect("looked at above");
        sum.add(&seen);
    }
    println!("{rounds} rounds: {sum:?}");
    assert!(sum.cuts as u64 > rounds, "{sum:?}");
}

/// Behind something else nothing is left of a line, not a point on an edge
/// either; what is in sight is cut as if all were.
#[test]
fn hidden_pieces_leave_no_points() {
    let mut roof = Mesh::grid(1, 1, 1.0, 3.0);
    for p in roof.positions_mut() {
        *p = [p[0] + 0.6, p[1], 1.0];
    }
    let mut m = crate::ops::join_meshes(&[&grid(4), &roof]).unwrap();
    let c = circle(12, 0.7);
    let most = predict_knife_faces(&m, Ok(&c), &DOWN);
    let r = knife_project(&mut m, &c, &DOWN).unwrap();
    m.validate().unwrap();
    assert_eq!(most, Some(m.num_faces() as u64));
    assert!(m.num_faces() > 17 && r.trimmed == 0, "{r:?}");
    // (The roof is in sight itself.)
    let floor = || (r.new_vertices.iter()).filter(|&&v| m.position(v)[2] == 0.0);
    assert!(floor().count() > 0);
    for &v in floor() {
        assert!(m.position(v)[0] <= 0.5, "{:?}", m.position(v));
    }
    let mut ways = vec![0; m.vertex_slots()];
    for e in m.edges() {
        for k in [0, 1] {
            ways[m.from_vertex(e.halfedge(k)).index()] += 1;
        }
    }
    // (Where the line bends in a face it has two.)
    let on = |p: Point3| p[2] == 0.0 && (p[0] * 2.0).fract() == 0.0;
    for &v in r.new_vertices.iter().filter(|&&v| on(m.position(v))) {
        assert!(ways[v.index()] > 2, "{:?}", m.position(v));
    }
    assert!(!r.inside.is_empty());
}

/// The middle of a square is on its diagonal: a line that ends there goes on
/// from there like any other.
#[test]
fn an_end_on_a_diagonal_goes_on() {
    let pts = [[0.75, 0.3, 0.0], [0.25, 0.25, 0.0]];
    for over in [true, false] {
        let mut m = grid(4);
        let r = if over {
            let o = KnifeOptions {
                ends: KnifeEnds::Extend,
                ..Default::default()
            };
            knife_surface(&mut m, &pts, &o)
        } else {
            let o = KnifeProjectOptions {
                closed: false,
                ends: KnifeEnds::Extend,
                ..DOWN
            };
            knife_project(&mut m, &pts, &o)
        };
        let r = r.unwrap();
        m.validate().unwrap();
        assert_eq!(r.trimmed + r.stubs, 0, "{r:?}");
        let line = check::places(&m, &r.cut_edges);
        let x = line.iter().flatten().map(|p| p[0]);
        let (from, to) = (x.clone().fold(2.0, f64::min), x.fold(-2.0, f64::max));
        assert_eq!((from, to), (0.0, 1.0), "over the surface: {over}");
        let near = |e: &[[f64; 3]; 2]| check::from_edge([0.25, 0.25, 0.0], *e) < 1e-6;
        assert!(line.iter().any(near), "{line:?}");
    }
}

/// A face with corners in the middle of its straight sides: whichever it starts
/// at, a line gets to its outline, though a triangle's diagonal lies along
/// that, and one along a diagonal inside goes on to it.
#[test]
fn the_corner_a_face_starts_at_does_not_matter() {
    let ring = [
        [-1.0, -1.0, 0.0],
        [0.0, -1.0, 0.0],
        [1.0, -1.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [-1.0, 1.0, 0.0],
        [-1.0, 0.0, 0.0],
    ];
    let to_side = [[0.5, -1.0, 0.0], [-1.0, 0.5, 0.0]];
    let along = [[-0.5, -0.5, 0.0], [0.25, 0.25, 0.0]];
    for (by, over) in (0..16).map(|i| (i / 2, i % 2 == 0)) {
        let mut face: Vec<u32> = (0..8).collect();
        face.rotate_left(by);
        for (pts, ends, long) in [
            (to_side, KnifeEnds::Trim, 1.5),
            (to_side, KnifeEnds::Extend, 1.5),
            (along, KnifeEnds::Extend, 2.0),
        ] {
            let mut m = Mesh::from_polygons(&ring, std::slice::from_ref(&face)).unwrap();
            let r = if over {
                let o = KnifeOptions {
                    ends,
                    ..Default::default()
                };
                knife_surface(&mut m, &pts, &o)
            } else {
                let o = KnifeProjectOptions {
                    closed: false,
                    ends,
                    ..DOWN
                };
                knife_project(&mut m, &pts, &o)
            };
            let r = r.unwrap();
            m.validate().unwrap();
            let what = format!("{ends:?} from corner {by}, over the surface: {over}");
            assert_eq!((m.num_faces(), r.trimmed), (2, 0), "{what}");
            let line = check::places(&m, &r.cut_edges);
            let own: f64 = line.iter().map(|&[a, b]| check::from_edge(a, [b; 2])).sum();
            assert!((own - long * 2f64.sqrt()).abs() < 1e-4, "{what}: {own}");
        }
    }
}

/// A way that goes round the far side from one end and the short one from the
/// other, or gets there from one alone: the line is the same drawn backwards.
#[test]
fn the_shorter_way_is_taken_from_either_end() {
    let (mut pos, mut faces, mut name) = (Vec::<Point3>::new(), Vec::new(), "");
    let mut seen = 0;
    let text = include_str!("../../../../../testdata/knife/ways.txt");
    for l in text.lines().filter(|l| !l.starts_with('#')) {
        let (kind, rest) = l.split_once(' ').unwrap_or((l, ""));
        let all: Vec<f32> = rest.split(' ').filter_map(|x| x.parse().ok()).collect();
        match kind {
            "p" => pos.push([all[0], all[1], all[2]]),
            "f" => faces.push(all.iter().map(|&x| x as u32).collect::<Vec<u32>>()),
            "l" => {
                let m = Mesh::from_polygons(&pos, &faces).unwrap();
                let o = KnifeOptions::default();
                let thr = threshold(&m, None).unwrap();
                let ends = [[all[0], all[1], all[2]], [all[3], all[4], all[5]]];
                let both = |once: bool| {
                    check::ONCE.set(once);
                    let lines = [ends, [ends[1], ends[0]]].map(|line| {
                        let mut m = m.clone();
                        let r = knife_surface(&mut m, &line, &o);
                        r.ok().map(|r| check::places(&m, &r.cut_edges))
                    });
                    check::ONCE.set(false);
                    lines
                };
                let off = |a: &[[[f64; 3]; 2]], b: &[[[f64; 3]; 2]]| {
                    check::away_from(a, b).max(check::away_from(b, a)) / thr
                };
                let [Some(a), Some(b)] = both(false) else {
                    panic!("{name}: no way");
                };
                assert!(off(&a, &b) <= 2.0 * 5.72, "{name}: off by {}", off(&a, &b));
                // (Walked from one end alone it is not so.)
                match both(true) {
                    [Some(a), Some(b)] => assert!(off(&a, &b) > 1000.0, "{name}: the same"),
                    [None, None] => panic!("{name}: no way from either end"),
                    _ => {}
                }
                seen += 1;
            }
            _ => (name, pos, faces) = (l, Vec::new(), Vec::new()),
        }
    }
    assert_eq!(seen, 3);
}

/// What it costs to walk long ways from both ends: a cut over a ball and what
/// is foretold of it, with and without. (Printed: a time is no test.)
#[test]
fn what_the_shorter_way_costs() {
    let at = |a: f32| {
        [
            a.to_radians().cos(),
            a.to_radians().sin() * 0.8,
            a.to_radians().sin() * 0.6,
        ]
    };
    for [seg, rings] in [[64, 32], [700, 360]] {
        let m = Mesh::uv_sphere(1.0, seg, rings);
        // (Of ways this far round the last alone is walked twice.)
        for turn in [60.0, 150.0, 172.0] {
            let line = [at(10.0), at(10.0 + turn)];
            let o = KnifeOptions::default();
            let mut ms = [[f64::INFINITY; 2]; 2];
            for _ in 0..7 {
                for once in [true, false] {
                    check::ONCE.set(once);
                    let mut copy = m.clone();
                    let t = std::time::Instant::now();
                    let told = predict_knife_surface_faces(&m, &line, &o).unwrap();
                    let foretold = t.elapsed().as_secs_f64() * 1e3;
                    let t = std::time::Instant::now();
                    let r = knife_surface(&mut copy, &line, &o).unwrap();
                    let cut = t.elapsed().as_secs_f64() * 1e3;
                    assert!(told > 0 && r.split_faces > 0);
                    let own = &mut ms[usize::from(!once)];
                    *own = [own[0].min(foretold), own[1].min(cut)];
                }
            }
            check::ONCE.set(false);
            println!(
                "WAYS {} faces, {turn} degrees: foretold {:.3} ms, once {:.3}; the cut {:.3} ms, once {:.3}",
                m.num_faces(),
                ms[1][0],
                ms[0][0],
                ms[1][1],
                ms[0][1]
            );
        }
    }
}

/// Points within the threshold of each other become the same one whichever way
/// round the line is drawn, and so does what is led over it.
#[test]
fn an_outline_is_the_same_drawn_backwards() {
    let view = project::View::new(DOWN.direction);
    let line = [
        [0.0, 0.0, 0.0],
        [-0.1, -4.0, 0.0],
        [2.0, -4.0, 0.0],
        [-0.1, -2.0, 0.0],
        [-0.04, -2.0, 0.0],
        [-0.27, 0.4, 0.0],
    ];
    let places = |p: &[Point3]| {
        let o = project::Outline::from_points(&view, p, true, 0.1).unwrap();
        let mut all = o.all();
        all.sort_by(|a, b| a.partial_cmp(b).unwrap());
        all
    };
    let back: Vec<Point3> = line.iter().rev().copied().collect();
    let all = places(&line);
    assert_eq!(all, places(&back));
    // (The long side goes over one of the two points beside it.)
    assert_eq!(all.len(), 6, "{all:?}");
}

/// A corner the surface passes twice, one way on up and one down, both as
/// straight ahead: which is taken does not hang on how the faces are numbered.
#[test]
fn two_ways_as_straight_go_by_place() {
    let pos = [
        [0.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.25, 1.0, 0.25],
        [1.0, 0.0, 0.5],
        [0.25, -1.0, 0.25],
        [-1.0, 0.0, 0.75],
        [0.25, 1.0, -0.125],
        [1.0, 0.0, -0.5],
        [-0.5, -1.0, 0.25],
        [2.0, 0.0, 1.0],
        [2.0, 0.0, -1.0],
    ];
    let mut faces: Vec<Vec<u32>> = (1..9).map(|i| vec![0, i, i % 8 + 1]).collect();
    faces.extend([[2, 9, 3], [3, 9, 4], [6, 10, 7], [7, 10, 8]].map(|f| f.to_vec()));
    for turn in 0..2 * faces.len() {
        let mut fs = faces.clone();
        fs.rotate_left(turn / 2);
        if turn % 2 == 1 {
            fs.reverse();
        }
        let cut = |z: f32| {
            let mut m = Mesh::from_polygons(&pos, &fs).unwrap();
            let line = [[-1.0, 0.0, 0.0], [2.0, 0.0, z]];
            knife_surface(&mut m, &line, &KnifeOptions::default()).map(|r| r.cut_edges.len())
        };
        // (Up is where the way does not go, so what is there is not reached,
        // but from there.)
        check::ONCE.set(true);
        let two = [-1.0, 1.0].map(cut);
        check::ONCE.set(false);
        assert_eq!(two[0], Ok(3), "down, faces turned by {turn}");
        let up = &two[1];
        assert!(
            matches!(up, Err(KnifeError::OffSurface(_))),
            "{up:?}, by {turn}"
        );
        assert_eq!([-1.0, 1.0].map(cut), [Ok(3), Ok(3)], "by {turn}");
    }
}

/// A hidden piece crosses an edge of the mesh that the line runs along: its
/// point there goes, and the edge is still named, as far as the line goes.
#[test]
fn an_edge_along_the_line_stays_named() {
    let mut roofs = [Mesh::grid(1, 1, 3.0, 0.9), Mesh::grid(1, 1, 3.0, 0.9)];
    for (roof, y) in roofs.iter_mut().zip([-0.55, 0.55]) {
        for p in roof.positions_mut() {
            *p = [p[0], p[1] + y, 1.0];
        }
    }
    let [a, b] = &roofs;
    let mut m = crate::ops::join_meshes(&[&grid(4), a, b]).unwrap();
    let line = [
        [-0.75, 0.0, 2.0],
        [0.75, 0.0, 2.0],
        [0.75, -0.8, 2.0],
        [0.2, -0.8, 2.0],
        [0.2, 0.8, 2.0],
        [-0.75, 0.8, 2.0],
    ];
    let r = knife_project(&mut m, &line, &DOWN).unwrap();
    m.validate().unwrap();
    let floor = check::places(&m, &r.cut_edges);
    let mut floor: Vec<[f64; 2]> = (floor.iter())
        .filter(|e| e[0][2] == 0.0)
        .map(|[a, b]| {
            assert!(a[1] == 0.0 && b[1] == 0.0, "{a:?} {b:?}");
            [a[0].min(b[0]), a[0].max(b[0])]
        })
        .collect();
    floor.sort_by(|a, b| a[0].total_cmp(&b[0]));
    assert_eq!(floor, [[-0.75, -0.5], [-0.5, 0.0], [0.0, 0.5], [0.5, 0.75]]);
    let new = (r.new_vertices.iter()).filter(|&&v| m.position(v)[2] == 0.0);
    assert_eq!(new.count(), 2);
}

/// Along an axis half the faces of a box are seen edge-on: that alone leaves
/// nothing to guess.
#[test]
fn a_box_seen_straight_on_is_sure() {
    let zig = [[-0.9, 0.1, 0.0], [0.2, 0.2, 0.0], [0.9, -0.1, 0.0]];
    let square = [
        [-0.2, -0.2, 0.0],
        [0.7, -0.2, 0.0],
        [0.7, 0.2, 0.0],
        [-0.2, 0.2, 0.0],
    ];
    for (pts, closed) in [(&zig[..], false), (&square[..], true)] {
        for through in [false, true] {
            let mut m = Mesh::cube(1.0);
            let o = KnifeProjectOptions {
                direction: [0.0, 0.0, -1.0],
                through,
                closed,
                ..Default::default()
            };
            let r = knife_project(&mut m, pts, &o).unwrap();
            assert_eq!(r.unsure, 0, "closed {closed}, through {through}");
            assert_eq!(r.trimmed, 0, "closed {closed}, through {through}");
            assert!(m.num_faces() > 6);
        }
    }
}

/// Cuts `m` along a closed line right through it; whatever the faces are
/// like nothing may be missing. Returns the mesh.
fn cut_whole(m: &Mesh, pts: &[Point3], dir: Point3, what: &str) -> Mesh {
    let o = KnifeProjectOptions {
        direction: dir,
        through: true,
        closed: true,
        ..Default::default()
    };
    let most = predict_knife_faces(m, Ok(pts), &o);
    let mut n = m.clone();
    let r = knife_project(&mut n, pts, &o).unwrap_or_else(|e| panic!("{what}: {e}"));
    n.validate().unwrap_or_else(|e| panic!("{what}: {e:?}"));
    assert_eq!(most, Some(n.num_faces() as u64), "{what}");
    let open = |m: &Mesh| m.edges().filter(|&e| m.is_boundary_edge(e)).count();
    if open(m) == 0 {
        assert_eq!((open(&n), r.trimmed), (0, 0), "{what}: {r:?}");
    }
    let sum = |m: &Mesh| {
        (m.faces().map(|f| m.face_newell(f))).fold([0.0f64; 3], |s, n| {
            std::array::from_fn(|k| s[k] + n[k] as f64)
        })
    };
    let (a, b) = (sum(m), sum(&n));
    for k in 0..3 {
        assert!((a[k] - b[k]).abs() < 1e-4, "{what}: area {a:?} {b:?}");
    }
    n
}

/// Offsets of a hair to a few snapping distances (about 1.7e-5 here).
const HAIRS: [f32; 12] = [
    0.0, 1e-12, 1e-9, 1e-7, 1e-6, 5e-6, 1e-5, 1.5e-5, 1.732e-5, 1.8e-5, 3e-5, 1e-4,
];

#[test]
fn walls_seen_edge_on() {
    // The walls of a box turned by a hair, or not at all.
    for turn in HAIRS.iter().chain(&[1e-3, 0.1]) {
        let mut m = Mesh::cube(2.0);
        for p in m.positions_mut() {
            *p = [p[0] + turn * p[1], p[1], p[2] - 0.5 * turn * p[1]];
        }
        for (x, r) in [(1.0, 0.5), (0.0, 0.5), (1.0, 1.3), (0.9, 0.1), (1.1, 0.1)] {
            for k in [4, 5, 32] {
                let c: Vec<Point3> = (circle(k, r).iter())
                    .map(|p| [p[0] + x, 3.0, p[1] + 0.2])
                    .collect();
                cut_whole(&m, &c, [0.0, -1.0, 0.0], &format!("{turn} {x} {r} {k}"));
            }
        }
        // Sides and corners of the line on, or a hair off, the walls.
        for d in HAIRS.iter().flat_map(|&d| [d, -d]) {
            let c = [
                [1.0 + d, 3.0, -0.5],
                [1.0 - d, 3.0, 0.5],
                [0.3, 3.0, 1.0 + d],
                [-1.0 + d, 3.0, 1.0],
                [-1.0, 3.0, -1.0 + d],
            ];
            cut_whole(
                &m,
                &c,
                [0.0, -1.0, 0.0],
                &format!("{turn}, on the wall {d}"),
            );
        }
    }
}

#[test]
fn ends_almost_on_an_edge() {
    for m in [grid(2), Mesh::cube(2.0)] {
        for (dir, up) in [([0.0, 0.0, -1.0], 0), ([0.0, -1.0, 0.0], 1)] {
            for a in HAIRS.iter().flat_map(|&d| [d, -d]) {
                for b in HAIRS.iter().flat_map(|&d| [d, -d]) {
                    let c = [
                        [a, b],
                        [0.7, a],
                        [1.0 + b, 1.0 + a],
                        [b, 0.6],
                        [-0.4, 1.0 - a],
                    ];
                    let c = c.map(|p| match up {
                        0 => [p[0], p[1], 2.0],
                        _ => [p[0], 2.0, p[1]],
                    });
                    cut_whole(&m, &c, dir, &format!("{a} {b}"));
                }
            }
        }
    }
}

/// Every face of `ms` cut by random closed lines.
fn cut_at_random(ms: &[Mesh], rounds: u32) {
    let mut x = 0x2545_f491u32;
    let mut rnd = move || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        (x % 33) as f32 / 16.0 - 1.0
    };
    for (i, m) in ms.iter().enumerate() {
        for round in 0..rounds {
            let k = 3 + round % 5;
            let c: Vec<Point3> = (0..k).map(|_| [rnd() * 1.1, rnd() * 1.1, rnd()]).collect();
            let dir = match round % 3 {
                0 => [0.0, 0.0, -1.0],
                1 => [rnd(), rnd(), -1.0],
                _ => [1.0, rnd(), 0.0],
            };
            let what = format!("mesh {i}, round {round}, {c:?} along {dir:?}");
            cut_whole(m, &c, dir, &what);
        }
    }
}

#[test]
fn triangles_without_area() {
    let poly = |p: &[[f32; 2]]| {
        let pos: Vec<Point3> = p.iter().map(|p| [p[0], p[1], 0.0]).collect();
        let ids: Vec<u32> = (0..p.len() as u32).collect();
        Mesh::from_polygons(&pos, &[ids]).unwrap()
    };
    // Corners in a row along the sides.
    let mut row = Vec::new();
    for k in 0..4 {
        row.push([-1.0 + 0.5 * k as f32, -1.0]);
    }
    row.extend([[1.0, -1.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [-1.0, 1.0]]);
    // A slit without width, a spike without width, a face without area.
    let slit = [
        [-1.0, -1.0],
        [1.0, -1.0],
        [1.0, 1.0],
        [0.0, 1.0],
        [0.0, -0.5],
        [0.0, 1.0],
        [-1.0, 1.0],
    ];
    let spike = [
        [-1.0, -1.0],
        [0.0, -1.0],
        [0.0, 1.0],
        [0.0, -0.5],
        [-1.0, 0.0],
    ];
    let line = [[-1.0, -1.0], [0.0, 0.0], [1.0, 1.0], [0.5, 0.5]];
    let all = [&row[..], &slit, &spike, &line].map(|p| with_uv(poly(p)));
    cut_at_random(&all, 600);
    // Merged faces of a grid.
    let mut m = grid(4);
    let some: Vec<FaceId> = m.faces().filter(|f| f.index() % 5 != 1).collect();
    crate::ops::dissolve_faces(&mut m, &some);
    cut_at_random(&[m], 600);
}

#[test]
fn outlines_that_cross_themselves() {
    let pos = [
        [-1.0, -1.0, 0.0],
        [1.0, 1.0, 0.1],
        [1.0, -1.0, 0.0],
        [-1.0, 1.0, 0.0],
    ];
    let bow = Mesh::from_polygons(&pos, &[vec![0u32, 1, 2, 3]]).unwrap();
    let star: Vec<Point3> = star(7, 3, 1.0).iter().map(|p| [p[0], p[1], 0.0]).collect();
    let star = Mesh::from_polygons(&star, &[(0..7).collect::<Vec<u32>>()]).unwrap();
    let mut all = vec![with_uv(bow), with_uv(star)];
    // Faces merged round the corners of closed shapes.
    for (k, mut m) in [
        Mesh::cube(2.0),
        Mesh::uv_sphere(1.0, 8, 5),
        Mesh::cylinder(0.8, 1.6, 9, true),
        Mesh::torus(0.7, 0.3, 8, 6),
    ]
    .into_iter()
    .enumerate()
    {
        let some: Vec<FaceId> = (m.faces())
            .filter(|f| (f.index() * 7 + k) % 5 < 3 && f.index() != 1)
            .collect();
        crate::ops::dissolve_faces(&mut m, &some);
        all.push(m);
    }
    cut_at_random(&all, 600);
}

/// A line may end where it leaves the mesh and at its own ends, and nowhere
/// a snapping distance farther on.
#[test]
fn the_check_knows_where_a_line_may_end() {
    for thr in [1e-6, 1e-3] {
        assert_eq!(check::may_end(0.0, thr), [true; 2]);
        assert_eq!(check::may_end(0.9, thr), [true; 2]);
        assert_eq!(check::may_end(2.0, thr), [false; 2]);
        assert_eq!(check::may_end(-2.0, thr), [false; 2]);
    }
}

/// A line drawn to a point and straight back need not get there; one that
/// leaves it another way, or goes there once more, has to.
#[test]
fn the_check_knows_where_a_line_turns_back() {
    let (p, thr) = ([0.0; 3], 0.01);
    let x = |x: f64, y: f64| [x, y, 0.0];
    let back = |at: &[[f64; 3]], closed| check::turns_back(at, closed, p, thr);
    // Closed: from one end of it, and from the middle of its way back.
    assert!(back(&[p, x(1.0, 0.0), x(1.0, 1.0), x(0.5, 0.0)], true));
    assert!(back(&[x(1.0, 0.0), p, p, x(2.0, 0.009)], false));
    // Another way by twice the snapping distance.
    assert!(!back(&[x(1.0, 0.0), p, x(1.0, 0.02)], false));
    // Straight on, only there, and there and back and there.
    assert!(!back(&[x(-1.0, 0.0), p, x(1.0, 0.0)], false));
    assert!(!back(&[p, x(1.0, 0.0)], false));
    assert!(!back(&[p, x(1.0, 0.0), p, x(1.0, 0.0)], false));
}

/// A closed line over the surface that encloses nothing is refused, and the
/// mesh is as it was; a narrow slot, three times as wide as what a cut may be
/// off by, is cut out.
#[test]
fn a_closed_line_round_nothing_is_refused() {
    let thr = 0.001;
    let o = KnifeOptions {
        closed: true,
        threshold: Some(thr),
        ..Default::default()
    };
    let slot = |wide: f32| {
        let w = 0.5 * wide * 5.72 * thr;
        [[-0.5, -w], [0.5, -w], [0.5, w], [-0.5, w]].map(|[x, y]| [x, 0.1 + y, 0.0])
    };
    let there_and_back = [[-0.5, 0.1, 0.0], [0.5, 0.3, 0.0], [0.1, 0.22, 0.0]];
    let one_place = [[0.1, 0.1, 0.0], [0.102, 0.1, 0.0], [0.1, 0.102, 0.0]];
    for n in [1, 3, 8] {
        for line in [&there_and_back[..], &one_place, &slot(1.0)] {
            let mut m = grid(n);
            let was = m.clone();
            let r = knife_surface(&mut m, line, &o);
            assert!(matches!(r, Err(KnifeError::NothingInside)), "{n}: {r:?}");
            assert_eq!(m, was);
        }
        let mut m = grid(n);
        let r = knife_surface(&mut m, &slot(3.0), &o).unwrap();
        sound(&m, 4.0);
        let area: f32 = r.inside.iter().map(|&f| m.face_area(f)).sum();
        let want = 3.0 * 5.72 * thr;
        assert!((area - want).abs() < 0.2 * want, "{n}: {area}, not {want}");
    }
    // Along the edges of the mesh, round a whole face.
    let mut m = grid(4);
    let a = 0.5;
    let line = [[0.0, 0.0, 0.0], [a, 0.0, 0.0], [a, a, 0.0], [0.0, a, 0.0]];
    let r = knife_surface(&mut m, &line, &o).unwrap();
    assert_eq!((r.inside.len(), r.split_faces), (1, 0));
}

/// The check finds a refusal that is wrong, by the line drawn alone.
#[test]
fn the_check_finds_wrong_refusals() {
    let s = |p: &[[f64; 2]]| -> Vec<[[f64; 2]; 2]> {
        (0..p.len()).map(|i| [p[i], p[(i + 1) % p.len()]]).collect()
    };
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-12, "{a}, not {b}");
    let square = [[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [0.0, 1.0]];
    near(check::enclosed(&s(&square)), 2.0);
    near(check::enclosed(&s(&[square, square].concat())), 0.0);
    let bow = [[0.0, 0.0], [2.0, 2.0], [2.0, 0.0], [0.0, 2.0]];
    near(check::enclosed(&s(&bow)), 2.0);
    let asked = |e: KnifeError, kind: u8, wide: f32| {
        let w = 0.5 * wide * 5.72 * 0.001;
        let line = [[-0.5, -w], [0.5, -w], [0.5, w], [-0.5, w]].map(|[x, y]| [x, 0.1 + y, 0.0]);
        check::asked_why(&grid(3), &e, kind, &line, 0.001)
    };
    for wide in [0.5, 1.5] {
        assert_eq!(asked(KnifeError::NothingInside, 0, wide), Ok(()));
    }
    // (Its length is twice the slot's: from four margins wide on it is sure.)
    for wide in [5.0, 50.0, 300.0] {
        assert!(asked(KnifeError::NothingInside, 0, wide).is_err(), "{wide}");
        assert!(asked(KnifeError::TooSmall, 1, wide).is_err(), "{wide}");
    }
    assert_eq!(asked(KnifeError::TooSmall, 1, 0.5), Ok(()));
}
