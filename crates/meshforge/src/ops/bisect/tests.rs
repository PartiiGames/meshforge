use super::*;
use crate::attr::{AttrDomain, UV0};
use proptest::prelude::*;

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

fn closed(m: &Mesh) -> bool {
    m.boundary_loops().is_empty()
}

fn opts(fill: bool, inner: bool, outer: bool) -> BisectOptions {
    BisectOptions {
        fill,
        clear_inner: inner,
        clear_outer: outer,
        ..Default::default()
    }
}

#[test]
fn cube_cut_only() {
    let mut m = Mesh::cube(2.0);
    let r = bisect(
        &mut m,
        [0.0, 0.0, 0.1],
        [0.0, 0.0, 1.0],
        &opts(false, false, false),
    )
    .unwrap();
    m.validate().unwrap();
    assert_eq!(r.new_vertices.len(), 4);
    assert_eq!(r.cut_edges.len(), 4);
    assert_eq!(
        (m.num_vertices(), m.num_edges(), m.num_faces()),
        (12, 20, 10)
    );
    assert!(closed(&m));
    assert!((volume(&m) - 8.0).abs() < 1e-5);
    for &v in &r.new_vertices {
        assert!((m.position(v)[2] - 0.1).abs() < 1e-6);
    }
}

#[test]
fn cube_clear_inner_fill_is_closed_box() {
    let mut m = Mesh::cube(2.0);
    let r = bisect(
        &mut m,
        [0.0, 0.0, 0.1],
        [0.0, 0.0, 1.0],
        &opts(true, true, false),
    )
    .unwrap();
    m.validate().unwrap();
    assert_eq!(r.fill_faces.len(), 1);
    assert_eq!(r.unfilled_loops, 0);
    assert_eq!((m.num_vertices(), m.num_edges(), m.num_faces()), (8, 12, 6));
    assert!(closed(&m));
    assert!((volume(&m) - 4.0 * 0.9).abs() < 1e-5, "{}", volume(&m));
    // The cap faces down (-z).
    let n = m.face_normal(r.fill_faces[0]);
    assert!(n[2] < -0.999);
    // clear_outer keeps the bottom, cap faces up.
    let mut m = Mesh::cube(2.0);
    let r = bisect(
        &mut m,
        [0.0, 0.0, 0.1],
        [0.0, 0.0, 1.0],
        &opts(true, false, true),
    )
    .unwrap();
    assert!(closed(&m));
    assert!((volume(&m) - 4.0 * 1.1).abs() < 1e-5);
    assert!(m.face_normal(r.fill_faces[0])[2] > 0.999);
}

#[test]
fn clear_without_fill_leaves_hole_and_both_clears_leave_nothing() {
    let mut m = Mesh::uv_sphere(1.0, 16, 8);
    bisect(
        &mut m,
        [0.0, 0.0, 0.05],
        [0.2, 0.1, 1.0],
        &opts(false, true, false),
    )
    .unwrap();
    m.validate().unwrap();
    assert_eq!(m.boundary_loops().len(), 1);
    let mut m = Mesh::uv_sphere(1.0, 16, 8);
    let r = bisect(
        &mut m,
        [0.0, 0.0, 0.05],
        [0.2, 0.1, 1.0],
        &opts(true, true, true),
    )
    .unwrap();
    assert_eq!(m.num_faces(), 0);
    assert_eq!(m.num_vertices(), 0);
    assert!(r.fill_faces.is_empty());
}

#[test]
fn tilted_sphere_fill_matches_volume() {
    let mut m = Mesh::uv_sphere(1.0, 64, 32);
    let full = volume(&m);
    let mut a = m.clone();
    let n = [0.3, 0.2, 1.0];
    let ra = bisect(&mut a, [0.1, 0.0, 0.05], n, &opts(true, true, false)).unwrap();
    let rb = bisect(&mut m, [0.1, 0.0, 0.05], n, &opts(true, false, true)).unwrap();
    a.validate().unwrap();
    m.validate().unwrap();
    assert!(closed(&a) && closed(&m));
    assert_eq!(ra.fill_faces.len(), 1);
    assert_eq!(rb.fill_faces.len(), 1);
    assert_eq!(a.euler_characteristic(), 2);
    assert!((volume(&a) + volume(&m) - full).abs() < 1e-5 * full.abs());
    // The cut loop is one n-gon through every crossing.
    assert_eq!(a.face_degree(ra.fill_faces[0]), ra.new_vertices.len());
}

