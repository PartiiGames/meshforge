//! Bevel unit tests. Reference counts were produced by running Blender
//! 5.0.1's bevel headless on identically built inputs (offset mode, profile
//! 0.5, clamp on); only the resulting element counts are compared.

use super::*;
use crate::attr::{AttrDomain, UV0};
use crate::math::{add, dot, length, normalize, scale, sub};
use crate::{Influence, SkinWeights};

fn all_edges(m: &Mesh) -> Vec<EdgeId> {
    m.edges().collect()
}

fn counts(m: &Mesh) -> (usize, usize, usize) {
    (m.num_vertices(), m.num_edges(), m.num_faces())
}

fn edge(m: &Mesh, a: u32, b: u32) -> EdgeId {
    m.find_halfedge(VertId(a), VertId(b)).expect("edge").edge()
}

fn opts() -> BevelOptions {
    BevelOptions::default()
}

/// Every face of a convex closed mesh faces away from `c` and has area.
fn outward(m: &Mesh, c: [f32; 3]) {
    for f in m.faces() {
        let n = m.face_newell(f);
        assert!(length(n) > 1e-9, "degenerate face {f:?}");
        assert!(
            dot(n, sub(m.face_centroid(f), c)) > 0.0,
            "face {f:?} flipped"
        );
    }
}

fn grid4() -> Mesh {
    Mesh::grid(4, 4, 4.0, 4.0)
}

