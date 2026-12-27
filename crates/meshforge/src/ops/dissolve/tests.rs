use super::*;
use crate::attr::{AttrDomain, UV0};

fn volume(m: &Mesh) -> f64 {
    let p = m.positions();
    m.to_triangles()
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|v| p[v as usize].map(|x| x as f64));
            (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.0
        })
        .sum()
}

#[test]
fn dissolve_faces_merges_a_block() {
    let mut m = Mesh::grid(4, 4, 4.0, 4.0);
    // The middle 2 x 2 block.
    let fs: Vec<FaceId> = [5u32, 6, 9, 10].iter().map(|&f| FaceId(f)).collect();
    let r = dissolve_faces(&mut m, &fs);
    m.validate().unwrap();
    assert_eq!(r.faces.len(), 1);
    assert_eq!(r.removed_faces, 4);
    assert_eq!(r.removed_vertices, 1);
    assert_eq!(m.num_faces(), 13);
    assert_eq!(m.face_degree(r.faces[0]), 8);
    // UVs stay with their corners.
    let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    for h in m.face_halfedges(r.faces[0]) {
        let p = m.position(m.from_vertex(h));
        let e = [(p[0] + 2.0) / 4.0, 1.0 - (p[1] + 2.0) / 4.0];
        assert!((uv[h.index()][0] - e[0]).abs() < 1e-6 && (uv[h.index()][1] - e[1]).abs() < 1e-6);
    }
}

#[test]
fn whole_open_grid_becomes_one_face_and_rings_are_skipped() {
    let mut m = Mesh::grid(3, 3, 3.0, 3.0);
    let all: Vec<FaceId> = m.faces().collect();
    let r = dissolve_faces(&mut m, &all);
    m.validate().unwrap();
    assert_eq!(m.num_faces(), 1);
    assert_eq!(m.num_vertices(), 12);
    assert_eq!(r.removed_vertices, 4);
    // A ring (all but the middle face) has two outlines: skipped.
    let mut m = Mesh::grid(3, 3, 3.0, 3.0);
    let ring: Vec<FaceId> = m.faces().filter(|f| f.0 != 4).collect();
    let before = m.clone();
    let r = dissolve_faces(&mut m, &ring);
    assert_eq!(r.skipped, 1);
    assert_eq!(m, before);
}

#[test]
fn dissolve_edges_and_verts() {
    let mut m = Mesh::grid(2, 1, 2.0, 1.0);
    let e = m.find_halfedge(VertId(1), VertId(4)).unwrap().edge();
    let r = dissolve_edges(&mut m, &[e]);
    m.validate().unwrap();
    assert_eq!(r.faces.len(), 1);
    assert_eq!(m.num_faces(), 1);
    assert_eq!(m.face_degree(r.faces[0]), 6);
    // The two vertices left with two edges each can be dissolved.
    let r = dissolve_verts(&mut m, &[VertId(1), VertId(4)]);
    m.validate().unwrap();
    assert_eq!(r.removed_vertices, 2);
    assert_eq!(m.face_degree(m.faces().next().unwrap()), 4);
    // An inner vertex merges its fan.
    let mut m = Mesh::grid(2, 2, 2.0, 2.0);
    let r = dissolve_verts(&mut m, &[VertId(4)]);
    m.validate().unwrap();
    assert_eq!(m.num_faces(), 1);
    assert_eq!(r.removed_vertices, 1);
}

#[test]
fn limited_dissolve_turns_a_subdivided_cube_into_a_cube() {
    // A cube of 3 x 3 quads per side.
    let mut c = cube_n(3);
    let v0 = volume(&c);
    let r = limited_dissolve(&mut c, 5f32.to_radians());
    c.validate().unwrap();
    assert_eq!(
        (c.num_vertices(), c.num_edges(), c.num_faces()),
        (8, 12, 6),
        "{r:?}"
    );
    assert!((volume(&c) - v0).abs() < 1e-5);
    assert!(c.boundary_loops().is_empty());
}

