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
    let r = bridge_loops(
        &mut m,
        a,
        b,
        &BridgeOptions {
            cuts: 3,
            twist: 0,
            ..Default::default()
        },
    )
    .unwrap();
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
    let r = bridge_loops(
        &mut m,
        a,
        b,
        &BridgeOptions {
            cuts: 0,
            twist: 2,
            ..Default::default()
        },
    )
    .unwrap();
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
        let r = bridge_faces(
            &mut m,
            &fs,
            &BridgeOptions {
                cuts,
                twist: 0,
                ..Default::default()
            },
        )
        .unwrap();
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
    // Merging outlines of different lengths.
    let one_bottom = fs
        .iter()
        .copied()
        .find(|&f| m.face_normal(f)[2] < 0.0)
        .unwrap();
    let mut uneven = top.clone();
    uneven.push(one_bottom);
    let weld = BridgeOptions {
        merge: Some(0.5),
        ..Default::default()
    };
    let e = bridge_faces(&mut m, &uneven, &weld);
    assert!(matches!(
        e,
        Err(BridgeError::MergeCounts(8, 4) | BridgeError::MergeCounts(4, 8))
    ));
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
    let r = bridge_loops(
        &mut m,
        a,
        b,
        &BridgeOptions {
            cuts: 1,
            twist: 0,
            ..Default::default()
        },
    )
    .unwrap();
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

/// Two open pipe ends of `n` corners (radius 1) as strips of quads: one
/// going up to y = 0, one starting at `to` and going on along `dir` (unit,
/// in the XY plane), its cross-section turned with it.
fn two_pipes(na: u32, nb: u32, to: [f32; 2], dir: [f32; 2]) -> Mesh {
    let mut pos = Vec::new();
    let mut fs = Vec::new();
    let mut pipe = |n: u32, o: [f32; 2], d: [f32; 2], from: f32, up: f32| {
        let base = pos.len() as u32;
        for ring in 0..2 {
            let s = from + ring as f32 * up;
            for i in 0..n {
                let a = i as f64 / n as f64 * std::f64::consts::TAU;
                let (c, z) = (libm::cos(a) as f32, libm::sin(a) as f32);
                // Across the pipe: (d.y, -d.x).
                pos.push([o[0] + d[0] * s + d[1] * c, o[1] + d[1] * s - d[0] * c, z]);
            }
        }
        for i in 0..n {
            let j = (i + 1) % n;
            fs.push(vec![base + j, base + i, base + n + i, base + n + j]);
        }
    };
    pipe(na, [0.0, 0.0], [0.0, 1.0], -1.0, 1.0);
    pipe(nb, to, dir, 0.0, 1.0);
    Mesh::from_polygons(&pos, &fs).unwrap()
}

/// The loops at y = 0 (pipe one's end) and at the second pipe's start.
fn facing_loops(m: &Mesh, na: u32) -> (HalfEdgeId, HalfEdgeId) {
    let at = |v: u32| {
        m.boundary_loops()
            .into_iter()
            .find(|l| l.iter().any(|&h| m.from_vertex(h) == VertId(v)))
            .unwrap()[0]
    };
    (at(na), at(2 * na))
}