/// Unit box on a 3x3 plane (the centre quad replaced by the box walls).
fn box_on_plane() -> Mesh {
    let w = 4u32;
    let mut p: Vec<[f32; 3]> = Vec::new();
    for j in 0..w {
        for i in 0..w {
            p.push([-1.5 + i as f32, -1.5 + j as f32, 0.0]);
        }
    }
    let mut f: Vec<Vec<u32>> = Vec::new();
    for j in 0..3 {
        for i in 0..3 {
            if (i, j) != (1, 1) {
                f.push(vec![
                    j * w + i,
                    j * w + i + 1,
                    (j + 1) * w + i + 1,
                    (j + 1) * w + i,
                ]);
            }
        }
    }
    let (a, b, c, d) = (5u32, 6, 10, 9);
    let t = p.len() as u32;
    for k in [a, b, c, d] {
        let q = p[k as usize];
        p.push([q[0], q[1], 1.0]);
    }
    f.extend([
        vec![a, b, t + 1, t],
        vec![b, c, t + 2, t + 1],
        vec![c, d, t + 3, t + 2],
        vec![d, a, t, t + 3],
        vec![t, t + 1, t + 2, t + 3],
    ]);
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
fn cube_all_edges_matches_reference_counts() {
    for (seg, v, e, f) in [
        (1, 24, 48, 26),
        (2, 56, 108, 54),
        (3, 96, 192, 98),
        (4, 152, 300, 150),
        (5, 216, 432, 218),
    ] {
        let mut m = Mesh::cube(2.0);
        let edges = all_edges(&m);
        let r = bevel_edges(&mut m, &edges, 0.2, seg, 0.5, &opts()).unwrap();
        m.validate().unwrap();
        assert_eq!(counts(&m), (v, e, f), "segments {seg}");
        assert_eq!(m.boundary_loops().len(), 0);
        assert_eq!(m.euler_characteristic(), 2);
        assert_eq!(r.bevelled_edges, 12);
        assert_eq!(r.clamp_factor, 1.0);
        assert_eq!(r.deleted_vertices.len(), 8);
        assert_eq!(r.modified_faces.len(), 6);
        assert_eq!(r.new_faces.len(), f - 6);
        assert!(predict_bevel_edge_faces(6, 12, seg) >= f);
        outward(&m, [0.0; 3]);
        // Original faces keep their ids and orientation.
        assert!(m.face_normal(FaceId(3))[1] > 0.999);
    }
}

#[test]
fn cube_corner_is_a_sphere_octant() {
    let mut m = Mesh::cube(2.0);
    let edges = all_edges(&m);
    let r = bevel_edges(&mut m, &edges, 0.2, 4, 0.5, &opts()).unwrap();
    // Every new vertex near the (+,+,+) corner lies on the sphere of radius
    // 0.2 around (0.8, 0.8, 0.8) or on the cube faces.
    let o = [0.8f32; 3];
    let mut on_sphere = 0;
    for v in &r.new_vertices {
        let p = m.position(*v);
        if p.iter().all(|&x| x > 0.79) {
            let d = length(sub(p, o));
            assert!((d - 0.2).abs() < 1e-4, "{p:?} at {d}");
            on_sphere += 1;
        }
    }
    // 3 nodes + 9 profile points + 7 patch points.
    assert_eq!(on_sphere, 19);
}

/// Positions of a cube corner's patch for `seg` segments (radius 0.2 around
/// (0.8, 0.8, 0.8)), checked against the rounded surface; returns the
/// largest angle between the normals of two adjacent faces near the corner.
fn cube_corner_patch(seg: u32) -> f32 {
    let mut m = Mesh::cube(2.0);
    let edges = all_edges(&m);
    let r = bevel_edges(&mut m, &edges, 0.2, seg, 0.5, &opts()).unwrap();
    m.validate().unwrap();
    assert!(m.boundary_loops().is_empty(), "seg {seg}: not closed");
    outward(&m, [0.0; 3]);
    let o = [0.8f32; 3];
    let near = |p: [f32; 3]| p.iter().all(|&x| x > 0.79);
    // Every new vertex at the corner lies on the sphere: 3 nodes, 3 (seg - 1)
    // profile points, then the patch interior.
    let mut on_sphere = 0;
    for v in &r.new_vertices {
        let p = m.position(*v);
        if near(p) {
            let d = length(sub(p, o));
            assert!((d - 0.2).abs() < 1e-4, "seg {seg}: {p:?} at {d}");
            on_sphere += 1;
        }
    }
    let s = seg as usize;
    let interior: usize = (1..=s / 2)
        .map(|r| if s == 2 * r { 1 } else { 3 * (s - 2 * r) })
        .sum();
    assert_eq!(on_sphere, 3 + 3 * (s - 1) + interior, "seg {seg}");
    // Harmonic patch: every interior vertex points along the mean of its
    // neighbours (seen from the sphere's centre).
    for v in &r.new_vertices {
        let p = m.position(*v);
        let on_side = p.iter().filter(|&&x| (x - 0.8).abs() < 1e-4).count() > 0;
        if !near(p) || on_side {
            continue;
        }
        let mut acc = [0.0; 3];
        for w in m.vertex_neighbors(*v) {
            acc = add(acc, sub(m.position(w), o));
        }
        let c = dot(normalize(acc), normalize(sub(p, o)));
        assert!(c > 1.0 - 1e-6, "seg {seg}: {p:?} not harmonic ({c})");
    }
    // Crease: the largest dihedral angle near the corner.
    let mut worst = 0.0f32;
    for e in m.edges() {
        let h = e.halfedge(0);
        let (Some(f0), Some(f1)) = (m.face(h), m.face(h.twin())) else {
            continue;
        };
        if !near(m.position(m.from_vertex(h))) || !near(m.position(m.to_vertex(h))) {
            continue;
        }
        let c = dot(m.face_normal(f0), m.face_normal(f1)).clamp(-1.0, 1.0);
        worst = worst.max(c.acos().to_degrees());
    }
    worst
}

#[test]
fn cube_corner_patch_on_sphere_without_crease() {
    // Profile steps are 90 / seg degrees apart; the patch's faces may meet at
    // no sharper angle than that (+ 6 %). seg 1 is one flat triangle.
    for seg in [1u32, 2, 3, 5] {
        let worst = cube_corner_patch(seg);
        let step = 90.0 / seg as f32;
        let bound = if seg == 1 { 90.0 } else { 1.06 * step };
        assert!(worst <= bound, "seg {seg}: crease {worst} > {bound}");
    }
}

#[test]
fn single_cube_edge() {
    for (seg, v, e, f) in [(1, 10, 15, 7), (2, 12, 18, 8), (3, 14, 21, 9)] {
        let mut m = Mesh::cube(2.0);
        let e0 = edge(&m, 0, 2);
        bevel_edges(&mut m, &[e0], 0.2, seg, 0.5, &opts()).unwrap();
        m.validate().unwrap();
        assert_eq!(counts(&m), (v, e, f), "segments {seg}");
        outward(&m, [0.0; 3]);
    }
}

#[test]
fn vertex_bevel_cube() {
    for (seg, v, e, f) in [(1, 24, 36, 14), (2, 56, 84, 30), (3, 96, 156, 62)] {
        let mut m = Mesh::cube(2.0);
        let vs: Vec<VertId> = m.vertices().collect();
        let r = bevel_vertices(&mut m, &vs, 0.3, seg, 0.5, &opts()).unwrap();
        m.validate().unwrap();
        assert_eq!(counts(&m), (v, e, f), "segments {seg}");
        assert_eq!(r.deleted_vertices.len(), 8);
        outward(&m, [0.0; 3]);
        assert!(predict_bevel_vertex_faces(6, 8, 24, seg) >= f);
    }
}

#[test]
fn cylinder_rims_by_angle() {
    for (seg, v, e, f) in [(1, 64, 112, 50), (2, 96, 176, 82), (3, 128, 240, 114)] {
        let mut m = Mesh::cylinder(1.0, 2.0, 16, true);
        let edges = edges_by_angle(&m, 30.0);
        assert_eq!(edges.len(), 32);
        bevel_edges(&mut m, &edges, 0.1, seg, 0.5, &opts()).unwrap();
        m.validate().unwrap();
        assert_eq!(counts(&m), (v, e, f), "segments {seg}");
        outward(&m, [0.0; 3]);
    }
}

#[test]
fn grid_paths() {
    // Terminal edge between two valence-4 vertices: triangle fans.
    for (seg, v, e, f) in [(1, 29, 47, 19), (2, 31, 52, 22)] {
        let mut m = grid4();
        let e0 = edge(&m, 12, 13);
        bevel_edges(&mut m, &[e0], 0.1, seg, 0.5, &opts()).unwrap();
        m.validate().unwrap();
        assert_eq!(counts(&m), (v, e, f), "terminal, segments {seg}");
    }
    // L-shaped path: the outer corner's offset lines meet in one point.
    for (seg, v, e, f) in [(1, 30, 49, 20), (3, 36, 63, 28)] {
        let mut m = grid4();
        let es = [edge(&m, 11, 12), edge(&m, 12, 17)];
        bevel_edges(&mut m, &es, 0.1, seg, 0.5, &opts()).unwrap();
        m.validate().unwrap();
        assert_eq!(counts(&m), (v, e, f), "L, segments {seg}");
    }
    let mut m = grid4();
    let es = [edge(&m, 11, 12), edge(&m, 12, 13)];
    bevel_edges(&mut m, &es, 0.1, 2, 0.5, &opts()).unwrap();
    m.validate().unwrap();
    assert_eq!(counts(&m), (33, 56, 24), "straight");
    // Flat input stays flat and faces stay up.
    assert!(m.faces().all(|f| m.face_normal(f)[2] > 0.999));
}

#[test]
fn box_on_plane_mixed_corners() {
    for (seg, v, e, f) in [(1, 36, 68, 33), (2, 68, 128, 61), (3, 108, 212, 105)] {
        let mut m = box_on_plane();
        let edges = edges_by_angle(&m, 30.0);
        assert_eq!(edges.len(), 12);
        bevel_edges(&mut m, &edges, 0.1, seg, 0.5, &opts()).unwrap();
        m.validate().unwrap();
        assert_eq!(counts(&m), (v, e, f), "segments {seg}");
        // Every face still faces up or outwards (no fold-overs).
        for fc in m.faces() {
            let n = m.face_normal(fc);
            assert!(length(n) > 0.5);
            let c = m.face_centroid(fc);
            let out = normalize([c[0], c[1], 0.0]);
            assert!(
                n[2] > -1e-3 && (n[2] > 0.01 || dot(n, out) > 0.0),
                "{fc:?} {n:?}"
            );
        }
    }
}

#[test]
fn vertex_bevel_grid() {
    // (vertex, segments, counts): corner (one face), inner (four faces).
    for (v0, seg, want) in [
        (0u32, 1u32, (26, 41, 16)),
        (0, 2, (27, 42, 16)),
        (2, 1, (27, 43, 17)),
        (12, 1, (28, 44, 17)),
        (12, 2, (33, 52, 20)),
    ] {
        let mut m = grid4();
        bevel_vertices(&mut m, &[VertId(v0)], 0.3, seg, 0.5, &opts()).unwrap();
        m.validate().unwrap();
        assert_eq!(counts(&m), want, "vertex {v0} segments {seg}");
        assert!(m.faces().all(|f| m.face_normal(f)[2] > 0.999));
    }
}

#[test]
fn clamp_prevents_overlap() {
    for seg in [1, 3] {
        let mut m = Mesh::cube(2.0);
        let edges = all_edges(&m);
        let r = bevel_edges(&mut m, &edges, 5.0, seg, 0.5, &opts()).unwrap();
        m.validate().unwrap();
        assert!(r.clamp_factor < 0.25 && r.clamp_factor > 0.0);
        outward(&m, [0.0; 3]);
        let bb = m.bounding_box().unwrap();
        assert!(bb.max.iter().all(|&x| x <= 1.0 + 1e-5));
    }
    // A long thin box: the short edges limit the width.
    let mut m = Mesh::cube(1.0);
    for p in m.positions_mut() {
        p[0] *= 10.0;
    }
    let edges = all_edges(&m);
    let r = bevel_edges(&mut m, &edges, 2.0, 2, 0.5, &opts()).unwrap();
    m.validate().unwrap();
    outward(&m, [0.0; 3]);
    assert!(
        (r.clamp_factor * 2.0 - 0.495).abs() < 1e-3,
        "{}",
        r.clamp_factor
    );
    // Without clamping the geometry folds, but topology stays valid.
    let mut m = Mesh::cube(2.0);
    let edges = all_edges(&m);
    let o = BevelOptions {
        clamp_overlap: false,
        ..opts()
    };
    let r = bevel_edges(&mut m, &edges, 5.0, 2, 0.5, &o).unwrap();
    assert_eq!(r.clamp_factor, 1.0);
    m.validate().unwrap();
}

#[test]
fn width_modes() {
    // On a cube (right angles) width = offset * sqrt 2, depth = offset / sqrt 2.
    let bevel_with = |mode: WidthMode, w: f32| {
        let mut m = Mesh::cube(2.0);
        let e = edge(&m, 0, 2);
        let o = BevelOptions {
            width_mode: mode,
            ..opts()
        };
        bevel_edges(&mut m, &[e], w, 1, 0.5, &o).unwrap();
        let mut ps: Vec<[f32; 3]> = m.positions().to_vec();
        ps.sort_by(|a, b| a.partial_cmp(b).unwrap());
        ps
    };
    let a = bevel_with(WidthMode::Offset, 0.2);
    let b = bevel_with(WidthMode::Width, 0.2 * 2f32.sqrt());
    let c = bevel_with(WidthMode::Depth, 0.2 / 2f32.sqrt());
    let d = bevel_with(WidthMode::Percent, 10.0);
    for ((p, q), (r, s)) in a.iter().zip(&b).zip(c.iter().zip(&d)) {
        for k in 0..3 {
            assert!(
                (p[k] - q[k]).abs() < 1e-5
                    && (p[k] - r[k]).abs() < 1e-5
                    && (p[k] - s[k]).abs() < 1e-5
            );
        }
    }
}

#[test]
fn carries_uvs_layers_and_weights() {
    let mut m = Mesh::cube(2.0);
    let n = m.vertex_slots();
    let mut w = SkinWeights::new(n);
    for v in 0..n {
        let b = (v % 3) as u16;
        w.set(
            v,
            &[
                Influence {
                    bone: b,
                    weight: 0.6,
                },
                Influence {
                    bone: b + 1,
                    weight: 0.4,
                },
            ],
        )
        .unwrap();
    }
    m.set_skin_weights(w).unwrap();
    let mat = m.add_attr(AttrDomain::Face, "material", crate::AttrKind::I32);
    for (i, x) in mat.as_i32_mut().unwrap().iter_mut().enumerate() {
        *x = i as i32;
    }
    let edges = all_edges(&m);
    let r = bevel_edges(&mut m, &edges, 0.2, 3, 0.5, &opts()).unwrap();
    m.validate().unwrap();
    let w = m.skin_weights().unwrap();
    for v in m.vertices() {
        let s: f32 = w.get(v.index()).iter().map(|i| i.weight).sum();
        assert!((s - 1.0).abs() < 1e-4, "vertex {v:?} weights sum {s}");
    }
    let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            let t = uv[h.index()];
            assert!(t.iter().all(|x| (-1e-4..=1.0 + 1e-4).contains(x)), "{t:?}");
        }
    }
    // Original faces keep their UV square corners where untouched; the top
    // face's UVs shrink inwards with its corners.
    let top: Vec<[f32; 2]> = m.face_halfedges(FaceId(3)).map(|h| uv[h.index()]).collect();
    assert_eq!(top.len(), 4);
    for t in &top {
        assert!(t.iter().all(|&x| (0.09..=0.91).contains(&x)), "{t:?}");
    }
    let mat = m
        .attr(AttrDomain::Face, "material")
        .unwrap()
        .as_i32()
        .unwrap();
    for f in 0..6 {
        assert_eq!(mat[f], f as i32);
    }
    assert!(r.new_faces.iter().all(|f| (0..6).contains(&mat[f.index()])));
}

