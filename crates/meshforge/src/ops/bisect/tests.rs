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
        let _limit = TimeLimit::new("random_planes", 60);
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
    assert_eq!((r.unfilled_loops, r.loops_into_holes), (1, 1));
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

/// Ends the process when a case takes too long: a loop that never ends then
/// costs seconds, not the whole run.
struct TimeLimit(std::sync::mpsc::Sender<u64>);

impl TimeLimit {
    /// `seconds` for each case, the first one from now on, until dropped.
    fn new(what: &'static str, seconds: u64) -> Self {
        use std::{io::Write, sync::mpsc};
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut case = 0;
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(seconds)) {
                    Ok(next) => case = next,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        // Straight to stderr: captured output would be lost.
                        let _ = writeln!(
                            std::io::stderr(),
                            "FAILED {what}: case {case} takes more than {seconds} s"
                        );
                        std::process::exit(101);
                    }
                }
            }
        });
        TimeLimit(tx)
    }

    fn next(&self, case: u64) {
        let _ = self.0.send(case);
    }
}

/// Coordinates in the plane of `n` (counter-clockwise seen against it), in
/// f64 and apart from the code under test.
fn flat_on(n: Vec3) -> impl Fn(Point3) -> [f64; 2] {
    let n = n.map(|x| x as f64);
    let cross = |a: [f64; 3], b: [f64; 3]| -> [f64; 3] {
        [0, 1, 2].map(|k| a[(k + 1) % 3] * b[(k + 2) % 3] - a[(k + 2) % 3] * b[(k + 1) % 3])
    };
    let unit = |a: [f64; 3]| a.map(|x| x / a.iter().map(|x| x * x).sum::<f64>().sqrt());
    let least = (0..3).min_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs()));
    let mut e = [0.0; 3];
    e[least.unwrap()] = 1.0;
    let u = unit(cross(e, n));
    let v = unit(cross(n, u));
    move |p| [u, v].map(|a| (0..3).map(|k| a[k] * p[k] as f64).sum())
}

/// The triangles exports make of the cap's faces.
fn cap_triangles(
    m: &Mesh,
    faces: &[FaceId],
    flat: &dyn Fn(Point3) -> [f64; 2],
) -> Vec<[[f64; 2]; 3]> {
    let mut t = Vec::new();
    for &f in faces {
        m.triangulate_face_into(f, &mut t, &mut Vec::new());
    }
    t.iter()
        .map(|t| t.map(|h| flat(m.position(m.from_vertex(h)))))
        .collect()
}

/// The area these triangles share, pair by pair: each pair is clipped
/// against each other.
fn doubled(tris: &[[[f64; 2]; 3]]) -> f64 {
    let turn = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let mut t: Vec<[[f64; 2]; 3]> = tris.to_vec();
    for t in &mut t {
        if turn(t[0], t[1], t[2]) < 0.0 {
            t.swap(1, 2);
        }
    }
    let low = |t: &[[f64; 2]; 3], x: usize| t.iter().fold(f64::INFINITY, |a, p| a.min(p[x]));
    let high = |t: &[[f64; 2]; 3], x: usize| t.iter().fold(-f64::INFINITY, |a, p| a.max(p[x]));
    t.sort_by(|a, b| low(a, 0).total_cmp(&low(b, 0)));
    let mut sum = 0.0;
    let (mut poly, mut next) = (Vec::new(), Vec::new());
    for (i, a) in t.iter().enumerate() {
        let (right, lo, hi) = (high(a, 0), low(a, 1), high(a, 1));
        for b in &t[i + 1..] {
            if low(b, 0) >= right {
                break;
            }
            if low(b, 1) >= hi || high(b, 1) <= lo {
                continue;
            }
            poly.clear();
            poly.extend_from_slice(b);
            for k in 0..3 {
                let (p, q) = (a[k], a[(k + 1) % 3]);
                next.clear();
                for m in 0..poly.len() {
                    let (c, d): ([f64; 2], [f64; 2]) = (poly[m], poly[(m + 1) % poly.len()]);
                    let (u, v) = (turn(p, q, c), turn(p, q, d));
                    if u >= 0.0 {
                        next.push(c);
                    }
                    if (u > 0.0 && v < 0.0) || (u < 0.0 && v > 0.0) {
                        let s = u / (u - v);
                        next.push([c[0] + (d[0] - c[0]) * s, c[1] + (d[1] - c[1]) * s]);
                    }
                }
                std::mem::swap(&mut poly, &mut next);
                if poly.len() < 3 {
                    break;
                }
            }
            if poly.len() >= 3 {
                sum += (1..poly.len() - 1)
                    .map(|k| turn(poly[0], poly[k], poly[k + 1]))
                    .sum::<f64>()
                    / 2.0;
            }
        }
    }
    sum
}

