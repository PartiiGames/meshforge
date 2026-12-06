use super::*;
use crate::attr::{AttrDomain, UV0};

/// A UV sphere with the faces whose centroid has |y| < band removed (two
/// open loops of `seg` vertices).
fn banded(seg: u32, rings: u32, band: f32) -> Mesh {
    let mut m = Mesh::uv_sphere(1.0, seg, rings);
    let cut: Vec<FaceId> = m
        .faces()
        .filter(|&f| m.face_centroid(f)[1].abs() < band)
        .collect();
    for f in cut {
        m.delete_face(f, true).unwrap();
    }
    m
}

fn two_loops(m: &Mesh) -> (HalfEdgeId, HalfEdgeId) {
    let l = m.boundary_loops();
    assert_eq!(l.len(), 2);
    (l[0][0], l[1][0])
}

#[test]
fn bridging_a_cut_sphere_closes_it() {
    let mut m = banded(16, 8, 0.3);
    let f0 = m.num_faces();
    let (a, b) = two_loops(&m);
    let r = bridge_loops(&mut m, a, b, &BridgeOptions::default()).unwrap();
    m.validate().unwrap();
    assert_eq!(r.faces.len(), 16);
    assert_eq!(m.num_faces(), f0 + 16);
    assert!(m.boundary_loops().is_empty());
    assert_eq!(m.euler_characteristic(), 2);
    // Band faces point outwards like the sphere.
    for &f in &r.faces {
        let c = m.face_centroid(f);
        let n = m.face_normal(f);
        assert!(crate::math::dot(c, n) > 0.0);
    }
}

#[test]
fn cuts_add_rings() {
    let mut m = banded(12, 8, 0.3);
    let (a, b) = two_loops(&m);
    let r = bridge_loops(&mut m, a, b, &BridgeOptions { cuts: 3, twist: 0 }).unwrap();
    m.validate().unwrap();
    assert_eq!(r.faces.len(), 12 * 4);
    assert_eq!(r.new_vertices.len(), 12 * 3);
    assert!(m.boundary_loops().is_empty());
    assert!(m.attr(AttrDomain::Corner, UV0).is_some());
}

#[test]
fn unequal_loops_zip_with_triangles() {
    // A 12-gon ring above an 8-gon ring: two open discs' rims.
    let mut pts: Vec<[f32; 3]> = Vec::new();
    for i in 0..12 {
        let t = i as f32 / 12.0 * std::f32::consts::TAU;
        pts.push([t.cos(), 1.0, t.sin()]);
    }
    for i in 0..8 {
        let t = i as f32 / 8.0 * std::f32::consts::TAU;
        pts.push([t.cos(), 0.0, t.sin()]);
    }
    let top: Vec<u32> = (0..12).collect();
    let bottom: Vec<u32> = (12..20).rev().collect();
    let mut m = Mesh::from_polygons(&pts, &[top, bottom]).unwrap();
    let (a, b) = two_loops(&m);
    let r = bridge_loops(&mut m, a, b, &BridgeOptions::default()).unwrap();
    m.validate().unwrap();
    assert_eq!(r.faces.len(), 20);
    assert!(m.boundary_loops().is_empty());
    let e = bridge_loops(&mut m.clone(), a, b, &BridgeOptions { cuts: 1, twist: 0 });
    assert!(e.is_err());
}

#[test]
fn twist_rotates_pairing_and_errors_leave_mesh() {
    let mut m = banded(16, 8, 0.3);
    let (a, b) = two_loops(&m);
    let before = m.clone();
    assert_eq!(
        bridge_loops(&mut m, a, a, &BridgeOptions::default()),
        Err(BridgeError::SameLoop)
    );
    let inner = m.halfedges().find(|&h| !m.is_boundary_halfedge(h)).unwrap();
    assert_eq!(
        bridge_loops(&mut m, inner, b, &BridgeOptions::default()),
        Err(BridgeError::NotBoundary)
    );
    assert_eq!(m, before);
    let r = bridge_loops(&mut m, a, b, &BridgeOptions { cuts: 0, twist: 2 }).unwrap();
    m.validate().unwrap();
    assert_eq!(r.faces.len(), 16);
}
