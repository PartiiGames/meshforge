//! `tidy` on boolean results and on triangulated primitives, with random
//! face materials and angle tolerances. Checks: the result validates, keeps
//! the boundary-loop count and Euler characteristic (closed stays closed),
//! no vertex moved (every output position is an input position), the
//! volume of closed meshes is unchanged, the face count never grows, every
//! material survives on as many or fewer faces, and a second tidy changes
//! nothing (idempotent).
#![no_main]

mod common;

use common::{any_primitive, check_mesh, closed_primitive, is_closed, transform, volume, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::attr::{AttrData, AttrDomain, MATERIAL};
use meshforge::ops::{boolean, tidy, BooleanOp, BooleanOptions, TidyOptions};
use meshforge::Mesh;
use std::collections::HashSet;

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let flags = b.u8();
    let mut m = if flags & 1 != 0 {
        let mut a = closed_primitive(&mut b);
        transform(&mut a, &mut b);
        let mut c = closed_primitive(&mut b);
        transform(&mut c, &mut b);
        let op = [BooleanOp::Union, BooleanOp::Difference, BooleanOp::Intersection]
            [(flags >> 1) as usize % 3];
        let opts = BooleanOptions {
            max_faces: Some(20_000),
            ..Default::default()
        };
        match boolean(&a, &c, op, &opts) {
            Ok(r) => r,
            Err(_) => return,
        }
    } else {
        let mut a = any_primitive(&mut b);
        transform(&mut a, &mut b);
        a
    };
    if flags & 0x10 != 0 {
        // Everything as triangles (an imported triangle mesh).
        match Mesh::from_triangles(m.positions(), &m.to_triangles().concat()) {
            Ok(t) if t.validate().is_ok() => m = t,
            _ => return,
        }
    }
    if flags & 0x20 != 0 {
        let n = m.face_slots();
        let mats: Vec<i32> = (0..n).map(|_| (b.u8() % 3) as i32).collect();
        m.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(mats)).unwrap();
    }
    if m.validate().is_err() {
        return;
    }
    let angle = [0.0, 0.5, 2.0, 10.0, 30.0][b.below(5)];
    let opts = TidyOptions {
        angle_deg: angle,
        dissolve_collinear: flags & 0x40 == 0,
        ..Default::default()
    };
    let before = m.clone();
    let r = tidy(&mut m, &opts);
    check_mesh(&m, "tidy result");
    assert_eq!(m.boundary_loops().len(), before.boundary_loops().len());
    assert_eq!(m.euler_characteristic(), before.euler_characteristic());
    assert!(m.num_faces() <= before.num_faces());
    assert_eq!(r.changed, m != before);
    let pos: HashSet<[u32; 3]> = before
        .positions()
        .iter()
        .map(|p| p.map(f32::to_bits))
        .collect();
    assert!(
        m.positions().iter().all(|p| pos.contains(&p.map(f32::to_bits))),
        "a vertex moved"
    );
    if is_closed(&before) {
        // Only vertices inside merged faces go, each within the angle
        // tolerance of the face's plane.
        let (v0, v1) = (volume(&before), volume(&m));
        let a: f64 = before.faces().map(|f| before.face_area(f) as f64).sum();
        let bb = before.bounding_box().unwrap();
        let diag = (0..3).map(|k| ((bb.max[k] - bb.min[k]) as f64).powi(2)).sum::<f64>().sqrt();
        let tol = a * diag * ((angle as f64).to_radians().sin() + 1e-5);
        assert!((v0 - v1).abs() <= tol, "volume {v0} -> {v1} (tolerance {tol})");
    }
    if let (Some(x), Some(y)) = (
        before.attr(AttrDomain::Face, MATERIAL).and_then(|d| d.as_i32()),
        m.attr(AttrDomain::Face, MATERIAL).and_then(|d| d.as_i32()),
    ) {
        for k in 0..3 {
            let c0 = before.faces().filter(|f| x[f.index()] == k).count();
            let c1 = m.faces().filter(|f| y[f.index()] == k).count();
            assert!(c1 <= c0 && (c0 == 0) == (c1 == 0), "material {k}: {c0} -> {c1} faces");
        }
    }
    let mut again = m.clone();
    let r2 = tidy(&mut again, &opts);
    assert!(!r2.changed, "tidy is not idempotent");
});