#[test]
fn harden_normals_flat_faces_and_blended_strips() {
    let mut m = Mesh::cube(2.0);
    let edges = all_edges(&m);
    let o = BevelOptions {
        harden_normals: true,
        ..opts()
    };
    let r = bevel_edges(&mut m, &edges, 0.2, 3, 0.5, &o).unwrap();
    let nrm = m
        .attr(AttrDomain::Corner, crate::attr::NORMAL)
        .unwrap()
        .as_vec3()
        .unwrap();
    for h in m.face_halfedges(FaceId(3)) {
        assert!(nrm[h.index()][1] > 0.9999);
    }
    // A strip corner on the top face's border carries the top normal.
    let mut seen = false;
    for &f in &r.new_faces {
        for h in m.face_halfedges(f) {
            let p = m.position(m.from_vertex(h));
            if (p[1] - 1.0).abs() < 1e-6 {
                assert!(nrm[h.index()][1] > 0.9999);
                seen = true;
            }
        }
    }
    assert!(seen);
}

#[test]
fn no_ops_and_skips() {
    let mut m = Mesh::cube(2.0);
    let before = m.clone();
    let edges = all_edges(&m);
    let r = bevel_edges(&mut m, &edges, 0.0, 2, 0.5, &opts()).unwrap();
    assert_eq!(r.bevelled_edges, 0);
    assert_eq!(m, before);
    let mut g = grid4();
    let border = edge(&g, 0, 1);
    let r = bevel_edges(&mut g, &[border], 0.1, 2, 0.5, &opts()).unwrap();
    assert_eq!((r.bevelled_edges, r.skipped_edges), (0, 1));
    assert!(bevel_edges(&mut m, &edges, -1.0, 2, 0.5, &opts()).is_err());
    assert!(bevel_edges(&mut m, &edges, 0.1, 0, 0.5, &opts()).is_err());
    assert!(bevel_edges(&mut m, &edges, 0.1, 2, 1.5, &opts()).is_err());
    assert!(bevel_edges(&mut m, &edges, f32::NAN, 2, 0.5, &opts()).is_err());
}