#[test]
fn the_judge_measures_doubled_area() {
    let a = [[0.0, 0.0], [2.0, 0.0], [0.0, 2.0]];
    let b = [[2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
    let c = [[0.0, 0.0], [1.0, 1.0], [1.0, 0.0]];
    assert_eq!(doubled(&[a, b]), 0.0);
    assert_eq!(doubled(&[a, b, c]), 0.5);
    assert_eq!(doubled(&[a, a]), 2.0);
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
    for (m, o) in [(&a, o(true, false)), (&b, o(false, true))] {
        if m.num_faces() as u64 > predict_bisect_faces(m0, pt, n, &o) {
            return Some("more faces than predicted".into());
        }
    }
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
    // Every cap triangle faces along the cap's direction: one that turns
    // back lies on top of others. Allowed: what f32 rounding (4 steps at
    // the loop's distance) does to the area inside the loops.
    let flat = flat_on(n);
    let slack = |m: &Mesh, hs: &[HalfEdgeId]| -> f64 {
        let (mut around, mut far) = (0.0f64, 0.0f64);
        for &h in hs {
            let (a, b) = (m.position(m.from_vertex(h)), m.position(m.to_vertex(h)));
            let (p, q) = (flat(a), flat(b));
            around += (p[0] - q[0]).abs() + (p[1] - q[1]).abs();
            far = a.iter().fold(far, |x, y| x.max(y.abs() as f64));
        }
        8.0 * f32::EPSILON as f64 * far * around
    };
    for (m, r, inner) in [(&a, &ra, true), (&b, &rb, false)] {
        let mut open = m0.clone();
        let cut = BisectOptions {
            fill: false,
            ..o(inner, !inner)
        };
        bisect(&mut open, pt, n, &cut).unwrap();
        let mut left: f64 = open.boundary_loops().iter().map(|l| slack(&open, l)).sum();
        let twice = 2.0 * doubled(&cap_triangles(m, &r.fill_faces, &flat));
        // A triangle turned back lies on two others, which lie on each other:
        // three pairs.
        if twice > 3.003 * left + 1e-30 {
            return Some(format!(
                "cap doubled: {twice:.3e} lies on other parts, {left:.1e} is rounding"
            ));
        }
        let dir = if inner { -1.0 } else { 1.0 };
        let mut back_tris = 0.0f64;
        for &f in &r.fill_faces {
            let mut tris = Vec::new();
            m.triangulate_face_into(f, &mut tris, &mut Vec::new());
            let back: f64 = tris
                .iter()
                .map(|t| {
                    let [p, q, w] = t.map(|h| flat(m.position(m.from_vertex(h))));
                    let a = (q[0] - p[0]) * (w[1] - p[1]) - (q[1] - p[1]) * (w[0] - p[0]);
                    (-dir * a).max(0.0)
                })
                .sum();
            if tris.len() == 1 {
                back_tris += back;
                continue;
            }
            let hs: Vec<HalfEdgeId> = m.face_halfedges(f).collect();
            let err = slack(m, &hs);
            left -= err;
            if back > 1.001 * err {
                return Some(format!(
                    "n-gon folds as triangles: {back:.3e} turned back, {err:.1e} is rounding"
                ));
            }
        }
        if back_tris > 1.001 * left.max(0.0) + 1e-30 {
            return Some(format!(
                "cap folds: {back_tris:.3e} turned back, {left:.1e} is rounding"
            ));
        }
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

/// The torus cut at `x = 0.6`, the plane that touches its hole: a figure of
/// eight, crossing itself at the vertex on the inner equator.
#[test]
fn torus_cut_in_a_figure_of_eight_gets_two_caps() {
    let m = Mesh::torus(1.0, 0.4, 20, 10);
    let (pt, n) = ([0.6, 0.0, 0.0], [1.0, 0.0, 0.0]);
    assert_eq!(halves_fault(&m, pt, n, 1e-4), None);
    for (inner, outer) in [(true, false), (false, true)] {
        let mut a = m.clone();
        let r = bisect(&mut a, pt, n, &opts(true, inner, outer)).unwrap();
        a.validate().unwrap();
        assert!(closed(&a));
        // One n-gon per lobe, meeting at the vertex.
        assert_eq!(r.fill_faces.len(), 2);
        // Beyond the plane the ring goes round in one piece (a ball); the
        // rest still has the hole in it, or is pinched through at the
        // vertex: whichever it is, no edge is left open and it is one part.
        assert_eq!(a.shells().len(), 1);
    }
}

#[test]
fn cut_that_splits_a_vertex_copies_its_data() {
    // Both sides of the pinched torus cut: where the kept surface only
    // holds together at the shared vertex, the vertex is copied with its
    // layers and weights.
    let mut m = Mesh::torus(1.0, 0.4, 20, 10);
    let nv = m.vertex_slots();
    let ids: Vec<f32> = (0..nv).map(|v| v as f32).collect();
    m.set_attr(AttrDomain::Vertex, "id", crate::attr::AttrData::F32(ids))
        .unwrap();
    let n = normalize([-0.21727008, 0.75950265, 0.09412519]);
    let pt = scale(n, 0.10348985);
    let mut copies = 0;
    for (inner, outer) in [(true, false), (false, true)] {
        let mut a = m.clone();
        let r = bisect(&mut a, pt, n, &opts(true, inner, outer)).unwrap();
        a.validate().unwrap();
        assert_eq!(r.unfilled_loops, 0);
        let crate::attr::AttrData::F32(id) = a.attr(AttrDomain::Vertex, "id").unwrap() else {
            panic!("float layer");
        };
        let at63: Vec<VertId> = a
            .vertices()
            .filter(|&v| a.position(v) == m.position(VertId(63)))
            .collect();
        assert!(at63.iter().all(|v| id[v.index()] == 63.0));
        assert!(at63[1..].iter().all(|v| r.new_vertices.contains(v)));
        copies += at63.len() - 1;
    }
    // The saddle joins the surface on one side and only touches on the other.
    assert_eq!(copies, 1);
}

#[test]
fn plane_on_a_flat_ring_closes_the_empty_side_too() {
    // The torus's top is a flat ring of quads. Cutting in its plane and
    // keeping the side above leaves just that ring; its cap needs the edges
    // the ring already has, so they get middle vertices.
    let m = Mesh::torus(1.0, 0.4, 20, 10);
    let top = m.positions().iter().fold(0.0f32, |a, p| a.max(p[1]));
    let (pt, n) = ([0.0, top, 0.0], [0.0, 1.0, 0.0]);
    assert_eq!(halves_fault(&m, pt, n, 1e-4), None);
    let mut a = m.clone();
    let r = bisect(&mut a, pt, n, &opts(true, true, false)).unwrap();
    assert!(!r.new_vertices.is_empty());
    assert!(volume(&a).abs() < 1e-6);
}

#[test]
fn grazing_cut_closes_its_sliver() {
    // The plane holds an edge of the ball and only grazes the faces beside
    // it: loops with no area to tell their direction by.
    let m = Mesh::uv_sphere(1.0, 24, 12);
    for (pt, n) in [
        (
            [-0.6830124, -0.25881916, 0.6830129],
            [0.70408666, 0.13052508, -0.6980152],
        ),
        (
            [-0.7499998, -0.50000006, 0.433013],
            [0.7807403, 0.38241297, -0.4941709],
        ),
    ] {
        assert_eq!(halves_fault(&m, pt, normalize(n), 0.0), None);
    }
}

#[test]
fn touching_loops_fill_at_any_size_and_place() {
    // A saddle vertex in the plane, on small, huge, far away and dense
    // rings.
    for (seg, rings) in [(20, 10), (200, 100)] {
        for (k, o, thr) in [
            (1.0f32, [0.0f32; 3], 1e-4f32),
            (1.0, [0.0; 3], 0.0),
            (1e-3, [0.0; 3], 1e-7),
            (1e4, [0.0; 3], 1e-4),
            (1.0, [300.0, -200.0, 500.0], 1e-4),
        ] {
            let mut m = Mesh::torus(1.0, 0.4, seg, rings);
            for p in &mut m.pos {
                *p = [p[0] * k + o[0], p[1] * k + o[1], p[2] * k + o[2]];
            }
            // On the inner equator, and between it and the top.
            for v in [rings / 2, rings / 2 - 1, 3 * rings + rings / 2] {
                let q = m.position(VertId(v));
                for n in [[0.2, 1.0, 0.1], [0.4, 0.8, 0.3], [0.05, 1.0, 0.4]] {
                    let f = halves_fault(&m, q, normalize(n), thr);
                    assert_eq!(f, None, "{seg} x{k} at {o:?} vertex {v} normal {n:?}");
                }
            }
        }
    }
}

/// Known limits of threshold 0, where rounding decides on which side a
/// vertex in the plane falls: the mesh stays valid and what is open is
/// reported.
#[test]
fn threshold_zero_through_vertices_reports_what_stays_open() {
    let sphere = Mesh::uv_sphere(1.0, 24, 12);
    let frame = Mesh::torus(1.0, 0.4, 4, 4);
    // In a face's plane (the face's own corners fall on both sides), and
    // through opposite corners of a 4 x 4 ring.
    let cases = [
        (
            &sphere,
            [0.61237246, 0.49999997, 0.61237246],
            [0.733879, 0.37988368, 0.56312525],
        ),
        (
            &frame,
            [-8.742278e-8, 0.4, -1.0],
            [-0.34815532, -0.87038827, -0.3481553],
        ),
    ];
    for (m, pt, n) in cases {
        let n = normalize(n);
        for (inner, outer) in [(true, false), (false, true)] {
            let mut a = m.clone();
            let o = BisectOptions {
                threshold: 0.0,
                ..opts(true, inner, outer)
            };
            let r = bisect(&mut a, pt, n, &o).unwrap();
            a.validate().unwrap();
            assert!(closed(&a) || r.unfilled_loops + r.unsplit_faces > 0);
        }
        // The default threshold has no such trouble.
        assert_eq!(halves_fault(m, pt, n, DEFAULT_BISECT_THRESHOLD), None);
    }
    // Cuts whose caps once folded without a word: now each is right, or
    // says what is open.
    let ring = Mesh::torus(1.0, 0.4, 20, 10);
    for (pt, n) in [
        (
            [0.909017, 0.38042262, 0.6604395],
            [0.08598901, -0.96202856, 0.25905043],
        ),
        (
            [0.0, 0.38042262, 1.1236068],
            [3.7390415e-9, -0.99999994, 2.3607413e-8],
        ),
        (
            [0.8334995, 0.3804226, 0.27082038],
            [-0.18716797, 0.9818805, -0.029644474],
        ),
        (
            [0.6604395, 0.38042262, 0.909017],
            [0.41416785, 0.8590214, -0.30091062],
        ),
        (
            [1.2588247, -0.23511413, -0.40901703],
            [0.08679309, 0.9171681, -0.38893425],
        ),
        (
            [1.0686136, 0.38042262, 0.34721357],
            [0.55617523, -0.81817675, 0.14579406],
        ),
    ] {
        let f = halves_fault(&ring, pt, normalize(n), 0.0).unwrap_or_default();
        assert!(!f.contains("fold") && !f.contains("invalid"), "{pt:?}: {f}");
    }
}

/// A closed prism over `outline` (counter-clockwise), from z = 0 to 1.
fn prism(outline: &[[f32; 2]]) -> Mesh {
    let n = outline.len() as u32;
    let mut p: Vec<Point3> = outline.iter().map(|q| [q[0], q[1], 0.0]).collect();
    p.extend(outline.iter().map(|q| [q[0], q[1], 1.0]));
    let mut faces: Vec<Vec<u32>> = vec![(0..n).rev().collect(), (n..2 * n).collect()];
    faces.extend((0..n).map(|i| {
        let j = (i + 1) % n;
        vec![i, j, j + n, i + n]
    }));
    Mesh::from_polygons(&p, &faces).unwrap()
}

/// Cuts the prism over `outline` in the middle, keeping the lower half.
fn cut_prism(outline: &[[f32; 2]]) -> (Mesh, BisectResult) {
    let _limit = TimeLimit::new("cut_prism", 60);
    let mut m = prism(outline);
    let o = opts(true, false, true);
    let r = bisect(&mut m, [0.0, 0.0, 0.5], [0.0, 0.0, 1.0], &o).unwrap();
    m.validate().unwrap();
    assert_eq!(closed(&m), r.unfilled_loops == 0);
    (m, r)
}

/// `n` points of a closed curve, `t` from 0 to 2 pi.
fn curve(n: usize, f: impl Fn(f32) -> [f32; 2]) -> Vec<[f32; 2]> {
    let step = std::f32::consts::TAU / n as f32;
    (0..n).map(|k| f((k as f32 + 0.5) * step)).collect()
}

#[test]
fn outlines_that_cross_themselves_stay_open_at_any_length() {
    let eight = |t: f32| {
        let s = 1.0 + 0.3 * t.sin();
        [s * t.sin(), -s * (2.0 * t).sin()]
    };
    // Twice round, starting on the inner loop: turns left everywhere, and
    // seen from its first point it never goes back.
    let twice = |t: f32| {
        let (t, r) = (t + 3.0, 1.0 + 2.0 * (t + 3.0).cos());
        [r * t.cos(), r * t.sin()]
    };
    // A band bent round, growing, until its ends overlap: no triangle
    // turns back.
    let band = |t: f32| {
        let (a, r) = if t < std::f32::consts::PI {
            (2.2 * t, 2.0)
        } else {
            (2.2 * (std::f32::consts::TAU - t), 1.0)
        };
        let r = r + 0.1 * a;
        [r * a.cos(), r * a.sin()]
    };
    for n in [30, 200, 300, 1000] {
        for (what, o) in [
            ("eight", curve(n, eight)),
            ("twice", curve(n, twice)),
            ("band", curve(n, band)),
        ] {
            let (_, r) = cut_prism(&o);
            assert_eq!(r.unfilled_loops, 1, "{what} {n}");
            assert!(r.fill_faces.is_empty(), "{what} {n}");
            assert_eq!((r.unchecked_caps, r.loops_into_holes), (0, 0));
        }
    }
}

#[test]
fn a_fold_through_coincident_vertices_on_a_long_wall_is_found() {
    // A big box and, from the middle of its left wall, a small triangle
    // inside it: twice round without any two edges crossing. The wall's
    // vertices all have the same x.
    let mut o: Vec<[f32; 2]> = Vec::new();
    let corners = [
        [0.0, 0.0],
        [0.0, -4.0],
        [8.0, -4.0],
        [8.0, 4.0],
        [0.0, 4.0],
        [0.0f32, 0.0],
    ];
    for c in corners.windows(2) {
        o.extend((0..64).map(|k| {
            let t = k as f32 / 64.0;
            [0, 1].map(|x| c[0][x] + (c[1][x] - c[0][x]) * t)
        }));
    }
    o.extend([[0.0, 0.0], [2.0, -1.0], [2.0, 1.0]]);
    let (_, r) = cut_prism(&o);
    assert_eq!((r.unfilled_loops, r.fill_faces.len()), (1, 0));
}

#[test]
fn long_concave_outlines_fill_and_are_checked_up_to_a_limit() {
    let gear = |n: usize| -> Vec<[f32; 2]> {
        let mut o = curve(n, |t| [t.cos(), t.sin()]);
        for q in o.iter_mut().step_by(2) {
            *q = q.map(|x| x * 0.98);
        }
        o
    };
    for n in [2000, 8000] {
        let (_, r) = cut_prism(&gear(n));
        assert_eq!((r.fill_faces.len(), r.unchecked_caps), (1, 0));
    }
    // Too long to check, a gear as well as a comb: still filled, and it
    // says so.
    let (_, r) = cut_prism(&gear(40_000));
    assert_eq!((r.fill_faces.len(), r.unchecked_caps), (1, 1));
    assert_eq!(r.unfilled_loops, 0);
    let mut comb = vec![[0.0, 0.0], [1.0, 0.0]];
    comb.extend((0..20_000).map(|k| [1.0 - k as f32 / 2e4, if k % 2 == 0 { 1.0 } else { 0.1 }]));
    let (_, r) = cut_prism(&comb);
    assert_eq!((r.fill_faces.len(), r.unchecked_caps), (1, 1));
    assert_eq!(r.unfilled_loops, 0);
    // Convex outlines need no check at any length.
    let (_, r) = cut_prism(&curve(4000, |t| [900.0 * t.cos(), 900.0 * t.sin()]));
    assert_eq!((r.fill_faces.len(), r.unchecked_caps), (1, 0));
}

/// Two edges of the loop lie on each other or meet at a point: the cap may
/// lie on itself with no two edges crossing.
const ON_ITSELF: [&[[f32; 2]]; 2] = [
    &[
        [7.0, 5.0],
        [1.0, 5.0],
        [1.0, 2.0],
        [7.0, 5.0],
        [1.0, 7.0],
        [1.0, 4.0],
    ],
    &[
        [3.0, 3.0],
        [6.0, 7.0],
        [7.0, 8.0],
        [3.0, 7.0],
        [2.0, 0.0],
        [4.5, 5.0],
        [4.0, 5.0],
    ],
];

#[test]
fn a_cap_partly_on_itself_is_found_wherever_the_overlap_lies() {
    for o in ON_ITSELF {
        let (_, r) = cut_prism(o);
        assert_eq!((r.unfilled_loops, r.fill_faces.len()), (1, 0), "{o:?}");
    }
}

#[test]
fn a_fold_far_from_the_origin_is_found_or_reported() {
    for n in [100, 800, 1000] {
        let o = curve(n, |t| {
            let r = (1.0 + 2.0 * t.cos()) / 3.0;
            [1000.0 + r * t.cos(), 1000.0 + r * t.sin()]
        });
        let (_, r) = cut_prism(&o);
        assert_eq!(r.unfilled_loops + r.unchecked_caps, 1, "{n}: {r:?}");
    }
}

/// `a` and `b` as one mesh of separate parts.
fn both(a: &Mesh, b: &Mesh) -> Mesh {
    let mut p = a.positions().to_vec();
    p.extend_from_slice(b.positions());
    let k = a.positions().len() as u32;
    let of = |m: &Mesh, k: u32| -> Vec<Vec<u32>> {
        m.faces()
            .map(|f| m.face_vertices(f).map(|v| v.0 + k).collect())
            .collect()
    };
    let mut f = of(a, 0);
    f.extend(of(b, k));
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
fn holes_that_fold_or_meet_leave_the_cap_open() {
    let _limit = TimeLimit::new("holes", 60);
    let block = prism(&[[-4.0, -4.0], [4.0, -4.0], [4.0, 4.0], [-4.0, 4.0]]);
    let hole = |mut o: Vec<[f32; 2]>| {
        o.reverse();
        prism(&o)
    };
    let twice = curve(60, |t| {
        let r = 1.0 + 2.0 * t.cos();
        [r * t.cos() - 1.0, r * t.sin()]
    });
    let square = |x: f32| {
        vec![
            [x, -1.0],
            [x + 2.0, -1.0],
            [x + 2.0, 1.0 + 0.1 * x],
            [x, 1.0 + 0.1 * x],
        ]
    };
    let cut = |mut m: Mesh| {
        let o = opts(true, false, true);
        let r = bisect(&mut m, [0.0, 0.0, 0.5], [0.0, 0.0, 1.0], &o).unwrap();
        m.validate().unwrap();
        (r.unfilled_loops, r.fill_faces.is_empty(), r.unchecked_caps)
    };
    // A hole twice round its middle.
    assert_eq!(cut(both(&block, &hole(twice))), (2, true, 0));
    // Two holes that overlap, and two that don't.
    let two = |a, b| both(&both(&block, &hole(square(a))), &hole(square(b)));
    assert_eq!(cut(two(-1.0, 0.5)), (3, true, 0));
    assert_eq!(cut(two(-3.0, 1.0)), (0, false, 0));
}

/// Walls hanging down from `outlines`, whose equal points are one vertex,
/// and their loops for `fill_loops`. `None` if no mesh can have them.
fn walls(outlines: &[&[[f32; 2]]]) -> Option<(Mesh, Vec<Vec<VertId>>)> {
    let outline = outlines.concat();
    // The point after each one, on its own outline.
    let mut next: Vec<u32> = Vec::new();
    for o in outlines {
        let first = next.len() as u32;
        next.extend((1..o.len() as u32).map(|i| first + i));
        next.push(first);
    }
    let mut p: Vec<Point3> = Vec::new();
    let mut top: Vec<u32> = Vec::new();
    for q in &outline {
        let q = [q[0], q[1], 1.0];
        let k = p.iter().position(|x| *x == q).unwrap_or_else(|| {
            p.push(q);
            p.len() - 1
        });
        top.push(k as u32);
    }
    let k = p.len() as u32;
    p.extend(outline.iter().map(|q| [q[0], q[1], 0.0]));
    let f: Vec<Vec<u32>> = (0u32..)
        .zip(next)
        .map(|(i, j)| vec![top[j as usize], top[i as usize], k + i, k + j])
        .collect();
    let mut m = Mesh::from_polygons(&p, &f).ok()?;
    // Building the mesh made a vertex for each part around a point: put them
    // together again, as deleting the faces between them leaves it.
    let slots = m.vertex_slots() as u32;
    for v in 0..k {
        let at = m.position(VertId(v));
        let gaps: Vec<(u32, u32, u32)> = (0..slots)
            .filter(|&w| m.is_vertex_alive(VertId(w)) && m.position(VertId(w)) == at)
            .filter_map(|w| {
                let out = m
                    .vertex_outgoing(VertId(w))
                    .find(|&h| m.is_boundary_halfedge(h))?;
                Some((w, m.he[out.index()].prev, out.0))
            })
            .collect();
        for (i, &(w, way_in, _)) in gaps.iter().enumerate() {
            m.link(way_in, gaps[(i + 1) % gaps.len()].2);
            if i > 0 {
                for h in &mut m.he {
                    if h.from == w {
                        h.from = gaps[0].0;
                    }
                }
                m.v_he[w as usize] = NONE;
                m.delete_isolated_vertex(VertId(w)).unwrap();
            }
        }
    }
    // Not when that leaves two edges between the same two points.
    let mut ways = std::collections::HashSet::new();
    for h in 0..m.he.len() {
        if m.he[h].from != DEAD && !ways.insert((m.he[h].from, m.he[h ^ 1].from)) {
            return None;
        }
    }
    m.validate().ok()?;
    let loops: Vec<Vec<VertId>> = m
        .boundary_loops()
        .iter()
        .map(|l| l.iter().map(|&h| m.from_vertex(h)).collect::<Vec<_>>())
        .filter(|l| l.iter().all(|&v| m.position(v)[2] == 1.0))
        .collect();
    Some((m, loops))
}

#[test]
fn a_loop_split_at_a_shared_vertex_does_not_become_two_caps_on_each_other() {
    let _limit = TimeLimit::new("walls", 60);
    use crate::ops::fill_loops::fill_loops;
    let big = [[0.0, 0.0], [0.0, -4.0], [8.0, -4.0], [8.0, 4.0], [0.0, 4.0]];
    // From the big outline's left wall once round inside it, or outside it.
    let twice = |x: f32| {
        let mut o = big.to_vec();
        o.extend([[0.0, 0.0], [x, -x / 2.0], [x, x / 2.0]]);
        o
    };
    // Two parts side by side at the vertex, one with a corner in the other.
    let across = vec![
        [0.0, 0.0],
        [4.0, -1.0],
        [4.0, 1.0],
        [0.0, 0.0],
        [3.0, 2.0],
        [3.5, 0.0],
        [4.0, 3.0],
        [0.0, 4.0],
    ];
    for (o, faces) in [(twice(2.0), 0), (twice(-2.0), 2), (across, 0)] {
        let (mut m, loops) = walls(&[&o]).unwrap();
        let r = fill_loops(&mut m, &loops, [0.0, 0.0, 1.0]);
        m.validate().unwrap();
        assert_eq!(r.faces.len(), faces, "{o:?}");
        assert_eq!(r.unfilled > 0, faces == 0, "{o:?}");
        assert_eq!(r.unchecked, 0);
    }
}

/// A mesh with `outline` as edges across its middle (z = 0.5), whose equal
/// points are one vertex: a saddle, where the walls above join the corners
/// that the walls below keep apart. The plane there cuts nothing, and gives
/// loops that share these vertices. `None` if two edges would join the same
/// two points.
fn saddle(outline: &[[f32; 2]], other_way: bool) -> Option<Mesh> {
    let n = outline.len();
    // The outline's corners at each point, and the point of each corner.
    let mut at: Vec<Vec<usize>> = Vec::new();
    let mut of: Vec<usize> = Vec::new();
    for (i, q) in outline.iter().enumerate() {
        let k = at.iter().position(|c| outline[c[0]] == *q);
        let k = k.unwrap_or_else(|| {
            at.push(Vec::new());
            at.len() - 1
        });
        at[k].push(i);
        of.push(k);
    }
    let mut p: Vec<Point3> = at
        .iter()
        .map(|c| [outline[c[0]][0], outline[c[0]][1], 0.5])
        .collect();
    let (below, above) = (p.len(), p.len() + n);
    p.extend(outline.iter().map(|q| [q[0], q[1], 0.0]));
    p.extend(outline.iter().map(|q| [q[0], q[1], 1.0]));
    // The corner at the same point whose way out shares an edge going up
    // with the way into corner `j`.
    let joined = |j: usize| {
        let c = &at[of[j]];
        let k = c.iter().position(|&x| x == j).unwrap();
        c[(k + if other_way { c.len() - 1 } else { 1 }) % c.len()]
    };
    let mut ways = std::collections::HashSet::new();
    let mut f: Vec<[u32; 4]> = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        let (a, b) = (of[i], of[j]);
        if a == b || !ways.insert((a.min(b), a.max(b))) {
            return None;
        }
        f.push([b, a, below + i, below + j].map(|v| v as u32));
        f.push([a, b, above + joined(j), above + i].map(|v| v as u32));
    }
    let m = Mesh::from_polygons(&p, &f).unwrap();
    m.validate().unwrap();
    assert_eq!(m.num_vertices(), p.len(), "one vertex per point");
    Some(m)
}

/// Passes (1, 3) twice, and its edge from (1, 4) down to (1, 0) runs through
/// that point too, under the edge that comes back up to it. Rejoined at the
/// vertex this stays open; the loops as `walls` has them fill.
const EDGE_BACK_TO_A_CORNER: [[f32; 2]; 7] = [
    [4.0, 0.0],
    [1.0, 3.0],
    [4.0, 2.0],
    [1.0, 4.0],
    [1.0, 0.0],
    [1.0, 3.0],
    [0.0, 1.0],
];

#[test]
fn edges_on_each_other_at_a_shared_vertex_do_not_keep_the_cap_open() {
    use crate::ops::fill_loops::fill_loops;
    let _limit = TimeLimit::new("edges on each other", 60);
    let (mut m, loops) = walls(&[&EDGE_BACK_TO_A_CORNER]).unwrap();
    let alone = fill_loops(&mut m, &loops, [0.0, 0.0, 1.0]);
    m.validate().unwrap();
    assert_eq!(alone.unfilled, 0, "{alone:?}");
    // Nor when another part of the mesh has a loop that can't be filled.
    let crossed = [[20.0, 0.0], [24.0, 3.0], [24.0, 0.0], [20.0, 4.0]];
    let (mut m, loops) = walls(&[&EDGE_BACK_TO_A_CORNER, &crossed]).unwrap();
    let r = fill_loops(&mut m, &loops, [0.0, 0.0, 1.0]);
    m.validate().unwrap();
    assert_eq!((r.unfilled, r.unchecked), (1, 0), "{r:?}");
    assert_eq!(r.faces.len(), alone.faces.len());
    let open: Vec<f32> = (m.boundary_loops().iter().flatten())
        .map(|&h| m.position(m.from_vertex(h)))
        .filter(|p| p[2] == 1.0)
        .map(|p| p[0])
        .collect();
    assert_eq!(open.len(), 4, "only the crossed outline");
    assert!(open.iter().all(|&x| x >= 20.0));
}

/// Of the cap `faces`: twice the area lying on other parts, and twice the
/// area turned back.
fn cap_faults(m: &Mesh, faces: &[FaceId]) -> (f64, f64) {
    let t = cap_triangles(m, faces, &|p| [p[0] as f64, p[1] as f64]);
    let back = (t.iter())
        .map(|[p, q, w]| {
            let a = (q[0] - p[0]) * (w[1] - p[1]) - (q[1] - p[1]) * (w[0] - p[0]);
            (-a).max(0.0)
        })
        .sum();
    (2.0 * doubled(&t), back)
}

/// Sorts `faces` made over `loops` by the loops they belong to: loops that
/// share a vertex, directly or through others, are together.
fn by_joined_loops(m: &Mesh, faces: &[FaceId], loops: &[Vec<VertId>]) -> Vec<Vec<FaceId>> {
    use std::collections::HashMap;
    let mut group: Vec<usize> = (0..loops.len()).collect();
    let mut first: HashMap<u32, usize> = HashMap::new();
    for (k, l) in loops.iter().enumerate() {
        for v in l {
            let (a, b) = (group[*first.entry(v.0).or_insert(k)], group[k]);
            for g in &mut group {
                if *g == a.max(b) {
                    *g = a.min(b);
                }
            }
        }
    }
    let bits = |v: VertId| m.position(v).map(f32::to_bits);
    let place: HashMap<[u32; 3], usize> = (loops.iter().enumerate())
        .flat_map(|(k, l)| l.iter().map(move |&v| (v, k)))
        .map(|(v, k)| (bits(v), k))
        .collect();
    let mut out = vec![Vec::new(); loops.len()];
    for &f in faces {
        // Copied vertices are not in the loops: these go by their place.
        let vs: Vec<VertId> = m.face_vertices(f).collect();
        let k = (vs.iter().find_map(|v| first.get(&v.0)))
            .or_else(|| vs.iter().find_map(|&v| place.get(&bits(v))))
            .unwrap();
        out[group[*k]].push(f);
    }
    out.retain(|g| !g.is_empty());
    out
}

#[test]
fn a_saddle_in_the_plane_gets_a_cap_for_each_corner_at_its_vertex() {
    // Three triangles that meet at the origin, one after the other: the
    // walls above can join their corners in two ways.
    let o = [
        [0.0, 0.0],
        [2.0, 0.0],
        [2.0, 1.0],
        [0.0, 0.0],
        [-1.0, 2.0],
        [-2.0, 1.0],
        [0.0, 0.0],
        [-1.0, -2.0],
        [1.0, -2.0],
    ];
    assert_ne!(saddle(&o, false), saddle(&o, true));
    for other_way in [false, true] {
        let mut m = saddle(&o, other_way).unwrap();
        let c = opts(true, false, true);
        let r = bisect(&mut m, [0.0, 0.0, 0.5], [0.0, 0.0, 1.0], &c).unwrap();
        m.validate().unwrap();
        assert_eq!((r.unfilled_loops, r.fill_faces.len()), (0, 3));
        // The walls below hang together at the edges going down from the
        // vertex, so it stays one part, open only at the bottom.
        assert_eq!((m.shells().len(), m.boundary_loops().len()), (1, 1));
    }
}

/// Random outlines that touch and cross themselves (`cargo test --release
/// outline_soak -- --ignored --nocapture`): corners on a small grid, some
/// with edges split up, some of them turned, and curves of many points; at
/// the origin and far away. Each as a prism cut in the middle ("cut"), as a
/// cut with equal points as one vertex ("saddle"), and that way as loops for
/// `fill_loops` directly ("one vertex"; "edges joined" where the outline
/// runs along an edge both ways, which can leave loops that share nothing:
/// these are not checked against each other). `MESHFORGE_SOAK` sets the
/// number of outlines.
#[test]
#[ignore = "long: run by hand"]
fn outline_soak() {
    use crate::ops::fill_loops::fill_loops;
    use std::collections::BTreeMap;
    let count: u64 = std::env::var("MESHFORGE_SOAK")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(100_000);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()) as u64;
    let run = |t: u64| {
        let mut out: BTreeMap<String, u64> = BTreeMap::new();
        let limit = TimeLimit::new("outline_soak", 10);
        for i in (t..count).step_by(threads as usize) {
            limit.next(i);
            let mut x = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x0BAD_5EED;
            let mut next = |n: u64| {
                x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = x;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                (z ^ (z >> 31)) % n
            };
            let far = [0.0, 0.0, 30.0, 1000.0][next(4) as usize];
            let (kind, mut o): (&str, Vec<[f64; 2]>) = if next(20) == 0 {
                // Curves that go round more than once or cross themselves.
                let n = [60, 300, 800][next(3) as usize];
                let (a, b) = (1 + next(3), 2 + next(3));
                let (r, start) = (next(9) as f64 / 4.0, next(100) as f64);
                let o = (0..n).map(|k| {
                    let t = std::f64::consts::TAU * (k as f64 + 0.5 * (n % 7) as f64 + start)
                        / n as f64;
                    let (s, u) = ((a as f64 * t).sin(), (a as f64 * t).cos());
                    let (p, q) = ((b as f64 * t).sin(), (b as f64 * t).cos());
                    [(u + r * q) / 3.0, (s + r * p) / 3.0]
                });
                ("curve", o.collect())
            } else {
                let (n, g) = (4 + next(9), 4 + next(5));
                let mut o: Vec<[f64; 2]> = Vec::new();
                while (o.len() as u64) < n {
                    let q = [next(g) as f64, next(g) as f64];
                    if o.last() != Some(&q) && !(o.len() as u64 == n - 1 && o[0] == q) {
                        o.push(q);
                    }
                }
                let split = [1, 1, 2, 5][next(4) as usize];
                let m = o.len();
                let o: Vec<[f64; 2]> = (0..m * split)
                    .map(|k| {
                        let (a, b) = (o[k / split], o[(k / split + 1) % m]);
                        let t = (k % split) as f64 / split as f64;
                        [0, 1].map(|x| a[x] + (b[x] - a[x]) * t)
                    })
                    .collect();
                ("grid", o)
            };
            let turned = next(2) == 0;
            if turned {
                let (s, c) = (next(1000) as f64).sin_cos();
                o = o
                    .iter()
                    .map(|q| [q[0] * c - q[1] * s, q[0] * s + q[1] * c])
                    .collect();
            }
            let area: f64 = (0..o.len())
                .map(|k| (o[k], o[(k + 1) % o.len()]))
                .map(|(a, b)| a[0] * b[1] - a[1] * b[0])
                .sum();
            if area < 0.0 {
                o.reverse();
            }
            let o: Vec<[f32; 2]> = o.iter().map(|q| q.map(|x| (x + far) as f32)).collect();
            let around: f64 = (0..o.len())
                .map(|k| (o[k], o[(k + 1) % o.len()]))
                .map(|(a, b)| ((a[0] - b[0]).abs() + (a[1] - b[1]).abs()) as f64)
                .sum();
            let most = o
                .iter()
                .flatten()
                .fold(1.0f64, |a, x| a.max(x.abs() as f64));
            let slack = 8.0 * f32::EPSILON as f64 * most * around;
            // A triangle turned back lies on two others, which lie on each
            // other: three pairs.
            let folds = |m: &Mesh, faces: &[FaceId]| {
                let (twice, back) = cap_faults(m, faces);
                twice > 3.003 * slack || back > 1.001 * slack
            };
            let mut cases = vec![("cut", prism(&o), None)];
            if o.len() <= 60 {
                if let Some(m) = saddle(&o, i % 2 == 0) {
                    cases.push(("saddle", m, None));
                }
                if let Some((m, loops)) = walls(&[&o]) {
                    let left: usize = loops.iter().map(Vec::len).sum();
                    let way = if left == o.len() {
                        "one vertex"
                    } else {
                        "edges joined"
                    };
                    cases.push((way, m, Some(loops)));
                }
            }
            for (way, mut m, loops) in cases {
                let (faces, open, unsure) = match &loops {
                    None => {
                        let c = opts(true, false, true);
                        let r = bisect(&mut m, [0.0, 0.0, 0.5], [0.0, 0.0, 1.0], &c).unwrap();
                        (r.fill_faces, r.unfilled_loops, r.unchecked_caps)
                    }
                    Some(l) => {
                        let r = fill_loops(&mut m, l, [0.0, 0.0, 1.0]);
                        (r.faces, r.unfilled, r.unchecked)
                    }
                };
                m.validate().unwrap();
                let apart = |loops: &Vec<Vec<VertId>>| {
                    let parts = by_joined_loops(&m, &faces, loops);
                    parts.iter().all(|f| !folds(&m, f))
                };
                let what = match (folds(&m, &faces), open > 0, unsure > 0) {
                    (true, _, true) => "folds, unchecked",
                    (true, ..) if way == "edges joined" && loops.as_ref().is_some_and(apart) => {
                        "only loops sharing no vertex lie on each other"
                    }
                    (true, true, false) => "SILENT beside an open loop",
                    (true, false, false) => "SILENT",
                    (false, true, _) => "open",
                    (false, false, true) => "fine, unchecked",
                    (false, false, false) => "fine",
                };
                if what.starts_with("SILENT") {
                    println!("OUTLINE {i} {way} {what}: {o:?}");
                }
                *out.entry(format!("{way} | {kind} | at {far} | {what}"))
                    .or_default() += 1;
            }
        }
        out
    };
    let mut all: BTreeMap<String, u64> = BTreeMap::new();
    std::thread::scope(|s| {
        let run = &run;
        let hs: Vec<_> = (0..threads).map(|t| s.spawn(move || run(t))).collect();
        for h in hs {
            for (k, n) in h.join().unwrap() {
                *all.entry(k).or_default() += n;
            }
        }
    });
    let mut silent = 0;
    for (k, n) in &all {
        println!("OUTLINES {k}: {n}");
        silent += if k.contains("SILENT") { *n } else { 0 };
    }
    assert_eq!(silent, 0);
}

/// A closed body under a height field: rings of 12 points around the z
/// axis (radius, height by index), a top centre at height `top`.
fn heights(top: f32, rings: &[(f32, &dyn Fn(usize) -> f32)]) -> Mesh {
    let mut p: Vec<Point3> = vec![[0.0, 0.0, top]];
    for (r, z) in rings {
        p.extend((0..12).map(|k| {
            let a = (k as f32 + 0.5) * std::f32::consts::TAU / 12.0;
            [r * a.cos(), r * a.sin(), z(k)]
        }));
    }
    let below = p.len() as u32;
    p.push([0.0, 0.0, -3.0]);
    let mut faces: Vec<Vec<u32>> = Vec::new();
    for k in 0..12u32 {
        let l = (k + 1) % 12;
        faces.push(vec![0, 1 + k, 1 + l]);
        for r in 1..rings.len() as u32 {
            let (a, b) = (12 * r - 11, 12 * r + 1);
            faces.push(vec![a + k, b + k, b + l]);
            faces.push(vec![a + k, b + l, a + l]);
        }
        let a = below - 12;
        faces.push(vec![below, a + l, a + k]);
    }
    Mesh::from_polygons(&p, &faces).unwrap()
}

#[test]
fn three_loops_at_one_vertex_each_get_a_cap() {
    // Three hills around the centre, which lies in the plane.
    let m = heights(0.0, &[(1.0, &|k| if k % 4 < 2 { 0.5 } else { -0.5 })]);
    let (pt, n) = ([0.0; 3], [0.0, 0.0, 1.0]);
    assert_eq!(halves_fault(&m, pt, n, 1e-4), None);
    for (inner, outer, parts, copies) in [(true, false, 3, 2), (false, true, 1, 0)] {
        let mut a = m.clone();
        let nv = m.vertex_slots();
        let r = bisect(&mut a, pt, n, &opts(true, inner, outer)).unwrap();
        a.validate().unwrap();
        assert_eq!(r.fill_faces.len(), 3);
        assert_eq!(a.shells().len(), parts);
        let at = |v: &&VertId| v.index() >= nv && a.position(**v) == [0.0; 3];
        assert_eq!(r.new_vertices.iter().filter(at).count(), copies);
    }
}

#[test]
fn an_outline_touching_its_hole_fills_around_it() {
    // A ring-shaped hill whose crest dips to the plane at one vertex: there
    // the cut's outline and the hole inside it meet.
    let crest = |k: usize| if k == 0 { 0.0 } else { 0.5 };
    let m = heights(-1.0, &[(1.0, &crest), (2.0, &|_| -0.5)]);
    let (pt, n) = ([0.0; 3], [0.0, 0.0, 1.0]);
    assert_eq!(halves_fault(&m, pt, n, 1e-4), None);
    for (inner, outer) in [(true, false), (false, true)] {
        let mut a = m.clone();
        let r = bisect(&mut a, pt, n, &opts(true, inner, outer)).unwrap();
        a.validate().unwrap();
        assert!(closed(&a) && r.unfilled_loops == 0);
        assert!(!r.fill_faces.is_empty());
    }
}

#[test]
fn a_copied_vertex_keeps_its_skin_weights() {
    use crate::skin::{Influence, SkinWeights};
    let mut m = Mesh::torus(1.0, 0.4, 20, 10);
    let mut w = SkinWeights::new(m.vertex_slots());
    for v in 0..m.vertex_slots() {
        let a = 0.25 + 0.5 * v as f32 / m.vertex_slots() as f32;
        let infl = [(v as u16 % 7, a), (7 + v as u16 % 3, 1.0 - a)]
            .map(|(bone, weight)| Influence { bone, weight });
        w.set(v, &infl).unwrap();
    }
    m.weights = Some(w);
    let n = normalize([-0.21727008, 0.75950265, 0.09412519]);
    let pt = scale(n, 0.10348985);
    let mut copies = 0;
    for (inner, outer) in [(true, false), (false, true)] {
        let mut a = m.clone();
        let r = bisect(&mut a, pt, n, &opts(true, inner, outer)).unwrap();
        let (new, old) = (a.weights.as_ref().unwrap(), m.weights.as_ref().unwrap());
        for v in r.new_vertices {
            if a.position(v) == m.position(VertId(63)) {
                assert_eq!(new.get(v.index()), old.get(63));
                copies += 1;
            }
        }
    }
    assert_eq!(copies, 1);
}

/// Many random cuts (`cargo test --release bisect_soak -- --ignored
/// --nocapture`): shapes x sizes x places x kinds of plane. Prints the
/// faults per kind, by what is wrong first; `MESHFORGE_SOAK` sets the
/// number of planes.
#[test]
#[ignore = "long: run by hand"]
fn bisect_soak() {
    use std::collections::BTreeMap;
    let count: u64 = std::env::var("MESHFORGE_SOAK")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(200_000);
    let map = |m: &Mesh, k: f32, o: Vec3| {
        let mut m = m.clone();
        for p in &mut m.pos {
            *p = [p[0] * k + o[0], p[1] * k + o[1], p[2] * k + o[2]];
        }
        m
    };
    // A hollow ball: the inner sphere turned inside out.
    let shell = {
        let (a, b) = (Mesh::uv_sphere(1.0, 20, 10), Mesh::uv_sphere(0.7, 16, 8));
        let mut p = a.positions().to_vec();
        let mut f: Vec<Vec<u32>> = a
            .faces()
            .map(|f| a.face_vertices(f).map(|v| v.0).collect())
            .collect();
        let k = p.len() as u32;
        p.extend_from_slice(b.positions());
        f.extend(b.faces().map(|f| {
            let mut l: Vec<u32> = b.face_vertices(f).map(|v| v.0 + k).collect();
            l.reverse();
            l
        }));
        Mesh::from_polygons(&p, &f).unwrap()
    };
    let shapes = [
        ("sphere", Mesh::uv_sphere(1.0, 24, 12)),
        ("torus", Mesh::torus(1.0, 0.4, 20, 10)),
        ("cube", Mesh::cube(1.5)),
        ("thin torus", Mesh::torus(1.0, 0.05, 48, 8)),
        ("shell", shell),
        ("frame", Mesh::torus(1.0, 0.4, 4, 4)),
    ];
    // (size, offset, threshold)
    let places: [(&str, f32, Vec3, f32); 5] = [
        ("unit", 1.0, [0.0; 3], 1e-4),
        ("unit thr 0", 1.0, [0.0; 3], 0.0),
        ("x0.01", 0.01, [0.0; 3], 1e-6),
        ("x1000", 1000.0, [0.0; 3], 1e-4),
        ("at 100", 1.0, [100.0, -70.0, 40.0], 1e-4),
    ];
    let kinds = [
        "random",
        "axis-near",
        "vertex",
        "edge",
        "tangent",
        "3 vertices",
        "face",
    ];
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()) as u64;
    let run = |t: u64| {
        let mut out: BTreeMap<String, (u64, u64, Vec<String>)> = BTreeMap::new();
        let limit = TimeLimit::new("bisect_soak", 10);
        for i in (t..count).step_by(threads as usize) {
            limit.next(i);
            let mut x = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5DEE_CE66;
            let mut next = || {
                x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = x;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^ (z >> 31)
            };
            let (sn, shape) = &shapes[(next() % 6) as usize];
            let (pn, k, o, thr) = places[(next() % 5) as usize];
            let kind = kinds[(next() % 7) as usize];
            let mut u = || (next() >> 40) as f32 / (1u64 << 23) as f32 - 1.0;
            let mut n = [u(), u(), u()];
            if length(n) < 0.05 {
                continue;
            }
            let m = map(shape, k, o);
            let nv = m.pos.len() as f32;
            let pick = |r: f32| m.pos[(((r * 0.5 + 0.5) * nv) as usize).min(m.pos.len() - 1)];
            let pt = match kind {
                "vertex" => pick(u()),
                "3 vertices" => {
                    let (a, b, c) = (pick(u()), pick(u()), pick(u()));
                    n = cross(sub(b, a), sub(c, a));
                    a
                }
                "face" => {
                    let f = ((u() * 0.5 + 0.5) * m.num_faces() as f32) as usize % m.num_faces();
                    n = m.face_normal(FaceId(f as u32));
                    m.position(m.from_vertex(m.face_halfedge(FaceId(f as u32))))
                }
                "edge" => {
                    // The normal is square to one edge, the plane holds it.
                    let e = ((u() * 0.5 + 0.5) * m.he.len() as f32) as usize % m.he.len();
                    let (a, b) = (
                        m.pos[m.he[e].from as usize],
                        m.pos[m.he[e ^ 1].from as usize],
                    );
                    n = cross(n, sub(b, a));
                    a
                }
                _ => {
                    if kind == "axis-near" {
                        let a = (u() * 1.5 + 1.5) as usize % 3;
                        n = [n[0] * 0.01, n[1] * 0.01, n[2] * 0.01];
                        n[a] = 1.0;
                    }
                    let q = normalize(n);
                    let far = m
                        .pos
                        .iter()
                        .map(|p| dot(sub(*p, o), q))
                        .fold(0.0f32, f32::max);
                    let r = u();
                    let r = if kind == "tangent" {
                        1.0 - r.abs() * 0.002
                    } else {
                        r
                    };
                    let c = scale(q, far * r);
                    [c[0] + o[0], c[1] + o[1], c[2] + o[2]]
                }
            };
            if length(n) < 1e-12 {
                continue;
            }
            let n = normalize(n);
            let key = format!("{sn} | {pn} | {kind}");
            out.entry(key.clone()).or_default().0 += 1;
            if let Some(w) = halves_fault(&m, pt, n, thr) {
                let e = out.entry(key).or_default();
                e.1 += 1;
                if e.2.len() < 2 {
                    e.2.push(format!("{w}: point {pt:?} normal {n:?}"));
                }
                let what = w.split([' ', ',']).next().unwrap_or_default();
                out.entry(format!("all: {what}")).or_default().1 += 1;
            }
        }
        out
    };
    let parts: Vec<_> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads)
            .map(|t| {
                let run = &run;
                s.spawn(move || run(t))
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut all: BTreeMap<String, (u64, u64, Vec<String>)> = BTreeMap::new();
    for (k, (n, bad, ex)) in parts.into_iter().flatten() {
        let e = all.entry(k).or_default();
        e.0 += n;
        e.1 += bad;
        e.2.extend(ex);
    }
    let (mut n, mut bad) = (0, 0);
    for (k, v) in &all {
        if !k.starts_with("all: ") {
            n += v.0;
            bad += v.1;
        }
        if v.1 > 0 {
            println!("SOAK {k}: {} of {}", v.1, v.0);
            for x in v.2.iter().take(2) {
                println!("    {x}");
            }
        }
    }
    println!("SOAK total: {bad} of {n} planes at fault");
}