/// Cube of size 2 with n x n quads per side (welded).
fn cube_n(n: u32) -> Mesh {
    let mut pts: Vec<[f32; 3]> = Vec::new();
    let mut faces: Vec<[u32; 4]> = Vec::new();
    let mut idx = std::collections::HashMap::new();
    let mut vid = |p: [f32; 3], pts: &mut Vec<[f32; 3]>| -> u32 {
        let k = p.map(|x| (x * 1000.0).round() as i64);
        *idx.entry(k).or_insert_with(|| {
            pts.push(p);
            pts.len() as u32 - 1
        })
    };
    // Six sides: (axis, sign).
    for ax in 0..3 {
        for &sg in &[-1.0f32, 1.0] {
            let (u, v) = ((ax + 1) % 3, (ax + 2) % 3);
            for i in 0..n {
                for j in 0..n {
                    let corner = |a: u32, b: u32| {
                        let mut p = [0.0f32; 3];
                        p[ax] = sg;
                        p[u] = -1.0 + 2.0 * a as f32 / n as f32;
                        p[v] = -1.0 + 2.0 * b as f32 / n as f32;
                        p
                    };
                    let q = [
                        corner(i, j),
                        corner(i + 1, j),
                        corner(i + 1, j + 1),
                        corner(i, j + 1),
                    ];
                    let mut f = q.map(|p| vid(p, &mut pts));
                    if sg < 0.0 {
                        f.reverse();
                    }
                    faces.push(f);
                }
            }
        }
    }
    Mesh::from_polygons(&pts, &faces).unwrap()
}

use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn random_dissolves_keep_valid_and_closed(
        picks in proptest::collection::vec(any::<u16>(), 1..40),
        which in 0usize..3, kind in 0usize..4,
    ) {
        let mut m = match which {
            0 => Mesh::uv_sphere(1.0, 12, 6),
            1 => Mesh::torus(1.0, 0.4, 12, 6),
            _ => cube_n(3),
        };
        let closed = m.boundary_loops().is_empty();
        match kind {
            0 => {
                let fs: Vec<FaceId> = picks.iter().map(|&p| FaceId(p as u32 % m.face_slots() as u32)).collect();
                dissolve_faces(&mut m, &fs);
            }
            1 => {
                let n = (m.halfedge_slots() / 2) as u32;
                let es: Vec<EdgeId> = picks.iter().map(|&p| EdgeId(p as u32 % n)).collect();
                dissolve_edges(&mut m, &es);
            }
            2 => {
                let vs: Vec<VertId> = picks.iter().map(|&p| VertId(p as u32 % m.vertex_slots() as u32)).collect();
                dissolve_verts(&mut m, &vs);
            }
            _ => {
                limited_dissolve(&mut m, (picks[0] % 90) as f32 * 0.02);
            }
        }
        m.validate().unwrap();
        if closed {
            prop_assert!(m.boundary_loops().is_empty());
        }
    }
}

#[test]
fn limited_dissolve_splits_a_curved_surface_into_disks() {
    // Neighbouring faces of a 64 x 32 sphere meet at about 5.6 degrees:
    // at 12 degrees patches merge while their mean normals stay within 12
    // degrees, never into one ring-shaped region (that would leave every
    // face as it was) or one warped face.
    let mut m = Mesh::uv_sphere(1.0, 64, 32);
    let f0 = m.num_faces();
    let r = limited_dissolve(&mut m, 12f32.to_radians());
    m.validate().unwrap();
    assert!(m.boundary_loops().is_empty(), "still closed");
    assert_eq!(m.euler_characteristic(), 2);
    assert!(
        m.num_faces() * 2 < f0,
        "{} of {f0} faces left",
        m.num_faces()
    );
    assert!(m.num_faces() > 40, "{} faces left", m.num_faces());
    assert!(!r.faces.is_empty());
    // Below the angle between any two neighbours nothing merges (around
    // the poles, neighbours in a ring meet at only about 0.27 degrees).
    let mut m = Mesh::uv_sphere(1.0, 64, 32);
    limited_dissolve(&mut m, 0.1f32.to_radians());
    assert_eq!(m.num_faces(), f0);
}

/// A flat 1000 x 1000 grid with a 10 x 10 hole in the middle: everything
/// could merge, but a region may not close around the hole, so many merges
/// are refused (the refused-pair memory keeps that from rescanning). Run
/// by the gate with `--ignored --nocapture`; prints the time.
#[test]
#[ignore = "1M faces: timed in the gate"]
fn limited_dissolve_grid_with_a_hole_timing() {
    let mut m = Mesh::grid(1000, 1000, 1.0, 1.0);
    let hole: Vec<FaceId> = m
        .faces()
        .filter(|&f| {
            let c = m.face_centroid(f);
            c[0].abs() < 0.005 && c[1].abs() < 0.005
        })
        .collect();
    assert_eq!(hole.len(), 100);
    for f in hole {
        m.delete_face(f, true).unwrap();
    }
    let f0 = m.num_faces();
    let t = std::time::Instant::now();
    limited_dissolve(&mut m, 5f32.to_radians());
    let ms = t.elapsed().as_secs_f64() * 1e3;
    m.validate().unwrap();
    assert_eq!(m.boundary_loops().len(), 2, "outline and hole stay");
    assert!(m.num_faces() < 64, "{} faces left", m.num_faces());
    println!(
        "LIMITED_DISSOLVE_GRID_HOLE faces {f0} -> {} in {ms:.1} ms",
        m.num_faces()
    );
}

