//! Chains of bisect and knife on small primitives (open and closed, moved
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
    bisect, knife_project, predict_bisect_faces, predict_knife_faces, BisectOptions, KnifeOptions,
};

const MAX_FACES: usize = 20_000;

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
        if b.bool() {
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
                        let v = volume(&m);
                        assert!(
                            (v - vol).abs() <= 1e-3 * vol.abs().max(1e-9) + 1e-9,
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