#[test]
fn torus_cut_through_ring_fills_annulus_with_triangles() {
    // Torus around Y: the plane y = 0.01 cuts an annulus (nested loops).
    let mut m = Mesh::torus(1.0, 0.3, 32, 16);
    let full = volume(&m);
    let mut top = m.clone();
    let r = bisect(
        &mut top,
        [0.0, 0.01, 0.0],
        [0.0, 1.0, 0.0],
        &opts(true, true, false),
    )
    .unwrap();
    top.validate().unwrap();
    assert_eq!(r.unfilled_loops, 0);
    assert!(closed(&top));
    assert!(r.fill_faces.len() > 2);
    for &f in &r.fill_faces {
        assert_eq!(top.face_degree(f), 3);
        assert!(top.face_normal(f)[1] < -0.999);
    }
    bisect(
        &mut m,
        [0.0, 0.01, 0.0],
        [0.0, 1.0, 0.0],
        &opts(true, false, true),
    )
    .unwrap();
    assert!(closed(&m));
    assert!((volume(&top) + volume(&m) - full).abs() < 1e-4 * full.abs());
    // Cut across the tube (plane x = 0.02): two separate discs, one n-gon each.
    let mut m = Mesh::torus(1.0, 0.3, 32, 16);
    let r = bisect(
        &mut m,
        [0.02, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        &opts(true, false, true),
    )
    .unwrap();
    assert!(closed(&m));
    assert_eq!(r.fill_faces.len(), 2);
}

#[test]
fn plane_through_existing_vertices_splits_nothing() {
    // A 4 x 4 grid cut along its middle column line x = 0.
    let mut m = Mesh::grid(4, 4, 4.0, 4.0);
    let (v0, f0) = (m.num_vertices(), m.num_faces());
    let r = bisect(
        &mut m,
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        &opts(false, false, false),
    )
    .unwrap();
    assert!(r.new_vertices.is_empty() && r.cut_edges.is_empty());
    assert_eq!((m.num_vertices(), m.num_faces()), (v0, f0));
    let r = bisect(
        &mut m,
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        &opts(false, true, false),
    )
    .unwrap();
    m.validate().unwrap();
    assert_eq!(r.removed_faces, 8);
    assert_eq!(m.num_faces(), 8);
    assert_eq!(m.num_vertices(), 15);
}

#[test]
fn threshold_snaps_near_vertices() {
    let mut m = Mesh::grid(4, 4, 4.0, 4.0);
    let r = bisect(
        &mut m,
        [0.00005, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        &opts(false, false, false),
    )
    .unwrap();
    assert!(r.new_vertices.is_empty());
    let mut m = Mesh::grid(4, 4, 4.0, 4.0);
    let o = BisectOptions {
        threshold: 0.0,
        ..Default::default()
    };
    let r = bisect(&mut m, [0.00005, 0.0, 0.0], [1.0, 0.0, 0.0], &o).unwrap();
    assert_eq!(r.new_vertices.len(), 5);
    m.validate().unwrap();
}

#[test]
fn corner_uvs_are_interpolated() {
    let mut m = Mesh::grid(3, 3, 3.0, 3.0);
    bisect(
        &mut m,
        [0.37, 0.0, 0.0],
        [1.0, 0.25, 0.0],
        &opts(false, false, false),
    )
    .unwrap();
    m.validate().unwrap();
    let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            let p = m.position(m.from_vertex(h));
            let expect = [(p[0] + 1.5) / 3.0, 1.0 - (p[1] + 1.5) / 3.0];
            let got = uv[h.index()];
            assert!((got[0] - expect[0]).abs() < 1e-5 && (got[1] - expect[1]).abs() < 1e-5);
        }
    }
}

