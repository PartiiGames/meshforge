//! Knife cuts (over the surface, projected, by another mesh's outline) on
//! small primitives and on ones with merged, concave faces, moved up to far
//! from the origin, with arbitrary points, ends and thresholds. Checks after
//! every cut: the mesh validates and is NaN-free, a closed mesh stays
//! closed, a refused cut changes nothing, corners keep the UVs of where
//! they are, no face turns over or overlaps another (the area stays), and
//! the prediction the budget uses is an upper bound.
#![no_main]

mod common;

use common::{any_primitive, check_mesh, closed_primitive, is_closed, subset, transform, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::attr::{AttrData, AttrDomain, UV0};
use meshforge::math::Point3;
use meshforge::ops::{
    dissolve_faces, knife_project, knife_project_mesh, knife_surface, predict_knife_faces,
    predict_knife_surface_faces, KnifeEnds, KnifeOptions, KnifeProjectOptions,
};
use meshforge::{FaceId, HalfEdgeId, Mesh};

/// UVs that are a linear function of the position, seen from `c`.
fn plan(p: Point3, c: Point3) -> [f64; 2] {
    let d: [f64; 3] = std::array::from_fn(|k| p[k] as f64 - c[k] as f64);
    [d[0] + 0.3 * d[2], d[1] - 0.2 * d[2]]
}

/// Puts [`plan`] on every corner. Returns whether all faces are flat.
fn lay_out(m: &mut Mesh, c: Point3) -> bool {
    let uv: Vec<[f32; 2]> = (0..m.halfedge_slots() as u32)
        .map(HalfEdgeId::new)
        .map(|h| match m.is_halfedge_alive(h) {
            true => plan(m.position(m.from_vertex(h)), c).map(|x| x as f32),
            false => [0.0; 2],
        })
        .collect();
    m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv))
        .unwrap();
    let size = m
        .bounding_box()
        .map_or(0.0, |b| meshforge::math::length(b.size()));
    let flat = |f: FaceId| {
        let n = meshforge::math::normalize(m.face_newell(f));
        let p: Vec<Point3> = m.face_vertices(f).map(|v| m.position(v)).collect();
        p.iter().all(|&q| {
            let d = meshforge::math::dot(n, meshforge::math::sub(q, p[0]));
            d.abs() <= 1e-6 * size
        })
    };
    m.faces().all(flat)
}