#[test]
fn path_makes_circular_elbows() {
    // From going up at the origin to going along +X at (3, 3): a quarter
    // circle about (3, 0) for the axis; every pipe corner runs on its own
    // circle about the same axis.
    let mut m = two_pipes(16, 16, [3.0, 3.0], [1.0, 0.0]);
    let (a, b) = facing_loops(&m, 16);
    let o = BridgeOptions {
        cuts: 7,
        curve: BridgeCurve::Path,
        ..Default::default()
    };
    let r = bridge_loops(&mut m, a, b, &o).unwrap();
    m.validate().unwrap();
    assert_eq!(r.new_vertices.len(), 7 * 16);
    let mut worst = 0.0f32;
    for (i, &v) in r.new_vertices.iter().enumerate() {
        let p = m.position(v);
        let rad = ((p[0] - 3.0).powi(2) + p[1].powi(2)).sqrt();
        // The column's own radius, from where it starts on loop A.
        let z = p[2];
        let half = (1.0 - z * z).max(0.0).sqrt();
        let want = [3.0 - half, 3.0 + half]
            .into_iter()
            .min_by(|x, y| (x - rad).abs().total_cmp(&(y - rad).abs()))
            .unwrap();
        worst = worst.max((rad - want).abs());
        assert!(i < 16 || p[1] > 0.0);
    }
    assert!(worst < 2e-3, "off the circle by {worst}");
    // Surface tangents on pipes give the same elbow.
    let mut s = two_pipes(16, 16, [3.0, 3.0], [1.0, 0.0]);
    let (a, b) = facing_loops(&s, 16);
    let o2 = BridgeOptions {
        curve: BridgeCurve::Surface,
        ..o
    };
    let r2 = bridge_loops(&mut s, a, b, &o2).unwrap();
    for (x, y) in r.new_vertices.iter().zip(&r2.new_vertices) {
        let d = length(sub(m.position(*x), s.position(*y)));
        assert!(d < 1e-3, "{d}");
    }
    // Straight pipes: straight lines; smoothness 0 too.
    let mut m = two_pipes(8, 8, [0.0, 2.0], [0.0, 1.0]);
    let (a, b) = facing_loops(&m, 8);
    let r = bridge_loops(&mut m, a, b, &BridgeOptions { cuts: 1, ..o }).unwrap();
    for &v in &r.new_vertices {
        let p = m.position(v);
        assert!((p[1] - 1.0).abs() < 1e-5 && (p[0].hypot(p[2]) - 1.0).abs() < 1e-5);
    }
}

/// Measured on Blender 5.0.1: rings of radius 1 grow by the profile factor
/// in the middle, by the falloff of the tent in between.
#[test]
fn profile_scales_the_rings() {
    for (shape, quarter) in [
        (Falloff::Smooth, 0.5),
        (Falloff::Sphere, 0.866_025_4),
        (Falloff::Root, std::f32::consts::FRAC_1_SQRT_2),
        (Falloff::InverseSquare, 0.75),
        (Falloff::Sharp, 0.25),
        (Falloff::Linear, 0.5),
    ] {
        let mut m = two_pipes(8, 8, [0.0, 2.0], [0.0, 1.0]);
        let (a, b) = facing_loops(&m, 8);
        let o = BridgeOptions {
            cuts: 3,
            profile: 0.4,
            profile_shape: shape,
            ..Default::default()
        };
        let r = bridge_loops(&mut m, a, b, &o).unwrap();
        for (ring, want) in r.new_vertices.chunks(8).zip([quarter, 1.0, quarter]) {
            for &v in ring {
                let p = m.position(v);
                let rad = p[0].hypot(p[2]);
                assert!((rad - 1.0 - 0.4 * want).abs() < 1e-5, "{shape:?}: {rad}");
            }
        }
    }
}

#[test]
fn unequal_loops_take_cuts() {
    let mut m = two_pipes(12, 8, [0.0, 2.0], [0.0, 1.0]);
    let (a, b) = facing_loops(&m, 12);
    let o = BridgeOptions {
        cuts: 2,
        ..Default::default()
    };
    let r = bridge_loops(&mut m, a, b, &o).unwrap();
    m.validate().unwrap();
    assert_eq!((r.faces.len(), r.new_vertices.len()), (60, 40));
    assert_eq!(m.boundary_loops().len(), 2);
    assert_eq!(m.euler_characteristic(), 0);
}

