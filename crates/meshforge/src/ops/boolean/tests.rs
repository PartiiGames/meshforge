//! Boolean tests: fixed cases, degenerate configurations and proptests.
//!
//! Every result must validate, be closed (no boundary), have an even Euler
//! characteristic of at most twice its shell count, satisfy the volume
//! identities, and (on a sample) contain no crossing triangles.

use super::*;
use crate::attr::{AttrDomain, AttrKind, MATERIAL, UV0};
use crate::math::Point3;
use crate::weights::bvh::Bvh;
use proptest::prelude::*;

fn opts() -> BooleanOptions {
    BooleanOptions::default()
}

/// Signed volume by the divergence theorem (f64).
pub(crate) fn volume(m: &Mesh) -> f64 {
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

fn transformed(mut m: Mesh, rot: [f32; 3], scale: f32, t: [f32; 3]) -> Mesh {
    let (sx, cx) = rot[0].sin_cos();
    let (sy, cy) = rot[1].sin_cos();
    let (sz, cz) = rot[2].sin_cos();
    for p in m.positions_mut() {
        let [x, y, z] = p.map(|v| v * scale);
        let (y, z) = (cx * y - sx * z, sx * y + cx * z);
        let (x, z) = (cy * x + sy * z, -sy * x + cy * z);
        let (x, y) = (cz * x - sz * y, sz * x + cz * y);
        *p = [x + t[0], y + t[1], z + t[2]];
    }
    m
}

fn moved(m: Mesh, t: [f32; 3]) -> Mesh {
    transformed(m, [0.0; 3], 1.0, t)
}

/// Asserts the structural guarantees; returns the volume.
pub(crate) fn check(m: &Mesh, what: &str) -> f64 {
    check_with(m, what, true)
}

/// [`check`]; `slivers`: also require no zero-area face / zero-length edge.
fn check_with(m: &Mesh, what: &str, slivers: bool) -> f64 {
    if let Err(e) = m.validate() {
        panic!("{what}: invalid mesh: {:?}", &e[..e.len().min(5)]);
    }
    let bl = m.boundary_loops();
    assert!(bl.is_empty(), "{what}: {} boundary loops", bl.len());
    let bad = super::cleanup::degenerate_count(m);
    if slivers {
        assert_eq!(bad, 0, "{what}: {bad} zero-area faces / zero-length edges");
    } else {
        assert!(
            bad <= 16,
            "{what}: {bad} zero-area faces / zero-length edges"
        );
    }
    let chi = m.euler_characteristic();
    let shells = m.shells().len() as i64;
    assert!(
        chi % 2 == 0 && chi <= 2 * shells,
        "{what}: chi {chi}, shells {shells}"
    );
    volume(m)
}

/// Float tri/tri crossing test for triangles sharing no vertex: true if an
/// edge of one passes through the interior of the other by a clear margin.
fn tris_cross(a: [[f64; 3]; 3], b: [[f64; 3]; 3], eps: f64) -> bool {
    let sub = |p: [f64; 3], q: [f64; 3]| [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
    let cross = |u: [f64; 3], v: [f64; 3]| {
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    };
    let dot = |u: [f64; 3], v: [f64; 3]| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    let edge_hits = |t: [[f64; 3]; 3], s: [[f64; 3]; 3]| {
        let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        let nl = dot(n, n).sqrt();
        if nl < 1e-12 {
            return false;
        }
        for i in 0..3 {
            let (p, q) = (s[i], s[(i + 1) % 3]);
            let dp = dot(n, sub(p, t[0])) / nl;
            let dq = dot(n, sub(q, t[0])) / nl;
            if !((dp > eps && dq < -eps) || (dp < -eps && dq > eps)) {
                continue;
            }
            let x = dp / (dp - dq);
            let r = [
                p[0] + x * (q[0] - p[0]),
                p[1] + x * (q[1] - p[1]),
                p[2] + x * (q[2] - p[2]),
            ];
            let inside = (0..3).all(|k| {
                let e = sub(t[(k + 1) % 3], t[k]);
                let c = cross(e, sub(r, t[k]));
                let el = dot(e, e).sqrt();
                dot(c, n) / (nl * el.max(1e-30)) > eps
            });
            if inside {
                return true;
            }
        }
        false
    };
    edge_hits(a, b) || edge_hits(b, a)
}

/// Checks up to `sample` triangles of `m` against all others for crossings.
fn assert_no_self_intersections(m: &Mesh, sample: usize, what: &str) {
    let tris = m.to_triangles();
    let pos = m.positions();
    let bvh = Bvh::new(pos, &tris);
    let step = (tris.len() / sample.max(1)).max(1);
    let size = m
        .bounding_box()
        .map_or(1.0, |b| crate::math::length(b.size()) as f64);
    let eps = size * 1e-5;
    for i in (0..tris.len()).step_by(step) {
        let t = tris[i];
        let p = t.map(|v| pos[v as usize]);
        let mut mn = [f32::INFINITY; 3];
        let mut mx = [f32::NEG_INFINITY; 3];
        for q in &p {
            for k in 0..3 {
                mn[k] = mn[k].min(q[k]);
                mx[k] = mx[k].max(q[k]);
            }
        }
        bvh.for_each_box_overlap(mn, mx, |j| {
            let u = tris[j as usize];
            if j as usize == i || u.iter().any(|v| t.contains(v)) {
                return;
            }
            let a = p.map(|q| q.map(|x| x as f64));
            let b = u.map(|v| pos[v as usize].map(|x| x as f64));
            assert!(
                !tris_cross(a, b, eps),
                "{what}: triangles {i} and {j} cross"
            );
        });
    }
}

fn run(a: &Mesh, b: &Mesh, op: BooleanOp) -> Mesh {
    boolean(a, b, op, &opts()).unwrap_or_else(|e| panic!("{}: {e}", op.as_str()))
}

/// Runs all three ops, checks structure and the volume identities.
fn all_three(a: &Mesh, b: &Mesh, tol: f64, what: &str) -> [f64; 3] {
    all_three_with(a, b, tol, what, true)
}

fn all_three_with(a: &Mesh, b: &Mesh, tol: f64, what: &str, slivers: bool) -> [f64; 3] {
    let u = run(a, b, BooleanOp::Union);
    let d = run(a, b, BooleanOp::Difference);
    let i = run(a, b, BooleanOp::Intersection);
    let vu = check_with(&u, &format!("{what} union"), slivers);
    let vd = check_with(&d, &format!("{what} difference"), slivers);
    let vi = check_with(&i, &format!("{what} intersection"), slivers);
    let (va, vb) = (volume(a), volume(b));
    let scale = va.abs().max(vb.abs()).max(1e-9);
    assert!(
        (vu - (va + vb - vi)).abs() <= tol * scale,
        "{what}: |A∪B| {vu} vs {va}+{vb}-{vi}"
    );
    assert!(
        (vd - (va - vi)).abs() <= tol * scale,
        "{what}: |A−B| {vd} vs {va}-{vi}"
    );
    assert!(
        vi >= -tol * scale && vi <= va.min(vb) + tol * scale,
        "{what}: |A∩B| {vi}"
    );
    [vu, vd, vi]
}

#[test]
fn overlapping_cubes() {
    let a = Mesh::cube(2.0);
    let b = moved(Mesh::cube(2.0), [1.0, 0.5, 0.25]);
    let [vu, vd, vi] = all_three(&a, &b, 1e-6, "cubes");
    let inter = 1.0 * 1.5 * 1.75;
    assert!((vi - inter).abs() < 1e-5, "{vi}");
    assert!((vd - (8.0 - inter)).abs() < 1e-5);
    assert!((vu - (16.0 - inter)).abs() < 1e-5);
}

#[test]
fn rotated_cubes_and_spheres() {
    let a = Mesh::uv_sphere(1.0, 24, 12);
    let b = transformed(Mesh::cube(1.5), [0.3, 0.7, 0.1], 1.0, [0.4, 0.2, -0.1]);
    all_three(&a, &b, 1e-5, "sphere/cube");
    let c = moved(Mesh::uv_sphere(1.0, 24, 12), [0.5, 0.0, 0.0]);
    let u = run(&a, &c, BooleanOp::Union);
    check(&u, "spheres");
    assert_no_self_intersections(&u, 400, "spheres union");
    let d = run(&a, &c, BooleanOp::Difference);
    assert_no_self_intersections(&d, 400, "spheres difference");
}

#[test]
fn coplanar_stacked_cubes() {
    // Face-to-face contact: union fuses, intersection is empty, difference is A.
    let a = Mesh::cube(2.0);
    let b = moved(Mesh::cube(2.0), [0.0, 2.0, 0.0]);
    let [vu, vd, vi] = all_three(&a, &b, 1e-6, "stacked");
    assert!((vu - 16.0).abs() < 1e-5 && (vd - 8.0).abs() < 1e-5 && vi.abs() < 1e-6);
    let u = run(&a, &b, BooleanOp::Union);
    assert_eq!(u.shells().len(), 1, "fused into one shell");
    // Offset contact (partial overlap of the touching faces).
    let c = moved(Mesh::cube(2.0), [0.7, 2.0, -0.4]);
    all_three(&a, &c, 1e-6, "stacked offset");
}

#[test]
fn coplanar_flush_faces() {
    // B shares A's top face plane and sticks out of it.
    let a = Mesh::cube(2.0);
    let b = moved(Mesh::cube(1.0), [0.0, 0.5, 0.0]); // top at y = 1, same as A
    let [vu, vd, vi] = all_three(&a, &b, 1e-6, "flush");
    assert!((vi - 1.0).abs() < 1e-6 && (vd - 7.0).abs() < 1e-6 && (vu - 8.0).abs() < 1e-6);
    // Flush on three faces (corner notch).
    let c = moved(Mesh::cube(1.0), [0.5, 0.5, 0.5]);
    let [_, vd, _] = all_three(&a, &c, 1e-6, "notch");
    assert!((vd - 7.0).abs() < 1e-6);
}

#[test]
fn identical_meshes() {
    for m in [
        Mesh::cube(2.0),
        Mesh::uv_sphere(1.0, 16, 8),
        Mesh::cylinder(0.5, 1.0, 12, true),
    ] {
        let v = volume(&m);
        let u = run(&m, &m, BooleanOp::Union);
        let i = run(&m, &m, BooleanOp::Intersection);
        let d = run(&m, &m, BooleanOp::Difference);
        assert!((check(&u, "same union") - v).abs() < 1e-6 * v);
        assert!((check(&i, "same inter") - v).abs() < 1e-6 * v);
        check(&d, "same diff");
        assert_eq!(d.num_faces(), 0);
    }
}

#[test]
fn nested_and_disjoint() {
    let a = Mesh::cube(4.0);
    let b = Mesh::uv_sphere(1.0, 16, 8);
    let vb = volume(&b);
    let o = boolean_with_report(&a, &b, BooleanOp::Difference, &opts()).unwrap();
    let vd = check(&o.mesh, "cavity");
    assert!((vd - (64.0 - vb)).abs() < 1e-4);
    assert_eq!(o.mesh.shells().len(), 2);
    assert!(
        o.warnings.iter().any(|w| w.contains("inside")),
        "{:?}",
        o.warnings
    );
    let i = run(&a, &b, BooleanOp::Intersection);
    assert!((check(&i, "inner") - vb).abs() < 1e-5);
    // Disjoint.
    let c = moved(Mesh::cube(1.0), [10.0, 0.0, 0.0]);
    let o = boolean_with_report(&a, &c, BooleanOp::Intersection, &opts()).unwrap();
    assert_eq!(o.mesh.num_faces(), 0);
    assert!(
        o.warnings.iter().any(|w| w.contains("do not overlap")),
        "{:?}",
        o.warnings
    );
    let o = boolean_with_report(&a, &c, BooleanOp::Difference, &opts()).unwrap();
    assert!(
        o.warnings.iter().any(|w| w.contains("B misses A")),
        "{:?}",
        o.warnings
    );
    assert_eq!(o.mesh.num_faces(), 6, "untouched faces stay quads");
    let u = run(&a, &c, BooleanOp::Union);
    assert!((check(&u, "disjoint union") - 65.0).abs() < 1e-5);
}

#[test]
fn touching_edge_and_vertex() {
    // Cubes sharing only an edge, then only a vertex.
    let a = Mesh::cube(2.0);
    for t in [[2.0, 2.0, 0.0], [2.0, 2.0, 2.0]] {
        let b = moved(Mesh::cube(2.0), t);
        let [vu, vd, vi] = all_three(&a, &b, 1e-6, "touching");
        assert!((vu - 16.0).abs() < 1e-5 && (vd - 8.0).abs() < 1e-5 && vi.abs() < 1e-6);
    }
    // Edge-touching union keeps two closed sheets.
    let b = moved(Mesh::cube(2.0), [2.0, 2.0, 0.0]);
    let u = run(&a, &b, BooleanOp::Union);
    assert_eq!(u.shells().len(), 2);
}

#[test]
fn shared_vertices_and_edges() {
    // B's vertices lie exactly on A's edges and faces.
    let a = Mesh::cube(2.0);
    let b = transformed(
        Mesh::cube(2.0),
        [0.0, std::f32::consts::FRAC_PI_4, 0.0],
        1.0,
        [0.0; 3],
    );
    all_three(&a, &b, 1e-5, "rotated 45");
    let c = moved(Mesh::cube(2.0), [1.0, 1.0, 1.0]);
    all_three(&a, &c, 1e-6, "corner overlap");
    // Pyramid-ish: a scaled cube whose corners touch A's faces.
    let d = transformed(Mesh::cube(2.0), [0.0, 0.0, 0.0], 0.5, [0.0, 0.5, 0.0]);
    all_three(&a, &d, 1e-6, "inside touching");
}

#[test]
fn attributes_are_carried() {
    let mut a = Mesh::cube(2.0);
    let mut b = moved(Mesh::cube(2.0), [1.0, 1.0, 0.3]);
    // UVs: u = x, v = y at every corner (so interpolation is checkable).
    for m in [&mut a, &mut b] {
        let hs: Vec<_> = m.halfedges().collect();
        let mut uv = vec![[0f32; 2]; m.halfedge_slots()];
        for h in hs {
            let p = m.position(m.from_vertex(h));
            uv[h.index()] = [p[0], p[1]];
        }
        m.set_attr(AttrDomain::Corner, UV0, crate::AttrData::Vec2(uv))
            .unwrap();
    }
    let mat = a.add_attr(AttrDomain::Face, MATERIAL, AttrKind::I32);
    if let crate::AttrData::I32(v) = mat {
        v.fill(3);
    }
    let r = run(&a, &b, BooleanOp::Union);
    check(&r, "attrs");
    let uv = r.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    for h in r.halfedges() {
        if r.face(h).is_none() {
            continue;
        }
        let p = r.position(r.from_vertex(h));
        let w = uv[h.index()];
        assert!(
            (w[0] - p[0]).abs() < 1e-4 && (w[1] - p[1]).abs() < 1e-4,
            "{w:?} at {p:?}"
        );
    }
    let m = r
        .attr(AttrDomain::Face, MATERIAL)
        .unwrap()
        .as_i32()
        .unwrap();
    let (mut n3, mut nn) = (0, 0);
    for f in r.faces() {
        match m[f.index()] {
            3 => n3 += 1,
            -1 => nn += 1,
            x => panic!("material {x}"),
        }
    }
    assert!(n3 > 0 && nn > 0);
}

#[test]
fn open_input_is_an_error() {
    let a = Mesh::cube(2.0);
    let g = Mesh::grid(2, 2, 1.0, 1.0);
    let e = boolean(&a, &g, BooleanOp::Union, &opts()).unwrap_err();
    assert!(matches!(
        e,
        BooleanError::NotClosed {
            operand: BooleanOperand::B,
            ..
        }
    ));
    let c = Mesh::cylinder(0.5, 1.0, 8, false);
    assert!(boolean(&c, &a, BooleanOp::Union, &opts()).is_err());
}

#[test]
fn budget_is_checked() {
    let a = Mesh::uv_sphere(1.0, 32, 16);
    let b = moved(Mesh::uv_sphere(1.0, 32, 16), [0.5, 0.0, 0.0]);
    let o = BooleanOptions {
        max_faces: Some(100),
        ..opts()
    };
    assert!(matches!(
        boolean(&a, &b, BooleanOp::Union, &o),
        Err(BooleanError::BudgetExceeded { limit: 100, .. })
    ));
    let r = run(&a, &b, BooleanOp::Union);
    assert!(
        predict_faces(&a, &b) >= r.num_faces(),
        "{} {}",
        predict_faces(&a, &b),
        r.num_faces()
    );
}

#[test]
fn near_degenerate_slivers() {
    // Nearly coplanar faces and a nearly touching cube.
    let a = Mesh::cube(2.0);
    let b = moved(Mesh::cube(2.0), [1.0, 1e-6, 0.0]);
    all_three(&a, &b, 1e-5, "almost flush");
    let c = transformed(Mesh::cube(2.0), [1e-5, 0.0, 2e-5], 1.0, [0.3, 0.0, 0.0]);
    all_three(&a, &c, 1e-5, "almost coplanar");
    let d = moved(Mesh::cube(2.0), [2.0 + 1e-6, 0.0, 0.0]);
    all_three(&a, &d, 1e-5, "almost touching");
}

#[test]
fn grid_of_cylinders() {
    let mut s = Mesh::uv_sphere(1.0, 32, 16);
    let mut vol = volume(&s);
    for i in 0..3 {
        for j in 0..3 {
            let c = moved(
                Mesh::cylinder(0.12, 3.0, 12, true),
                [-0.6 + 0.6 * i as f32, 0.0, -0.6 + 0.6 * j as f32],
            );
            s = run(&s, &c, BooleanOp::Difference);
            let v = check(&s, "drilled");
            assert!(v < vol + 1e-9);
            vol = v;
        }
    }
    assert_no_self_intersections(&s, 500, "drilled");
}

#[test]
fn box_minus_cylinder_has_no_slivers() {
    // Lindii's case: before the clean-up this left 2-3 zero-area faces and
    // 2-4 zero-length edges (validate failed until merge_by_distance).
    let bx = Mesh::cube(1.0);
    for (r, h, s) in [
        (0.2, 2.0, 24),
        (0.3, 2.0, 16),
        (0.25, 1.5, 32),
        (0.5, 2.0, 16),
        (0.45, 3.0, 40),
    ] {
        let c = Mesh::cylinder(r, h, s, true);
        let out = boolean_with_report(&bx, &c, BooleanOp::Difference, &opts()).unwrap();
        let v = check(&out.mesh, "box - cylinder");
        // Exact volume of the box minus the prism the cylinder cuts out.
        let ang = std::f64::consts::TAU / s as f64;
        let prism = 0.5 * (r as f64).powi(2) * ang.sin() * s as f64;
        let expect = 1.0 - prism.min(1.0);
        assert!((v - expect).abs() < 1e-5, "volume {v} vs {expect}");
        for op in [BooleanOp::Union, BooleanOp::Intersection] {
            check(&run(&bx, &c, op), "box/cylinder");
        }
    }
}

#[derive(Clone, Debug)]
enum Shape {
    Cube(f32),
    Sphere(u32, u32),
    Cyl(u32),
}

fn shape() -> impl Strategy<Value = Shape> {
    prop_oneof![
        (0.5f32..2.0).prop_map(Shape::Cube),
        (4u32..14, 3u32..8).prop_map(|(s, r)| Shape::Sphere(s, r)),
        (3u32..14).prop_map(Shape::Cyl),
    ]
}

fn make(s: &Shape) -> Mesh {
    match *s {
        Shape::Cube(x) => Mesh::cube(x),
        Shape::Sphere(s, r) => Mesh::uv_sphere(0.8, s, r),
        Shape::Cyl(s) => Mesh::cylinder(0.6, 1.2, s, true),
    }
}

fn xform() -> impl Strategy<Value = ([f32; 3], f32, [f32; 3])> {
    (
        prop::array::uniform3(-3.2f32..3.2),
        0.5f32..1.5,
        prop::array::uniform3(-1.0f32..1.0),
    )
}

/// Lattice-snapped transforms: axis-aligned rotations and offsets on a
/// 0.25 grid, so coplanar faces, shared edges and touching are common.
fn lattice() -> impl Strategy<Value = ([f32; 3], [f32; 3])> {
    (
        prop::array::uniform3(0u8..4),
        prop::array::uniform3(-6i8..7),
    )
        .prop_map(|(r, t)| {
            (
                r.map(|k| k as f32 * std::f32::consts::FRAC_PI_2),
                t.map(|k| k as f32 * 0.25),
            )
        })
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: std::env::var("PROPTEST_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(48),
        ..ProptestConfig::default()
    })]

    #[test]
    fn random_transforms(sa in shape(), sb in shape(), ta in xform(), tb in xform()) {
        let a = transformed(make(&sa), ta.0, ta.1, ta.2);
        let b = transformed(make(&sb), tb.0, tb.1, tb.2);
        all_three(&a, &b, 1e-4, "random");
    }

    #[test]
    fn boxes_cylinders_spheres_validate(
        sx in prop::array::uniform3(0.3f32..2.0),
        r in 0.1f32..0.9, h in 0.3f32..3.0, seg in 3u32..40,
        sr in 0.2f32..1.2, ss in 4u32..24, sg in 3u32..12,
        tc in prop::array::uniform3(-0.8f32..0.8),
        ts in prop::array::uniform3(-0.8f32..0.8),
        rot in prop::array::uniform3(-1.6f32..1.6),
    ) {
        // Random boxes, cylinders and spheres: every boolean result is closed,
        // valid, and has no zero-area face or zero-length edge (`check`).
        let mut bx = Mesh::cube(1.0);
        for p in bx.positions_mut() {
            for k in 0..3 { p[k] *= sx[k]; }
        }
        let cyl = transformed(Mesh::cylinder(r, h, seg, true), rot, 1.0, tc);
        let sph = moved(Mesh::uv_sphere(sr, ss, sg), ts);
        all_three(&bx, &cyl, 1e-4, "box/cylinder");
        all_three(&bx, &sph, 1e-4, "box/sphere");
        all_three(&cyl, &sph, 1e-4, "cylinder/sphere");
    }

    #[test]
    fn lattice_configurations(sa in shape(), sb in shape(), la in lattice(), lb in lattice()) {
        let fix = |s: &Shape| match s { Shape::Cube(_) => Shape::Cube(1.0), x => x.clone() };
        let a = transformed(make(&fix(&sa)), la.0, 1.0, la.1);
        let b = transformed(make(&fix(&sb)), lb.0, 1.0, lb.1);
        // Rotations by multiples of 90 degrees carry ~1e-7 of float noise,
        // so faces are coplanar only up to noise. Short edges whose collapse
        // would pinch a loop of three edges are cut as necks (see
        // `cleanup`), but just under one case in a thousand (16 in 20000,
        // down from 45 before necks were cut) still keeps a zero-length edge
        // or zero-area face in a configuration the clean-up cannot fix
        // without breaking manifoldness, so here they are bounded, not zero.
        all_three_with(&a, &b, 1e-4, "lattice", false);
    }

    #[test]
    fn coplanar_stacks(n in 2usize..5, dx in -2i8..3, dz in -2i8..3) {
        // A column of unit cubes, each offset on a 0.25 grid, unioned in turn.
        let mut acc = Mesh::cube(1.0);
        let mut expect_min = 1.0f64;
        for k in 1..n {
            let c = moved(Mesh::cube(1.0), [dx as f32 * 0.25 * k as f32, k as f32, dz as f32 * 0.25 * k as f32]);
            acc = run(&acc, &c, BooleanOp::Union);
            let v = check(&acc, "stack");
            expect_min += 1.0;
            prop_assert!((v - expect_min).abs() < 1e-5, "volume {} vs {}", v, expect_min);
        }
    }

    #[test]
    fn never_panics(pa in prop::collection::vec(prop::array::uniform3(-2i8..3), 4..12),
                    t in prop::array::uniform3(-2i8..3)) {
        // Arbitrary closed soups (via the builder) must give Ok or Err, never panic.
        let p: Vec<Point3> = pa.iter().map(|q| q.map(|x| x as f32 * 0.5)).collect();
        let n = p.len() as u32;
        let faces: Vec<[u32; 3]> = (0..n).map(|i| [i, (i + 1) % n, (i + 2) % n]).collect();
        if let Ok(m) = Mesh::from_polygons(&p, &faces) {
            let c = moved(Mesh::cube(1.0), t.map(|x| x as f32 * 0.5));
            for op in [BooleanOp::Union, BooleanOp::Difference, BooleanOp::Intersection] {
                let _ = boolean(&m, &c, op, &opts());
                let _ = boolean(&c, &c, op, &opts());
            }
        }
    }
}