/// After a cut of flat faces: every corner's UVs are still those of its
/// position and, with `area`, the faces cover what they did (one that is
/// turned over or overlaps adds to the sum), both to a few f32 steps.
fn kept(before: &Mesh, after: &Mesh, c: Point3, area: bool, what: &str) {
    let b = before.bounding_box().unwrap();
    let far = (b.min.iter().chain(&b.max)).fold(0.0f64, |a, x| a.max(x.abs() as f64));
    let size = meshforge::math::length(b.size()) as f64;
    let tol = 8.0 * far * f32::EPSILON as f64 + 1e-5 * size;
    let uv = after
        .attr(AttrDomain::Corner, UV0)
        .unwrap()
        .as_vec2()
        .unwrap();
    let sums = |m: &Mesh| {
        m.faces().fold((0.0f64, 0.0f64), |(s, round), f| {
            let p: Vec<Point3> = m.face_vertices(f).map(|v| m.position(v)).collect();
            let r: f64 = (0..p.len())
                .map(|i| {
                    meshforge::math::length(meshforge::math::sub(p[i], p[(i + 1) % p.len()])) as f64
                })
                .sum();
            let a = 0.5 * meshforge::math::length(m.face_newell(f)) as f64;
            (s + a, round + r)
        })
    };
    for f in after.faces() {
        for h in after.face_halfedges(f) {
            let p = after.position(after.from_vertex(h));
            let (u, q) = (uv[h.index()], plan(p, c));
            assert!(
                (0..2).all(|k| (u[k] as f64 - q[k]).abs() <= tol),
                "{what}: {f:?} at {p:?} has UV {u:?}, not {q:?}"
            );
        }
    }
    let ((a, _), (z, round)) = (sums(before), sums(after));
    assert!(
        !area || (z - a).abs() <= tol * round,
        "{what}: area {a} -> {z}, more than {} off",
        tol * round
    );
}

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    // Every other input is a flat grid, where turned-over faces show.
    let flat = b.bool();
    let mut m = if flat {
        Mesh::grid(1 + b.below(6) as u32, 1 + b.below(6) as u32, 2.0, 2.0)
    } else {
        any_primitive(&mut b)
    };
    if b.bool() {
        let fs: Vec<FaceId> = m.faces().collect();
        let some: Vec<FaceId> = subset(&mut b, fs.len())
            .into_iter()
            .map(|i| fs[i])
            .collect();
        dissolve_faces(&mut m, &some);
    }
    if !flat && b.bool() {
        transform(&mut m, &mut b);
    }
    let far = [0.0, 0.0, 100.0, 30_000.0][b.u8() as usize % 4];
    for p in m.positions_mut() {
        p[0] += far;
        p[1] -= 0.5 * far;
    }
    check_mesh(&m, "input");
    let Some(from) = m.bounding_box().map(|b| b.center()) else {
        return;
    };
    let planar = lay_out(&mut m, from);
    for step in 0..1 + b.below(3) {
        let Some(bb) = m
            .bounding_box()
            .filter(|_| (1..4000).contains(&m.num_faces()))
        else {
            return;
        };
        let (c, s) = (
            bb.center(),
            bb.size().iter().fold(1e-3f32, |a, &x| a.max(x)),
        );
        let n = 2 + b.below(12);
        let pts: Vec<[f32; 3]> = (0..n)
            .map(|_| std::array::from_fn(|k| c[k] + s * b.finite_in(-0.6, 0.6)))
            .collect();
        let closed = b.bool();
        let ends = [KnifeEnds::Trim, KnifeEnds::Extend, KnifeEnds::Join][b.u8() as usize % 3];
        let threshold = b.bool().then(|| s * b.finite_in(0.0, 0.01));
        let dir = if flat {
            [0.0, 0.0, -1.0]
        } else {
            std::array::from_fn(|_| b.finite_in(-1.0, 1.0))
        };
        let o = KnifeProjectOptions {
            direction: dir,
            through: b.bool(),
            closed,
            ends,
            threshold,
        };
        let over = KnifeOptions {
            closed,
            ends,
            threshold,
        };
        let kind = b.u8() % 3;
        let what = format!("step {step} kind {kind} {o:?} {pts:?}");
        let before = m.clone();
        let (most, r) = match kind {
            0 => (
                predict_knife_surface_faces(&m, &pts, &over),
                knife_surface(&mut m, &pts, &over),
            ),
            1 => (
                predict_knife_faces(&m, Ok(&pts), &o),
                knife_project(&mut m, &pts, &o),
            ),
            _ => {
                let mut cutter = closed_primitive(&mut b);
                for p in cutter.positions_mut() {
                    for k in 0..3 {
                        p[k] = c[k] + s * 0.4 * p[k];
                    }
                }
                (
                    predict_knife_faces(&m, Err(&cutter), &o),
                    knife_project_mesh(&mut m, &cutter, &o),
                )
            }
        };
        match r {
            Err(_) => assert_eq!(m, before, "{what}: a refused cut changed the mesh"),
            Ok(_) => {
                check_mesh(&m, &what);
                assert!(!is_closed(&before) || is_closed(&m), "{what}: opened");
                let most = most.expect("a cut that works is predicted");
                assert!(
                    m.num_faces() as u64 <= most,
                    "{what}: {} > {most}",
                    m.num_faces()
                );
                if planar {
                    // (A wide threshold moves the line, and slivers with it.)
                    kept(&before, &m, from, threshold.is_none(), &what);
                }
            }
        }
    }
});