#[test]
fn non_convex_face_takes_several_cuts() {
    // A comb-shaped n-gon (two prongs) cut by y = 1.5 across both prongs.
    let p: Vec<Point3> = vec![
        [0.0, 0.0, 0.0],
        [5.0, 0.0, 0.0],
        [5.0, 3.0, 0.0],
        [4.0, 3.0, 0.0],
        [4.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 3.0, 0.0],
        [0.0, 3.0, 0.0],
    ];
    let mut m = Mesh::from_polygons(&p, &[[0u32, 1, 2, 3, 4, 5, 6, 7]]).unwrap();
    let r = bisect(
        &mut m,
        [0.0, 1.5, 0.0],
        [0.0, 1.0, 0.0],
        &opts(false, false, false),
    )
    .unwrap();
    m.validate().unwrap();
    assert_eq!(r.unsplit_faces, 0);
    assert_eq!(r.new_vertices.len(), 4);
    assert_eq!(r.cut_edges.len(), 2);
    assert_eq!(m.num_faces(), 3);
    let r = bisect(
        &mut m,
        [0.0, 1.5, 0.0],
        [0.0, 1.0, 0.0],
        &opts(false, true, false),
    )
    .unwrap();
    assert_eq!(r.removed_faces, 1);
    assert_eq!(m.num_faces(), 2);
}

#[test]
fn skin_weights_blend_on_new_vertices() {
    use crate::skin::{Influence, SkinWeights};
    let mut m = Mesh::grid(1, 1, 2.0, 2.0);
    let mut w = SkinWeights::new(m.vertex_slots());
    for v in 0..4 {
        let bone = if m.position(VertId(v))[0] < 0.0 { 0 } else { 1 };
        w.set(v as usize, &[Influence { bone, weight: 1.0 }])
            .unwrap();
    }
    m.set_skin_weights(w).unwrap();
    let r = bisect(
        &mut m,
        [-0.5, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        &opts(false, false, false),
    )
    .unwrap();
    let w = m.skin_weights().unwrap();
    for &v in &r.new_vertices {
        let i = w.get(v.index());
        let w1: f32 = i.iter().filter(|x| x.bone == 1).map(|x| x.weight).sum();
        assert!((w1 - 0.25).abs() < 1e-5, "{i:?}");
    }
}

#[test]
fn bad_arguments_refused_unchanged() {
    let mut m = Mesh::cube(1.0);
    let before = m.clone();
    assert_eq!(
        bisect(&mut m, [0.0; 3], [0.0; 3], &opts(false, false, false)),
        Err(BisectError::BadNormal)
    );
    assert_eq!(
        bisect(
            &mut m,
            [0.0; 3],
            [f32::NAN, 0.0, 1.0],
            &opts(false, false, false)
        ),
        Err(BisectError::BadNormal)
    );
    assert!(bisect(
        &mut m,
        [f32::INFINITY, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        &opts(false, false, false)
    )
    .is_err());
    let o = BisectOptions {
        threshold: -1.0,
        ..Default::default()
    };
    assert!(bisect(&mut m, [0.0; 3], [0.0, 0.0, 1.0], &o).is_err());
    assert_eq!(m, before);
}

#[test]
fn prediction_bounds_result() {
    let m0 = Mesh::torus(1.0, 0.3, 24, 12);
    for (fill, inner, outer) in [
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let o = opts(fill, inner, outer);
        let mut m = m0.clone();
        let p = predict_bisect_faces(&m, [0.0, 0.01, 0.0], [0.1, 1.0, 0.0], &o);
        bisect(&mut m, [0.0, 0.01, 0.0], [0.1, 1.0, 0.0], &o).unwrap();
        assert!(m.num_faces() as u64 <= p, "{} > {p}", m.num_faces());
    }
}

#[cfg(feature = "rayon")]
#[test]
fn output_does_not_depend_on_thread_count() {
    let run = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            let mut m = Mesh::uv_sphere(1.0, 128, 64);
            bisect(
                &mut m,
                [0.1, 0.0, 0.05],
                [0.3, 0.2, 1.0],
                &opts(true, true, false),
            )
            .unwrap();
            m
        })
    };
    assert_eq!(run(1), run(4));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn random_planes_keep_meshes_valid_and_volume(
        nx in -1.0f32..1.0, ny in -1.0f32..1.0, nz in -1.0f32..1.0,
        off in -0.9f32..0.9, which in 0usize..3,
    ) {
        prop_assume!(nx.abs() + ny.abs() + nz.abs() > 0.05);
        let m0 = match which {
            0 => Mesh::uv_sphere(1.0, 24, 12),
            1 => Mesh::torus(1.0, 0.4, 20, 10),
            _ => Mesh::cube(1.5),
        };
        let full = volume(&m0);
        let n = normalize([nx, ny, nz]);
        let pt = scale(n, off * 0.5);
        let mut a = m0.clone();
        let mut b = m0.clone();
        let mut c = m0.clone();
        bisect(&mut c, pt, n, &opts(false, false, false)).unwrap();
        c.validate().unwrap();
        prop_assert!(closed(&c));
        prop_assert!((volume(&c) - full).abs() < 1e-4 * full.abs());
        let ra = bisect(&mut a, pt, n, &opts(true, true, false)).unwrap();
        let rb = bisect(&mut b, pt, n, &opts(true, false, true)).unwrap();
        a.validate().unwrap();
        b.validate().unwrap();
        prop_assert_eq!(ra.unfilled_loops + rb.unfilled_loops, 0);
        prop_assert!(closed(&a) && closed(&b));
        prop_assert!((volume(&a) + volume(&b) - full).abs() < 1e-3 * full.abs());
    }
}