#[test]
fn dropping_a_two_edge_vertex_keeps_a_seam_both_its_edges_had() {
    // A 2 x 1 grid with its middle edge dissolved: the bottom middle
    // vertex (1) is left with two edges, to 0 and 2.
    for (seam01, seam12) in [(true, true), (true, false)] {
        let mut m = Mesh::grid(2, 1, 2.0, 1.0);
        let e = |m: &Mesh, a: u32, b: u32| {
            m.find_halfedge(VertId::new(a), VertId::new(b))
                .unwrap()
                .edge()
        };
        let mid = e(&m, 1, 4);
        dissolve_edges(&mut m, &[mid]);
        assert_eq!(m.valence(VertId::new(1)), 2);
        let (a, b) = (e(&m, 0, 1), e(&m, 1, 2));
        m.set_seam(a, seam01);
        m.set_seam(b, seam12);
        let r = dissolve_verts(&mut m, &[VertId::new(1)]);
        m.validate().unwrap();
        assert_eq!(r.removed_vertices, 1);
        let joined = e(&m, 0, 2);
        assert_eq!(m.is_seam(joined), seam01 && seam12, "{seam01} {seam12}");
    }
}

#[test]
fn half_the_corners_of_a_huge_ngon_dissolve_in_linear_time() {
    // One 50000-gon (every vertex has two edges); every odd vertex goes,
    // fed in falling order. Each face around the candidates is checked once
    // and the rebuilt 25000-gon's repeat check is not quadratic, so this is
    // quick even in a debug build (it was ~1.25e9 corner visits before).
    let n = 50_000u32;
    let p: Vec<[f32; 3]> = (0..n)
        .map(|i| {
            let t = std::f32::consts::TAU * i as f32 / n as f32;
            [t.cos(), t.sin(), 0.0]
        })
        .collect();
    let face: Vec<u32> = (0..n).collect();
    let mut m = Mesh::from_polygons(&p, &[face]).unwrap();
    let gone: Vec<VertId> = (1..n).rev().step_by(2).map(VertId::new).collect();
    assert_eq!(gone.len(), 25_000);
    let t = std::time::Instant::now();
    let r = dissolve_verts(&mut m, &gone);
    let took = t.elapsed();
    m.validate().unwrap();
    assert_eq!(r.removed_vertices, 25_000);
    assert_eq!(r.skipped, 0);
    // Only merged fans are listed in `faces`; the rebuilt n-gon is not.
    assert!(r.faces.is_empty());
    assert_eq!(m.num_faces(), 1);
    assert_eq!(m.num_vertices(), 25_000);
    // The kept loop is the even vertices in their old order.
    let f = m.faces().next().unwrap();
    let mut vs: Vec<u32> = m.face_vertices(f).map(|v| v.0).collect();
    let at = vs.iter().position(|&v| v == 0).unwrap();
    vs.rotate_left(at);
    assert!(vs.iter().copied().eq((0..n).step_by(2)));
    assert!(took.as_secs_f64() < 5.0, "dissolve_verts took {took:?}");

    // Asking for every vertex: the face would drop below 3 corners, so
    // nothing goes (one check of the face, not one per candidate).
    let all: Vec<VertId> = m.vertices().collect();
    let t = std::time::Instant::now();
    let r = dissolve_verts(&mut m, &all);
    let took = t.elapsed();
    assert_eq!(r.removed_vertices, 0);
    assert_eq!(r.skipped, 25_000);
    assert_eq!(m.num_vertices(), 25_000);
    assert!(took.as_secs_f64() < 5.0, "dissolve_verts took {took:?}");
}

