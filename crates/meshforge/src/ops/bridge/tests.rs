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

/// A Catmull-Clark cube (`levels` 2: 4 x 4 quads a side) and the centre
/// 2 x 2 faces of its +Z and -Z sides.
fn cube_with_patches() -> (Mesh, Vec<FaceId>) {
    let mut m = Mesh::cube(2.0);
    crate::ops::subdivide_catmull_clark(&mut m, 2);
    let fs: Vec<FaceId> = m
        .faces()
        .filter(|&f| {
            let (c, n) = (m.face_centroid(f), m.face_normal(f));
            n[2].abs() > 0.9 && c[0].abs() < 0.35 && c[1].abs() < 0.35
        })
        .collect();
    assert_eq!(fs.len(), 8, "centre patches");
    (m, fs)
}

#[test]
fn bridging_two_patches_makes_a_tunnel() {
    for cuts in [0, 2] {
        let (mut m, fs) = cube_with_patches();
        let f0 = m.num_faces();
        let r = bridge_faces(&mut m, &fs, &BridgeOptions { cuts, twist: 0 }).unwrap();
        m.validate().unwrap();
        assert_eq!(r.removed_faces, 8);
        assert_eq!(r.faces.len(), 8 * (cuts as usize + 1));
        assert_eq!(m.num_faces(), f0 - 8 + r.faces.len());
        assert!(m.boundary_loops().is_empty(), "closed");
        // A box with a hole through it: genus 1.
        assert_eq!(m.euler_characteristic(), 0);
        // The tunnel's faces point into the hole (away from the outside):
        // towards the Z axis.
        for &f in &r.faces {
            let (c, n) = (m.face_centroid(f), m.face_normal(f));
            assert!(
                c[0] * n[0] + c[1] * n[1] < 0.0,
                "tunnel wall faces the axis"
            );
        }
    }
}

#[test]
fn bridge_faces_refuses_bad_regions_unchanged() {
    let (m0, fs) = cube_with_patches();
    // One region.
    let mut m = m0.clone();
    let top: Vec<FaceId> = fs
        .iter()
        .copied()
        .filter(|&f| m.face_normal(f)[2] > 0.0)
        .collect();
    assert_eq!(
        bridge_faces(&mut m, &top, &BridgeOptions::default()),
        Err(BridgeError::Regions(1))
    );
    // Three regions.
    let mut more = fs.clone();
    more.push(m.faces().find(|&f| m.face_normal(f)[0] > 0.9).unwrap());
    assert_eq!(
        bridge_faces(&mut m, &more, &BridgeOptions::default()),
        Err(BridgeError::Regions(3))
    );
    // A ring (outline of two loops): the faces around the top patch.
    let patch_v: Vec<VertId> = top.iter().flat_map(|&f| m.face_vertices(f)).collect();
    let ring: Vec<FaceId> = m
        .faces()
        .filter(|&f| !top.contains(&f) && m.face_vertices(f).any(|v| patch_v.contains(&v)))
        .chain(fs.iter().copied().filter(|&f| m.face_normal(f)[2] < 0.0))
        .collect();
    assert_eq!(
        bridge_faces(&mut m, &ring, &BridgeOptions::default()),
        Err(BridgeError::Outline)
    );
    // Cuts with outlines of different lengths.
    let one_bottom = fs
        .iter()
        .copied()
        .find(|&f| m.face_normal(f)[2] < 0.0)
        .unwrap();
    let mut uneven = top.clone();
    uneven.push(one_bottom);
    assert_eq!(
        bridge_faces(&mut m, &uneven, &BridgeOptions { cuts: 1, twist: 0 }),
        Err(BridgeError::Cuts)
    );
    assert_eq!(
        m.num_faces(),
        m0.num_faces(),
        "refusals leave the mesh as it was"
    );
    // A patch at an open boundary.
    let mut g = Mesh::grid(4, 4, 1.0, 1.0);
    let edge: Vec<FaceId> = vec![FaceId::new(0), FaceId::new(10)];
    assert_eq!(
        bridge_faces(&mut g, &edge, &BridgeOptions::default()),
        Err(BridgeError::Outline)
    );
}

#[test]
fn band_corners_take_the_neighbours_uvs() {
    let mut m = banded(16, 8, 0.3);
    let (a, b) = two_loops(&m);
    let f_old = m.face_slots() as u32;
    let r = bridge_loops(&mut m, a, b, &BridgeOptions { cuts: 1, twist: 0 }).unwrap();
    let uv = |m: &Mesh, h: HalfEdgeId| match m.attr(AttrDomain::Corner, UV0).unwrap() {
        crate::attr::AttrData::Vec2(v) => v[h.index()],
        _ => unreachable!(),
    };
    let mut on_loop = 0;
    for &f in &r.faces {
        for h in m.face_halfedges(f) {
            let got = uv(&m, h);
            assert!(got.iter().all(|x| x.is_finite()));
            let t = h.twin();
            if m.face(t).is_some_and(|g| g.raw() < f_old) {
                // A loop edge: both ends match the old face across it
                // (also on the UV seam).
                assert_eq!(got, uv(&m, m.next(t)));
                assert_eq!(uv(&m, m.next(h)), uv(&m, t));
                on_loop += 1;
            } else if !m.face(m.prev(h).twin()).is_some_and(|g| g.raw() < f_old) {
                // A cut-ring corner: between the two rings' v.
                assert!(got[1] > 0.0 && got[1] < 1.0, "{got:?}");
            }
        }
    }
    assert_eq!(on_loop, 32);
    // No band face spans the seam: its u range stays small.
    for &f in &r.faces {
        let us: Vec<f32> = m.face_halfedges(f).map(|h| uv(&m, h)[0]).collect();
        let (lo, hi) = us
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), &u| (l.min(u), h.max(u)));
        assert!(hi - lo < 0.2, "band face across the seam: {us:?}");
    }
}
