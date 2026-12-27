use super::*;
use crate::shape_keys;

fn near(a: Scalar, b: Scalar) {
    assert!((a - b).abs() < 1e-5, "{a} vs {b}");
}

fn at(w: &[(VertId, Scalar)], v: u32) -> Scalar {
    w.iter().find(|x| x.0 .0 == v).map_or(0.0, |x| x.1)
}

/// Shapes measured on Blender 5.0.1 (transform.translate, proportional
/// size 1.5, a vertex 1 away: t = 1/3).
#[test]
fn falloff_shapes() {
    let t = 1.0 / 3.0;
    for (f, want) in [
        (Falloff::Smooth, 0.259259),
        (Falloff::Sphere, 0.745356),
        (Falloff::Root, 0.577350),
        (Falloff::InverseSquare, 0.555556),
        (Falloff::Sharp, 0.111111),
        (Falloff::Linear, 0.333333),
        (Falloff::Constant, 1.0),
    ] {
        near(f.at(t), want);
        near(f.at(1.0), 1.0);
        if f != Falloff::Constant {
            near(f.at(0.0), 0.0);
        }
    }
}

#[test]
fn straight_and_connected_distances() {
    // Two unit-spaced sheets 0.5 apart: the second is near but not joined.
    let mut pos = Vec::new();
    let mut fs = Vec::new();
    for s in 0..2u32 {
        for j in 0..9u32 {
            for i in 0..9u32 {
                pos.push([i as f32, j as f32, s as f32 * 0.5]);
                if i < 8 && j < 8 {
                    let a = s * 81 + j * 9 + i;
                    fs.push(vec![a, a + 1, a + 10, a + 9]);
                }
            }
        }
    }
    let m = Mesh::from_polygons(&pos, &fs).unwrap();
    let c = 4 * 9 + 4;
    let w = proportional_weights(&m, &[VertId(c)], 3.0, Falloff::Linear, false);
    near(at(&w, c), 1.0);
    near(at(&w, c + 1), 1.0 - 1.0 / 3.0);
    near(at(&w, c + 81), 1.0 - 0.5 / 3.0);
    assert!(w.windows(2).all(|x| x[0].0 < x[1].0));
    let w = proportional_weights(&m, &[VertId(c)], 3.0, Falloff::Linear, true);
    assert_eq!(at(&w, c + 81), 0.0, "the other sheet is not connected");
    // On flat ground the surface distance is the straight one, or a little
    // more; never the way along the edges (3 instead of 2.24).
    for j in 0..9i32 {
        for i in 0..9i32 {
            let d = (((i - 4) * (i - 4) + (j - 4) * (j - 4)) as f32).sqrt();
            let got = (1.0 - at(&w, (j * 9 + i) as u32)) * 3.0;
            if d < 2.9 {
                assert!(
                    got >= d - 1e-4 && got <= d * 1.03,
                    "({i},{j}): {got} vs {d}"
                );
            }
        }
    }
}

#[test]
fn edge_cases() {
    let m = Mesh::grid(4, 4, 4.0, 4.0);
    assert!(proportional_weights(&m, &[], 1.0, Falloff::Smooth, false).is_empty());
    assert!(proportional_weights(&m, &[VertId(999)], 1.0, Falloff::Smooth, true).is_empty());
    for r in [0.0, -1.0, f32::NAN] {
        let w = proportional_weights(&m, &[VertId(3), VertId(3)], r, Falloff::Smooth, false);
        assert_eq!(w, vec![(VertId(3), 1.0)]);
    }
    let w = proportional_weights(&m, &[VertId(12)], 100.0, Falloff::Constant, true);
    assert_eq!(w.len(), 25);
    assert!(w.iter().all(|x| x.1 == 1.0));
}