#[test]
fn tombstones_are_compacted_and_reported() {
    let mut m = grid4();
    m.delete_face(FaceId(0), true).unwrap();
    let e0 = edge(&m, 12, 13);
    let r = bevel_edges(&mut m, &[e0], 0.1, 2, 0.5, &opts()).unwrap();
    m.validate().unwrap();
    assert!(r.remap.is_some());
    assert_eq!(r.bevelled_edges, 1);
}

#[test]
fn region_border_and_profiles() {
    let m = Mesh::cube(2.0);
    assert_eq!(region_border_edges(&m, &[FaceId(3)]).len(), 4);
    assert_eq!(region_border_edges(&m, &[FaceId(3), FaceId(1)]).len(), 6);
    // Profile 0.25 is a straight chamfer: the middle profile point of a cube
    // edge lies on the chord.
    let mut m = Mesh::cube(2.0);
    let e = edge(&m, 0, 2);
    let r = bevel_edges(&mut m, &[e], 0.2, 2, 0.25, &opts()).unwrap();
    for v in &r.new_vertices {
        let p = m.position(*v);
        let a: Vec<f32> = p.iter().map(|x| x.abs()).collect();
        // Points on the chamfer plane |y| + |z| = 1.8 (edge along x at y=z=-1).
        if a[1] < 0.999 && a[2] < 0.999 {
            assert!((a[1] + a[2] - 1.8).abs() < 1e-4, "{p:?}");
        }
    }
    let _ = (add([0.0; 3], [0.0; 3]), scale([0.0; 3], 1.0));
}

