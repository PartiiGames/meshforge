//! Chains of bisect, knife, fill, bridge, smooth and shrink/fatten on small primitives (open and closed, moved
//! and scaled), with arbitrary planes, thresholds and polylines. Checks
//! after every op: the mesh validates and is NaN-free; a closed mesh cut
//! without clearing stays closed with the same volume; clearing one side
//! with fill leaves a closed mesh when every loop was filled; the face
//! predictors the budget uses are upper bounds.
#![no_main]

mod common;

use common::{any_primitive, check_mesh, is_closed, transform, volume, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::ops::{
    bisect, bridge_loops, fill_holes, grid_fill, knife_project, predict_bisect_faces,
    predict_bridge_faces, predict_knife_faces, shrink_fatten, signed_volume, smooth_vertices,
    BisectOptions, BridgeOptions, KnifeOptions, SmoothOptions,
};
use meshforge::{FaceId, VertId};

const MAX_FACES: usize = 20_000;

/// True if every face lies in its own plane (within 1e-6 of the mesh size).
fn planar(m: &meshforge::Mesh) -> bool {
    let s = m
        .bounding_box()
        .map(|b| b.size().iter().fold(0f32, |a, &x| a.max(x)))
        .unwrap_or(1.0)
        .max(1e-12);
    m.faces().all(|f| {
        let n = m.face_normal(f);
        let c = m.face_centroid(f);
        m.face_vertices(f).all(|v| {
            let p = m.position(v);
            ((p[0] - c[0]) * n[0] + (p[1] - c[1]) * n[1] + (p[2] - c[2]) * n[2]).abs() <= 1e-6 * s
        })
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
        if b.u8() % 5 == 0 {
            // Smooth or shrink/fatten a subset: positions only.
            let nv = m.vertex_slots();
            let sel: Option<Vec<VertId>> = if b.bool() {
                None
            } else {
                Some(
                    common::subset(&mut b, nv)
                        .into_iter()
                        .map(|i| VertId::new(i as u32))
                        .collect(),
                )
            };
            let (nf, ne) = (m.num_faces(), m.num_edges());
            let what;
            if b.bool() {
                let o = SmoothOptions {
                    factor: b.finite_in(0.0, 1.0),
                    repeat: 1 + b.below(8) as u32,
                    axes: [b.bool(), b.bool(), b.bool()],
                    preserve_volume: b.bool(),
                    pin_boundary: b.bool(),
                };
                what = format!("step {step} smooth {o:?}");
                let r = smooth_vertices(&mut m, sel.as_deref(), &o);
                if o.preserve_volume
                    && r.volume_unkept == 0
                    && vol.abs() > 1e-6 * (s as f64).powi(3)
                {
                    let v = signed_volume(&m);
                    assert!(
                        (v - r.volume_before).abs()
                            <= 1e-3 * r.volume_before.abs() + 1e-4 * (s as f64).powi(3),
                        "{what}: volume {} -> {v}",
                        r.volume_before
                    );
                }
            } else {
                let d = s * b.finite_in(-0.5, 0.5);
                let even = b.bool();
                what = format!("step {step} shrink_fatten {d} {even}");
                shrink_fatten(&mut m, sel.as_deref(), d, even);
            }
            check_mesh(&m, &what);
            assert_eq!(
                (m.num_faces(), m.num_edges()),
                (nf, ne),
                "{what}: topology changed"
            );
        } else if b.u8() % 3 == 0 {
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
            match b.u8() % 3 {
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
                1 => {
                    let span = if b.bool() { None } else { Some(1 + b.below(8)) };
                    let _ = grid_fill(&mut m, loops[0], span, b.below(16));
                }
                _ => {
                    if loops.len() >= 2 {
                        let o = BridgeOptions {
                            cuts: b.below(4) as u32,
                            twist: b.below(5) as i32 - 2,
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
        } else if b.bool() {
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
                            "{what}: volume {vol} -> {v}"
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
        } else {
            let n = 2 + b.below(6);
            let pts: Vec<[f32; 3]> = (0..n).map(|_| pt(&mut b)).collect();
            let o = KnifeOptions {
                direction: [
                    b.finite_in(-1.0, 1.0),
                    b.finite_in(-1.0, 1.0),
                    b.finite_in(-1.0, 1.0),
                ],
                closed: n >= 3 && b.bool(),
                through: b.bool(),
                threshold: b.finite_in(0.0, 0.01) * s,
            };
            let what = format!("step {step} knife {o:?} {pts:?}");
            let pred = predict_knife_faces(&m, &pts, &o);
            match knife_project(&mut m, &pts, &o) {
                Ok(_) => {
                    check_mesh(&m, &what);
                    let pred = pred.expect("predictor accepts what the op accepts");
                    assert!(
                        m.num_faces() as u64 <= pred,
                        "{what}: {} > predicted {pred}",
                        m.num_faces()
                    );
                    if closed {
                        assert!(is_closed(&m), "{what}: knife opened the mesh");
                    }
                }
                Err(_) => assert!(pred.is_none(), "{what}: refused but predicted"),
            }
        }
    }
});
