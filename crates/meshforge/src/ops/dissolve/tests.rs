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