#[test]
fn face_outline_matches_reference_counts() {
    for (seg, want) in [(1, (12, 20, 10)), (2, (16, 28, 14))] {
        let mut m = Mesh::cube(2.0);
        let edges = region_border_edges(&m, &[FaceId(3)]);
        bevel_edges(&mut m, &edges, 0.1, seg, 0.5, &opts()).unwrap();
        m.validate().unwrap();
        assert_eq!(counts(&m), want, "segments {seg}");
        outward(&m, [0.0; 3]);
    }
}

/// Clamping is per cluster: a tiny cube's edge that cannot take the width
/// is clamped, while a far-away big cube's edge in the same mesh keeps the
/// full width (the clamp used to be one global scale).
#[test]
fn clamp_is_local_to_interacting_edges() {
    let big = Mesh::cube(2.0);
    let mut small = Mesh::cube(0.1);
    for p in small.pos.iter_mut() {
        p[0] += 5.0;
    }
    let mut m = crate::ops::join_meshes(&[&big, &small]).unwrap();
    let nv_big = big.vertex_slots() as u32;
    let (eb, es) = (edge(&m, 0, 2), edge(&m, nv_big, nv_big + 2));
    let r = bevel_edges(&mut m, &[eb, es], 0.3, 1, 0.5, &opts()).unwrap();
    m.validate().unwrap();
    assert_eq!((r.bevelled_edges, r.clamped_edges), (2, 1));
    assert!(
        r.clamp_factor < 0.34,
        "small cube clamped: {}",
        r.clamp_factor
    );
    let has = |x: f32, z: f32| {
        m.vertices().any(|v| {
            (m.pos[v.index()][0] - x).abs() < 1e-5 && (m.pos[v.index()][2] - z).abs() < 1e-5
        })
    };
    // Big cube: edge x = z = -1 along y, offset 0.3 into both faces.
    assert!(
        has(-0.7, -1.0) && has(-1.0, -0.7),
        "big cube edge got the full width"
    );
    // Small cube: edge x = 4.95, z = -0.05, clamped below 0.05.
    assert!(!has(4.95 + 0.3, -0.05));

    // Without clamping, the same input keeps both widths (and reports 1).
    let mut m2 = crate::ops::join_meshes(&[&big, &small]).unwrap();
    let o = BevelOptions {
        clamp_overlap: false,
        ..opts()
    };
    let r2 = bevel_edges(&mut m2, &[eb, es], 0.3, 1, 0.5, &o).unwrap();
    assert_eq!((r2.clamp_factor, r2.clamped_edges), (1.0, 0));
}

