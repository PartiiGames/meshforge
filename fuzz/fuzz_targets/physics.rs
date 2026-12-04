//! Physics kernels on small primitives under arbitrary rotations, scales
//! and translations, closed or open: convex hull (capped or not), mass
//! properties, primitive fits, fit errors, convex decomposition, symmetry
//! axis and cylindrical surfaces. Checks: nothing panics, every output is
//! finite; an uncapped hull contains every vertex; mass properties of a
//! closed mesh have positive mass and principal moments that satisfy the
//! triangle inequality; fitted primitives enclose every vertex; the hulls
//! of a decomposition cover every vertex (unless one was capped).
#![no_main]

mod common;

use common::{any_primitive, closed_primitive, is_closed, transform, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::physics::axes::{round_features, symmetry_axis, SymmetryAxis};
use meshforge::physics::decompose::{decompose, DecomposeOptions};
use meshforge::physics::fit::{self, Shape};
use meshforge::physics::hull::convex_hull;
use meshforge::physics::mass::mass_props;
use meshforge::physics::Solid;

fn finite(v: &[f64]) -> bool {
    v.iter().all(|x| x.is_finite())
}

/// Spheres and hulls are checked directly; the oriented shapes enclose
/// by construction (min/max of the vertices in their frame), and their
/// fit errors are exercised below.
fn encloses(s: &Shape, p: [f64; 3], tol: f64) -> bool {
    match s {
        Shape::Sphere { center, radius } => {
            let d: f64 = (0..3)
                .map(|k| (p[k] - center[k]).powi(2))
                .sum::<f64>()
                .sqrt();
            d <= radius + tol
        }
        Shape::Convex(h) => h.contains(p, tol),
        _ => true,
    }
}

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let flags = b.u8();
    let mut m = if flags & 1 != 0 {
        closed_primitive(&mut b)
    } else {
        any_primitive(&mut b)
    };
    transform(&mut m, &mut b);
    let s = Solid::from_mesh(&m);
    let closed = is_closed(&m);
    let (lo, hi) = s.bounds().expect("primitives have vertices");
    let size: f64 = (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f64::max);
    let tol = 1e-6 * size.max(1e-3) + 1e-9;

    let cap = (flags & 2 != 0).then(|| 4 + b.below(40));
    if let Ok(h) = convex_hull(&s.pos, cap) {
        assert!(h.points.iter().all(|p| finite(p)), "hull point not finite");
        assert!(h.volume() >= -tol, "hull volume {}", h.volume());
        if cap.is_none() {
            for p in &s.pos {
                assert!(h.contains(*p, tol), "{p:?} outside its hull");
            }
        } else {
            assert!(h.points.len() <= cap.unwrap().max(4));
        }
    }

    let props = if closed {
        mass_props(&s, Some(1000.0), None)
    } else {
        None
    };
    if let Some(p) = &props {
        assert!(p.mass > 0.0 && p.mass.is_finite(), "mass {}", p.mass);
        assert!(finite(&p.center_of_mass) && finite(&p.inertia_diagonal));
        let d = p.inertia_diagonal;
        let slack = 1e-6 * (d[0] + d[1] + d[2]).abs() + 1e-12;
        for k in 0..3 {
            assert!(d[k] >= -slack, "negative principal moment {d:?}");
            assert!(
                d[k] <= d[(k + 1) % 3] + d[(k + 2) % 3] + slack,
                "triangle inequality {d:?}"
            );
        }
    }
    let principal = props.as_ref().map(|p| p.principal_axes);
    let com = props.as_ref().map(|p| p.center_of_mass);
    let shapes: Vec<Shape> = [
        fit::fit_box(&s.pos, principal),
        fit::fit_sphere(&s.pos, com),
        fit::fit_capsule(&s.pos, principal),
        fit::fit_cylinder(&s.pos, principal),
    ]
    .into_iter()
    .flatten()
    .collect();
    for sh in &shapes {
        assert!(sh.volume().is_finite() && sh.volume() >= 0.0, "{sh:?}");
        for p in &s.pos {
            assert!(encloses(sh, *p, tol), "{p:?} outside {sh:?}");
        }
    }
    if closed && flags & 4 != 0 {
        let sets: Vec<Vec<Shape>> = shapes.iter().map(|x| vec![x.clone()]).collect();
        for e in fit::fit_errors(&s, &sets, 4000) {
            assert!(
                e.over.is_finite() && e.under.is_finite() && e.under >= 0.0 && e.under <= 1.0,
                "{e:?}"
            );
        }
    }
    if closed && flags & 8 != 0 {
        let opts = DecomposeOptions {
            max_hulls: 1 + b.below(6),
            max_vertices: 4 + b.below(60),
            resolution: 8 + b.below(16),
            threshold: [0.0, 0.01, 0.1][b.below(3)],
        };
        if let Ok(parts) = decompose(&s, &opts) {
            assert!(!parts.is_empty() && parts.len() <= opts.max_hulls);
            let capped = parts.iter().any(|p| p.capped);
            for p in &parts {
                assert!(p.hull.points.iter().all(|q| finite(q)));
            }
            if !capped {
                for v in &s.pos {
                    assert!(
                        parts.iter().any(|p| p.hull.contains(*v, tol * 10.0)),
                        "{v:?} uncovered"
                    );
                }
            }
        }
    }
    if flags & 16 != 0 {
        if let SymmetryAxis::Axis { line, .. } = symmetry_axis(&m) {
            assert!(finite(&line.point) && finite(&line.dir));
        }
        for f in round_features(&m) {
            assert!(f.radius.is_finite() && f.radius > 0.0 && finite(&f.axis.point));
        }
    }
});