/// Two strips of quads, `na` and `nb` edges long, facing each other across
/// a gap of 2 in Y.
fn strips(na: u32, nb: u32) -> Mesh {
    let mut pos = Vec::new();
    let mut fs = Vec::new();
    for (n, y) in [(na, 0.0), (nb, 3.0)] {
        let base = pos.len() as u32;
        for j in 0..2 {
            for i in 0..=n {
                pos.push([4.0 * i as f32 / n as f32, y + j as f32, 0.0]);
            }
        }
        for i in 0..n {
            fs.push(vec![
                base + i,
                base + i + 1,
                base + n + 2 + i,
                base + n + 1 + i,
            ]);
        }
    }
    Mesh::from_polygons(&pos, &fs).unwrap()
}

/// The boundary half-edges with both ends at height `y`, in loop order.
fn chain_at(m: &Mesh, y: f32) -> Vec<HalfEdgeId> {
    let on =
        |h: HalfEdgeId| m.position(m.from_vertex(h))[1] == y && m.position(m.to_vertex(h))[1] == y;
    for l in m.boundary_loops() {
        let n = l.len();
        if let Some(s) = (0..n).find(|&i| on(l[i]) && !on(l[(i + n - 1) % n])) {
            return (0..n)
                .map(|k| l[(s + k) % n])
                .take_while(|&h| on(h))
                .collect();
        }
    }
    panic!("no chain at {y}");
}

/// Face counts measured on Blender 5.0.1.
#[test]
fn open_chains() {
    for (na, nb, cuts, faces, verts) in [
        (4, 4, 0, 4, 0),
        (4, 2, 0, 6, 0),
        (4, 2, 2, 18, 14),
        (4, 4, 1, 8, 5),
    ] {
        let mut m = strips(na, nb);
        let (a, b) = (chain_at(&m, 1.0), chain_at(&m, 3.0));
        assert_eq!((a.len(), b.len()), (na as usize, nb as usize));
        let o = BridgeOptions {
            cuts,
            ..Default::default()
        };
        let r = bridge_chains(&mut m, &a, &b, &o).unwrap();
        m.validate().unwrap();
        assert_eq!(
            (r.faces.len(), r.new_vertices.len()),
            (faces, verts),
            "{na}-{nb}, {cuts}"
        );
        assert_eq!(m.boundary_loops().len(), 1);
        for &f in &r.faces {
            assert!(m.face_normal(f)[2] > 0.99);
        }
        let area: f32 = m.faces().map(|f| m.face_area(f)).sum();
        assert!((area - 16.0).abs() < 1e-4, "{area}");
    }
    // The two ends of one strip make a ring.
    let mut m = Mesh::grid(6, 1, 6.0, 1.0);
    let v = |m: &Mesh, x: f32| -> Vec<HalfEdgeId> {
        m.halfedges()
            .filter(|&h| {
                m.is_boundary_halfedge(h)
                    && m.position(m.from_vertex(h))[0] == x
                    && m.position(m.to_vertex(h))[0] == x
            })
            .collect()
    };
    let (a, b) = (v(&m, -3.0), v(&m, 3.0));
    bridge_chains(&mut m, &a, &b, &BridgeOptions::default()).unwrap();
    m.validate().unwrap();
    assert_eq!((m.num_faces(), m.boundary_loops().len()), (7, 2));
    // Refusals.
    let m0 = strips(4, 4);
    let (a, b) = (chain_at(&m0, 1.0), chain_at(&m0, 3.0));
    let mut m = m0.clone();
    let d = BridgeOptions::default();
    assert_eq!(
        bridge_chains(&mut m, &a, &[], &d),
        Err(BridgeError::NotBoundary)
    );
    assert_eq!(
        bridge_chains(&mut m, &a, &a, &d),
        Err(BridgeError::Topology)
    );
    let gap = [a[0], a[2]];
    assert_eq!(bridge_chains(&mut m, &gap, &b, &d), Err(BridgeError::Chain));
    let inner = [a[0].twin()];
    assert_eq!(
        bridge_chains(&mut m, &inner, &b, &d),
        Err(BridgeError::NotBoundary)
    );
    let nan = BridgeOptions {
        profile: f32::NAN,
        ..d
    };
    assert_eq!(
        bridge_chains(&mut m, &a, &b, &nan),
        Err(BridgeError::NotFinite)
    );
    assert_eq!(m, m0);
}

