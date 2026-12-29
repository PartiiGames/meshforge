use super::*;
use crate::ops::signed_volume;

fn params(points: Vec<Point3>, edges: Option<Vec<[u32; 2]>>, radius: f32) -> SkinParams {
    SkinParams {
        points,
        edges,
        radius,
        ..Default::default()
    }
}

fn build(p: &SkinParams) -> SkinMeshOutput {
    let o = skin_mesh(p, true).unwrap();
    o.mesh.validate().unwrap();
    assert!(o.mesh.boundary_loops().is_empty());
    assert!(signed_volume(&o.mesh) > 0.0);
    assert!(o.mesh.num_faces() as u64 <= predict_skin_faces(p));
    let s = o.skeleton.as_ref().unwrap();
    s.validate().unwrap();
    assert_eq!(s.len(), p.points.len());
    let w = o.mesh.skin_weights().unwrap();
    for v in o.mesh.vertices() {
        let t: f32 = w.get(v.index()).iter().map(|i| i.weight).sum();
        assert!((t - 1.0).abs() < 1e-6);
    }
    o
}

#[test]
fn a_straight_tube() {
    let o = build(&params(
        vec![[0.0; 3], [0.0, 0.0, 1.0], [0.0, 0.0, 2.0]],
        None,
        0.25,
    ));
    assert_eq!(o.mesh.num_faces(), 4 * 4 + 2);
    assert!(o.narrowed.is_empty());
    // A box 0.5 x 0.5, 2 long: it ends at the points, as in Blender.
    assert!((signed_volume(&o.mesh) - 0.25 * 2.0).abs() < 1e-5);
}

#[test]
fn a_point_is_a_cube_and_a_ring_closes() {
    let o = build(&params(vec![[1.0, 2.0, 3.0]], None, 0.5));
    assert_eq!(o.mesh.num_faces(), 6);
    assert!((signed_volume(&o.mesh) - 1.0).abs() < 1e-5);
    let n = 7u32;
    let pts = (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            [a.cos(), a.sin(), 0.3 * (2.0 * a).sin()]
        })
        .collect();
    let edges = (0..n).map(|i| [i, (i + 1) % n]).collect();
    let o = build(&params(pts, Some(edges), 0.1));
    assert_eq!(o.mesh.euler_characteristic(), 0);
    // Each edge is 0.87 or longer and 0.2 wide.
    assert!(o.mesh.num_faces() >= 28 * 4, "{}", o.mesh.num_faces());
}

#[test]
fn joints_are_clean_at_any_angle() {
    // Every star of 3 to 6 of these directions.
    let mut s = 11u64;
    let mut rnd = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    };
    let mut built = 0;
    for round in 0..300 {
        let k = 3 + round % 4;
        let mut pts = vec![[0.2, -0.1, 0.3]];
        while pts.len() <= k {
            pts.push([2.0 * rnd(), 2.0 * rnd(), 2.0 * rnd()]);
        }
        let edges = (1..=k as u32).map(|i| [0, i]).collect();
        let mut p = params(pts, Some(edges), 0.15);
        p.radii = Some((0..=k).map(|i| 0.05 + 0.04 * i as f32).collect());
        if p.validate().is_err() {
            continue;
        }
        let o = build(&p);
        assert_eq!(o.mesh.euler_characteristic(), 2);
        built += 1;
    }
    assert!(built > 280);
}

#[test]
fn axis_aligned_joints() {
    for dirs in [
        vec![[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        vec![
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, -1.0, 0.0],
        ],
        vec![
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ],
    ] {
        let k = dirs.len() as u32;
        let mut pts = vec![[0.0f32; 3]];
        pts.extend(dirs);
        let o = build(&params(pts, Some((1..=k).map(|i| [0, i]).collect()), 0.1));
        assert_eq!(o.mesh.euler_characteristic(), 2);
        assert!(o.narrowed.is_empty());
        let quads = o
            .mesh
            .faces()
            .filter(|&f| o.mesh.face_degree(f) == 4)
            .count();
        assert!(
            quads * 10 >= o.mesh.num_faces() * 6,
            "{quads} of {}",
            o.mesh.num_faces()
        );
    }
}

#[test]
fn short_edges_narrow_the_joint() {
    let p = params(
        vec![[0.0; 3], [0.2, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        Some(vec![[0, 1], [0, 2], [0, 3]]),
        0.25,
    );
    assert_eq!(build(&p).narrowed, vec![0]);
}

#[test]
fn refuses_bad_skeletons() {
    let p = |e: Vec<[u32; 2]>| {
        params(
            vec![[0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
            Some(e),
            0.1,
        )
    };
    let bad = |p: SkinParams, field: &str, has: &str| {
        let e = skin_mesh(&p, false).unwrap_err();
        assert_eq!(e.field, field, "{e}");
        assert!(e.reason.contains(has), "{e}");
    };
    bad(p(vec![[0, 3]]), "edges", "does not exist");
    bad(p(vec![[1, 1]]), "edges", "itself");
    bad(p(vec![[0, 1], [1, 0]]), "edges", "twice");
    bad(p(vec![[0, 1], [0, 2]]), "edges", "same direction");
    bad(params(vec![], None, 0.1), "points", "1..=");
    bad(params(vec![[0.0; 3]; 2], None, 0.1), "points", "same place");
    bad(params(vec![[f32::NAN; 3]], None, 0.1), "points", "finite");
    bad(params(vec![[0.0; 3]], None, 0.0), "radius", "> 0");
    let mut q = p(vec![[0, 1]]);
    q.radii = Some(vec![0.1]);
    bad(q, "radii", "one radius per point");
}

#[test]
fn one_face_per_side_without_even() {
    let mut p = params(vec![[0.0; 3], [0.0, 0.0, 9.0], [0.0, 3.0, 12.0]], None, 0.1);
    p.even = false;
    assert_eq!(build(&p).mesh.num_faces(), 10);
    p.even = true;
    let o = build(&p);
    assert_eq!(o.mesh.num_faces() as u64, 4 * (45 + 21) + 2);
    // Weights: along an edge its parent's joint alone.
    let w = o.mesh.skin_weights().unwrap();
    let v = o
        .mesh
        .vertices()
        .find(|&v| (o.mesh.position(v)[2] - 5.0).abs() < 0.11)
        .unwrap();
    assert_eq!(w.get(v.index()).len(), 1);
    assert_eq!(w.get(v.index())[0].bone, 0);
}
