//! Chains of bisect, fill (n-gon, triangles, fan), grid fill, bridge (loops
//! and face regions) and dissolve (faces, edges, vertices, limited) on
//! small primitives (open and closed, moved and scaled), with arbitrary
//! planes and thresholds. Checks
//! after every op: the mesh validates and is NaN-free; a closed mesh cut
//! without clearing stays closed with the same volume; clearing one side
//! with fill leaves a closed mesh when every loop was filled; the face
//! predictors the budget uses are upper bounds.
#![no_main]

mod common;

use common::{any_primitive, check_mesh, is_closed, transform, volume, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::ops::{
    bisect, bridge_faces, bridge_loops, dissolve_edges, dissolve_faces, dissolve_verts, fill_fan,
    fill_holes, grid_fill, limited_dissolve, predict_bisect_faces, predict_bridge_faces,
    predict_bridge_faces_regions, BisectOptions, BridgeOptions,
};
use meshforge::{EdgeId, FaceId, VertId};

const MAX_FACES: usize = 20_000;

/// The mesh as OBJ text (positions round-trip exactly).
fn obj(m: &meshforge::Mesh) -> String {
    use std::fmt::Write;
    let mut t = String::new();
    let mut idx = vec![0usize; m.vertices().map(|v| v.index() + 1).max().unwrap_or(0)];
    for (i, v) in m.vertices().enumerate() {
        idx[v.index()] = i + 1;
        let p = m.position(v);
        let _ = writeln!(t, "v {:?} {:?} {:?}", p[0], p[1], p[2]);
    }
    for f in m.faces() {
        t.push('f');
        for v in m.face_vertices(f) {
            let _ = write!(t, " {}", idx[v.index()]);
        }
        t.push('\n');
    }
    t
}

/// True if every face lies in its own plane (within 1e-6 of the mesh size).
/// The plane is the one through three of the face's corners that are far
/// from collinear (not the Newell normal, which cancels for a skew outline
/// around a symmetric shape and for a flat figure-8): a skew face has no
/// plane, and its triangulated volume depends on where its outline is
/// split. Corners all on one line make a flat (zero-area) face.
fn planar(m: &meshforge::Mesh) -> bool {
    let s = m
        .bounding_box()
        .map(|b| b.size().iter().fold(0f32, |a, &x| a.max(x)))
        .unwrap_or(1.0)
        .max(1e-12) as f64;
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    m.faces().all(|f| {
        let ps: Vec<[f64; 3]> = m
            .face_vertices(f)
            .map(|v| m.position(v).map(|x| x as f64))
            .collect();
        let p0 = ps[0];
        let far = |q: &[f64; 3]| dot(sub(*q, p0), sub(*q, p0));
        let p1 = *ps.iter().max_by(|a, b| far(a).total_cmp(&far(b))).unwrap();
        let area = |q: &[f64; 3]| {
            let c = cross(sub(p1, p0), sub(*q, p0));
            dot(c, c)
        };
        let p2 = *ps
            .iter()
            .max_by(|a, b| area(a).total_cmp(&area(b)))
            .unwrap();
        let n = cross(sub(p1, p0), sub(p2, p0));
        let len = dot(n, n).sqrt();
        if len <= 1e-12 * s * s {
            return true;
        }
        let n = n.map(|x| x / len);
        ps.iter().all(|&q| dot(sub(q, p0), n).abs() <= 1e-6 * s)
    })
}

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let mut m = any_primitive(&mut b);
    if b.bool() {
        transform(&mut m, &mut b);
    }
    check_mesh(&m, "primitive");
    for step in 0..1 + b.below(4) {
        if m.num_faces() > MAX_FACES || m.num_faces() == 0 {
            return;
        }
        let closed = is_closed(&m);
        let vol = volume(&m);
        let flat = planar(&m);
        let bb = m.bounding_box().expect("faces");
        let c = bb.center();
        let s = bb.size().iter().fold(0f32, |a, &x| a.max(x)).max(1e-6);
        let pt = |b: &mut Bytes| {
            [
                c[0] + s * b.finite_in(-0.7, 0.7),
                c[1] + s * b.finite_in(-0.7, 0.7),
                c[2] + s * b.finite_in(-0.7, 0.7),
            ]
        };
        if b.u8() % 3 == 0 {
            // Open holes, then fill / grid fill / bridge them.
            let faces: Vec<FaceId> = m.faces().collect();
            for i in common::subset(&mut b, faces.len()).into_iter().take(8) {
                let _ = m.delete_face(faces[i], true);
            }
            check_mesh(&m, "holes");
            let loops: Vec<_> = m.boundary_loops().into_iter().map(|l| l[0]).collect();
            if loops.is_empty() {
                continue;
            }
            let before = m.num_faces();
            let what = format!("step {step} fill-kind");
            match b.u8() % 4 {
                0 => {
                    let (tri, beauty) = (b.bool(), b.bool());
                    let n: usize = loops.iter().map(|&h| m.loop_halfedges(h).count()).sum();
                    let r = fill_holes(&mut m, &loops, tri, beauty).expect("boundary loops");
                    // Triangles over n loop vertices with h holes: n + 2h - 2.
                    assert!(
                        r.faces.len() <= n + 2 * loops.len(),
                        "{what}: fill made too many faces"
                    );
                }
                3 => {
                    let n: usize = loops.iter().map(|&h| m.loop_halfedges(h).count()).sum();
                    let r = fill_fan(&mut m, &loops).expect("boundary loops");
                    assert!(r.faces.len() <= n, "{what}: fan made too many faces");
                    assert_eq!(
                        r.new_vertices.len() + r.unfilled,
                        loops.len(),
                        "{what}: fan centres"
                    );
                }
                1 => {
                    let span = if b.bool() { None } else { Some(1 + b.below(8)) };
                    let _ = grid_fill(&mut m, loops[0], span, b.below(16));
                }
                _ => {
                    if loops.len() >= 2 {
                        let o = BridgeOptions {
                            cuts: b.below(4) as u32,
                            twist: b.below(5) as i32 - 2,
                            ..Default::default()
                        };
                        let (na, nb) = (
                            m.loop_halfedges(loops[0]).count(),
                            m.loop_halfedges(loops[1]).count(),
                        );
                        if let Ok(r) = bridge_loops(&mut m, loops[0], loops[1], &o) {
                            assert!(
                                r.faces.len() as u64 <= predict_bridge_faces(na, nb, o.cuts),
                                "{what}: bridge count"
                            );
                        }
                    }
                }
            }
            check_mesh(&m, &what);
            assert!(m.num_faces() >= before, "{what}: faces lost");
        } else if b.u8() % 3 == 0 {
            // Dissolve faces / edges / vertices, limited dissolve, or bridge
            // two face sets: the mesh stays valid, closed stays closed.
            let faces: Vec<FaceId> = m.faces().collect();
            let pick = common::subset(&mut b, faces.len());
            let what = format!("step {step} dissolve-kind");
            let before = m.num_faces();
            match b.u8() % 5 {
                0 => {
                    let fs: Vec<FaceId> = pick.iter().map(|&i| faces[i]).collect();
                    let r = dissolve_faces(&mut m, &fs);
                    assert!(m.num_faces() <= before, "{what}: faces added");
                    assert!(r.faces.len() <= fs.len(), "{what}");
                }
                1 => {
                    let es: Vec<EdgeId> = pick
                        .iter()
                        .flat_map(|&i| m.face_halfedges(faces[i]).next().map(|h| h.edge()))
                        .collect();
                    dissolve_edges(&mut m, &es);
                    assert!(m.num_faces() <= before, "{what}: faces added");
                }
                2 => {
                    let vs: Vec<VertId> = pick
                        .iter()
                        .flat_map(|&i| m.face_vertices(faces[i]).next())
                        .collect();
                    dissolve_verts(&mut m, &vs);
                    assert!(m.num_faces() <= before, "{what}: faces added");
                }
                3 => {
                    limited_dissolve(&mut m, b.finite_in(0.0, 3.2));
                    assert!(m.num_faces() <= before, "{what}: faces added");
                }
                _ => {
                    let fs: Vec<FaceId> = pick.iter().map(|&i| faces[i]).collect();
                    let o = BridgeOptions {
                        cuts: b.below(3) as u32,
                        twist: b.below(5) as i32 - 2,
                        ..Default::default()
                    };
                    let pred = predict_bridge_faces_regions(&m, &fs, o.cuts);
                    let snapshot = m.num_faces();
                    match bridge_faces(&mut m, &fs, &o) {
                        Ok(_) => {
                            assert!(m.num_faces() as u64 <= pred, "{what}: bridge_faces count")
                        }
                        Err(_) => {
                            assert_eq!(m.num_faces(), snapshot, "{what}: refusal changed the mesh")
                        }
                    }
                }
            }
            check_mesh(&m, &what);
            if closed {
                assert!(is_closed(&m), "{what}: opened the mesh");
            }
        } else {
            let point = pt(&mut b);
            let normal = [
                b.finite_in(-1.0, 1.0),
                b.finite_in(-1.0, 1.0),
                b.finite_in(-1.0, 1.0),
            ];
            let side = b.u8() % 4;
            let o = BisectOptions {
                fill: b.bool(),
                clear_inner: side == 1 || side == 3,
                clear_outer: side == 2 || side == 3,
                threshold: if b.bool() {
                    1e-4
                } else {
                    b.finite_in(0.0, 0.01) * s
                },
            };
            let pred = predict_bisect_faces(&m, point, normal, &o);
            let what = format!("step {step} bisect {o:?} {point:?} {normal:?}");
            // The mesh before the cut, for the volume message (a unit test
            // can be built from it).
            let before = (closed && side == 0 && flat).then(|| m.clone());
            match bisect(&mut m, point, normal, &o) {
                Ok(r) => {
                    check_mesh(&m, &what);
                    assert!(
                        m.num_faces() as u64 <= pred,
                        "{what}: {} > predicted {pred}",
                        m.num_faces()
                    );
                    if closed && side == 0 {
                        assert!(is_closed(&m), "{what}: cut opened the mesh");
                    }
                    // Splitting a bent face changes its surface (in Blender
                    // too): the volume holds only when every face is flat.
                    if closed && side == 0 && flat {
                        let v = volume(&m);
                        assert!(
                            (v - vol).abs() <= 1e-3 * vol.abs() + 1e-4 * (s as f64).powi(3),
                            "{what}: volume {vol} -> {v}\nmesh before:\n{}",
                            before.as_ref().map(obj).unwrap_or_default()
                        );
                    }
                    if closed
                        && o.fill
                        && (side == 1 || side == 2)
                        && r.unfilled_loops == 0
                        && r.unsplit_faces == 0
                    {
                        assert!(is_closed(&m), "{what}: filled half is open");
                    }
                }
                Err(_) => assert!(normal.iter().all(|x| x.abs() < 1e-10), "{what}: refused"),
            }
        }
    }
});
