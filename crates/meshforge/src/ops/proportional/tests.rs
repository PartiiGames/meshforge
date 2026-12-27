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
    let r = euler_xyz_rows([0.0, 90.0, 0.0]);
    let (axis, angle) = axis_angle(&r);
    near(axis[1], 1.0);
    near(angle, std::f32::consts::FRAC_PI_2);
    let t = WeightedTransform {
        pivot: [0.0; 3],
        scale: [3.0; 3],
        axis,
        angle,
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

#[test]
fn axis_angle_round_trips() {
    for e in [
        [0.0, 0.0, 0.0],
        [180.0, 0.0, 0.0],
        [0.0, 180.0, 0.0],
        [0.0, 0.0, 180.0],
        [10.0, -200.0, 77.0],
        [90.0, 90.0, 90.0],
    ] {
        let r = euler_xyz_rows(e);
        let (axis, angle) = axis_angle(&r);
        let t = WeightedTransform {
            pivot: [0.0; 3],
            scale: [1.0; 3],
            axis,
            angle,
            translate: [0.0; 3],
        };
        let l = t.linear(1.0);
        for i in 0..3 {
            for j in 0..3 {
                assert!(
                    (l[i][j] as f32 - r[i][j]).abs() < 1e-5,
                    "{e:?}: {l:?} vs {r:?}"
                );
            }
        }
    }
}
