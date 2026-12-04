//! Booleans of two closed primitives under arbitrary rotations, positive
//! scales and translations (on a coarse grid, so coplanar faces, shared
//! edges and touching solids are common). Checks on success: the result
//! validates, is NaN-free and closed (watertight), respects `max_faces`,
//! and its volume is consistent with the operation (union >= each operand,
//! intersection <= each, difference <= A), within a small tolerance.
#![no_main]

mod common;

use common::{check_mesh, closed_primitive, is_closed, transform, volume, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::ops::{boolean_with_report, BooleanError, BooleanOp, BooleanOptions};

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let flags = b.u8();
    let mut a = closed_primitive(&mut b);
    transform(&mut a, &mut b);
    let mut m = closed_primitive(&mut b);
    transform(&mut m, &mut b);
    if flags & 0x40 != 0 {
        // B is A moved: coplanar and coincident faces everywhere.
        m = a.clone();
        let d = [
            b.finite_in(-0.5, 0.5),
            b.finite_in(-0.5, 0.5),
            b.finite_in(-0.5, 0.5),
        ];
        for p in m.positions_mut() {
            *p = [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
        }
    }
    let op = [
        BooleanOp::Union,
        BooleanOp::Difference,
        BooleanOp::Intersection,
    ][flags as usize % 3];
    let max_faces = (flags & 0x80 != 0).then(|| 50 + b.below(2000));
    let opts = BooleanOptions {
        triangulate_all: flags & 0x08 != 0,
        delaunay: flags & 0x10 == 0,
        max_faces,
        tidy: flags & 0x20 != 0,
    };
    let (va, vb) = (volume(&a), volume(&m));
    assert!(va > 0.0 && vb > 0.0, "operands must be positively oriented");
    match boolean_with_report(&a, &m, op, &opts) {
        Ok(out) => {
            let r = &out.mesh;
            check_mesh(r, "boolean result");
            assert!(is_closed(r), "{op:?}: result has boundary edges");
            if let Some(limit) = max_faces {
                assert!(
                    r.num_faces() <= limit,
                    "{op:?}: {} faces over max_faces {limit}",
                    r.num_faces()
                );
            }
            assert!(
                r.num_faces() <= out.stats.face_bound || max_faces.is_none(),
                "{op:?}: {} faces over the bound {}",
                r.num_faces(),
                out.stats.face_bound
            );
            let v = volume(r);
            let tol = 1e-3 * (va + vb) + 1e-6;
            match op {
                BooleanOp::Union => assert!(
                    v >= va.max(vb) - tol && v <= va + vb + tol,
                    "union volume {v} vs {va}, {vb}"
                ),
                BooleanOp::Intersection => assert!(
                    v >= -tol && v <= va.min(vb) + tol,
                    "intersection volume {v} vs {va}, {vb}"
                ),
                BooleanOp::Difference => assert!(
                    v >= va - vb - tol && v <= va + tol,
                    "difference volume {v} vs {va}, {vb}"
                ),
            }
        }
        Err(BooleanError::NotClosed { .. }) | Err(BooleanError::NonFinite { .. }) => {
            panic!("closed, finite operands were refused")
        }
        Err(_) => {}
    }
});