#[test]
fn merge_welds_loops_and_chains() {
    let mut m = two_pipes(8, 8, [0.0, 2.0], [0.0, 1.0]);
    let (a, b) = facing_loops(&m, 8);
    let o = BridgeOptions {
        merge: Some(0.25),
        ..Default::default()
    };
    // A seam down the second pipe stays.
    let s = m.find_halfedge(VertId(16), VertId(24)).unwrap().edge();
    m.set_seam(s, true);
    let r = bridge_loops(&mut m, a, b, &o).unwrap();
    m.validate().unwrap();
    // Measured on Blender 5.0.1: 24 vertices, 40 edges, 16 faces.
    assert_eq!(
        (m.num_vertices(), m.num_edges(), m.num_faces()),
        (24, 40, 16)
    );
    assert_eq!((r.merged, r.faces.len()), (8, 0));
    assert_eq!(m.boundary_loops().len(), 2);
    let seams: Vec<crate::EdgeId> = m.edges().filter(|&e| m.is_seam(e)).collect();
    assert_eq!(seams.len(), 1);
    let ys: Vec<f32> = m.vertices().map(|v| m.position(v)[1]).collect();
    assert_eq!(ys.iter().filter(|y| (**y - 0.5).abs() < 1e-6).count(), 8);
    let mut m = strips(4, 4);
    let (a, b) = (chain_at(&m, 1.0), chain_at(&m, 3.0));
    let r = bridge_chains(
        &mut m,
        &a,
        &b,
        &BridgeOptions {
            merge: Some(0.5),
            ..o
        },
    )
    .unwrap();
    m.validate().unwrap();
    assert_eq!((r.merged, m.num_vertices(), m.num_faces()), (5, 15, 8));
    assert_eq!(m.boundary_loops().len(), 1);
    let mut m = strips(4, 2);
    let m0 = m.clone();
    let (a, b) = (chain_at(&m, 1.0), chain_at(&m, 3.0));
    assert_eq!(
        bridge_chains(&mut m, &a, &b, &o),
        Err(BridgeError::MergeCounts(5, 3))
    );
    assert_eq!(m, m0);
    // Two far sides of a sheet weld into a ring of faces.
    let mut g = Mesh::grid(4, 3, 4.0, 3.0);
    let row = |m: &Mesh, x: f32| -> Vec<HalfEdgeId> {
        m.halfedges()
            .filter(|&h| {
                m.is_boundary_halfedge(h)
                    && [m.from_vertex(h), m.to_vertex(h)]
                        .iter()
                        .all(|&v| m.position(v)[0] == x)
            })
            .take(1)
            .collect()
    };
    let (a, b) = (row(&g, -2.0), row(&g, 2.0));
    bridge_chains(&mut g, &a, &b, &o).unwrap();
    g.validate().unwrap();
}

/// UVs across a cut, curved band run straight from side to side.
#[test]
fn band_corners_with_cuts_and_unequal_counts() {
    let mut m = strips(4, 2);
    let uv: Vec<[f32; 2]> = (0..m.halfedge_slots() as u32)
        .map(|h| {
            let p = m.position(m.from_vertex(HalfEdgeId(h)));
            [p[0], p[1]]
        })
        .collect();
    m.set_attr(AttrDomain::Corner, UV0, crate::AttrData::Vec2(uv))
        .unwrap();
    let (a, b) = (chain_at(&m, 1.0), chain_at(&m, 3.0));
    let o = BridgeOptions {
        cuts: 3,
        ..Default::default()
    };
    bridge_chains(&mut m, &a, &b, &o).unwrap();
    let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            let p = m.position(m.from_vertex(h));
            let u = uv[h.index()];
            assert!(
                (p[0] - u[0]).abs() < 1e-5 && (p[1] - u[1]).abs() < 1e-5,
                "{p:?} {u:?}"
            );
        }
    }
}