/// Counts measured on Blender 5.0.1 (Dissolve Vertices on a 4 x 4 grid).
#[test]
fn boundary_vertices_dissolve() {
    use crate::attr::{AttrDomain, UV0};
    for (vs, want) in [
        (vec![2u32], (24, 38, 15)),
        (vec![1, 3], (23, 36, 14)),
        (vec![1, 2, 3], (22, 34, 13)),
        (vec![0], (24, 39, 16)),
        (vec![0, 1], (23, 37, 15)),
        (vec![0, 1, 2, 3, 4], (20, 32, 13)),
    ] {
        let mut m = Mesh::grid(4, 4, 4.0, 4.0);
        let at = |m: &Mesh| -> Vec<([u32; 3], [f32; 2])> {
            let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
            let mut v: Vec<_> = m
                .faces()
                .flat_map(|f| m.face_halfedges(f).collect::<Vec<_>>())
                .map(|h| {
                    (
                        m.position(m.from_vertex(h)).map(f32::to_bits),
                        uv[h.index()],
                    )
                })
                .collect();
            v.sort_by_key(|a| a.0);
            v.dedup();
            v
        };
        let before = at(&m);
        let seam = m.find_halfedge(VertId(4), VertId(9)).unwrap().edge();
        m.set_seam(seam, true);
        let ids: Vec<VertId> = vs.iter().map(|&v| VertId(v)).collect();
        let r = dissolve_verts(&mut m, &ids);
        m.validate().unwrap();
        assert_eq!(
            (m.num_vertices(), m.num_edges(), m.num_faces()),
            want,
            "{vs:?}"
        );
        assert_eq!((r.removed_vertices, r.skipped), (vs.len(), 0), "{vs:?}");
        // Every corner left has the UV its place had (one per vertex here).
        for x in at(&m) {
            assert!(before.contains(&x), "{vs:?}: {x:?}");
        }
        if !vs.contains(&4) {
            assert_eq!(m.edges().filter(|&e| m.is_seam(e)).count(), 1, "{vs:?}");
        }
    }
    // Two fans touching at one vertex: it stays.
    let mut m = Mesh::grid(2, 2, 2.0, 2.0);
    m.delete_face(FaceId(0), false).unwrap();
    m.delete_face(FaceId(3), false).unwrap();
    let before = m.clone();
    let r = dissolve_verts(&mut m, &[VertId(4)]);
    assert_eq!((r.skipped, m), (1, before));
}

#[test]
fn limited_dissolve_delimits() {
    use crate::attr::{AttrData, AttrDomain, MATERIAL, SHARP_FACE, UV0};
    let base = Mesh::grid(4, 4, 4.0, 4.0);
    let a = 0.1;
    let run = |m: &Mesh, d: Delimit| {
        let mut m = m.clone();
        let r = limited_dissolve_with(&mut m, a, &d);
        m.validate().unwrap();
        assert!(!r.faces.is_empty());
        (m.num_faces(), m.num_vertices(), m)
    };
    let none = Delimit::default();
    let all = Delimit {
        material: true,
        seam: true,
        sharp: true,
        uv: true,
    };
    assert_eq!(run(&base, none).0, 1);
    assert_eq!(run(&base, all).0, 1, "nothing to keep");
    // Left and right halves differ; the middle line is x = 0 (vertex 2, ..).
    let right = |m: &Mesh, f: FaceId| m.face_centroid(f)[0] > 0.0;
    let mid: Vec<_> = (0..4)
        .map(|j| {
            base.find_halfedge(VertId(2 + 5 * j), VertId(7 + 5 * j))
                .unwrap()
                .edge()
        })
        .collect();
    let ints = |m: &Mesh, name: &str| {
        let mut m = m.clone();
        let v = (0..m.face_slots() as u32)
            .map(|f| right(&m, FaceId(f)) as i32)
            .collect();
        m.set_attr(AttrDomain::Face, name, AttrData::I32(v))
            .unwrap();
        m
    };
    let mat = ints(&base, MATERIAL);
    let flat = ints(&base, SHARP_FACE);
    let (mut seam, mut sharp) = (base.clone(), base.clone());
    for &e in &mid {
        seam.set_seam(e, true);
        sharp.set_sharp(e, true);
    }
    let mut uv = base.clone();
    let hs: Vec<_> = uv
        .faces()
        .filter(|&f| right(&uv, f))
        .flat_map(|f| uv.face_halfedges(f).collect::<Vec<_>>())
        .collect();
    for h in hs {
        uv.attr_mut(AttrDomain::Corner, UV0)
            .unwrap()
            .as_vec2_mut()
            .unwrap()[h.index()][0] += 3.0;
    }
    for (m, d) in [
        (
            &mat,
            Delimit {
                material: true,
                ..none
            },
        ),
        (&seam, Delimit { seam: true, ..none }),
        (
            &sharp,
            Delimit {
                sharp: true,
                ..none
            },
        ),
        (
            &flat,
            Delimit {
                sharp: true,
                ..none
            },
        ),
        (&uv, Delimit { uv: true, ..none }),
    ] {
        assert_eq!(run(m, none).0, 1, "{d:?}");
        let (f, v, out) = run(m, d);
        // Two halves sharing the middle line: its two ends stay corners.
        assert_eq!((f, v), (2, 6), "{d:?}");
        assert!(out.find_halfedge(VertId(2), VertId(22)).is_some(), "{d:?}");
        assert_eq!(run(m, all).0, 2);
    }
    // The UVs of the halves are what they were at the corners.
    let (_, _, out) = run(&uv, Delimit { uv: true, ..none });
    let l = out
        .attr(AttrDomain::Corner, UV0)
        .unwrap()
        .as_vec2()
        .unwrap();
    for f in out.faces() {
        for h in out.face_halfedges(f) {
            let p = out.position(out.from_vertex(h));
            let u = [
                (p[0] + 2.0) / 4.0 + if right(&out, f) { 3.0 } else { 0.0 },
                1.0 - (p[2] + 2.0) / 4.0,
            ];
            let w = l[h.index()];
            assert!((u[0] - w[0]).abs() < 1e-6, "{p:?}: {w:?}");
        }
    }
    // A seam that turns a corner keeps the corner; one that stops inside a
    // region has nothing to keep (its edges lie inside one face's reach).
    let mut turn = base.clone();
    for (x, y) in [(2, 7), (7, 12), (12, 13), (13, 14)] {
        let e = turn.find_halfedge(VertId(x), VertId(y)).unwrap().edge();
        turn.set_seam(e, true);
    }
    let (f, v, out) = run(&turn, Delimit { seam: true, ..none });
    assert_eq!((f, v), (2, 7));
    assert!(out.is_vertex_alive(VertId(12)));
}

