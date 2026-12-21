use super::*;
use crate::attr::{AttrDomain, UV0};

fn shifted(mut m: Mesh, dx: f32) -> Mesh {
    for p in m.positions_mut() {
        p[0] += dx;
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

#[test]
fn offset_cube_becomes_symmetric_and_closed() {
    for (keep_positive, half, vol) in [(false, 0.7f32, 5.6f64), (true, 1.3, 10.4)] {
        let mut m = shifted(Mesh::cube(2.0), 0.3);
        let r = symmetrize(
            &mut m,
            &SymmetrizeOptions {
                keep_positive,
                ..Default::default()
            },
        );
        m.validate().unwrap();
        assert_eq!((m.num_vertices(), m.num_faces()), (12, 10), "{keep_positive}");
        assert!(m.boundary_loops().is_empty());
        assert_eq!(m.euler_characteristic(), 2);
        assert_eq!(r.cut_faces, 4);
        assert_eq!(r.multi_crossing_faces, 0);
        assert_eq!(r.merged_vertices, 4);
        let b = m.bounding_box().unwrap();
        assert!((b.min[0] + half).abs() < 1e-6 && (b.max[0] - half).abs() < 1e-6, "{b:?}");
        assert!((volume(&m) - vol).abs() < 1e-4, "{}", volume(&m));
        // Symmetric: every vertex has its reflection.
        for v in m.vertices() {
            let p = m.position(v);
            assert!(m.vertices().any(|w| {
                let q = m.position(w);
                q[0] == -p[0] && q[1] == p[1] && q[2] == p[2]
            }));
        }
    }
}

#[test]
fn sphere_stays_closed_on_other_axes() {
    for axis in [Axis::Y, Axis::Z] {
        let mut m = Mesh::uv_sphere(1.0, 24, 12);
        for p in m.positions_mut() {
            p[axis.index()] += 0.11;
        }
        symmetrize(
            &mut m,
            &SymmetrizeOptions {
                axis,
                ..Default::default()
            },
        );
        m.validate().unwrap();
        assert!(m.boundary_loops().is_empty(), "{axis:?}");
        assert_eq!(m.euler_characteristic(), 2);
        assert_eq!(m.shells().len(), 1);
        assert!(volume(&m) > 0.0);
    }
}

#[test]
fn cut_corners_interpolate_uvs_and_open_sheets_weld() {
    // Grid in XY, x from -0.75 to 1.25: vertices at x -0.75, 0.25, 1.25,
    // u 0, 0.5, 1. Keep -x: the plane cuts the first column at t = 0.75.
    let mut m = shifted(Mesh::grid(2, 1, 2.0, 1.0), 0.25);
    let r = symmetrize(&mut m, &SymmetrizeOptions::default());
    m.validate().unwrap();
    assert_eq!((m.num_vertices(), m.num_faces()), (6, 2));
    assert_eq!(r.merged_vertices, 2);
    assert_eq!(m.boundary_loops().len(), 1);
    let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    let mut seen = 0;
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            if m.position(m.from_vertex(h))[0] == 0.0 {
                assert!((uv[h.index()][0] - 0.375).abs() < 1e-6, "{:?}", uv[h.index()]);
                seen += 1;
            }
        }
    }
    assert_eq!(seen, 4);
    // The mirrored face faces the same way (+Z) as the kept one.
    for f in m.faces() {
        assert!(m.face_normal(f)[2] > 0.99);
    }
}

#[test]
fn snapping_drops_far_and_in_plane_faces_and_is_deterministic() {
    // Vertices within merge_distance of the plane are snapped onto it.
    let mut m = shifted(Mesh::cube(2.0), 1.0 + 5e-5);
    let a = {
        let mut c = m.clone();
        symmetrize(&mut c, &SymmetrizeOptions::default());
        c
    };
    // Everything is on the +x side, the -x face sits on the plane: nothing
    // is left on the kept (-x) side.
    assert_eq!(a.num_faces(), 0);
    let r = symmetrize(
        &mut m,
        &SymmetrizeOptions {
            keep_positive: true,
            ..Default::default()
        },
    );
    m.validate().unwrap();
    // The in-plane face is dropped; the four side faces weld to their
    // mirrors along the plane.
    assert_eq!(r.cut_faces, 0);
    assert_eq!(m.num_faces(), 10);
    assert!(m.boundary_loops().is_empty());
    let mut again = shifted(Mesh::cube(2.0), 1.0 + 5e-5);
    symmetrize(
        &mut again,
        &SymmetrizeOptions {
            keep_positive: true,
            ..Default::default()
        },
    );
    assert_eq!(again, m);
    // Maps: face 1 (+x face) kept.
    assert!(r.face_map.iter().filter(|f| f.is_some()).count() == 5);
}