#[test]
fn cuts_through_a_concave_prism_keep_it_closed_with_its_volume() {
    // A comb-shaped prism (the n-gon above, extruded by 1): its top and
    // bottom are concave n-gons the plane crosses several times, also
    // through vertices (threshold 0, as the fuzz `cut` crash at 33ca100
    // had). Splitting a flat face keeps its area vector exactly, so only
    // the new vertices moving onto the plane may change the volume
    // (rounding).
    let base: [[f32; 2]; 8] = [
        [0.0, 0.0],
        [5.0, 0.0],
        [5.0, 3.0],
        [4.0, 3.0],
        [4.0, 1.0],
        [1.0, 1.0],
        [1.0, 3.0],
        [0.0, 3.0],
    ];
    let mut p: Vec<Point3> = base.iter().map(|q| [q[0], q[1], 0.0]).collect();
    p.extend(base.iter().map(|q| [q[0], q[1], 1.0]));
    let mut faces: Vec<Vec<u32>> = vec![(0..8).rev().collect(), (8..16).collect()];
    for i in 0..8u32 {
        let j = (i + 1) % 8;
        faces.push(vec![i, j, j + 8, i + 8]);
    }
    let planes: [(Point3, Vec3); 6] = [
        ([0.0, 1.5, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [0.0, 1.0, 0.0]),
        ([4.0, 1.0, 0.5], [1.0, 1.0, 0.3]),
        ([1.0, 1.0, 0.5], [-1.0, -1.0, -1.0]),
        ([2.5, 2.0, 0.5], [0.2, -1.0, 0.7]),
        ([0.5, 0.5, 0.25], [0.0, 0.3, 1.0]),
    ];
    for (point, normal) in planes {
        let mut m = Mesh::from_polygons(&p, &faces).unwrap();
        let v0 = volume(&m);
        assert!((v0 - 9.0).abs() < 1e-9, "{v0}");
        let o = BisectOptions {
            threshold: 0.0,
            ..opts(false, false, false)
        };
        let r = bisect(&mut m, point, normal, &o).unwrap();
        m.validate().unwrap();
        assert!(closed(&m), "{point:?} {normal:?}");
        assert_eq!(r.unsplit_faces, 0, "{point:?} {normal:?}");
        let v = volume(&m);
        assert!(
            (v - v0).abs() < 1e-5,
            "{point:?} {normal:?}: volume {v0} -> {v}"
        );
    }
}

#[test]
fn fill_leaves_a_cut_loop_that_runs_into_an_old_hole_open() {
    // A 2 x 2 x 2 box of two stacked cells (outer faces only) whose upper
    // -Y side is missing: its bottom edge lies on z = 0. Clearing above
    // z = 0 leaves one rim loop on the plane, three new edges and that old
    // boundary edge: filling it would close the old hole too, so it stays
    // open, wherever the walk starts.
    let mut p: Vec<Point3> = Vec::new();
    for z in [-1.0f32, 0.0, 1.0] {
        p.extend([
            [-1.0, -1.0, z],
            [1.0, -1.0, z],
            [1.0, 1.0, z],
            [-1.0, 1.0, z],
        ]);
    }
    let mut faces: Vec<Vec<u32>> = vec![vec![0, 3, 2, 1], vec![8, 9, 10, 11]];
    for i in 0..4u32 {
        let j = (i + 1) % 4;
        faces.push(vec![i, j, j + 4, i + 4]);
        if i != 0 {
            faces.push(vec![i + 4, j + 4, j + 8, i + 8]);
        }
    }
    let mut m = Mesh::from_polygons(&p, &faces).unwrap();
    assert_eq!(m.boundary_loops().len(), 1);
    let r = bisect(
        &mut m,
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        &opts(true, false, true),
    )
    .unwrap();
    m.validate().unwrap();
    assert!(r.fill_faces.is_empty(), "{r:?}");
    assert_eq!(r.unfilled_loops, 0);
    assert_eq!(m.num_faces(), 5, "bottom and the four lower sides");
    assert_eq!(m.boundary_loops().len(), 1, "the rim stays open");
    // Without the old hole the same cut is capped.
    faces.push(vec![4, 5, 9, 8]);
    let mut m = Mesh::from_polygons(&p, &faces).unwrap();
    let r = bisect(
        &mut m,
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        &opts(true, false, true),
    )
    .unwrap();
    assert_eq!(r.fill_faces.len(), 1);
    assert!(closed(&m));
}

/// Cuts `m0` with the filled plane both ways and says what is wrong with
/// the two halves (`None`: both valid, closed, every loop filled, and their
/// volumes add up to the whole).
fn halves_fault(m0: &Mesh, pt: Point3, n: Vec3, threshold: f32) -> Option<String> {
    let full = volume(m0);
    let (mut a, mut b) = (m0.clone(), m0.clone());
    let o = |inner, outer| BisectOptions {
        threshold,
        ..opts(true, inner, outer)
    };
    let ra = bisect(&mut a, pt, n, &o(true, false)).unwrap();
    let rb = bisect(&mut b, pt, n, &o(false, true)).unwrap();
    let (ua, ub) = (ra.unfilled_loops, rb.unfilled_loops);
    if a.validate().is_err() || b.validate().is_err() {
        return Some("invalid mesh".into());
    }
    if ua + ub > 0 {
        return Some(format!("unfilled {ua}+{ub}"));
    }
    if !closed(&a) || !closed(&b) {
        return Some(format!(
            "open, unsplit {}+{}",
            ra.unsplit_faces, rb.unsplit_faces
        ));
    }
    let off = (volume(&a) + volume(&b) - full).abs() / full.abs();
    (off > 1e-3).then(|| format!("volume off by {off:.2e}"))
}

#[test]
fn torus_cut_with_unfilled_loops_is_closed() {
    // Found by `random_planes_keep_meshes_valid_and_volume`.
    let m = Mesh::torus(1.0, 0.4, 20, 10);
    let n = normalize([-0.21727008, 0.75950265, 0.09412519]);
    assert_eq!(halves_fault(&m, scale(n, 0.10348985), n, 1e-4), None);
}