/// A region whose outline runs along an open border: every way to dissolve
/// it leaves each corner its UV, and border seams and sharp edges stay.
#[test]
fn corners_on_an_open_border_keep_their_values() {
    use crate::attr::{AttrData, AttrDomain, UV0};
    let make = || {
        let mut pos = Vec::new();
        let mut fs = Vec::new();
        for j in 0..3u32 {
            for i in 0..3u32 {
                pos.push([i as f32 + 1.0, j as f32 + 1.0, 0.0]);
                if i < 2 && j < 2 {
                    let a = j * 3 + i;
                    fs.push(vec![a, a + 1, a + 4, a + 3]);
                }
            }
        }
        let mut m = Mesh::from_polygons(&pos, &fs).unwrap();
        let uv = (0..m.halfedge_slots() as u32)
            .map(|h| {
                let p = m.position(m.from_vertex(HalfEdgeId(h)));
                [p[0], p[1]]
            })
            .collect();
        m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv))
            .unwrap();
        let e = m.find_halfedge(VertId(0), VertId(1)).unwrap().edge();
        m.set_seam(e, true);
        m.set_sharp(e, true);
        m
    };
    let edge = |m: &Mesh, a: u32| m.find_halfedge(VertId(a), VertId(4)).unwrap().edge();
    type Cut = fn(&mut Mesh, [EdgeId; 4]);
    let ways: [(&str, Cut); 4] = [
        ("vertices", |m, _| {
            dissolve_verts(m, &[VertId(4)]);
        }),
        ("faces", |m, _| {
            let fs: Vec<FaceId> = m.faces().collect();
            dissolve_faces(m, &fs);
        }),
        ("edges", |m, es| {
            dissolve_edges(m, &es);
        }),
        ("limited", |m, _| {
            limited_dissolve(m, 0.1);
        }),
    ];
    for (what, cut) in ways {
        let mut m = make();
        let es = [1, 3, 5, 7].map(|a| edge(&m, a));
        cut(&mut m, es);
        m.validate().unwrap();
        assert_eq!(m.num_faces(), 1, "{what}");
        let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
        for f in m.faces() {
            for h in m.face_halfedges(f) {
                let p = m.position(m.from_vertex(h));
                assert_eq!(uv[h.index()], [p[0], p[1]], "{what}");
            }
        }
        if let Some(h) = m.find_halfedge(VertId(0), VertId(1)) {
            assert!(m.is_seam(h.edge()) && m.is_sharp(h.edge()), "{what}");
        } else {
            assert_eq!(what, "limited");
        }
    }
}