#[test]
fn transform_scales_turns_and_moves_by_weight() {
    let mut m = Mesh::from_polygons(
        &[[1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [1.0, 0.0, 1.0]],
        &[vec![0u32, 1, 2]],
    )
    .unwrap();
    shape_keys::set_offsets(&mut m, "k", vec![[1.0, 0.0, 0.0]; 3]);
    let t = WeightedTransform {
        pivot: [0.0; 3],
        scale: [3.0; 3],
        rotate_deg: [0.0, 90.0, 0.0],
        translate: [0.0, 10.0, 0.0],
    };
    proportional_transform(&mut m, &[(VertId(0), 0.5), (VertId(1), 1.0)], &t);
    let (p, q) = (m.position(VertId(0)), m.position(VertId(1)));
    let h = 2.0 * std::f32::consts::FRAC_1_SQRT_2;
    for (a, b) in p.iter().zip([h, 5.0, -h]) {
        near(*a, b);
    }
    for (a, b) in q.iter().zip([0.0, 10.0, -6.0]) {
        near(*a, b);
    }
    let k = shape_keys::offsets(&m, "k").unwrap();
    near(k[0][0], h);
    near(k[1][2], -3.0);
    assert_eq!(k[2], [1.0, 0.0, 0.0]);
}

/// `cases` in the suite, `PROPTEST_CASES` when that is set.
fn config(cases: u32) -> proptest::prelude::ProptestConfig {
    let n = std::env::var("PROPTEST_CASES").ok();
    proptest::prelude::ProptestConfig::with_cases(n.and_then(|x| x.parse().ok()).unwrap_or(cases))
}

use proptest::collection::vec;
use proptest::prelude::*;

const SHAPES: [Falloff; 7] = [
    Falloff::Smooth,
    Falloff::Sphere,
    Falloff::Root,
    Falloff::InverseSquare,
    Falloff::Sharp,
    Falloff::Linear,
    Falloff::Constant,
];

proptest! {
    #![proptest_config(config(128))]
    /// Two uneven sheets 0.3 apart, vertices of the first one chosen.
    #[test]
    fn random_weights_match_brute_force(
        n in [1u32..7, 1u32..7], tri in any::<bool>(),
        jit in vec((-25i8..=25, -25i8..=25, -60i8..=60), 1..24),
        picks in vec(any::<u16>(), 1..5), radius in 10u32..=600, shape in 0usize..7,
    ) {
        let k = n[0] + 1;
        let one = k * (n[1] + 1);
        let (mut pos, mut faces) = (Vec::new(), Vec::new());
        for s in 0..2 {
            for v in 0..one {
                let d = jit[v as usize % jit.len()];
                let d = [d.0, d.1, d.2].map(|x| x as f32 * 0.01);
                pos.push([(v % k) as f32 + d[0], (v / k) as f32 + d[1], s as f32 * 0.3 + d[2]]);
            }
            for v in (0..one - k).filter(|v| v % k != n[0]) {
                let q = [v, v + 1, v + k + 1, v + k].map(|x| x + s * one);
                if tri {
                    faces.push(vec![q[0], q[1], q[2]]);
                    faces.push(vec![q[0], q[2], q[3]]);
                } else {
                    faces.push(q.to_vec());
                }
            }
        }
        let m = Mesh::from_polygons(&pos, &faces).unwrap();
        let ids: Vec<VertId> = picks.iter().map(|&p| VertId(p as u32 % one)).collect();
        let radius = radius as f32 * 0.01;
        let r = radius as f64;
        let dist = |a: u32, b: u32| -> f64 {
            let (a, b) = (m.position(VertId(a)), m.position(VertId(b)));
            (0..3).map(|k| (a[k] as f64 - b[k] as f64).powi(2)).sum::<f64>().sqrt()
        };
        let straight: Vec<f64> = (0..2 * one)
            .map(|v| ids.iter().map(|i| dist(i.0, v)).fold(f64::INFINITY, f64::min))
            .collect();
        // Straight distance: the falloff at 1 - d / r, d within 1e-5 of it.
        let w = proportional_weights(&m, &ids, radius, SHAPES[shape], false);
        for (v, &d) in straight.iter().enumerate() {
            let weigh = |d: f64| if d < r { SHAPES[shape].at((1.0 - d / r) as f32) } else { 0.0 };
            let (lo, hi) = (weigh(d * (1.0 + 1e-5)), weigh(d * (1.0 - 1e-5)));
            let x = at(&w, v as u32);
            prop_assert!(x >= lo - 1e-6 && x <= hi + 1e-6, "vertex {v} at {d}: {x}, not {lo}..{hi}");
        }
        // Over the surface: never nearer than straight, never further than
        // along the edges.
        let mut path = straight.iter().map(|&d| if d == 0.0 { 0.0 } else { f64::INFINITY }).collect::<Vec<_>>();
        loop {
            let mut changed = false;
            for e in m.edges() {
                let (a, b) = m.edge_vertices(e);
                let l = dist(a.0, b.0);
                for (a, b) in [(a.index(), b.index()), (b.index(), a.index())] {
                    if path[a] + l < path[b] {
                        path[b] = path[a] + l;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let w = proportional_weights(&m, &ids, radius, Falloff::Linear, true);
        for v in 0..2 * one {
            let x = at(&w, v);
            if v >= one {
                prop_assert_eq!(x, 0.0, "vertex {} is on the other sheet", v);
                continue;
            }
            let (s, p) = (straight[v as usize], path[v as usize]);
            if x == 0.0 {
                prop_assert!(p * (1.0 + 1e-5) >= r, "vertex {v}: no weight at {p}");
                continue;
            }
            // (A weight is an f32: 1 - d / r to 1e-7.)
            let (d, e) = (r * (1.0 - x as f64), r * 1e-7);
            prop_assert!(d >= s * (1.0 - 1e-5) - e, "vertex {v}: {d}, straight {s}");
            prop_assert!(d <= p * (1.0 + 1e-5) + e, "vertex {v}: {d}, along the edges {p}");
        }
    }
}

proptest! {
    #![proptest_config(config(256))]
    /// One axis: every vertex turns by its share of the angle as given.
    #[test]
    fn random_turns_take_their_share(
        pts in vec((-500i32..=500, -500i32..=500, -500i32..=500, 1u32..=1000), 3..12),
        axis in 0usize..3, deg in -72_000i32..=72_000, pivot in (-500i32..=500, -500i32..=500, -500i32..=500),
    ) {
        let point = |p: (i32, i32, i32)| [p.0, p.1, p.2].map(|x| x as f32 * 0.01);
        let pos: Vec<[f32; 3]> = pts.iter().map(|p| point((p.0, p.1, p.2))).collect();
        let mut m = Mesh::from_polygons(&pos, &[vec![0u32, 1, 2]]).unwrap();
        let w: Vec<(VertId, Scalar)> = pts
            .iter()
            .enumerate()
            .map(|(v, p)| (VertId(v as u32), p.3 as f32 * 0.001))
            .collect();
        let mut t = WeightedTransform { pivot: point(pivot), ..Default::default() };
        t.rotate_deg[axis] = deg as f32 * 0.01;
        proportional_transform(&mut m, &w, &t);
        let (i, j) = ((axis + 1) % 3, (axis + 2) % 3);
        for (&(v, w), p) in w.iter().zip(&pos) {
            let a = (w as f64 * t.rotate_deg[axis] as f64).to_radians();
            let d: [f64; 3] = std::array::from_fn(|k| p[k] as f64 - t.pivot[k] as f64);
            let mut q = d;
            q[i] = d[i] * libm::cos(a) - d[j] * libm::sin(a);
            q[j] = d[i] * libm::sin(a) + d[j] * libm::cos(a);
            let got = m.position(v);
            for k in 0..3 {
                let want = q[k] + t.pivot[k] as f64;
                prop_assert!((got[k] as f64 - want).abs() < 1e-5, "{v:?}: {got:?}, not {q:?} from the pivot");
            }
        }
    }
}