#[test]
fn random_transforms_regression_cube_sphere_neck() {
    // Shrunk from `random_transforms` on a boat gate. A cube corner barely
    // pierces a sphere: the intersection curve is a needle (five points
    // within 5e-6 of each other, one 1e-3 away), so in the union the two
    // solids are joined through a loop narrower than the clean-up
    // tolerance. Collapsing its last short edge would pinch the loop, so
    // the union kept a zero-length edge; the clean-up now cuts the neck and
    // the union is two closed shells that touch.
    let a = transformed(
        make(&Shape::Cube(1.8374326)),
        [2.0399454, -0.22888105, -3.0856757],
        0.80156666,
        [0.097533084, 0.6900773, 0.8238072],
    );
    let b = transformed(
        make(&Shape::Sphere(7, 4)),
        [0.985513, -2.8070266, -0.68555695],
        1.4273511,
        [-0.6497969, -0.14503232, -0.6411476],
    );
    all_three(&a, &b, 1e-4, "cube/sphere neck");
    let u = run(&a, &b, BooleanOp::Union);
    assert_eq!(u.shells().len(), 2);
    assert_eq!(u.euler_characteristic(), 4);
    assert_no_self_intersections(&u, 1000, "cube/sphere neck union");
}

/// The unit box `[0,1]^3` with its top and bottom split into `2n` long thin
/// triangles (strips across x; across y with `swap`). Two such boxes, one
/// swapped, have coplanar tops whose triangles all cross each other: the
/// intersection pass makes on the order of `n^2` points.
pub(crate) fn strip_box(n: u32, swap: bool) -> Mesh {
    let mut p: Vec<Point3> = Vec::new();
    // v(i, y, z): x = i/n, y and z in {0, 1}.
    let v = |i: u32, y: u32, z: u32| 4 * i + 2 * y + z;
    for i in 0..=n {
        for y in 0..2 {
            for z in 0..2 {
                let x = i as f32 / n as f32;
                let (x, y) = if swap { (y as f32, x) } else { (x, y as f32) };
                p.push([x, y, z as f32]);
            }
        }
    }
    let mut f: Vec<Vec<u32>> = Vec::new();
    for i in 0..n {
        let (a, b, c, d) = (v(i, 0, 1), v(i + 1, 0, 1), v(i + 1, 1, 1), v(i, 1, 1));
        f.push(vec![a, b, c]);
        f.push(vec![a, c, d]);
        let (a, b, c, d) = (v(i, 0, 0), v(i + 1, 0, 0), v(i + 1, 1, 0), v(i, 1, 0));
        f.push(vec![a, c, b]);
        f.push(vec![a, d, c]);
        f.push(vec![v(i, 0, 0), v(i + 1, 0, 0), v(i + 1, 0, 1), v(i, 0, 1)]);
        f.push(vec![v(i, 1, 0), v(i, 1, 1), v(i + 1, 1, 1), v(i + 1, 1, 0)]);
    }
    f.push(vec![v(0, 0, 0), v(0, 0, 1), v(0, 1, 1), v(0, 1, 0)]);
    f.push(vec![v(n, 0, 0), v(n, 1, 0), v(n, 1, 1), v(n, 0, 1)]);
    if swap {
        // Swapping x and y mirrors the box: restore the outward winding.
        for face in &mut f {
            face.reverse();
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
fn strip_boxes_are_closed_and_cross_densely() {
    let (a, b) = (strip_box(12, false), strip_box(12, true));
    for m in [&a, &b] {
        m.validate().unwrap();
        assert!(m.boundary_loops().is_empty());
        assert!((volume(m) - 1.0).abs() < 1e-6, "{}", volume(m));
    }
    let r = boolean_with_report(&a, &b, BooleanOp::Union, &opts()).unwrap();
    check(&r.mesh, "strip union");
    // Many more points than triangles: the tops cross pairwise.
    assert!(r.stats.new_points > 4 * 12 * 12, "{:?}", r.stats);
}

/// The cap refuses exactly when the full pass's bound is over it, and a
/// result under the cap is the uncapped result, bit for bit.
#[test]
fn cap_refuses_exactly_at_the_bound() {
    let cases = [
        (strip_box(24, false), strip_box(24, true)),
        (
            Mesh::uv_sphere(1.0, 32, 16),
            moved(Mesh::uv_sphere(1.0, 32, 16), [0.5, 0.0, 0.0]),
        ),
        (Mesh::cube(2.0), moved(Mesh::cube(2.0), [1.0, 0.5, 0.25])),
        (Mesh::cube(2.0), Mesh::cube(2.0)),
    ];
    for (k, (a, b)) in cases.iter().enumerate() {
        for op in [BooleanOp::Union, BooleanOp::Difference, BooleanOp::Intersection] {
            let free = boolean_with_report(a, b, op, &opts()).unwrap();
            let bound = free.stats.face_bound;
            let at = BooleanOptions {
                max_faces: Some(bound),
                ..opts()
            };
            let capped = boolean_with_report(a, b, op, &at).unwrap();
            assert!(capped.mesh == free.mesh, "case {k} {op:?}: capped result differs");
            assert_eq!(capped.stats, free.stats, "case {k} {op:?}");
            assert_eq!(capped.warnings, free.warnings, "case {k} {op:?}");
            let under = BooleanOptions {
                max_faces: Some(bound - 1),
                ..opts()
            };
            match boolean_with_report(a, b, op, &under) {
                Err(BooleanError::BudgetExceeded {
                    estimated_faces,
                    limit,
                }) => {
                    assert_eq!(limit, bound - 1);
                    assert!(estimated_faces > limit && estimated_faces <= bound, "case {k}");
                }
                r => panic!("case {k} {op:?}: expected a refusal, got {:?}", r.map(|o| o.stats)),
            }
        }
    }
}

/// Two dense coplanar strip boxes would make millions of points; with a
/// cap the pass stops early, the same way every time.
#[test]
fn dense_coplanar_operands_are_refused_early() {
    let (a, b) = (strip_box(1000, false), strip_box(1000, true));
    let limit = 200_000;
    let o = BooleanOptions {
        max_faces: Some(limit),
        ..opts()
    };
    let base = input::tri_count(&a) + input::tri_count(&b);
    let want = base + 12 * ((limit - base) / 12 + 1);
    for _ in 0..3 {
        match boolean(&a, &b, BooleanOp::Union, &o) {
            Err(BooleanError::BudgetExceeded {
                estimated_faces,
                limit: l,
            }) => {
                assert_eq!(l, limit);
                assert_eq!(estimated_faces, want);
            }
            r => panic!("expected a refusal, got {:?}", r.map(|m| m.num_faces())),
        }
    }
    // Operands whose triangles alone are over the cap are refused before
    // any work, with their triangle count.
    let small = BooleanOptions {
        max_faces: Some(base - 1),
        ..opts()
    };
    assert_eq!(
        boolean(&a, &b, BooleanOp::Union, &small),
        Err(BooleanError::BudgetExceeded {
            estimated_faces: base,
            limit: base - 1
        })
    );
}

/// A second go replaces a result with holes only if it is closed and has the
/// volume: not nothing, a part or the cutter.
#[test]
fn a_second_go_must_be_as_large_as_the_first() {
    // A bar with a corner halfway along two sides, and a cut over one.
    let bar = [[-1.6, 1.55], [-1.6, 1.0], [-1.05, 1.0], [-0.5, 1.0], [-0.5, 1.55], [-1.05, 1.55f32]];
    let at = |z: f32| bar.map(|p| [p[0], p[1], z]);
    let pos = [at(-0.85), at(-0.37)].concat();
    let mut faces: Vec<Vec<u32>> = vec![(6..12).collect(), (0..6).rev().collect()];
    faces.extend((0..6).map(|i| vec![i, (i + 1) % 6, (i + 1) % 6 + 6, i + 6]));
    let a = Mesh::from_polygons(&pos, &faces).unwrap();
    let mut b = Mesh::cube(0.158);
    for v in b.vertices().collect::<Vec<_>>() {
        let p = b.position(v);
        b.set_position(v, [p[0] - 1.357, p[1] + 1.55, p[2] - 0.37]);
    }
    let op = BooleanOp::Difference;
    let holes = |m: &Mesh| input::boundary_halfedges(m);
    let first = attempt(&a, &b, op, &opts(), false).unwrap();
    assert!(holes(&first.mesh) > 0 && first.warnings.is_empty());
    let go = |m: Mesh| {
        let second = BooleanOutput {
            mesh: m,
            ..first.clone()
        };
        without_holes(first.clone(), &a, &b, op, || Ok(second))
    };
    let mut part = a.clone();
    for v in part.vertices().collect::<Vec<_>>() {
        let p = part.position(v);
        part.set_position(v, [p[0].min(-0.6), p[1], p[2]]);
    }
    for bad in [Mesh::new(), b.clone(), Mesh::cube(0.3), part] {
        assert_eq!(holes(&bad), 0);
        let o = go(bad);
        assert!(holes(&o.mesh) > 0, "the bad one was taken");
        assert!(o.warnings.len() == 1 && o.warnings[0].contains("has holes"));
    }
    let good = boolean_with_report(&a, &b, op, &opts()).unwrap();
    assert!(holes(&good.mesh) == 0 && good.warnings.is_empty());
    let want = volume(&a) - volume(&b) / 4.0;
    assert!((volume(&good.mesh) - want).abs() < 1e-5);
}

/// Holes at both ends of a part (a pillar with a corner halfway along one
/// side of both lids, cut through its full height) say as much as one: an
/// operand as it was, or nothing, is no second result.
#[test]
fn holes_far_apart_do_not_let_an_uncut_one_pass() {
    let o = [
        [0.0, 0.0],
        [0.5, 0.0],
        [1.0, 0.0],
        [1.0, 1.0],
        [0.0, 1.0f32],
    ];
    let wide = [[0.2, -0.1], [0.4, -0.1], [0.4, 0.1], [0.2, 0.1f32]];
    let prism = |o: &[[f32; 2]], k: usize, lo: f32, hi: f32| {
        let n = o.len();
        let at = |i: usize| o[(i + k) % n];
        let pos: Vec<[f32; 3]> = (0..2 * n)
            .map(|i| [at(i)[0], at(i)[1], if i < n { lo } else { hi }])
            .collect();
        let mut faces: Vec<Vec<u32>> = vec![
            (n as u32..2 * n as u32).collect(),
            (0..n as u32).rev().collect(),
        ];
        faces.extend((0..n).map(|i| {
            [i, (i + 1) % n, (i + 1) % n + n, i + n]
                .map(|x| x as u32)
                .to_vec()
        }));
        Mesh::from_polygons(&pos, &faces).unwrap()
    };
    let b = prism(&wide, 0, -0.5, 3.5);
    let mut far = [0; 3];
    for k in 0..5 {
        let a = prism(&o, k, 0.0, 3.0);
        for (i, (op, want)) in [
            (BooleanOp::Union, 3.0 + 0.16 - 0.06),
            (BooleanOp::Difference, 3.0 - 0.06),
            (BooleanOp::Intersection, 0.06),
        ]
        .into_iter()
        .enumerate()
        {
            let good = boolean_with_report(&a, &b, op, &opts()).unwrap();
            assert!(
                good.warnings.is_empty(),
                "{op:?} from {k}: {:?}",
                good.warnings
            );
            assert_eq!(input::boundary_halfedges(&good.mesh), 0, "{op:?} from {k}");
            assert!((volume(&good.mesh) - want).abs() < 1e-5, "{op:?} from {k}");
            let first = attempt(&a, &b, op, &opts(), false).unwrap();
            let rim: Vec<f32> = (first.mesh.boundary_loops().iter().flatten())
                .map(|&h| first.mesh.position(first.mesh.from_vertex(h))[2])
                .collect();
            if rim.is_empty() {
                continue;
            }
            far[i] += u32::from(rim.iter().any(|z| *z < 0.5) && rim.iter().any(|z| *z > 2.5));
            let both = {
                let (n, mut pos) = (a.vertex_slots() as u32, a.positions().to_vec());
                pos.extend_from_slice(b.positions());
                let mut t = a.to_triangles();
                t.extend(b.to_triangles().iter().map(|t| t.map(|v| v + n)));
                Mesh::from_triangles(&pos, &t.concat()).unwrap()
            };
            for (what, bad) in [
                ("a", a.clone()),
                ("b", b.clone()),
                ("nothing", Mesh::new()),
                ("both", both),
            ] {
                assert_eq!(input::boundary_halfedges(&bad), 0);
                let second = BooleanOutput {
                    mesh: bad,
                    ..first.clone()
                };
                let o = without_holes(first.clone(), &a, &b, op, || Ok(second));
                assert!(
                    input::boundary_halfedges(&o.mesh) > 0 && o.warnings.len() == 1,
                    "{op:?} from {k}: {what} was taken"
                );
            }
        }
    }
    assert!(far.iter().all(|n| *n > 0), "no holes at both ends: {far:?}");
}