/// Two bevelled edges that meet at a corner form one cluster: edge A is
/// tight on its own (its end slides 0.6 along a 0.5 edge), edge B is not,
/// yet both get A's reduced width. A tiny cube in the same mesh is clamped
/// harder on its own.
#[test]
fn clamp_shrinks_a_connected_cluster_together() {
    let mut big = Mesh::cube(2.0);
    for p in big.pos.iter_mut() {
        p[2] *= 0.25; // 2 x 2 x 0.5
    }
    let mut small = Mesh::cube(0.1);
    for p in small.pos.iter_mut() {
        p[0] += 5.0;
    }
    let mut m = crate::ops::join_meshes(&[&big, &small]).unwrap();
    let nv_big = big.vertex_slots() as u32;
    // A: y = 1, z = 0.25 along x (vertices 6-7). B: x = 1, y = 1 along z
    // (vertices 3-7). Tiny cube: one edge.
    let (a, b) = (edge(&m, 6, 7), edge(&m, 3, 7));
    let t = edge(&m, nv_big, nv_big + 2);
    let r = bevel_edges(&mut m, &[a, b, t], 0.6, 1, 0.5, &opts()).unwrap();
    m.validate().unwrap();
    assert_eq!((r.bevelled_edges, r.clamped_edges), (3, 3));
    assert!(r.clamp_varies, "two clusters, two scales");
    assert!(r.clamp_factor < 0.34, "tiny cube: {}", r.clamp_factor);
    // Width below y = 1 on the front face (A) and on the side face (B).
    let drop = |on: &dyn Fn([f32; 3]) -> bool| -> Vec<f32> {
        let mut d: Vec<f32> = m
            .vertices()
            .map(|v| m.pos[v.index()])
            .filter(|p| on(*p) && p[1] > 0.0 && p[1] < 1.0 - 1e-4)
            .map(|p| 1.0 - p[1])
            .collect();
        d.sort_by(f32::total_cmp);
        d.dedup_by(|x, y| (*x - *y).abs() < 1e-5);
        d
    };
    let wa = drop(&|p| (p[2] - 0.25).abs() < 1e-5 && p[0] < 4.0);
    let wb = drop(&|p| (p[0] - 1.0).abs() < 1e-5);
    assert_eq!(
        (wa.len(), wb.len()),
        (1, 1),
        "one width each: {wa:?} {wb:?}"
    );
    assert!((wa[0] - wb[0]).abs() < 1e-5, "same width: {wa:?} {wb:?}");
    let c = wa[0] / 0.6;
    assert!(
        c > 0.5 && c < 0.9,
        "big cluster scale {c} (A alone: 0.99 * 0.5 / 0.6)"
    );
    assert!(c > 2.0 * r.clamp_factor, "not the tiny cube's scale");
}

/// Clamping still crosses from one face's edges to the other's when they
/// can meet: on a 2 x 2 x 0.1 slab with every top and bottom edge bevelled
/// at 0.3, the 0.1 side edges carry nodes from both, so all 8 edges form one
/// cluster and shrink together.
#[test]
fn clamp_joins_clusters_across_a_thin_slab() {
    let mut m = Mesh::cube(2.0);
    for p in m.pos.iter_mut() {
        p[2] *= 0.05;
    }
    let rim: Vec<EdgeId> = m
        .edges()
        .filter(|&e| {
            let h = m.he[2 * e.index()].from as usize;
            let t = m.he[2 * e.index() + 1].from as usize;
            m.pos[h][2] == m.pos[t][2]
        })
        .collect();
    assert_eq!(rim.len(), 8);
    let r = bevel_edges(&mut m, &rim, 0.3, 1, 0.5, &opts()).unwrap();
    m.validate().unwrap();
    assert_eq!((r.bevelled_edges, r.clamped_edges), (8, 8));
    assert!(!r.clamp_varies);
    assert!(r.clamp_factor < 0.2, "{}", r.clamp_factor);
    outward(&m, [0.0; 3]);
}
